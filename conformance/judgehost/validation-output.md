# 校验器输出总量

[ICPC Problem Package Format 2025-09](https://icpc.io/problem-package-format/spec/2025-09.html#resource-guarantees) 的 `validation_output` 包含校验器 stdout、stderr 和反馈目录输出，超限返回 Judge Error。Runner 以实际读取的管道字节数计量，展示日志的截断不影响计费。校验器执行使用 isolate 的 `--silent`，排除 isolate 自身的常规状态文字，仍从元数据取退出状态。每个文件仍受 isolate 原有的文件大小上限约束。

非交互、多轮及交互校验器按单次调用检查。反馈目录按校验器退出时保留的普通文件逻辑长度计量，不追踪单次调用中已经删除或截断的临时内容。多轮判题在消费 `nextpass.in` 前计入该文件，持久文件在每次快照中计一次，不累加重复快照。超限时标记题目级 Judge Error 并跳过分数和下一轮输入。

使用无网卡 Debian QEMU 客机内的 ioi/isolate 2.7 和 cgroups v2，通过普通及交互校验器的边界验收。stdout/stderr 各 12 KiB，三份反馈文件合计 8192 或 8193 字节；两种模式在总量 32768 字节时均 AC 并保留 0.5 分，在 32769 字节时均 JE 且不读取分数。验收 ELF SHA-256：`72fb0ba3bac68a9ef4e691e1fa8b64dc86623e6e99b6452f14ff515b852b0c4e`。

在专用 Linux 判题测试机预留 34、35 两个 box 后复现：

```bash
DOJ_RUN_ISOLATE_SMOKE=1 DOJ_BOX_ID_BASE=34 DOJ_ISOLATE=/usr/bin/isolate \
  cargo test --locked -p domjudge-runner --test validation_output -- --ignored --nocapture
```
