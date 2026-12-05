# 原版 DOMjudge 9.0.2 实时对账验收

在无网卡 Debian 13 Linux 客体内，启动来自 [DOMjudge 官方发行包](https://www.domjudge.org/releases/domjudge-9.0.2.tar.gz) 的原版控制面、MariaDB 11.8.9、新版控制面及 PostgreSQL 17.12。所有 HTTP 和数据库连接只经过客体回环。发行包 SHA-256 为 `f4c376e22fba85d064b247fe952ca3dfeb3d6b18f595ae367324f4ec9fa9effc`。所用新版控制面来自恢复后源码 `29600c9`，运行 ELF 的 SHA-256 为 `9c94bd9bb8a527fe7187f32c820e1a32378d7d6cd64879cf74c0c09af0367288`。

| 步骤 | 真实响应或结果 |
|---|---|
| 原版控制面启动 | 原版执行 106 条 Doctrine 迁移。原版 HTTP 管理接口返回赛事清单。 |
| 原版只读身份 | 管理员创建原版 `api_reader`；该账号可以读取原版 API，用有效赛事 YAML 尝试创建赛事时返回 403。 |
| 原版数据源 | 通过原版 HTTP API 创建合成赛事 `shadow-fixture`；该队伍原版榜单排名 1、解题数 0。严格 NDJSON 实际返回单例 `contest`、组别、判定类型、语言、机构及队伍对象。 |
| 新版实时对账 | 新版 `shadow-live` 读取原版进程的 NDJSON 和榜单，首个差异报告原版 0 题、0 罚时，新版 1 题、42 罚时。将本地合成提交设为无效后，原 SSE 流继续返回双边 0 题、0 罚时、无差异。 |

## 复现入口

1. 在隔离 Linux 中按 [官方安装文档](https://www.domjudge.org/docs/manual/9.0/install-domserver.html)从发行包安装原版控制面。验收以普通应用账号运行数据库初始化命令 `dj_setup_database -u root -p TEST_DB_PASSWORD bare-install`，并用官方命令 `php webapp/bin/console domjudge:load-example-data` 加入合成示例队伍。原版 PHP HTTP 多工作进程监听 `127.0.0.1:18080`，以便同时提供事件流与榜单。
2. 对空的新版 PostgreSQL 运行 `domjudge-server migrate`、管理员初始化和 `conformance/icpc-fixture.sql`。新版控制面监听 `127.0.0.1:18081`。将 `DOMJUDGE_SHADOW_CCS_BASE` 配为 `http://127.0.0.1:18080/api`；上游 Basic Auth 用户名为 `shadow_fixture_reader`，密码与测试工作目录中的 `run/reader` 一致。
3. 在隔离测试工作目录中，将原版安装保留在 `install/domserver`，并把新版测试管理员密码放在 `run/core_admin`。初始密码均由测试启动过程生成。运行 `python3 /path/to/conformance/shadow/native-side-by-side.py`；应出现 `SHADOW_REAL_UPSTREAM_DIFF` 和 `SHADOW_REAL_UPSTREAM_MATCH`。

此项验收覆盖原版实时数据源、最小权限读取和两侧榜单差异的一致回报。新版判定来自合成夹具，原版队伍没有提交；独立两套评测机、真实比赛旁路以及实际切换另行验收。

## 双端独立判题

在同一台无网卡 Debian Linux 客体内，原版使用官方 `judgedaemon`、`runguard` 和 cgroups v2；新版使用 Rust Worker、IOI isolate 2.7、PostgreSQL 17.12 和真实 RustFS 1.0.7。原版使用 MariaDB 11.8.9。两边通过各自正常 API 上传同一题包并提交同一份 C++ 源码，独立编译、执行样例与私有测试点。没有直接写入判题结果。

| 项目 | 原版 DOMjudge 9.0.2 | 新版 |
|---|---|---|
| 真实裁决 | AC | AC |
| 样例与私有测试点 | AC、AC | AC、AC |
| 榜单 | 第 1 名、1 题、2 分钟罚时 | 第 1 名、1 题、2 分钟罚时 |

普通提交前打开 Shadow 实时连接；两边裁决产生后重新以实际原版事件流开始一次实时对账，确认裁决与榜单差异均为空。先前的同一连接差异消失见上述实时榜单测试。客体正常关机。

用例为 `native-dual-judging.py`。如要复现，在上述两套临时控制面环境的基础上，准备官方原版判题机与编译环境、新版 Worker 和 isolate。测试客体为原版判题工作目录配置独立 tmpfs，并为原版编译 chroot 提供客体自身的目录。原版工作目录使用编译时的实际规范路径，确保官方 sudoers 规则与 chroot 脚本使用同一目录；新版 Worker 以普通客体用户运行。由测试启动过程配置独立的原版工单凭据、cgroup v2 和同一客体内的测试 S3 bucket。测试时没有绑定宿主设备或连接公网。

| 判题组件 | 实际二进制 SHA-256 |
|---|---|
| 原版 `judgedaemon` | `2fcc22913313e55108e20027201d7f26e0d9269d3473c17b6e0006246fc93f89` |
| 原版 `runguard` | `93f53c39b1ff011b272595319fd14d979d1f733a4659fb8f89f26b586fbc6a20` |
| 原版 `runpipe` | `b3ff986a79a5f5377143a02a4f8cff82087f8264269a1ac036aaaecfa1e9f16f` |
| 新版 Rust Worker | `a3136b48b89e1b60d443c3792419239ad65b1f371fd457cf3f805ecfbfa5a74c` |
| RustFS 1.0.7 | `8943cca5bea1735dc924b52b3cdb5f4f62499dba092f0b74f43e80f5c395fba3` |

该记录是合成赛事实测；真实赛事旁路、生产切换和赛场并发容量需在目标环境验收。

## Original DOMjudge reads an embedded-source archive

`native-archive-consumer.py` sets up a synthetic two-file submission in the
modern control plane (real PostgreSQL and RustFS), exports the opt-in archive,
and passes the untouched contents to native DOMjudge 9.0.2
`import:eventfeed`. The disposable original contest has matching problem,
language and team IDs, with a configured freeze and a hexadecimal problem
color. It then downloads the original system's copied submission ZIP via
its source API and checks both file names, order and byte content. The same
archive carries a team question, its private jury reply, and a public notice.
The original clarification API returns their identifiers, text, team direction
and reply reference unchanged; the unpublished jury note is absent.
The fixture does not judge the imported submission or restore a full database.

The offline run with the pinned original binary finished with
`NATIVE_ARCHIVE_READBACK_EXACT`, `NATIVE_ARCHIVE_CLARIFICATIONS_EXACT` and
`SHADOW_GUEST_COMPLETE`. Original
DOMjudge may log that its built-in demo team has no category; source readback
still succeeds. A relative file reference fails on the original importer
before local path resolution; the modern archive uses an offline absolute
placeholder as documented in [Contest ZIP archive](../README.md#contest-zip-archive).

Use the staged no-NIC dual guest artifacts described above:

```sh
cargo build --locked -p domjudge-server
DJ_SHADOW_GUEST_ROOT=/path/to/staged/dual-fixture \
  ./conformance/shadow/run-archive-consumer.sh
```

The runner overlays only the modern ELF and fixture script, writes a serial
log, and discards the copied image. Neither original code nor extracted
archive content is changed.

## Original source imported by the modern server

The dual-judging guest also exports real DOMjudge 9.0.2 responses. It preserves
the finite NDJSON feed and the original submission ZIP bytes inside the
portable package, and imports the package with `profile=history` into another
contest. The original submission and judgement IDs, both AC runs and their
ordinals, the staff scoreboard row (rank 1, one solve, two penalty minutes),
and the submitted source bytes match on readback. The guest emits
`NATIVE_ARCHIVE_IMPORT_ACTUAL_SOURCE_AND_EFFECTIVE_RESULTS_EXACT`.

```sh
DJ_SHADOW_ARCHIVE_DIRECTION=native-source \
DJ_SHADOW_GUEST_ROOT=/path/to/staged/dual-fixture \
  ./conformance/shadow/run-archive-consumer.sh
```
