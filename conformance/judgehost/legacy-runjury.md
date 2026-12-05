# 已注册 legacy runjury 的真实 isolate 验收

在[无网卡 Debian QEMU 虚拟机](rootless-vm.md)内，用签名软件源的 ioi/isolate 2.7 与 cgroups v2 运行 [legacy_runjury.rs](../../modules/runner/tests/legacy_runjury.rs)。测试可执行文件 SHA-256：`35dccf41d140d201cbf380dc641b2e70742bec986c8e2d3f1d80d46d9cc46e00`。

用例使用注册式 legacy `special_run` 归一化后同形的判题任务：交互模式，按内容哈希读取可执行 `.validator-assets/run`，无需编译校验器。runjury 收到原版 9.0.2 的 `input answer feedback-dir` 三个位置参数及本用例配置参数。它读取题面输入与答案，发出提示，通过双工管道等待选手响应，并写入 `judgemessage.txt`。

两次执行中，选手与校验器使用两个独立 isolate box：

- 正常回复 `42`，runjury 返回 42，判定 **AC**；诊断记录含 `registry accepted: 42`。
- 正常回复 `43`，runjury 返回 43，判定 **WA**；诊断记录含 `registry rejected: 43`。

两次交互记录均含校验器发出的 `value:20` 及选手实际响应。串口输出 `LEGACY_RUNJURY_GUEST_COMPLETE`，虚拟机正常关机。该用例验证注册转换后任务在执行端的行为；注册 API 与版本固定由 problems 模块测试覆盖。用例不执行旧 judgehost 的批处理包装器或特权命令。

在专用判题测试机复现，预留 34、35 两个 box：

```bash
DOJ_RUN_ISOLATE_SMOKE=1 DOJ_BOX_ID_BASE=34 DOJ_ISOLATE=/usr/bin/isolate \
  cargo test --locked -p domjudge-runner --test legacy_runjury -- --ignored --nocapture
```
