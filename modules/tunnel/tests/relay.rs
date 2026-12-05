use bytes::Bytes;
use domjudge_tunnel::{ALPN, Venue, serve_connector};
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use iroh::{
    Endpoint, EndpointAddr, RelayUrl, SecretKey, TransportAddr,
    endpoint::{RelayMode, TransportAddrUsage, presets},
};
use iroh_relay::{
    server::{CertConfig, RelayConfig, RelayUrls, Server, ServerConfig, TlsConfig, testing},
    tls::CaTlsConfig,
};
use std::{collections::HashSet, convert::Infallible, net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

#[tokio::test]
async fn forwards_fixed_origin_over_local_https_relay_without_direct_udp() {
    let (certificates, tls) = testing::self_signed_tls_certs_and_config();
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let relay_url: RelayUrl = format!("https://{}", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.tls = Some(
        TlsConfig::from_https_listener(listener, CertConfig::Manual { server_config: tls })
            .unwrap(),
    );
    relay.relay_urls = Some(RelayUrls::new([relay_url.clone()]).unwrap());
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    // Disable the relay's UDP address-discovery transport as well. Only the
    // TCP TLS listener can carry traffic to this relay.
    config.quic = None;
    let relay = Server::spawn(config).await.unwrap();

    let make = || {
        Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::generate())
            .alpns(vec![ALPN.to_vec()])
            .clear_ip_transports()
            .ca_tls_config(CaTlsConfig::custom_roots(certificates.clone()))
            .relay_mode(RelayMode::Custom(relay_url.clone().into()))
            .bind()
    };
    let (connector, venue) = tokio::try_join!(make(), make()).unwrap();
    assert!(connector.bound_sockets().is_empty());
    assert!(venue.bound_sockets().is_empty());
    timeout(Duration::from_secs(15), async {
        tokio::join!(connector.online(), venue.online())
    })
    .await
    .unwrap();

    let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let origin_task = tokio::spawn(async move {
        let (stream, _) = origin.accept().await.unwrap();
        let handler = service_fn(|request: Request<Incoming>| async move {
            assert_eq!(request.uri(), "/contest?mode=relay");
            assert_eq!(request.headers()["host"], "fixed.oj.local");
            Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(
                b"relay request received",
            ))))
        });
        http1::Builder::new()
            .serve_connection(TokioIo::new(stream), handler)
            .await
            .unwrap();
    });
    let connector_task = tokio::spawn(serve_connector(
        connector.clone(),
        HashSet::from([venue.id()]),
        origin_addr,
    ));
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let local_addr = socket.local_addr().unwrap();
    let remote = EndpointAddr::new(connector.id()).with_relay_url(relay_url.clone());
    let venue_task = tokio::spawn(
        Venue::new(venue.clone(), remote, "fixed.oj.local".parse().unwrap()).serve(socket),
    );

    let mut client = TcpStream::connect(local_addr).await.unwrap();
    client
        .write_all(
            b"GET /contest?mode=relay HTTP/1.1\r\nHost: venue.local\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
    let mut response = String::new();
    timeout(
        Duration::from_secs(10),
        client.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        response.contains("200 OK") && response.ends_with("relay request received"),
        "{response}"
    );

    let info = venue
        .remote_info(connector.id())
        .await
        .expect("active connector route");
    let active: Vec<_> = info
        .addrs()
        .filter(|addr| matches!(addr.usage(), TransportAddrUsage::Active))
        .collect();
    assert!(!active.is_empty(), "{info:?}");
    assert!(
        active
            .iter()
            .all(|addr| matches!(addr.addr(), TransportAddr::Relay(url) if url == &relay_url)),
        "{info:?}"
    );
    origin_task.await.unwrap();
    venue_task.abort();
    connector_task.abort();
    tokio::join!(venue.close(), connector.close());
    relay.shutdown().await.unwrap();
}
