#!/usr/bin/env bash
# Drive two unmodified native Resolver clients connected to one test CDS.
set -euo pipefail
HERE="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
: "${DJ_REMOTE_CDS_PORT:?set test CDS port}"
: "${ICPC_RESOLVER_SH:?set extracted official resolver.sh}"
: "${DJ_REMOTE_PRESENTER_PASSWORD:?set disposable presenter password}"
: "${DJ_REMOTE_DISPLAY_PASSWORD:?set disposable display password}"
: "${DJ_REMOTE_READ_PASSWORD:?set disposable resolve-info read credential}"
output="${DJ_RESOLVER_ARTIFACTS:?set fresh local evidence directory}"
mkdir -p -- "$output"
output="$(cd -- "$output" && pwd)"
umask 077
tmp="$(mktemp -d)"
front='' presenter='' observer='' presenter_x='' observer_x=''
cleanup() {
  for proc in "$presenter" "$observer"; do
    [[ -z "$proc" ]] || kill -- "-$proc" 2>/dev/null || kill "$proc" 2>/dev/null || true
  done
  for proc in "$front" "$presenter_x" "$observer_x"; do
    [[ -z "$proc" ]] || kill "$proc" 2>/dev/null || true
  done
  for proc in "$presenter" "$observer" "$front" "$presenter_x" "$observer_x"; do
    [[ -z "$proc" ]] || wait "$proc" 2>/dev/null || true
  done
  rm -rf -- "$tmp"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

DJ_REMOTE_TLS_READY_FILE="$tmp/tls" "$HERE/../run-resolver-remote.sh" hold >"$output/tls.json" 2>"$tmp/tls.log" &
front=$!
for _ in {1..100}; do
  [[ ! -s "$tmp/tls" ]] || break
  kill -0 "$front" 2>/dev/null || { cat "$tmp/tls.log" >&2; exit 1; }
  sleep .05
done
[[ -s "$tmp/tls" ]] || { echo 'TLS front startup timed out' >&2; exit 1; }
mapfile -t tls <"$tmp/tls"
url="https://localhost:${tls[0]}/api/contests/${DJ_REMOTE_CONTEST_ID:-icpc-fixture}"
ca="${tls[1]}"
keytool -importcert -noprompt -storetype PKCS12 -keystore "$tmp/java-roots.p12"   -storepass fixture-trust -alias resolver-local-ca -file "$ca" >/dev/null 2>&1
export JAVA_TOOL_OPTIONS="${JAVA_TOOL_OPTIONS:-} -Djavax.net.ssl.trustStore=$tmp/java-roots.p12 -Djavax.net.ssl.trustStorePassword=fixture-trust"

xvfb="${Xvfb_BIN:-Xvfb}"
presenter_display="${DJ_REMOTE_PRESENTER_DISPLAY:-104}"
observer_display="${DJ_REMOTE_OBSERVER_DISPLAY:-105}"
setup_display() {
  local d="$1"
  for _ in {1..50}; do
    if DISPLAY="127.0.0.1:$d" xdpyinfo >/dev/null 2>&1; then return 0; fi
    sleep .1
  done
  return 1
}
"$xvfb" ":${presenter_display}" -screen 0 1280x720x24 -listen tcp -nolisten unix -ac >"$tmp/presenter-x.log" 2>&1 &
presenter_x=$!
"$xvfb" ":${observer_display}" -screen 0 1280x720x24 -listen tcp -nolisten unix -ac >"$tmp/observer-x.log" 2>&1 &
observer_x=$!
setup_display "$presenter_display"
setup_display "$observer_display"

start_native() {
  local side="$1" d="$2" user="$3" pass="$4" role="$5"
  mkdir -p "$tmp/$side"/{cache,jvm}
  (
    cd "$tmp/$side"
    export DISPLAY="127.0.0.1:$d" XDG_CACHE_HOME="$tmp/$side/cache"
    export JAVA_TOOL_OPTIONS="$JAVA_TOOL_OPTIONS -Djava.io.tmpdir=$tmp/$side/jvm"
    exec setsid bash "$ICPC_RESOLVER_SH" "$url" "$user" "$pass" "$role" --speed 5
  ) >"$tmp/$side/console.log" 2>&1 &
  LAST_PID=$!
}
start_native presenter "$presenter_display" "${DJ_REMOTE_PRESENTER_USER:-presenter-fixture}" "$DJ_REMOTE_PRESENTER_PASSWORD" --presenter
presenter=$LAST_PID
start_native observer "$observer_display" "${DJ_REMOTE_DISPLAY_USER:-display-fixture}" "$DJ_REMOTE_DISPLAY_PASSWORD" --client
observer=$LAST_PID

window_id() {
  DISPLAY="127.0.0.1:$1" xwininfo -root -tree | awk '/"[^"]*Resolver[^"]*"/ && !id { id=$1 } END { if(id) print id }'
}
diagnose() {
  python3 - "$tmp" "$output" <<'PY'
import os, pathlib, re, sys
root, output = map(pathlib.Path, sys.argv[1:])
passwords = [os.environ.get(key, "") for key in ("DJ_REMOTE_PRESENTER_PASSWORD", "DJ_REMOTE_DISPLAY_PASSWORD", "DJ_REMOTE_READ_PASSWORD")]
for side in ("presenter", "observer"):
    source = root / side / "logs"
    if source.exists():
        text = "\n".join(p.read_text(errors="replace") for p in sorted(source.glob("*.log")))
        lines = [line for line in text.splitlines()
                 if re.search(r"Client list changed|New property:|Done resolving|Move to:|PUTting resolve info|\bERROR\b|\bException\b|WebSocket|Unauthorized|Forbidden", line)]
        for i, line in enumerate(lines):
            for secret in passwords:
                if secret:
                    line = line.replace(secret, "<redacted>")
            lines[i] = line
        (output / (side + "-trace.txt")).write_text("\n".join(lines)+"\n")
PY
}
fail() {
  diagnose
  printf '%s\n' "$*" >&2
  exit 1
}
pwin=''; owin=''
for _ in {1..150}; do
  kill -0 "$presenter" 2>/dev/null && kill -0 "$observer" 2>/dev/null || fail 'A native client exited.'
  pwin="$(window_id "$presenter_display")"
  owin="$(window_id "$observer_display")"
  if [[ -n "$pwin" && -n "$owin" ]] &&
    grep -Fq 'Client list changed: 1' "$tmp/presenter"/logs/*.log &&
    grep -Fq "${DJ_REMOTE_DISPLAY_USER:-display-fixture} connected" "$tmp/observer/console.log" &&
    grep -Fq 'New property: org.icpc.tools.presentation.contest.resolver.ui' "$tmp/observer"/logs/*.log; then
    break
  fi
  sleep .2
done
[[ -n "$pwin" && -n "$owin" ]] || fail 'Native fixture windows did not appear.'
grep -Fq 'Client list changed: 1' "$tmp/presenter"/logs/*.log || fail 'Missing presenter WebSocket presence.'
grep -Fq "${DJ_REMOTE_DISPLAY_USER:-display-fixture} connected" "$tmp/observer/console.log" || fail 'Missing display WebSocket presence.'
grep -Fq 'New property: org.icpc.tools.presentation.contest.resolver.ui' "$tmp/observer"/logs/*.log || fail 'Missing targeted display WebSocket property.'

snapshot() {
  curl --silent --show-error --cacert "$ca"     -u "${DJ_REMOTE_READ_USER:-resolver}:${DJ_REMOTE_READ_PASSWORD}"     "$url/resolve-info"
}
# Both native clients initially replay the remote zero-click state. Wait
# until the presenter's own startup echo is consumed before injecting a
# click, so stale initialization cannot race the user action.
settled=0
for _ in {1..40}; do
  if grep -Fq 'Move to: 0 -> 0' "$tmp/presenter"/logs/*.log &&
    grep -Fq 'Move to: 0 -> 0' "$tmp/observer"/logs/*.log; then
    settled=1
    break
  fi
  sleep .25
done
[[ "$settled" == 1 ]] || fail 'Native clients did not consume the fixture startup pause.'
snapshot >"$output/resolve-before.json"
seen="$(awk '/Move to:/ {n++} END {print n+0}' "$tmp/observer"/logs/*.log)"
DISPLAY="127.0.0.1:$presenter_display" python3 "$HERE/click-window.py" "$pwin"
changed=0
for _ in {1..80}; do
  snapshot >"$output/resolve-after.json"
  if python3 - "$output" "$tmp/observer/logs" "$seen" <<'PY'
import json, pathlib, re, sys
root, logs = map(pathlib.Path, sys.argv[1:3])
seen = int(sys.argv[3])
before = json.loads((root / "resolve-before.json").read_text())
after = json.loads((root / "resolve-after.json").read_text())
clicks = after.get("clicks")
initial = before.get("clicks") or 0
if not isinstance(clicks, int) or clicks != initial + 1:
    raise SystemExit(1)
trace = "\n".join(path.read_text(errors="replace") for path in sorted(logs.glob("*.log")))
moves = re.findall(r"Move to:\s*(-?\d+)\s*->\s*(-?\d+)", trace)
if (str(initial), str(clicks)) not in moves[seen:]:
    raise SystemExit(1)
PY
  then changed=1; break; fi
  sleep .2
done
[[ "$changed" == 1 ]] || fail 'Did not observe changed CDS resolve-info clicks and client movement after one presenter click.'
diagnose
printf 'Native presenter clicked; CDS stored resolve-info; native client moved. Evidence: %s\n' "$output"
