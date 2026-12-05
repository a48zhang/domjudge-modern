#!/usr/bin/env bash
# Official Presentation Admin + Client, with a real disposable local CDS.
set -euo pipefail
HERE="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$HERE/../.."
: "${DJ_ADMIN_CLASSES:?compiled unmodified official PresAdmin class and resource directory}"
: "${DJ_OFFICIAL_LIB:?official release lib directory}"
: "${DJ_ADMIN_CATALOG:?official native admin catalog ZIP}"
: "${DJ_PRESENT_ARTIFACTS:?new local evidence directory}"
D="${DJ_TOOLCHAIN:-/workspace/shared/domjudge-toolchain}"
. "$D/pg-env.sh"
xvfb="${Xvfb_BIN:-Xvfb}"
output="$DJ_PRESENT_ARTIFACTS"
umask 077
mkdir -p "$output"
output="$(cd "$output" && pwd)"
tmp="$(mktemp -d)"
pg_port="${DJ_ADMIN_PG_PORT:-55487}"
cds_port="${DJ_ADMIN_CDS_PORT:-39328}"
admin_display="${DJ_ADMIN_DISPLAY:-107}"
client_display="${DJ_PRESENT_DISPLAY:-108}"
admin=''; client=''; x1=''; x2=''; front=''; cds=''
cleanup() {
  for proc in "$admin" "$client"; do
    [[ -z "$proc" ]] || kill -- "-$proc" 2>/dev/null || kill "$proc" 2>/dev/null || true
  done
  for proc in "$front" "$cds" "$x1" "$x2"; do
    [[ -z "$proc" ]] || kill "$proc" 2>/dev/null || true
  done
  for proc in "$admin" "$client" "$front" "$cds" "$x1" "$x2"; do
    [[ -z "$proc" ]] || wait "$proc" 2>/dev/null || true
  done
  pg_ctl -D "$tmp/pg" -m fast stop >/dev/null 2>&1 || true
  rm -rf -- "$tmp"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
secret(){ openssl rand -hex 32; }
export CDS_ADMIN_TOKEN="$(secret)" CDS_WEBHOOK_TOKEN="$(secret)" CDS_PRESENTATION_TOKEN="$(secret)"
export CDS_NATIVE_PRESENTATION_CLASS=org.icpc.tools.presentation.contest.internal.presentations.StaticLogoPresentation
export CDS_NATIVE_CATALOG_ZIP="$tmp/logo-catalog.zip"

python3 - "$DJ_ADMIN_CATALOG" "$CDS_NATIVE_CATALOG_ZIP" "$CDS_NATIVE_PRESENTATION_CLASS" <<'PY'
import sys, xml.etree.ElementTree as ET, zipfile
src, dst, target = sys.argv[1:]
manifest = "META-INF/presentations.xml"
with zipfile.ZipFile(src) as source:
    original = ET.fromstring(source.read(manifest))
    one = [item for item in original if item.tag == "presentation" and item.attrib.get("class") == target]
    assert len(one) == 1
    root = ET.Element(original.tag, original.attrib)
    root.append(one[0])
    with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as fixture:
        fixture.writestr(manifest, ET.tostring(root, encoding="utf-8", xml_declaration=True))
        if image := one[0].attrib.get("image"):
            fixture.writestr(image, source.read(image))
PY
initdb -D "$tmp/pg" -U agent -A trust --no-locale -E UTF8 >/dev/null
pg_ctl -D "$tmp/pg" -o "-h 127.0.0.1 -p $pg_port -c unix_socket_directories=" -l "$tmp/pg.log" -w start >/dev/null
export CDS_DATABASE_URL="postgresql://agent@127.0.0.1:$pg_port/postgres" CDS_BIND="127.0.0.1:$cds_port"
"${CDS_BIN:-$PWD/target/debug/domjudge-cds}" >"$tmp/cds.log" 2>&1 & cds=$!
for _ in {1..80}; do
  curl -fsS "http://$CDS_BIND/healthz" >/dev/null 2>&1 && break
  kill -0 "$cds" 2>/dev/null || { cat "$tmp/cds.log" >&2; exit 1; }
  sleep .1
done
psql -qAX -v ON_ERROR_STOP=1 "$CDS_DATABASE_URL" <<'SQL'
INSERT INTO cds_entities(contest_id,surface,kind,external_id,body) VALUES
 ('native-display-fixture','public','contest','','{"id":"native-display-fixture","name":"Native Display Fixture","duration":"5:00:00"}'),
 ('native-display-fixture','restricted','contest','','{"id":"native-display-fixture","name":"Native Display Fixture","duration":"5:00:00"}'),
 ('native-display-fixture','public','state','','{}'),
 ('native-display-fixture','restricted','state','','{}');
SQL
DJ_REMOTE_CDS_PORT="$cds_port" DJ_REMOTE_TLS_READY_FILE="$tmp/ready" "$HERE/run-resolver-remote.sh" hold >"$output/tls.json" 2>"$tmp/tls.log" & front=$!
for _ in {1..100}; do [[ ! -s "$tmp/ready" ]] || break; kill -0 "$front" 2>/dev/null || exit 1; sleep .05; done
[[ -s "$tmp/ready" ]] || { cat "$tmp/tls.log" >&2; exit 1; }
mapfile -t tls <"$tmp/ready"
base="https://localhost:${tls[0]}"
curl -fsS --cacert "${tls[1]}" -D "$output/discovery-headers.txt" "$base/" >/dev/null
grep -iq '^ICPC-Tools: CDS' "$output/discovery-headers.txt"
keytool -importcert -noprompt -storetype PKCS12 -keystore "$tmp/roots.p12"   -storepass fixture-trust -alias local-ca -file "${tls[1]}" >/dev/null 2>&1
export JAVA_TOOL_OPTIONS="${JAVA_TOOL_OPTIONS:-} -Djavax.net.ssl.trustStore=$tmp/roots.p12 -Djavax.net.ssl.trustStorePassword=fixture-trust"
export SWT_GTK3=1 GDK_SCALE=1
"$xvfb" ":${admin_display}" -screen 0 1280x720x24 -listen tcp -nolisten unix -ac >"$tmp/admin-x.log" 2>&1 & x1=$!
"$xvfb" ":${client_display}" -screen 0 1280x720x24 -listen tcp -nolisten unix -ac >"$tmp/client-x.log" 2>&1 & x2=$!
for d in "$admin_display" "$client_display"; do
  for _ in {1..60}; do DISPLAY="127.0.0.1:$d" xdpyinfo >/dev/null 2>&1 && break; sleep .1; done
  DISPLAY="127.0.0.1:$d" xdpyinfo >/dev/null
done

mkdir -p "$tmp/admin"/{jvm,home} "$tmp/client"/{jvm,home}
(
  cd "$tmp/client"
  export DISPLAY="127.0.0.1:$client_display" XDG_CACHE_HOME="$tmp/client/cache"
  exec setsid java -Duser.home="$tmp/client/home" -Djava.io.tmpdir="$tmp/client/jvm" -cp "$DJ_OFFICIAL_LIB/*"     org.icpc.tools.presentation.contest.internal.ClientLauncher "$base/api/contests/native-display-fixture" display-fixture "$CDS_PRESENTATION_TOKEN" --name 'Fixture Display'
) >"$tmp/client/console.log" 2>&1 & client=$!
(
  cd "$tmp/admin"
  export DISPLAY="127.0.0.1:$admin_display" XDG_CACHE_HOME="$tmp/admin/cache"
  exec setsid java -Duser.home="$tmp/admin/home" -Djava.io.tmpdir="$tmp/admin/jvm" -cp "$DJ_ADMIN_CLASSES:$DJ_OFFICIAL_LIB/*"     org.icpc.tools.presentation.admin.internal.Admin "$base" admin-fixture "$CDS_ADMIN_TOKEN"
) >"$tmp/admin/console.log" 2>&1 & admin=$!

diagnose(){
  python3 - "$tmp" "$output" <<'PY'
import os, pathlib, re, sys
root, output = map(pathlib.Path, sys.argv[1:])
secrets = [os.environ[k] for k in ("CDS_ADMIN_TOKEN", "CDS_PRESENTATION_TOKEN", "CDS_WEBHOOK_TOKEN")]
for side in ("admin", "client"):
    files = sorted((root / side / "logs").glob("*.log")) + [root / side / "console.log"]
    keep = []
    for file in files:
        if not file.exists(): continue
        for line in file.read_text(errors="replace").splitlines():
            if file.name == "console.log" or re.search(r"clients|connected|catalog|presentations|Initializing presentation|StaticLogoPresentation|\bERROR\b|Exception|Failed", line, re.I):
                if re.search(r'\bcontents\b', line, re.I):
                    # Catalog messages can carry a large binary base64 value.
                    continue
                for secret in secrets:
                    line = line.replace(secret, "<redacted>")
                keep.append(line[:800])
    (output / (side + "-trace.txt")).write_text("\n".join(keep)+"\n")
PY
}
fail(){ diagnose; echo "$*" >&2; exit 1; }
admin_win=''
admin_id(){
  DISPLAY="127.0.0.1:$admin_display" xwininfo -root -tree | awk '/"Presentation Admin"/ && !id {id=$1} END{print id}'
}
for _ in {1..100}; do
  kill -0 "$admin" 2>/dev/null && kill -0 "$client" 2>/dev/null || fail 'Native Admin or Client exited.'
  admin_win="$(admin_id)"
  if [[ -n "$admin_win" ]] && grep -Fq 'Fixture Display connected' "$tmp/client/console.log"; then break; fi
  sleep .25
done
[[ -n "$admin_win" ]] || fail 'Native Admin window not found.'
sleep 2
DISPLAY="127.0.0.1:$admin_display" xwininfo -id "$admin_win" >"$output/admin-window.txt"
DISPLAY="127.0.0.1:$admin_display" import -window root "$output/admin-before.png"
DISPLAY="127.0.0.1:$client_display" import -window root "$output/client-before.png"

if [[ -n "${DJ_ADMIN_CLICKS:-}" ]]; then
  read -ra coordinates <<<"$DJ_ADMIN_CLICKS"
else
  printf 'Inspect %s/admin-before.png; enter client X Y, Logo X Y, Apply X Y (relative to window):\n' "$output"
  read -ra coordinates
fi
DISPLAY="127.0.0.1:$admin_display" python3 "$HERE/presentation-admin-click.py" "$admin_win" "${coordinates[@]}"
for _ in {1..100}; do
  if grep -Eq 'Initializing presentation .*StaticLogoPresentation' "$tmp/client"/logs/*.log 2>/dev/null; then
    DISPLAY="127.0.0.1:$client_display" import -window root "$output/client-after.png"
    diagnose
    printf 'Official Admin switched its one targeted Client to StaticLogoPresentation. Evidence: %s\n' "$output"
    exit 0
  fi
  sleep .2
done
fail 'Official display did not initialize StaticLogoPresentation after the GUI action.'
