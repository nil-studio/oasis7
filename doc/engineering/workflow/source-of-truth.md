# 开发流程规范

本文是 oasis7 通用开发、验证、评审、合入与交付的权威入口。日常高频规则维护在本文，低频专题按需查阅同目录分册：
- [PR 切片、契约锁边界与熔断](pr-slicing-and-circuit-breaker.md)（跨层/中大型改动）
- [Issue 五类、测试接收与 dot/Coding Agent 交接](issue-and-handoff.md)（建单、Triage、合入后复杂测试与队列交接）
- [项目拆解与并行开发](parallel-decomposition.md)（跨模块拆解、多 PR 计划、并行派工与接口前置）

## 1. 适用范围与规则边界

- **单一规范与防膨胀：** 脚本、CI、`AGENTS.md` 与 skills 仅执行或引用本规范，不得另设准入、审批、统一报表、字数门禁或完成证明链；规则冲突时修正实现与入口。
- **责任与工具中立：** 每项工作由明确负责人直接负责分析、设计、实现、自测及适用评审；专业角色按需协作，流程不绑定特定 Coding Agent（产品指定外部 Runtime 验收对象与现存配置校验不受免除）。
- **交付载体：** Git、PR、实际 CI 与评审记录承载代码交付事实；简单修改直接用 PR，独立开发任务按需用[子 Issue](parallel-decomposition.md#code-task-sub-issues)（原生 sub-issue 可选），Project 按需使用。
- **授权与规则同步：** 实施授权覆盖同目标同范围内的修改、测试与修复（提交更新、测试失败或 `main` 前进不重复确认）；扩大目标/范围、新增外部影响或改变交付对象时才确认。修改必需检查或合入策略须同步规范、实现、入口与 GitHub 保护设置，只改文档不解除门禁。

<a id="language-and-writing"></a>
### 1.1 语言与写作要求

Trace ID: O7-REQ-45815c91-fc25-43b0-b91b-e0ec221b6a20

适用于仓库内所有文档及 Issue/PR/评审/交接记录。准确、完整优先于简练：删除套话、重复解释与无关免责声明；写清条件、对象、动作、结果及版本/适用范围，区分事实、推断与计划；同一规则只维护一处，其余位置引用。评审针对本次新增或修改文字（冗余则删、含糊则改、缺项则补）。

## 2. 日常开发

开始前明确问题、可观察结果、范围/非目标、验收方式与交付终点（只读分析无需建分支、工作区或远程评论）。

- **接手与认领：** 接手已有 Issue 前核对正文、评论、已有会话及同目标 PR，确认无重复处理或有效暂停后，在原 Issue 留开工 comment（范围与负责人/会话关联）并回读确认。同会话续做复用原认领；子任务在各自子 Issue 认领。
- **分支与工作区：** 独立分支修改，禁改 `main` 或主 worktree，保留他人工作，`third_party/` 只读（门禁拦截）。先查 `git worktree list --porcelain` 复用干净路径；新增用 `./scripts/new-task-worktree.sh <module> <task> --base <ref>`（根目录取 `oasis7.task-worktrees-root`，不用 App `create_worktree`/fork/handoff 绕过）。新分支默认 `task/<module>-<task>`；Cargo 用各 worktree 本地 `target/`（`sccache` 跨工作区复用）；日常用开发 wrapper，正式验收用 canonical 命令（见 [testing-manual.md](../../../testing-manual.md)）。

<a id="small-complete-pr"></a>
**优先小而完整的 PR。** 按可独立验收的完整结果组织 PR，在目标分支独立正确、可构建验证；符合[切片分册](pr-slicing-and-circuit-breaker.md)单片硬边界的独立任务默认单分支连续 commit、自测收敛后成批推送。仅在满足以下任一条件时拆多 PR：① 超出单片 Crate/相邻环/行数/活跃路径硬边界；② 解除真实下游阻塞；③ 明显超[30 文件建议](parallel-decomposition.md#code-task-file-limit)或跨多独立职责；④ 分步生效的兼容/安全契约；⑤ 共享热点入口隔离。无外部下游等待时，同模块同构搬迁、同行为修复及同类 CI/脚本配置优先合并交付。单 PR 硬边界由 `scripts/check-pr-boundaries.sh` 执行。

<a id="minimal-complete-change"></a>
**最小完整改动**

Trace ID: O7-REQ-5e1d88ca-5a3b-41dd-ac2b-e8d4985fb412

修改前读相关实现，沿调用与数据流核对消费者、状态、错误处理与约定。优先复用仓库已有能力、标准库与已采用依赖；新增抽象/配置须服务本次验收或已确认边界，不为假设未来预留，且不跨层硬合并不同职责。在满足正确性、安全、错误传播、恢复与兼容的前提下选择最易维护的最小实现，无关清理不自动纳入。方法见 [executing-project-tasks](../../../.agents/skills/executing-project-tasks/SKILL.md)。

<a id="architecture-design-review"></a>
**架构方案定稿前与实施中的复杂度审查。** 新建核心抽象、公共协议/数据模型、重要持久化或恢复设计、跨层演进、多消费者共享接口或批量迁移，须在定稿和批量实施前经独立架构评审（评审者不得批准自己设计/实现的部分）；普通局部 Bugfix 与机械文档保持轻量。定稿前以源码、生产者/消费者和合同为输入比较替代方案、推演演进与恢复场景，重要未证假设先做最小真实纵向样板（受限样板不代签全量交付；兼容 oracle、安全核验与性能特化不得为形式 DRY 被删）。确认的阻断风险须解决或由有权决策者明确接受有界风险（不得豁免安全/正确性合同）。实施中若出现大量同构适配、重复事实源或样板失败，暂停受影响扩展并仅复审变化范围。方法见 [reviewing-architecture-design](../../../.agents/skills/reviewing-architecture-design/SKILL.md)。

<a id="task-scope-change"></a>
**范围变化与新发现的处置：**
- 本次变更引入/加剧的问题或当前正确交付必需联动：在原目标和授权内完整处理（必要正确性/安全/恢复义务不得移出）。
- 新独立交付结果或无关问题：按父目标与授权决定拆出或另行承接，不自动吸收；只读发现不自动建 Issue。
- 无实际风险的纯简化/风格建议：按非阻断处理，说明理由可不改。
- CI/工具/环境/权限缺口：明确最小解除动作，必要检查仍须通过。
- 新增公共接口/扩大权限或规模使原计划失效时，先暂停受影响扩展并更新原 Issue/PR 计划与[剩余承接](parallel-decomposition.md#decomposition-evidence-and-remainder)（不自动扩大当前 Draft 锁定白名单）；触[熔断条件](pr-slicing-and-circuit-breaker.md#4-自动熔断阈值与只读拆骨止损协议salvage-protocol)立即停写转只读拆骨。

**回归与追踪：** 可稳定自动复现的行为缺陷须有能检出的回归测试（可复用已有测试）。

Trace refs: O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6；跨层要求按[追踪规范](../doc-governance/cross-layer-requirements-traceability.design.md)对新增/实质修改项关联唯一 Trace ID（`scripts/requirement-trace.py check` 已接入 `doc-governance-check.sh` 校验；只读查询见 [requirement-trace.README.md](../../../scripts/requirement-trace.README.md)；文档机械检查边界见[内容规范](../doc-governance/product-documentation-standard.design.md#advisory-content-checks)与[系统设计关系合同](../doc-governance/system-design-writing-standard.design.md#product-system-design-relations)）。涉及游戏设计/玩法/交互变化时按[设计领域覆盖](../doc-governance/product-documentation-standard.design.md#game-design-coverage)核对直接消费者（Trace refs: O7-REQ-2ed6648d-2987-474a-a58f-d5b77f683748）。影响对外行为/接口/部署时同步维护文档，涉及阶段进展或重要决定按[指挥面板流程](../command-center/command-center.manual.md)维护[项目状态](../command-center/README.md)与[架构索引](../command-center/architecture/README.md)（不预写未发生事实）。

<a id="information-record-placement"></a>
### 2.1 长期文档与过程记录的归属

长期文档（PRD/design/manual/runbook/README）只保留稳定要求、设计决定、接口/安全/兼容合同与使用方法，不写逐 PR 执行/CI 流水；短期目标与进度归 Task/PR，原始运行证据按生命周期保存，派生摘要归指挥面板并回链主责来源。已关闭/`not_planned` 任务仅作历史来源；有效暂停与能力缺口须在当前 PR/入口可见；后续 PASS 不改写旧失败历史。Issue/PR 评论仅在**实质变化**时发布，禁止轮询打卡。`.pm/`、`.codex/`、`session.meta` 及未受控 `*.log` 禁止入仓（由 `scripts/check-governance-hygiene.py` 门禁拦截）。

<a id="root-cause-design-check"></a>
### 2.2 根因确认后的设计检查与修复

发现问题先区分**应然**（要求/设计）、**实然**（源码/配置）、**验证**（绑定版本与环境的证据）及**历史**，修复前检查受影响的要求与系统设计：
- **要求或设计有缺陷（含同时存在实现 bug）：** 先修订受影响的要求/设计，再补回归测试、修实现并验证（可在同一 PR 连续完成）。
- **设计正确仅实现偏离：** 直接补/复用回归测试并修实现，不为走流程改正确设计。

可自动复现行为须先观察回归失败再修复。实现正确仅文档失实时只修文档；实然违背应然必须修代码，严禁改写正确要求、放宽测试或用脚本改文档迁就错误实现。

<a id="issue-lifecycle"></a>
### 2.3 Issue 五类与转换

完整规则（五类 `type:*` 标签准入/转换、开发测试 vs 合入后复杂测试分工）见分册：[Issue 五类与转换](issue-and-handoff.md#issue-lifecycle)。

<a id="test-task-acceptance"></a>
#### 测试任务的接收与完成

完整规则见分册：[测试任务的接收与完成](issue-and-handoff.md#test-task-acceptance)。

<a id="coding-agent-issue-handoff"></a>
### 2.4 可选的 dot 与 Coding Agent Issue 交接

<a id="coding-agent-task-claim"></a>
完整规则（`implementation:*` 标签、领取与状态维护、TPM 交接）见分册：[dot 与 Coding Agent Issue 交接](issue-and-handoff.md#coding-agent-issue-handoff)。

<a id="parallel-task-development"></a>
### 2.5 项目拆解与并行开发

<a id="project-decomposition"></a><a id="independent-development-sessions"></a><a id="verifiable-code-task"></a><a id="planned-pr-scope"></a><a id="planned-pr-checklist"></a><a id="code-task-file-limit"></a><a id="code-task-acceptance-readiness"></a><a id="delivery-feasibility"></a><a id="code-task-sub-issues"></a><a id="task-decomposition-delivery"></a><a id="interface-prerequisite-delivery"></a><a id="decomposition-evidence-and-remainder"></a>
完整规则（模块增量、独立开发会话、预计 PR 边界与 checklist、30 文件建议、子 Issue 关联、接口前置交付、并行隔离与剩余验收承接）见分册：[项目拆解与并行开发](parallel-decomposition.md)。

## 3. 验证与评审

开发者随 PR 完成适用单测及无外部依赖集成测试（覆成功/拒绝/恢复，预期来自需求/合同/独立基线，不凭成功日志或同源生成预期判定）；命令与构建复用见 [testing-manual.md](../../../testing-manual.md) 与[本地 Rust 反馈](../../../testing-manual.md#local-rust-feedback)。

<a id="local-rust-validation"></a>
**普通开发任务的本地 Rust 验证：** 普通开发默认不在本地跑重型 Rust 构建或耗时 `> 2 min`（`120s`）的测试脚本与构建（含大依赖 `cargo check/test/build/clippy`、不带 `--dry-run` 的 `check-local.py --profile affected`、全量 `test:ui` / 批量 `ci-workflow*.test.py`、全量 workspace 或 required/full 套件，尤其在新建或云端冷 `target/` 工作区），统一交由当前 PR CI 验证；开发者负责补齐测试、在推送前收敛时通过 `check-local.py --profile quick` 与 `check-local.py --profile affected --dry-run` 核对基线与 CI 选测覆盖并修复失败。非 GitHub CI 环境由 `scripts/cargo-dev.sh` 及 `scripts/governance/local-command-guard.py`（`.agents/hooks.json`）执行 `120s` 硬超时中断（纯静态基线 `quick` 与 `doc-governance-check.sh` 保留 `600s` 窗口）；触发拦截或超时中断后严禁在本地反复重试或拆小硬跑，仅用户明确要求或普通 CI 无法提供的专项真实环境验收方可显式设置 `OASIS7_ALLOW_HEAVY_LOCAL=1`。PR 描述如实写明“轻量/单点预检 + 重型套件交由 PR CI `required-gate` 验证”即为合规；CI 未完成不得宣称通过。

**CI 分层、选测与安全边界：**
- **分层与精确选测：** 普通 PR 快速反馈、关键改动定向加测、`main` 每四小时完整回归（[CI 专业要求](../../testing/ci/ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)）。选测覆盖增删改、重命名两端、依赖、features、生成输入、共享配置与锁文件；未登记路径按[未登记路径门禁](../../testing/ci/ci-tiered-execution.prd.md#ci-unknown-inputs)直接失败。`required-gate` 以 `always` 汇总所有选中必要任务，全部真实成功才通过。
- **版本绑定、只读权限与镜像：** CI 结果须对应实际 source HEAD 及合并树身份。普通 PR CI 只读且无生产凭据，特权验证走固定版本受控入口，PR 缓存/产物不得作特权可执行输入。Linux CI 镜像从[共用底座](../../testing/ci/ci-base-images.design.md)选最小目标，先可信构建验证再独立固定 digest。
- **强制独立评审：** 权限、凭据、共识、持久化兼容、不可逆迁移、关键安全边界、CI workflow/选测规则及开发门禁变更必须经对应能力独立评审（评审者不得批准自己编写的部分）；普通变更在当前会话自检，不为常规代码检索、文档阅读或普通自检派生 subagent。确需派独立评审或试玩 subagent 时，仅传递精确范围、路径与适用条款摘要，避免全仓重复盲扫。

<a id="evidence-based-review"></a>
**有依据的评审：** 先读要求与 diff，沿调用/状态核对消费者，按“正确性/安全/数据保护/实际负载 → 验证/性能/简化”排序。缺陷给具体位置、触发条件/可达路径、影响及依据；真实正确性/安全/数据风险须修复或证伪，无风险纯简化/风格建议按非阻断处理。修改后仅复审实际变化及受影响部分。方法见 [requesting-repo-owned-review](../../../.agents/skills/requesting-repo-owned-review/SKILL.md)。

**`BEHIND`、UI 与专项验证：** 当前 source HEAD 通过全部必需 CI 即满足 CI 合入条件，`main` 前进或 `BEHIND` 本身不要求重跑（关闭“合入前必须跟上 base”）；仅存在合并冲突或 `main` 相关变化带来明确集成风险时更新分支验证实际组合。修改 UI 须在 PR 附实际运行截图（标明版本、状态与视口）。缺测试先补普通 CI，仅普通 CI 无法提供环境/跨系统状态时增专项验证。绿灯后追加阻塞验证须暂停合入直至当前版本通过。

<a id="agent-gameplay-selftest"></a>
### 3.1 Agent 游戏功能的开发自测

命中触发范围（Agent 游戏接入、正式玩家 Skill 使用方式/指令/上手路径（含纯 Markdown）、能力发现与行动、实际 Runtime/worker、目标/问答/审批、预算/停止/恢复、Agent 可玩玩法及关联 Web/桌面观察与高层指导）时，负责人须主动按[开发 Agent 自测操作手册](../../testing/manual/agent-runtime-self-playtest.manual.md)固定候选与获准私有测试环境，派真实独立试玩 subagent 读取同一候选正式 Skill 自主游玩（禁给源码答案或测试侧写权限），核对原世界操作/回执并按 §2.2 修复复测。普通 CI、固定脚本、mock、模型自报或截图存在均不代签自主试玩；缺前置须完成可执行预检并将受影响场景如实标 `blocked`/`inconclusive`（不得改标 `not_applicable`/通过）。

## 4. PR 与合入

PR 标题和完整 commit message 使用英文（由 `scripts/check-pr-boundaries.sh` 校验，自动豁免 `Co-authored-by:` / `Signed-off-by:` 等署名 trailer）；非自动依赖更新机器人（如 Dependabot / Renovate）创建的 PR 标题统一携带与正文 `Slice-Type` 一致的 `[Slice: <Slice-Type>]` 标签（如 `<type>(<scope>): [Slice: <Slice-Type>] <summary>` 或 `[Slice: <Slice-Type>] <summary>`），保持 `git log --oneline` 与三层审计口径一致。

<a id="pr-description"></a>
### 4.1 PR 描述

Trace refs: O7-REQ-45815c91-fc25-43b0-b91b-e0ec221b6a20；本节落实[语言与写作要求](#language-and-writing)。

以[默认 PR 模板](../../../.github/pull_request_template.md)为起点，让未参与执行的读者无需翻查聊天或 diff 即可回答“为什么改、改变什么、验证了什么、还缺什么”：写清问题与目的（含机器校验字段 `Slice-Type`、`Allowed-Crates`、`Active-Path-Impact`、业务切片 `Dark`/`Adapter`/`Cutover` 必填且须在 `doc/` 正式声明的 `Trace-Refs`（禁止 `N/A` 豁免） 及人工核对 `Planned-Slice`）、行为/能力变化（文档 PR 区分设计/实现/验证状态）、代码规模（超 30 文件或调计划说明原因）、验证对象/方法/结果与未覆盖项（含 `./scripts/check-pr-boundaries.sh` 及[切片验证映射](../../../testing-manual.md#pr-slice-verification-mapping)，不得仅写“CI 通过”），以及关键风险与剩余事项。详细日志与旧候选失败放评论或折叠附录，有效暂停与关键未验证范围保持正文可见。

### 4.2 评审与合入

需前置锁边界的切片按[切片分册 §1](pr-slicing-and-circuit-breaker.md#1-前置契约-draft-pr-工作流scope-lock-before-coding)先建零改动空提交 Draft 锁定 `Slice-Type`、`Allowed-Crates`（业务切片含 `Trace-Refs`）；普通修改可先建草稿或完成后建 PR。同范围 PR 持续更新，本地收敛后成批推送；触熔断转只读拆骨。

暂停合入限制须在 PR/入口可见（PR 带有 `do-not-merge` / `hold` / `implementation:paused` 标签或正文 `Merge-Hold: active` 时由 `scripts/check-pr-boundaries.sh` 物理阻断且不被 `pr-boundary-override` 绕过），仅用户或已授权主体可解除。合入前核对当前 source HEAD、全部必需检查（`required-gate` 与 `Slice, Scope-Lock & Architecture Ring Gate`）、已解决的评审线程、适用评审、冲突与用户限制；走受保护 Squash 路径并绑定 `--match-head-commit`，禁止 `--admin` 或伪造成功绕过门禁。

CI 等待强制统一单次调用[静默等待器](../../scripts/design.md)（`python3 scripts/governance/wait-pr-ci.py --pr <PR> --head-sha <SHA> --json`），按返回状态继续任务（若宿主将长耗时命令转入后台任务，立即结束当前轮等待完成通知；严禁使用 `gh run watch` 与 `gh pr checks --watch` 刷屏重绘，严禁循环调用 `gh pr checks`、`sleep` 或任务状态轮询）；失败时优先依据其有界 `log_excerpt` 诊断，确需补查日志时按错误关键字截取片段，禁止拉取或转发全量原始日志。该工具不代替本节的合入前核对。

<a id="ci-priority-label"></a>
### 4.3 受控 CI 快车道标签（`ci-priority` 与 `ci-hotfix`）

`.github/workflows/rust.yml` 对同仓库非草稿 PR 支持两类受控标签（补打标签即自动重触发运行并取消在途旧运行）：
- **`ci-priority`**：将 `required-gate` 路径上的 Linux job 路由至付费 Larger Runner（`oasis7-priority-linux`，Ubuntu 24.04；公开仓同样计费），不缩减选测范围。
- **`ci-hotfix`**：面向紧急修 CI 的止血快车道，由 `policy_sha` 规划器将 `pr-fast` 收窄至控制面最小集（`baseline` + `workflow_governance` 及命中的 Python 控制合同组，跳过重型业务 Rust/Windows/Web 矩阵，约 4 分钟汇入 `required-gate`；仍强制校验未知路径门禁与 `FIXED_TESTS` 红线，主干 `main-fast` 与周期 `periodic-full` 保持原完整验证）。

**未经用户或维护者明确授权，任何开发会话、Agent 或贡献者不得擅自添加或使用 `ci-priority` 或 `ci-hotfix`。**

## 5. 交付、状态与清理

按约定交付终点报告：分析/方案/可评审 PR 注明代码是否已合入；代码交付须确认真实 merge 状态与合入提交；含部署/迁移/真实环境验收或多 PR 整体目标的请求须全量完成后方宣称完成。协调多交付项的父 Issue 须待全部义务满足后关闭；承载已声明 `O7-REQ-*` 的 Epic 或末棒业务切片关单收口时，若代码切片未同步回写关联 `.prd.md` 状态卡，须按[三层度量与签收对账](delivery-governance-and-hygiene.prd.md#req-gov-trace-002)核对未回写叶卡与待签收候选，以独立收尾 `[Slice: Docs]` PR 刷新已交付子范围、拆包后路径与核对基线 SHA（满足终验条件时推进状态枚举）。

任务验收且 PR 实际合入后，删除本任务本地验收输出（临时日志、截图、fixture、运行目录、回执）及分支备份（无论位于工作树内外，不得迁移/压缩代替删除）。一次性工作区确认根 `target/` 全部可重建后可显式传 `--allow-cargo-target` 清理；固定开发 worktree 的本地 `target/` 可跨串行任务复用并按需回收；禁递归删全局 Cargo/`sccache` 缓存。清理前核准仓库、路径、分支、预期提交与占用，不删 `main`、不强删绕过检查。

<a id="submodule-worktree-cleanup"></a>
### 5.1 含子模块工作区的有条件清理

Trace ID: O7-REQ-a805d965-b040-44ba-9af1-68ca3c96b2d8

Git 对含子模块 worktree 要求 `--force`。仅在目标已交付、独立未锁定，path/branch/expected HEAD 精确匹配，主工作树与递归子模块（含反初始化后留存的 Git 数据）均无未提交/未跟踪/未知 ignored/未推送提交/自定义 config 或 hooks/外置或共享 Git 数据/额外 linked worktree 且无进程占用时，允许通过[资源清理入口](../../../scripts/resource-cleanup-executor.py)显式传入 `--allow-submodules --execute`，先非强制反初始化，再对该精确路径执行一次 `git worktree remove --force`（禁止双重 `--force`、不自动 fetch，预览或任一检查失败不得执行；观察域沿用[清理接口](../../scripts/prd.md#资源清理接口)）。

## 6. 异常处理与操作保护

- **局部隔离：** 异常只阻塞依赖该结果的动作（测试失败阻合入但允许同范围修复；Project 不可用不阻开发），说明失败、影响与下一步。
- **写前核实与写后读回：** 远程写入或破坏性操作前核准目标、权限与限制，执行后以服务器事实核实；结果不明先查询协调，禁盲目重做非幂等操作；push、合入与删引用使用预期版本保护。
- **生产操作与凭据：** 部署、迁移与生产操作须在授权范围内并沿用对应 runbook（如[公开测试网部署与恢复](../../p2p/blockchain/public-testnet-governed-bootstrap.runbook.md)）。凭据与敏感运行数据严禁写入仓库、公共日志或 PR。
