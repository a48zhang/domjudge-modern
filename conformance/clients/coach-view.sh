#!/usr/bin/env bash
# Exercise the classic official ICPC Coach View against disposable loopback services.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
. "${DJ_TOOLCHAIN:-/workspace/shared/domjudge-toolchain}/pg-env.sh"
official="${COACH_VIEW_DIR:?Set to the extracted official Coach View v2.5.1082 directory}"
[[ -r "$official/lib/coachview.jar" ]]
java="${COACH_VIEW_JAVA:-java}"
xvfb="${Xvfb_BIN:-Xvfb}"
display="${DJ_COACHVIEW_DISPLAY:-96}"
pgport="${DJ_COACHVIEW_PGPORT:-55463}"
coreport="${DJ_COACHVIEW_COREPORT:-39225}"
cdsport="${DJ_COACHVIEW_CDSPORT:-39226}"
output="${DJ_COACHVIEW_ARTIFACTS:-$(mktemp -d)}"
mkdir -p "$output"; output="$(cd "$output" && pwd)"
tmp="$(mktemp -d)"
cleanup(){
 for pid in "${coach_pid:-}" "${media_pid:-}" "${xvfb_pid:-}" "${cds_pid:-}" "${core_pid:-}"; do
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
export COACH_VIEW_COACH_TOKEN="$(secret)"
export COACH_VIEW_OWN_ID=10000000-0000-7000-8000-000000000004
export COACH_VIEW_OTHER_ID=10000000-0000-7000-8000-000000000022
export CDS_COACH_TOKENS="$CDS_CONTEST_ID/$COACH_VIEW_OWN_ID=$COACH_VIEW_COACH_TOKEN"
export CDS_PUBLIC_SOURCE="http://127.0.0.1:$coreport/api/ccs/contests/$CDS_CONTEST_ID"
export CDS_RESTRICTED_SOURCE="$CDS_PUBLIC_SOURCE"
unset CDS_PUBLIC_SOURCE_AUTH || true
export CDS_RESTRICTED_SOURCE_AUTH="Basic $(printf 'team-view-fixture-admin:%s' "$pass" | base64 -w0)"
"$cds" >"$output/cds.log" 2>&1 & cds_pid=$!
export COACH_VIEW_CDS="http://127.0.0.1:$cdsport"
for _ in $(seq 1 80); do curl -fsS "$COACH_VIEW_CDS/api/contests/$CDS_CONTEST_ID/scoreboard" >"$output/cds-scoreboard.json" 2>/dev/null && break; sleep .25; done
curl -fsS "$COACH_VIEW_CDS/api/contests/$CDS_CONTEST_ID/scoreboard" >"$output/cds-scoreboard.json"
teams_url="$COACH_VIEW_CDS/api/contests/$CDS_CONTEST_ID/teams"
for role in anonymous presentation; do
  auth=()
  [[ "$role" != presentation ]] || auth=(-u "presentation:$CDS_PRESENTATION_TOKEN")
  for _ in $(seq 1 80); do
    curl -fsS "${auth[@]}" "$teams_url" >"$output/$role-ready.json" 2>/dev/null &&
    grep -Fq "$COACH_VIEW_OWN_ID" "$output/$role-ready.json" &&
    grep -Fq "$COACH_VIEW_OTHER_ID" "$output/$role-ready.json" && break
    sleep .25
  done
  grep -Fq "$COACH_VIEW_OWN_ID" "$output/$role-ready.json"
  grep -Fq "$COACH_VIEW_OTHER_ID" "$output/$role-ready.json"
done


media_port="${DJ_COACHVIEW_MEDIAPORT:-39227}"
media="http://127.0.0.1:$media_port/fixture.ts"
mkdir -p "$tmp/media" "$tmp/client"
export XDG_CACHE_HOME="$tmp/cache"
mkdir -p "$XDG_CACHE_HOME"
ln -s "$official/lib" "$tmp/client/lib"
ffmpeg -hide_banner -loglevel error -f lavfi -i color=c=magenta:s=320x192:r=25 \
  -t 30 -c:v libx264 -pix_fmt yuv420p -f mpegts "$tmp/media/fixture.ts"
python3 -m http.server "$media_port" --bind 127.0.0.1 --directory "$tmp/media" >"$output/media.log" 2>&1 & media_pid=$!
for _ in {1..40}; do curl -fsSI "$media" >/dev/null 2>&1 && break; sleep .1; done
curl -fsSI "$media" >/dev/null
printf '{"kind":"desktop_stream","owner_ref":"%s","name":"Synthetic magenta fixture","url":"%s","public":false}' "$COACH_VIEW_OWN_ID" "$media" |
  curl -fsS -H "Authorization: Bearer $CDS_ADMIN_TOKEN" -H 'Content-Type: application/json' --data-binary @- \
  "$COACH_VIEW_CDS/api/cds/contests/$CDS_CONTEST_ID/media" >"$output/registration.json"
curl -fsS -u "coach:$COACH_VIEW_COACH_TOKEN" "$teams_url" | grep -Fq "$media"
export DISPLAY="127.0.0.1:$display" XAUTHORITY="$tmp/Xauthority"
touch "$XAUTHORITY"
chmod 600 "$XAUTHORITY"
xauth add "$DISPLAY" MIT-MAGIC-COOKIE-1 "$(openssl rand -hex 16)"
"$xvfb" ":$display" -screen 0 1280x720x24 -listen tcp -nolisten unix -auth "$XAUTHORITY" >"$output/xvfb.log" 2>&1 & xvfb_pid=$!
for _ in {1..80}; do xwininfo -root >/dev/null 2>&1 && break; sleep .1; done
xwininfo -root >/dev/null
(
  cd "$tmp/client"
  unset http_proxy https_proxy all_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY
  exec "$java" -Djava.io.tmpdir="$tmp/client" -cp 'lib/*' org.icpc.tools.coachview.CoachView \
    "$COACH_VIEW_CDS/api/contests/$CDS_CONTEST_ID" coach "$COACH_VIEW_COACH_TOKEN"
) >"$tmp/client.log" 2>&1 & coach_pid=$!
redact(){
  sed "s/$COACH_VIEW_COACH_TOKEN/[fixture token]/g" "$tmp/client.log" >"$output/coach-view.log"
}
for _ in {1..90}; do
  xwininfo -root -tree >"$output/window-tree.txt" 2>/dev/null
  grep -Fq 'Coach View' "$output/window-tree.txt" && break
  if ! kill -0 "$coach_pid" 2>/dev/null; then redact; exit 1; fi
  sleep .2
done
redact
import -window root "$output/before.png"
"$java" conformance/clients/coach-view-select.java
for _ in {1..25}; do
  redact
  grep -Eq 'GET /fixture.ts' "$output/media.log" && break
  grep -q 'Error playing media' "$output/coach-view.log" && break
  sleep .2
done
sleep 1
redact
import -window root "$output/selected.png"
tesseract "$output/selected.png" stdout >"$output/selected.txt" 2>"$output/tesseract.log"
grep -Fxq "Fixture Team" "$output/selected.txt"
grep -Fq "Rank Solved Penalty" "$output/selected.txt"
grep -Fq "42" "$output/selected.txt"
"$java" conformance/clients/coach-view-select.java desktop
sleep 2
redact
import -window root "$output/playback.png"
magenta="$(convert "$output/playback.png" -fuzz 12% -fill black +opaque magenta -fill white -opaque magenta -colorspace gray -format '%[fx:mean]' info:)"
printf 'Decoded synthetic magenta pixel fraction: %s\n' "$magenta" | tee "$output/rendering.txt"
if ! awk -v ratio="$magenta" 'BEGIN { exit !(ratio > 0.05) }'; then exit 1; fi
grep -Eq 'GET /fixture.ts' "$output/media.log"
printf 'Evidence: %s\n' "$output"
