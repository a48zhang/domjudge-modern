use bytes::Bytes;
use domjudge_tunnel::{ALPN, Venue, serve_connector};
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use iroh::{
    Endpoint, EndpointAddr, RelayUrl, SecretKey, TransportAddr,
    dns::DnsResolver,
    endpoint::{RelayMode, TransportAddrUsage, presets},
};
use iroh_relay::{
    client::{ClientBuilder, ConnectError},
    protos::handshake,
    tls::{CaTlsConfig, default_provider},
};
use std::{
    collections::HashSet,
    convert::Infallible,
    env, fs,
    net::Ipv4Addr,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

struct RelayProcess(Child);
impl Drop for RelayProcess {
    fn drop(&mut self) {
        let group = format!("-{}", self.0.id());
        let _ = Command::new("kill").args(["-TERM", "--", &group]).status();
        let _ = self.0.wait();
    }
}

#[tokio::test]
#[ignore = "requires the loopback relay CLI script with a private fixture CA"]
async fn upstream_cli_accepts_only_the_configured_ids_over_manual_tls() {
    let scratch = PathBuf::from(env::var_os("DJ_RELAY_CLI_FIXTURE").expect("relay CLI fixture"));
    let wrapper = env::var_os("DJ_TUNNEL_BIN").expect("built domjudge-tunnel wrapper");
    let relay_bin = env::var_os("DJ_IROH_RELAY_BIN").expect("official iroh-relay 1.6.0");
    let connector_key = SecretKey::generate();
    let venue_key = SecretKey::generate();
    let sockets = [
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
    ];
    let [http, https] = sockets.each_ref().map(|s| s.local_addr().unwrap());
    let relay_url: RelayUrl = format!("https://{https}/").parse().unwrap();
    let config = scratch.join("relay.toml");
    fs::write(
        &config,
        format!(
            r#"
http_bind_addr = "{http}"
access.allowlist = ["{}", "{}"]
relay_urls = ["{relay_url}"]
enable_quic_addr_discovery = false
enable_metrics = false
[tls]
https_bind_addr = "{https}"
cert_mode = "Manual"
manual_cert_path = "leaf.pem"
manual_key_path = "leaf.key"
"#,
            connector_key.public(),
            venue_key.public()
        ),
    )
    .unwrap();
    let output = fs::File::create(scratch.join("relay.log")).unwrap();
    let error = output.try_clone().unwrap();
    drop(sockets);
    let _relay = RelayProcess(
        Command::new("setsid")
            .arg(wrapper)
            .arg("relay")
            .env("DOJ_IROH_RELAY", relay_bin)
            .env("DOJ_RELAY_CONFIG", config)
            .current_dir(&scratch)
            .stdout(Stdio::from(output))
            .stderr(Stdio::from(error))
            .spawn()
            .unwrap(),
    );
    timeout(Duration::from_secs(8), async {
        while TcpStream::connect(https).await.is_err() {
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("relay did not start: {}", fs::read_to_string(scratch.join("relay.log")).unwrap()));
    let ca = CaTlsConfig::custom_roots([fs::read(scratch.join("ca.der")).unwrap().into()]);
    let stranger = ClientBuilder::new(relay_url.clone(), SecretKey::generate(), DnsResolver::new())
        .tls_client_config(ca.client_config(default_provider()).unwrap());
    let error = timeout(Duration::from_secs(8), stranger.connect()).await.unwrap().err();
    assert!(matches!(error, Some(ConnectError::Handshake { source: handshake::Error::ServerDeniedAuth { ref reason, .. }, .. }) if reason == "not authorized"), "{error:?}");
    println!("RELAY_CLI_AUTH_DENIED_UNLISTED_ID");
    let make = |key| {
        Endpoint::builder(presets::Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .clear_ip_transports()
            .ca_tls_config(ca.clone())
            .relay_mode(RelayMode::Custom(relay_url.clone().into()))
            .bind()
    };
    let (connector, venue) = tokio::try_join!(make(connector_key), make(venue_key)).unwrap();
    timeout(Duration::from_secs(15), async { tokio::join!(connector.online(), venue.online()) })
        .await
        .unwrap();
    let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let origin_task = tokio::spawn(async move {
        let (stream, _) = origin.accept().await.unwrap();
        let handler = service_fn(|request: Request<Incoming>| async move {
            assert_eq!(request.uri(), "/contest?relay=cli");
            assert_eq!(request.headers()["host"], "fixed.oj.local");
            Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"relay CLI fixed origin"))))
        });
        http1::Builder::new().serve_connection(TokioIo::new(stream), handler).await.unwrap()
    });
    let connector_task = tokio::spawn(serve_connector(connector.clone(), HashSet::from([venue.id()]), origin_addr));
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let local_addr = socket.local_addr().unwrap();
    let remote = EndpointAddr::new(connector.id()).with_relay_url(relay_url.clone());
    let venue_task = tokio::spawn(Venue::new(venue.clone(), remote, "fixed.oj.local".parse().unwrap()).serve(socket));
    let mut http = TcpStream::connect(local_addr).await.unwrap();
    http.write_all(b"GET /contest?relay=cli HTTP/1.1\r\nHost: venue.local\r\nConnection: close\r\n\r\n").await.unwrap();
    let mut response = String::new();
    timeout(Duration::from_secs(10), http.read_to_string(&mut response)).await.unwrap().unwrap();
    assert!(response.contains("200 OK") && response.ends_with("relay CLI fixed origin"), "{response}");
    let info = venue.remote_info(connector.id()).await.unwrap();
    let active: Vec<_> = info.addrs().filter(|a| matches!(a.usage(), TransportAddrUsage::Active)).collect();
    assert!(!active.is_empty() && active.iter().all(|a| matches!(a.addr(), TransportAddr::Relay(url) if url == &relay_url)), "{info:?}");
    println!("RELAY_CLI_MANUAL_TLS_FIXED_ORIGIN_OK");
    origin_task.await.unwrap();
    connector_task.abort();
    venue_task.abort();
    tokio::join!(venue.close(), connector.close());
}
