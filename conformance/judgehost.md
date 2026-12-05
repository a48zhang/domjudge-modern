# 本地验收入口

从仓库根目录执行 `conformance/run-local.sh`。Rust 工具链应与仓库构建环境一致；数据库验收使用一次性的 PostgreSQL 数据库，由运行者提供连接串。测试会写入数据和迁移，不清空数据库；重复运行时更换测试库。

| 命令 | 环境变量 | 实际验收 |
|---|---|---|
| `conformance/run-local.sh unit` | 无 | 工作区默认测试，包括 runner 的可信进程替身及 tunnel 的真实回环连接 |
| `conformance/run-local.sh identity-pg` | `IDENTITY_TEST_DATABASE_URL` | 账号、角色、JWT、Basic、API token 和 PostgreSQL 当前状态 |
| `conformance/run-local.sh problems-pg` | `DJ_PG_URL`，可创建 schema | 真实 PostgreSQL、内存对象存储；题包版本和样例读取 |
| `conformance/run-local.sh contest-pg` | `DJ_CONTEST_TEST_DATABASE_URL`，本机 `psql` | 赛程、名单及比赛运营的数据库契约 |
| `conformance/run-local.sh judging-pg` | `DJ_JUDGING_TEST_URL`，本机 `psql` | PostgreSQL 租约 SQL、评测 API 两节点领任务、过期代次与重判效果 |
| `conformance/run-local.sh cds-pg` | `CDS_TEST_DATABASE_URL` | CDS PostgreSQL 投影、续接与角色视图 |
| `conformance/run-local.sh control-pg` | `DATABASE_URL` | 启动实际控制面，运行 HTTP 登录、创建赛事、题目元数据、NDJSON |
| `conformance/run-local.sh control-s3` | `DATABASE_URL`、`DOJ_S3_BUCKET`，必要时 `DOJ_S3_ENDPOINT`，AWS/S3 凭据 | 额外通过真实对象存储上传合成 ICPC 题包、切换活动版本并下载公开样例 |

`control-pg` 和 `control-s3` 在本机随机回环端口启动服务器，生成仅供当次验收的登录口令，结束时停止该进程。可通过 `DJ_SMOKE_PORT` 指定回环端口。已有同一代码版本的控制面二进制时，可用 `DJ_SERVER_BIN` 指定路径并跳过构建。`control-s3` 等价于以 `DJ_SMOKE_S3=1` 运行 `control-pg`，两者均使用测试 bucket；保留合成题包内容寻址对象供检查，不应指向生产 bucket。

## 实机 isolate

在已配置 ioi/isolate 的专用 Linux 判题机执行。使用该判题机实际运行 worker 的本地账号，启用可用的 cgroups v2；镜像需有 `g++` 和位于 `/usr/bin/python3` 的 Python 3。为本次测试预留连续四个空闲 box ID（示例为 20–23）。

```bash
DOJ_RUN_ISOLATE_SMOKE=1 \
DOJ_BOX_ID_BASE=20 \
DOJ_ISOLATE=/usr/local/bin/isolate \
conformance/run-local.sh isolate
```

实机 smoke 编译可信的两整数加法程序，将产物写入测试用内存对象存储，再从第二个 isolate box 取回执行，检查接受结果及内存元数据。

在同一台专用判题机上，补充运行真实 CPU 超时、内存上限、交互、多轮反馈及计分验收。以下用例默认忽略。测试将使用指定的两个连续 isolate box ID，请使用预留的空闲编号。若生产 judgehost 使用 `DOJ_CPUSET` 或支持 `--cg-timing` 的 isolate 版本，可保留其相同的执行配置。

```bash
DOJ_RUN_ISOLATE_SMOKE=1 \
DOJ_BOX_ID_BASE=20 \
DOJ_ISOLATE=/usr/local/bin/isolate \
cargo test -p domjudge-runner --test isolate_cases -- --ignored
```

用例使用本地可信程序和内存对象存储：普通评测返回 TLE 和 MLE；交互题交换一次请求与回复；多轮题在两轮间读取 `nextpass.in` 并保留反馈目录，最后读取计分倍率。实机命令未在缺少 cgroups v2 的开发环境运行。默认 runner 测试用可信进程替身检查协议，Worker 经 API 和 S3 执行完整比赛提交、在线赛工具和 FC 部署需各自的验收记录。

### 标程判题消息

在装有 isolate 2.7 的独立 Linux 客体内，用同一专项用例运行实际的批处理、
交互、多轮校验器和无判题消息的校验器。校验严格区分大小写，能匹配旧日志
截断位置之后的原始文本，stdout 和 stderr 中的诱饵不计；多轮以结束时保留
的反馈文件为准。显式空串仅在存在反馈文件时匹配。

```sh
DOJ_RUN_ISOLATE_SMOKE=1 DOJ_BOX_ID_BASE=34 DOJ_ISOLATE=/usr/bin/isolate   cargo test -p domjudge-runner --test judge_message -- --ignored
```

PostgreSQL 专项用例使用经迁移的一次性数据库，验证参照题包范围派发、
worker lease 完成回传和生效评测聚合。裁判结果只含作用域、用例数和状态：

```sh
DJ_JUDGING_TEST_URL=postgresql://localhost/disposable   cargo test -p domjudge-judging --test reference_messages -- --ignored
```

### 节点心跳、占用与熔断

裁判的 SSE 按节点推送心跳和当前有效租约数。心跳不会重拉节点列表；
节点登记、启停、配置仍通过独立请求。页面使用原版 9.0.2 的 30 秒
延迟和 120 秒离线阈值，无新事件时也会按本地计时更新状态。

```sh
DJ_SMOKE_HEARTBEAT=1 ./conformance/run-local.sh control-pg
```

专用验收使用真实 PostgreSQL 17、控制面和 Runner，以不存在的
isolate 路径触发节点初始化故障。故障节点停止领取，健康节点能继续领取；
裁判重新启用节点后，节点可重新领取。复现见
[节点熔断夹具](judgehost/host-fuse.py)。

[题目熔断夹具](judgehost/problem-fuse.py)用同一真实 Worker API 和
PostgreSQL 测量题目范围。校验器的题目故障只阻止该题领取，其他题仍可领；
裁判解决对应内部错误后，原题恢复领取。
