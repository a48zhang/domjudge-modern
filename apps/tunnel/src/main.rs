use anyhow::{Context, Result, bail, ensure};
use domjudge_tunnel::{UdpBind, Venue, endpoint_with_relays, serve_connector};
use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey};
use std::{collections::HashSet, env, net::SocketAddr};
use tokio::{net::TcpListener, process::Command};

fn required(name: &str) -> Result<String> {
    env::var(name).with_context(|| name.to_owned())
}

fn key() -> Result<SecretKey> {
    let encoded = required("DOJ_TUNNEL_SECRET_HEX")?;
    let raw = hex::decode(encoded.trim())?;
    let bytes: [u8; 32] = raw
        .try_into()
        .map_err(|_| anyhow::anyhow!("DOJ_TUNNEL_SECRET_HEX must encode 32 bytes"))?;
    Ok(SecretKey::from_bytes(&bytes))
}

fn list<T>(names: &[&str]) -> Result<Vec<T>>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let mut items = Vec::new();
    for name in names {
        if let Ok(value) = env::var(name) {
            items.extend(
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(|item| {
                        item.parse()
                            .map_err(|e| anyhow::anyhow!("invalid {name} entry: {e}"))
                    })
                    .collect::<Result<Vec<_>>>()?,
            );
        }
    }
    Ok(items)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let mode = env::args()
        .nth(1)
        .context("use keygen, connector, venue or relay")?;
    if mode == "keygen" {
        let key = SecretKey::generate();
        println!(
            "endpoint_id={}\nsecret_hex={}",
            key.public(),
            hex::encode(key.to_bytes())
        );
        return Ok(());
    }
    if mode == "relay" {
        let exe = env::var("DOJ_IROH_RELAY").unwrap_or_else(|_| "iroh-relay".into());
        let config = required("DOJ_RELAY_CONFIG")?;
        let status = Command::new(exe)
            .arg("--config-path")
            .arg(config)
            .kill_on_drop(true)
            .status()
            .await?;
        ensure!(status.success(), "iroh-relay exited: {status}");
        return Ok(());
    }

    let key = key()?;
    let binds: Vec<UdpBind> = list(&["DOJ_TUNNEL_BINDS", "DOJ_TUNNEL_BIND"])?;
    let relay_urls: Vec<RelayUrl> = list(&["DOJ_RELAY_URLS", "DOJ_RELAY_URL"])?;
    let ep = endpoint_with_relays(key, binds, relay_urls.clone()).await?;
    tracing::info!(endpoint=%ep.id(), "tunnel endpoint bound");
    match mode.as_str() {
        "connector" => {
            let peers = required("DOJ_VENUE_IDS")?
                .split(',')
                .map(|id| id.trim().parse())
                .collect::<Result<HashSet<EndpointId>, _>>()?;
            let origin = required("DOJ_ORIGIN_ADDR")?.parse()?;
            tokio::select! { result = serve_connector(ep.clone(), peers, origin) => result?, result = tokio::signal::ctrl_c() => result? }
        }
        "venue" => {
            let remote_id = required("DOJ_CONNECTOR_ID")?.parse()?;
            let mut remote = EndpointAddr::new(remote_id);
            for relay in relay_urls {
                remote = remote.with_relay_url(relay);
            }
            for ip in list::<SocketAddr>(&["DOJ_CONNECTOR_ADDRS", "DOJ_CONNECTOR_ADDR"])? {
                remote = remote.with_ip_addr(ip);
            }
            ensure!(
                !remote.addrs.is_empty(),
                "configure a relay URL or a direct connector address"
            );
            let host = required("DOJ_ORIGIN_HOST")?.parse()?;
            let listener = TcpListener::bind(required("DOJ_VENUE_LISTEN")?).await?;
            tracing::info!(listen=%listener.local_addr()?, "venue listening");
            let mut venue = Venue::new(ep.clone(), remote, host);
            if let Ok(path) = env::var("DOJ_ORIGIN_HEALTH_PATH") {
                venue = venue.with_origin_health(path.parse()?)?;
            }
            tokio::select! { result = venue.serve(listener) => result?, result = tokio::signal::ctrl_c() => result? }
        }
        _ => bail!("use keygen, connector, venue or relay"),
    }
    ep.close().await;
    Ok(())
}
