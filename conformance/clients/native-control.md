# ICPC Tools native remote controls

## Evidence

Java clients and reference CDS below are from [ICPC Tools v2.5.1082](https://github.com/icpctools/icpctools/tree/v2.5.1082), the exact generation used by the standalone Resolver acceptance. Inspection used the tag source archive (SHA-256 `bdf9727d62af02ba214e119f3b3da6253068c21b31a4ffa05cd5b46c913fac94`). The unmodified standalone Resolver rendered the fixture via core CCS and CDS in the separate `run-resolver.sh` run. A plain-HTTP remote probe successfully read/rendered the contest and failed its TLS handshake on WSS. Neither result verifies remote control.

## Native WebSocket

- REST-backed Java clients connect to `wss://<REST host>:<same port>/presentation/ws`; the REST contest path is discarded. The Presentation Admin receives the CDS origin URL directly. Pin both paths to the same HTTPS origin at the proxy. Forward an ordinary WebSocket upgrade and its `Authorization: Basic …` header.
- Query fields: `name` (URL-encoded), `uid` (unsigned 32-bit hexadecimal string without `0x`, nonzero), `role`, `version=1.0`. Role hints: Resolver `--presenter` sends `presAdmin`, Resolver `--client` sends `staff`, Presentation Admin sends `admin`, Presentation Client requests `!admin`. Determine privileges from the authenticated principal and its contest scope. Treat the hint as a compatibility requirement, not credentials.
- Upstream UIDs hash username, client type, hostname and local IP. A different display name by itself does not prevent simultaneous same-type clients on one machine from colliding. Use distinct disposable usernames. Reconnect restores current presentation properties and updates the list of connected clients.
- Messages are JSON text frames. Send application-level `{"type":"ping"}` immediately and periodically below the upstream 60 s idle limit; optional `time_delta` is an integer milliseconds offset. Client replies `{"type":"ping","time":<epoch milliseconds>}`. This is separate from RFC 6455 ping/pong.
- The client introduces itself with `info`: `source` is its UID in hex, with `client.type`, `version`, optional `contest.ids` array, `displays` array (width, height, refresh), and later presentation state/thumbnail updates. Send authorized controllers `{"type":"clients","clients":[{"uid":"2a","name":"Fixture display",…}]}` on connect, metadata change and disconnect. Bind each update to its socket principal.
- A controller sends `{"type":"properties","clients":["2a"],"props":{"<property>":"<value>"}}`; receivers consume `{"type":"properties","props":{…}}`. Apply targeting to the controller's authorized clients. The Resolver's active contest property is `org.icpc.tools.presentation.contest.resolver.ui` with the external contest ID as value. It is sent again when the client list changes. This property selects the contest UI; it does not advance the reveal.

Sources: [BasicClient](https://github.com/icpctools/icpctools/blob/v2.5.1082/PresCore/src/org/icpc/tools/client/core/BasicClient.java), [PresentationWebSocket](https://github.com/icpctools/icpctools/blob/v2.5.1082/CDS/src/org/icpc/tools/cds/presentations/PresentationWebSocket.java), [PresentationServer](https://github.com/icpctools/icpctools/blob/v2.5.1082/CDS/src/org/icpc/tools/cds/presentations/PresentationServer.java), [Resolver](https://github.com/icpctools/icpctools/blob/v2.5.1082/Resolver/src/org/icpc/tools/resolver/Resolver.java#L241-L320).

## Resolver synchronization also requires an HTTP write

- The presenter uses Basic Auth to `PUT /api/contests/{external-id}/resolve-info` (singleton; no instance ID). Upstream `doPut` requires administrative rights and returns a JSON object. Upstream `ResolveInfo` supports `clicks`, `speed_factor`, `scroll_speed_factor`, `animation_pause`, `single_step_row`, `row_offset` and `predetermined_steps` (array of `team_label`/`problem_label` objects).
- The Java presenter serializes sparse updates, for example `{"clicks":2}`. `clicks+1000` signals an immediate jump. The encoder emits `animation_pause` only when true; a receiver reading an object with it omitted sees false. Preserve this resume behavior with real-client tests if storing merged settings, since indefinitely inheriting a previous true value changes upstream behavior.
- The remote client consumes a `resolve-info` singleton on its normal contest NDJSON `event-feed`. It responds to that event with reveal position, pause and speed changes. Publish the update to authorized Resolver readers in the same commit as its effective state. Keep the feed open while the fixture accepts presenter updates. A finalized contest can still accept the test presenter while `end_of_updates` is absent; the presenter exits on a source already marked done updating.

Sources: [Presenter writes](https://github.com/icpctools/icpctools/blob/v2.5.1082/Resolver/src/org/icpc/tools/resolver/Resolver.java#L722-L772), [Remote listener](https://github.com/icpctools/icpctools/blob/v2.5.1082/Resolver/src/org/icpc/tools/resolver/Resolver.java#L424-L449), [ResolveInfo](https://github.com/icpctools/icpctools/blob/v2.5.1082/ContestModel/src/org/icpc/tools/contest/model/internal/ResolveInfo.java#L149-L177), [CDS REST PUT](https://github.com/icpctools/icpctools/blob/v2.5.1082/CDS/src/org/icpc/tools/cds/service/ContestRESTService.java#L737-L794).

## Smallest backend changes by acceptance target

| Target | Backend delta |
| --- | --- |
| Remote Resolver pair | Add native WSS adapter in CDS with authenticated controller/display roster, application heartbeat and scoped property relay. Expose the administrative `resolve-info` singleton PUT, snapshot and ordered NDJSON change for authorized readers. Reuse the existing contest feed and account projections. |
| Presentation Admin and Client | Add `ICPC-Tools: CDS` response header on the contest discovery endpoint; pinned Presentation Client's `ensureCDS` looks for it. Admin connects with `presAdmin.sh <CDS-origin> <user> <password>`; display uses `client.sh <CDS-contest-URL> <user> <password> --name …`. Wire metadata, presentation properties and permitted commands. `pres_list` request is JSON; response is `{"type":"pres_list","file":"<base64 ZIP>"}`, containing `META-INF/presentations.xml` and its referenced images (upstream extracts this subset from the release's `lib/presentations.jar`). The browser's catalog JSON is not accepted here. |
| Broader native Presentation parity | Verify command schema `{type:"command",clients:[hex],source:hex,action:"…" }` with controlled destinations: `stop`, `restart`, `log`, `snapshot`; native log response `data` is base64 and snapshot `image` is base64 JPEG. Client state/thumbnail relay, persisted/default/timed properties, native downloads/update hints and multi-display require their own direct acceptance. A remote Resolver pass does not verify these. |

The browser control in `modules/cds/src/control.rs` uses `/api/cds/contests/{contest}/presentations/{id}/commands` SSE, POST commands and explicit ack. Native clients never call those routes. CDS can share domain actions where they have the same meaning; neither SSE nor the REST presenter journal can substitute for the pinned WebSocket frame contract. With process-local connection routing, co-locate both sides in one CDS control instance; a multi-instance deployment needs shared command delivery before claiming cross-instance control.

Sources: [Presentation Admin client](https://github.com/icpctools/icpctools/blob/v2.5.1082/PresAdmin/src/org/icpc/tools/presentation/admin/internal/View.java#L93-L173), [Presentation Client bootstrap](https://github.com/icpctools/icpctools/blob/v2.5.1082/PresContest/src/org/icpc/tools/presentation/contest/internal/ClientLauncher.java#L93-L129), [CDS announcement detection](https://github.com/icpctools/icpctools/blob/v2.5.1082/ContestModel/src/org/icpc/tools/contest/model/feed/RESTContestSource.java#L176-L206), [Admin archive](https://github.com/icpctools/icpctools/blob/v2.5.1082/CDS/src/org/icpc/tools/cds/presentations/PresentationCache.java#L122-L165).

## Local TLS and native acceptance

Pinned upstream Java accepts any certificates in `ContestTrustManager`; its WSS connector also disables hostname verification. A live screenshot, or a successful unmodified Java WSS exchange, establishes interoperability but does not establish trustworthy TLS. Test chain and hostname with an independent verifying client. Do not set global Java verifier flags or use `curl -k`.

1. Bind an isolated fixture CDS to loopback. Generate a short-lived test-only CA and DNS-only `localhost` leaf in a temporary directory:

   ```sh
   umask 077
   openssl req -x509 -newkey rsa:2048 -nodes -days 2 -sha256 \
     -subj /CN=DJ-Native-Test-CA -addext basicConstraints=critical,CA:TRUE \
     -addext keyUsage=critical,keyCertSign,cRLSign -keyout ca.key -out ca.pem
   openssl req -newkey rsa:2048 -nodes -sha256 -subj /CN=localhost \
     -keyout localhost.key -out leaf.csr
   printf '%s\n' 'basicConstraints=critical,CA:FALSE' \
     'keyUsage=critical,digitalSignature,keyEncipherment' \
     'extendedKeyUsage=serverAuth' 'subjectAltName=DNS:localhost' >leaf.ext
   openssl x509 -req -days 2 -sha256 -in leaf.csr -CA ca.pem -CAkey ca.key \
     -CAcreateserial -extfile leaf.ext -out localhost.pem
   ```

2. Bind the TLS reverse proxy to loopback and forward both API and Upgrade to the same fixture CDS. Example Caddyfile (substitute own paths and port):

   ```text
   https://localhost:9443 {
     bind 127.0.0.1
     tls /fixture/tls/localhost.pem /fixture/tls/localhost.key
     reverse_proxy 127.0.0.1:9000
   }
   ```

   Verify the HTTPS endpoint with `curl --noproxy '*' --cacert ca.pem --fail https://localhost:9443/api`. Default trust must reject the ephemeral CA; `openssl s_client -connect 127.0.0.1:9443 -servername localhost -CAfile ca.pem -verify_ip 127.0.0.1 -verify_return_error </dev/null` must reject the DNS-only certificate for the IP. Then repeat a WSS JSON exchange with a client configured with that CA and ordinary hostname verification; assert HTTP 101, application ping and the authorized roster. TLS trust diagnostics apply to that independent client, not the Java TrustManager.
3. Reuse `resolver-fixture.sql` and the official Resolver command pattern from `run-resolver.sh`, with distinct same-fixture presenter/admin and display/staff usernames and the HTTPS contest URL. Keep both processes alive, prove they connect via WSS, move just the presenter's reveal one step, and correlate the captured PUT, NDJSON event, and remote display movement. A stub injecting commands independently is insufficient evidence that presenter and display interoperate.
4. For Presentation Admin and Client, run the pinned binaries on the same fixture proxy; require a nonempty admin catalog decoded from the native ZIP and display discovery. Assign a harmless presentation on the fixture display and observe the actual display change. A visible scoreboard alone does not test remote administration.

The CA/hostname positive and negative probes were executed against an OpenSSL loopback endpoint (not this CDS proxy); upgrading WSS and native twin-client UI remain separate acceptance results.

## Team View and Coach View are different clients

- [Team View v0.9.0](https://github.com/icpctools/team-view/tree/v0.9.0) is a separate TypeScript repository/release. Its [ContestAPI watcher](https://github.com/icpctools/team-view/blob/v0.9.0/packages/contest-api/src/contest-api.ts#L820-L844) uses API version at the `/api/` base, plus contest-relative `access`, `scoreboard` and streaming `event-feed`; the [URL helper](https://github.com/icpctools/team-view/blob/v0.9.0/packages/contest-api/src/contest-api.ts#L175-L214) also supports contest collections and items. It does not use the Presentation socket. Team media are optional `webcam`/`desktop` file-reference arrays (`href`).
- [Coach View v2.5.1082](https://github.com/icpctools/icpctools/blob/v2.5.1082/CoachView/src/org/icpc/tools/coachview/CoachView.java#L922-L951) constructs an ordinary REST contest source. It reads authorized team `webcam` and `desktop` file-reference arrays through the [Team model](https://github.com/icpctools/icpctools/blob/v2.5.1082/ContestModel/src/org/icpc/tools/contest/model/internal/Team.java#L217-L262), then opens the selected stream in its media player. A custom `/api/cds/contests/{contest}/coach` response alone does not prove native compatibility. Verify fixture roster/submissions and a local synthetic media reference using the same account; preserve the authorized scope in standard feed records.

The CDS protocol regression `CDS_TEST_DATABASE_URL=… cargo test -p cds --test native_media -- --ignored` passed on PostgreSQL 17. It verifies native-shaped references on team REST and NDJSON, explicit public opt-in, same-team/same-contest coach scope, and a newly registered private stream arriving after a resumed cursor without a public event or a media URL in the shared event store. It does not launch Team View or Coach View, play video, or establish live private judgement parity for Coach View. In particular, the custom coach endpoint can retrieve the granted team's private attempts, while the standard Coach feed still uses the public event surface for submissions and judgements.
