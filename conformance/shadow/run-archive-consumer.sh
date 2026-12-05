#!/usr/bin/env bash
# Uses the disposable no-NIC dual-judging guest described in native-shadow acceptance.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
p=${DJ_SHADOW_GUEST_ROOT:?set DJ_SHADOW_GUEST_ROOT to the staged dual fixture root}
core=${DJ_SERVER_BIN:-"$root/target/debug/domjudge-server"}
proof=${DJ_SHADOW_ARCHIVE_ARTIFACTS:-"$p/archive-consumer"}
mkdir -p "$proof"
dir=$(mktemp -d "${TMPDIR:-/tmp}/domjudge-archive-layer.XXXXXX")
image="$dir/archive-consumer-initrd.cpio.gz"
trap 'rm -r "$dir"' EXIT
mkdir "$dir/shadow"
direction=${DJ_SHADOW_ARCHIVE_DIRECTION:-native-consumer}
members=(./shadow ./shadow/native.py ./shadow/domjudge-server)
case "$direction" in
  native-consumer)
    fixture=native-archive-consumer.py
    marker=NATIVE_ARCHIVE_READBACK_EXACT
    memory=3072
    ;;
  native-source)
    fixture=native-dual-judging.py
    marker=NATIVE_ARCHIVE_IMPORT_ACTUAL_SOURCE_AND_EFFECTIVE_RESULTS_EXACT
    memory=6656
    sed 's/seq 1 100/seq 1 400/' "$p/dual/retry-4/init-shadow" >"$dir/init-shadow"
    chmod 0755 "$dir/init-shadow"
    members+=(./init-shadow)
    ;;
  *) printf 'Unsupported archive direction: %s\n' "$direction" >&2; exit 2 ;;
esac
install -m644 "$root/conformance/shadow/$fixture" "$dir/shadow/native.py"
install -m755 "$core" "$dir/shadow/domjudge-server"
cp --reflink=auto "$p/dual/dual-guest-retry4.cpio.gz" "$image"
(
  cd "$dir"
  printf '%s\0' "${members[@]}" |
    "$p/guest/usr/bin/cpio" --null --quiet -o -H newc --owner=0:0 | gzip -1
) >> "$image"
LD_LIBRARY_PATH="$p/guest/usr/lib/x86_64-linux-gnu" timeout 430 \
  "$p/host/usr/bin/qemu-system-x86_64" -L "$p/host/usr/share/qemu" \
  -bios "$p/host/usr/share/seabios/bios-256k.bin" \
  -machine pc,accel=tcg -cpu max -m "$memory" -smp 3 -nodefaults -display none -serial stdio \
  -monitor none -nic none -no-reboot \
  -kernel "$p/kernel/boot/vmlinuz-6.12.117+deb13-cloud-amd64" -initrd "$image" \
  -append 'console=ttyS0 quiet panic=1 rootfstype=ramfs rdinit=/init-shadow' \
  |& tee "$proof/guest.log"
grep -q "$marker" "$proof/guest.log"
if [[ "$direction" == native-consumer ]]; then
  grep -q 'NATIVE_ARCHIVE_CLARIFICATIONS_EXACT' "$proof/guest.log"
fi
grep -q '^SHADOW_GUEST_COMPLETE' "$proof/guest.log"
