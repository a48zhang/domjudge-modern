use anyhow::{anyhow, bail, Context, Result};
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use std::{env, ffi::OsString, future::Future, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};
use uuid::Uuid;

struct Printer {
    program: OsString,
    args: Vec<OsString>,
    timeout: Duration,
}
enum Execution {
    Printed,
    Failed,
    Uncertain,
}
impl Printer {
    async fn send(&self, bytes: &[u8]) -> Execution {
        // The operator supplies the executable and argv. Job data goes only to stdin.
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let Ok(mut child) = command.spawn() else {
            return Execution::Failed;
        };
        let Some(mut pipe) = child.stdin.take() else {
            return Execution::Uncertain;
        };
        let spool = async {
            let writer = async move {
                pipe.write_all(bytes).await?;
                pipe.shutdown().await
            };
            tokio::join!(writer, child.wait())
        };
        match tokio::time::timeout(self.timeout, spool).await {
            Ok((Ok(()), Ok(status))) if status.success() => Execution::Printed,
            Ok((_, Ok(status))) if !status.success() => Execution::Failed,
            _ => Execution::Uncertain,
        }
    }
}

struct Agent {
    client: Client,
    base: Url,
    contest: Uuid,
    token: String,
    printer: Printer,
}
enum Poll {
    NoJob,
    Finished,
    Uncertain(Uuid),
}
enum AgentError {
    PollTransient,
    Stop(anyhow::Error),
}
#[derive(Deserialize)]
struct QueueEntry {
    id: Uuid,
    status: String,
}

impl Agent {
    fn url(&self, tail: &[&str]) -> Url {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("validated URL")
            .pop_if_empty()
            .extend(["api", "contests", &self.contest.to_string(), "print-jobs"])
            .extend(tail);
        url
    }
    async fn finish(&self, id: Uuid, printed: bool) -> Result<()> {
        let expected = if printed { "printed" } else { "failed" };
        let id_str = id.to_string();
        let notify = || async {
            self.client
                .post(self.url(&[&id_str, "finish"]))
                .bearer_auth(&self.token)
                .json(&serde_json::json!({"printed":printed}))
                .send()
                .await
        };
        if matches!(notify().await, Ok(r) if r.status()==StatusCode::NO_CONTENT) {
            return Ok(());
        }
        // Completion may have arrived before a connection broke. Retrying the acknowledgement
        // can never reprint a source; if the server reports a conflict, read the recorded result.
        if matches!(notify().await, Ok(r) if r.status()==StatusCode::NO_CONTENT) {
            return Ok(());
        }
        let queue = self
            .client
            .get(self.url(&[]))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("cannot read print queue after uncertain acknowledgement")?
            .error_for_status()?
            .json::<Vec<QueueEntry>>()
            .await?;
        if queue.iter().any(|e| e.id == id && e.status == expected) {
            return Ok(());
        }
        bail!(
            "job {id} was sent to the local command, but queue result {expected} was not confirmed"
        );
    }
    async fn poll_one(&self) -> Result<Poll, AgentError> {
        let response = self
            .client
            .post(self.url(&["claim"]))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| AgentError::PollTransient)?;
        match response.status() {
            StatusCode::NO_CONTENT => return Ok(Poll::NoJob),
            StatusCode::OK => {}
            status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
                return Err(AgentError::PollTransient)
            }
            status => return Err(AgentError::Stop(anyhow!("print claim rejected ({status})"))),
        }
        let id = response
            .headers()
            .get("x-print-job-id")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| AgentError::Stop(anyhow!("claim response lacks a print job ID")))?;
        let bytes = response.bytes().await.map_err(|_| {
            AgentError::Stop(anyhow!(
                "job {id} was claimed, but its source could not be read"
            ))
        })?;
        let printed = match self.printer.send(&bytes).await {
            Execution::Printed => true,
            Execution::Failed => false,
            Execution::Uncertain => return Ok(Poll::Uncertain(id)),
        };
        self.finish(id, printed).await.map_err(AgentError::Stop)?;
        tracing::info!(job=%id, printed, "print job acknowledged");
        Ok(Poll::Finished)
    }
}

fn agent_from_env() -> Result<Agent> {
    let required = |name| env::var(name).with_context(|| format!("{name} is required"));
    let base =
        Url::parse(&required("DOMJUDGE_PRINT_BASE")?).context("invalid DOMJUDGE_PRINT_BASE")?;
    if !matches!(base.scheme(), "http" | "https")
        || base.host().is_none()
        || base.query().is_some()
        || base.fragment().is_some()
        || !base.username().is_empty()
        || base.password().is_some()
    {
        bail!("DOMJUDGE_PRINT_BASE must be an HTTP(S) server base URL without credentials");
    }
    let contest = Uuid::parse_str(&required("DOMJUDGE_PRINT_CONTEST_ID")?)
        .context("invalid print contest UUID")?;
    let token = required("DOMJUDGE_PRINT_TOKEN")?;
    if token.is_empty() {
        bail!("DOMJUDGE_PRINT_TOKEN must not be empty");
    }
    let program = env::var_os("DOMJUDGE_PRINT_COMMAND")
        .filter(|v| !v.is_empty())
        .context("DOMJUDGE_PRINT_COMMAND is required")?;
    let args = env::var("DOMJUDGE_PRINT_ARGS_JSON")
        .map_or_else(
            |_| Ok(Vec::<String>::new()),
            |data| serde_json::from_str(&data),
        )
        .context("DOMJUDGE_PRINT_ARGS_JSON must be a JSON string array")?;
    let client = Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(Agent {
        client,
        base,
        contest,
        token,
        printer: Printer {
            program,
            args: args.into_iter().map(Into::into).collect(),
            timeout: Duration::from_secs(30),
        },
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let once = match env::args().nth(1).as_deref() {
        None => false,
        Some("--once") => true,
        Some(_) => bail!("usage: domjudge-print-agent [--once]"),
    };
    let agent = agent_from_env()?;
    run(&agent, once, tokio::signal::ctrl_c()).await
}

async fn run(agent: &Agent, once: bool, stopped: impl Future) -> Result<()> {
    tokio::pin!(stopped);
    loop {
        // Shutdown is checked between jobs; a started job finishes or is left claimed.
        let result = agent.poll_one().await;
        let delay = match result {
            Ok(Poll::Uncertain(job)) if once => {
                bail!("job {job} outcome is uncertain; retained as claimed for the venue operator")
            }
            Ok(Poll::Uncertain(job)) => {
                tracing::warn!(%job, "print outcome is uncertain; retained as claimed for the venue operator");
                Duration::ZERO
            }
            Ok(_) if once => return Ok(()),
            Ok(Poll::Finished) => Duration::ZERO,
            Ok(Poll::NoJob) => Duration::from_secs(2),
            Err(AgentError::PollTransient) if once => bail!("print queue unavailable"),
            Err(AgentError::PollTransient) => {
                tracing::warn!("print queue unavailable; will retry");
                Duration::from_secs(5)
            }
            Err(AgentError::Stop(error)) => return Err(error),
        };
        tokio::select! { _= &mut stopped=>return Ok(()), _=tokio::time::sleep(delay)=>{} }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::State, http::HeaderMap, routing::post, Json, Router};
    use std::sync::{Arc, Mutex};
    #[derive(Clone)]
    struct TestState {
        id: Uuid,
        ack: Arc<Mutex<Vec<bool>>>,
    }
    #[tokio::test]
    async fn authorized_local_poll_spools_exact_source_and_acknowledges() {
        #[cfg(unix)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let output = tmp.path().join("spooled.txt");
            let contest = Uuid::parse_str("0198b5cb-8344-780f-a6f0-14a148cc8d00").unwrap();
            let job = Uuid::parse_str("0198b5cb-8344-780f-a6f0-14a148cc8d01").unwrap();
            let ack = Arc::new(Mutex::new(Vec::new()));
            let state = TestState {
                id: job,
                ack: ack.clone(),
            };
            let app = Router::new()
                .route(
                    &format!("/api/contests/{contest}/print-jobs/claim"),
                    post(
                        |State(s): State<TestState>, headers: HeaderMap| async move {
                            assert_eq!(headers["authorization"], "Bearer print-secret");
                            ([("x-print-job-id", s.id.to_string())], "hello\nworld\n")
                        },
                    ),
                )
                .route(
                    &format!("/api/contests/{contest}/print-jobs/{job}/finish"),
                    post(
                        |State(s): State<TestState>,
                         headers: HeaderMap,
                         Json(payload): Json<serde_json::Value>| async move {
                            assert_eq!(headers["authorization"], "Bearer print-secret");
                            s.ack
                                .lock()
                                .unwrap()
                                .push(payload["printed"].as_bool().unwrap());
                            StatusCode::NO_CONTENT
                        },
                    ),
                )
                .with_state(state);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let agent = Agent {
                client: Client::builder().no_proxy().build().unwrap(),
                base,
                contest,
                token: "print-secret".into(),
                printer: Printer {
                    program: "tee".into(),
                    args: vec![output.clone().into_os_string()],
                    timeout: Duration::from_secs(3),
                },
            };
            assert!(matches!(agent.poll_one().await, Ok(Poll::Finished)));
            assert_eq!(std::fs::read(output).unwrap(), b"hello\nworld\n");
            assert_eq!(*ack.lock().unwrap(), vec![true]);
            server.abort();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn uncertain_job_stays_claimed_while_daemon_finishes_next_job() {
        use axum::{extract::Path, response::IntoResponse};
        use std::collections::VecDeque;
        use tokio::sync::oneshot;

        let tmp = tempfile::tempdir().unwrap();
        let spooled = tmp.path().join("spooled");
        let contest = Uuid::from_u128(1);
        let first = Uuid::from_u128(2);
        let second = Uuid::from_u128(3);
        let (ack_send, ack_recv) = oneshot::channel();
        struct QueueState {
            pending: VecDeque<(Uuid, &'static str)>,
            claims: Vec<Uuid>,
            acknowledgements: Vec<(Uuid, bool)>,
            shutdown: Option<oneshot::Sender<()>>,
        }
        type Queue = Arc<Mutex<QueueState>>;
        let state = Arc::new(Mutex::new(QueueState {
            pending: VecDeque::from([(first, "first"), (second, "second")]),
            claims: Vec::new(),
            acknowledgements: Vec::new(),
            shutdown: Some(ack_send),
        }));
        let app = Router::new()
            .route(
                &format!("/api/contests/{contest}/print-jobs/claim"),
                post(|State(queue): State<Queue>| async move {
                    let mut queue = queue.lock().unwrap();
                    if let Some((job, data)) = queue.pending.pop_front() {
                        queue.claims.push(job);
                        ([("x-print-job-id", job.to_string())], data).into_response()
                    } else {
                        StatusCode::NO_CONTENT.into_response()
                    }
                }),
            )
            .route(
                &format!("/api/contests/{contest}/print-jobs/{{id}}/finish"),
                post(
                    |State(queue): State<Queue>,
                     Path(id): Path<Uuid>,
                     Json(body): Json<serde_json::Value>| async move {
                        let mut queue = queue.lock().unwrap();
                        queue
                            .acknowledgements
                            .push((id, body["printed"].as_bool().unwrap()));
                        if let Some(done) = queue.shutdown.take() {
                            let _ = done.send(());
                        }
                        StatusCode::NO_CONTENT
                    },
                ),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let agent = Agent {
            client: Client::builder().no_proxy().build().unwrap(),
            base,
            contest,
            token: "print-secret".into(),
            printer: Printer {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    r#"job=$(cat); printf '%s\n' "$job" >> "$1"; [ "$job" != first ] || exec sleep 60"#.into(),
                    "spool".into(),
                    spooled.clone().into_os_string(),
                ],
                timeout: Duration::from_secs(1),
            },
        };
        tokio::time::timeout(Duration::from_secs(10), run(&agent, false, ack_recv))
            .await
            .unwrap()
            .unwrap();
        let observed = state.lock().unwrap();
        assert_eq!(observed.claims, [first, second]);
        assert_eq!(observed.acknowledgements, [(second, true)]);
        assert_eq!(std::fs::read(spooled).unwrap(), b"first\nsecond\n");
        server.abort();
    }
}
