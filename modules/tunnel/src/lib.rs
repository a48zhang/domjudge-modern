mod cache;

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode, Uri, body::Incoming, client::conn::http1 as client,
    header, server::conn::http1 as server, service::service_fn,
};
use hyper_util::rt::TokioIo;
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayUrl, SecretKey,
    endpoint::{Connection, RelayMode},
};
use std::{collections::HashSet, convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io,
    net::{TcpListener, TcpStream},
    sync::Mutex,
    time::timeout,
};

pub const ALPN: &[u8] = b"domjudge/venue-http/1";
pub const VENUE_READY: &str = "/__venue/readyz";
type ProxyBody = UnsyncBoxBody<Bytes, hyper::Error>;

pub async fn endpoint(
    key: SecretKey,
    bind: SocketAddr,
    relay: Option<RelayUrl>,
) -> Result<Endpoint> {
    endpoint_with_relays(
        key,
        [UdpBind {
            address: bind,
            prefix_len: None,
        }],
        relay,
    )
    .await
}

#[derive(Clone, Copy, Debug)]
pub struct UdpBind {
    pub address: SocketAddr,
    pub prefix_len: Option<u8>,
}

impl std::str::FromStr for UdpBind {
    type Err = anyhow::Error;
    fn from_str(text: &str) -> Result<Self> {
        let (addr, prefix_len) = match text.split_once('@') {
            Some((addr, prefix)) => (addr, Some(prefix.parse()?)),
            None => (text, None),
        };
        Ok(Self {
            address: addr.parse()?,
            prefix_len,
        })
    }
}

/// Adds fixed endpoint transport candidates. Iroh can negotiate a usable
/// path itself; application request bodies never get retried by the venue.
pub async fn endpoint_with_relays(
    key: SecretKey,
    binds: impl IntoIterator<Item = UdpBind>,
    relays: impl IntoIterator<Item = RelayUrl>,
) -> Result<Endpoint> {
    let relay_map: iroh::RelayMap = relays.into_iter().collect();
    let relay = if relay_map.is_empty() {
        RelayMode::Disabled
    } else {
        RelayMode::Custom(relay_map)
    };
    let mut builder = Endpoint::builder(iroh::endpoint::presets::Minimal)
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(relay);
    let binds: Vec<UdpBind> = binds.into_iter().collect();
    if !binds.is_empty() {
        builder = builder.clear_ip_transports();
        let counts = [
            binds.iter().filter(|b| b.address.is_ipv4()).count(),
            binds.iter().filter(|b| b.address.is_ipv6()).count(),
        ];
        let mut seen = [false; 2];
        let mut binding_plan = Vec::new();
        for bind in binds {
            let family = usize::from(bind.address.is_ipv6());
            let prefix = bind.prefix_len.unwrap_or_default();
            ensure!(
                counts[family] == 1 || prefix > 0,
                "multiple binds of one IP family must specify nonzero @prefix lengths"
            );
            let opts = iroh::endpoint::BindOpts::default()
                .set_prefix_len(prefix)
                .set_is_default_route(!seen[family]);
            binding_plan.push((bind.address, opts));
            seen[family] = true;
        }
        // Upstream's builder expects other binds before the first explicit
        // default route is inserted for a family.
        binding_plan.sort_by_key(|(_, opts)| opts.is_default_route());
        for (address, opts) in binding_plan {
            builder = builder.bind_addr_with_opts(address, opts)?;
        }
    }
    Ok(builder.bind().await?)
}

/// Terminates the authenticated tunnel and sends each request stream to a
/// single operator-configured origin. The peer cannot specify a destination.
pub async fn serve_connector(
    ep: Endpoint,
    venue_ids: HashSet<EndpointId>,
    origin: SocketAddr,
) -> Result<()> {
    ensure!(
        !venue_ids.is_empty(),
        "at least one venue identity is required"
    );
    let venue_ids = Arc::new(venue_ids);
    while let Some(incoming) = ep.accept().await {
        let ids = venue_ids.clone();
        tokio::spawn(async move {
            let connection = match incoming.await {
                Ok(value) => value,
                Err(e) => {
                    tracing::debug!(error=%e, "venue handshake failed");
                    return;
                }
            };
            if !ids.contains(&connection.remote_id()) {
                connection.close(1u32.into(), b"unknown venue");
                return;
            }
            while let Ok((send, recv)) = connection.accept_bi().await {
                tokio::spawn(async move {
                    let result = async {
                        let mut socket =
                            timeout(Duration::from_secs(5), TcpStream::connect(origin)).await??;
                        let mut stream = io::join(recv, send);
                        io::copy_bidirectional(&mut socket, &mut stream).await?;
                        Ok::<_, anyhow::Error>(())
                    }
                    .await;
                    if let Err(e) = result {
                        tracing::debug!(error=%e, "fixed-origin stream ended");
                    }
                });
            }
        });
    }
    Ok(())
}

#[derive(Clone)]
pub struct Venue {
    endpoint: Endpoint,
    remote: EndpointAddr,
    origin_host: header::HeaderValue,
    connection: Arc<Mutex<Option<Connection>>>,
    cache: Arc<Mutex<cache::Cache>>,
    origin_ready: Uri,
}

impl Venue {
    pub fn new(endpoint: Endpoint, remote: EndpointAddr, origin_host: header::HeaderValue) -> Self {
        Self {
            endpoint,
            remote,
            origin_host,
            connection: Arc::new(Mutex::new(None)),
            cache: Arc::new(Mutex::new(cache::Cache::default())),
            origin_ready: Uri::from_static("/healthz"),
        }
    }

    pub fn with_origin_health(mut self, path: Uri) -> Result<Self> {
        ensure!(
            path.scheme().is_none()
                && path.authority().is_none()
                && path.path().starts_with('/')
                && path.path() != VENUE_READY,
            "origin health route must be a fixed absolute path without host"
        );
        self.origin_ready = path;
        Ok(self)
    }

    async fn connection(&self) -> Result<Connection> {
        let mut cached = self.connection.lock().await;
        if let Some(connection) = cached.as_ref().filter(|c| c.close_reason().is_none()) {
            return Ok(connection.clone());
        }
        let new = timeout(
            Duration::from_secs(10),
            self.endpoint.connect(self.remote.clone(), ALPN),
        )
        .await??;
        *cached = Some(new.clone());
        Ok(new)
    }

    async fn open_request<B>(&self) -> Result<client::SendRequest<B>>
    where
        B: hyper::body::Body + Send + 'static,
        B::Data: Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let connection = self.connection().await?;
        let (send, recv) = connection.open_bi().await?;
        let stream = TokioIo::new(io::join(recv, send));
        let (tx, conn) = client::handshake(stream).await?;
        tokio::spawn(async move {
            if let Err(e) = conn.await {
                tracing::debug!(error=%e,"origin HTTP connection ended");
            }
        });
        Ok(tx)
    }

    async fn readiness(&self) -> bool {
        let probe = async {
            let request = Request::get(self.origin_ready.clone())
                .header(header::HOST, self.origin_host.clone())
                .header(header::CONNECTION, "close")
                .body(Full::new(Bytes::new()))?;
            let mut tx = self.open_request().await?;
            Ok::<_, anyhow::Error>(tx.send_request(request).await?.status().is_success())
        };
        matches!(timeout(Duration::from_secs(3), probe).await, Ok(Ok(true)))
    }

    pub async fn serve(self, listener: TcpListener) -> Result<()> {
        loop {
            let (stream, _) = listener.accept().await?;
            let venue = self.clone();
            tokio::spawn(async move {
                let handler = service_fn(move |request| {
                    let venue = venue.clone();
                    async move { Ok::<_, Infallible>(venue.proxy(request).await) }
                });
                if let Err(e) = server::Builder::new()
                    .serve_connection(TokioIo::new(stream), handler)
                    .await
                {
                    tracing::debug!(error=%e, "venue HTTP connection ended");
                }
            });
        }
    }

    async fn proxy(&self, mut request: Request<Incoming>) -> Response<ProxyBody> {
        if request.uri().path() == VENUE_READY {
            if request.method() != Method::GET {
                return response(StatusCode::METHOD_NOT_ALLOWED, "");
            }
            return if self.readiness().await {
                response(StatusCode::NO_CONTENT, "")
            } else {
                response(StatusCode::SERVICE_UNAVAILABLE, "")
            };
        }
        // CONNECT or HTTP upgrades would turn the venue endpoint into a raw
        // tunnel. SSE and ordinary uploads remain streaming HTTP bodies.
        if request.method() == Method::CONNECT || request.headers().contains_key(header::UPGRADE) {
            return response(
                StatusCode::METHOD_NOT_ALLOWED,
                "HTTP upgrades are not supported",
            );
        }
        let cache_key = cache::key(&request);
        if let Some(key) = &cache_key
            && let Some(item) = self.cache.lock().await.get(key)
        {
            let mut response = Response::new(full_body(item.body.clone()));
            *response.headers_mut() = item.response_headers();
            return response;
        }
        let result = async {
            let path = request
                .uri()
                .path_and_query()
                .context("missing request target")?
                .clone();
            *request.uri_mut() = Uri::builder().path_and_query(path).build()?;
            remove_hop_headers(request.headers_mut());
            request
                .headers_mut()
                .insert(header::HOST, self.origin_host.clone());
            request.headers_mut().insert(
                header::CONNECTION,
                header::HeaderValue::from_static("close"),
            );
            // The connector and transport are selected before writing the
            // request. A failed response never replays an already sent body.
            let mut tx = self.open_request().await?;
            let mut result = tx.send_request(request).await?;
            remove_hop_headers(result.headers_mut());
            if let Some(key) = cache_key
                && let Some(mut item) = cache::Entry::new(&result)
            {
                let (parts, body) = result.into_parts();
                item.body = body.collect().await?.to_bytes();
                let response = Response::from_parts(parts, full_body(item.body.clone()));
                self.cache.lock().await.store(key, item);
                return Ok(response);
            }
            Ok::<_, anyhow::Error>(result.map(|body| body.boxed_unsync()))
        }
        .await;
        match result {
            Ok(value) => value,
            Err(e) => {
                tracing::warn!(error=%e, "venue request did not reach origin");
                response(StatusCode::BAD_GATEWAY, "Contest origin is unavailable")
            }
        }
    }
}

fn full_body(bytes: Bytes) -> ProxyBody {
    Full::new(bytes)
        .map_err(|never| match never {})
        .boxed_unsync()
}

fn response(status: StatusCode, text: &'static str) -> Response<ProxyBody> {
    let body = full_body(Bytes::from_static(text.as_bytes()));
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response
}

fn remove_hop_headers(headers: &mut header::HeaderMap) {
    let names: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| header::HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    for name in names {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}
