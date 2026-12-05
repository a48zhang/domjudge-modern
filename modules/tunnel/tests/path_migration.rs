// Copy to modules/tunnel/tests/path_migration.rs and use only in an offline guest.
use domjudge_tunnel::{ALPN, serve_connector};
use iroh::{Endpoint, EndpointAddr, RelayUrl, SecretKey, TransportAddr, endpoint::{Connection, RelayMode, presets}};
use iroh_relay::{server::{CertConfig, RelayConfig, RelayUrls, Server, ServerConfig, TlsConfig, testing}, tls::CaTlsConfig};
use std::{collections::HashSet, net::{Ipv4Addr, Ipv6Addr}, process::Command, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, net::TcpListener, sync::mpsc, time::{interval, sleep, timeout}};

const VENUE: u16 = 41321;
const CONNECTOR: u16 = 41322;

struct Filter(std::ffi::OsString);
impl Filter {
    fn run(&self, arg: &str) -> String {
        let out = Command::new(&self.0).arg(arg).output().unwrap();
        assert!(out.status.success(), "{arg}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }
}
impl Drop for Filter {
    fn drop(&mut self) { let _ = Command::new(&self.0).arg("off").output(); }
}

async fn selected(c: &Connection, phase: &str, predicate: impl Fn(&TransportAddr)->bool) {
    timeout(Duration::from_secs(45), async {
        loop {
            assert!(c.close_reason().is_none(), "{phase}");
            if c.paths().iter().any(|p| p.is_selected() && predicate(p.remote_addr())) {
                println!("SELECTED {phase}");
                break;
            }
            sleep(Duration::from_millis(75)).await;
        }
    }).await.unwrap_or_else(|_| panic!("path timeout: {phase}"));
}

#[tokio::test]
#[ignore = "needs the isolated guest's IPv6 UDP filter"]
async fn same_connection_and_sse_stream_migrate_to_https_and_back() {
    let filter = Filter(std::env::var_os("DOJ_TUNNEL_GUEST_FILTER").expect("guest filter"));
    filter.run("off");
    let (certificates, tls) = testing::self_signed_tls_certs_and_config();
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url: RelayUrl = format!("https://{}", listener.local_addr().unwrap()).parse().unwrap();
    let mut config = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    config.tls = Some(TlsConfig::from_https_listener(listener, CertConfig::Manual {server_config: tls}).unwrap());
    config.relay_urls = Some(RelayUrls::new([url.clone()]).unwrap());
    let mut settings = ServerConfig::default();
    settings.relay = Some(config);
    settings.quic = None;
    let relay = Server::spawn(settings).await.unwrap();
    let make = |port| Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::generate()).alpns(vec![ALPN.to_vec()])
        .clear_ip_transports().bind_addr((Ipv6Addr::LOCALHOST,port)).unwrap()
        .ca_tls_config(CaTlsConfig::custom_roots(certificates.clone()))
        .relay_mode(RelayMode::Custom(url.clone().into())).bind();
    let (venue, connector) = tokio::try_join!(make(VENUE), make(CONNECTOR)).unwrap();
    timeout(Duration::from_secs(15), async { tokio::join!(venue.online(), connector.online()) }).await.unwrap();

    let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let (markers, mut commands) = mpsc::channel::<&'static str>(1);
    let origin_task = tokio::spawn(async move {
        let (socket, _) = origin.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        assert_eq!(line, "GET /events HTTP/1.1\r\n");
        loop {
            line.clear();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" { break; }
        }
        socket.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut heartbeat = interval(Duration::from_millis(200));
        loop {
            tokio::select! {
                _ = heartbeat.tick() => socket.get_mut().write_all(b": keepalive\n\n").await.unwrap(),
                marker = commands.recv() => match marker {
                    Some(marker) => socket.get_mut().write_all(format!("data: {marker}\n\n").as_bytes()).await.unwrap(),
                    None => break,
                },
            }
        }
    });
    let bridge = tokio::spawn(serve_connector(connector.clone(), HashSet::from([venue.id()]), origin_addr));
    let target = EndpointAddr::new(connector.id())
        .with_ip_addr((Ipv6Addr::LOCALHOST, CONNECTOR).into()).with_relay_url(url.clone());
    let c = timeout(Duration::from_secs(15), venue.connect(target, ALPN)).await.unwrap().unwrap();
    let id = c.stable_id();
    let (mut send, recv) = c.open_bi().await.unwrap();
    send.write_all(b"GET /events HTTP/1.1\r\nHost: fixed.oj.local\r\n\r\n").await.unwrap();
    let mut lines = BufReader::new(recv).lines();
    assert_eq!(timeout(Duration::from_secs(10), lines.next_line()).await.unwrap().unwrap().unwrap(), "HTTP/1.1 200 OK");

    for phase in ["direct", "relay", "restored"] {
        if phase == "relay" {
            filter.run("on");
            selected(&c, phase, |a| matches!(a, TransportAddr::Relay(r) if r == &url)).await;
            let counts = filter.run("count");
            assert!(counts.split_whitespace().any(|n| n.parse::<u64>().is_ok_and(|n| n>0)), "{counts}");
        } else {
            if phase == "restored" { filter.run("off"); }
            selected(&c, phase, |a| matches!(a, TransportAddr::Ip(ip) if ip.is_ipv6() && ip.port()==CONNECTOR)).await;
        }
        markers.send(phase).await.unwrap();
        timeout(Duration::from_secs(10), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if line == format!("data: {phase}") { return; }
            }
            panic!("persistent SSE ended before {phase}");
        }).await.unwrap();
        assert_eq!(c.stable_id(), id);
        println!("SAME_CONNECTION_SSE {phase}");
    }
    drop(markers);
    origin_task.await.unwrap();
    bridge.abort();
    tokio::join!(venue.close(), connector.close());
    relay.shutdown().await.unwrap();
}
