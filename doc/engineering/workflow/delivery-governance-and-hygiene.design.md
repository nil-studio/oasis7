# 交付治理、代码卫生与三层度量系统设计

- 状态：`active`
- 主责：`repository_health_engineer`；包发布与部署安全契约与发布维护者协同审读
- 配对需求文档：[交付治理、代码卫生与三层度量需求](delivery-governance-and-hygiene.prd.md)（`PRD-ENGINEERING-037`）、[跨层要求追踪产品需求](../doc-governance/cross-layer-requirements-traceability.prd.md)（`PRD-ENGINEERING-038`）
- 上游流程规范：[开发流程规范](source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](pr-slicing-and-circuit-breaker.md)、[Issue 五类与交接](issue-and-handoff.md)、[项目拆解与并行开发](parallel-decomposition.md)、[包源与归档安全](package-source-security.md)
- 审读基线：`nil-studio/oasis7@68cd29b5d344f3b1c3b8b61f61bebce7a672c80f`

## 1. 问题、目标与非目标

### 1.1 问题与设计目标

仓库的通用研发工作流规范（`doc/engineering/workflow/*.md`）与跨层追踪规范定义了切片交付、暗发布过渡代码管理、Issue 五类状态机、并行开发隔离、工作区回收与跨层 `O7-REQ-*` 追溯规则。若缺少统一的系统设计层将这些规则显式映射到门禁状态机、事件分层策略与度量聚合器，极易出现两类工程故障：
1. **门禁时序自锁**：例如 PR 阶段与 `main` push 宽区间回扫共用同一严格工单状态检查时，“先合入 PR、随后立即关闭 Issue”的标准收尾动作会导致后续主干 `push` 回扫历史区间失败并锁死 `range_base`；
2. **治理规则与验证孤岛化**：散落在 `workflow/` 各分册的工程 `O7-REQ-*` 缺少统一的第二层承接与测试验证映射表，且缺乏一键量化三层对齐度的标准探针。

本设计建立从 **前置切片门禁 → 代码与工作树卫生分层扫描 → 跨层追溯与三层全景度量 → 工作流与发布安全契约验证** 的完整技术架构。

### 1.2 非目标

- 不引入有状态的中心化外部治理后端；所有门禁均基于确定性 Git 树快照、受控环境变量与可选的只读 GitHub API 快照运行。
- 不改变 `required-gate` 与 `Slice, Scope-Lock & Architecture Ring Gate` 的外部 GitHub 分支保护检查名称。
- 不放宽 `policy_sha` 控制面只读锁或 `third_party/` 只读红线。

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a`；[REQ-GOV-SLICE-001](delivery-governance-and-hygiene.prd.md#req-gov-slice-001) | [PR 切片、环跨度与控制面锁门禁](#pr-boundary-and-ring-gate) | 剥离 PR 正文 HTML 注释后解析 `Slice-Type`、`Allowed-Crates`、`Merge-Hold` 与 `Trace-Refs`，强制行数上限、最多 6 包、`L0–L3` 环跨度不超过 2 及控制面只读锁，支持 0 文件契约 Draft 短路 | 切片与门禁回归单测：[`scripts/tests/check-governance-hygiene-gate.test.py`](../../../scripts/tests/check-governance-hygiene-gate.test.py)、[`testing-manual.md`](../../../testing-manual.md#pr-slice-verification-mapping) | 产品适用性：N/A；reason=研发交付切片爆炸半径与元数据门禁设计；scope=`scripts/check-pr-boundaries.sh`、`scripts/governance/pr-boundary-limits.sh` 与 `pr-boundary-gate.yml` |
| Trace refs: `O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2`；[REQ-GOV-HYGIENE-001](delivery-governance-and-hygiene.prd.md#req-gov-hygiene-001) | [代码卫生扫描与关单策略分层](#rust-hygiene-and-closed-issue-policy) | 检测未挂载 `src/*.rs` 孤儿文件，审计 `// dark: #<issue>` 与非测试 `#[allow(dead_code)]` 的开放工单绑定，并按 `error`（PR）/ `warn`（`main` push 回扫）分层处置已关闭 Issue | 门禁与 push 区间分层单测：[`scripts/tests/check-governance-hygiene-gate.test.py`](../../../scripts/tests/check-governance-hygiene-gate.test.py)、[`scripts/tests/check-governance-hygiene-push-range.test.py`](../../../scripts/tests/check-governance-hygiene-push-range.test.py) | 产品适用性：N/A；reason=Rust 源码卫生与暗发布过渡标记生命周期治理；scope=`scripts/check-rust-hygiene.py` 及 CI `baseline` 接线 |
| Trace refs: `O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a`；[REQ-GOV-HYGIENE-002](delivery-governance-and-hygiene.prd.md#req-gov-hygiene-002) | [工作树禁入产物与空白字符卫生](#worktree-and-whitespace-hygiene) | 阻断 `.pm/`、`.codex/` 临时状态、`session.meta`、未受控 `*.log` 入仓并校验受管文件空白字符洁净度 | 工作树与空白字符契约单测：[`scripts/tests/check-governance-hygiene-whitespace.test.py`](../../../scripts/tests/check-governance-hygiene-whitespace.test.py) | 产品适用性：N/A；reason=Git 工作树清洁度与格式确定性治理；scope=`scripts/check-governance-hygiene.py` |
| Trace refs: `O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6`；[REQ-GOV-TRACE-001](../doc-governance/cross-layer-requirements-traceability.prd.md#req-gov-trace-001) | [跨层追踪与三层度量引擎](#trace-gate-and-three-tier-report) | 确定性扫描受管 Git 树中的 `Trace ID:` 唯一声明与 `Trace refs:` / `Trace-Refs:` 引用，联动 `check-pr-boundaries.sh` 阻断无合法已声明 `O7-REQ-*` 的业务切片 PR | 追踪解析与门禁回归测试：[`scripts/tests/requirement-trace.test.py`](../../../scripts/tests/requirement-trace.test.py)、[`scripts/tests/system-design-traceability-check.test.py`](../../../scripts/tests/system-design-traceability-check.test.py) | 产品适用性：N/A；reason=跨层需求标识解析、唯一性校验与 PR 关联门禁；scope=`scripts/requirement-trace.py` 与 `scripts/check-pr-boundaries.sh` |
| Trace refs: `O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac`；[REQ-GOV-TRACE-002](delivery-governance-and-hygiene.prd.md#req-gov-trace-002) | [跨层追踪与三层度量引擎](#trace-gate-and-three-tier-report) | 聚合 `doc/product/` L1 双状态卡与 L2 设计覆盖/孤儿 ID、全仓（产品+工程域）确定性 `O7-REQ-*` 声明统计，以及 L3 架构环映射、代码标记、Issue 标签与业务 PR 可见正文 `Trace-Refs`，输出 `text` 或 `json` 报表并提供 `--strict` 校验 | 三层全景报表契约单测：[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py) | 产品适用性：N/A；reason=三层开发体系端到端可观测性与一致性审计工具；scope=`scripts/check-governance-hygiene-three-tier-report.py` |
| Trace refs: `O7-REQ-45815c91-fc25-43b0-b91b-e0ec221b6a20`；[语言与写作要求](source-of-truth.md#language-and-writing) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 统一规范正文单一事实源、PR 可见描述结构以及英文标题与提交信息格式校验 | 文档提示与治理检查单测：[`scripts/tests/doc-content-warnings.test.py`](../../../scripts/tests/doc-content-warnings.test.py)、[`scripts/tests/doc-governance-check.test.sh`](../../../scripts/tests/doc-governance-check.test.sh) | 产品适用性：N/A；reason=工程文档与 PR 记录表达规范；scope=全仓文档及 PR 元数据校验 |
| Trace refs: `O7-REQ-5e1d88ca-5a3b-41dd-ac2b-e8d4985fb412`；[最小完整改动](source-of-truth.md#minimal-complete-change) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束变更沿真实调用链与受影响范围收敛，通过影响面分析与按路径选测避免无关搭车修改 | 影响面与可达性单测：[`scripts/tests/check-governance-hygiene-impact.test.py`](../../../scripts/tests/check-governance-hygiene-impact.test.py)、[`scripts/tests/check-governance-hygiene-reachability.test.py`](../../../scripts/tests/check-governance-hygiene-reachability.test.py) | 产品适用性：N/A；reason=开发改动范围控制与影响面评估方法；scope=工程开发与评审流程 |
| Trace refs: `O7-REQ-a805d965-b040-44ba-9af1-68ca3c96b2d8`；[含子模块工作区的有条件清理](source-of-truth.md#submodule-worktree-cleanup) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 在核验分支合入、递归子模块无未提交/未推送数据及 30 秒进程占用 census 收敛后，安全反初始化并清理已交付 worktree | 资源清理执行器契约单测：[`scripts/tests/resource-cleanup-executor.test.py`](../../../scripts/tests/resource-cleanup-executor.test.py) | 产品适用性：N/A；reason=本地开发工作树与子模块安全回收机制；scope=`scripts/resource-cleanup-executor.py` |
| Trace refs: `O7-REQ-1a003dc5-18f2-4cd3-adbb-d1b95316086e`；[Issue 五类与转换](issue-and-handoff.md#issue-lifecycle) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束开放 Issue 唯一 `type:*` 分类标签（`defect`/`document`/`code`/`test`/`decision`）及代码交付后转 `type:test` 的边界 | 三层报表工单标签审计单测：[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py) | 产品适用性：N/A；reason=GitHub Issue 分类与生命周期治理；scope=`.github/ISSUE_TEMPLATE/` 与开放工单标签审计 |
| Trace refs: `O7-REQ-59e8a26e-0c16-4a0b-b449-ce94601ebf2d`；[dot 与 Coding Agent Issue 交接](issue-and-handoff.md#coding-agent-issue-handoff) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束 `implementation:ready` / `active` / `blocked` / `paused` 状态流转与互斥不变量（禁止 `ready` 与 `active`/`blocked`/`paused` 同时存在） | 工单状态互斥校验单测：[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py) | 产品适用性：N/A；reason=多会话任务认领与队列状态同步；scope=GitHub Issue `implementation:*` 标签体系 |
| Trace refs: `O7-REQ-f1388c2b-6f64-4ebd-886e-0b741bfe176c`；[项目拆解与并行开发](parallel-decomposition.md#parallel-task-development) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束多会话独立 worktree 隔离、预计 PR 批次规划、30 代码文件规模建议提示与单一共享产物写入者 | 本地检查与 worktree 隔离单测：[`scripts/tests/ci-local-check.test.py`](../../../scripts/tests/ci-local-check.test.py)、[`scripts/tests/new-task-worktree.test.sh`](../../../scripts/tests/new-task-worktree.test.sh) | 产品适用性：N/A；reason=跨模块并行开发拆解与非阻断规模提示；scope=`workflow_advisory` 与任务拆分流程 |
| Trace refs: `O7-REQ-5ef8b941-eaa3-4975-a020-59b4d74fba89`；[ECS Preview 自动发布与更新](package-source-security.md#ecs-preview-automatic-deployment) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束可信 `main` 单一写者发布 OSS 不可变归档、主机严格 schema/SHA256 核验、维护锁串行切换与 60 秒真实世界推进验收后提交版本 | ECS 发布、兼容与自动更新单测：[`scripts/tests/ecs-preview-release.test.py`](../../../scripts/tests/ecs-preview-release.test.py)、[`scripts/tests/ecs-preview-compatibility.test.py`](../../../scripts/tests/ecs-preview-compatibility.test.py)、[`scripts/tests/ecs-preview-update.test.py`](../../../scripts/tests/ecs-preview-update.test.py) | 产品适用性：N/A；reason=内部技术预览单机部署流水线与主机更新器安全机制；scope=`ecs-packages.yml` 与 ECS preview updater |

## 3. 当前状态、目标状态与差距

| 组件 / 门禁 | 当前状态（基线 `68cd29b5`） | 目标状态 | 剩余差距与演进边界 |
| --- | --- | --- | --- |
| `scripts/check-pr-boundaries.sh` | 已默认开启 `CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"` 与 `TRACE_REFS_GATE_DEFAULT_MODE="blocking"`，全仓 71+ crate 均已映射至 `L0–L3` 切片环 | 持续覆盖新增拆包，并在工程平台 `O7-REQ-*` 就位后支撑所有跨层切片精确归属 | 每次物理新增 workspace crate 时须同 PR 登记环号映射（未映射包由三层报表 `--strict` 与边界门禁双重兜底检出） |
| `scripts/check-rust-hygiene.py` | 已支持 `--closed-issue-policy`（`error` / `warn` / `ignore`） 分层策略，当前 `main` 全仓 460+ 处 `// dark:` 与 220+ 处 `allow(dead_code)` 违规数为 `0` | PR 严守零关单新增/残留，主干 `push` 宽区间回扫零误锁 `range_base` | GitHub API 瞬态不可达时本地无 token 运行仅做纯离线语法与孤儿文件扫描，在线工单状态核验由带认证的 CI 或显式 `--check-github-issues` 执行 |
| `scripts/check-governance-hygiene-three-tier-report.py` | 已合入 `main`（`#10345`），支持 `text|json` 输出、离线 JSON 快照注入、`--strict` 校验及 `baseline` 自动单测发现 | 作为三层开发体系的单一权威健康探针，同时度量玩家产品模块与工程平台模块 | 当前状态卡扫描与二层孤儿覆盖检查仅针对 `doc/product/`（工程域仅统计声明总数与确定性唯一性错误）；对工程平台 PRD 状态卡及二层覆盖率的同等 `--strict` 校验属于后续待实现扩展 |

## 4. 边界、组件结构与设计条款

<a id="pr-boundary-and-ring-gate"></a>
### 4.1 PR 切片、环跨度与控制面锁门禁

1. **可见正文净化提取**：`extract_body_field` 状态机先完整剥离单行与跨行 `<!-- ... -->` HTML 注释块，再提取 `Slice-Type`、`Allowed-Crates`、`Merge-Hold` 与 `Trace-Refs`，防止模板内置示例注释被误识别或遮蔽真实字段。
2. **硬性暂停优先**：检测到 `Merge-Hold: active` 或 `do-not-merge` / `hold` / `implementation:paused` 标签时，在任何 `pr-boundary-override` 豁免判断之前直接返回失败，确保人工暂停令不可被标签绕过。
3. **切片矩阵与环跨度计算**：
   - 按 `git diff --numstat BASE...HEAD`（剔除 `Cargo.lock`、`package-lock.json` 与静态大型测试夹具）累计有效增删行，对照 `pr-boundary-limits.sh` 阈值表判定；
   - 将所有触碰的 workspace 成员映射至 `L0..L3` 整数环号：存在未映射包（`-1`）、越出 `Allowed-Crates`、总包数大于 `6` 或 `max_ring - min_ring > 2` 时立即阻断；
   - `[Slice: Docs]` 额外锁定纯文档路径白名单，物理禁止触碰 `crates/`、`tools/`、`scripts/`、`.github/workflows/` 与可执行代码；
   - 非 `[Slice: CI-Release]` 且无 `pr-boundary-override` 的常规切片禁止修改五类受保护 CI 控制面文件（如 `third_party/oasis7-ci/`、`ci/policy.toml`、工作流模板与门禁核心配置）。

<a id="rust-hygiene-and-closed-issue-policy"></a>
### 4.2 代码卫生扫描与关单策略分层

`scripts/check-rust-hygiene.py` 维护三项核心扫描：

1. **孤儿模块检测**：解析每个 crate 的 `lib.rs` / `main.rs` 及嵌套 `mod` / `#[path = "..."]` 声明树，检出磁盘上存在但未被任何编译入口挂载的 `src/**/*.rs` 死文件。
2. **过渡标记语法审计**：
   - `// dark: #<issue>` 必须关联正整数工单号；
   - 非测试路径中的 `#[allow(dead_code)]` / `#![allow(dead_code)]` 必须在同行或紧邻前置注释中携带 `#<issue>` 或 `// keep(dead_code): <非空结构性理由>`。
3. **事件感知的 `--closed-issue-policy` 状态机**：
   - `error`（默认及 `pull_request` 门禁）：查询到绑定 Issue 状态为 `CLOSED` 时计入阻断错误列表，退出码为 `1`，强制当前 PR 退役已上线过渡标记或改挂开放的下游承接单；
   - `warn`（`main` 分支 `push` 增量区间回扫）：当 `base..head` 包含历史已合入提交且对应 Issue 在合入后被正常关闭时，输出 `[WARN] closed issue #<id>` 而不使主干 push 门禁失败，避免锁死增量回扫锚点 `range_base`；无单号裸 `allow(dead_code)` 与孤儿文件在 `warn` 模式下仍保持硬阻断。

<a id="worktree-and-whitespace-hygiene"></a>
### 4.3 工作树禁入产物与空白字符卫生

`scripts/check-governance-hygiene.py` 在 `baseline` 阶段扫描受管树：
- 拒绝已退役的本地旧任务台账与 `.pm/` 新增运行态文件、未授权的本地代理会话缓存、运行期 `session.meta` 与裸日志文件；
- 校验受管源码与文档无尾随空白、无未解决 Git 冲突标记、无非法 BOM 或混合换行退化。

<a id="trace-gate-and-three-tier-report"></a>
### 4.4 跨层追踪与三层度量引擎

1. **唯一声明与引用图构建（`scripts/requirement-trace.py`）**：
   - 仅从 `git ls-tree`（及 `--worktree` 下已受管路径的工作区内容）读取 Markdown，严格匹配 RFC-4122 v4 格式 `O7-REQ-[0-9a-f]{8}-...`；
   - 忽略示例章节标题下的演示文本，将 `Trace ID:` 记为 `declaration`，将 `Trace refs:` / `Trace-Refs:` 及普通上下文提及记为 `reference`。
2. **三层全景聚合（`scripts/check-governance-hygiene-three-tier-report.py`）**：
   - **Layer 1 & Layer 2**：复用 `doc-core-content-check`、`system-design-traceability-check` 与 `requirement-trace` 解析结果，对 `doc/product/` 统计双状态卡分布（要求非根组合锁定的滞后 `未核实` 卡数为 `0`）与二层设计承接覆盖率（要求孤儿产品 ID 数为 `0`），并汇总全仓产品域与专业/工程域 `O7-REQ-*` 唯一声明计数及确定性语法/重复声明错误（注：工程域 PRD 自身的状态卡与二层覆盖检查尚未接入本聚合器的 `--strict` 判定，作为后续增量能力保留）；
   - **Layer 3**：对照 `Cargo.toml` workspace 成员与 `check-pr-boundaries.sh` 环映射表校验未映射 crate 数为 `0`，调用 `check-rust-hygiene` 统计合规 `// dark:` / `allow(dead_code)` 与违规数，并在提供 GitHub 数据源时校验开放 Issue 标签与业务 PR **可见正文（剥离 HTML 注释后）** 的 `Trace-Refs` 合规率。

<a id="workflow-lifecycle-and-security-contracts"></a>
### 4.5 工作流生命周期、清理与发布安全承接

- **沟通表达与影响面收敛**：`doc-governance-check.sh` 与 `check-pr-boundaries.sh` 分别承接文档链接/术语检查与 PR 英文标题、可见正文必填段核验；本地 `check-local.py --profile quick|affected` 提供变更影响面与 `workflow_advisory` 30 文件合批提示。
- **工单五类流转与安全回收**：GitHub Issue 模板与三层报表共同守护唯一 `type:*` 标签与 `implementation:*` 互斥不变量；任务合入后的含子模块 worktree 回收由 `scripts/resource-cleanup-executor.py` 在 30 秒进程占用 census 与递归干净核验通过后原子执行。
- **包源与预览自动部署隔离**：`scripts/package-source-plan.py`、`scripts/safe_git_archive.py` 与 ECS preview 发布/更新工具链严格区分可信 `main` 唯一写者与只读候选/主机消费者，所有归档解包与频道切换均执行固定预算、SHA256 与真实世界推进健康验收。

## 5. 接口与数据契约

| 接口入口 | 输入参数与环境 | 成功与阻断退出码契约 | 机器可读输出 |
| --- | --- | --- | --- |
| `scripts/check-pr-boundaries.sh` | `--base`、`--head`、`PR_TITLE`、`PR_BODY`、`PR_LABELS`、`--trace-refs-gate-mode` | `0` 合规或契约 Draft 短路；`1` 边界/环跨度/控制面锁/`Merge-Hold`/`Trace-Refs` 违规；`2` 参数错误 | 终端结构化 `[OK]` / `[WARN]` / `[ERROR]` 诊断行 |
| `scripts/check-rust-hygiene.py` | `--audit-dark-markers`、`--audit-allow-dead-code`、`--check-github-issues`、`--closed-issue-policy`（`error` / `warn` / `ignore`） | `0` 零违规（或 `warn` 模式下仅含已关单告警）；`1` 存在孤儿文件、无单号死码或 `error` 模式下的关单残留 | 按文件:行号排序的确定性违规与告警摘要 |
| `scripts/requirement-trace.py` | `check --head <oid> [--worktree]`、`query <id>`、`reverse --document <path>`、`--format`（`text` / `json`） | `0` 确定性声明无误；非 `0` 存在非法/重复/示例 ID 误用 | JSON 记录列表与问题分类诊断 |
| `scripts/check-governance-hygiene-three-tier-report.py` | `--format`（`text` / `json`）、`--github OWNER/REPO`、`--github-issues-json`、`--github-prs-json`、`--strict` | 默认只读报告返回 `0`；`--strict` 下任一核心检查 `passed=false` 返回 `1`；参数冲突返回 `2` | 含顶层 `schema_version`、`generated_at`、`head`、`ok`、`blocking_findings` 及 `layer1_product`、`layer2_design_and_trace`、`layer3_execution_and_code` 的版本化 JSON |

## 6. 验证设计与防自锁边界

- **自动单测发现**：`scripts/tests/check-governance-hygiene.test.py` 在 CI `baseline` 组中自动发现并串行执行全部 `check-governance-hygiene-*.test.py` 子套件（含 `gate`、`push-range`、`impact`、`reachability`、`whitespace`、`three-tier-report`），所有用例均在隔离临时目录或离线 JSON 夹具上运行，零外网依赖、总耗时秒级。
- **防元治理自锁**：治理脚本仅校验结构不变量（合法 UUID、开放工单绑定、架构环全映射、零孤儿文件），绝不硬编码冻结业务模块行数快照或特定 PR 编号清单。

## 7. 设计决策与长期风险

| 决策 | 选定方案与依据 | 风险与缓释措施 |
| --- | --- | --- |
| 按事件拆分关单标记阻断级别 | PR 用 `error` 拦截新增/触达债务，`main` push 用 `warn` 容忍先合入后关单的时间差 | 主干关单后遗留的存量标记不会阻断 push，需配合定期 `check-rust-hygiene --check-github-issues` 巡检或三层报表 `--check-github-hygiene-issues` 按环分批收口 |
| PR `Trace-Refs` 仅采信剥离 HTML 注释后的可见正文 | PR 模板自带注释示例行，若不剥离注释会导致未填写真实需求的业务 PR 误通过或触发示例 ID 报错 | 作者若把真实 `Trace-Refs` 误写在 `<!-- -->` 内会被阻断，错误提示明确指引填写至可见键值行 |
