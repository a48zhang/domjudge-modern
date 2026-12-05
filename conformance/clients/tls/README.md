# Resolver HTTPS/WSS loopback front

The TLS front binds only 127.0.0.1, uses a new one-day CA and certificate
for DNS name `localhost`, and forwards to one fixed local CDS port.
It passes HTTP and Upgrade headers and credentials through without
modifying or logging them. It does not provision public certificates or
configure a production proxy.

```sh
./conformance/clients/run-resolver-remote.sh self-test
```

The isolated self-test uses no CDS, Java or network services beyond localhost.
The independent Python client verifies the test CA and hostname, verifies
that the wrong hostname and unknown CA fail, and verifies HTTP 101,
the WebSocket acceptance digest and forwarded handshake fields. The
synthetic upstream also checks receipt of a masked client close frame.

For a real disposable CDS listening on loopback, configure the
presentation identity and use its supported route and role:

```sh
export DJ_REMOTE_CDS_PORT=39182
export DJ_REMOTE_WS_USER=presenter-fixture
# Set DJ_REMOTE_WS_PASSWORD from the disposable presentation credentials.
export DJ_REMOTE_WS_PATH='/presentation/ws?name=Fixture&uid=01020304&role=presAdmin&version=1.0'
./conformance/clients/run-resolver-remote.sh probe
```

For a presentation driver and official client sharing one front, run
`hold` in the same test network namespace with `DJ_REMOTE_TLS_READY_FILE`
set to an unused local path. The file contains the front port on line one
and CA file path on line two while the wrapper is running. Dial the API
at `https://localhost:<port>` and use that CA path for independent clients.
The public certificate is deleted when the front stops; the optional
ready file is diagnostic metadata, not a credential.

`native` launches the supplied `ICPC_RESOLVER_SH` on an already running
isolated graphical display. Provide `DJ_REMOTE_RESOLVER_USER`,
`DJ_REMOTE_RESOLVER_PASSWORD`, and optionally `DJ_REMOTE_CONTEST_ID`
(default `icpc-fixture`). `DJ_REMOTE_NATIVE_ROLE` defaults to `--client`
and also accepts `--presenter`. This mode additionally needs `keytool`
and `setsid`, and supplies a test-only Java trust store. Resolver 2.5.1082
uses a permissive presentation trust manager; seeing it connect does not
prove hostname or certificate validation. The separate Python probe
provides that evidence. A passing 101 alone does not prove native display
control or presentation command execution.

## Two official native clients and one presenter click

Start the disposable core and CDS with the existing
`conformance/icpc-fixture.sql` and `conformance/clients/resolver-fixture.sql`
fixtures. Set `CDS_RESTRICTED_SOURCE` to the core CCS endpoint with an
authorized reader. Configure `CDS_ADMIN_TOKEN` and a distinct
`CDS_PRESENTATION_TOKEN`. The fixture must have one presenter and no
other display clients.

```sh
export DJ_REMOTE_CDS_PORT=39182
export ICPC_RESOLVER_SH=/absolute/path/resolver.sh
export Xvfb_BIN=/absolute/path/Xvfb
export DJ_RESOLVER_ARTIFACTS=/absolute/path/new-native-pair-run
# Use the disposable CDS admin token for these two variables:
# DJ_REMOTE_PRESENTER_PASSWORD and DJ_REMOTE_READ_PASSWORD.
# Set DJ_REMOTE_DISPLAY_PASSWORD to the disposable presentation token.
./conformance/clients/tls/native-pair.sh
```

Use the verified official Resolver version with a headful JRE. The script
also requires `xdpyinfo`, `xwininfo`, `libX11.so.6` and
`libXtst.so.6`. It starts two isolated Xvfb displays (104 and 105 by
default) and launches distinct presenter and display usernames.
The presenter must see the display in its WebSocket membership list.
One X11 mouse click must produce an increased `resolve-info.clicks`
value through the independently verified HTTPS route and a subsequent
native display movement trace. The evidence directory retains only
the trust result, before/after JSON, and filtered trace lines.
