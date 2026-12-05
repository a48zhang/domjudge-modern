#!/usr/bin/env bash
# Exercise the official ICPC Team View app, not the DOMjudge web client.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
. "${DJ_TOOLCHAIN:-/workspace/shared/domjudge-toolchain}/pg-env.sh"
official="${TEAM_VIEW_BUILD:?Set to absolute v0.9.0 adapter-node build directory}"
[[ -f "$official/index.js" ]]
pgport="${DJ_TEAMVIEW_PGPORT:-55459}"
coreport="${DJ_TEAMVIEW_COREPORT:-39211}"
cdsport="${DJ_TEAMVIEW_CDSPORT:-39212}"
coachport="${DJ_TEAMVIEW_COACHPORT:-39213}"
displayport="${DJ_TEAMVIEW_DISPLAYPORT:-39214}"
output="${DJ_TEAMVIEW_ARTIFACTS:-$(mktemp -d)}"
mkdir -p "$output"; output="$(cd "$output" && pwd)"
tmp="$(mktemp -d)"
cleanup(){
 for pid in "${coach_pid:-}" "${display_pid:-}" "${cds_pid:-}" "${core_pid:-}"; do
   [[ -z "$pid" ]] || kill "$pid" 2>/dev/null || true
 done
 pg_ctl -D "$tmp/pg" -s -m fast stop 2>/dev/null || true
 rm -rf "$tmp"
}
trap cleanup EXIT
core="${SERVER_BIN:-$PWD/target/debug/domjudge-server}"
cds="${CDS_BIN:-$PWD/target/debug/domjudge-cds}"
secret(){ python -c 'import secrets; print(secrets.token_hex(32))'; }

initdb -D "$tmp/pg" -U agent -A trust --no-locale -E UTF8 >/dev/null
pg_ctl -D "$tmp/pg" -l "$output/postgres.log" -o "-h 127.0.0.1 -p $pgport -c unix_socket_directories=''" -w start >/dev/null
export DATABASE_URL="postgresql://agent@127.0.0.1:$pgport/postgres"
export CDS_DATABASE_URL="postgresql://agent@127.0.0.1:$pgport/cds"
createdb --maintenance-db "$DATABASE_URL" cds
export DOMJUDGE_JWT_SECRET="$(secret)" DOMJUDGE_BIND="127.0.0.1:$coreport"
pass="$(secret)"
"$core" migrate >"$output/migration.log" 2>&1
printf '%s\n' "$pass" | "$core" bootstrap-admin team-view-fixture-admin >>"$output/migration.log" 2>&1
psql -qAX -v ON_ERROR_STOP=1 "$DATABASE_URL" -f conformance/icpc-fixture.sql
psql -qAX -v ON_ERROR_STOP=1 "$DATABASE_URL" -f conformance/clients/resolver-fixture.sql
"$core" >"$output/core.log" 2>&1 & core_pid=$!
for _ in $(seq 1 50); do curl -fsS "http://127.0.0.1:$coreport/healthz" >/dev/null 2>&1 && break; sleep .2; done
curl -fsS "http://127.0.0.1:$coreport/healthz" >/dev/null

export CDS_CONTEST_ID=icpc-fixture CDS_BIND="127.0.0.1:$cdsport"
export CDS_ADMIN_TOKEN="$(secret)" CDS_WEBHOOK_TOKEN="$(secret)" CDS_PRESENTATION_TOKEN="$(secret)"
export TEAM_VIEW_COACH_TOKEN="$(secret)"
export TEAM_VIEW_OWN_ID=10000000-0000-7000-8000-000000000004
export TEAM_VIEW_OTHER_ID=10000000-0000-7000-8000-000000000022
export CDS_COACH_TOKENS="$CDS_CONTEST_ID/$TEAM_VIEW_OWN_ID=$TEAM_VIEW_COACH_TOKEN"
export CDS_PUBLIC_SOURCE="http://127.0.0.1:$coreport/api/ccs/contests/$CDS_CONTEST_ID"
export CDS_RESTRICTED_SOURCE="$CDS_PUBLIC_SOURCE"
unset CDS_PUBLIC_SOURCE_AUTH || true
export CDS_RESTRICTED_SOURCE_AUTH="Basic $(printf 'team-view-fixture-admin:%s' "$pass" | base64 -w0)"
"$cds" >"$output/cds.log" 2>&1 & cds_pid=$!
export TEAM_VIEW_CDS="http://127.0.0.1:$cdsport"
for _ in $(seq 1 80); do curl -fsS "$TEAM_VIEW_CDS/api/contests/$CDS_CONTEST_ID/scoreboard" >"$output/cds-scoreboard.json" 2>/dev/null && break; sleep .25; done
curl -fsS "$TEAM_VIEW_CDS/api/contests/$CDS_CONTEST_ID/scoreboard" >"$output/cds-scoreboard.json"
teams_url="$TEAM_VIEW_CDS/api/contests/$CDS_CONTEST_ID/teams"
for role in anonymous presentation; do
  auth=()
  [[ "$role" != presentation ]] || auth=(-u "presentation:$CDS_PRESENTATION_TOKEN")
  for _ in $(seq 1 80); do
    curl -fsS "${auth[@]}" "$teams_url" >"$output/$role-ready.json" 2>/dev/null &&
    grep -Fq "$TEAM_VIEW_OWN_ID" "$output/$role-ready.json" &&
    grep -Fq "$TEAM_VIEW_OTHER_ID" "$output/$role-ready.json" && break
    sleep .25
  done
  grep -Fq "$TEAM_VIEW_OWN_ID" "$output/$role-ready.json"
  grep -Fq "$TEAM_VIEW_OTHER_ID" "$output/$role-ready.json"
done

register(){
 local kind="$1" team="$2" href="$3" public="$4"
 printf '{"kind":"%s","owner_ref":"%s","name":"Fixture link","url":"%s","public":%s}' "$kind" "$team" "$href" "$public" |
 curl -fsS -H "Authorization: Bearer $CDS_ADMIN_TOKEN" -H 'Content-Type: application/json' --data-binary @- \
   "$TEAM_VIEW_CDS/api/cds/contests/$CDS_CONTEST_ID/media" >/dev/null
}
register camera_stream "$TEAM_VIEW_OWN_ID" https://teamview-media.invalid/own-camera.m3u8 false
register desktop_stream "$TEAM_VIEW_OTHER_ID" https://teamview-media.invalid/other-desktop.m3u8 false

export CONTEST_URL="$TEAM_VIEW_CDS/api/" CONTEST_ID="$CDS_CONTEST_ID" CONTEST_PROXY=false
export CONTEST_DESKTOP=true CONTEST_WEBCAM=true NODE_ENV=production HOST=127.0.0.1
CONTEST_USER=coach CONTEST_PASSWORD="$TEAM_VIEW_COACH_TOKEN" PORT="$coachport" node "$official/index.js" >"$output/team-view-coach.log" 2>&1 & coach_pid=$!
CONTEST_USER=presentation CONTEST_PASSWORD="$CDS_PRESENTATION_TOKEN" PORT="$displayport" node "$official/index.js" >"$output/team-view-display.log" 2>&1 & display_pid=$!
export TEAM_VIEW_COACH="http://127.0.0.1:$coachport"
export TEAM_VIEW_DISPLAY="http://127.0.0.1:$displayport"
export TEAM_VIEW_EVIDENCE="$output"
export TEAM_VIEW_BUILD="$official"
export CHROMIUM_PATH="${CHROMIUM_PATH:?Set to Chromium executable}"
node conformance/clients/team-view-probe.cjs
printf '\nEvidence: %s\n' "$output"
