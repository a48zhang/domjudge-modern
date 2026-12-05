# DOMjudge Modern

DOMjudge Modern 是面向 ICPC 程序设计竞赛的评测与赛务平台。本仓库维护 React 前端、Rust 控制面、独立判题节点、部署配置和兼容性测试。

- **赛务与交题**：队伍交题、实时榜单、澄清、气球和打印；裁判可管理赛事、题包、判题节点和重判。
- **判题**：控制面使用 PostgreSQL 17 和 S3 兼容对象存储。Linux 判题节点通过 HTTP 领取任务，在 isolate 与 cgroups v2 中运行选手程序。
- **兼容**：提供 ICPC Contest API、NDJSON 事件流以及原版 DOMjudge 提交客户端接口；ICPC Tools 和 BAPCtools 的已验收范围见[兼容性记录](conformance/README.md)。

## 代码布局

| 路径 | 职责 |
| --- | --- |
| [`web/`](web/) | 公开榜单、选手端和裁判端 |
| [`apps/server/`](apps/server/) | Axum 控制面及路由装配 |
| [`modules/`](modules/) | 身份、题库、赛事、判题、CDS 和赛场通联等模块 |
| [`apps/runner/`](apps/runner/) | Linux 判题节点 |
| [`migrations/`](migrations/) | PostgreSQL 建表与迁移 |
| [`deploy/`](deploy/) | 控制面和局域网部署 |
| [`conformance/`](conformance/) | 兼容性与端到端验收 |

## 本地开发

准备 Rust、Node.js、PostgreSQL 17 和已创建的 S3 兼容存储桶。可用 [Compose 配置](deploy/compose.yaml)启动 PostgreSQL 与 MinIO，连接参数见[局域网部署](deploy/lan.md)。

在已配置 `DATABASE_URL`、`DOMJUDGE_JWT_SECRET` 及对象存储参数的终端启动控制面：

```sh
cargo run --locked -p domjudge-server -- migrate
cargo run --locked -p domjudge-server -- bootstrap-admin jury < password-file
cargo run --locked -p domjudge-server
```

在另一个终端启动前端。默认将 `/api` 转发到 `127.0.0.1:9000`：

```sh
cd web
npm ci
npm run dev
```

## 部署与验收

- [局域网同源部署](deploy/lan.md) · [阿里云 FC 控制面部署](deploy/fc-control.md)
- [判题节点](apps/runner/README.md) · [CDS](apps/cds/README.md) · [赛场通联](apps/tunnel/README.md) · [打印代理](apps/print-agent/README.md)
- [前端开发与测试](web/README.md) · [规格与兼容性验收记录](conformance/README.md)
