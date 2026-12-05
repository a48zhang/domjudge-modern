use domjudge_tunnel::{Venue, endpoint, endpoint_with_relays, serve_connector};
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, StatusCode, body::Incoming};
use hyper_util::rt::TokioIo;
use iroh::{EndpointAddr, SecretKey};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::{self, Write},
    net::SocketAddr,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Duration, sleep, timeout},
};

const HEALTH: &str = "GET /__venue/readyz HTTP/1.1\r\nHost: lan.local\r\nConnection: close\r\n\r\n";

async fn try_roundtrip(addr: SocketAddr, request: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect(addr).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut output = String::new();
    timeout(Duration::from_secs(12), stream.read_to_string(&mut output))
        .await
        .map_err(|e| io::Error::new(io::ErrorKind::TimedOut, e))??;
    Ok(output)
}

async fn roundtrip(addr: SocketAddr, request: &str) -> String {
    try_roundtrip(addr, request).await.unwrap()
}

struct Haproxy(Child);

impl Haproxy {
    fn start(binary: &OsStr, frontend: SocketAddr, active: SocketAddr, backup: SocketAddr) -> Self {
        let mut config = include_str!("../../../apps/tunnel/haproxy-venue.cfg")
            .replace("192.0.2.10:8080", &frontend.to_string())
            .replace("192.0.2.11:8080", &active.to_string())
            .replace("192.0.2.12:8080", &backup.to_string());
        // Observe HAProxy's selected backend without changing routing, checks or retries.
        config.push_str("\n    http-response set-header X-Fixture-Backend %[srv_name]\n");
        let child = Command::new(binary)
            .args(["-db", "-f", "/dev/stdin"])
            .stdin(Stdio::piped())
            .spawn()
            .expect("launch pinned local HAProxy binary");
        let mut process = Self(child);
        process
            .0
            .stdin
            .take()
            .unwrap()
            .write_all(config.as_bytes())
            .unwrap();
        process
    }
}

impl Drop for Haproxy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn selected(response: &str, backend: &str) -> bool {
    let expected = format!("x-fixture-backend: {backend}");
    response
        .lines()
        .any(|line| line.eq_ignore_ascii_case(&expected))
}

async fn wait_for_backend(addr: SocketAddr, backend: &str) {
    timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(response) = try_roundtrip(addr, HEALTH).await {
                if response.contains("204 No Content") && selected(&response, backend) {
                    break;
                }
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("HAProxy did not serve a ready {backend} at {addr}"));
}

#[tokio::test]
async fn standby_is_ready_and_new_posts_are_not_replays_after_primary_loss() {
    exercise(None).await;
}

#[tokio::test]
#[ignore = "requires the pinned local HAProxy binary via DJ_HAPROXY"]
async fn haproxy_listener_switches_to_ready_backup_without_replaying_a_consumed_post() {
    let binary = std::env::var_os("DJ_HAPROXY").expect("set DJ_HAPROXY to the HAProxy executable");
    exercise(Some(&binary)).await;
}

async fn exercise(haproxy: Option<&OsStr>) {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let first_received = Arc::new(AtomicUsize::new(0));
    let next_received = Arc::new(AtomicUsize::new(0));
    let first_call = first_received.clone();
    let next_call = next_received.clone();
    let upstream = tokio::spawn(async move {
        loop {
            let (socket, _) = origin.accept().await.unwrap();
            let first = first_call.clone();
            let next = next_call.clone();
            tokio::spawn(async move {
                let handler = hyper::service::service_fn(move |request: Request<Incoming>| {
                    let first = first.clone();
                    let next = next.clone();
                    async move {
                        if request.uri().path() == "/healthz" {
                            return Ok::<_, io::Error>(
                                Response::builder()
                                    .status(StatusCode::NO_CONTENT)
                                    .body(Full::new(bytes::Bytes::new()))
                                    .unwrap(),
                            );
                        }
                        let bytes = request.collect().await.unwrap().to_bytes();
                        if bytes == "first" {
                            first.fetch_add(1, Ordering::SeqCst);
                            return Err(io::Error::other(
                                "fixture closes connection after consuming the POST",
                            ));
                        }
                        assert_eq!(bytes, "other");
                        next.fetch_add(1, Ordering::SeqCst);
                        Ok(Response::builder()
                            .status(StatusCode::NO_CONTENT)
                            .body(Full::new(bytes::Bytes::new()))
                            .unwrap())
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), handler)
                    .await;
            });
        }
    });
    let connector = endpoint_with_relays(
        SecretKey::generate(),
        [
            "127.0.0.1:0@32".parse().unwrap(),
            "127.0.0.2:0@32".parse().unwrap(),
        ],
        [],
    )
    .await
    .unwrap();
    assert_eq!(connector.bound_sockets().len(), 2);
    let primary = endpoint(SecretKey::generate(), "127.0.0.1:0".parse().unwrap(), None)
        .await
        .unwrap();
    let standby = endpoint(SecretKey::generate(), "127.0.0.1:0".parse().unwrap(), None)
        .await
        .unwrap();
    let connector_task = tokio::spawn(serve_connector(
        connector.clone(),
        HashSet::from([primary.id(), standby.id()]),
        origin_addr,
    ));
    let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let standby_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let standby_addr = standby_listener.local_addr().unwrap();
    let remote = EndpointAddr::new(connector.id())
        .with_ip_addr("127.0.0.1:1".parse().unwrap())
        .with_ip_addr(connector.bound_sockets()[0]);
    let a = tokio::spawn(
        Venue::new(primary.clone(), remote.clone(), "oj.local".parse().unwrap())
            .serve(primary_listener),
    );
    let b = tokio::spawn(
        Venue::new(standby.clone(), remote, "oj.local".parse().unwrap()).serve(standby_listener),
    );
    assert!(
        roundtrip(primary_addr, HEALTH)
            .await
            .contains("204 No Content")
    );
    assert!(
        roundtrip(standby_addr, HEALTH)
            .await
            .contains("204 No Content")
    );
    let frontend = if let Some(binary) = haproxy {
        let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = reservation.local_addr().unwrap();
        drop(reservation);
        let process = Haproxy::start(binary, addr, primary_addr, standby_addr);
        wait_for_backend(addr, "venue_a").await;
        Some((process, addr))
    } else {
        None
    };
    let first = "POST /submit HTTP/1.1\r\nHost: lan.local\r\nConnection: close\r\nContent-Length: 5\r\n\r\nfirst";
    let failed = roundtrip(
        frontend.as_ref().map_or(primary_addr, |(_, addr)| *addr),
        first,
    )
    .await;
    assert!(failed.contains("502 Bad Gateway"), "{failed}");
    if frontend.is_some() {
        assert!(selected(&failed, "venue_a"), "{failed}");
    }
    assert_eq!(first_received.load(Ordering::SeqCst), 1);
    primary.close().await;
    assert!(
        roundtrip(primary_addr, HEALTH)
            .await
            .contains("503 Service Unavailable")
    );
    assert!(
        roundtrip(standby_addr, HEALTH)
            .await
            .contains("204 No Content")
    );
    if let Some((_, addr)) = &frontend {
        wait_for_backend(*addr, "venue_b").await;
    }
    let new = "POST /submit HTTP/1.1\r\nHost: lan.local\r\nConnection: close\r\nContent-Length: 5\r\n\r\nother";
    let accepted = roundtrip(
        frontend.as_ref().map_or(standby_addr, |(_, addr)| *addr),
        new,
    )
    .await;
    assert!(accepted.contains("204 No Content"), "{accepted}");
    assert_eq!(first_received.load(Ordering::SeqCst), 1);
    assert_eq!(next_received.load(Ordering::SeqCst), 1);
    if let Some((_, addr)) = &frontend {
        assert!(selected(&accepted, "venue_b"), "{accepted}");
        println!(
            "HAPROXY_SAME_LISTENER {addr} first=venue_a:502 backup=venue_b:204 consumed=1 new=1"
        );
    }
    a.abort();
    b.abort();
    connector_task.abort();
    upstream.abort();
    standby.close().await;
    connector.close().await;
}
