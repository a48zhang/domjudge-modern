# Standalone Contest Data Server

`domjudge-cds` serves a local PostgreSQL copy of contest data through public read-only CCS 2022-07 paths under `/api/contests`, with a restricted native Resolver control endpoint. The public origin answers scoreboard, contest entities, and NDJSON requests without sending viewer traffic to the core. Its PostgreSQL database can be independent of the core; it applies only the CDS-owned migrations 0005 and 0014.

## Configuration

| Variable | Purpose |
| --- | --- |
| `CDS_DATABASE_URL` | PostgreSQL connection for CDS |
| `CDS_ADMIN_TOKEN` | Management credential |
| `CDS_WEBHOOK_TOKEN` | Public webhook credential, distinct from management |
| `CDS_RESTRICTED_WEBHOOK_TOKEN` | Separate credential when receiving restricted callbacks |
| `CDS_PUBLIC_SOURCE` | Anonymous, redacted CCS REST contest URL; public intake never sends credentials |
| `CDS_RESTRICTED_SOURCE` | Restricted upstream contest base URL, without `/event-feed` |
| `CDS_RESTRICTED_SOURCE_AUTH` | Full Authorization header for restricted source only. `CDS_PUBLIC_SOURCE_AUTH` is ignored |
| `CDS_CONTEST_ID` | Local contest identifier, defaults to final source URL path component |
| `CDS_ANALYST_TOKEN`, `CDS_PRESENTATION_TOKEN` | Optional distinct viewer credentials |
| `CDS_COACH_TOKENS` | Comma-separated `contestId/teamId=token` assignments |
| `CDS_DB_POOL` | PostgreSQL connections per instance, default 4 |
| `CDS_BIND` | HTTP socket; if omitted, uses `FC_CUSTOM_LISTEN_PORT` or defaults to `0.0.0.0:8081` |
| `CDS_RECORDINGS_DIR` | Optional directory on persistent storage, enabling reaction video capture and playback |
| `CDS_NATIVE_CATALOG_ZIP` | Optional official native admin catalog ZIP, at most 2 MiB |
| `CDS_NATIVE_PRESENTATION_CLASSES` | Optional comma-separated allowlist of fully qualified presentation classes from the catalog ZIP. With no allowlist, Admin can browse the catalog without switching displays. The legacy single-class variable `CDS_NATIVE_PRESENTATION_CLASS` is used only if the plural variable is unset. |
| `CDS_FFMPEG` | Optional recorder executable, defaults to `ffmpeg` |

`domjudge-cds --refresh-once` performs bounded source polling for a scheduled job. The public source polls the core's anonymous, redacted REST views and only emits projection changes. Restricted ingestion uses the authorized NDJSON stream and persists its source cursor; requests that reject a stale `since_token` are retried without a cursor. The scoreboard polls its source endpoint with ETag and does not infer rank from event arrival time. Webhook receivers use `POST /api/cds/webhooks/public` or `/restricted` with `Webhook-Token` and the CCS `{contest_id,notifications}` envelope. Match the deployment's authoritative ingest path per visibility surface; simultaneous independent writers can disagree about event order.

## Management and playback

Management routes live under `/api/cds/contests/{contest}`. Admin credentials can write media links, awards, commentary, and presentation commands. Derived medal counts follow the finalized restricted ranking, and per-problem awards retain ties at the earliest recorded solve. Public feeds emit published local awards and commentary. The web Presentation UI uses separately issued client credentials and ordered SSE commands, with an acknowledgement endpoint for persisted position. The official Java Resolver instead connects to `/presentation/ws` and reads the restricted CCS feed. An authenticated controller writes the contest singleton by PUT at `/api/contests/{contest}/resolve-info`; anonymous and analyst readers do not receive it. Both native connections must reach the same CDS control instance. The native Presentation Admin also manages saved per-screen selections, visibility and an approved service default; those preferences survive display reconnects.

Recordings require FFmpeg and a persistent mounted directory. Register the team camera URL as a private media asset and enable the restricted judgement feed. A recent accepted judgement queues one capture for its submission; the recorder saves up to 12 seconds of video and adds a private reaction asset with an authenticated MP4 URL. A camera must expose a source readable by FFmpeg from the recorder host. Model a recorder deployment with remote object storage separately if local filesystem sharing is unavailable.

Compatibility with real ICPC Resolver, Team View, Coach View and Presentation clients requires running those clients against the intended contest and account configuration. The CDS HTTP layer supports Basic credentials for standard CCS read clients and Bearer credentials for local management/clients. Camera/desktop asset operations register stream references; they do not originate the external camera or desktop feed.

## Acceptance commands

```sh
cargo test -p cds -p domjudge-cds
CDS_TEST_DATABASE_URL=postgresql://localhost/cds_test cargo test -p cds --test cds -- --ignored
cargo test -p domjudge-cds records_and_publishes_a_seekable_mp4 -- --ignored
```

For process-level reaction acceptance with PostgreSQL 17 tools, FFmpeg,
and ffprobe on `PATH`:

```sh
cargo build --locked -p domjudge-cds
python3 apps/cds/tests/reaction_live.py
```

The fixture runs CDS and a disposable database on loopback. It registers
a synthetic live MPEG-TS camera, posts a current accepted judgement to
the restricted CCS webhook, and verifies a 12-second H.264 MP4 in the
restricted media catalog. The presentation credential retrieves the
recorded file; the anonymous catalog omits it and direct anonymous playback
returns HTTP 403.
