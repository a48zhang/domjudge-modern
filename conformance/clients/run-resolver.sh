#!/usr/bin/env bash
# Official ICPC Resolver visual smoke test against loopback core CCS and its standalone CDS.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
D="${DJ_TOOLCHAIN:-/workspace/shared/domjudge-toolchain}"
. "$D/pg-env.sh"
tool="${ICPC_RESOLVER_SH:?Set to extracted official resolver.sh}"
xvfb="${Xvfb_BIN:-Xvfb}"
output="${DJ_RESOLVER_ARTIFACTS:-$(mktemp -d)}"
mkdir -p "$output"
output="$(cd "$output" && pwd)"
tmp="$(mktemp -d)"
export XDG_CACHE_HOME="$tmp/cache"
mkdir -p "$XDG_CACHE_HOME"
core="${SERVER_BIN:-$PWD/target/debug/domjudge-server}"
cds="${CDS_BIN:-$PWD/target/debug/domjudge-cds}"
display="${DJ_RESOLVER_DISPLAY:-92}"
pgport="${DJ_RESOLVER_PGPORT:-55456}"
coreport="${DJ_RESOLVER_COREPORT:-39181}"
cdsport="${DJ_RESOLVER_CDSPORT:-39182}"
corebase="http://127.0.0.1:$coreport"
cdsbase="http://127.0.0.1:$cdsport"
export DISPLAY="127.0.0.1:$display"
cleanup(){
  for pid in "${official_pid:-}" "${cds_pid:-}" "${server_pid:-}" "${xvfb_pid:-}"; do
    [[ -z "$pid" ]] || kill "$pid" 2>/dev/null || true
  done
  pg_ctl -D "$tmp/pg" -s -m fast stop 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT

"$xvfb" ":$display" -screen 0 1280x720x24 -listen tcp -nolisten unix -ac >"$output/xvfb.log" 2>&1 & xvfb_pid=$!
initdb -D "$tmp/pg" -U agent -A trust --no-locale -E UTF8 >/dev/null
pg_ctl -D "$tmp/pg" -l "$output/postgres.log" -o "-h 127.0.0.1 -p $pgport -c unix_socket_directories=''" -w start >/dev/null
export DATABASE_URL="postgresql://agent@127.0.0.1:$pgport/postgres"
export CDS_DATABASE_URL="postgresql://agent@127.0.0.1:$pgport/cds"
createdb --maintenance-db "$DATABASE_URL" cds
secret(){ python -c 'import secrets; print(secrets.token_hex(32))'; }
export DOMJUDGE_JWT_SECRET="$(secret)" DOMJUDGE_BIND="127.0.0.1:$coreport"
pass="$(secret)"
"$core" migrate >"$output/migration.log" 2>&1
printf '%s\n' "$pass" | "$core" bootstrap-admin smoke-admin >>"$output/migration.log" 2>&1
psql -qAX -v ON_ERROR_STOP=1 "$DATABASE_URL" -f conformance/icpc-fixture.sql
psql -qAX -v ON_ERROR_STOP=1 "$DATABASE_URL" -f conformance/clients/resolver-fixture.sql
"$core" >"$output/core.log" 2>&1 & server_pid=$!
for i in $(seq 1 50); do curl -fsS "$corebase/healthz" >/dev/null 2>&1 && break; sleep .2; done
curl -fsS "$corebase/healthz" >/dev/null
curl -fsS -u "smoke-admin:$pass" "$corebase/api/ccs/contests/icpc-fixture/state" >"$output/core-state.json"

probe(){
  local name="$1" url="$2" username="$3" password="$4" mode="${5:-}"
  mkdir -p "$output/$name" "$tmp/jvm-$name"
  local -a flags=(--speed 5 --pause 6)
  [[ -z "$mode" ]] || flags+=("$mode")
  (
    cd "$output/$name"
    export JAVA_TOOL_OPTIONS="${JAVA_TOOL_OPTIONS:-} -Djava.io.tmpdir=$tmp/jvm-$name"
    exec bash "$tool" "$url" "$username" "$password" "${flags[@]}"
  ) >"$output/$name/console.log" 2>&1 & official_pid=$!
  for i in $(seq 1 150); do
    if ! kill -0 "$official_pid" 2>/dev/null; then break; fi
    xwininfo -root -tree >"$output/$name/windows.txt" 2>/dev/null || true
    if grep -q 'Done resolving' "$output/$name/console.log" && grep -Eiq '"[^"]*Resolver[^"]*"' "$output/$name/windows.txt"; then
      sleep 1
      import -window root "$output/$name/display.png" 2>"$output/$name/capture.log" || true
      break
    fi
    sleep .2
  done
  kill "$official_pid" 2>/dev/null || true
  wait "$official_pid" 2>/dev/null || true
  official_pid=
  python conformance/clients/summarize-resolver.py "$output/$name" "$password" "$pass"
}
failed=0
probe "core-standalone" "$corebase/api/ccs/contests/icpc-fixture" smoke-admin "$pass" || failed=1

export CDS_BIND="127.0.0.1:$cdsport" CDS_CONTEST_ID=icpc-fixture
export CDS_ADMIN_TOKEN="$(secret)" CDS_WEBHOOK_TOKEN="$(secret)"
export CDS_RESTRICTED_SOURCE="$corebase/api/ccs/contests/icpc-fixture"
export CDS_PUBLIC_SOURCE="$CDS_RESTRICTED_SOURCE"
unset CDS_PUBLIC_SOURCE_AUTH || true
export CDS_RESTRICTED_SOURCE_AUTH="Basic $(printf 'smoke-admin:%s' "$pass" | base64 -w0)"
"$cds" >"$output/cds.log" 2>&1 & cds_pid=$!
for i in $(seq 1 80); do
  curl -fsS -u "resolver:$CDS_ADMIN_TOKEN" "$cdsbase/api/contests/icpc-fixture/state" >"$output/cds-state.json" 2>/dev/null && break
  sleep .25
done
printf '\nCDS projected contest response:\n'
curl -sS -u "resolver:$CDS_ADMIN_TOKEN" -w '\nHTTP %{http_code}\n' "$cdsbase/api/contests/icpc-fixture" >"$output/cds-contest.txt"
cat "$output/cds-contest.txt"
for i in $(seq 1 80); do
  curl -fsS "$cdsbase/api/contests/icpc-fixture/state" >"$output/cds-public-state.json" 2>/dev/null && break
  sleep .25
done
curl -fsS "$cdsbase/api/contests/icpc-fixture/scoreboard" >"$output/cds-public-scoreboard.json"
python - "$output/cds-public-scoreboard.json" <<'PYTHON'
import sys, json
rows = json.load(open(sys.argv[1]))["rows"]
assert len(rows) == 12
assert [(r["rank"],r["score"]["num_solved"],r["score"]["total_time"]) for r in rows[:2]] == [(1,1,42),(2,1,205)]
print("Public CDS anonymous snapshot ranks: 1/1/42 and 2/1/205; 12 teams")
PYTHON
probe "cds-standalone" "$cdsbase/api/contests/icpc-fixture" resolver "$CDS_ADMIN_TOKEN" || failed=1
if [[ "${DJ_RESOLVER_REMOTE_CLIENT:-0}" == 1 ]]; then
  probe "cds-remote-client" "$cdsbase/api/contests/icpc-fixture" resolver "$CDS_ADMIN_TOKEN" --client || true
fi
printf '\nEvidence: %s\n' "$output"
exit "$failed"
