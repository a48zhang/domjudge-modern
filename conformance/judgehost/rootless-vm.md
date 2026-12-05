# Rootless QEMU judgehost acceptance

A normal unprivileged host process launched QEMU 10.0.13 with TCG and booted Debian's signed Linux 6.12.117 guest. The guest had its own RAM-backed root, kernel, namespace and cgroup hierarchy. It had no NIC, shared directories, mounted host devices, KVM or host privilege changes. This is a guest-kernel correctness test for the repository's trusted fixtures; it does not measure production judgehost timing, throughput or interoperability with a specific production worker deployment.

Fixture source base: `a359f761e3450612fdb5b1922956733f2c3a17c6`. Guest userspace: Debian trixie, GCC 14.2.0, Python 3.13.5 and signed ioi/isolate 2.7 from [its maintainer-documented repository](https://github.com/ioi/isolate#debian-packages). Isolate 2.7 does not accept `--cg-timing`; the tested runner used its default `--cg` cgroup accounting with `DOJ_ISOLATE_CG_TIMING` unset.

## Observations

- Guest cgroup v2 exposed `cpuset`, `cpu`, `memory` and `pids`, among other controllers. A minimal native isolate smoke returned the correct sum and cgroup metadata; the trusted spinning fixture returned `status:TO`.
- Both repository integration binaries passed with the guest worker at UID/GID 1000. The C++ smoke compiled once and ran the artifact in a separate box. The limit/checker case passed timeout, memory-limit, interactive and multi-pass assertions. A real guest memory-cgroup OOM kill of the bounded memory fixture was visible in the kernel log.
- The test VM powered down at the end. No kernel timing value from TCG is used as a venue benchmark.

## Reproduce

Use a new disposable staging directory. Use signed Debian trixie package indexes and the isolate maintainer's signed `trixie-isolate` index. Download packages as an ordinary host user; extract with `dpkg-deb -x` rather than installing them on the host:

1. Prepare a host QEMU prefix from `qemu-system-x86`, `qemu-system-common`, `qemu-system-data`, SeaBIOS and QEMU's dynamic dependencies. Extract the Debian amd64 `vmlinuz-6.12.117+deb13-amd64` from `linux-image-6.12.117+deb13-amd64`. This probe used Debian packages `1:10.0.13+ds-0+deb13u1` for QEMU and `6.12.117-1` for the kernel.
2. In the guest root extract stock `busybox-static`, `isolate`, `g++`, `python3` and their Debian dependency closures. Provide `/bin/sh` from BusyBox, a normal merged-/usr library layout, and the appropriate dynamic loader at `/lib64/ld-linux-x86-64.so.2`. The initramfs owner is guest root, not the process owner on the host. The `isolate` executable is guest-root-owned and setuid as in the package; it is never invoked on the host. The guest config uses `cg_root = /sys/fs/cgroup/isolate`, `subid_user = isolate`, and `isolate:60000:64` in both `/etc/subuid` and `/etc/subgid`.
3. On the host, build the actual Rust integration binaries and copy only the resulting executables into the guest's `/fixtures` directory, named `isolate_smoke` and `isolate_cases`. The Cargo JSON artifact records identify the executables exactly:

   ```sh
   cargo test -p domjudge-runner --no-run --test isolate_smoke --test isolate_cases --message-format=json
   ```

4. The guest `/init` mounts its own filesystems and runs those two tests. Create mountpoints and an ordinary `worker` guest entry in `/etc/passwd` and `/etc/group` before archiving. The following is the guest-only script:

   ```sh
   #!/bin/sh
   export PATH=/bin:/usr/bin:/sbin:/usr/sbin
   b=/bin/busybox
   $b mount -t devtmpfs devtmpfs /dev
   exec </dev/console >/dev/console 2>&1
   set -eu
   $b mkdir -p /dev/shm /dev/pts /run/isolate/locks /var/lib/isolate
   $b chmod 1777 /tmp /dev/shm
   $b mount -t devpts devpts /dev/pts
   $b mount -t proc proc /proc
   $b mount -t sysfs sysfs /sys
   $b mount -t cgroup2 none /sys/fs/cgroup
   echo '+cpu +cpuset +memory +pids' > /sys/fs/cgroup/cgroup.subtree_control
   $b mkdir /sys/fs/cgroup/isolate
   echo '+cpu +cpuset +memory +pids' > /sys/fs/cgroup/isolate/cgroup.subtree_control
   unset DOJ_ISOLATE_CG_TIMING
   export DOJ_RUN_ISOLATE_SMOKE=1 DOJ_ISOLATE=/usr/bin/isolate DOJ_BOX_ID_BASE=20
   $b su -p worker -c '/bin/busybox id && /fixtures/isolate_smoke --ignored --nocapture --test-threads=1'
   export DOJ_BOX_ID_BASE=30
   $b su -p worker -c '/bin/busybox id && /fixtures/isolate_cases --ignored --nocapture --test-threads=1'
   echo GUEST_PROBE_COMPLETE
   $b poweroff -f
   ```

5. Build and launch the offline initramfs. If using an extracted host QEMU prefix, call its dynamic loader with the corresponding library path. The actual QEMU flags used were:

   ```sh
   (cd "$GUEST_DIR" && find . -print0 | cpio --null --quiet -o -H newc --owner=0:0 | gzip -1 > "$INITRAMFS")
   timeout 150 qemu-system-x86_64 -L "$QEMU_SHARE" -bios "$SEABIOS" \
     -machine pc,accel=tcg -cpu max -m 1024M -smp 2 -nodefaults \
     -display none -serial stdio -monitor none -nic none -no-reboot \
     -kernel "$VMLINUX" -initrd "$INITRAMFS" \
     -append 'console=ttyS0 quiet panic=1 rdinit=/init'
   ```

Judge success from the two test outputs and `GUEST_PROBE_COMPLETE`, not the QEMU process status in isolation: a guest that panics and reboots can also end the host command.

## Full worker, control API, and S3 in one guest

The same rootless TCG setup also passed one assembled C++ submission using Debian PostgreSQL 17.12, RustFS 1.0.7, the Rust control server, and the Rust worker. All servers were bound only to that guest's loopback; QEMU still had `-nic none`. The application runs were built with `cargo build -p domjudge-server -p domjudge-runner-app --bins --message-format=json` at workspace base `40972fd0dc09eaac5752faab2464a3fc2c19a723`:

| Executable | SHA-256 |
| --- | --- |
| `domjudge-server` | `5573a94bbf39eb94ed8506c298a12b3aa806b12029c92d3f15d2aa1c6c6f7f8b` |
| `domjudge-runner` | `b886b7fb757719b49abe2dd2b5e6403c016821df120c6f3564525de3ac302e8c` |
| `rustfs` | `8943cca5bea1735dc924b52b3cdb5f4f62499dba092f0b74f43e80f5c395fba3` |

The expanded guest used `-m 2048M`, explicit `rootfstype=ramfs` and a bounded 300-second host deadline. Without the explicit root filesystem option, the large initramfs reported a write error during unpacking. The bounded HTTP client used 60-second requests because debug Argon2 password work under software CPU emulation exceeded the initial 12-second budget. This is a test harness timeout, not an inferred production threshold.

Inside the guest, enable only `lo`, use a disposable PostgreSQL data directory and a guest tmpfs for RustFS's single volume. Bind PostgreSQL to `127.0.0.1:55441`, RustFS to `127.0.0.1:9100` and the control server to `127.0.0.1:9000`. Create an S3 bucket with a normal signed path-style CreateBucket request and throwaway credentials. Migrate and bootstrap the control server against this guest PostgreSQL database. This fixture then uses the ordinary API and worker entry points:

1. Make team and judgehost accounts; mint a judgehost-scope token and register an enabled judgehost. Run the worker as guest UID 1000 with the registered ID/token, `DOJ_ISOLATE=/usr/bin/isolate`, `DOJ_BOX_ID_BASE=40`, and the same guest-local test bucket. The worker uses its HTTP and S3 clients; the verification script also queries PostgreSQL for the artifact hash. This disposable fixture used guest-loopback PostgreSQL trust and did not test database ACL isolation.
2. Upload and activate an ICPC ZIP with a two-number sum problem and two tests: sample `12 30` → `42` and secret `2 5` → `7`. Register a trusted compiler package (`run` marked executable) whose wrapper treats its first argument as the artifact and the second as the memory argument, then compiles remaining sources:

   ```sh
   #!/bin/sh
   out="$1"
   shift 2
   exec /usr/bin/g++ -O2 "$@" -o "$out"
   ```

3. Create and start a contest with its one team and problem. Upload a C++ sum source via `POST /api/judging/source` and submit its returned SHA-256 via `POST /api/judging/submissions`. Poll the staff submission detail until terminal, then inspect the public board and the stored artifact.
4. The terminal result was **AC**, with both sample and secret **AC** and one solve on the public board. The compiler artifact ZIP was fetched directly from S3 by its database-recorded SHA-256; the SHA-256 matched and the `program` entry had an ELF header. The guest then powered down normally.

This certifies the local worker/API/object-storage submission path with actual Linux cgroups and isolate. It does not certify a production cloud account, network route, throughput, cold-start objective or venue judging SLA.
