# 交付治理、代码卫生与三层度量系统设计

- 状态：`active`
- 主责：`repository_health_engineer`；包发布与部署安全契约与发布维护者协同审读
- 配对需求文档：[交付治理、代码卫生与三层度量需求](delivery-governance-and-hygiene.prd.md)（`PRD-ENGINEERING-037`）、[跨层要求追踪产品需求](../doc-governance/cross-layer-requirements-traceability.prd.md)（`PRD-ENGINEERING-038`）
- 上游流程规范：[开发流程规范](source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](pr-slicing-and-circuit-breaker.md)、[Issue 五类与交接](issue-and-handoff.md)、[项目拆解与并行开发](parallel-decomposition.md)、[包源与归档安全](package-source-security.md)
- 审读基线：`nil-studio/oasis7@a7a7dc4ed442d3fc0f1cf2cbcd0aa3609d451ccc`

## 1. 问题、目标与非目标

### 1.1 问题与设计目标

仓库的通用研发工作流规范（`doc/engineering/workflow/*.md`）与跨层追踪规范定义了切片交付、暗发布过渡代码管理、Issue 五类状态机、并行开发隔离、工作区回收与跨层 `O7-REQ-*` 追溯规则。若缺少统一的系统设计层将这些规则显式映射到门禁状态机、事件分层策略与低摩擦度量聚合器，极易出现三类工程故障：
1. **门禁时序自锁与热点冲突**：例如 PR 阶段与 `main` push 宽区间回扫共用同一严格工单状态检查会锁死 `range_base`；同理，若在 PR 阶段强行阻断触碰 `已验证` 卡片代码的业务切片并要求同步刷新主干基线 SHA，会因 Squash Merge 最终提交 SHA 在合并前尚不存在而陷入自引用死锁，并引发并行 PR 在同一 PRD 文件上的高频冲突；
2. **代码与文档双写税 vs. 纯代码删档盲区**：若强制在 `.rs/.py/.sh` 源码中手写 `// Trace refs:` 注释，会在拆包重构与测试瘦身中产生沉重双写税；反之，若纯代码 PR（仅触发 `rust_baseline`、跳过 `baseline` 文档检查）物理删除了仍被 `.design.md` 相对 Markdown 链接或引用链接指向的文件，则会造成二层设计契约静默悬空；
3. **验证签收标准一刀切**：将纯确定性工程工具链卡片与依赖陌生访客试玩/L4B 实机多节点观察的玩家产品卡片混用同一签收口径，要么导致全仓 `已验证` 长期停留在 `0` 张，要么诱发用单元/脚本测试越权代签主观体验的失真风险。

本设计建立从 **前置切片门禁 → 代码/删档反查与工作树卫生分层扫描 → 零源码侵入 `L2 -> L3` 派生反查、分轨签收与离线 `git log` 陈旧度度量 → 工作流与发布安全契约验证** 的完整技术架构。

### 1.2 非目标

- 不引入有状态的中心化外部治理后端；所有门禁与陈旧度巡检均基于确定性本地 Git 树历史、受控环境变量与可选的只读 GitHub API 快照运行。
- 不向 `.rs` / `.py` / `.sh` 源码或测试文件强制注入 `Trace refs` 注释，不在 `check-pr-boundaries.sh` 容器门禁中新增 Markdown AST 解析依赖，也不在 `Chore` 切片中硬阻断测试函数符号重命名或合并。
- 不改变 `required-gate` 与 `Slice, Scope-Lock & Architecture Ring Gate` 的外部 GitHub 分支保护检查名称，不放宽 `policy_sha` 控制面只读锁或 `third_party/` 只读红线。

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a`；[REQ-GOV-SLICE-001](delivery-governance-and-hygiene.prd.md#req-gov-slice-001) | [PR 切片、环跨度与控制面锁门禁](#pr-boundary-and-ring-gate) | 剥离 PR 正文 HTML 注释后解析 `Slice-Type`、`Allowed-Crates`、`Merge-Hold` 与 `Trace-Refs`，在 `pr-boundary-override` 放行前强制英文标题与非空标题/正文 `Slice-Type` 一致性，拦截 `[Slice: Bugfix]` 承载 `feat` 特性标题，校验携带自动关单指令的非中间业务切片（`Dark` / `Adapter` / `Cutover`）同单回写 `Trace-Refs` 权威需求文档或声明非自指 `Docs-Followup-Issue`，强制行数上限、最多 6 包、`L0–L3` 环跨度不超过 2 及控制面只读锁（放行 `[Slice: Chore]` 拆包环登记与单调 `forbidden` 边收紧双写同步），支持 0 文件契约 Draft 短路 | 切片与安全门禁回归单测：[`scripts/security/test_check_pr_boundaries_title_slice.py`](../../../scripts/security/test_check_pr_boundaries_title_slice.py)、[`scripts/tests/check-governance-hygiene-gate.test.py`](../../../scripts/tests/check-governance-hygiene-gate.test.py)、[`testing-manual.md`](../../../testing-manual.md#pr-slice-verification-mapping) | 产品适用性：N/A；reason=研发交付切片爆炸半径与元数据门禁设计；scope=`scripts/check-pr-boundaries.sh`、`scripts/governance/ci_baseline/phase4_readiness.py`、`scripts/governance/pr-boundary-limits.sh` 与 `pr-boundary-gate.yml` |
| Trace refs: `O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2`；[REQ-GOV-HYGIENE-001](delivery-governance-and-hygiene.prd.md#req-gov-hygiene-001) | [代码卫生扫描、删档反查与关单策略分层](#rust-hygiene-and-closed-issue-policy) | 检测未挂载 `src/*.rs` 孤儿文件，审计 `// dark: #<issue>` 与非测试 `#[allow(dead_code)]` 的开放工单绑定，在 `check-rust-hygiene.py` 与 `check-governance-hygiene-impact.py` 中阻断物理删除活跃文档（反引号、相对链接、引用链接）仍引用的仓库文件，并按 `error`（PR）/ `warn`（`main` push 回扫）分层处置已关闭 Issue | 门禁、删档反查与 push 区间分层单测：[`scripts/tests/check-governance-hygiene.test.py`](../../../scripts/tests/check-governance-hygiene.test.py)、[`scripts/tests/check-governance-hygiene-push-range.test.py`](../../../scripts/tests/check-governance-hygiene-push-range.test.py)、[`scripts/tests/check-governance-hygiene-impact.test.py`](../../../scripts/tests/check-governance-hygiene-impact.test.py) | 产品适用性：N/A；reason=Rust 源码卫生、删档反向链接保护与暗发布过渡标记生命周期治理；scope=`scripts/check-rust-hygiene.py`、`scripts/check-governance-hygiene-impact.py` 及 CI `baseline`/`rust_baseline` 接线 |
| Trace refs: `O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a`；[REQ-GOV-HYGIENE-002](delivery-governance-and-hygiene.prd.md#req-gov-hygiene-002) | [工作树禁入产物与空白字符卫生](#worktree-and-whitespace-hygiene) | 阻断 `.pm/`、`.codex/` 临时状态、`session.meta`、未受控 `*.log` 入仓，校验受管文件空白字符洁净度，并在本地预检零违规触碰映射代码时输出单行折叠 `reverse --code` 提示 | 工作树、空白字符与本地提示契约单测：[`scripts/tests/check-governance-hygiene-gate.test.py`](../../../scripts/tests/check-governance-hygiene-gate.test.py)、[`scripts/tests/check-governance-hygiene-whitespace.test.py`](../../../scripts/tests/check-governance-hygiene-whitespace.test.py) | 产品适用性：N/A；reason=Git 工作树清洁度、格式确定性与本地契约发现提示；scope=`scripts/check-governance-hygiene.py` |
| Trace refs: `O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6`；[REQ-GOV-TRACE-001](../doc-governance/cross-layer-requirements-traceability.prd.md#req-gov-trace-001) | [跨层追踪与三层度量引擎](#trace-gate-and-three-tier-report) | 确定性扫描受管 Git 树中的 `Trace ID:` 唯一声明与 `Trace refs:` / `Trace-Refs:` 引用，从二层 `.design.md` 链接零侵入派生 `code_endpoints` 并支持 `reverse --code <path-or-crate>`，联动 `check-pr-boundaries.sh` 阻断无合法已声明 `O7-REQ-*` 的业务切片 PR | 追踪解析、代码反查与门禁回归测试：[`scripts/tests/requirement-trace.test.py`](../../../scripts/tests/requirement-trace.test.py)、[`scripts/tests/system-design-traceability-check.test.py`](../../../scripts/tests/system-design-traceability-check.test.py) | 产品适用性：N/A；reason=跨层需求标识解析、零源码侵入代码反查与 PR 关联门禁；scope=`scripts/requirement-trace.py` 与 `scripts/check-pr-boundaries.sh` |
| Trace refs: `O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac`；[REQ-GOV-TRACE-002](delivery-governance-and-hygiene.prd.md#req-gov-trace-002) | [跨层追踪与三层度量引擎](#trace-gate-and-three-tier-report) | 聚合 `doc/product/` L1 双状态卡、L2 设计覆盖/孤儿 ID、`L2 -> L3` 派生代码映射覆盖率、联动同文档 `AC` 细化验收表的 `Tier-E / Tier-P1 / Tier-P2` 待签收队列、二级信号分级的离线 `verified_stale_cards` 陈旧度列表（含 `ci-tests.sh` 纯包表低信号降噪）、按活跃代码 Epic 分层的近期合入业务 PR 叶卡对账（`recent_business_unlogged_cards` 与 `recent_business_in_progress_epic_cards`），以及 L3 架构环映射、代码标记、Issue 标签、业务 PR 可见正文 `Trace-Refs` 与非机器人 PR 标题/正文切片及 `Bugfix` `feat` 标题巡检，输出 `text` 或 `json` 报表并提供 `--strict` 校验 | 三层全景报表与签收/陈旧度契约单测：[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py) | 产品适用性：N/A；reason=三层开发体系端到端可观测性、分轨签收与离线陈旧度审计工具；scope=`scripts/check-governance-hygiene-three-tier-report.py` |
| Trace refs: `O7-REQ-45815c91-fc25-43b0-b91b-e0ec221b6a20`；[语言与写作要求](source-of-truth.md#language-and-writing) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 统一规范正文单一事实源、PR 可见描述结构以及英文标题与提交信息格式校验 | 文档提示与治理检查单测：[`scripts/tests/doc-content-warnings.test.py`](../../../scripts/tests/doc-content-warnings.test.py)、[`scripts/tests/doc-governance-check.test.sh`](../../../scripts/tests/doc-governance-check.test.sh) | 产品适用性：N/A；reason=工程文档与 PR 记录表达规范；scope=全仓文档及 PR 元数据校验 |
| Trace refs: `O7-REQ-5e1d88ca-5a3b-41dd-ac2b-e8d4985fb412`；[最小完整改动](source-of-truth.md#minimal-complete-change) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束变更沿真实调用链与受影响范围收敛，通过影响面分析与按路径选测避免无关搭车修改 | 影响面与可达性单测：[`scripts/tests/check-governance-hygiene-impact.test.py`](../../../scripts/tests/check-governance-hygiene-impact.test.py)、[`scripts/tests/check-governance-hygiene-reachability.test.py`](../../../scripts/tests/check-governance-hygiene-reachability.test.py) | 产品适用性：N/A；reason=开发改动范围控制与影响面评估方法；scope=工程开发与评审流程 |
| Trace refs: `O7-REQ-a805d965-b040-44ba-9af1-68ca3c96b2d8`；[含子模块工作区的有条件清理](source-of-truth.md#submodule-worktree-cleanup) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 在核验分支合入、递归子模块无未提交/未推送数据及 30 秒进程占用 census 收敛后，安全反初始化并清理已交付 worktree | 资源清理执行器契约单测：[`scripts/tests/resource-cleanup-executor.test.py`](../../../scripts/tests/resource-cleanup-executor.test.py) | 产品适用性：N/A；reason=本地开发工作树与子模块安全回收机制；scope=`scripts/resource-cleanup-executor.py` |
| Trace refs: `O7-REQ-1a003dc5-18f2-4cd3-adbb-d1b95316086e`；[Issue 五类与转换](issue-and-handoff.md#issue-lifecycle) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束开放 Issue 唯一 `type:*` 分类标签（`defect`/`document`/`code`/`test`/`decision`）及代码交付后转 `type:test` 的边界 | 三层报表工单标签审计单测：[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py) | 产品适用性：N/A；reason=GitHub Issue 分类与生命周期治理；scope=`.github/ISSUE_TEMPLATE/` 与开放工单标签审计 |
| Trace refs: `O7-REQ-59e8a26e-0c16-4a0b-b449-ce94601ebf2d`；[dot 与 Coding Agent Issue 交接](issue-and-handoff.md#coding-agent-issue-handoff) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束 `implementation:ready` / `active` / `blocked` / `paused` 状态流转与互斥不变量（禁止 `ready` 与 `active`/`blocked`/`paused` 同时存在） | 工单状态互斥校验单测：[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py) | 产品适用性：N/A；reason=多会话任务认领与队列状态同步；scope=GitHub Issue `implementation:*` 标签体系 |
| Trace refs: `O7-REQ-f1388c2b-6f64-4ebd-886e-0b741bfe176c`；[项目拆解与并行开发](parallel-decomposition.md#parallel-task-development) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束多会话独立 worktree 隔离、预计 PR 批次规划、30 代码文件规模建议提示与单一共享产物写入者 | 本地检查与 worktree 隔离单测：[`scripts/tests/ci-local-check.test.py`](../../../scripts/tests/ci-local-check.test.py)、[`scripts/tests/new-task-worktree.test.sh`](../../../scripts/tests/new-task-worktree.test.sh) | 产品适用性：N/A；reason=跨模块并行开发拆解与非阻断规模提示；scope=`workflow_advisory` 与任务拆分流程 |
| Trace refs: `O7-REQ-5ef8b941-eaa3-4975-a020-59b4d74fba89`；[ECS Preview 自动发布与更新](package-source-security.md#ecs-preview-automatic-deployment) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束可信 `main` 单一写者发布 OSS 不可变归档、主机严格 schema/SHA256 核验、维护锁串行切换与 60 秒真实世界推进验收后提交版本 | ECS 发布、兼容与自动更新单测：[`scripts/tests/ecs-preview-release.test.py`](../../../scripts/tests/ecs-preview-release.test.py)、[`scripts/tests/ecs-preview-compatibility.test.py`](../../../scripts/tests/ecs-preview-compatibility.test.py)、[`scripts/tests/ecs-preview-update.test.py`](../../../scripts/tests/ecs-preview-update.test.py) | 产品适用性：N/A；reason=内部技术预览单机部署流水线与主机更新器安全机制；scope=`ecs-packages.yml` 与 ECS preview updater |
| Trace refs: `O7-REQ-7107f503-1527-4287-b502-177296c42f7e`；[ECS Preview 受控诊断日志下载](package-source-security.md#ecs-preview-diagnostic-log-download) | [工作流生命周期、清理与发布安全承接](#workflow-lifecycle-and-security-contracts) | 约束单机 Preview 启动参数 `--enable-log-download` 默认关闭（Fail-Closed）、`OASIS7_LOG_DOWNLOAD_TOKEN_SHA256` 常量时间 Bearer 鉴权与子进程环境剥离、边缘与进程内四层防滥用限流/独立并发舱壁，以及六类固定白名单日志源的有界采集、流式脱敏与内存 USTAR+gzip 导出（目标合同，运行时接线见 `#11004`） | Launcher 环境/HTTP 安全单测与单机操作手册核验：[`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/environment_contract_tests.rs`](../../../crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/environment_contract_tests.rs)、[`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/identity_request_security_tests.rs`](../../../crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/identity_request_security_tests.rs)、[`doc/testing/manual/single-ecs-preview-auto-update.manual.md`](../../testing/manual/single-ecs-preview-auto-update.manual.md#ecs-preview-log-download-manual)（生产入口：[`oasis7_game_launcher.rs`](../../../crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher.rs)、[`cli.rs`](../../../crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/cli.rs)、[`static_http.rs`](../../../crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/static_http.rs)、[`session_command.rs`](../../../crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/session_command.rs)） | 产品适用性：N/A；reason=单机 ECS Preview 宿主机受控运维故障排查诊断面；scope=`oasis7_launcher_backend` 与单机 Preview Nginx/systemd 运维配置 |

## 3. 当前状态、目标状态与差距

| 组件 / 门禁 | 当前状态（基线 `a7a7dc4ed442`） | 目标状态 | 剩余差距与演进边界 |
| --- | --- | --- | --- |
| `scripts/check-pr-boundaries.sh` | 已开启 `CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"` 与 `TRACE_REFS_GATE_DEFAULT_MODE="blocking"`，并随 `#10949` 落地拆包环映射/单调 `forbidden` 边收紧免 `pr-boundary-override` 双写校验、`pr-boundary-override` 元数据不豁免、`[Slice: Bugfix]` `feat` 标题拦截及携带自动关单指令的非中间业务切片（`Dark` / `Adapter` / `Cutover`）上层状态卡回填/非自指 `Docs-Followup-Issue` 校验（`#10996` / `#11361`）；全仓 102 个活跃 workspace 成员（含 `#10905` `oasis7_world_incremental_runtime`、`#10939` `oasis7_world_state_effects`、`#10940` `oasis7_node_types`、`#11085` `oasis7_runtime_paged_domain_steps`、`#11118` `oasis7_chain_live_services`、`#11165` `oasis7_world_state_owned_graph`、`#11193` `oasis7_world_incremental_domains`、`#11217` `oasis7_provider_decision`、`#11265` `oasis7_world_gameplay_projection`、`#11385` `oasis7_game_client_formal_verifier`、`#11405` `oasis7_task_read_api`、`#11495` `oasis7_game_client_identity`、`#11524` `oasis7_game_client_sdk`、`#11547` `oasis7_game_client_dev_test`、`#11560` `oasis7_test_support` 新增及 `#10929` `oasis7_protected_bft_legacy`、`#11089` `oasis7_legacy_viewer_host` 物理退役）100% 映射至 `L0–L3` 切片环（`L0=35, L1=22, L2=21, L3=24; unmapped=0`） | 持续覆盖新增拆包，支撑玩家产品域与工程平台域跨层切片精确归属 | 每次物理新增 workspace crate 时同 PR 在 `crate_to_ring_static()` 纯增量登记环号映射即免 override 自动放行（未映射包由三层报表 `--strict` 与边界门禁双重兜底检出） |
| `scripts/check-rust-hygiene.py` & `check-governance-hygiene-impact.py` | 已支持 `--closed-issue-policy`（`error` / `warn`）分层策略与纯代码 PR 删除活跃文档（反引号、相对链接、引用链接）目标文件的双向阻断（`#10471`），全仓源码卫生违规数为 `0`；`doc-governance-check.sh --full-corpus` 已串联全仓 `check-doc-cargo-test-commands.py --full-corpus --strict` | PR 严守零关单新增/残留、零悬空删档与文档 `cargo test` 过滤词零失配，主干 `push` 宽区间回扫零误锁 `range_base` | 纯 Rust `Chore` 切片在未触发文档 `baseline` 时不额外施加编译前符号门禁；触及文档门禁或合并主干 `baseline` 时由 `--full-corpus --strict` 兜底阻断失效过滤词 |
| `scripts/requirement-trace.py` & `check-governance-hygiene-three-tier-report.py` | 已支持全仓 `387/387` 项形式化需求追溯 ID（产品域 `280` + 工程/专业域 `107`）二层设计孤儿 `--strict` 硬阻断并随 `doc-governance-check.sh --full-corpus` 默认接入 CI `baseline` 全量严格阻断（`#10856`）、零源码侵入 `reverse --code`（高置信度 `L2 -> L3` 覆盖 `258/387 = 66.67%`）、状态卡 `--signoff-candidates` 三档分层（已验证 `34` 张）、含 `ci-tests.sh` 纯包表降噪的二级 `verified_stale_cards` 巡检及按活跃代码 Epic 分层的业务 PR 叶卡对账（`#10949`） | 作为三层开发体系在 CI `baseline` 常驻执行的单一权威健康探针，驱动成熟卡片有序签收并周期性识别基线后代码漂移 | 非机器人 PR 标题/正文切片一致性（含 override 场景）与 `Bugfix` `feat` 标题拦截已于 `check-pr-boundaries.sh` 硬阻断（`#10882` / `#10949`）；三层报表中的 `verified_stale_cards`、`recent_business_unlogged_cards` / `recent_business_in_progress_epic_cards` 及切片统计保持非阻断观测，供 Epic 收口或周期性文档切片对账刷新 |

## 4. 边界、组件结构与设计条款

<a id="pr-boundary-and-ring-gate"></a>
### 4.1 PR 切片、环跨度与控制面锁门禁

1. **可见正文净化提取、非机器人标题/正文双向切片一致性与 Override 元数据不豁免**：`extract_body_field` 状态机先完整剥离单行与跨行 `<!-- ... -->` HTML 注释块，再提取 `Slice-Type`、`Allowed-Crates`、`Merge-Hold` 与 `Trace-Refs`；在 `pr-boundary-override` 生效之前，门禁先强制核验英文 PR 标题以及非自动依赖机器人（`dependabot`/`renovate`）PR 标题 `[Slice: <Type>]` 与非空可见正文 `Slice-Type: <Type>` 的存在性、合法性与完全一致性（`#10876` / `#10949`），杜绝通过 `pr-boundary-override` 跳过切片分类审计。
2. **硬性暂停优先与 `[Slice: Bugfix]` 特性标题拦截**：检测到 `Merge-Hold: active` 或 `do-not-merge` / `hold` / `implementation:paused` 标签时，在任何 `pr-boundary-override` 豁免判断之前直接返回失败；对非 override 的 `[Slice: Bugfix]` PR，若剥离前导 `[Slice: ...]` 后标题以 `feat:` / `feat(...):` / `feat!:` 开头，立即以语义失配阻断并引导改走 `Dark` / `Adapter` / `Cutover` + `Trace-Refs`（`#10949`）。
3. **切片矩阵、环跨度计算与净室拆包/单调架构收紧免 Override 双写同步**：
   - 按 `git diff --numstat BASE...HEAD`（剔除 `Cargo.lock`、`package-lock.json` 与静态大型测试夹具）累计有效增删行，对照 `pr-boundary-limits.sh` 阈值表判定；
   - 将所有触碰的 workspace 成员映射至 `L0..L3` 整数环号：存在未映射包（`-1`）、越出 `Allowed-Crates`、总包数大于 `6` 或 `max_ring - min_ring > 2` 时立即阻断；
   - `[Slice: Docs]` 额外锁定纯文档路径白名单，物理禁止触碰 `crates/`、`tools/`、`scripts/`、`.github/workflows/` 与可执行代码；
   - 非中间业务切片（`[Slice: Dark]` / `[Slice: Adapter]` / `[Slice: Cutover]`）若在剥离 HTML 注释、围栏代码块与行内反引号后的可见正文携带针对本仓工单的 `Closes / Fixes / Resolves` 自动关单指令，必须同单修改所声明每个 `Trace-Refs` 对应的至少一份权威 `Trace ID:` 声明文档（`doc/**/*.md`），或显式声明不指向当前被关闭工单的 `- Docs-Followup-Issue: #<doc-issue>`（`#10996` / `#11361`）；
   - 非 `[Slice: CI-Release]` 且无 `pr-boundary-override` 的常规切片禁止修改五类受保护 CI 控制面文件（如 `third_party/oasis7-ci/`、`ci/policy.toml`、工作流模板与门禁核心配置），但 `is_surface4_dual_write_sync_only_change`（在 `check-pr-boundaries.sh` 与 `phase4_readiness.py` 保持双端同构）对 `[Slice: Chore]` 定向放行四类净室单调同步改动：`scripts/ci-required-scope.json` 新拆包路径登记、`scripts/cargo-dev-architecture.json` 既有规则单调追加 `forbidden` 禁止边或为当次新拆包追加 `exceptions == []` 的零例外隔离规则、`scripts/ci-tests.sh` `run_oasis7_workspace_support_crate_tests()` 纯 `-p <new_pkg> \` 追加，以及 `scripts/check-pr-boundaries.sh` 仅在 `crate_to_ring_static()` 内纯增量登记新拆包环号（函数外字节 100% 等价）（`#10949`）。

<a id="rust-hygiene-and-closed-issue-policy"></a>
### 4.2 代码卫生扫描、删档反查与关单策略分层

`scripts/check-rust-hygiene.py` 与 `scripts/check-governance-hygiene-impact.py` 协同维护四项核心扫描：

1. **孤儿模块检测**：解析每个 crate 的 `lib.rs` / `main.rs` 及嵌套 `mod` / `#[path = "..."]` 声明树，检出磁盘上存在但未被任何编译入口挂载的 `src/**/*.rs` 死文件。
2. **过渡标记语法审计**：
   - `// dark: #<issue>` 必须关联正整数工单号；
   - 非测试路径中的 `#[allow(dead_code)]` / `#![allow(dead_code)]` 必须在同行或紧邻前置注释中携带 `#<issue>` 或 `// keep(dead_code): <非空结构性理由>`。
3. **纯代码删档反向链接阻断（`check_deleted_doc_references`）**：
   - 当 `base..head` 物理删除 `crates/*`、`tools/*`、`scripts/*` 或 `.github/workflows/*.yml` 文件时，`check-governance-hygiene-impact.py` 遍历活跃文档（自动跳过 `archive/`、`evidence/`、`doc/devlog/`、HTML 注释、围栏代码块、行内代码包裹的链接语法示例以及带有 `已退役`/`已移除`/`retired` 前后缀的历史说明），同时检查显式反引号路径、相对 Markdown 链接 `[label](../../../crates/...)`（含 `#Lxx` 锚点与可选 title）以及引用式链接 `[label][ref]`；
   - `check-rust-hygiene.py` 在 `--base` 与 `--head` 模式下直接调用 `check_deleted_doc_references`，堵住“纯 Rust 代码 PR 仅运行 `rust_baseline`、未触发 `baseline` 文档门禁从而静默删掉二层设计锚定文件”的触发死角。
4. **事件感知的 `--closed-issue-policy` 状态机**：
   - `error`（默认及 `pull_request` 门禁）：查询到绑定 Issue 状态为 `CLOSED` 时计入阻断错误列表，退出码为 `1`，强制当前 PR 退役已上线过渡标记或改挂开放的下游承接单；
   - `warn`（`main` 分支 `push` 增量区间回扫）：当 `base..head` 包含历史已合入提交且对应 Issue 在合入后被正常关闭时，输出 `[WARN] closed issue #<id>` 而不使主干 push 门禁失败，避免锁死增量回扫锚点 `range_base`；无单号裸 `allow(dead_code)`、孤儿文件与悬空删档在任何模式下仍保持硬阻断。

<a id="worktree-and-whitespace-hygiene"></a>
### 4.3 工作树禁入产物与空白字符卫生

`scripts/check-governance-hygiene.py` 在 `baseline` 与本地预检阶段扫描受管树：
- 拒绝已退役的本地旧任务台账与 `.pm/` 新增运行态文件、未授权的本地代理会话缓存、运行期 `session.meta` 与裸日志文件；
- 校验受管源码与文档无尾随空白、无未解决 Git 冲突标记、无非法 BOM 或混合换行退化；
- 当 `OASIS7_LOCAL_CHECK=1` 且零阻断违规时，调用 `summarize_local_contract_touch_hint` 对变更中命中二层 `row_or_section` 派生代码端点的文件输出最多 1 行折叠提示（给出 `python3 scripts/requirement-trace.py reverse --code <sample_path>` 反查入口），CI 默认模式不输出该提示以保持日志精简。

<a id="trace-gate-and-three-tier-report"></a>
### 4.4 跨层追踪、零侵入代码反查与三层度量引擎

1. **唯一声明、引用图与零侵入 `code_endpoints` 派生（`scripts/requirement-trace.py`）**：
   - 仅从 `git ls-tree`（及 `--worktree` 下基于 `lstat()` 防符号链接逃逸的工作区受管文件）读取 Markdown，严格匹配 RFC-4122 v4 格式 `O7-REQ-[0-9a-f]{8}-...`；
   - 从 `doc/` 活跃设计文档的承接表格行与章节（`row_or_section` 高置信度作用域，支持同文档 `#local-anchor` 转发及上游 PRD 父需求向 `#ac-*` 子锚点继承唯一声明 `Trace ID`）以及仅含单个 `O7-REQ-*` 的文档级上下文（`doc_level` 软作用域），自动提取指向 `crates/`、`tools/`、`scripts/` 的真实仓库代码与测试路径，提供 `reverse --code <path-or-crate> [--include-doc-scoped]` 与 `query <O7-REQ-*>` `code_endpoints`，无需在业务源码中维护任何 `Trace refs` 注释。
2. **三层全景聚合、分轨签收与离线陈旧度巡检（`scripts/check-governance-hygiene-three-tier-report.py`）**：
   - **Layer 1 & Layer 2**：统计 `doc/product/` 双状态卡分布、全域二层设计承接覆盖率（在 `--strict` 下要求产品域 `orphan_product_trace_ids` 与工程/专业域 `orphan_professional_trace_ids` 均须为 `0`，即所有非产品域声明须直接位于二层 `.design.md` 规范或在二层 `.design.md` 具备正式 `reference` 记录）、全仓 `O7-REQ-*` 唯一声明计数（`387` 项）、高置信度 `L2 -> L3` 派生映射覆盖率（`l2_to_l3_mapped_trace_ids_count`）以及 `check-doc-cargo-test-commands` 过滤词失效计数（在 `doc-governance-check.sh --full-corpus` 中以 `--full-corpus --strict` 硬阻断）；
   - **Layer 3**：对照 `Cargo.toml` workspace 成员与 `check-pr-boundaries.sh` 环映射表校验未映射 crate 数为 `0`，调用 `check-rust-hygiene` 统计合规 `// dark:` / `allow(dead_code)` 与违规数，并在提供 GitHub 数据源时校验开放 Issue 标签、业务 PR **可见正文（剥离 HTML 注释后）** 的 `Trace-Refs` 合规率，以及豁免 `dependabot`/`renovate` 自动依赖更新后的 PR 标题/正文切片缺失、不一致与 `Bugfix` 携带 `feat` 标题可观测计数（`open_prs_missing_title_slice_tag`、`open_prs_missing_body_slice_type`、`open_prs_feat_on_bugfix_slice`、`open_prs_title_body_slice_mismatch`）；
   - **双轨三档签收队列（`--signoff-candidates`）、二级离线陈旧度巡检（`verified_stale_cards`）与近期合入业务 PR 叶卡对账（`recent_business_unlogged_cards`）**：
     - 扫描全仓活跃 PRD 状态卡：将 `已实现待验证` 卡片按路径、卡片上下文及同文档关联 `AC-*` 章节与 `AC` 细化验收表行（通过显式表格状态机隔离非 `AC` 普通业务表）确定性归入 `Tier-E`（工程平台轨，依托 CI 与契约测试四要素签收）、`Tier-P1`（确定性/S6 浏览器产品叶卡轨，须零未核实残余范围方可按固定 SHA 签收）与 `Tier-P2`（含陌生访客/非项目成员访客问答/真人试玩/L4B 多节点/经济观察的产品叶卡轨，强制标注 `requires_human_or_l4b_evidence=true` 防自动化代签）；
     - 对所有 `实现状态：已验证` 卡片提取 `核对日期与基线` 中的历史提交 SHA，结合卡片自身与 `code_endpoints` 的映射路径（含基线历史树路径还原），离线检测 `<baseline_oid>..HEAD` 的变更并按确定性规则分级：仅触碰全局 JSON 注册清单、`scripts/check-pr-boundaries.sh` 内经函数体剥离等价性校验确认仅修改 `crate_to_ring_static()` 合法包名分支、`scripts/ci-tests.sh` 内经函数体前后缀等价性校验确认仅增删 `run_oasis7_workspace_support_crate_tests()` 的 `-p <pkg> \` 包列表行、或在存在核心生产目标且核心生产目标未改动时仅触碰共享 `tests/` 文件的卡片归入 `low_signal_registry_or_test_only`，其余核心实现变更或基线缺失归入 `high_signal`；
     - 在 `--github`（单页拉取最近 50 单合入 `main` 的 PR）或 `--github-merged-prs-json` 下，按唯一权威声明文件定位近期业务切片 PR（`Dark`/`Adapter`/`Cutover`）引用但卡片未写精确 PR/合入 SHA 词边界引用、基线 SHA 未前进至合入提交之后且卡片自身行未同步修改的叶级状态卡（自动排除根组合聚合卡），结合开放工单集合将关联工单仍处于 `OPEN` 且携带 `type:code` 或 `implementation:active`（不含 `type:test`）的在途多波次业务改动归入 `recent_business_in_progress_epic_cards`，其余已关单、已转交 `type:test` 或无活跃代码工单的卡片输出至 `recent_business_unlogged_cards` 供收尾 `[Slice: Docs]` PR 对账回写。

<a id="workflow-lifecycle-and-security-contracts"></a>
### 4.5 工作流生命周期、清理与发布安全承接

- **沟通表达与影响面收敛**：`doc-governance-check.sh` 与 `check-pr-boundaries.sh` 分别承接文档链接/术语/状态卡四要素检查与 PR 英文标题、可见正文必填段核验；本地 `check-local.py --profile quick|affected` 提供变更影响面、单行折叠契约反查提示与 `workflow_advisory` 30 文件合批提示。
- **工单五类流转与安全回收**：GitHub Issue 模板与三层报表共同守护唯一 `type:*` 标签与 `implementation:*` 互斥不变量；任务合入后的含子模块 worktree 回收由 `scripts/resource-cleanup-executor.py` 在 30 秒进程占用 census 与递归干净核验通过后原子执行。
- **包源与预览自动部署隔离**：`scripts/package-source-plan.py`、`scripts/safe_git_archive.py` 与 ECS preview 发布/更新工具链严格区分可信 `main` 唯一写者与只读候选/主机消费者，所有归档解包与频道切换均执行固定预算、SHA256 与真实世界推进健康验收。

## 5. 接口与数据契约

| 接口入口 | 输入参数与环境 | 成功与阻断退出码契约 | 机器可读输出 |
| --- | --- | --- | --- |
| `scripts/check-pr-boundaries.sh` | `--base`、`--head`、`PR_TITLE`、`PR_BODY`、`PR_LABELS`、`--trace-refs-gate-mode` | `0` 合规或契约 Draft 短路；`1` 边界/环跨度/控制面锁/`Merge-Hold`/`Trace-Refs` 违规；`2` 参数错误 | 终端结构化 `[OK]` / `[WARN]` / `[ERROR]` 诊断行 |
| `scripts/check-rust-hygiene.py` | `--base`、`--head`、`--audit-dark-markers`、`--audit-allow-dead-code`、`--check-github-issues`、`--closed-issue-policy`（`error` / `warn` / `ignore`） | `0` 零违规（或 `warn` 模式下仅含已关单告警）；`1` 存在孤儿文件、无单号死码、纯代码删除活跃文档链接目标或 `error` 模式下的关单残留 | 按文件:行号排序的确定性违规与告警摘要 |
| `scripts/requirement-trace.py` | `check [--head <oid> \| --worktree]`、`query <id>`、`reverse --document <path>`、`reverse --code <path-or-crate> [--include-doc-scoped]`、`--format`（`text` / `json`） | `0` 确定性声明无误；非 `0` 存在非法/重复/示例 ID 误用 | 含 `code_endpoints`（`row_or_section` / `doc_level`）的 JSON 记录列表与诊断 |
| `scripts/check-governance-hygiene-three-tier-report.py` | `--format`（`text` / `json`）、`--signoff-candidates`、`--github OWNER/REPO`、`--github-issues-json`、`--github-prs-json`、`--github-merged-prs-json`、`--strict` | 默认只读报告返回 `0`；`--strict` 下任一核心检查 `passed=false` 返回 `1`（`verified_stale_cards`、`recent_business_unlogged_cards` 与标题切片前缀统计保持非阻断提示）；参数冲突返回 `2` | 含 `layer1_product`、`layer2_design_and_trace`、`layer3_execution_and_code`、`verification_and_signoff`（含二级 `staleness_signal` 与未回写业务叶卡列表）的版本化 JSON |

## 6. 验证设计与防自锁边界

- **自动单测发现**：`scripts/tests/check-governance-hygiene.test.py` 在 CI `baseline` 组中自动发现并串行执行全部 `check-governance-hygiene-*.test.py` 子套件（含 `gate`、`push-range`、`impact`、`reachability`、`whitespace`、`three-tier-report`），配合 `requirement-trace.test.py` 均在隔离临时目录或离线 JSON 夹具上运行，零外网依赖、总耗时秒级。
- **防元治理自锁**：治理脚本仅校验结构不变量（合法 UUID、开放工单绑定、架构环全映射、零孤儿文件、活跃文档链接目标真实存在），绝不硬编码冻结业务模块行数快照、测试函数名称清单或要求合并前预知 Squash Merge SHA。

## 7. 设计决策与长期风险

| 决策 | 选定方案与依据 | 风险与缓释措施 |
| --- | --- | --- |
| 按事件拆分关单标记阻断级别 | PR 用 `error` 拦截新增/触达债务，`main` push 用 `warn` 容忍先合入后关单的时间差 | 主干关单后遗留的存量标记不会阻断 push，配合定期 `check-rust-hygiene --check-github-issues` 巡检按环分批收口 |
| PR `Trace-Refs` 仅采信剥离 HTML 注释后的可见正文 | PR 模板自带注释示例行，若不剥离注释会导致未填写真实需求的业务 PR 误通过或触发示例 ID 报错 | 作者若把真实 `Trace-Refs` 误写在 `<!-- -->` 内会被阻断，错误提示明确指引填写至可见键值行 |
| 从二层 `.design.md` 链接零侵入派生 `L2 -> L3` 索引而非强制源码 `Trace refs` 注释 | 避免在高频拆包与测试瘦身中维护数千处 `.rs/.py/.sh` 注释双写税，同时在 `check-rust-hygiene.py` 补齐纯代码删档反向链接校验守护锚点有效性 | 对仅在二层做 crate 级目录链接的条款定位粒度为包级；随着模块设计细化至具体源码/测试文件链接，反查精度自动提升 |
| 采用离线 `git log <baseline_sha>..HEAD` 陈旧度巡检而非 PR 时强制重置 `已验证` 状态 | 彻底规避 Squash Merge 新 SHA 无法在 PR 内自引用的死锁及多人并发修改热点 PRD 的合并冲突 | 基线后代码演进不会在业务 PR 当场降级卡片，由三层报表 `verified_stale_cards` 持续显式暴露并在阶段性 `[Slice: Docs]` 巡检中批量复核刷新 |
