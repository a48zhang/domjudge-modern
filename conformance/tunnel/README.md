# 隧道实测：IPv6 直连切换到 HTTPS Relay 并恢复

2026-12-05（UTC+08:00），在无网卡 Debian 测试虚拟机内运行 `modules/tunnel/tests/path_migration.rs`。使用 iroh 1.6.0、QEMU TCG 10.0.13、Debian 内核 `6.12.117+deb13-cloud-amd64` 及 nftables 1.1.3。两端保持同一对 EndpointId、同一条 QUIC 连接和同一个 SSE 流。Relay 使用虚拟机回环上的 HTTPS、测试 CA 及禁用 UDP 的服务配置。

| 阶段 | 实际选择的传输 | SSE 实测 |
| --- | --- | --- |
| UDP 正常 | IPv6 QUIC 直连 | 收到 `direct` |
| 虚拟机防火墙双向丢弃测试端口的 UDP | TLS HTTPS Relay | 丢包计数大于零，同一流收到 `relay` |
| 移除丢包规则 | 恢复 IPv6 QUIC 直连 | 同一流收到 `restored` |

测试以 iroh 的 `Connection::paths()` 中当前选中的路径为准。切换期间未重建连接或 SSE 流，未显式通知 iroh 网络变化。串口记录 `TUNNEL_MIGRATION_GUEST_COMPLETE`，1/1 通过，虚拟机正常关机。本次测试 ELF SHA-256：`98ff0c8fbf1e051e2424c75ad44a0cde1d7cb3b8541373d18ff357dff03e6c36`。

本用例覆盖实际 iroh 客户端与固定源站 connector 的传输迁移；场内 HTTP 入口另见 `modules/tunnel/tests/fixed_origin.rs`。本次未使用真实双对称 NAT、赛场公网链路或公网 ACME。

## 复现

```bash
cargo test --locked -p domjudge-tunnel --test path_migration --no-run --message-format=json
```

使用 Cargo 记录的测试可执行文件，准备独立、无网卡的 Debian x86-64 测试虚拟机。按 [现有 QEMU 测试环境说明](../judgehost/rootless-vm.md) 准备 QEMU 数据与 Debian 签名内核包。在 guest 的临时根文件系统中放入：

- 静态 BusyBox 及 `sh`、`awk`、`uname` 的 BusyBox 链接；Debian `nftables` 包、测试 ELF 的动态链接库和加载器。
- 与 guest 内核完全匹配的签名内核包中提取的 `libcrc32c.ko`、`nfnetlink.ko`、`nf_tables.ko`（解压后置于 `/fixture/`）。`guest-init.sh` 在 guest 内按此前后顺序加载模块。
- 测试 ELF 为 `/fixture/path_migration`，`guest-filter.sh` 为 `/fixture/guest-filter.sh`，`guest-init.sh` 为 `/init`。工作目录须具备 `/dev`、`/proc`、`/sys`。

```bash
(cd "$GUEST_ROOT" && find . -print0 | cpio --null --quiet -o -H newc --owner=0:0 | gzip -1) > "$INITRAMFS"
timeout 180 qemu-system-x86_64 -L "$QEMU_SHARE" -bios "$SEABIOS" \
  -machine pc,accel=tcg -cpu max -m 512M -smp 2 -nodefaults \
  -display none -serial stdio -monitor none -nic none -no-reboot \
  -kernel "$VMLINUX" -initrd "$INITRAMFS" \
  -append 'console=ttyS0 quiet panic=1 rootfstype=ramfs rdinit=/init'
```

确认三个 `SELECTED` 和三个 `SAME_CONNECTION_SSE` 阶段标记，以及最终的 `TUNNEL_MIGRATION_GUEST_COMPLETE`。

## 赛场入口主备切换与 POST 单次送达

在 Debian 13 x86-64 回环环境，使用 [Debian Security HAProxy 3.0.11-1+deb13u5](https://packages.debian.org/en/trixie/amd64/haproxy/download) 运行实际 HTTP 入口。安装包 SHA-256：`7c3e5e2c47d0906a192d3a0b76924ba0d87f5d19e620789f4aa5c3375bd19ec0`。测试从仓库的 [HAProxy 配置](../../apps/tunnel/haproxy-venue.cfg) 渲染三个回环地址，保留 `inter 5s fall 2 rise 2`、`backup`、`retries 0` 和 `readyz` 健康检查。测试响应头 `X-Fixture-Backend` 标记 HAProxy 实际选择的后端。

| 同一 HAProxy 监听地址的请求 | 实测 |
| --- | --- |
| 主入口正常；源站收到首个 POST 后断开响应 | 选中 `venue_a`，返回 502；首个 POST 在源站恰好收到一次 |
| 关闭主网关的 iroh 端点，继续监听 HTTP | 主网关 `/__venue/readyz` 返回 503；HAProxy 标记主网关 DOWN，启用仍返回 204 的备网关 |
| 从原监听地址发送新的 POST | 选中 `venue_b`，返回 204；新 POST 在源站恰好收到一次，首个 POST 的计数仍为 1 |

测试日志：`HAPROXY_SAME_LISTENER 127.0.0.1:45533 first=venue_a:502 backup=venue_b:204 consumed=1 new=1`。现有网关用例与 HAProxy 用例共 2/2 通过，用时 10.28 秒。测试范围为单机回环上的同一 HAProxy 进程与监听地址，未涉及实体场馆、DNS 或 VIP 漂移。

```bash
DJ_HAPROXY=/path/to/haproxy cargo test --offline --locked -p domjudge-tunnel \
  --test venue_ha -- --include-ignored --test-threads=1 --nocapture
```


## 题面 PDF 和生产静态资源缓存

在独立 PostgreSQL 与 S3 测试 Bucket 上启动带生产 `web/dist` 的控制面，
初始化 `smoke-admin`，用实际 connector 和 venue 建立到同一控制面的 iroh
连接。设置 `DJ_CACHE_ORIGIN_URL`、`DJ_CACHE_VENUE_URL` 和
`DJ_SMOKE_ADMIN_PASSWORD`，运行：

```sh
python3 conformance/tunnel/actual-cache.py
```

探针通过控制面导入一个含 PDF 的最小题包，经场内入口访问。开赛前公开入口
返回 404，开赛后匿名重复取到同一 PDF 时返回 `Age`；授权 PDF 维持
`private, no-store`。将测试比赛改为私有后，源站立即拒绝公开请求，
网关在 5 秒缓存期结束后也返回 404。同一入口重复取生产 Vite JS 命中网关缓存。
脚本会留下隔离测试赛事和题包。
