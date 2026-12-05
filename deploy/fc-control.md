# FC 控制面部署

- 构建：cargo build --release -p domjudge-server。在与目标 FC 自定义运行时同架构、兼容 libc 的环境构建。
- 产物：target/release/domjudge-server；启动命令 ./domjudge-server。配置同一自定义监听端口和 FC_CUSTOM_LISTEN_PORT。健康检查用 GET /healthz（204）。
- 运行时配置：DATABASE_URL、DOMJUDGE_JWT_SECRET、DOJ_S3_BUCKET、DOJ_S3_REGION、对象存储凭据和需要时的 DOJ_S3_ENDPOINT。数据库池 DOMJUDGE_DB_POOL 按函数实例上限与 RDS 可用连接总量计算。
- 在数据库内网运行 domjudge-server migrate；函数启动路径不运行迁移。管理员初始化使用 domjudge-server bootstrap-admin USERNAME，从标准输入读取密码。
- Runner 部署在有 cgroups v2 的独立 Linux 计算池。FC 不执行选手进程。
- React 产物部署至静态站点，边缘入口把同域 /api/ 路径代理给控制面。CCS NDJSON 路由保持流式响应，通过实际入口测空闲心跳和续传。

`deploy/package-control.sh` 在匹配目标运行时的构建环境中生成控制面和 CDS 各自的压缩包及 OpenAPI；不会创建函数或上传产物。CDS 使用独立数据源与运行配置，见 `apps/cds/README.md`。

Linux x86_64 的可移植构建可设置 `DJ_FC_TARGET=x86_64-unknown-linux-musl`，并准备对应 Rust target 和 musl C 编译器配置。此选项生成同一套程序的 musl 版本；二进制的本地启动验证与 FC 实例、触发器和公网入口验证分别记录。

FC 的 [HTTP 触发器支持 WebSocket](https://www.alibabacloud.com/help/en/functioncompute/configure-an-http-trigger-for-a-function-that-is-triggered-by-websocket-requests-1)，连接会受执行超时限制，客户端也没有跨连接实例亲和性。需要原生演示远控时，将同一 HTTPS 域名的 `/presentation/ws` 转发给单一常驻 CDS 进程；其余 CDS 读取端点可以继续通过 FC 提供。比赛数据和 Resolver 位置保存在 PostgreSQL，WebSocket 客户端名单和当前连接路由由常驻进程维护。多实例远控、线上证书和长连接重连须在目标入口验收。

`DOJ_SUBMISSION_INTERVAL_SECONDS` 可设置同一赛事、同一队伍的最短提交间隔（秒）。未设置或设置为 `0` 时不启用。JSON 与原生 CLI 入口共享 PostgreSQL 限额，重复提交同一请求 ID 不另占间隔。

控制面使用阿里云 FC [Web 函数](https://www.alibabacloud.com/help/en/functioncompute/does-function-compute-support-sse-streaming-response)处理浏览器 SSE。FC 使用 HTTP/1.1 源站响应的 `Transfer-Encoding: chunked` 识别流式响应；代理保留流式转发。验收地址使用赛场预定入口域名。

浏览器 SSE 使用 `conformance/fc-sse.py`：配置 `DJ_FC_CORE_URL`、`DJ_FC_SSE_CONTEST`、`DJ_FC_SSE_PROBLEM`、`DJ_FC_SSE_LANGUAGE`（UUID）和测试选手的 `DJ_FC_SSE_USER`、`DJ_FC_SSE_PASSWORD`。使用已经开赛的隔离测试赛事、允许 C++ 的求和题和未启用提交间隔的配置，运行期间不启动其他写入者。脚本留下两条合成提交，验收双连接与提交、源码读回并存，以及断线后从上一条 UUIDv7 游标恢复。

用 `conformance/fc-stream.py` 验收 CCS 流。设置 `DJ_FC_CORE_URL`、`DJ_FC_CCS_CONTEST`、`DJ_FC_CCS_USER`、`DJ_FC_CCS_PASSWORD`，以及同一隔离测试赛事中较早的游标 `DJ_FC_CCS_CURSOR` 和随后已知的事件 `DJ_FC_CCS_NEXT_EVENT`。用同一夹具分别走可达的 FC 直连入口和赛场预定域名，比较首行、已知续传事件的耗时，以及至少 125 秒内的空行心跳和最大行间隔。CCS 使用 `application/x-ndjson`，无事件时须在 120 秒内发空行；浏览器 SSE 另行验收。[CCS 事件流规范](https://ccs-specs.icpc.io/2022-07/contest_api#event-feed)

若入口沿用 Caddy 与 Cloudflare Tunnel，记录 `cloudflared` 版本和实际连接协议。HTTP/2 Tunnel 在 2025.4.1 已包含 NDJSON、未知长度和分块响应的即时刷新规则；2025.4.0 未包含该变更。Caddy 对未知长度的响应会立即刷新；保持默认设置以保留客户端断开时取消后端请求的行为。[cloudflared 变更](https://github.com/cloudflare/cloudflared/commit/73a9980f381a341f4f07abc7408574730e4e9f37) · [Caddy 流式转发](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy#streaming)

容量按目标区域 Quota Center 的实例上限、FC 每实例并发和开启长连接时实测的提交吞吐配置。[FC 配额与限制](https://www.alibabacloud.com/help/en/functioncompute/limits-of-usage)

实际本地控制面使用 FC 监听端口配置，UUIDv7 续传后持续 126.1 秒，收到预置事件和 62 次心跳。此记录的请求地址为回环，未经过阿里云 FC 触发器或边缘代理。

### 阿里云 OSS

- 设置 `DOJ_S3_REGION`、`DOJ_S3_BUCKET`、`AWS_VIRTUAL_HOSTED_STYLE_REQUEST=true`。`DOJ_S3_ENDPOINT` 填完整 Bucket 地址。同区域 FC 与 runner 使用 `https://<bucket>.s3.oss-<region>-internal.aliyuncs.com`。控制面设置 `DOJ_S3_PROVIDER=oss`；源码按服务端计算的 SHA-256 写入相同内容，适配 [OSS PutObject 的条件写入限制](https://www.alibabacloud.com/help/en/oss/user-guide/0017-00000245)。
- 2025 年 3 月 20 日 00:00（UTC+08:00）后开通 OSS 的账号，在中国内地 Bucket 上通过默认公网域名调用对象接口会收到 HTTP 400 `PublicEndpointForbidden`（`0048-00000401`）。跨地域或赛场 runner 如果走公网，为受限 Bucket 绑定有 HTTPS 证书的自定义域名，并把 runner 的 `DOJ_S3_ENDPOINT` 设为该完整域名。[OSS 公网入口规则](https://www.alibabacloud.com/en/notice/oss_update_notice_policy_change_in_calling_data_api_operations_via_the_default_public_domain_name_45a?_p_lc=1)
- 当前 S3 客户端使用 AWS Signature V4、虚拟主机寻址和定长单对象请求。错误 `0002-00000033` 表示当前 OSS 环境未启用 [S3 兼容签名](https://www.alibabacloud.com/help/en/oss/user-guide/0002-00000033)。[OSS S3 入口与 SDK 配置](https://www.alibabacloud.com/help/en/oss/developer-reference/use-aws-sdks-to-access-oss)

验收使用同一个隔离 Bucket。在控制面网络和对象存储配置下运行：

```sh
DOJ_S3_PROVIDER=oss cargo test -p domjudge-server --test oss_cas -- --ignored --nocapture
```

在 runner 的实际网络和对象存储配置下，把控制面输出的摘要设为 `DIGEST` 并运行：

```sh
DJ_OSS_PROBE_RUNNER_DIGEST="$DIGEST" cargo test -p domjudge-server --test oss_cas -- --ignored --nocapture
```

控制面以真实提交源码适配器重复写入同一对象，再通过 HEAD 核对长度。runner 使用空本地缓存读取该对象并验证摘要。`cargo test` 可在构建机编译测试程序，再把测试二进制复制到控制面和 runner 网络中的同架构机器执行。测试留下一个小型合成对象。

`conformance/fc-local.sh` 用两个一次性 PostgreSQL 数据库启动同版本的
核心与 CDS，根据各自的 `FC_CUSTOM_LISTEN_PORT` 监听。验收检查 CDS
库没有判题表、匿名榜单投影与核心逐行一致，以及 HTTP/1.1 SSE 响应分块发送初始帧。传入 `DJ_PG_BIN`，
以及相应的 `DJ_SERVER_BIN` 和 `DJ_CDS_BIN`。此命令验证本地端口契约和数据库隔离。
