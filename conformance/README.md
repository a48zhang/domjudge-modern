# 规格验收

完成条件：每个模块的公开行为、比赛主流程、CCS 工具与两种部署模式均有实际通过记录。模块单测和模拟判题节点不代表比赛或沙箱验收。

| 归属 | 规格 | 验收证据 |
|---|---|---|
| identity | Web、Basic、API Token、现场 IP、角色、账号管理 | 真实 PostgreSQL 上控制面登录、按角色调用和令牌撤回 |
| problems | ICPC 题包、不可变版本、题面、语言/可执行文件 | 上传带样例和校验器的真实题包，换版后旧提交仍按原版读 |
| contest | 生命周期、名单、计分、封榜、运营、CCS | 比赛样本事件回放和标准工具互通；现场打印、气球及澄清 |
| judging | 受理、任务租约、快速/完整评测、重判、节点限制 | 两节点分领同一评测的不同任务，旧租约回传拒绝；重判生效、取消、封榜 |
| runner | isolate、编译、常规/交互/多轮题与限制 | cgroups v2 主机执行通过、超时、内存、交互与多轮样例 |
| cds | 面向不同角色的数据视图、媒体、奖项和演示控制 | 实际赛事数据流和至少一组 ICPC Tools 客户端 |
| tunnel | 直连和中继、局域网接入 | 经两个独立网络测直连和禁 UDP 的中继 |
| Web | Public、Team、Jury、可选 CDS | 浏览器中登录、题包、提交、裁决、重测、榜单及赛控 |
| 部署 | FC 与线下运行 | 两类实机环境的主流程，包括 NDJSON 连接和续接 |

## 已执行记录

- 控制面通过真实 HTTP 连接 PostgreSQL 17：健康检查、管理员登录、匿名写入拒绝、建赛与赛程变更、题目读写、NDJSON 输出。
- 控制面使用真实 S3 协议连接本地 RustFS：题包上传、激活与公开样例下载。MinIO 在独立 Linux 客体中实测通过；阿里云 OSS 待目标环境验收。 切换题目版本时，在同一事务为关联赛事写入 UUIDv7 更新事件；真实 PostgreSQL 验收以原游标续接两个赛事的 CCS，读到更新后的时限和测试点数。重复激活当前版本不发事件。
- Chromium 对真实控制面完成题库管理和选手提交：启动 PostgreSQL 与 S3 兼容服务，用浏览器登录、上传源码、创建提交和查看持久化源码。此用例停在提交受理，不包含真正的裁决。
- 评测 HTTP 和 PostgreSQL 专项测试覆盖并行测试点领用、过期重派、旧代次结果拒收、重复回传、聚合与批次重判。真实 isolate 和完整评测链的复现记录见下文。 重判切换和有效测试点结果发布共用提交行锁。真实 PostgreSQL 的两种并发顺序均通过：旧结果先完成时，按 UUIDv7 顺序发布、撤回，再发布新结果；切换先完成时，晚到的旧结果只留诊断记录，不再进入 CCS。 选手的提交列表、分页列表和详情共用判题状态规则；实际 PostgreSQL 用例核对首次领取编译任务前后三个入口由 pending 同步变为 running（`domjudge-judging --test api`）。
- Tunnel 的固定源 HTTP 转发和公开资源缓存已通过实际 iroh 回环测试；公网 443 中继、ACME 和双机切换尚无实测。

- 澄清题目下拉复用赛事题目目录，不请求榜单。Chromium 夹具验证裁判按题回复、赛前目录未开放时队伍仍可发送常规澄清。打印代理经回环 HTTP 与本地打印子进程实测：首单超时保留已领取，不重打，后续作业仍可打印和回执。 禁用自助改密时不计算密码哈希，网页显示站点设置原因；真实 PostgreSQL 核对原密码及管理员重置不受影响。 气球封榜只暂停新增队列项。已有待发气球可照常标记发放并推送状态更新；真实 PostgreSQL 验证封榜阻止新增、解榜恢复入队，以及封榜期间已有行的发放回执与 SSE 续接。

随实现维护命令：`./conformance/run-local.sh`。真实 judgehost 要求及命令见 [judgehost.md](judgehost.md)。

### ICPC Event Feed Utility

用专用测试数据库应用迁移，创建验收管理员 `smoke-admin`，载入 `icpc-fixture.sql`，运行控制面。运行以下命令前令 `DJ_SMOKE_ADMIN_PASSWORD` 指向该测试账号的密码，`ICPC_UTIL_JAR` 指向 [ICPC Tools 2.5.1082](https://github.com/icpctools/icpctools/releases/tag/v2.5.1082) ContestUtil 安装中的 `lib/contestUtil.jar`。

```sh
python conformance/capture_ccs.py > synthetic.ndjson
java -cp "$ICPC_UTIL_JAR" org.icpc.tools.contest.util.EventFeedUtil --validate synthetic.ndjson
java -cp "$ICPC_UTIL_JAR" org.icpc.tools.contest.util.EventFeedUtil --scoreboard synthetic.ndjson official-board.json
python conformance/check_icpc_scoreboard.py official-board.json
```

该夹具用于正式客户端读取兼容性；它不覆盖历史赛事重放或 Resolver、Coach View、Team View 的完整验收。

官方 Event Feed Utility 2.5.1082 验证了同一夹具的实际 CCS NDJSON（含 `strict=1` 和 `contest` 单例），并独立回算排名 1、解题 1、罚时 42、题目用时一致。真实 PostgreSQL 用例另行确认同一 UUIDv7 游标续传时，默认模式保留 DOMjudge 扩展，严格模式省略扩展。

CCS 事件流按每页、每种对象批量读取当前投影，保留所有事件及其 UUIDv7 顺序。真实 PostgreSQL 的 500 帧样本执行 1 次事件查询和 2 次投影查询（组织、澄清，不计时钟与游标查询）。`ccs_page_projection` 覆盖跨页续接、重复对象、删除帧、澄清回复 ID 及严格格式。

定时比赛状态：CCS `/state` 和 `/scoreboard` 按比赛时钟计算状态；`/event-feed` 为每个已到达的阶段保存一条带 UUIDv7 游标的累计状态。真实 PostgreSQL 用例在两条订阅建立后启用待定赛程，核对定时开始、封榜、结束，以及重新订阅时的初始状态和按游标原样续传。终态用例核对 `end_of_updates` 始终是最后一帧：已有连接、重连和新订阅使用相同终态游标，从终态游标恢复时返回空流。

```sh
DJ_CONTEST_TEST_DATABASE_URL=<已迁移的测试数据库地址> cargo test --locked -p contest --test ccs_scheduled_state --test ccs_terminal_state -- --ignored
```


### CCS 源码与赛事配置交换

在已迁移的隔离控制面配置 `DJ_SMOKE_BASE` 和验收管理员密码 `DJ_SMOKE_ADMIN_PASSWORD`，运行 `python3 conformance/ccs-source.py` 与 `python3 conformance/history-import.py`。真实 PostgreSQL 17 与 RustFS 验收覆盖标准和原生 API 的源码权限、提交列表和单条记录的相对文件链接、严格与扩展事件流的首次推送和续流、双文件 ZIP 的顺序与字节。历史档案的链接从导入的本地源码重建；未嵌入源码的提交不公布文件链接。 非空 C++ 主文件可带零字节头文件。新控制面经 PostgreSQL 17 与 RustFS 验证网页上传 API 和原生 multipart 都能受理并按原顺序完整导出；原版 9.0.2 隔离客体验收也确认原生入口受理并保留空头文件。

裁判可在赛程管理页导入与导出 `contest.yaml`。上传以文件中的外部 ID 创建比赛，保留当前选择。生产前端经 Chromium、Axum 和 PostgreSQL 17 验证导出和重导，保留草稿状态及暂停收件配置。独立 PostgreSQL 套件覆盖 YAML 和 Contest Archive 配置交换（`contest_yaml`），以及原版队伍及账号 TSV 的转义字符、数字别名和密码导出留空（`roster_native_tsv`）。 名单账号导入在同一事务内创建账号、写审计和绑定队伍。若并发请求已占用任一目标队伍，导入返回 409，回滚本次创建的全部账号及绑定，并保留已成功的并发修改。

### 原生 DOMjudge 提交客户端

将官方 [DOMjudge 9.0.2](https://github.com/DOMjudge/domjudge/tree/9.0.2/submit) 的原版 Python submit 脚本路径设为 DJ_NATIVE_SUBMIT_PY，并安装其 requests 依赖。运行 control-s3 验收时，脚本会用一次性比赛和队伍验证原版 CLI 的比赛、题目、语言发现以及双文件提交回读。真实 PostgreSQL 和 RustFS 环境已通过；此用例确认受理和源码持久化，无判题节点执行。


已激活、启用开赛时钟的比赛到点即受理，保留裁判手动开赛入口。网页和原版 CLI 共用收件规则：计分截止后、赛事仍处于激活期且允许提交时，提交按迟交记录并进入评测；迟交不计榜。选手默认只见迟交标记，裁判可开启评测结果显示。原生普通列表隐藏迟交，按 ID 仍可读取有权限的提交。用 `conformance/shadow/run-native-late-intake.sh` 在无网卡客体复现原版 9.0.2 行为：源码原样读回，裁判事件流保留迟交，榜单不变。

队伍打开交题页后若裁判暂停收件，交题显示明确原因。PostgreSQL 与 Axum 用例验证暂停不创建提交、恢复后同一请求可受理；Chromium 验证恢复后重试无需重传源码。

用生产 Vite、实际控制面和隔离 PostgreSQL/S3 运行 `web/tests/live-scheduled-start.spec.ts`，配置原版 CLI `DJ_NATIVE_SUBMIT_PY`；若依赖装在另一 Python 环境，配置 `DJ_NATIVE_SUBMIT_PYTHON`。核对待定和开赛前不可提交、网页无需重载即可到点提交、网页版与 CLI 的迟交、计分不变、按 ID 读取、关闭允许提交后两个入口停止收件。裁判补记结束时保留原定计分截止。

第二轮验收纳入实际 CCS runs 的完成时间与封榜可见性、重判切换后的事件发布，以及 272 条提交（含相同创建时间）的服务端分页。打印代理以真实 HTTP 队列和本地文件核对原始字节；双网关通过真实 iroh 回环验证对新请求的切换。外部中继网络和真实赛场打印机不在这项验收内。

按环境运行的 PostgreSQL 和 isolate 用例由本页列出的命令单独触发。Chromium 使用真实控制面验证 258 条裁判提交翻页（5 页各 50 条，末页 8 条）、筛选回到首屏，以及选手迷你榜单和原版 CLI 结果链接。

### 局域网同源部署

将 Vite 生产产物目录交给 `DOMJUDGE_WEB_DIR`，控制面可直接提供页面、前端资源和 API。当机器没有这个配置时，FC 部署仍单独提供 API。已在隔离 PostgreSQL 上运行 `lan_ui.py` 检查深链接、资源和 API 路由，并用 `lan_browser.mjs` 在 Chromium 禁止非本地请求的条件下登录和刷新裁判页面。这项浏览器验收使用 RustFS；[另有 MinIO 实测](lan/minio.md)覆盖真实对象上传、样例读回和完整判题。局域网打包与启动说明见 [lan.md](../deploy/lan.md)。

### NWERC 2025 历史赛况回放

运行 `cargo test --locked -p contest --test historical_replay`。测试将 DOMjudge demo 提供的比赛数据规整成匿名夹具，用实际 Rust 榜单规则回放 141 支队伍、12 道题、1,988 次比赛时段内提交。与 demo 的封榜公榜和 [主办方最终榜](https://scoreboard.2025.nwerc.eu/) 分别对账，两组各 141 行排名、解题数和罚时均一致，封榜公榜的 1,692 个待判单元也一致。源事件流停在封榜状态，最终榜通过裁判全量视图重算；源流解封转换不在本夹具覆盖范围。 人工解封另用真实 PostgreSQL HTTP 夹具 `scoreboard_lifecycle` 验收，确认 End 保持封榜，Unfreeze 发出 SSE 并更新公开榜单和 ETag。

局域网包已由 `deploy/package-lan.sh` 构建并解包到独立目录。包内 release 控制面直接提供生产前端；用独立 PostgreSQL 17 和本地 RustFS 实测浏览器登录、题包上传及样例回读、原版 CLI 双文件提交。浏览器仅允许本地源。此轮仅验证打包控制面；真实 isolate 与 MinIO 验收有单独记录。

### 榜单增量和版本续接

公榜和裁判榜在现有 SSE 请求中传入 `scoreboard_version`；按分组查看时同时传入 `scoreboard_category`。初始版本使用同一视图的 HTTP ETag，增量包含变动行及必要的名次和顺序。机构筛选在排序后执行，沿用同一份增量。缺少可连接的版本时，由客户端重新读取对应榜单。投影复用同一 PostgreSQL 数据快照，单赛事共享发布租约，比赛时钟可以独立触发刷新。

队伍榜通过已授权的 `/api/contests/{id}/scoreboard/team/projection` 读取基线与本队覆盖。分组通过 GET 的 `category` 和 SSE 的 `scoreboard_category` 指定，组内名次及首解按该组重算。SSE 原子接续当前分组的基线和 `team_overlay_version`。封榜期间可见本队判定；本队不在当前分组时覆盖层为 `null`。机构筛选在排名后执行，不切换 SSE 作用域。裁判公榜预览使用对应的权威快照。

在完成迁移的独立 PostgreSQL 上运行：

```sh
DJ_CONTEST_TEST_DATABASE_URL=<测试数据库地址> cargo test --locked -p contest --test scoreboard_lifecycle -- --ignored
DJ_CONTEST_TEST_DATABASE_URL=<测试数据库地址> cargo test --locked -p contest --lib projection_lease_audience_and_replay -- --ignored
```

验收覆盖 End 保持封榜、Unfreeze 的增量与权威 ETag 一致、分组隔离与续接、私有比赛只向队伍提供本队封榜结果、发布租约竞争和历史裁剪。浏览器 `scoreboard-updates.spec.ts` 验证增量合并、Team 双版本重连和筛选视图读取。

### FC 构建产物本地验收

核心与 CDS 的 Linux x86_64 musl 静态包已构建、解包并实际启动。两者分别用 `FC_CUSTOM_LISTEN_PORT` 监听，各自的 PostgreSQL 数据库独立；`fc_ports.py` 确认健康检查和匿名 CDS 榜单与核心公榜一致。未创建 FC 函数，也未验证云上触发器或边缘入口。

### 官方 Resolver 桌面客户端

在隔离 PostgreSQL 与本地 Xvfb 上运行官方 Resolver 2.5.1082，对核心与独立 CDS 分别进行实际客户端验收。两者均渲染榜单、生成 56 个揭榜停顿，并选中夹具中唯一的封榜后判题。此项仅覆盖直接连接。运行入口见 `conformance/clients/run-resolver.sh`。

原版 Resolver 远控双客户端随后通过同源 HTTPS/WSS 实测：官方 presenter 的一次真实点击触发 PUT，CDS 的点击状态从 0 变 1，另一台官方 client 的揭榜位置从 0 推进到 1。独立客户端同时核验临时 CA 与主机名。限单个 CDS 控制实例；公网入口、多实例和完整 Presentation Admin 功能未在此验收。命令见 [TLS 双客户端测试](clients/tls/README.md)。

官方 Team View 0.9.0 的原版浏览器客户端已连接 CDS：榜单和队伍页可读，已授权教练能在页面不跳转时收到自己的私有桌面链接；未访问外部视频地址。另用原版 Java 协议库在验证 CA 的本地 WSS 上解码 74 个官方演示目录项，向单个已认证显示端发送选定静态 Logo。完整 Presentation Admin 界面和 Coach View 实际播放分别验收。

### 独立 Linux 客体中的真实 isolate

以普通宿主账号启动不联网的 QEMU TCG Linux 客体，客体内启用独立 cgroups v2。使用官方 IOI isolate 2.7，项目两个 opt-in runner 用例均由客体的普通判题用户实际运行通过：跨沙箱编译产物回读与普通判题，以及 CPU 超时、内存超限、交互和两轮反馈。内存用例在客体内核中产生了 cgroup OOM 记录。isolate 2.7 使用 `--cg`，不接受 `--cg-timing`。此环境用于裁决和资源限制的功能验收。

经典 Coach View 2.5.1082 的原版桌面程序也通过本地验收：它用教练凭据读取本队榜位与罚时，在隔离 Xvfb 中从本地授权链接实际播放合成桌面视频；测试用像素和媒体服务器响应双重确认。未访问真实摄像头、未验证独立演示远控。程序与命令见 [Coach View 验收](clients/coach-view.md)。

### 原版 Presentation Admin 界面

使用官方 2.5.1082 源码和发行库，在本地 TLS 上启动两个原版应用。通过 Admin 窗口选中目标显示端、选择官方目录的 Logo 项并应用；显示客户端收到定向指令并初始化 `StaticLogoPresentation`。夹具没有 Logo 图像，验收仅确认界面选择、路由和类初始化。原版客户端可选的自动更新目录和其他控制指令仍未验收，详见 [Presentation Admin 验收](clients/presentation-admin.md)。

随后在同一类无网卡客体中完成全链路验收：实际控制面、独立 PostgreSQL、RustFS 对象存储与普通用户运行的 Rust Worker 经客体回环通信。合成 C++ 提交实际编译、运行样例与私有测试点，两项均 AC，提交的有效裁决为 AC，榜单增至一题，归档构建产物中的 ELF 哈希与入库记录一致。未用此结果评价实际云上容量或赛场网络。

### CI 验收入口

[GitHub Actions 工作流](../.github/workflows/conformance.yml) 自动运行 Rust 模块和 NWERC 历史回放，核对 Rust 生成的 OpenAPI 类型，构建前端并运行 Vitest 和 Chromium/MSW 页面用例。真实 PostgreSQL、对象存储、isolate 和现场部署使用各自的独立验收入口。

### 队伍题单与私有题面

队伍题单使用当前赛事分配的题目。题面、附件和样例请求携带赛事 ID，复用该赛事题单的开放时间和成员访问规则。测试点与完整题包通过原有裁判接口读取。

实际 Chromium 通过 PostgreSQL 17 和本地 RustFS 登录选手账号、打开两场私有赛事、下载当前赛事题目的样例 ZIP，并在切换赛事后验证旧题面消失。验收也覆盖登录后从匿名赛事目录切换至本账号目录、错误赛事 ID 和匿名请求返回 404、裁判改名后仍使用原生效版本。后端的开赛前、题面字节与样例边界由 `interactive_materials` 专项验收。

### 赛事题目配置与公开题单

裁判在赛程管理中从题库分配题目，可修改题号、顺序、题色、分值与评测模式。公开题目页只列当前已开赛公开赛事的题目；未开赛为空，登录裁判账号也不混入私有赛事。队伍提交表单复用选中赛事的题单，编译前不依赖全局题库或榜单来识别题名。

Chromium 对接实际控制面、PostgreSQL 17 与本地 RustFS：裁判从网页分配私有题包并读回比赛配置；匿名观众从对应已开赛公开赛事下载样例 ZIP；切到未开赛赛事不显示题目；选手以赛事题号和题名选择题目、上传并读回源码。

### 普通题公开样例下载

用一次性 PostgreSQL 数据库运行：

```sh
DJ_PG_URL=<测试数据库地址> cargo test --locked -p domjudge-problems --test interactive_materials -- --ignored
```

[ICPC 2025-09](https://icpc.io/problem-package-format/spec/2025-09.html#downloading-test-cases) 的下载覆盖内容用于匿名单文件和样例 ZIP，两者字节一致。公开文件名保持 `.in` 和 `.ans`。不可变评测数据与裁判下载的原始题包保留原件；旧格式沿用原下载行为。

### 原版 BAPCtools

原版 BAPCtools 2026.10.0 通过本地 PostgreSQL 与 RustFS 实测题包制作、解题统计和赛事导入。CLI 创建比赛、上传总题册、挂载题目并激活含 2.75 秒时限的题包；总题册以 `application/pdf` 原样读回。运行步骤见 [BAPCtools 验收](clients/bapctools.md)。

题目元数据批量导入通过实际 HTTP 与 PostgreSQL 17 验收：合法批次按序提交题目、挂载关系和事件；末项无效时整批回滚，已有题目不被改写，也不留下新挂载或事件。

私有赛事总题册通过实际 HTTP、PostgreSQL 17 与 RustFS 验收：开赛后本场队伍可在原生接口下载原始字节，赛前、未参赛及匿名请求仍不可见。


### CAS 盘点与停写回收

在一次性 PostgreSQL 17 与 RustFS 实例中运行真实维护命令。读盘点报告两个已引用对象和一个 7 字节候选。停写回收删除该测试孤儿，保留题包清单、清单引用和前缀外对象，重复执行回收数为零。回收命令的维护窗口要求见 [局域网运行](../deploy/lan.md)。

### 原版 Shadow 对账

[原版 9.0.2 实时对账](shadow/README.md)通过实际 PHP/MariaDB 上游，核验 `api_reader`、严格 NDJSON、同一 SSE 的分数差异报告及差异消失。另一项同机隔离验收使用两套真实评测机独立编译同一份 C++，均为 AC，榜单一致，Shadow 裁决与榜单差异为空。

### 原版赛前名单

直接上传和 Contest ZIP 均可导入 DOMjudge 9.0.2 的 `groups.tsv` 与 `teams.tsv`。原版 `groups<TAB>1`、`teams<TAB>1` 和既有 `File_Version` 表头共用同一解析器。两个机构的显示名相同时分别保留其机构 ID。PostgreSQL 验收核对直接上传和归档导入所得的队伍、来源 ID、分组、机构；既有 v2 名单继续通过导入导出回归。

管理员导入密码留空的 `accounts.tsv` 时，页面显示本次生成的用户名和密码，关闭或离开页面后不再显示。本地生产构建在真实控制面与 PostgreSQL 上完成导入，使用浏览器显示的密码成功登录；TSV 已填写的密码不出现在回执中。

### Contest ZIP archive

`GET /api/contests/{id}/archive` provides standard current-state JSON and an
`event-feed.ndjson` snapshot replay. `domain-event-index.ndjson` separately
maps persisted contest event UUIDs to contiguous numbers in `(created_at,id)`
order, using only event metadata. The index is not a historical CCS replay.
The default archive import restores setup and roster and links existing problem
packages. The historical profile additionally restores adjudicated records and
embedded sources.

The disposable PostgreSQL test is `cargo test -p contest --test archive -- --ignored`
with `DJ_PG_URL` set. It exercises setup import, ZIP export, singleton CCS frame
shape, out-of-order UUID/time mapping and snapshot re-import.

For offline Shadow reconciliation, send the canonical CCS ZIP to
`POST /api/contests/{id}/shadow-differences/archive` as multipart field
`archive` and use `mapping` for the JSON `submission_ids` and `team_ids`
tables. The root `contest.json` and `event-feed.ndjson` are required.
`scoreboard.json` is optional for rank/solves/penalty comparison.
The `api.json` version, if supplied, must be 2022-07 or 2023-06.
This path does not import submission sources or change effective judge results.
The `pg_http` fixture exercises it with verdict updates and a mismatched board.

Authorized jury and administrators can explicitly include submitted source with
`GET /api/contests/{id}/archive?include_sources=true`. This attaches one
`submissions/<id>/submission.zip` per exported submission, in original file
order with original bytes and names. References are emitted in both
`submissions.json` and the snapshot feed. The default export omits source.
The batch uses judging's configured object store and the archive export is
bounded to 64 MiB. Missing bytes for an existing source reference, unavailable
storage and a package over the archive limit fail the export.

The [CCS Contest Package specification](https://ccs-specs.icpc.io/2023-06/contest_package)
resolves embedded references by object ID and filename on disk. Attached
submission sources use an absolute `https://archive.invalid/` placeholder in
`href` for the DOMjudge 9.0.2 directory importer, which parses the URI before
resolving that same embedded path. A portable archive requires no host to serve
these URLs and cannot be used as a shallow remote archive.

#### Historical import and readback

`POST /api/contests/archive?profile=history&external_id=<target>` imports a
portable package into a finalized historical contest. The default `setup`
profile still imports contest configuration and roster. Historical source
submissions, selected judgments and runs are kept separately from local judge
work. Source attachments enter CAS before one database statement writes
the contest, its mappings, results, and clarifications. A fixture with an
unmapped language returns HTTP 422 and leaves no target contest. The jury's archive includes
portable source ZIPs when requested, and a missing source attachment stays
absent on re-export.

```sh
DJ_SMOKE_HISTORY=1 ./conformance/run-local.sh control-s3
```

An actual assembled server with PostgreSQL 17 and RustFS imported a synthetic
contest, then exported and imported it under a second contest ID. Both reads
retained the selected WA even though its recorded testcase was AC and another
judgment was AC, and both boards reported 1 solve and 25 penalty minutes.
Two source files came back in original order with identical bytes, the private
reply stayed attached to its original question, the public view exposed only
the notice, and the database contained no local submissions.
