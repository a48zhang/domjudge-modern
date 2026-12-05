# 用例文件与判题参数

[ICPC Problem Package Format 2025-09](https://icpc.io/problem-package-format/spec/2025-09.html#input) 的 `.files` 用例文件由 runner 按原相对路径放入选手的工作目录。普通运行文件和编译产物完成复制后，按内容哈希覆盖同路径文件。编译与输出校验器工作目录不接收该覆盖，后续用例重新建立工作目录。选手命令与校验器参数采用独立 argv；空字符串、空白和标点原样保留。

在无网卡 Debian QEMU 客机用真实 ioi/isolate 2.7 和 cgroups v2 执行 [testcase_files.rs](../../modules/runner/tests/testcase_files.rs)：

- 带用例文件的任务同时覆盖 ZIP 产物与普通运行文件，并增加嵌套文件。选手读取到 `case:case:case`，输出校验器确认这些文件不在自身的工作目录。
- 后续未提供用例文件的任务读取到原产物和普通文件 `compiled:normal:absent`。两次均 AC，选手与校验器各自收到包含空格、标点和空值的完整参数。

验收 ELF SHA-256：`08ec2b42c6ee5e726f9024993f364ac421f60abb8b4a8ab283e3ca4ef1211fa3`。在专用判题测试机预留 34、35 两个 box 后复现：

```bash
DOJ_RUN_ISOLATE_SMOKE=1 DOJ_BOX_ID_BASE=34 DOJ_ISOLATE=/usr/bin/isolate \
  cargo test --locked -p domjudge-runner --test testcase_files -- --ignored --nocapture
```
