# 工程门禁趋势基线（2026-03-11）

审计轮次: 4

本页是下述固定统计窗口的历史证据，样本、阈值、原计算及建议保留其当时含义；“当前”“近期”和 TASK 后续动作均指原窗口，不是今天的健康结论或待办。新巡检按[运行治理方法](../governance/README.md#仓库健康巡检)建立自己的观察窗口，结果放在当前 PR/已有记录，不向本历史样本追加后续运行，不因本次定位澄清重签审计轮次。

## Meta
- Baseline ID: `ENGINEERING-TREND-BASELINE-20260311`
- 统计窗口: `2026-03-03` ~ `2026-03-09`
- 汇总角色: `producer_system_designer`
- 样本数: `4`
- 指标结论: `green_with_small_sample`

## 指标定义
- 违规率：统计窗口内 `残留违规数 / 样本基数` 的聚合结果；只统计任务收口后仍未修复的问题。
- 修复时长：单个样本从发现到关闭的自然日时长均值。
- 回归率：已完成治理样本中，在后续样本再次触发同类问题的数量 / 已关闭样本数。

## 红黄绿阈值
| 指标 | Green | Yellow | Red |
| --- | --- | --- | --- |
| 违规率 | `<= 5%` | `> 5% 且 <= 15%` | `> 15%` |
| 修复时长 | `<= 3d` | `> 3d 且 <= 7d` | `> 7d` |
| 回归率 | `0%` | `> 0% 且 <= 10%` | `> 10%` |

## 样本明细
| Sample ID | 来源 | 样本基数 | 残留违规 | 发现日期 | 关闭日期 | 修复时长 | 回归数 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `TASK-ENGINEERING-017` | `doc/engineering/evidence/retired-devlog-summary.md` | `336` | `0` | `2026-03-03` | `2026-03-03` | `0d` | `0` | 专题 `*.prd.md <-> *.project.md` 双向互链全量覆盖，最终 `design_missing_project_link=0`、`project_missing_design_link=0`。 |
| `TASK-ENGINEERING-018` | `doc/engineering/evidence/retired-devlog-summary.md` | `12` | `0` | `2026-03-03` | `2026-03-03` | `0d` | `0` | 12 个模块主项目任务项全部显式标注 `test_tier_required/full`。 |
| `TASK-ENGINEERING-019` | `doc/engineering/evidence/retired-devlog-summary.md` | `7` | `0` | `2026-03-03` | `2026-03-03` | `0d` | `0` | 修复 7 条活跃文档断链，并将引用路径可达门禁纳入 `doc-governance-check.sh`。 |
| `TASK-ENGINEERING-034` | `doc/engineering/evidence/retired-devlog-summary.md` | `1` | `0` | `2026-03-09` | `2026-03-09` | `0d` | `0` | 角色名白名单门禁接入后，devlog / handoff 的角色命名统一纳入标准角色集。 |

## 当前基线结果
- 违规率：`(0 + 0 + 0 + 0) / (336 + 12 + 7 + 1) = 0 / 356 = 0%` → `green`
- 修复时长：`(0d + 0d + 0d + 0d) / 4 = 0d` → `green`
- 回归率：`0 / 4 = 0%` → `green`

## 基线解读
- engineering 门禁在近期样本窗口内表现为“当次发现、当次收口、无残留违规、无记录回归”，说明治理动作具备较强的即时收敛能力。
- 当前 baseline 样本偏小，且 3 个样本集中于 `2026-03-03`，更适合作为第一份方向性基线，而非长期稳定性结论。
- `TASK-ENGINEERING-004` 应优先把季度审查模板与本基线绑定，避免趋势统计停留在一次性报告。

## 建议动作
- `qa_engineer`：在季度审查中优先复用本 baseline 的三项指标与样本字段。
- `producer_system_designer`：继续完成 `TASK-ENGINEERING-004`，让季度治理复盘直接消费本趋势数据。
- 工程维护者：后续新增门禁任务时，按同一表头追加 trend sample，避免口径漂移。
