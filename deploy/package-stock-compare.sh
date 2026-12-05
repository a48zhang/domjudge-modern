#!/usr/bin/env bash
# Build the original DOMjudge 9.0.2 comparator for a Linux judgehost architecture.
set -euo pipefail
source_tree=${1:?usage: package-stock-compare.sh DOMJUDGE_9_0_2_SOURCE OUTPUT.zip}
output=${2:?usage: package-stock-compare.sh DOMJUDGE_9_0_2_SOURCE OUTPUT.zip}
source_file="$source_tree/sql/files/defaultdata/compare/compare.cc"
expected=afbecbd95ceb916c9532b2d6ad402bff694e3232d782bcafdb0b30e8ded5f87b
printf '%s  %s\n' "$expected" "$source_file" | sha256sum --check --status
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
"${CXX:-g++}" -O2 -std=c++17 -static -s "$source_file" -o "$work/run"
python3 - "$work/run" "$output" <<'PY'
import pathlib, stat, sys, zipfile
program, output = map(pathlib.Path, sys.argv[1:])
info = zipfile.ZipInfo("run")
info.create_system = 3
info.external_attr = (stat.S_IFREG | 0o755) << 16
info.compress_type = zipfile.ZIP_DEFLATED
with zipfile.ZipFile(output, "w") as archive:
    archive.writestr(info, program.read_bytes())
PY
sha256sum "$output"
