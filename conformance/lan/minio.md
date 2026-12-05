# 线下局域网对象存储验收：MinIO

2026-12-05（UTC+08:00），在无网卡的 Debian 13 QEMU TCG 测试虚拟机内完成两轮验收。PostgreSQL、MinIO 和控制面仅绑定虚拟机自身的 `127.0.0.1`，无需云服务。本页按原提交 `92614bd`、`cf4b92e` 的运行记录重建；归档恢复后的工作树未重新运行这两轮测试。

| 组件 | 实测版本 |
| --- | --- |
| MinIO | 官方签名标签 [`RELEASE.2025-04-22T22-12-26Z`](https://github.com/minio/minio/releases/tag/RELEASE.2025-04-22T22-12-26Z)，提交 `0d7408fc9969caf07de6a8c3a84f9fbb10a6739e`。以 Go 1.24.2 编译未修改的官方源码；实测 ELF SHA-256：`3969a85ad5b3dace6efe3f743b693e8640c77f93dd536226edfb44af38520c4a`。 |
| 控制面 | `31cb21ad8525b44ca5f05d8b5d885a208d650f34`；实测 ELF SHA-256：`135d3290b2cad7bc0ba2a1d4e14fc7797d493bdb6286b17628c2471e24cf3000`。 |
| 判题机 | runner 来自 `40972fd0dc09eaac5752faab2464a3fc2c19a723`；实测 ELF SHA-256：`b886b7fb757719b49abe2dd2b5e6403c016821df120c6f3564525de3ac302e8c`。使用 ioi/isolate 2.7 和 cgroup v2。 |
| 数据库与内核 | Debian PostgreSQL 17.12；Debian 6.12.117+deb13-amd64。 |

## 实测结果

- **控制面与对象存储。** 仓库的 `conformance/control_plane.py` 以 `DJ_SMOKE_S3=1` 运行。实际控制面登录、建赛、激活比赛和 NDJSON 事件读取通过。ICPC 题包经 MinIO 上传，活动题包版本经 PostgreSQL 切换。公开样例 ZIP 回读确认 `01.ans` 的原始字节为 `3\n`。MinIO 测试 bucket 出现 7 个内容寻址对象。串口输出 `MINIO_GUEST_PROBE_COMPLETE`，虚拟机正常关机。
- **真实判题。** 另一轮在同一离线环境加入 runner 与 isolate，沿用 [judgehost 完整提交用例](../judgehost/rootless-vm.md) 的可信 C++ 加法题，使用实际 MinIO。提交终态 **AC**，公开样例与隐藏测试均为 **AC**，公开榜单记录一题通过。从 MinIO 按 PostgreSQL 记录的 SHA-256 下载编译产物 ZIP，实际哈希与记录相同，归档中的 `program` 有 ELF 文件头。串口输出 `E2E_WORKER_API_S3_OK` 和 `MINIO_WORKER_PROBE_COMPLETE`，虚拟机正常关机。

## 复现

使用 Go 1.24.2 构建 Linux amd64 测试版 MinIO：

```bash
commit=0d7408fc9969caf07de6a8c3a84f9fbb10a6739e
curl -fsSL "https://codeload.github.com/minio/minio/tar.gz/$commit" | tar xz
cd "minio-$commit"
CGO_ENABLED=0 GOTOOLCHAIN=local go build -p 2 -buildvcs=false -trimpath -tags kqueue \
  -ldflags "-s -w -X github.com/minio/minio/cmd.Version=2025-04-22T22:12:26Z -X github.com/minio/minio/cmd.ReleaseTag=RELEASE.2025-04-22T22-12-26Z -X github.com/minio/minio/cmd.CommitID=$commit" \
  -o ../minio .
```

运行存储用例：提供空的 PostgreSQL 测试数据库与新建 MinIO 数据目录。真实 Linux 和独立 Debian 测试虚拟机均可运行。

```bash
export DATABASE_URL='postgresql://fixture@127.0.0.1:55441/postgres'
export AWS_ACCESS_KEY_ID=fixture-s3-key AWS_SECRET_ACCESS_KEY=fixture-s3-password
export DOJ_S3_BUCKET=guest-domjudge DOJ_S3_REGION=us-east-1
export DOJ_S3_ENDPOINT=http://127.0.0.1:9100
export DJ_SERVER_BIN=/path/to/domjudge-server
store="$(mktemp -d)"
MINIO_ROOT_USER="$AWS_ACCESS_KEY_ID" MINIO_ROOT_PASSWORD="$AWS_SECRET_ACCESS_KEY" \
  MINIO_BROWSER=off MINIO_UPDATE=off \
  /path/to/minio server --address 127.0.0.1:9100 "$store" &
minio_pid=$!
trap 'kill "$minio_pid"; wait "$minio_pid" || true' EXIT
curl --retry 15 --retry-connrefused --fail --silent "$DOJ_S3_ENDPOINT/minio/health/ready"
curl --fail --silent --show-error --aws-sigv4 'aws:amz:us-east-1:s3' \
  -u "$AWS_ACCESS_KEY_ID:$AWS_SECRET_ACCESS_KEY" -X PUT --data '' \
  "$DOJ_S3_ENDPOINT/$DOJ_S3_BUCKET"
conformance/run-local.sh control-s3
```

复现同一离线 TCG 配置时，复用 [judgehost Debian 测试镜像](../judgehost/rootless-vm.md)，归档基础文件时排除历史 `/fixtures`，追加一个含本次测试启动脚本与二进制的 gzip/newc 层。保留 `-nic none`，内核参数包含 `rootfstype=ramfs`；只在 guest 内开启 `lo`，PostgreSQL、MinIO、控制面分别绑定 55441、9100、9000。MinIO 使用 guest 内全新的 1 GiB tmpfs。存储用例启动包装器只负责迁移、建测试 bucket 和等待服务，并为软件仿真将 HTTP 等待时间放宽至至少 60 秒。完整提交用例保持原 judgehost 的 guest cgroup 配置和 C++ fixture，仅更换存储服务的启动参数与就绪端点。

## 单机托管 CAS 维护脚本

运行 python3 conformance/lan/cas-maintenance.py。测试实际执行 Bash 启动门、进程生命周期锁和维护脚本。夹具将 systemctl、Docker CLI、健康探测和回收命令替换为本机模拟器，不连接现有服务。断言已准入的 CLI 退出前不会重建存储；两个存储就绪后才进入回收；维护期间发出的新写入被阻塞；回收返回 17 时仍恢复原先活动的单元，并保留原进程退出码。该用例验证编排与加锁，不启动真实 systemd/Compose 或删除对象；实际对象删除由独立的 PostgreSQL + S3 CAS 测试覆盖。

成功时输出：LAN_CAS_GATE_COMPLETE cli-drained late-writer-blocked storage-recreated restore-after-failure=17。

数据面单独用当前代码在空环境中运行 `cargo test --offline --locked -p domjudge-shared -- --include-ignored`：临时回环 PostgreSQL 17.12、RustFS 1.0.7、随机命名的独立合成 bucket 和一次性凭据。2/2 通过。仅 7 字节的旧孤儿被删除，保留已引用清单与子对象、新对象及前缀外对象。此结果验证回收的数据面；未启用宿主机 systemd 定时器，也未执行真实 Compose 维护窗口。
