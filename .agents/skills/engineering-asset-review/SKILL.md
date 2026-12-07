---
name: engineering-asset-review
description: Use when auditing oasis7 documentation drift, dead or transitional code, test value, or process noise across modules or after major cutovers. Do not use as a substitute for routine single-PR review.
---

# engineering-asset-review

通用规则见[开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)、[切片与熔断规范](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)与[工程运行治理](../../../doc/engineering/governance/README.md)。日常单个 PR 的实现与合同审阅仍使用 [requesting-repo-owned-review](../requesting-repo-owned-review/SKILL.md)；本方法用于跨模块、周期巡检或重大架构 `[Slice: Cutover]` 后的工程资产熵审与退役裁定，不构成新的规则来源或审批门禁。

## 1. 固定基线与按需取证（四选 N）

开始前先解析并记录本次审阅的固定 `main` 提交 OID（`git rev-parse origin/main`），所有取证基于同一提交读取，避免中途基线漂移导致交叉结论矛盾。具备独立会话或 subagent 能力时可按维度分头独立取证再汇总反证；当前环境无独立多会话能力时，必须显式注明“单会话顺序执行”，不得角色扮演冒充并行多 Agent。

按本次风险与目标选用以下一个或多个检查面（只读诊断脚本可用时优先消费其输出；脚本或可选外部工具未安装时如实记录 `skipped` 并使用原生 `git` / `cargo` 命令取证）：

| 检查面 | 取证重点与候选信号 |
| --- | --- |
| **语义一致性（Semantic）** | 对照[根因与设计检查](../../../doc/engineering/workflow/source-of-truth.md#root-cause-design-check)与[要求追踪](../../../doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md)，核查活跃 `doc/`、`AGENTS.md`、`testing-manual.md`、`.agents/skills/` 是否残留已下线路径/包名，或实现切流后职责、权限、恢复口径与当前源码冲突。 |
| **消费者可达性（Reachability）** | 从正式运行/发布二进制、WASM 扩展及运维 `tools/*` 出发区分生产根与纯测试根（`cargo metadata`、`rustc` `--lib --bins` vs `--tests`、可选 `cargo-machete` / `crates/oasis7_viewer` `npx knip`），排查“生产零引用仅测试自调”模块、零宿主 `scripts/` 脚本，以及关联 `#<issue>` 已关闭却仍保留的 `#[allow(dead_code)]` / `Adapter` 兼容层。 |
| **测试有效性（Test Quality）** | 对照[公共行为与独立预期值](../../../testing-manual.md#regression-oracle)，排查无有效断言空跑、孤立 `.is_ok()` / `.is_some()` 表面断言、被测函数同源生成预期值、违反证据分层假冒 `L4B / self_playtest`，以及与同包快测覆盖完全重叠的高耗时慢测。 |
| **过程信息噪音与重复膨胀（Information）** | 对照[长期文档与过程记录的归属](../../../doc/engineering/workflow/source-of-truth.md#information-record-placement)与[单点维护原则](../../../doc/engineering/workflow/source-of-truth.md#language-and-writing)，排查：① 混入长期规范的可变进度表、并入 `doc/` 的单次运行原始大日志/截图池、脏文件及无实质变化轮询留言；② **跨入口重复复述与常驻 Token 膨胀反例**——在 `AGENTS.md`、`doc/engineering/workflow/*`、`.agents/roles/*`、`.agents/skills/*`、`.agents/dot/*` 或模板中大段抄写主责规范原文、对已由代码/平台硬门禁拦截的约束仍做多段防御性文字叮嘱，或将低频专题塞入高频常驻入口导致每次会话无谓消耗大量 Token。 |

## 2. 强制反证（Counterexample 四问）

静态线索、编译告警与覆盖率重叠只代表**候选疑点**，不等于可删除或文档有误。对每条候选，在提出修改或退役建议前必须逐一核查以下反证问题；任一反证成立即推翻误报或收窄范围：

1. **隐式或条件入口反证：** 目标代码/脚本是否由 WASM ABI/FFI、过程宏、`build.rs`、特定目标平台（Windows/macOS/Linux）、非默认 Cargo feature、Docker/打包流水线或人工运维恢复手册调用？
2. **外部与跨版本兼容反证：** 目标接口、字段或序列化往返测试是否承担外部 SDK、跨进程线协议（如 `oasis7_proto`、`oasis7_viewer_codec`）或持久化/冷归档格式的向后兼容承诺？
3. **关键低频回归反证：** 低频或看似冗余的测试是否专门守护权限拒绝、共识分叉/拜占庭容错、崩溃重启恢复或历史真实事故边界？（此类回归严禁仅凭执行频次低而裁剪。）
4. **应然与实然方向反证（含文档摘要例外）：** 文档与源码不一致时，核查上位 PRD/设计与变更历史——究竟是架构已获准演进而文档未同步（应修文档），还是当前代码偏离了有效设计合同（应按缺陷修代码，严禁改写正确设计迁就错误实现）？针对**重复描述/Token 膨胀**候选，同时反证是否为独立阅读必需的 1 句摘要+主责链接、机器解析字面量（如 `test_check_pr_boundaries.py` 断言）、跨仓引用锚点或唯一 `Trace ID`；仅将大段复制主责正文、与现行硬门禁重复的防御性长文、或挤占高频常驻入口的低频专题判为确凿膨胀。

对拟删除的死代码或孤儿脚本候选，在可行范围内须结合一次隔离删除或可见性收窄（如 `pub` → `pub(crate)`）验证受影响检查是否通过；未执行编译/删除实验的条目只能标为“待验证候选”。

## 3. 去重、归并与输出边界

汇总经反证仍成立的问题前，必须实时检索最新 `origin/main`、开放及近期关闭的 GitHub Issue 与在途 PR（含认领记录和有效暂停指令）：

- **记录最小可核事实：** 每条确认项写明 `固定 main OID`、`文件路径:行号（或符号/命令）`、`违反的主责条款或无消费者事实`、`已执行的反证核查与未知边界`、`建议处置（修代码 / 修文档 / 分片退役 / 补强或合并测试）`。
- **按根因与切片边界归并：** 同一迁移遗留或同一模块的同类问题归并到现有承接 Issue（补充新证据而非重复建单）或新建单个有界 Issue（遵守五类 Issue 合同）；后续清理 PR 须遵守 `MAX_CRATES <= 3` 与相邻环上限，跨层死代码按 `L3 -> L2 -> L1 -> L0` 自顶向下分批剥离。
- **零永久流水噪音：** 不向仓库提交一次性巡检报告 `.md`；同一开放 Issue 若相对上轮无新证据或状态变化，保持静默（`no-op`），不发表“今日继续存在”式轮询评论；未经授权不自动删除资产、不自动修改代码、不自动级联关闭其他 Issue。

## Related methods

- [requesting-repo-owned-review](../requesting-repo-owned-review/SKILL.md)
- [executing-project-tasks](../executing-project-tasks/SKILL.md)
- [verification-before-completion](../verification-before-completion/SKILL.md)
