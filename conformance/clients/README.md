# Official ICPC Resolver acceptance

This test runs the unmodified [official Resolver 2.5.1082](https://tools.icpc.global/resolver) against two real loopback HTTP services: the Rust control-plane CCS and a standalone CDS populated from it. The fixture has 12 teams and two accepted submissions. The second submission is at 15:25, after the 15:00 freeze. The native trace must select that exact submission during reveal, and the official application must draw a nonblank scoreboard window at pause 6.

The Resolver zip tested was `resolver-2.5.1082.zip`, SHA-256 `e61ff7705a526864ac579439eee12f8d843e53603f4c73e9606230c4df59e1f2`, verified against the release checksum. This client uses Java AWT, so use a **headful** JRE (tested OpenJDK 21), an isolated Xvfb display, PostgreSQL 17 tooling, ImageMagick `import` and `identify`, and `xwininfo`. The smoke script starts and stops its own temporary PostgreSQL database and isolates the Java event-feed cache for each invocation.

```sh
cargo build -p domjudge-server -p domjudge-cds
ICPC_RESOLVER_SH=/absolute/path/resolver.sh Xvfb_BIN=/absolute/path/Xvfb \
  DJ_RESOLVER_ARTIFACTS=/absolute/path/new-run \
  ./conformance/clients/run-resolver.sh
```

Validated on the synthetic fixture:

| Scope | Result |
|---|---|
| Direct core CCS | Native Resolver connected, generated 56 pauses, selected the post-freeze submission and rendered its scoreboard window. |
| Core restricted CCS → CDS | Contest metadata and feeds were projected; native Resolver connected, generated the same 56 pauses and rendered the same reveal. |
| Core public reads → anonymous CDS | Anonymous scoreboard endpoint returned 12 teams and top standings of one solve each, penalties 42 and 205. Public snapshot intake sends no credential and withdraws the imported public view when the source is no longer accessible. |
| Native `--client` presentation control | Optional diagnostic mode `DJ_RESOLVER_REMOTE_CLIENT=1` still reads and renders the contest. The official remote client attempts WSS on the CDS authority; the plaintext test did not establish remote control. Native WebSocket compatibility and Coach/Team View remain separate acceptance items. |

The prior failure reproduced here was CDS dropping core bootstrap frames of type `contests` when the CDS projection only recognized the singular name. The projection now stores the contest singleton while retaining the wire event. A two-team trial also hit upstream Resolver's default-medal bronze-index exception; the 12-team fixture exercises the default medal slate instead of changing core scoring.
