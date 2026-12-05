# Venue tunnel

Build with `cargo build -p domjudge-tunnel-app --release`. The
`domjudge-tunnel` executable has four commands:

- `keygen`: generate a dedicated peer identity for one connector or venue.
  Put its `secret_hex` in that peer's service secret, and only distribute
  its public `endpoint_id` to the opposite peer.
- `connector`: configure `DOJ_TUNNEL_SECRET_HEX`, `DOJ_ORIGIN_ADDR` (fixed
  TCP address of the local HTTP control plane), and comma-separated
  `DOJ_VENUE_IDS`. Only those authenticated venue endpoint IDs are accepted.
- `venue`: configure `DOJ_TUNNEL_SECRET_HEX`, `DOJ_CONNECTOR_ID`,
  `DOJ_ORIGIN_HOST` (upstream HTTP Host header), and `DOJ_VENUE_LISTEN`
  (judge venue's LAN HTTP address). Configure `DOJ_CONNECTOR_ADDR` for
  direct operation when a stable address is available.
- `relay`: run the upstream `iroh-relay` executable, configured with
  `DOJ_RELAY_CONFIG` (an operator-owned TOML file) and, optionally,
  `DOJ_IROH_RELAY` (the executable path).

The peers also accept `DOJ_TUNNEL_BIND` (omission uses iroh's default sockets) and
`DOJ_RELAY_URL` (self-hosted relay URL), on both ends. Egress to the relay and
direct UDP reachability are managed by iroh. Each LAN HTTP request has its
own bidirectional QUIC stream; uploads and SSE are forwarded without body
buffering. CONNECT, HTTP Upgrade, and application WebSockets are outside
this HTTP endpoint. The relay transport's own WebSockets are separate.

For an x86-64 Linux relay, use the pinned [iroh-relay 1.6.0 release][relay-release]
and stage its official musl archive without installation:

```bash
apps/tunnel/stage-relay-v1.6.0.sh \
  iroh-relay-v1.6.0-x86_64-unknown-linux-musl.tar.gz ./relay-bundle
```

Copy [the versioned template](relay-v1.6.0.toml.example) to a working
`relay.toml`. Replace the example DNS hostname in both `relay_urls` and
`tls.hostname`, set `tls.contact` to the operator email address (without
`mailto:`), and configure the actual connector and venue public EndpointIds.
Create the configured `tls.cert_dir` on persistent storage, writable by the
relay user; it stores the ACME state. A public DNS A/AAAA record must lead
to the relay's TCP 443 listener so upstream can complete TLS-ALPN-01. TCP 80
serves the separate HTTP listener. The example enables optional QUIC
address discovery on UDP 7842; setting `enable_quic_addr_discovery = false`
leaves the HTTPS relay enabled. Give the dedicated relay service user
permission to bind its configured ports through the deployment environment.
Do not pass `--dev` to the upstream CLI for a TLS deployment.

Start the packaged executable through the wrapper:

```bash
DOJ_IROH_RELAY="$PWD/relay-bundle/iroh-relay" \
DOJ_RELAY_CONFIG="$PWD/relay.toml" \
domjudge-tunnel relay
```

The template selects the Let's Encrypt production directory with
`tls.prod_tls = true`; `false` uses its staging directory. Staging certificates
are not publicly trusted. See the [loopback ACME configuration probe][relay-local]
for the validated template and its exact test scope.

[relay-release]: https://github.com/n0-computer/iroh/releases/expanded_assets/v1.6.0
[relay-local]: ../../conformance/tunnel/relay-cli.md

Place HTTP TLS termination for the venue LAN service in your existing
gateway. The module does not provision DNS or certificates for the venue. The
gateway locally caches bounded `/assets/` and PDF responses when the
origin declares them public with a freshness lifetime and the request carries
no credentials or range/conditional headers. For a DOMjudge origin,
production `/assets/` files are fresh for 60 seconds; a contest statement PDF
from the public view is fresh in the gateway for 5 seconds. The full request
path and query identify the entry, including the contest ID. The Team and
staff PDF routes remain `private, no-store`. Real-site direct/relay switching
and ACME are separate deployment tests.

## Two venue gateways

- Provision two independent hosts/LAN addresses and give them separate
  `DOJ_TUNNEL_SECRET_HEX` values. Add both public IDs to the connector's
  `DOJ_VENUE_IDS` and each relay's access list. Each gateway points to the
  same trusted `DOJ_CONNECTOR_ID` and HTTP origin Host.
- Bind each gateway to its LAN IP and port with `DOJ_VENUE_LISTEN`. Give them independent network uplinks if you need
  a venue uplink outage to be survivable. Supply a comma-separated
  `DOJ_RELAY_URLS` for multiple configured relay candidates and/or
  `DOJ_CONNECTOR_ADDRS` for multiple fixed direct IP endpoints of the
  same connector key. Singular names remain supported.
- For multiple UDP binds in one peer, use
  `DOJ_TUNNEL_BINDS=10.20.0.4:0@24,10.30.0.4:0@24`. The first listed
  interface per IP family is its default route; iroh uses destination
  prefixes for other routes. Interface addresses, route tables, and
  upstream egress are provided by the OS and site network.
- At the venue ingress, use the supplied [HAProxy example](haproxy-venue.cfg)
  or equivalent health-based active/standby routing. Its
  `GET /__venue/readyz` returns 204 only when a fresh HTTP probe traverses
  the authenticated tunnel and reaches the fixed contest origin; probe
  timeout is 3 seconds. The upstream probe path defaults to `/healthz`
  and can be set via `DOJ_ORIGIN_HEALTH_PATH`. The example has no request
  retries. Configure the venue ingress VIP/LAN DNS and its own redundancy
  with the site network; a single HAProxy process is a single ingress.
- A failing request is returned as failed; neither gateway nor this
  HAProxy example replays a submitted POST. Newly issued requests route
  to the healthy gateway after probe thresholds. An open SSE stream may
  disconnect when its gateway dies and is resumed by its client. The
  shared contest origin and connector remain common dependencies.

The loopback HA fixture exercises two real venue identities, two bound UDP
addresses, a direct address candidate that is unavailable, independent
end-to-end readiness probes, and a fresh POST to the standby after the
primary loses its tunnel. It also checks the count of a previously
consumed POST with a dropped response. It does not execute HAProxy,
provision a VIP, or reproduce real-site relay routing or an uplink outage.

## Local HTTPS relay acceptance

```bash
cargo test -p domjudge-tunnel --test relay
```

The fixture starts a real upstream iroh-relay on a loopback HTTPS listener,
with certificate verification against only its ephemeral test CA. It
disables direct UDP in both test endpoints and disables UDP on the relay,
forwards a venue HTTP request to the fixed origin, and checks that iroh
reports the configured relay as the only active transport. The fixture
makes no external connections. Public DNS/ACME, production uplink
failover between multiple relays, and path migration under packet loss
still require site acceptance.
