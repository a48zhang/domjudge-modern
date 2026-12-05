#!/bin/sh
# Initramfs entrypoint: never run on the host.
set -eu
export PATH=/bin:/usr/sbin:/usr/bin
busybox mount -t devtmpfs devtmpfs /dev
exec </dev/console >/dev/console 2>&1
busybox mount -t proc proc /proc
busybox mount -t sysfs sysfs /sys
busybox ip link set lo up
for x in libcrc32c nfnetlink nf_tables; do busybox insmod "/fixture/$x.ko"; done
nft list tables
uname -r
nft --version
export DOJ_TUNNEL_GUEST_FILTER=/fixture/guest-filter.sh
if /fixture/path_migration --ignored --nocapture --test-threads=1; then
  echo TUNNEL_MIGRATION_GUEST_COMPLETE
else
  echo TUNNEL_MIGRATION_GUEST_FAILED
fi
busybox poweroff -f
