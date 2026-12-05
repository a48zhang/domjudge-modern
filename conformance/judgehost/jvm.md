# Java / Kotlin 真实 isolate 验收

在无网卡 Debian 13 QEMU TCG 虚拟机中运行 [jvm_runtime.rs](../../modules/runner/tests/jvm_runtime.rs)。使用 Debian 内核 6.12.117、cgroups v2、签名软件源的 ioi/isolate 2.7、Debian OpenJDK 21.0.13+9-1~deb13u2，以及 [JetBrains Kotlin 2.2.21](https://github.com/JetBrains/kotlin/releases/expanded_assets/v2.2.21)。

真实 runner 分别对 Java 和 Kotlin 的两数相加程序执行编译任务，打包编译产物，在独立 isolate box 中执行测试点任务。两份程序都检查了 `JAVA_TOOL_OPTIONS`、`availableProcessors() == 1` 和 SerialGC 的 `Copy`、`MarkSweepCompact` collector。两份源程序均返回 **AC**：输入 `12 30`、输出 `42`，且 isolate 的 cgroup 内存记录非零。串口输出 `JVM_ISOLATE_GUEST_COMPLETE`，虚拟机正常关机。

环境采用 DOMjudge 9.0.2 的原始 `java_javac` 与 `kt` 编译模板。Kotlin 编译在 TCG 下触及初次设置的 60 秒 CPU 限额；本次通过结果使用仅验收用的 180 秒编译 CPU 限额。控制面默认编译限额未修改；本记录不衡量目标判题机的编译时长。测试直接执行 runner 的编译与测试点任务；调度器语言字段另有单元测试覆盖。

| 验收产物 | SHA-256 |
| --- | --- |
| runner 集成测试 ELF | `d5da301e9856bc30a893623d2ab4c142548d69fde191987f5e74919b1b1aae02` |
| 原始 Java 模板归档 | `48d1565e98aece18e93b3e73e3d52cc13712229b21849da1319587435a545f5d` |
| 原始 Kotlin 模板归档 | `7436c00f79036b1d82eabb6a48d79af47e1b44579de6b79914443dd3750246a5` |
| 官方 Kotlin 编译器归档 | `a623871f1cd9c938946948b70ef9170879f0758043885bbd30c32f024e511714` |

## 复现

配置可运行 isolate 2.7 的专用测试机或 [无网卡 Debian 测试虚拟机](rootless-vm.md)。在 isolate 可见的路径安装 OpenJDK、Kotlin 和标准命令，确保 `java`、`javac`、`javap`、`kotlin`、`kotlinc`、`taskset` 可访问。采用 DOMjudge 9.0.2 源码 `sql/files/defaultdata/` 下的 `java_javac/run` 打包为 Java ZIP；将 `kt/run`、`kt/build` 和 `kt/DetectMain.java` 的实际文件内容打包为 Kotlin ZIP，保留 `run` 与 `build` 的可执行权限，ZIP 文件条目直接位于根目录。

以常规 runner 测试账号运行：

```bash
DOJ_RUN_ISOLATE_SMOKE=1 \
DOJ_BOX_ID_BASE=24 \
DOJ_ISOLATE=/usr/bin/isolate \
DOJ_JAVA_TOOLCHAIN_ZIP=/path/to/java.zip \
DOJ_KOTLIN_TOOLCHAIN_ZIP=/path/to/kt.zip \
cargo test --locked -p domjudge-runner --test jvm_runtime -- --ignored --nocapture
```

核对 `JVM_ISOLATE_ACCEPTED Main.java CPU=1 SerialGC` 和 `JVM_ISOLATE_ACCEPTED Main.kt CPU=1 SerialGC`。示例预留 24–27 号 isolate box。
