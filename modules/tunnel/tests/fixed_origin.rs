use domjudge_tunnel::{Venue, endpoint, serve_connector};
use hyper_util::rt::TokioIo;
use iroh::{EndpointAddr, SecretKey};
use std::collections::HashSet;

const STATEMENT: &str = "/api/problems/01a20000-0000-7000-8000-000000000001/materials/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Duration, timeout},
};

#[tokio::test]
async fn forwards_http_post_to_one_authenticated_origin() {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let origin_task = tokio::spawn(async move {
        for _ in 0..6 {
            let (socket, _) = origin.accept().await.unwrap();
            let handler = hyper::service::service_fn(
                |request: hyper::Request<hyper::body::Incoming>| async move {
                    use http_body_util::BodyExt;
                    if request.uri().path() == "/assets/logo.svg" {
                        let response = hyper::Response::builder()
                            .header("Cache-Control", "public, max-age=60")
                            .body(http_body_util::Full::new(bytes::Bytes::from_static(
                                b"public asset",
                            )))
                            .unwrap();
                        return Ok::<_, std::convert::Infallible>(response);
                    }
                    if request.uri().path() == STATEMENT {
                        let shared = request.uri().query()
                            == Some("contest_id=one&public_only=true")
                            && !request.headers().contains_key("authorization");
                        let (control, body) = if shared {
                            ("public, max-age=0, s-maxage=5", b"public PDF".as_slice())
                        } else {
                            ("private, no-store", b"private PDF".as_slice())
                        };
                        let response = hyper::Response::builder()
                            .header("Content-Type", "application/pdf")
                            .header("Cache-Control", control)
                            .body(http_body_util::Full::new(bytes::Bytes::from_static(body)))
                            .unwrap();
                        return Ok::<_, std::convert::Infallible>(response);
                    }
                    assert_eq!(request.uri(), "/submit?contest=3");
                    assert_eq!(request.headers()["host"], "oj.local");
                    assert!(!request.headers().contains_key("x-remove"));
                    let bytes = request.collect().await.unwrap().to_bytes();
                    assert_eq!(bytes, "sample");
                    Ok::<_, std::convert::Infallible>(hyper::Response::new(
                        http_body_util::Full::new(bytes::Bytes::from_static(b"received")),
                    ))
                },
            );
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(socket), handler)
                .await
                .unwrap();
        }
    });

    let connector = endpoint(SecretKey::generate(), "127.0.0.1:0".parse().unwrap(), None)
        .await
        .unwrap();
    let venue = endpoint(SecretKey::generate(), "127.0.0.1:0".parse().unwrap(), None)
        .await
        .unwrap();
    let connector_task = tokio::spawn(serve_connector(
        connector.clone(),
        HashSet::from([venue.id()]),
        origin_addr,
    ));
    let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_addr = local.local_addr().unwrap();
    let remote: EndpointAddr = connector.addr();
    let venue_task =
        tokio::spawn(Venue::new(venue.clone(), remote, "oj.local".parse().unwrap()).serve(local));
    let mut http = TcpStream::connect(local_addr).await.unwrap();
    http.write_all(b"POST /submit?contest=3 HTTP/1.1\r\nHost: venue.local\r\nConnection: close, x-remove\r\nX-Remove: data\r\nContent-Length: 6\r\n\r\nsample").await.unwrap();
    let mut output = String::new();
    timeout(Duration::from_secs(20), http.read_to_string(&mut output))
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.contains("200 OK") && output.ends_with("received"),
        "{output}"
    );
    for index in 0..2 {
        let mut socket = TcpStream::connect(local_addr).await.unwrap();
        socket
            .write_all(
                b"GET /assets/logo.svg HTTP/1.1\r\nHost: venue.local\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        let mut output = String::new();
        timeout(Duration::from_secs(20), socket.read_to_string(&mut output))
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.contains("200 OK") && output.ends_with("public asset"),
            "{output}"
        );
        if index == 1 {
            assert!(output.to_ascii_lowercase().contains("age: 0"));
        }
    }
    for (query, authorization, cached, body) in [
        ("contest_id=one&public_only=true", "", false, "public PDF"),
        ("contest_id=one&public_only=true", "", true, "public PDF"),
        (
            "contest_id=one&public_only=true",
            "Authorization: Bearer fixture\r\n",
            false,
            "private PDF",
        ),
        ("contest_id=two&public_only=true", "", false, "private PDF"),
        ("contest_id=two&public_only=true", "", false, "private PDF"),
    ] {
        let mut socket = TcpStream::connect(local_addr).await.unwrap();
        let input = format!(
            "GET {STATEMENT}?{query} HTTP/1.1\r\nHost: venue.local\r\n{authorization}Connection: close\r\n\r\n"
        );
        socket.write_all(input.as_bytes()).await.unwrap();
        let mut output = String::new();
        timeout(Duration::from_secs(20), socket.read_to_string(&mut output))
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.contains("200 OK") && output.ends_with(body),
            "{output}"
        );
        assert_eq!(
            output.to_ascii_lowercase().contains("\r\nage: "),
            cached,
            "{output}"
        );
    }
    origin_task.await.unwrap();
    venue_task.abort();
    connector_task.abort();
    venue.close().await;
    connector.close().await;
}
