# 比赛配置 YAML

`GET /api/contests/{id}/contest.yaml` 导出赛程与计分配置，`POST /api/contests/contest.yaml` 导入该配置为新比赛。选用新的 `id` 可复制配置；比赛状态、提交和裁决不包含在本导出中。

- `start_time`、`duration`、`scoreboard_freeze_duration`、`scoreboard_type`（`pass-fail` / `score`）及 `penalty_time` 使用 [ICPC CCS 2022-07](https://ccs-specs.icpc.io/2022-07/contest_package.html#contestyaml) 键。解封时间使用 [CCS 2023-06](https://ccs-specs.icpc.io/2023-06/contest_api#contests) 的 `scoreboard_thaw_time`。
- `public` 采用 DOMjudge 9.0.2 的同名属性，显式 `false` 保留。省略时，原生 v4 文件导入沿用公开默认值，配置 API 沿用非公开默认值。
- `x-domjudge.pending_start_time` 保存尚未启用的预定开始时间，此时标准 `start_time` 为 `null`。若端点不足以表示相对时长，`x-domjudge.end_time` 和 `x-domjudge.freeze_time` 可保存已有绝对时间。完全未设定的开始或结束无需填写；无法确定时长时省略 `duration`。DOMjudge 9.0.2 原生导入需要已设定的开始时间与时长。
- `x-domjudge.removed_intervals` 是计分扣除时段，使用绝对时间对象 `{start, end}`。

ZIP 的 setup 导入也接受这些字段（不论配置文件是 `contest.yaml` 还是 `contest.json`）。ZIP 导出沿用 `contest.json` 作为配置文件，`x-domjudge` 仅保存在该文件；事件流沿用原 CCS 投影。旧 ZIP 未声明 `public` 时仍按非公开导入。
