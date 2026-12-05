# Native Presentation Admin and Client acceptance

The disposable test runs the official ICPC Tools Presentation Admin
source tagged 2.5.1082 and the unmodified 2.5.1082 Presentation Client
class bundled with the official presentation library. A class-directory
build of Admin can print `dev.dev` because it has no release JAR manifest;
the source is unchanged. No client downloads or updates are requested by
this test harness.

Prerequisites: headful Java 21, `keytool`, isolated Xvfb, `xwininfo`,
ImageMagick `import`, `libX11.so.6`, and `libXtst.so.6`. Build a local
`domjudge-cds` binary and use the already obtained official Admin catalog
ZIP. The harness keeps only the original `StaticLogoPresentation` entry
in the catalog fixture, with its original image if present. It starts a
disposable local PostgreSQL, CDS, and verified HTTPS/WSS front.

For a tagged source checkout without the separately packaged Admin ZIP,
compile the unmodified Admin sources against the official release jars:

```bash
mkdir -p "$DJ_ADMIN_CLASSES"
mapfile -t inputs < <(find "$ICPC_TOOLS_TAG_SOURCE/PresAdmin/src" -name '*.java' | sort)
cp_arg="$(printf '%s:' "$DJ_OFFICIAL_LIB"/*.jar)"
java -m jdk.compiler/com.sun.tools.javac.Main -cp "${cp_arg%:}" -d "$DJ_ADMIN_CLASSES" "${inputs[@]}"
cp -a "$ICPC_TOOLS_TAG_SOURCE/PresAdmin/src/"{META-INF,images} "$DJ_ADMIN_CLASSES/"
```

Run the fixture from the repository root:

```bash
export DJ_ADMIN_CLASSES=/absolute/path/to/admin-classes
export DJ_OFFICIAL_LIB=/absolute/path/to/official/lib
export DJ_ADMIN_CATALOG=/absolute/path/to/official-catalog.zip
export DJ_PRESENT_ARTIFACTS=/absolute/path/to/new-evidence-dir
export Xvfb_BIN=/absolute/path/to/Xvfb
./conformance/clients/presentation-admin.sh
```

After the harness captures `admin-before.png`, enter six coordinates
relative to the Admin window: the one registered display tile, the
`Logo` tile, and `Apply`. The observed 1280×720 Xvfb fixture with GTK3
at scale 1 used `160 147 700 80 956 509`. Coordinates can be supplied
through `DJ_ADMIN_CLICKS` for that exact layout. The evidence directory
contains discovery headers, independent TLS verification, native traces,
and screenshots.

Verified with the local fixture: the two native applications connected,
Admin showed the expected device and official catalog entry, and the
three UI clicks sent the one targeted presentation switch. The native
Client received the exact selector and initialized
`StaticLogoPresentation`. The synthetic contest has no logo file, so
the after screenshot is a black display; the test establishes selection
and initialization, not a logo rendering. Public TLS/ACME, auto-update
downloads, and arbitrary remote presentation commands are outside this
local acceptance.

## Multi-display catalog and routing

Set `CDS_NATIVE_PRESENTATION_CLASSES` to a comma-separated list of fully
qualified presentation classes from the configured ZIP. The native Admin
receives the catalog, and CDS relays an approved plain selection to only
the requested connected display UIDs.

For the two-screen protocol fixture, retain the official
`StaticLogoPresentation` and `ProblemSummaryPresentation` entries and
their images from `lib/presentations.jar`. Set
`DJ_TEST_NATIVE_FIXTURE_CLASSES` to their two fully qualified names in that
order and `DJ_TEST_NATIVE_CATALOG_ZIP` to the resulting ZIP. Start the
disposable CDS and verified loopback TLS front. Run
`modules/cds/tests/native_ws.py` with its documented Resolver seed and
run `NativeCatalogProbe.java` with the official release jars, fixture
trust store, and the same environment.

The WSS fixture passed with CDS and PostgreSQL 17. The unmodified
`BasicClient` and `PresentationsParser` libraries from official
`presentations-2.5.1082.zip` (SHA-256
`b81c24c7f616f9b9cc707f9ace074648133586c6e2b98305b8538c0ad8e2c3ab`)
decoded both entries. The Admin connection selected Logo on display A
and Problem Summary on display B; each display received only its own
selection. This fixture observes native client callbacks; GUI
initialization is covered by the single-screen run above.

## Native Hide and Show

The official Admin [Show and Hide actions](https://github.com/icpctools/icpctools/blob/v2.5.1082/PresAdmin/src/org/icpc/tools/presentation/admin/internal/View.java#L334-L348)
send the `hidden` property with an empty string or `true` respectively.
The official [Presentation Client handler](https://github.com/icpctools/icpctools/blob/v2.5.1082/PresContest/src/org/icpc/tools/presentation/contest/internal/PresentationClient.java#L103-L109)
uses it to control display visibility. CDS sends those exact values to the
selected native display UIDs. The two-display fixture observes Hide and
Show on A, with no corresponding callback on B.

## Saved screen preferences and default

CDS persists a display's approved immediate class and hidden state under
its native UID. Show removes saved Hide. The official Admin's Set Default
action sets a service-wide approved class for screens without an override;
it sends no live update. Display registration replays the selected class
before the saved Hide. The official Reset Settings action submits
`properties` without `props` and clears only the selected UIDs' saved
overrides without sending a live update. Their next connection uses the
default class, with no hidden state. Timed presentation is a separate
server-side operation.

The dedicated PostgreSQL migration is `0014_cds_native_screen_preferences`.
The raw TLS and pinned Java BasicClient probes require independent fresh
preference state. The fixtures verify a default on a new display, per-UID
class/Hide replay, a live-silent reset and fallback after reconnect.

## Contest-clock presentations

The pinned [Timed Presentation menu](https://github.com/icpctools/icpctools/blob/v2.5.1082/PresAdmin/src/org/icpc/tools/presentation/admin/internal/View.java#L1090-L1132)
sends `time:N:presentation` for elapsed contest milliseconds and
`time:Ne:presentation` for milliseconds before contest end. CDS reads
the restricted contest clock for the first selected native display
with a recognized contest ID and schedules one approved `1000|Class`
selection for the selected displays in that contest. The scheduler is
local to the CDS socket registry; a scheduled action does not change
saved display preferences or survive restart.

Expressions beginning with `+` are unsupported. The pinned software's
[relative-time calculation](https://github.com/icpctools/icpctools/blob/v2.5.1082/CDS/src/org/icpc/tools/cds/presentations/PresentationServer.java#L611-L626)
does not reliably produce the wall-clock delay stated in Admin's menu.

The timed WSS fixture posts a synthetic contest clock through the
restricted webhook and verifies elapsed and end-relative transitions
on separate native display UIDs over verified TLS. It also observes
no transition on an untargeted Resolver client.

### Stop and restart

The Presentation Admin sends an explicit target list. In the pinned native
protocol, each selected display receives one `command` frame with the
controller's identity and the `stop` or `restart` action. Its WebSocket
then closes normally. Other displays and Resolver connections remain open.

The local fixture uses verified TLS with synthetic display sessions. It
confirmed exactly one terminal frame per target, an unaffected observer,
and no delivery from a non-admin display or without a target.
Run `modules/cds/tests/native_lifecycle.py` against the disposable CDS
described in [the verified TLS fixture](tls/README.md).

### Log and snapshot

The verified loopback TLS fixture sends native Log and Snapshot requests to a
selected display and relays each response only to its requesting Admin. It
uses a synthetic log and a valid 295,211-byte JPEG. An unsolicited or duplicate
reply cannot produce a second result. Run
`modules/cds/tests/native_diagnostics.py` with the disposable TLS CDS and
the synthetic image fixture; no real logs or desktop content are needed.
