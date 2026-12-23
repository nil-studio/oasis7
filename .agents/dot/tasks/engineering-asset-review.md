# 周度工程资产熵审与切流退役核查

此任务由时间表指定的 subagent（或在重大架构 `[Slice: Cutover]` 合入后由主 Agent 按需派出的独立 subagent）执行。目标是按照 [engineering-asset-review](../../skills/engineering-asset-review/SKILL.md) 对 `nil-studio/oasis7` 执行低频、有反证、零刷屏的跨资产熵审与过渡资产退役核查。通用开发规则以[开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)为准，权限边界遵循 [AUTONOMY.md](../AUTONOMY.md)。

## 输入与触发范围

1. **周度例行抽样（`weekly-engineering-asset-review`）：** 使用主 Agent 提供的计划周一本地日期 `D`（时区 `Asia/Shanghai`）、实例键 `eng-cc/oasis7/weekly-engineering-asset-review/YYYY-MM-DD` 与已采用的规则提交。读取实读时刻最新 `origin/main` 固定提交 OID，优先围绕过去 7 日合入的 `[Slice: Cutover]` / `[Slice: Adapter]` 改动、热点模块活跃文档、已关闭 Issue 关联的过渡标记，以及**常驻/高频流程入口与规范（`AGENTS.md`、`doc/engineering/workflow/*`、`.agents/roles/*`、`.agents/skills/*`、`.agents/dot/*`）的跨文件重复复述与 Token 膨胀反例**抽样核查，不重扫全仓历史归档。
2. **重大迁移按需触发：** 当承载跨层迁移的父/子任务（如三层解耦或核心状态机切流）完成 `Cutover` 合入且用户在授权范围内要求退役核查时，以单次明确范围任务运行同一方法，使用独立幂等键，不占用或覆盖周度例行实例记录。

同一周度实例及原预算内，按 [reviewing-architecture-design](../../skills/reviewing-architecture-design/SKILL.md) 对近期重大设计候选、跨层迁移、重复适配和计划异常抽样架构风险；优先核对尚可调整的设计及实际消费者。只读检查不代替定稿前的独立评审，不新增任务槽或自动停工；不明证据按下述反证/去重规则处理。

本任务不新增 20 分钟或每日高频轮询；日常五类 Issue 分类与开放项盘点继续分别由 [增量 Issue 整理](issue-triage.md) 与 [开放 Issue 全量复核](issue-triage.md#daily-open-issue-review) 承担，不在本任务重复执行。

## 执行步骤与降级规则

1. **固定基线与取证：** 解析并记录本次读取的 `origin/main` 完整 40 位提交 OID。仓库已合入的只读诊断脚本（如语义影响、消费者可达性、测试空壳线索）可用时优先读取其针对该提交的输出；脚本尚未合入或本地缺少可选外部工具（如 `cargo-machete`、`npx knip`、`cargo-mutants`）时，在报告头显式标注 `executed / skipped` 计数及对应工具状态，并附上宿主预装核对命令（`cargo machete --version`、`npx --no-install --prefix crates/oasis7_viewer knip --version`、`cargo mutants --version`），回退使用标准 `git`、`Cargo.toml` 与源码核对，不得将未执行检查写成零问题。
2. **独立复核与强制反证：** 逐条候选必须按 [engineering-asset-review 的反证四问](../../skills/engineering-asset-review/SKILL.md#2-强制反证counterexample-四问)核查条件入口（WASM/FFI/宏/`build.rs`/平台/Feature）、跨进程/冷归档线协议兼容、低频关键安全/共识/恢复回归，以及“文档滞后 vs 代码偏离有效设计”方向。若运行环境当前不支持再拆独立反证会话，须在报告首段显式注明“单 subagent 顺序完成取证与反证”，严禁在单会话内模拟多角色对话冒充并行评审。
3. **同仓库互斥查重与有界落单：**
   - 所有 Issue 写入严格经 [HEARTBEAT.md](../HEARTBEAT.md) 的同仓库写入互斥串行执行，操作前实时回读开放及近期关闭的 Issue 与在途 PR（含有效认领和暂停指令）。
   - 反证成立或证据不足以排除合法用途的候选直接丢弃或仅在返回主 Agent 的报告中列为待观察项，**不得建单**。
   - 经反证仍确凿的问题按根因与模块边界（遵守[现行切片硬边界](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)及适用清理顺序）归并：已有开放 Issue 承接同范围且**无新增实质证据**时，严格执行 **`no-op`（零评论、零重复建单）**；确有新定位证据时仅追加一条增量事实评论；尚无承接时按五类 Issue 合同新建单个有界 Issue（保持待 Triage/待认领，不自动标 `implementation:ready` 或启动代码开发）。
   - 严禁自动修改仓库代码/文档、自动提 PR、自动删除分支/文件或自动批量级联关闭子 Issue。

## 返回给主 Agent

```text
结论：发现并归并确凿问题 / 候选均被反证推翻或已有在途承接（no-op） / 部分完成或阻塞。
基线与范围：计划日期或触发来源、规则提交、实读 origin/main OID、抽样模块/变更范围；可选外部工具 `executed=<n> / skipped=<m>` 明细与预装核对命令（`cargo machete --version`、`npx --no-install --prefix crates/oasis7_viewer knip --version`、`cargo mutants --version`）。
反证摘要：候选总数、被反证推翻的典型误报及依据、因证据不足未建单的未知边界（含单会话顺序执行降级说明，如适用）。
Issue 结果：新建或补充新证据的有界 Issue 链接；已承接且无变化保持静默（no-op）的既有 Issue 编号；未完成或权限受阻的写入。
结果：完整完成 / 部分完成 / 失败。
```

遵守派工预算与单次 60 分钟执行上限；达到上限或 GitHub 读取受限时如实报告已覆盖范围与未核实部分，不伪称全量洁净。
