# isolate 2.7：进程树 CPU 计时实测

ioi/isolate 2.0 起移除了 `--cg-timing` 参数。`--cg` 模式始终使用 cgroup CPU 计时，见 [v2.7 NEWS](https://github.com/ioi/isolate/blob/v2.7/NEWS)。[v2.7 cg.c](https://github.com/ioi/isolate/blob/v2.7/cg.c#L249-L310) 从沙箱 cgroup 的 `cpu.stat/usage_usec` 读取累积 CPU，用启动时读数作为本次执行的基线；[isolate.c](https://github.com/ioi/isolate/blob/v2.7/isolate.c) 在 cgroup 模式下采用这项统计，同时独立计算经过的墙钟时间。使用 upstream isolate 2.7 时保持 `DOJ_ISOLATE_CG_TIMING` 未设置。

## 实测

在无网卡 Debian 6.12.117 x86-64 QEMU 客体中，普通测试用户通过真实 runner 与签名发行的 isolate 2.7 运行同一个可信程序。每个子进程按自身进程 CPU 时钟执行最多约 450 ms 的有限工作，父进程等待子进程完成。两轮均设 CPU 限额 700 ms、墙钟限额 3000 ms。

| 子进程数 | Runner 判定 | CPU | 墙钟 |
| --- | --- | ---: | ---: |
| 1 | AC | 507 ms | 512 ms |
| 2（并行） | TLE | 790 ms | 414 ms |

第二轮触发的是进程树总 CPU 限额，墙钟尚未达到 CPU 限额，更未达到墙钟限额。测试输出 `CGROUP_CPU_GUEST_COMPLETE`，客体正常关机。测试 ELF SHA-256：`d3be88b0801abf06b6494590cc600abce4c569718cd679853b85869c7792632e`；可信程序 ELF SHA-256：`6d1c47edb5e2f45a562e4b37696393177df506571d35763615b15a8d34b7b470`。时间仅代表此功能用例。

## 复现

在 [独立判题虚拟机](rootless-vm.md) 或配置了 isolate 2.7 的专用判题测试机上使用预留的 36、37 号 box。可在同架构 Linux 上静态编译可信样例并复制到客体。

```bash
cc -O2 -static -std=c11 conformance/judgehost/fixtures/cpu-tree.c -o /tmp/dj-cpu-tree
DOJ_RUN_ISOLATE_SMOKE=1 DOJ_BOX_ID_BASE=36 DOJ_ISOLATE=/usr/bin/isolate \
  DOJ_CPU_TREE_PROGRAM=/tmp/dj-cpu-tree \
  cargo test --locked -p domjudge-runner --test cgroup_cpu -- --ignored --nocapture
```

核对 `CGROUP_SINGLE_CHILD_AC` 和 `CGROUP_TWO_CHILDREN_TLE`。
