# DOMjudge 9.0.2 原版比较器数值验收

[原版 compare.cc](https://github.com/DOMjudge/domjudge/blob/9.0.2/sql/files/defaultdata/compare/compare.cc) SHA-256：`afbecbd95ceb916c9532b2d6ad402bff694e3232d782bcafdb0b30e8ded5f87b`。用 Debian g++ 14.2.0-19 和 `-O2 -std=c++17 -static -s` 构建 x86-64 验收 ELF，SHA-256：`5b72959120eb74292c9c41d972a14f597a0fd5aa4cfb3fc23afbadeafa48b580`。夹具 ELF SHA-256：`2ccf9cc04d790941cb408a5494c1b1f1402a1b181af41589c3bd24e0a067f50f`。

在无网卡 Debian QEMU 客机中，现有 Runner 的 custom checker 从内容寻址存储装载 ELF，通过 ioi/isolate 2.7 和 cgroups v2 在独立校验器 box 中运行，传入真实 input、answer、feedback 位置参数和 `float_absolute_tolerance`。

| 选手输出 | 标准答案 | 绝对容差 | 判定 |
|---|---|---:|---|
| `+inf` | `infinity` | 0 | AC |
| `nan(1)` | `nan` | 0 | AC |
| `9007199254740992` | `9007199254740993` | 0 | WA |
| `0.996` | `1` | 0.01 | AC |
| `1.02` | `1` | 0.01 | WA |

两个 WA 均读取到了原版写入的超差诊断。这组 isolate 用例覆盖上表列出的 x86-64 判定。题包分流使用独立的 PostgreSQL 导入用例。

使用上述受信固定源码构建的确切 ELF，在专用判题测试机预留 34、35 两个 box：

```bash
DOJ_RUN_ISOLATE_SMOKE=1 DOJ_BOX_ID_BASE=34 DOJ_ISOLATE=/usr/bin/isolate \
  DJ_STOCK_COMPARE_ELF=/absolute/path/to/compare-9.0.2-x86_64 \
  cargo test --offline --locked -p domjudge-runner --test stock_compare -- --ignored --nocapture
```

## 旧赛题包分流

在与判题机架构一致的 Linux 上运行 `deploy/package-stock-compare.sh`，
输入官方 9.0.2 源码目录和输出 ZIP 路径。将 ZIP 注册为
`output_validator`，把注册后的 SHA-256 配为
`DOJ_LEGACY_STOCK_COMPARE_SHA256`。首次导入含浮点容差的旧版默认题包时，
服务将预编译的比较器固化到题目版本。显式指定或题包自带的校验器保留优先级，
2025-09 及无浮点容差的旧包仍使用原有路径。已固定的历史题目版本保持不变。

```sh
DJ_PG_URL=postgresql://localhost/disposable DJ_STOCK_COMPARE_ARCHIVE=./stock-compare.zip   cargo test -p domjudge-problems --test http stock_compare_is_pinned_only_for_legacy_numeric_packages -- --ignored
```
