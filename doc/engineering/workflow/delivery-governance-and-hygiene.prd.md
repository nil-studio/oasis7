# 交付治理、代码卫生与三层度量需求

- 文档 ID：`PRD-ENGINEERING-037`
- 状态：`active`
- 主责：`repository_health_engineer`；具体业务切片边界与暗发布工单生命周期由各模块负责人协同维护
- 上游：[engineering 主 PRD](../prd.md#PRD-ENGINEERING-037)
- 配对系统设计：[交付治理、代码卫生与三层度量系统设计](delivery-governance-and-hygiene.design.md)
- 关联流程权威：[开发流程规范](source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](pr-slicing-and-circuit-breaker.md)、[Issue 五类与交接](issue-and-handoff.md)、[项目拆解与并行开发](parallel-decomposition.md)
- 审读基线：`nil-studio/oasis7@eb16cbf940396b4b583c19cecd4f20f9ec692832`

## 1. 定位、目标与非目标

### 1.1 目标

在高并发多会话并行开发模式下，工程治理平台需要将开发流程规范转化为**秒级前置阻断、演进期无自锁、全链路可量化**的自动化护栏：
1. 在编码与 PR 入口约束单次变更的爆炸半径（切片类型、Crate 白名单、架构环跨度与业务需求关联）；
2. 对暗发布过渡代码（`// dark:` 与非测试 `#[allow(dead_code)]`）实施绑定开放工单的生命周期追踪，同时防止“先合入 PR、后关闭 Issue”锁死主干 `push` 历史区间回扫，并在纯代码 PR 物理删除仍被活跃文档链接引用的源码或测试文件时前置阻断；
3. 保持受管工作树零临时状态文件污染与统一空白字符卫生；
4. 提供一键式的三层开发体系全景统计、零源码注释派生的 `L2 -> L3` 代码反查、分轨 `已验证` 签收队列与离线 `git log` 基线陈旧度巡检 CLI，实时度量第一层需求、第二层系统设计与第三层代码/工单/PR 的端到端对齐度。

产品适用性：N/A；reason=本专题定义面向研发交付、代码卫生与仓库可观测性的工程治理产品能力，不涉及游戏内世界状态、经济系统或外部玩家交互；scope=`pr-boundary-gate`、`check-rust-hygiene`、工作树卫生门禁及三层开发体系全景报表工具。

### 1.2 非目标

- 不替代 `source-of-truth.md` 的通用协作授权原则，也不新增人工审批委员会或本地 `.pm` 任务台账。
- 不在 `.rs` / `.py` / `.sh` 源码或测试文件中引入 `Trace refs` 注释双写负担，也不对 `cargo test` 测试函数重命名/合并瘦身施加 `Chore` 硬阻断。
- 不在 PR 合并路径上引入强制刷新 `已验证` 基线 SHA 的阻断守卫（避免 Squash Merge 新提交 SHA 无法在合并前自引用的时序死锁与热点 PRD 并发冲突）。
- 不将机械行数上限或建议的 30 文件任务规模异化为逼迫开发者删减测试或切碎原子语义的教条，也不在主干历史区间回扫中因正常关单动作追溯惩罚已合入的历史提交。

## 2. 核心用户与高频场景

| 角色 | 高频使用场景 | 期望平台行为 |
| --- | --- | --- |
| 功能开发者 / Coding Agent | 开启跨层任务并创建前置契约 Draft PR、分片合入暗发布代码，或修改/删除受设计契约覆盖的源码文件 | 空提交契约 Draft 秒级校验元数据并免跑重型编译；本地预检单行提示被触碰代码关联的二层 `O7-REQ-*` 反查命令；纯代码 PR 若物理删除仍被活跃文档相对链接或引用链接指向的文件，在 `rust_baseline` / `baseline` 即刻阻断 |
| 主干值守与发布维护者 | PR 合入 `main` 后立即关闭对应跟踪 Issue，触发 `main` push 门禁回扫 | `push` 宽区间回扫对历史已合入的关单标记自动降级为 `WARN` 提示而不阻断主干流水线，消除 `range_base` 死锁 |
| 架构、QA 与治理负责人 | 定期盘点三层体系健康度、推进成熟状态卡双轨签收（`已实现待验证 -> 已验证`）及复核基线陈旧度 | 单条离线命令即可输出 `L2 -> L3` 派生映射覆盖率、`Tier-E / Tier-P1 / Tier-P2` 待签收候选分层与基于 `git log <baseline_sha>..HEAD` 的 `verified_stale_cards` 离线巡检清单 |

## 3. 稳定需求与验收条款

<a id="req-gov-slice-001"></a>
### REQ-GOV-SLICE-001：PR 切片边界、契约锁白名单与架构环爆炸半径门禁

Trace ID: O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a

每个非自动依赖机器人 PR 必须在标题（`[Slice: <Type>]`）与非空可见正文（`Slice-Type: <Type>`）中显式声明一致的合法切片类型（`Dark` / `Adapter` / `Cutover` / `Bugfix` / `Docs` / `Chore` / `CI-Release`）与 `Allowed-Crates`（`pr-boundary-override` 亦不得豁免英文标题及非空标题/正文 `Slice-Type` 合法性与一致性），禁止 `[Slice: Bugfix]` 使用 `feat:` / `feat(...):` / `feat!:` 特性标题借道跳过 `Trace-Refs`，要求携带自动关单指令的非中间业务切片（`Dark` / `Adapter` / `Cutover`）同单回写 `Trace-Refs` 权威声明文档或声明非自指 `Docs-Followup-Issue`，并受对应有效增删行上限、单 PR 最多 6 个 workspace 成员、PR 切片四环（`L0–L3`）最大跨度不超过 2（禁止 `L0` 直穿 `L3`）、只读控制面锁（对 `[Slice: Chore]` 净室拆包 `crate_to_ring_static()` 纯增量环登记与 `cargo-dev-architecture.json` 零例外新包隔离规则/单调 `forbidden` 禁止边收紧执行确定性双写同步免 override 放行）及 `Merge-Hold` 物理阻断保护；零文件改动的契约 Draft 在元数据与 `Trace-Refs` 校验通过后短路放行。

- 系统设计状态：已覆盖
- 系统设计依据：[PR 切片、环跨度与控制面锁门禁设计](delivery-governance-and-hygiene.design.md#pr-boundary-and-ring-gate)
- 实现状态：已验证
- 实现与验证依据：[`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)、[`scripts/governance/pr-boundary-limits.sh`](../../../scripts/governance/pr-boundary-limits.sh)、[`scripts/governance/ci_baseline/phase4_readiness.py`](../../../scripts/governance/ci_baseline/phase4_readiness.py)、[`.github/workflows/pr-boundary-gate.yml`](../../../.github/workflows/pr-boundary-gate.yml)、[`scripts/security/test_check_pr_boundaries_title_slice.py`](../../../scripts/security/test_check_pr_boundaries_title_slice.py)、[`scripts/tests/check-governance-hygiene-gate.test.py`](../../../scripts/tests/check-governance-hygiene-gate.test.py)
- 核对日期与基线：`2027-01-02`；基线 `nil-studio/oasis7@eb16cbf940396b4b583c19cecd4f20f9ec692832`。增量复核：`#11799` Wave P7 全部代码切片（`#11822`/`#11842`/`#11881`/`#11930`/`#11939`）均在单 PR `<= 6` 包与四环跨度 `<= 2` 门限内零 `pr-boundary-override` 合入（其中 `#11930` 与 `#11939` 分两步跨越 `policy_sha` `FIXED_TESTS` 红线并通过 Surface 4 双写同步豁免退役 `oasis7_protocol_tools -> oasis7_runtime` dev 依赖与 `feature_policy` 准入项），`#11718` 与 `#11826` 依次登记 `oasis7_chain_node_lifecycle`、`oasis7_chain_http_host` 至 105 个活跃包，承接 `#11641` Wave P6、`#11541` Wave P5、`#11472` 零消费者 feature 退役免豁免放行与 `#11363` 自动关单回写检查。原验收基线 `2026-12-28` / `345c8348ae`（含 `#10923`–`#11826` 105 个活跃包拆包环登记、`#10929` `oasis7_protected_bft_legacy` 与 `#11089` `oasis7_legacy_viewer_host` 物理退役，PR `#10949`/`#11132`/`#11382`/`#11437` 整体治理加固，以及 `#10996`/`#11361` 自动关单上层权威状态卡回写或非自指 `Docs-Followup-Issue` 门禁）；环境：Hosted Linux CI（`pr-boundary-gate.yml` `Slice, Scope-Lock & Architecture Ring Gate`）与本地边界安全测试套件回归；验收范围：全仓 105 个 workspace crate `L0–L3` 环映射闭合（`L0=35, L1=22, L2=24, L3=24; unmapped=0`）、非机器人 PR 标题/正文切片一致性（含 override 场景）、`Bugfix` `feat` 标题语义拦截、非中间关单业务切片（`Dark / Adapter / Cutover`）上层文档回填/防自指挂单校验、拆包/单调架构收紧双写免豁免、`Allowed-Crates`/行数阈值/五级控制面锁/`TRACE_REFS_GATE` 阻断、`Merge-Hold` 硬暂停优先及 0 文件契约 Draft 短路（见 `AC-GOV-SLICE-001`）
- 剩余范围：无（新增拆包按常规维护触发同 PR 登记环号映射）

<a id="ac-gov-slice-001"></a>
#### AC-GOV-SLICE-001：切片越界阻断与零改动契约短路验收

Trace refs: O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a；对应 [REQ-GOV-SLICE-001](#req-gov-slice-001)。

1. 修改超出 `Allowed-Crates`、`[Slice: Docs]` 触碰 `crates/` 或 `scripts/`、单 PR 触碰超过 6 个包或同时包含 `L0` 与 `L3` 包、或非锁有效行数超出对应切片阈值时，`scripts/check-pr-boundaries.sh` 在无 `pr-boundary-override` 标签下必须失败阻断。
2. 携带 `Merge-Hold: active` 或暂停标签、标题含中文（CJK）、或非空标题/正文缺失或不一致 `Slice-Type` 的非机器人 PR，即使拥有 `pr-boundary-override` 也必须被物理阻断；非 override 的 `[Slice: Bugfix]` 若使用 `feat:` / `feat(...):` / `feat!:` 标题必须失败阻断；携带自动关单指令的非中间业务切片（`Dark` / `Adapter` / `Cutover`）若未同单修改 `Trace-Refs` 权威声明文档且未声明非自指的 `Docs-Followup-Issue` 必须失败阻断。
3. `[Slice: Chore]` 仅对 `cargo-dev-architecture.json` 单调追加 `forbidden` 边或当次新拆包零例外隔离规则、以及仅在 `check-pr-boundaries.sh` `crate_to_ring_static()` 内纯增量登记新拆包环号时无需 `pr-boundary-override` 即可放行；`0` 文件变更的 Draft PR 仅校验元数据与已声明 `Trace-Refs`，不触发重型业务编译矩阵。

<a id="req-gov-hygiene-001"></a>
### REQ-GOV-HYGIENE-001：暗发布过渡标记工单绑定、纯代码删档反查与 PR/Push 分层阻断策略

Trace ID: O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2

首方 Rust 源码中不得存在悬空的 `src/*.rs` 孤儿模块文件；所有过渡态 `// dark: #<issue>` 与非测试 `#[allow(dead_code)]`（不含显式声明结构性原因的 `// keep(dead_code): <reason>`）必须绑定真实开放的 GitHub Issue；当纯代码变更物理删除仓库源码、工具或测试文件时，`check-rust-hygiene.py`（`--base .. --head`）与 `check-governance-hygiene.py` 必须反向扫描活跃文档中的反引号路径、相对 Markdown 链接与引用式链接，阻断导致活跃设计文档悬空的静默删档。工单状态检查须按事件分层执行：`pull_request` 阶段对关联已关闭 Issue 的标记执行严格阻断（`error`），而 `main` 分支 `push` 历史区间回扫对“合入时开放、回扫时已关闭”的工单降级为告警（`warn`），防止先合入后关单锁死主干 `range_base`。

- 系统设计状态：已覆盖
- 系统设计依据：[代码卫生扫描与关单策略分层设计](delivery-governance-and-hygiene.design.md#rust-hygiene-and-closed-issue-policy)
- 实现状态：已验证
- 实现与验证依据：[`scripts/check-rust-hygiene.py`](../../../scripts/check-rust-hygiene.py)、[`scripts/check-governance-hygiene-impact.py`](../../../scripts/check-governance-hygiene-impact.py)、[`scripts/tests/check-governance-hygiene.test.py`](../../../scripts/tests/check-governance-hygiene.test.py)、[`scripts/tests/check-governance-hygiene-push-range.test.py`](../../../scripts/tests/check-governance-hygiene-push-range.test.py)、[`scripts/tests/check-governance-hygiene-impact.test.py`](../../../scripts/tests/check-governance-hygiene-impact.test.py)
- 核对日期与基线：`2027-01-02`；基线 `nil-studio/oasis7@eb16cbf940396b4b583c19cecd4f20f9ec692832`。增量复核：`#11799` Wave P7（`#11822`/`#11842`/`#11881`/`#11930`/`#11939`）清零 `oasis7_runtime_host` 4 处无标签生产抑制，清理 `oasis7_viewer` 新解锁的 10 项死命名 ESM 导入与 10 项零外部消费 ESM 导出（`software_safe_src` 达零死绑定不动点），裁剪/下沉 8 项零引用依赖与 287 项零外部消费 Rust 重导出，并收紧 `check-rust-hygiene-tier-full-ledger.json` 单调棘轮上限（消除 16 个未标注额度冗余，累计净减 183 行冗余代码）；承接 `#11641` Wave P6、`#11541` Wave P5、`#11438` Wave P4、`#11477` `viewer_qa_conformance` 集成测试迁移、`#11151` Wave P3 `TEST_TIER_FULL_HEAVY_MODULE_RATCHET["oasis7_runtime_host"] == 0` 及 `#11000`/`#11092` 测试分层。原验收基线 `2026-12-24` / `68d2f503e0`（含 PR `#10266` 分层关单策略、PR `#10267`/`#10286`/`#10289`/`#10290` 全仓存量关单标记清零、PR `#10471` 纯代码删档反向 Markdown 链接阻断、PR `#10856` 全语料门禁接线单测及 PR `#10911` `check-rust-hygiene.py` P0/P1-B 退役标识分层防回流守卫复核）；环境：Hosted Linux CI（`baseline` / `rust_baseline`）与本地契约单测套件；验收范围：零孤儿 `src/*.rs`、零无单号死码、`pull_request` `error` 与 `push` `warn` 分层策略、P0/P1-B 退役旧标识防回流及纯代码删除活跃文档链接目标拦截（见 `AC-GOV-HYGIENE-001`）
- 剩余范围：无（周期性关单后的存量过渡标记按常规巡检清退）

<a id="ac-gov-hygiene-001"></a>
#### AC-GOV-HYGIENE-001：孤儿源码、无单号死码、纯代码删档反查与分层关单策略验收

Trace refs: O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2；对应 [REQ-GOV-HYGIENE-001](#req-gov-hygiene-001)。

1. 未挂载到模块树的 `src/*.rs`、无 `#<issue>` 且无 `keep(dead_code)` 说明的非测试 `#[allow(dead_code)]`，以及物理删除仍被活跃文档（反引号路径、相对链接或引用链接，非历史退役语境）指向的仓库文件时，在本地与 CI（`baseline` 及纯代码 `rust_baseline`）均返回非零。
2. `--closed-issue-policy error`（PR 默认）遇到已关闭 Issue 返回退出码 `1`；`--closed-issue-policy warn`（`main` push 回扫）输出 `[WARN]` 诊断并返回退出码 `0`，且不影响语法错误或未绑定单号违规的硬阻断。

<a id="req-gov-hygiene-002"></a>
### REQ-GOV-HYGIENE-002：工作树洁净度、禁入过程目录与空白字符门禁

Trace ID: O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a

版本库必须拦截本地过程与会话目录（如 `.pm/` 活跃台账、未授权 `.codex/` 私有状态、`session.meta`、未受控 `*.log` 及临时运行回执）入仓，并保持受管文本文件的尾随空白、文件尾换行与冲突标记清洁，确保跨平台 checkout 与增量 diff 确定性；在显式本地预检（`OASIS7_LOCAL_CHECK=1`）零违规通过且触碰受二层设计链接映射的代码/测试文件时，输出最多单行折叠的非阻断 `reverse --code` 反查提示。

- 系统设计状态：已覆盖
- 系统设计依据：[工作树禁入产物与空白字符卫生设计](delivery-governance-and-hygiene.design.md#worktree-and-whitespace-hygiene)
- 实现状态：已验证
- 实现与验证依据：[`scripts/check-governance-hygiene.py`](../../../scripts/check-governance-hygiene.py)、[`scripts/check-windows-paths.sh`](../../../scripts/check-windows-paths.sh)、[`scripts/tests/check-governance-hygiene-gate.test.py`](../../../scripts/tests/check-governance-hygiene-gate.test.py)、[`scripts/tests/check-governance-hygiene-whitespace.test.py`](../../../scripts/tests/check-governance-hygiene-whitespace.test.py)
- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@1d4ec695883a7d96207d470981c3196302350c27`（含 PR `#10471` 单行折叠本地 `reverse --code` 提示）；环境：Hosted Linux CI `baseline` 门禁与本地隔离 Git 树契约单测；验收范围：禁入过程目录/会话文件阻断、尾随空白与冲突标记检测、Windows 路径兼容检查及本地单行折叠契约提示（见 `AC-GOV-HYGIENE-002`）
- 剩余范围：无（新增工具临时输出目录按常规维护纳入 `.gitignore`）

<a id="ac-gov-hygiene-002"></a>
#### AC-GOV-HYGIENE-002：禁入路径与空白退化拦截验收

Trace refs: O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a；对应 [REQ-GOV-HYGIENE-002](#req-gov-hygiene-002)。

1. 向受管 Git 索引添加禁入过程文件或引入尾随空白/合并冲突标记时，`check-governance-hygiene` 与 `git diff --check` 必须在 baseline 预检阶段失败并给出精确路径。
2. `OASIS7_LOCAL_CHECK=1` 零违规且触碰二层映射代码时仅打印单行折叠 `reverse --code` 提示，云端 CI 默认模式保持静默零刷屏。

<a id="req-gov-trace-002"></a>
### REQ-GOV-TRACE-002：三层开发体系全景统计、分轨签收队列与离线基线陈旧度审计报表

Trace ID: O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac

仓库必须提供固化的三层开发体系一键统计与审计工具（支持人类可读终端摘要与机器可读 `--format json`），单次运行即可汇总：
1. **三层核心对齐度**：第一层 `doc/product/` 双状态卡分布与滞后未核实叶卡数、第二层系统设计覆盖率、产品域与工程/专业域孤儿 `O7-REQ-*` 数（`orphan_product_trace_ids` 与 `orphan_professional_trace_ids`）与**从二层设计链接零侵入派生的 `L2 -> L3` 代码/测试覆盖率**（同步复用 `check-doc-cargo-test-commands.py` 汇总非阻断的文档失效 `cargo test` 过滤词计数）、第三层 workspace crate 架构环映射完整度、代码 `// dark:` / `allow(dead_code)` 合规计数，以及可选的 GitHub 开放 Issue 标签合规性、业务 PR 可见正文 `Trace-Refs` 达标率与豁免自动依赖机器人的 PR 标题/正文切片一致性及 `Bugfix` 携带 `feat` 标题的非阻断可观测计数（`open_prs_missing_title_slice_tag`、`open_prs_missing_body_slice_type`、`open_prs_feat_on_bugfix_slice`、`open_prs_title_body_slice_mismatch`）；
2. **双轨三档 `已验证` 签收标准与候选队列（`--signoff-candidates`）**：遍历全仓 `doc/` 处于 `已实现待验证` 的需求卡并按确定性规则分层：
   - **工程平台轨（`Track E / Tier-E`，非 `doc/product/` 的工程/专业域 PRD）**：当承诺技术义务已 100% 落地且具备真实 Hosted CI 门禁与契约测试套件通过依据时，可按四要素（`核对日期 + 固定主干基线 SHA + 真实运行环境 + 入口与验收范围`）签收为 `已验证`；若 `剩余范围` 仍含未实现的扫描器特性、待切流兼容清理或 report-only 缺口，必须保持 `已实现待验证`；
   - **产品确定性/浏览器叶卡轨（`Track P1 / Tier-P1`，`doc/product/` 中不含主观试玩/多节点长稳前置约束的叶卡）**：仅在承诺功能、自动化/S6 真实浏览器回归及所属专题要求的观察记录全部闭环、无残余未核实范围时，方可按同一候选主干基线 SHA 四要素签收 `已验证`；
   - **主观体验与重型长稳轨（`Track P2 / Tier-P2`，涉及陌生访客/非项目成员访客问答观察、真人独立试玩复述、L4B 多节点真实网络长跑或经济平衡观察的产品叶卡，含联动同文档关联 `AC-*` 章节与 `AC` 细化验收表行命中人工问答观察的条目）**：报表显式标记 `requires_human_or_l4b_evidence=true`，在取得真实人类观察或 L4B 实机证据前**严禁仅凭自动化测试越权代签 `已验证`**；
3. **二级基线陈旧度巡检（`verified_stale_cards`）与近期合入业务 PR 状态卡分层对账（`recent_business_unlogged_cards` / `recent_business_in_progress_epic_cards`）**：对已签收为 `已验证` 的卡片，自动提取其固定 `baseline_sha` 并通过离线 `git log <baseline_sha>..HEAD -- <mapped_code_paths>` 检测基线之后是否存在映射代码/测试变更（含删除或重命名），按确定性规则将结果分级为 `high_signal`（核心生产脚本/源码逻辑变更，或仅映射单一测试产物卡片的自身变更）与 `low_signal_registry_or_test_only`（纯全局 JSON 注册表、`scripts/check-pr-boundaries.sh` 内仅限 `crate_to_ring_static()` 环映射分支的包名登记、`scripts/ci-tests.sh` 内仅限 `run_oasis7_workspace_support_crate_tests()` `-p <pkg> \` 包列表增删、以及核心实现未变动时的共享 `tests/` 变更）；在提供 `--github` 或离线 `--github-merged-prs-json` 时，按唯一权威声明文件对账近期合入 `main` 的业务切片 PR（`Dark` / `Adapter` / `Cutover`），将关联工单仍处于 `OPEN` 且携带 `type:code` / `implementation:active`（不含已转交验收的 `type:test`）的在途多波次业务 PR 归入 `recent_business_in_progress_epic_cards`（待代码收口关单时统一回写），仅对已关单、已转交 `type:test` 或无活跃代码工单承接的未回写叶级状态卡输出 `recent_business_unlogged_cards`，不在常规业务 PR 施加合并前 SHA 重置锁；在 `--strict` 模式下任一核心不变量退化必须返回非零退出码。

- 系统设计状态：已覆盖
- 系统设计依据：[跨层追踪与三层度量引擎设计](delivery-governance-and-hygiene.design.md#trace-gate-and-three-tier-report)
- 实现状态：已验证
- 实现与验证依据：[`scripts/check-governance-hygiene-three-tier-report.py`](../../../scripts/check-governance-hygiene-three-tier-report.py)、[`scripts/requirement-trace.py`](../../../scripts/requirement-trace.py)、[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py)
- 核对日期与基线：`2027-01-02`；基线 `nil-studio/oasis7@eb16cbf940396b4b583c19cecd4f20f9ec692832`。增量复核：`#11799` Wave P7 补齐开放工单 `#11591`（`type:defect`）与 `#11649`（`type:code`）分类标签使 `open_issues_missing_type_label = 0`，承接 `#11363` 关单回写检查；三层报表覆盖产品 280 项、工程/专业 109 项（全仓 `389/389` 项 `100%` 二层设计承接，孤儿为零）及 105 个活跃成员四环闭合。原验收基线 `2026-12-24` / `a7a7dc4ed4`（含 PR `#10345`/`#10456`/`#10549`/`#10555`/`#10587` 三层报表、零侵入 `reverse --code`、二级陈旧度降噪与二层孤儿阻断，PR `#10856` 离线 `three-tier-report --strict` 常驻接入 CI `baseline` 全语料严格门禁，以及 PR `#10949` 整体治理升级：`ci-tests.sh` 纯包表低信号降噪、在途活跃代码 Epic `recent_business_in_progress_epic_cards` 与需立即回写 `recent_business_unlogged_cards` 分层对账、以及开放 PR 缺失正文 `Slice-Type` / `Bugfix` `feat` 标题观测）；环境：Hosted Linux CI（`baseline` 文档与治理单测门禁）及本地 `check-governance-hygiene-three-tier-report.test.py`（10 项契约单测）回归；验收范围：全仓 `389/389` 项 `O7-REQ-*`（产品 `280` + 工程/专业 `109`）二层设计孤儿 `--strict` 硬阻断、三档签收候选队列、二级陈旧度信号分级、近期业务 PR 在途 Epic 分层对账及 PR 切片元数据一致性巡检（见 `AC-GOV-TRACE-002`）
- 剩余范围：无

<a id="ac-gov-trace-002"></a>
#### AC-GOV-TRACE-002：离线/在线三层报表、分轨签收队列与 `--strict` 门禁验收

Trace refs: O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac；对应 [REQ-GOV-TRACE-002](#req-gov-trace-002)。

1. 离线运行输出稳定的 `layer1_product`、`layer2_design_and_trace`（含 `orphan_product_trace_ids`、`orphan_professional_trace_ids`、`l2_to_l3_mapped_trace_ids_count` 与 `advisory_stale_doc_cargo_test_commands_count`）、`layer3_execution_and_code`、`verification_and_signoff`（含 `all_corpus_impl_status_counts`、`signoff_candidates` 与 `verified_stale_cards`）四段及顶层 `schema_version`、`head`、`ok`、`blocking_findings` 字段的 JSON，不发起隐式网络请求；任一产品域或工程/专业域 `O7-REQ-*` 缺失二层 `.design.md` 承接时在 `--strict` 下非零阻断。
2. 当某张 `已验证` 卡片自 `baseline_sha` 之后其关联代码/测试文件发生新增修改、重命名或删除时，离线报表在 `verified_stale_cards` 中准确列出该卡片、提交计数与二级信号（`high_signal` vs `low_signal_registry_or_test_only`），且不将 `verified_stale_cards`、`recent_business_unlogged_cards` / `recent_business_in_progress_epic_cards` 或 PR 标题/正文切片一致性巡检作为 `--strict` 的阻断条件。
3. 传入 `--github` 或离线 `--github-issues-json` / `--github-prs-json` 快照时，准确检出缺 `type:*` 标签、互斥 `implementation:*` 标签冲突、引用未声明 `O7-REQ-*` 以及仅在 HTML 注释中含有 `Trace-Refs` 而可见正文缺失的违规业务 PR，并在 `--strict` 下返回非零。

## 4. 设计覆盖与实现状态总表

| 需求条款 | Trace ID / 引用 | 系统设计状态 | 实现状态 | 关键入口与测试依据 |
| --- | --- | --- | --- | --- |
| [REQ-GOV-SLICE-001](#req-gov-slice-001) | `O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a` | 已覆盖 | 已验证 | `scripts/check-pr-boundaries.sh`、`pr-boundary-gate.yml` |
| [REQ-GOV-HYGIENE-001](#req-gov-hygiene-001) | `O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2` | 已覆盖 | 已验证 | `scripts/check-rust-hygiene.py`、`check-governance-hygiene-impact.py` |
| [REQ-GOV-HYGIENE-002](#req-gov-hygiene-002) | `O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a` | 已覆盖 | 已验证 | `scripts/check-governance-hygiene.py`、`check-governance-hygiene-whitespace.test.py` |
| [REQ-GOV-TRACE-001](../doc-governance/cross-layer-requirements-traceability.prd.md#req-gov-trace-001) | `O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6` | 已覆盖 | 已验证 | `scripts/requirement-trace.py`、`requirement-trace.test.py` |
| [REQ-GOV-TRACE-002](#req-gov-trace-002) | `O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac` | 已覆盖 | 已验证 | `scripts/check-governance-hygiene-three-tier-report.py` 及同名 `.test.py` |

## 5. 相邻权威与维护触发

- 通用协作流程、语言写作、最小完整改动与工作区清理语义仍由 [开发流程规范](source-of-truth.md) 唯一定义；切片阈值同步维护于 [切片分册](pr-slicing-and-circuit-breaker.md) 与 `scripts/governance/pr-boundary-limits.sh`。
- Issue 五类定义与 dot 交接状态机由 [Issue 五类与交接](issue-and-handoff.md) 定义；并行子任务拆分由 [项目拆解与并行开发](parallel-decomposition.md) 定义；包源与 ECS 自动发布安全边界由 [包源与归档安全](package-source-security.md) 定义。它们的自动化检查与系统设计验证映射统一收敛于配对的 [交付治理系统设计](delivery-governance-and-hygiene.design.md)。
- Epic / 末棒业务切片关单收口或周期性文档盘点时，运行 `python3 scripts/check-governance-hygiene-three-tier-report.py --github nil-studio/oasis7 --signoff-candidates` 复核 `verified_high_signal_stale_cards`、`recent_business_unlogged_cards`（代码已收口或已转交 `type:test` 但尚未增量回写的叶级状态卡；在途 `OPEN` `type:code` Epic 观察项见 `recent_business_in_progress_epic_cards`）及新闭环的 `Tier-E / Tier-P1` 待签收卡片，通过独立的 `[Slice: Docs]` PR 批量刷新已交付子范围、拆包后路径、基线 SHA 与验证状态。
