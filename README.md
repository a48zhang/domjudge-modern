# DOMjudge 现代化重构

实施基线：`docs/spec.txt`（Drive 规格书在 2026-12-04 的版本，含任务级判题租约）。此仓库独立于 DOMjudge 原版、domjudge-compose 和 domcluster。

## 启动控制面

需要 Rust、PostgreSQL 17，以及已开通桶的 S3 兼容对象存储。局域网数据库和 MinIO 的 Compose 配置见 `deploy/compose.yaml`。生产环境应在独立步骤执行迁移。

```sh
export DATABASE_URL=postgresql://USER:PASSWORD@HOST:5432/domjudge
export DOMJUDGE_JWT_SECRET='替换为独立随机值，至少 32 字节'
export DOJ_S3_BUCKET=domjudge
# 对接 MinIO 时额外设置 DOJ_S3_ENDPOINT、DOJ_S3_REGION 和 AWS 访问凭据
cargo run -p domjudge-server -- migrate
cargo run -p domjudge-server -- bootstrap-admin jury < password-file
cargo run -p domjudge-server
```

默认监听 9000，可用 `DOMJUDGE_BIND` 指定地址。FC 自定义运行时使用 `FC_CUSTOM_LISTEN_PORT`。Web 开发代理通过 `VITE_DEV_API=http://127.0.0.1:9000 npm run dev` 连接控制面。

权责：`apps/server` 仅装配控制面，模块代码在 `modules`，数据写入归各模块。评测节点通过 HTTP 租用任务并上报结果，无数据库凭据。

验收范围和当前证据见 `conformance/README.md`。

实时 Shadow 对比的远端 CCS 基础 URL 由部署配置 DOMJUDGE_SHADOW_CCS_BASE 指定。需要 Basic Auth 时同时设置 DOMJUDGE_SHADOW_CCS_USERNAME 和 DOMJUDGE_SHADOW_CCS_PASSWORD。

可选应用：`apps/cds`（对外比赛数据）、`apps/tunnel`（赛场通联与主备配置）、`apps/print-agent`（现场打印代理）。它们分别部署，控制面无需装入这些进程。各自 README 记录运行参数。
