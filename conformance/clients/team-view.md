# Official ICPC Team View conformance

Client: [ICPC Team View v0.9.0](https://github.com/icpctools/team-view/releases/tag/v0.9.0) (release commit `1dfaf1a`).
The official v0.9.0 tag archive SHA-256 is
`ac19d62fe7823f83a11ac84570d448d6fcb129934dba1bb5e9e1b3706eb16a54`.

Build the unmodified release source with Node and pnpm 12.4.2:

```bash
curl -fL https://codeload.github.com/icpctools/team-view/tar.gz/refs/tags/v0.9.0 -o source.tgz
mkdir team-view-0.9.0
tar -xzf source.tgz --strip-components=1 -C team-view-0.9.0
cd team-view-0.9.0
pnpm install --frozen-lockfile
pnpm build
```

When the environment blocks the `tsx` CLI's Unix IPC socket, the same unmodified sources and build steps also work without that socket:

```bash
(cd packages/contest-api && node --import tsx scripts/merge-types.ts && node_modules/.bin/tsc -p tsconfig.build.json)
(cd packages/contest-ui && node_modules/.bin/svelte-package)
node_modules/.bin/vite build
```

From the DOMjudge-modern root, with built `domjudge-server` and `domjudge-cds` debug binaries, PostgreSQL tools configured by `$DJ_TOOLCHAIN/pg-env.sh`, and Chromium available:

```bash
TEAM_VIEW_BUILD=/absolute/team-view-0.9.0/build \
CHROMIUM_PATH=/absolute/chromium \
DJ_TEAMVIEW_ARTIFACTS=/absolute/evidence \
  conformance/clients/team-view.sh
```

The harness creates disposable loopback PostgreSQL databases, starts core and CDS, and starts separate unmodified Team View Node instances for coach and presentation credentials. It exercises the official Chromium UI against the 12-team fixture. Evidence includes `results.json`, screenshots, and the server logs.

| Acceptance | Observed result |
|---|---|
| Coach and presentation Team View | Official scoreboard and both team detail pages render. |
| Native media projection | Coach sees own team's Webcam, and neither coach nor presentation sees the other team's private Desktop. Presentation does not see coach-only controls. |
| REST and NDJSON | Anonymous, coach and presentation team projections match their media visibility. |
| Live private registration | Registering own team's Desktop while the page is open adds its native control without navigation. Presentation and subsequent anonymous NDJSON omit that link. |
| External media | Camera controls are not opened; the browser made zero requests to synthetic media URLs and zero external requests. |

The pre-fix CDS emitted a plural `contests` event. Team View logged `Unknown type in feed: contests`, left contest metadata unset, and returned 404 on its scoreboard. CDS now emits the standard singleton event type `contest`. The official Resolver 2.5.1082 parser accepts singleton `contest` events with null or populated envelope IDs, and also accepts the legacy plural form. Each variant retains the data contest ID and resume token, as demonstrated by:

```bash
java -cp '/absolute/icpc-resolver-2.5.1082/lib/*' \
  conformance/clients/team-view-resolver-singleton.java
```

This fixture covers the listed Team View pages and reference behavior. It does not measure camera playback or exercise the classic Java Coach View client.
