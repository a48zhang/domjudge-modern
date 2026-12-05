use anyhow::{Context, Result, ensure};
use domjudge_runner::{Blobs, HostSandboxInitError, Outcome, Runner, Sandbox, TaskKind, TaskPayload};
use reqwest::{Client, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{env, path::PathBuf, time::Duration};
use tokio::{
    task::JoinSet,
    time::{self, MissedTickBehavior},
};
use uuid::Uuid;

#[derive(Clone)]
struct Api {
    base: Url,
    token: String,
    worker_id: Uuid,
    http: Client,
}

#[derive(Debug, Deserialize)]
struct Lease {
    id: Uuid,
    kind: TaskKind,
    lease_epoch: i64,
    payload: TaskPayload,
}

#[derive(Serialize)]
struct Claim {
    worker_id: Uuid,
}

#[derive(Serialize)]
struct Attempt {
    worker_id: Uuid,
    lease_epoch: i64,
}

#[derive(Serialize)]
struct Completion {
    #[serde(flatten)]
    attempt: Attempt,
    #[serde(flatten)]
    outcome: Outcome,
}

impl Api {
    async fn post(&self, path: &str, body: &impl Serialize) -> Result<Response> {
        let response = self
            .http
            .post(self.base.join(path)?)
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await?;
        Ok(response)
    }

    async fn heartbeat(&self) -> Result<()> {
        self.post(
            &format!("api/judging/hosts/{}/heartbeat", self.worker_id),
            &(),
        )
        .await?
        .error_for_status()?;
        Ok(())
    }

    async fn claim(&self) -> Result<Option<Lease>> {
        let result = self
            .post(
                "api/judging/tasks/claim",
                &Claim {
                    worker_id: self.worker_id,
                },
            )
            .await?;
        if result.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        Ok(Some(result.error_for_status()?.json().await?))
    }

    fn attempt(&self, l: &Lease) -> Attempt {
        Attempt {
            worker_id: self.worker_id,
            lease_epoch: l.lease_epoch,
        }
    }

    async fn renew(&self, l: &Lease) -> Result<bool> {
        let r = self
            .post(
                &format!("api/judging/tasks/{}/renew", l.id),
                &self.attempt(l),
            )
            .await?;
        if r.status() == StatusCode::CONFLICT || r.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        r.error_for_status()?;
        Ok(true)
    }

    async fn complete(&self, l: &Lease, outcome: Outcome) -> Result<bool> {
        let r = self
            .post(
                &format!("api/judging/tasks/{}/result", l.id),
                &Completion {
                    attempt: self.attempt(l),
                    outcome,
                },
            )
            .await?;
        if r.status() == StatusCode::CONFLICT {
            return Ok(false);
        }
        r.error_for_status()?;
        Ok(true)
    }
}

async fn work(api: Api, runner: Runner, delay: Duration, renew: Duration) -> Result<()> {
    loop {
        let lease = match api.claim().await {
            Ok(Some(l)) => l,
            Ok(None) => {
                time::sleep(delay).await;
                continue;
            }
            Err(e) => {
                tracing::warn!(error = %e, "claim failed");
                time::sleep(delay).await;
                continue;
            }
        };
        let execution = runner.execute(lease.kind, &lease.payload);
        tokio::pin!(execution);
        let mut timer = time::interval_at(time::Instant::now() + renew, renew);
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let outcome = loop {
            tokio::select! {
                res = &mut execution => break Some(match res {
                    Ok(outcome) => outcome,
                    Err(e) => {
                        tracing::error!(task_id = %lease.id, error = %e, "task runner error");
                        let host_init = e.is::<HostSandboxInitError>();
                        Outcome {
                            verdict: "internal-error",
                            internal_error_scope: host_init.then_some("host"),
                            internal_error: Some(if host_init {
                                "judgehost could not initialize the isolate sandbox"
                            } else {
                                "runner could not complete its execution"
                            }.into()),
                            ..Outcome::default()
                        }
                    }
                }),
                _ = timer.tick() => match api.renew(&lease).await {
                    Ok(true) => {},
                    Ok(false) => {
                        tracing::info!(task_id=%lease.id, "lease no longer owned");
                        break None;
                    }
                    Err(e) => tracing::warn!(task_id=%lease.id, error=%e, "task renewal failed"),
                }
            }
        };
        if let Some(outcome) = outcome {
            match api.complete(&lease, outcome.clone()).await {
                Ok(true) => {}
                Ok(false) => tracing::info!(task_id=%lease.id, "result ignored for obsolete lease"),
                Err(e) => {
                    tracing::warn!(task_id=%lease.id, error=%e, "retrying task result");
                    time::sleep(delay).await;
                    if let Err(e) = api.complete(&lease, outcome).await {
                        tracing::error!(task_id=%lease.id, error=%e, "task result retry failed");
                    }
                }
            }
        }
    }
}

fn setting<T>(name: &str, default: T) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    match env::var(name) {
        Ok(value) => value.parse().with_context(|| name.to_owned()),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(e.into()),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let base = env::var("DOJ_SERVER_URL").context("DOJ_SERVER_URL")?;
    let api = Api {
        base: Url::parse(&format!("{}/", base.trim_end_matches('/')))?,
        token: env::var("DOJ_WORKER_TOKEN").context("DOJ_WORKER_TOKEN")?,
        worker_id: env::var("DOJ_WORKER_ID")
            .context("DOJ_WORKER_ID")?
            .parse()?,
        http: Client::builder().timeout(Duration::from_secs(10)).build()?,
    };
    let cache = PathBuf::from(
        env::var("DOJ_RUNNER_CACHE").unwrap_or_else(|_| "/var/cache/domjudge-runner".into()),
    );
    let blobs = Blobs::from_env(
        cache,
        setting("DOJ_CACHE_BYTES", 4 * 1024 * 1024 * 1024u64)?,
    )?;
    let jvm_cpu = match env::var("DOJ_JVM_CPU") {
        Ok(cpu) => Some(cpu.parse::<u32>().context("DOJ_JVM_CPU")?),
        Err(env::VarError::NotPresent) => None,
        Err(error) => return Err(error.into()),
    };
    let sandbox = Sandbox::new(
        PathBuf::from(env::var("DOJ_ISOLATE").unwrap_or_else(|_| "isolate".into())),
        env::var("DOJ_ISOLATE_CG_TIMING").as_deref() == Ok("1"),
        env::var("DOJ_CPUSET").ok(),
    )
    .with_jvm_cpu(jvm_cpu);
    let slots = setting("DOJ_RUNNER_SLOTS", 1u32)?;
    let box_base = setting("DOJ_BOX_ID_BASE", 0u32)?;
    let poll = setting("DOJ_POLL_MS", 750u64)?;
    let renew = setting("DOJ_RENEW_S", 5u64)?;
    ensure!(
        slots > 0
            && box_base.checked_add(slots.saturating_mul(2)).is_some()
            && poll > 0
            && renew > 0,
        "runner slots, polling and renewal intervals must be positive and box IDs in range"
    );
    let mut workers = JoinSet::new();
    let heartbeat_api = api.clone();
    workers.spawn(async move {
        let mut timer = time::interval(Duration::from_secs(15));
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            if let Err(e) = heartbeat_api.heartbeat().await {
                tracing::warn!(error=%e, "judgehost heartbeat failed");
            }
        }
    });
    for slot in 0..slots {
        let contestant_box = box_base + slot * 2;
        let checker_box = contestant_box + 1;
        let runner = Runner {
            sandbox: sandbox.clone(),
            blobs: blobs.clone(),
            contestant_box,
            checker_box,
        };
        workers.spawn(work(
            api.clone(),
            runner,
            Duration::from_millis(poll),
            Duration::from_secs(renew),
        ));
    }
    tokio::select! {
        result = workers.join_next() => {
            if let Some(done)=result { done??; }
        },
        result = tokio::signal::ctrl_c() => { result?; }
    }
    workers.abort_all();
    while workers.join_next().await.is_some() {}
    Ok(())
}
