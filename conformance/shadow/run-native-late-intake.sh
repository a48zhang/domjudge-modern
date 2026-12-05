#!/usr/bin/env bash
# Reuse the staged 9.0.2 no-NIC shadow guest, booting only MariaDB and stock PHP.
set -euo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
p=${DJ_SHADOW_GUEST_ROOT:?set DJ_SHADOW_GUEST_ROOT to the staged dual fixture root}
d=$(mktemp -d "${TMPDIR:-/tmp}/domjudge-stock-late.XXXXXX")
trap 'rm -r "$d"' EXIT
mkdir "$d/shadow"
proof=${DJ_STOCK_LATE_LOG:-"$p/dual/native-late-intake.log"}
install -m644 "$here/native-late-intake.py" "$d/shadow/native.py"
# Preserve the stock initialization in the known guest; omit the modern stack.
awk '/^\. \/shadow\/init-dual-runtime.sh/{exit} {print}' "$p/dual/retry-4/init-shadow" >"$d/init-shadow"
cat >>"$d/init-shadow" <<'GUEST'
PHP_CLI_SERVER_WORKERS=4 $bb su -p -s /bin/sh -c 'exec php -S 127.0.0.1:18080 -t /shadow/install/domserver/webapp/public /shadow/router.php' agent >php.log 2>&1 &
for i in $(seq 1 120); do
 if curl -sS --max-time 1 http://127.0.0.1:18080/api >/dev/null 2>&1; then break; fi
 sleep .25
done
python3 /shadow/native.py
echo SHADOW_GUEST_COMPLETE
GUEST
chmod 0755 "$d/init-shadow"
image="$d/image.cpio.gz"
cp --reflink=auto "$p/dual/dual-guest-retry4.cpio.gz" "$image"
(
  cd "$d"
  printf '%s\0' ./shadow ./shadow/native.py ./init-shadow |
    "$p/guest/usr/bin/cpio" --null --quiet -o -H newc --owner=0:0 | gzip -1
) >> "$image"
LD_LIBRARY_PATH="$p/guest/usr/lib/x86_64-linux-gnu" timeout 350 \
  "$p/host/usr/bin/qemu-system-x86_64" -L "$p/host/usr/share/qemu" \
  -bios "$p/host/usr/share/seabios/bios-256k.bin" \
  -machine pc,accel=tcg -cpu max -m 4096 -smp 3 -nodefaults -display none -serial stdio \
  -monitor none -nic none -no-reboot \
  -kernel "$p/kernel/boot/vmlinuz-6.12.117+deb13-cloud-amd64" -initrd "$image" \
  -append 'console=ttyS0 quiet panic=1 rootfstype=ramfs rdinit=/init-shadow' |
  tee "$proof"
grep -q 'STOCK_LATE_RECEIPT_HTTP200_SOURCE_COLLECTION_FEED_SCORE_EXACT' "$proof"
grep -q 'STOCK_LATE_MANUAL_DISABLE_REJECTED_HTTP400' "$proof"
grep -q 'SHADOW_GUEST_COMPLETE' "$proof"
