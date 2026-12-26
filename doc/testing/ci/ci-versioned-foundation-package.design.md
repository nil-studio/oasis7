# 版本化 CI 独立基础包（`oasis7-ci`）与五层防回退系统设计

- 状态：proposed target architecture（由 [#8835](https://github.com/nil-studio/oasis7/issues/8835) 跟踪分阶段落地，严格执行**“实现与启用物理分离、未验证通过严禁启用”**原则；各拆分能力在完成离线双语料回灌与 Hosted 旁路实证并经独立切流切片显式启用前一律保持默认关闭/未接线，现行运行合同仍以 [CI 分级执行设计](ci-tiered-execution.design.md)、[PR 快速反馈与周期完整回归设计](ci-pr-fast-and-periodic-full-design.md)、[CI 控制面通用引擎与业务策略解耦](ci-engine-and-policy-decoupling.design.md) 与 [CI 瘦身治理规范](ci-slimming-and-retirement-governance.md) 为唯一生效权威）
- 专业 owner：`repository_health_engineer`；涉及 `policy_sha` 受信隔离、发版准入、容器权限、架构边界矩阵或分支保护调整时须经独立审读
- 固定审读基线：`nil-studio/oasis7@5a4a9860e854c1b3eecb8e18925b3891cb373bf0`（30 天演进审计窗口：`89be6f27..32decad7`，并衔接 `#8646` 已合入防回退基线 `#8812`/`#8818`/`#8833` @ `038b021f`；统计数据待后续 Phase 1 回灌工具链独立复算留证）
- 上游要求：[CI 控制面独立基础包需求](ci-control-plane-and-artifacts.prd.md#req-ci-pkg-001)、[PR 快速反馈与四小时完整回归][r1]、[由单一真源生成工作流与防漂移校验](ci-tiered-execution.prd.md#ci-generated-contract-jobs)、[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs)、[可信工作区缓存与分层产物](ci-tiered-execution.prd.md#ci-formal-process)、[工程遥测观测](ci-tiered-execution.prd.md#engineering-telemetry)、[架构边界检查](../../engineering/rust-governance/rust-engineering-contracts.prd.md#req-rust-002)
- 通用流程权威：[开发流程规范](../../engineering/workflow/source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范][r2]、[testing-manual.md](../../../testing-manual.md)

## 1. 问题、目标与非目标

### 1.1 问题与实测基线

在 `2026-11-08` 至 `2026-12-08` 的 30 天窗口内，主干 `2,322` 次合入提交中有 **`1,113` 次（`47.9%`）** 触及 CI 核心文件，其中不含任何 `crates/**/*.rs` 业务源码变更的**纯 CI / 治理 / 前置准入提交达 `979` 次（`42.2%`）**；全仓 CI 资产膨胀至 **`307` 个文件、`172,063` 行**（核心 CI 文件数在 30 天内增长 `+86.6%`，是同期 Rust `.rs` 文件增速 `+14.0%` 的 `6.2` 倍）。尽管持续投入局部优化，生产运行仍反复退化：

| 诊断维度 | 观测基线（`89be6f27..32decad7`） | 结构性退化根因 |
| --- | --- | --- |
| **关键路径漂移与局部优化互斥** | 抽样 59 次标准 Runner 成功 PR 的端到端墙钟 **`P50 = 17.9m`、`P75 = 21.0m`、`P90 = 27.5m`、`Max = 63.2m`**；其中 **`62.7%`（`37/59`）** 的收尾瓶颈为 `rust-architecture`（`P50 = 14.6m`、`P90 = 19.6m`） | `71.1%` 的 PR 走 `ordinary_execution == "inline"` 省去打包，但 [`tools/oasis7-ci/src/planner_cache_dedup.rs`](../../../tools/oasis7-ci/src/planner_cache_dedup.rs) 的 `ordinary-targets v2/v4/v5/v6` 排除 `inline`，迫使 旧版 Python 架构检查器（已由 [`tools/oasis7-ci/src/arch_check.rs`](../../../tools/oasis7-ci/src/arch_check.rs) 原生接管退役） 回退串行跑 21~89 次无工作区缓存的 `cargo check` |
| **跨环境缓存断流与节流滞后** | 占 `71.1%` PR 的 `inline` 模式对 `ordinary-workspace-v1` **命中率为 `0%`**，裸机冷装工具链并解压已退役 Writer 的 `2.79 GB` `ci-shared-native-trusted-v4`；两阶段构建 PR（`20.3%`）虽命中缓存，[`oasis7-test-build-candidate`](../../../.github/workflows/_reusable-rust-ordinary-builds.yml) 仍需 **`P50 = 18.2m`** | [`.github/workflows/rust.yml`](../../../.github/workflows/rust.yml) 将 `inline` 排除在预制容器外且混入裸机 `PKG_CONFIG_PATH`，致缓存 Key 与容器 Writer 失配；主干固定冷却与受限写条件使 `ordinary-workspace-v1` 常落后 `50+` 提交；[`scripts/ci-release-web-image.py`](../../../scripts/ci-release-web-image.py) 因非编译器输入差异自锁 `web-wasm-cache`（失败率 `36%`） |
| **精确快照门禁催生微 PR 循环** | [`scripts/ci-required-scope.json`](../../../scripts/ci-required-scope.json)（`4,037L`）30 天被改 `325` 次，[`scripts/cargo-dev-architecture.json`](../../../scripts/cargo-dev-architecture.json) 长至 `3,308L`；每拆一个子包需连发 3~6 个 `Pre-admit` / `Register` / `Retire` 过渡微 PR | `evaluate_feature_policy` 枚举全仓内部 Feature/依赖边并强制两步 `pending -> active` 过渡；全文件 64 位 SHA-256 锚点与集中式大 JSON 使正常解耦重构频繁触发 `scope=full` |
| **周期全量并发争用与双工作流复制税** | [`.github/workflows/rust-full.yml`](../../../.github/workflows/rust-full.yml) 抽样 23 次完成运行失败 14 次（**`60.9%` 失败率**）；`rust.yml`（`4,752L`）与 `rust-full.yml`（`4,737L`）重复手写约 `4,200` 行同名 Job，`selection.json` 累积 `30+` 个 `*_version` 开关 | 时间窗敏感多节点 BFT 用例在 `full-regression` 4 核高并发争用下超时 panic；CI 控制面缺乏版本封版、真实历史 PR 回灌发版门禁与复杂度棘轮，修补复杂度在脚本间持续搬家 |

### 1.2 设计目标

1. **先建语言中立的“固定精选集 + 发版前滚动 100-PR”双语料历史回灌与分阶段暗发布安全网**：在实施任何重写或切流前，先冻结现行 Python `v0.x` 稳定基线，建立基于**语言中立 JSON 输入/输出契约**的双语料回灌门禁（永不滚出的精选高风险 PR 集如 `#8630` + 发版前最近 100 个真实已合入 PR）与独立义务对账器；**全部后续 Rust 子命令替换与性能优化均采用“暗落盘默认关闭 -> 离线回灌与 Hosted 旁路影子验证 -> 单项受控切流”三步推进，未验证通过绝不启用**。
2. **独立隔离 Rust Workspace 强类型实现、五类控制面分权与受控跨版本准入（`oasis7-ci@vX.Y.Z`）**：将新的 `oasis7-ci` 基础包采用 **Rust 强类型（`serde` + 代数枚举）**实现为单一静态 CLI 二进制（通过根 `Cargo.toml` `[workspace.exclude]` 与 58 个业务 Crate **物理隔离为独立极简 Rust Workspace**，零业务依赖、独立 `Cargo.lock`，统一团队技术栈并从编译期根除动态脚本拼写/类型漏洞）；明确划分**可编辑 Rust 引擎源码真源、双态消费载体（容器预烘焙二进制 + 仓内纯文本锁定源码快照与本地内容寻址二进制缓存）、最小稳定发版准入层、编译生成 Rust 工作流、非生成独立治理工作流、声明式业务配置**的权责边界。
3. **单一拓扑编译双 Rust 工作流与控制面维护经济性棘轮**：由 Rust `oasis7-ci render-workflows` 仅基于静态拓扑配置投影确定性编译只读 `rust.yml` 与 `rust-full.yml`（普通路由与包级配置修改零 YAML 漂移，吸收 `#8240`），配套过渡开关 TTL（`<= 3`）与全仓总成本/摊销成本棘轮 `R6`。
4. **承接既有隔离棘轮的全模式容器化、逐调用单元证据编译消重与同源缓存配对**：无损保留 `#8812` / `#8818` / `#8833` 已合入隔离棘轮及 `#8663` / `#8664` 合同；非 `host_docker` Linux Rust（含 `inline`）100% 进预制容器并与容器 Writer 同函数派生缓存 Key；绑定实际调用具名 target 与逐单元编译证据跨 Job 消重（缺证保留原检查、零 Feature Unification 连坐），先达成 `#8835` CI 独立拆包 `v1.0.0` 封版准出指标（Phase 3b 参考线 **`P50 <= 18m`、`P90 <= 24m`**，Phase 4 `v1.0.0` 切流准出 **`P95 <= 25m` / `1500s`**），后续再逐步优化收敛至上游 PRD / `#5374` **普通 PR `P95 <= 10m`** 长期权威北极星。
5. **按包渐进复用 `package_capabilities` 的防降级配置与 Tier-2 分池止血**：`crates/*/Cargo.toml` `[package.metadata.ci]` 按包渐进归一化汇入既有 `package_capabilities`（零平行注册表，候选修改不得自行缩减基线验证义务，合规新增/拆包 1 PR 完成）；`v1.0.0` 落地 Tier-2 时间窗串行分池与只读失败归属观测，将复杂自适应缓存调度与自动 PR 背压解耦为 `Post-v1.0` 独立增强。

### 1.3 非目标（Non-Goals）

- **禁止一次性无回灌保护重写或未验证提前启用**：严禁脱离 Phase 1 语言中立回灌裁判一次性大爆炸重写全部 Python 脚本，亦严禁把未完成双语料回灌与 Hosted 旁路验证的 Rust 子命令、新工作流、新配置解析、编译消重或只读拦截直接挂载到 `required-gate` / `pr-boundary-gate` 生产必过路径。
- **禁止将 `oasis7-ci` 并入根业务 Cargo Workspace 或向 Git 提交多平台编译二进制大文件**：避免业务 `Cargo.lock` 变更污染 CI 引擎、避免触发主工作区重型 Rust 构建、避免二进制大文件撑爆 Git 历史。
- **初期不采用跨私有 Git 仓 Submodule 或远程私有 Action 载体**：避免跨仓 Token 权限、离线沙箱网络限制、本地 [`scripts/check-local.py`][r3] 断流及跨两仓同步死锁。
- **不重造平行选择器或削弱 `policy_sha` 零信任边界**：复用 `#7344` / `#7471` `package_capabilities` 与 `#8646`（`#8812` / `#8818` / `#8833` / `#8663` / `#8664`）隔离合同；候选分支严禁自授边界豁免、`host_docker` 特权、跨分支写缓存或自降必跑测试覆盖。
- **不放松上游长期性能北极星与分层终验合同**：不削弱上游 PRD 普通 PR `P95 <= 10m` 长期北极星，亦严禁剔除冷缓存样本、仅截取暖缓存子集代签总体 `P95`（`#8835` 本次 CI 拆包 `v1.0.0` 封版按标准 Runner 全样本 `P95 <= 25m` 阶段签收，后续继续渐进压缩至 `<= 10m`）；不把重型 Formal / 超长分布式套件塞回普通 `pr-fast`；不改变 `required-gate`、`Slice, Scope-Lock & Architecture Ring Gate` 及 `oasis7.ci-full-result/v1` 外部契约名。

---

## 2. 上游约束、相关角色与需求承接

- **专业 owner 与协同审读**：`repository_health_engineer` 负责独立 Rust `oasis7-ci` 基础包、双语料回灌对账、拓扑编译器与缓存/遥测闭环；`security_engineer` 与独立架构审读者核对 `policy_sha` 发版准入协议、容器非 root 隔离及架构边界方向矩阵；各业务 Crate owner 仅维护本包 `[package.metadata.ci]` 与包内集成测试。

### 2.1 需求承接与分配表

<a id="requirements-traceability-matrix"></a>

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-50b155b6-f08c-4783-a7c8-7a20f0bfa968`；[REQ-CI-PKG-001](ci-control-plane-and-artifacts.prd.md#req-ci-pkg-001) | [五类控制面所有权与物理分权矩阵](#foundation-package-boundary-and-permissions) | 维护独立 Rust Workspace `oasis7-ci`、单一 `ci/policy.toml:ci_version` 权威、`policy_sha` 隔离提取启动、`verify-workflows --check` 零漂移及 `[Slice: CI-Release]` 发版/回滚准入 | 引导器、回放与工作流渲染契约单测：[`tools/oasis7-ci/tests/planner_r4_replay_contracts.rs`](../../../tools/oasis7-ci/tests/planner_r4_replay_contracts.rs)、[`scripts/tests/ci-workflow.test.py`](../../../scripts/tests/ci-workflow.test.py)、[`scripts/governance/ci_launcher/test_oasis7_ci_launcher.py`](../../../scripts/governance/ci_launcher/test_oasis7_ci_launcher.py) | 产品适用性：N/A；reason=CI 基础包独立演进、受信引导与版本化发版准入机制；scope=`tools/oasis7-ci`、`third_party/oasis7-ci`、`ci/policy.toml` 与生成工作流 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [全模式容器与精确编译身份去重](#hermetic-container-and-compile-dedup) | 承接 `#8812`/`#8818`/`#8833` 与 `#8663`/`#8664`，统一非宿主 Docker Linux Rust 任务进入预制容器；绑定实际调用具名 target、编译上下文与逐单元解析证据消重（缺证保留原检查、不推测合批），支撑 `#8835` CI 拆包阶段 `P50 <= 18m, P90 <= 24m`、`v1.0.0` 封版准出 `P95 <= 25m`（`1500s`），并向终态普通 PR `P95 <= 10m` 渐进收敛 | 防回退门禁 `R2`/`R3` 单测（承接 [`tools/oasis7-ci/tests/cli_contracts.rs`](../../../tools/oasis7-ci/tests/cli_contracts.rs)、[`tools/oasis7-ci/tests/cli_contracts.rs`](../../../tools/oasis7-ci/tests/cli_contracts.rs)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 统一口径 Hosted 遥测 | 产品适用性：N/A；reason=纯 CI 容器执行与逐单元编译证据去重调度，不涉及游戏逻辑或玩家协议；scope=`oasis7-ci` 规划与执行内核。本次 `#8835` `v1.0.0` 拆包封版按标准 Runner `P95 <= 25m` 实测签收；从 `<= 25m` 进一步压降至 PRD 长期北极星 `P95 <= 10m` 由封版后关键路径优化（`rust-architecture` 工作区缓存复用、缓存保鲜与 `#9352` Runtime 单体测试拆分）持续承接 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [Tier-2 分池止血与分层背压演进](#tier2-isolation-and-targeted-backpressure) | `v1.0.0` 将时间窗敏感多节点 BFT 测试隔离至 `--test-threads=1` 串行池并建立只读失败归属识别与 `candidate-full` 复用；自动背压作为 `Post-v1.0` 独立增强且严守重型 Formal 不入普通 `pr-fast` | 全量分池与健康归属单测（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`tools/oasis7-ci/tests/cli_contracts.rs`](../../../tools/oasis7-ci/tests/cli_contracts.rs)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 周期全量观察 | 产品适用性：N/A；reason=Tier-2 周期回归并发隔离与健康归属治理，不改变游戏状态机；scope=`rust-full.yml` 双池执行与 `oasis7-ci health` |
| Trace refs: `O7-REQ-7d1dab3c-451e-4915-bf76-5bd28c117371`；[生成托管工作流与防漂移](ci-tiered-execution.prd.md#ci-generated-contract-jobs) | [单一拓扑规范编译生成双工作流](#single-topology-workflow-compiler) | 由唯一声明式 DAG 拓扑与静态配置投影确定性编译只读 `rust.yml` 与 `rust-full.yml`（普通路由与包级配置修改零 YAML 漂移），日常 PR Tier 0 `< 1s` 校验，`CI-Release` 走 `policy_sha` 受信发版准入 | `oasis7-ci verify-workflows`、静态投影隔离与跨版本渲染准入单测（承接 [`scripts/tests/ci-workflow.test.py`](../../../scripts/tests/ci-workflow.test.py)） | 产品适用性：N/A；reason=GitHub Actions Rust 双工作流编译生成与静态投影防漂移治理；scope=`oasis7-ci` 拓扑编译器与 `.github/workflows/{rust,rust-full}.yml` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [五类控制面所有权与物理分权矩阵](#foundation-package-boundary-and-permissions) | 保持全树未知路径 fail-closed；精确划分独立隔离 Rust 引擎真源与双态冻结消费载体、最小稳定发版准入层、生成 Rust 工作流、非生成独立治理工作流及声明式配置的读写边界与全包 0 业务依赖/字面量红线 `R1` | 切片分权拒绝与独立 Rust Workspace 零业务依赖/字面量扫描单测（承接 [`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)） | 产品适用性：N/A；reason=仓库 CI 控制面分层所有权与 PR 切片边界门禁；scope=`third_party/oasis7-ci`、独立 Rust 引擎真源目录、`.github/workflows/*`、`ci/policy.toml` 与 `check-pr-boundaries.sh` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [受信发版准入、双语料回灌与回滚协议](#authority-and-release-protocol) | 由 `policy_sha` 最小稳定准入层校验 `CI-Release` 源码与预编译二进制双态摘要、信任不变量与沙箱重渲染自洽；前置执行固定精选集 + 滚动 100-PR 语言中立 JSON 独立义务对账回灌及 `N <-> N-1` 升级/回滚验证 | 跨版本升级/回滚准入、双语料回灌与独立义务对账套件（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)） | 产品适用性：N/A；reason=CI 基础包受信发版准入、语言中立历史 PR 回灌材料/对账与回滚协议；scope=`/opt/oasis7-ci`、`third_party/oasis7-ci`、最小准入层与 `[Slice: CI-Release]` |
| Trace refs: `O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7`；[可信工作区缓存与分层产物](ci-tiered-execution.prd.md#ci-formal-process) | [配对自证缓存层与受控刷新治理](#paired-and-invalidation-driven-cache) | 建立单一缓存家族注册表使读写同函数派生 Key、清退无 Writer 僵尸缓存并保证冷缓存正确性；刷新调度配套单飞、请求合并、资源预算与实际发布滞后度量 | 防回退门禁 `R2`（静态缓存读写配对校验）与缓存预算/单飞单测（承接 [`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 实际发布滞后监控 | 产品适用性：N/A；reason=GitHub Actions 30 GB 缓存池同源配对与刷新预算控制；scope=`oasis7-ci` 缓存子系统与主干 Writer |
| Trace refs: `O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84`；[REQ-RUST-002 架构边界可检查](../../engineering/rust-governance/rust-engineering-contracts.prd.md#req-rust-002) | [复用能力模型的单调图与防降级配置](#monotonic-graph-governance-and-config) | `[package.metadata.ci]` 按包渐进迁移汇入唯一 `package_capabilities`（零平行注册表、冲突双声明拒绝）；`policy_sha` 强制单调方向矩阵、禁区闭包与**不自降既有验证义务**对账，未知/缺证保守全覆盖，合规新增/拆包 1 PR 完成 | 单 PR 与双包独立演进仿真、防自降义务对账与逆向越界拒绝单测（承接 [`scripts/governance/ci_architecture/test_ci_architecture.py`](../../../scripts/governance/ci_architecture/test_ci_architecture.py)、[`tools/oasis7-ci/tests/cli_contracts.rs`](../../../tools/oasis7-ci/tests/cli_contracts.rs)） | 产品适用性：N/A；reason=Workspace 编译依赖方向、Feature 闭包与选测义务防降级门禁；scope=`[package.metadata.ci]`、`package_capabilities` 与 `oasis7-ci` 图检查器 |
| Trace refs: `O7-REQ-7a766dd0-5264-4caf-9dfb-60643ca5faf6`；[工程遥测观测](ci-tiered-execution.prd.md#engineering-telemetry) | [六道防回退硬门禁与总成本/复杂度棘轮](#anti-regression-hard-gates) | 按 `workflow.created_at -> required-gate.completed_at` 统一计时（冷暖缓存均计入总体 `P95`），并复用全 Runner 池总成本与单合入代码 PR 摊销成本、开发流转等待与维护负担三视角评估 `R6`（零新增日常重型治理 Job） | 遥测口径与全仓总成本/摊销棘轮单测（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)）与 [CI 实施与验证手册](ci-execution-validation.manual.md) 滚动健康报告 | 产品适用性：N/A；reason=研发流水线统一计时遥测与全仓总成本/维护经济性棘轮；scope=CI 发版门禁与遥测哨兵 |

---

## 3. 当前状态、目标状态与差距

| 架构维度 | 当前状态（基线 `5a4a9860` / `038b021f`） | 目标状态（`oasis7-ci` 独立 Rust 基础包稳态） | 核心差距与阶段承接 |
| --- | --- | --- | --- |
| **发版回归基准与回灌门禁** | 7.7 万行合成 Python 单测散落 `scripts/tests/`，随日常控制改动陪跑；缺乏语言中立的历史真实 PR 回灌与独立义务对账基准 | 冻结稳定 Python `v0.x` 基线，建立**语言中立 JSON 契约的固定精选高风险 PR 集（如 `#8630`，永不滚出）+ 发版前滚动 100-PR 集**双语料回灌与独立义务对账门禁 `R4` | **最高优先级前置**：先行落地语言中立双语料回灌、材料保留边界、最小准入层与全仓总成本基线（Phase 1） |
| **引擎实现语言、真源与发版协议** | 107 个动态 Python/Shell 控制脚本（`67.2k` 行）散落 `scripts/`；类型靠运行期字典拼装，日常 `Chore` 可混改规划器与工作流 | 采用**与根业务 Workspace 物理隔离的独立极简 Rust Workspace** 编写静态强类型 `oasis7-ci` CLI（云端容器预烘焙二进制 `/opt/oasis7-ci/<ver>/bin/oasis7-ci` + 仓内纯文本锁定源码快照与本地内容寻址缓存）；依托回灌对账按子命令渐进等价替换 | Phase 2 建立独立 Rust Workspace 真源并先替换拓扑编译/配置校验子命令；Phase 3–4 按子命令暗态影子验证后逐项切流收口 |
| **工作流双文件同步与版本开关** | `rust.yml` 与 `rust-full.yml` 手写同步 ~4,200 行重复 YAML；`selection.json` 累积 `30+` 个历史 `*_version` 分支 | 拓扑器仅消费静态拓扑配置投影生成 `rust.yml` 与 `rust-full.yml`（普通路由修改零 YAML 漂移，吸收 `#8240`）；活跃过渡开关上限 `<= 3` 并设双版本 TTL 退场 | 在 Phase 1 回灌等价保护下落地拓扑编译器并分批退场旧版本分支（Phase 2 / Phase 4） |
| **业务配置与架构/选测义务治理** | `ci-required-scope.json`（`4,037L`）与 `cargo-dev-architecture.json`（`3,308L`）集中抢锁；`evaluate_feature_policy` 强制两步 `pending -> active` 微 PR | `[package.metadata.ci]` 按包渐进迁移汇入唯一 `package_capabilities`（零平行注册表）；`policy_sha` 校验单调边界矩阵与**不自降验证义务**对账，互不冲突包独立合入、合规拆包 1 PR 闭环 | 有限迁移窗支持按包渐进切换后清理旧适配（Phase 3） |
| **容器底座与编译身份去重** | `#8812`/`#8818`/`#8833` 已合入消费端隔离棘轮，`#8663`/`#8664` 跟进发射端隔离；`inline`（`71.1%` PR）仍跑裸机且 `rust-architecture` 重复编译成 `62.7%` PR 最慢瓶颈 | 保留 `#8812`/`#8818`/`#8833`/`#8663`/`#8664` 全部隔离合同；`inline` 进统一预制容器；绑定实际调用具名 target 与逐单元编译身份证据消重（缺证保留原检查、零 Feature 连坐） | 独立组件并行实现，共享生成/锁资产由整合者串行切流（Phase 3） |
| **缓存同源配对与刷新控制** | `inline` 对 `ordinary-workspace-v1` `0%` 命中并解压 `2.79 GB` 退役 `v4` 僵尸缓存；`web-wasm-cache` 因非编译器差异自锁；缓存滞后按触发而非实际发布度量 | 读写同函数派生 Key、清退僵尸缓存、镜像 ABI 预检并保证冷缓存正确性；多维刷新配套单飞、请求合并、预算上限与实际发布滞后统计 | Phase 3 落地同源配对与基础保鲜；复杂自适应刷新调度作为 `Post-v1.0` 独立量测增强 |
| **周期全量分池与失败背压** | `rust-full.yml` 混跑争抢 4 核致时间窗敏感 BFT 用例超时（失败率 `60.9%`） | `v1.0.0` 拆出 `--test-threads=1` 时间窗串行隔离池并建立只读失败归属识别（复用 `candidate-full`）；自动 PR 背压后置且严守重型 Formal 不入 `pr-fast` | Phase 3 落地双池物理隔离与只读健康归属观测；自动背压列为 `Post-v1.0` 独立增强 |

---

## 4. 边界与结构：`oasis7-ci` 产品化隔离与五类控制面所有权

<a id="foundation-package-boundary-and-permissions"></a>

### 4.1 三层逻辑结构与独立 Rust Workspace 双态同源交付载体

```mermaid
flowchart TD
    subgraph Boot["L0 最小稳定发版准入与受信启动层 (驻留 policy_sha — 跨版本兼容轻量脚本)"]
        ADM["check-pr-boundaries.sh + 受信启动器\n(非发版分权拦截 / 本地内容寻址二进制缓存校验 / CI-Release 零信任准入)"]
    end

    subgraph Pkg["L1 独立 Rust 基础包 oasis7-ci (独立隔离 Rust Workspace 真源 -> 预烘焙二进制 + 冻结源码快照)"]
        WFC["强类型拓扑编译器 (Rust): render-workflows / verify-workflows\n(单一 DAG 拓扑 + 静态拓扑投影 -> 只读 rust.yml + rust-full.yml)"]
        PLN["强类型规划与对账内核 (Rust): plan / check-graph / reconcile\n(serde 契约 + 复用 package_capabilities + 防自降义务对账 + 逐调用编译证据消重)"]
        EXE["统一容器执行与缓存/健康内核 (Rust): build / test / cache / health\n(承接 #8812/#8818/#8833 隔离棘轮 + 同源缓存配对 + Tier-2 双池与只读归属)"]
        REL["独立发版验收套件 (语言中立 JSON 回灌 + 回灌侧历史格式归一)\n永久精选缺陷集(保全材料) + 发版前滚动 100-PR + Rust 引擎单测"]
    end

    subgraph Cfg["L2 声明式业务配置面 (按包渐进迁移 + policy_sha 防自降义务对账)"]
        META["包级就近声明: crates/*/Cargo.toml [package.metadata.ci]\n(动态规划输入，零 YAML 漂移；编译映射至唯一 package_capabilities)"]
        POL["极简中心策略锁: ci/policy.toml (<250 行)\n(静态拓扑投影特权锁 vs 普通动态路由输入显式分离)"]
    end

    subgraph Wf["L3 工作流层 (明确区分生成托管与非生成治理工作流)"]
        GEN[".github/workflows/{rust,rust-full}.yml (@generated 只读产物)"]
        GOV["非生成独立工作流: pr-boundary-gate / rust-cache / codeql / release\n(日常业务 PR 物理禁改；受控 Chore 经安全/CI 独立审读维护)"]
    end

    ADM --> Pkg
    META --> PLN
    POL -->|"仅 static_topology_projection"| WFC
    POL -->|"动态路由输入"| PLN
    WFC --> GEN
    GEN --> EXE
    PLN --> EXE
```

1. **物理隔离的独立 Rust Workspace 真源与双态消费载体（零主工作区耦合、零 Git 二进制大文件膨胀）**：
   - **独立隔离 Rust Workspace 可编辑开发真源**：在仓内建立唯一的 `oasis7-ci` Rust 可编辑源码真源（具体目录路径由 Phase 2 实施切片落定，并在根 `Cargo.toml` 的 `[workspace.exclude]` 中显式排除，**拥有独立极简 `Cargo.toml` / `Cargo.lock` 与独立构建缓存，对 58 个 `oasis7_*` 业务 Crate 保持 `0` 依赖**，核心仅使用 `serde`/`serde_json`/`toml`/`sha2` 等轻量纯数据与哈希库，冷编译 `<= 10s`）。Planner、缓存、Renderer、健康观测各子模块可在独立分支**并行用 Rust 开发并通过本地秒级定向 `cargo test --manifest-path ...` 调试合入候选真源**，业务 `Cargo.lock` 变更绝不波及引擎，遵循[并行开发规范][r4]。
   - **云端预烘焙静态二进制内置消费态（`0s` 编译启动）**：发版流水线以 `--locked --offline` 可复现构建产出静态/自包含 Linux 二进制固化于预制容器镜像（`ci-runtime`、`ci-rust-build`、`ci-rust-ordinary-builder`、`ci-rust-full-regression`）只读路径 `/opt/oasis7-ci/<version>/bin/oasis7-ci`（随镜像 `@sha256` 锁定），二进制与源码树 SHA-256 共同登记于 `RELEASE_MANIFEST.json`；云端 Job 直接执行预编译二进制，零编译开销、零 `sys.path` 动态脚本注入面。
   - **本地纯文本冻结快照 + 完整离线依赖源码闭包 + 内容寻址二进制缓存消费态（[`scripts/check-local.py`][r3] 免重编译、跨平台冷离线可自举）**：仓内只读冻结目录 `third_party/oasis7-ci/` **提交纯文本锁定 Rust 发行源码快照、独立 `Cargo.lock`、完整传递第三方依赖源码闭包（如 `cargo vendor` 产出的依赖源码树、`.cargo-checksum.json` 完整性校验元数据及 `.cargo/config.toml` 本地源替换配置，全部纳入 `RELEASE_MANIFEST.json` 的 `source_tree_sha256` 统一锁定）与 `RELEASE_MANIFEST.json`，严禁将多平台 ELF/Mach-O/PE 编译二进制大文件提交进 Git 历史**。本地执行 `check-local.py` 时，薄启动器优先命中按 `(ci_version, source_tree_sha256, host_triple)` 校验的预编译发行二进制或本地内容寻址缓存二进制（热命中启动 `< 10ms`）；在升版首次且无预编译二进制、无 Cargo registry/git 缓存且完全禁网的冷离线环境下，**宿主前置条件仅为已预装仓库受支持的 Rust/Cargo 工具链（`rustc` + `cargo`）与宿主系统链接器**，无需任何外部网络拉取即可针对该极简独立 Rust Workspace 执行单次 `--locked --offline` 干净自举（`<= 10s`，**绝不触碰主业务 Workspace 或重型业务 `target/`**）。
2. **业务专属断言归位原则**：凡绑定具体业务模块源码片段或特定补丁包语义的检查（如历史 `cargo-dev-architecture.py` 内 `_RUNTIME_SEED_REFERENCES` 及 `scripts/ci-prepare-linux-gateway-{rustls,h2}-fixtures.py`），迁回对应业务 Crate `tests/`，随普通受影响包增量跑测。

### 4.2 五类控制面资产所有权与切片保护矩阵

全仓控制面资产精确划分为以下五类准入域（**单写入者串行约束仅针对同一共享生成/锁资产的整合及原子版本切换**，不限制互不冲突 Rust 引擎组件、业务包或回灌样本的并行开发）：

| 控制面资产分类与精确路径 | Owner | 日常业务切片（`Dark`/`Adapter`/`Cutover`/`Bugfix`/`Docs`） | 受控治理/引擎开发切片（`Chore` + 强制安全/CI 独立审读） | 引擎发版切换切片（`CI-Release` + 候选版完整回灌 + 独评） | 强制校验机制 |
| --- | --- | --- | --- | --- | --- |
| **1. 包级与普通动态规划配置**：`crates/*/Cargo.toml` `[package.metadata.ci]`、`ci/policy.toml` 非特权动态路由段 | 各业务 Crate owner / `repository_health_engineer` | **允许**（仅作运行时 Planner 输入，不触发生成 YAML 变化；受 `policy_sha` 防自降义务对账约束） | 允许 | 允许 | `oasis7-ci validate-config` + `policy_sha` 义务对账 |
| **2. 冻结消费快照与中心版本/静态拓扑特权锁**：`third_party/oasis7-ci/**`、`docker/ci-base/**`、`ci/policy.toml` 特权与静态拓扑投影段（`ci_version`、镜像 `@sha256`、静态作业拓扑参数、`host_docker_targets`、`boundary_exemptions`） | `repository_health_engineer` | **物理拒绝** | **物理拒绝**（Rust 引擎组件在独立可编辑真源分支并行开发，禁止直接打补丁进冻结消费目录） | **允许**（单写入者整包版本原子切换或 `N -> N-1` 回滚） | `check-pr-boundaries.sh` + `policy_sha` 发版准入层 |
| **3. 编译生成托管工作流**：`.github/workflows/rust.yml`、`.github/workflows/rust-full.yml`（及由拓扑器同源生成的内聚子模板） | `oasis7-ci` Rust 拓扑编译器 | **物理拒绝** | **物理拒绝**（严禁手工编辑任何 YAML 行） | **仅允许 `render-workflows` 基于静态拓扑投影确定性渲染** | `check-pr-boundaries.sh` + §5.1 / §7.2 静态投影校验 |
| **4. 独立 Rust 引擎可编辑源码真源与非生成独立治理工作流**：独立隔离 Rust 引擎 Workspace 目录（Phase 2 落定路径，列入根 `[workspace.exclude]`），以及 `.github/workflows/{pr-boundary-gate,rust-cache,codeql*,release*,command-center,*}.yml` | `repository_health_engineer` / `security_engineer` | **物理拒绝** | **允许**（改可编辑 Rust 真源并跑独立 Workspace 秒级定向 `cargo test`，不改变生产锁定 `ci_version`；非生成工作流维护须经安全/CI 独立审读） | 按需同步（如引用新镜像摘要常量） | `check-pr-boundaries.sh` 切片路径门禁 + 定向测试 + 独评 |
| **5. 最小稳定启动与发版准入层**：`scripts/check-pr-boundaries.sh` 及跨版本轻量受信启动脚本（不依赖编译候选 Rust 代码，避免自举循环依赖） | `repository_health_engineer` + `security_engineer` | **物理拒绝** | **仅限跨版本兼容准入维护**（必须保持对 `v_base` 与 `v_next` 双向兼容并配升级/回滚单测） | **物理拒绝与引擎发版同单混改**（防候选分支篡改准入裁判自证） | `policy_sha` 只读权威执行 + 双向兼容契约测试 |

<a id="atomic-image-promotion-admission"></a>
#### 原子镜像提升的跨准入域合同（目标，实施待验收）

Trace refs: `O7-REQ-afda920e-abb8-4509-aae7-9641217e3115`、`O7-REQ-50b155b6-f08c-4783-a7c8-7a20f0bfa968`；镜像来源与消费一致性以[镜像构建、发布与信任决策](ci-base-images.design.md#ci-base-image-trust)及[CI 控制面与产物要求](ci-control-plane-and-artifacts.prd.md#req-ci-img-001)为准。

上表第 4 类“按需同步”适用于受控 `CI-Release` 原子镜像提升所必需的非生成消费者及登记记录，不授予日常工作流改造权限。现行路径准入与该跨域要求可能不一致；本文仅明确目标合同，不改变正在执行的门禁，也不表示跨域提升已实现。须先完成独立治理实现及验收，再进入真实摘要提升。

- **独立前置：** 由明确的 CI 维护者承接受信准入层的兼容性维护，开发及独立 CI、安全审读、双向升级/回滚和反例验证均与具体镜像提升分离。前置 PR 自身继续由现行可信策略裁判，不修改分支保护或其审阅要求。前置未合入并经验证前，保持旧版已发布摘要；不拆成不一致的半边提升。
- **来源与身份：** 后续提升只接受受保护 `main` 上既有可信发布流水线真实发布且验证成功的目标 OCI digest、源码 SHA、发布 run/attempt 和目标身份；保持原发布权限及候选只读消费边界。无可验证发布回执、目标或源码不一致时拒绝。
- **完整性与限定范围：** 在同一个受控提升变更中核对策略锁、发布登记、全部实际消费者、适用缓存身份及确定性生成产物。只接受与此次可信镜像提升直接对应的变化；不接收无关工作流控制、权限、时限、选测/安全覆盖或门禁语义调整。必要的新依赖预检可在对应可信镜像切换中同步加强；不得弱化既有预检，不得把扫描失败或跳过判成功。
- **验收：** 独立评审对照精确候选及可信发布证据，验证固定摘要一致性、生成工作流零漂移、原有门禁及完整适用检查执行。正例覆盖单一与多个目标的完整原子提升和回滚；反例覆盖缺失消费者/登记、来源不一致、无可信发布证据、混入非提升变更。原有普通 PR 拒绝行为、可信裁判隔离、全部必需检查、合入约束和 `N <-> N-1` 能力必须继续成立。真实消费运行核实所需依赖与原完整任务结果；镜像构建成功不能代替消费端验收。

---

## 5. 五大核心技术支柱与关键运行流程

<a id="single-topology-workflow-compiler"></a>

### 5.1 支柱一：单一拓扑规范编译生成双 Rust 工作流（静态拓扑投影与动态规划输入解耦）

1. **单一声明式 DAG 模型（吸收 `#8240`）**：在 `oasis7-ci` 内以纯数据结构定义唯一五阶段 Rust 验证拓扑（Stage 1 `admission/select/fast-preflight` -> Stage 2 `baseline/graph-governance` -> Stage 3 `compile-and-artifact-build` -> Stage 4 `sharded-execution` -> Stage 5 `gate-and-receipt`），确定性编译生成只读 `rust.yml`（`pr-fast` / `main-fast` -> `required-gate`）与 `rust-full.yml`（`periodic-full` / `candidate-full` -> `explicit-full-gate`）。
2. **结构性不变量一次编译保证**：`workflow-plan` 与 `&validate-complete-selection` 双处投影白名单、预制容器镜像 `@sha256`、缓存恢复条件配对及跨工作流超时单调性（同名 Job `timeout_full >= timeout_pr` 且 `inner_deadline < step_timeout < job_timeout`）均由编译器同源生成，消除 ~4,200 行重复手写 YAML。
3. **静态拓扑投影隔离（破除普通配置更新与只读 YAML 互锁）**：
   - `render-workflows` **仅消费 `ci/policy.toml` 中影响静态工作流结构的投影子集 `static_topology_projection`**（如 `ci_version`、基础镜像 `@sha256`、静态分片槽位上限与固定超时参数，均属第 2 类特权锁），生成头仅绑定 `# @generated by oasis7-ci <version> topology=<sha256> static_policy_projection=<sha256>`。
   - **包级 `[package.metadata.ci]` 与 `ci/policy.toml` 普通非 Cargo 路径路由、分片成本权重均作为运行时 `oasis7-ci plan` 动态输入，绝不编入生成 YAML 字节**。因此日常 PR 合法修改普通路由或包级元数据**完全不改变生成工作流摘要**，在 **1 个常规 PR** 内直接通过 `policy_sha` 的 `< 1s` `verify-workflows --check`，无需重渲染工作流或等待 `CI-Release`；而在 `[Slice: CI-Release]` 升级静态拓扑或渲染器时，则走[第 7.2 节受信发版准入协议](#authority-and-release-protocol)。

<a id="hermetic-container-and-compile-dedup"></a>

### 5.2 支柱二：全模式密封容器化与基于实际调用证据的编译义务消重

1. **承接 `#8646`（`#8812`/`#8818`/`#8833` 及 `#8663`/`#8664`）的环境与车道隔离**：
   - 无损保留已合入的 `#8812`（原生构建与产物检查受信策略隔离）、`#8818`（原生产物投递受信环境放置校验）与 `#8833`（隔离与投递联合归属棘轮），并与 `#8663`（局部测试策略补充构建与普通 `Required` 编译身份隔离）、`#8664`（按真实宿主 Docker 需求精确隔离 native 分片车道）直接衔接。
   - 非 `host_docker` Linux Rust 任务（无论 `inline` 还是 `artifact-v2`）**100% 运行于统一工具链指纹预制容器**（无 `/var/run/docker.sock`、`--user 1001:1001`）；仅 `policy_sha` 显式授权的宿主 Docker 测试目标路由至独立 `host-docker` 车道。
2. **绑定实际调用单元证据的编译义务消重（不以 `cargo metadata` 冒充 Unit 图，缺证保留原检查）**：
   - **数据源与身份边界**：`cargo metadata`（含 `--filter-platform`）仅用作包清单与包级依赖图输入，**不能单独作为逐次编译单元（Cargo unit graph）Feature 解析与依赖种类（normal/dev/build、host/target）激活的充分证明**。消去任一编译检查义务所依据的 `CompileUnitIdentity`，必须绑定**实际 Cargo 调用（invocation）的具体具名 target `(target_kind, target_name)`（区分同包内多个同名 kind 的 binary/integration test target）、host/target 编译上下文与 `target_triple`、执行模式（`check` / `clippy` / `test --no-run` / `build`）、有效 Cargo profile、该次调用下逐单元激活的真实 Feature/依赖闭包，以及 `cfg`/`RUSTFLAGS`/构建脚本输入环境与工具链镜像指纹**（具体证据采集机制由 Phase 3 实施切片实现，不强制生产切换 nightly Cargo，亦不新建第二套 selector）。
   - **严格包含条件与缺证保守保留（Fail-Closed to Original Check）**：仅当证据确切证明先验/并行调用在相同具名 target、编译上下文、有效 profile、逐单元 Feature/依赖闭包与构建输入指纹下完整覆盖目标检查义务时，才登记 `satisfied_by = "<job>"`；同理，多包同次 `cargo check` 合批仅在能证明工作区 Feature Unification 不改变任一参编单元的激活 Feature 集合时启用（严守 `#8646`/`#8663` 隔离不变量）。**凡缺少逐单元等价/无连坐证明时，一律保留原独立检查，绝不登记推测性 `satisfied_by` 或推测性合批**。
   - **正常路径预算 vs 必要义务兜底边界**：`pr-fast` 单模块常规改动下 `rust-architecture` 残余 `cargo check` 命令数 `<= 4` 条、墙钟 `<= 3m` 为正常路径性能预算棘轮，绝不截断真实受影响义务或缺证保守回退。

<a id="paired-and-invalidation-driven-cache"></a>

### 5.3 支柱三：配对自证缓存层、冷缓存保底与受控刷新治理

1. **单一缓存家族注册表与冷缓存正确性保底（`v1.0.0` 必选底座）**：
   - 在 `oasis7-ci` 内集中定义缓存家族 `(family_id, writer_workflow, writer_job, image_role, hashed_env_keys, max_bytes)`，读写两端调用同一 `cache-identity` 纯函数生成 Key，使容器化后的 `inline` 与 `artifact-v2` 100% 对齐 `ordinary-workspace-v1` 并物理清退无活跃 Writer 的 `ci-shared-native-trusted-v4`（释放约 `2.73 GiB` 预算）。
   - 容器工具链预检仅绑定编译器与二进制工具 ABI 指纹（`rustc -vV`、`wasm-bindgen --version`、`trunk --version`、`node -v`），解除非编译器脚本变更导致的 `web-wasm-cache` 预检自锁。
   - **冷缓存正确性不变量**：缓存仅作加速层；`cache-miss` 或缓存淘汰时工作流必须能依赖容器内置工具链确定性跑通（仅耗时增加，严禁因冷缓存误判失败或因命中旧缓存掩盖真实编译错误）。
2. **缓存刷新单飞、预算与待量测参数边界（复杂调度后置）**：
   - 主干缓存刷新必须具备 **Writer 单飞互斥（concurrency single-flight）与并发请求合并（coalescing）** 及**每日缓存构建 Runner 分钟预算上限**。
   - 遥测统一统计**缓存实际发布完成时刻相对候选 PR base 的提交滞后（actual published commit lag）**；`commits_since_published_cache >= N_commits`（初始候选值 `15`）或 `invalidated_downstream_crates >= N_crates`（初始候选值 `12`）属**待量测校准参数**而非永久硬合同，复杂自适应缓存调度列为 `Post-v1.0` 独立增强。

<a id="monotonic-graph-governance-and-config"></a>

### 5.4 支柱四：复用 `package_capabilities` 的渐进包级配置与防降级单调图门禁

1. **唯一 `package_capabilities` 能力模型与按包渐进迁移窗口（零平行注册表、免全仓同步 Rebase）**：
   - 各包 `crates/<pkg>/Cargo.toml` 的 `[package.metadata.ci]` 直接编译归一化为 [#7344 既有 `package_capabilities` 模型](ci-engine-and-policy-decoupling.design.md#capability-schema-contract) 并产出既有的 `ordinary_execution_contract` 与 `workspace_support_execution_contract`，绝不新建平行注册表。
   - **按包渐进采用（Incremental Per-Crate Adoption）**：在 `policy_sha` 支持的有限迁移窗内，允许尚未迁移包的旧中心声明与已迁移包的新 `[package.metadata.ci]` 共同归一至**同一个 `package_capabilities`**——**每个包在任一时刻必须有且仅有唯一生效来源**（新旧双处重复/冲突声明立即 fail-closed 拒绝），由 `policy_sha` 持续执行防降级对账；全部包按业务节奏渐进迁完后物理删除旧输入适配，避免一次性改动全仓 58 个 `Cargo.toml` 迫使所有在途业务分支集体 rebase。
   - 中心 `ci/policy.toml`（`< 250L`）仅保留 `static_topology_projection` 特权锁、[架构方向矩阵](../../engineering/rust-governance/rust-engineering-contracts.design.md#boundary-matrix)禁区规则、`host_docker_targets` 特权白名单及非 Cargo 顶层动态路径路由。
2. **可信基线防自降验证义务对账（Schema 合法 ≠ 验证义务可自减）**：
   - 运行在 `policy_sha` 的 `oasis7-ci reconcile` 对比 **`policy_sha` 基线既有义务** 与 **候选树真实 Cargo 依赖/target/WASM 物理事实**：未经受控策略审读缩减既有 `ordinary`/`support` 域、`required_wasm`、边界角色或反向消费者覆盖时立即 **fail-closed 拒绝**；未知、未标注或改名配对缺证一律保守回退全覆盖；合规新增文件、顺向依赖、拆出新子包以及**两个互不冲突包的普通配置/代码变更均可各自独立单 PR 合入**（无需额外 CI 前置微 PR 或等待 `CI-Release`）。
3. **AST 结构契约与 `[patch]` `vendor/` 精确闭包**：受审 `build.rs` 全文哈希锚点升级为 AST 语义契约校验；`vendor/<crate>/` 改动按 `cargo metadata` 真实反向依赖闭包在容器内跑测（缺证时保守回退 `scope=full`）。

<a id="tier2-isolation-and-targeted-backpressure"></a>

### 5.5 支柱五：Tier-2 双池物理隔离、只读归属观测与后置背压演进

| 执行层级 | 触发与性能目标 | 物理隔离合同 | 失败裁决、归属观测与分层边界 |
| --- | --- | --- | --- |
| **Tier 0 极速前置** | PR 同步必跑，`<= 45s` | `ci-runtime` / `ci-rust-build` 浅检出 | 执行切片与五类控制面边界、静态投影工作流校验、配置防降级对账、`rustfmt`、缓存配对与全图 `cargo tree` 禁区扫描；失败即阻断下游重编译 |
| **Tier 1 PR 必跑** | Ready PR 必跑；`#8835` `v1.0.0` 拆包阶段目标 `P50 <= 18m, P90 <= 24m`、**`v1.0.0` 封版准出 `P95 <= 25m`**（后续渐进收敛至上游 PRD 终态权威北极星 `P95 <= 10m`） | 100% 密封容器（除 `policy_sha` 授权的独立 `host-docker` 车道）；4 核有界并发 + LPT 分片 | 执行受影响包 `test_tier_required`、有证据覆盖的去重 Clippy/WASM 与残余架构检查；**严守重型 Formal / 超长分布式套件不进入普通 `pr-fast` 的分层合同** |
| **Tier 2 周期全量** | `main` 2–4h 定时 / `candidate-full` 手动准入，`<= 90m` | **双池物理隔离（`v1.0.0` 核心止血）**：<br>1. `cpu-parallel-pool`：满核并行跑状态/压缩矩阵；<br>2. `serial-timing-pool`：强依赖真实短挂钟/租约窗口的多节点 BFT 套件（如 `wire3_*`）独占 `--test-threads=1` 零争用执行 | **`v1.0.0` 只读健康观测与归属识别**：`oasis7-ci health` 区分瞬态 Runner 丢失与连续确定性业务失败，标记 `known_degraded` 归属包并通过既有 `candidate-full` 提供定向全量复验入口。<br>**`Post-v1.0` 可选增强（不阻塞 `v1.0.0`）**：待双池稳定后独立评估自动背压；即便启用也须基于真实依赖影响闭包、API 不可达安全降级，且重型 Formal 套件仅走 `candidate-full` 定向门禁而不塞入普通 `pr-fast` |

---

## 6. 跨层接口与声明式数据合同

| 合同对象 | Producer → Consumer | 身份与版本 | 顺序、幂等与信任边界 | 失败与拒绝语义（Fail-Closed） |
| --- | --- | --- | --- | --- |
| **`[package.metadata.ci]` → `package_capabilities`** | 业务 Crate（或迁移窗旧声明，每包唯一来源）→ `oasis7-ci plan` / `reconcile` | `schema_version = 1`；归一化至唯一 `package_capabilities` | 同树解析幂等；仅作运行时 Planner 输入（不改变生成 YAML）；相对 `policy_sha` 执行防自降义务对账 | 新旧双源重复声明、缺必填键、违反方向矩阵或未经授权缩减 `policy_sha` 既有验证义务时立即判败；缺证保守全覆盖 |
| **`ci/policy.toml`（静态投影 vs 动态路由分离）** | 仓库维护者 / `CI-Release` → `render-workflows`（仅消费 `static_topology_projection`）与 `select`（动态路由运行时读取） | `ci_version` + 镜像 `@sha256` + `static_policy_projection_sha256` | 特权与静态拓扑投影段在 PR 中仅认 `policy_sha`；普通非 Cargo 动态路由修改不改变生成工作流字节 | 非 `CI-Release` 修改特权/静态拓扑投影段由 `check-pr-boundaries.sh` 物理拒绝；未知顶层路径继续报 `UnknownInputsError` |
| **`selection.json` 物化执行契约** | `select`（`policy_sha`）→ 生成工作流 / 执行端（承接 `#7344`/`#8812`/`#8818`） | `ordinary_execution_contract`、`workspace_support_execution_contract`、逐调用 `CompileUnitIdentity` 证据账本 | 字节序确定性输出；保留普通 `Required` 与局部策略补充构建隔离（`#8663`）及容器/`host-docker` 车道隔离（`#8664`） | 执行端核验 `tested_sha`、受信环境放置（`#8818`）、联合 owner ratchet（`#8833`）与分片划分不变量；缺少逐单元覆盖证据时保留原检查不消重 |
| **双语料历史回灌材料包与对账报告** | `oasis7-ci replay`（含回灌测试侧历史格式归一器）→ 发版流水线门禁 `R4` | `ReplaySampleV1`：SHA 四元组 + 保全重放材料（固定 Git bundle/树快照与代表样本构建夹具）+ 期望义务 + 缺陷标签 | 原始 Git 输入、期望义务与证据永久可追溯；**历史输入格式归一严格放在回灌测试侧**，不滞留生产 Planner 兼容分支 | **材料缺失/无法重放/缺证一律判为 `incomplete_coverage`（覆盖未完成，绝不计入通过）**；检出覆盖缩水、车道错放或连坐立即阻断发版，并分列离线对账与真实跑测成本 |

---

## 7. 信任边界、跨版本发版准入与回滚协议（`policy_sha` vs `tested_sha`）

<a id="authority-and-release-protocol"></a>

### 7.1 非发版切片的 `policy_sha` 零信任权威（与 §4.2 五类资产矩阵严格一致）

在所有非 `CI-Release` 的 `pull_request` 事件中，门禁权威 100% 锚定 `BASE_SHA`（`policy_sha`），并严格按[第 4.2 节五类控制面资产矩阵](#foundation-package-boundary-and-permissions)执行分权：
- **日常业务切片（`Dark`/`Adapter`/`Cutover`/`Bugfix`/`Docs`）**：`check-pr-boundaries.sh` 物理拒绝触碰第 2–5 类资产（含全部 `.github/workflows/*.yml`、冻结引擎包、可编辑引擎真源及 `ci/policy.toml` 特权/静态拓扑投影段），仅允许修改第 1 类包级元数据与普通动态路由；
- **受控治理/引擎开发切片（`[Slice: Chore]` + 强制安全/CI 独立审读）**：允许按 §4.2 第 4 类与第 5 类边界维护**非生成独立工作流**（`rust-cache`、`codeql*`、`release*` 等）、**可编辑引擎源码真源**（不影响当前生产锁定的 `ci_version`）及**双向兼容最小准入层**，但**物理拒绝**触碰第 2 类冻结消费包/特权锁与第 3 类生成托管工作流（`rust.yml`、`rust-full.yml`）；
- 上述两类非发版 PR 均由 `policy_sha` 锁定的稳定引擎对 `rust.yml` / `rust-full.yml` 执行 `< 1s` `verify-workflows --check`（校验 `static_policy_projection` 未漂移）与防自降义务对账；候选侧缓存恒为只读（`save-if: false`）。

### 7.2 `[Slice: CI-Release]` 受信发版准入协议（破除新旧渲染器互锁且不让渡基线权威）

当 `[Slice: CI-Release]` 升级（或回滚）`oasis7-ci` 渲染器或 `static_topology_projection` 时，候选分支包含由目标版本 `v_target` 渲染的新 `.github/workflows/{rust,rust-full}.yml`。为避免 `v_base` 字节比对互锁且不把候选代码升格为门禁裁判，设立**驻留 `policy_sha` 的最小稳定发版准入协议**：

1. **裁判权始终留在 `policy_sha` 最小准入层**：`pr-boundary-gate.yml` 与 `select` 的发版准入检查器始终从 `policy_sha` 提取执行（纯轻量脚本，不依赖编译候选 Rust 源码，无自举循环），且 `[Slice: CI-Release]` 禁止同单修改最小准入层或 `pr-boundary-gate.yml`（防止候选篡改裁判自证）。
2. **`policy_sha` 执行按载体分派的四步零信任准入核验（迁移窗兼容回退至冻结 Python `v0.x` 基线）**：
   - **Step A（按目标载体类型校验受信清单与加密摘要绑定）**：准入层按候选目标版本载体类型 `carrier_kind`（迁移窗内支持 `"rust-cli-v1"` 与冻结基线 `"python-v0"`，直至 `v1.0.0` 约定回退窗口关闭）分派制品核验：当 `v_target` 为 `rust-cli-v1` 时，校验候选 `ci/policy.toml` 的 `ci_version = v_target`、受信镜像不可变 `@sha256` 摘要，与 `third_party/oasis7-ci/RELEASE_MANIFEST.json`（同时锁定含完整离线依赖闭包的纯文本冻结源码树摘要 `source_tree_sha256` 与容器内置静态二进制摘要 `linux_x86_64_bin_sha256`）严格一致；当迁移窗发生 `Rust -> Python v0.x` 回滚、目标载体为 `python-v0` 时，则按冻结 Python `v0.x` 受信清单校验其锁定脚本入口与基线摘要，不强制要求 Rust 专属二进制/源码字段；
   - **Step B（工作流安全与分支保护不变量静态审计，全载体通用必过）**：无论目标载体为 `rust-cli-v1` 或 `python-v0`，均由 `policy_sha` 准入层直接解析候选 `.github/workflows/{rust,rust-full}.yml` AST，强制校验外部必过检查名（`required-gate`、`explicit-full-gate`）保留、`pull_request` 下 `policy_sha = BASE_SHA` 提取逻辑未削弱、候选缓存写保护（`save-if: false`）未放开、容器非 root（`--user 1001:1001`）与 `permissions:` 最小权限天花板未突破、且无未固定 SHA 的第三方 Action；
   - **Step C（无特权隔离沙箱内的 `v_target` 制品验真与工作流确定性契约核验）**：在**禁网、无 Secrets / 无 Cache Token、工作区只读挂载、`--user 1001:1001`** 的隔离沙箱内，若 `v_target` 为 `rust-cli-v1`，在 `v_target` `@sha256` 容器内核对 `/opt/oasis7-ci/<v_target>/bin/oasis7-ci` 二进制 SHA-256 精确匹配 `linux_x86_64_bin_sha256`（由发版流水线基于精确 `source_tree_sha256` 执行 `--locked --offline` 构建产出）并运行 `oasis7-ci verify-workflows --check`（仅绑定 `static_topology_projection`）；若为迁移窗回退目标 `python-v0`，则在只读沙箱内核验候选工作流与冻结 Python `v0.x` 基线工作流契约严格一致；
   - **Step D（双语料回灌对账回执 + `candidate-full` 实证 + 独立人工审读，全载体通用必过）**：核验附带的 `R4` 双语料历史回灌 + 风险代表样本真实跑测回执及 `candidate-full`（只读缓存）通过记录，并经 `repository_health_engineer` 与安全/CI 门禁独立审读者批准后方可合入。
3. **`N <-> N-1`（含迁移窗 `Python v0.x <-> Rust 首发版本`）跨版本回滚兼容性与双向演练**：
   - 相邻版本窗口内的配置扩展须保持向后可回滚兼容（或由回滚 PR 原子回退配置锁与双工作流）；最小准入层的 `python-v0` 回退准入分支必须一直保留至 `v1.0.0` 正式封版后的约定回退窗口结束；每次 `CI-Release` 发版测试必测 **`v_base -> v_next` 升级准入** 与 **`v_next -> v_base`（含 `Rust 首发版本 -> 冻结 Python v0.x`）单 Commit `git revert` 回滚准入**。

---

## 8. 安全边界、过渡开关退场与全仓维护经济性治理

1. **容器最小权限与 Socket 物理隔离**：候选容器强制 `--user 1001:1001 --init`、`packages: read`、`contents: read`，预检确认连接 `/var/run/docker.sock` 被拒；仅可信 `main` WASM 生产者与 `policy_sha` `host_docker_targets` 授权的独立分片车道按 `#8818`/`#8664` 合同受控访问宿主 Docker。
2. **30 GB 缓存池配额守卫**：维持 `CI_CACHE_REPOSITORY_BUDGET_BYTES = 30000000000` 与 `2.5 GiB` 轮换余量，清退无 Writer 历史家族并按活跃镜像代数自动回收休眠缓存。
3. **生产过渡开关 TTL 退场与总维护成本约束**：
   - 生产引擎过渡开关必须登记 `{flag, target_version, retire_by_version, introduced_pr}`，全仓同时存活过渡开关硬上限 **`<= 3` 个**，满两个正式小版本即强制退场（历史回灌样本的老格式适配严禁滞留生产 Planner，统一收敛至回灌测试侧适配层）；
   - **以全仓完整成本与开发流转衡量真实收益**：沿用 [CI 瘦身治理四维评估矩阵][r5]的全 Runner 池口径，防止仅将算力消耗和排障等待从日常 PR 转移到引擎发版流水线；独立 Rust 引擎 Workspace 必须严控第三方依赖体积（冷自举编译 `<= 10s`），复杂度按完整迁移后的净结果评估，统一受门禁 `R6` 约束。

---

## 9. 性能目标、可行性核算与统一遥测统计口径

### 9.1 阶段指标、`v1.0.0` 拆包准出目标与长期终态权威北极星

- **长期终态权威北极星（保持不变）**：严格承接上游 [CI 分级执行 PRD](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)（`O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`）与 `#5374` 的**普通代码 PR 成功反馈 `P95 <= 10m`**，绝不削弱该长期北极星目标。
- **`#8835` `oasis7-ci v1.0.0` 独立拆包封版准出里程碑（分步渐进优化）**：考虑到标准 4-vCPU `ubuntu-24.04` Hosted Runner 上普通代码 PR 总体样本涵盖快速单包 `inline` 车道（`~8m–14m`）以及触及核心重型 Runtime / 跨平台 Windows WAL / 残余架构检查的两阶段构建加分片跑测车道（`~17m–24m`），本次 CI 独立拆包（`#8835`）将 Phase 3b 阶段参考线校准为 **`P50 <= 18m`（`1080s`）、`P90 <= 24m`（`1440s`）**，Phase 4 `v1.0.0` 封版切流准出线校准为 **`P95 <= 25m`（`1500s`）**（须同时达成 `R6` 全仓总成本/单合入代码 PR 摊销成本净下降与 `Advisory` 零误拦）；`v1.0.0` 封版后通过 `rust-architecture` 工作区缓存复用、`ordinary-cache` 源码漂移刷新与 `#9352` Runtime 单体测试拆分逐步向 `P95 <= 10m` 收敛。

| 场景分类 | 资源边界 | 阶段 / `v1.0.0` 拆包准出 / 长期北极星 | 关键路径成本拆解（可行性核算） | 验证与统计入口 | 当前状态 |
| --- | --- | --- | --- | --- | --- |
| **普通代码 PR（单包或同环模块修改，标准 Runner）** | 标准 4-vCPU `ubuntu-24.04` Hosted Runner（只读缓存） | Phase 3b：`P50 <= 18m, P90 <= 24m`<br>**`v1.0.0` 封版准出：`P95 <= 25m`（`1500s`）**<br>长期北极星：`P95 <= 10m` | 单包 `inline` 车道：`select/preflight`（`~1m`）+ 密封容器热恢复 `ordinary-workspace-v2` 与定向跑测（`~7m–12m`）≈ **`8m–14m`**；<br>重型 Runtime / 跨平台普通代码车道：`test-build-candidate` 热增量构建（`~10m–14m`）+ 分片跑测 / 并行 `rust-architecture` & Windows WAL（`~6m–9m`）+ `required-gate`（`~0.3m`）≈ **`17m–24m`**（后续经 `#9352` 与 `rust-architecture` 工作区缓存复用渐进压向 `<= 10m`） | 统一口径滚动窗口遥测（见 §9.2） | 已正式封版上线（`oasis7-ci v1.0.0` `#9558` + 5-Surface `blocking` 硬锁 `#9565` + Native/LPT 均衡 `#9602` + 过渡退场 `#9261`） |
| **底层高扇出包 / `[patch]` `vendor/*` 跨仓改动** | 标准 4-vCPU 容器构建 + 4 路 LPT 容器分片（按需 +1 `host-docker` 车道） | **受控慢路径 `<= 30m`**（消除 `50m+` 裸机全量悬崖，长期目标 `<= 22m`） | Stage 1（`~1.1m`）+ Stage 3（热缓存增量构建与产物打包 `~11m–16m`）+ Stage 4（4 分片并行跑测 `~6m–10m`）+ Stage 5（`~0.3m`）≈ **`18.4m–27.4m`** | 慢路径分层遥测与分片偏斜比（`<= 1.20`） | 已正式上线（4 分片实测 `<= 9.02m`，`#9543`/`#9602`） |
| **Tier 2 周期全量（`rust-full.yml`）** | 标准 Hosted Runner 矩阵 + 双池物理隔离 | **`<= 90m`**，时间窗争用假阴性清零 | 可信构建（`~35–45m`）+ 并行池与 `--test-threads=1` BFT 串行隔离池（`~30–40m`）+ `explicit-full-gate`（`~0.5m`）≈ **`70m–86m`** | `oasis7-ci health` 与 `verify()` 回执 | 已启用双池隔离（`#9331`） |

### 9.2 统一性能遥测统计口径与样本充足度守卫

严格对齐 [CI 分级执行 PRD 统计口径][r1] 与 GitHub Actions `workflow-runs` API 字段语义：

1. **端到端计时起止点（`created_at` 起算）**：固定从**当前 `source_sha`（PR 最新推送 `HEAD`）对应 workflow run 的创建时间 `created_at`** 起（完整涵盖启动前等待与排队，不用可能漏计启动前排队或受重跑重置的 `run_started_at`），至该 `source_sha` 最终 **`required-gate.completed_at`** 止；排队等待、执行阶段耗时与 `rerun` 分布另列展示。
2. **强制分层维度与冷暖缓存总体纳入规则**：按 ① **Runner 类型**（标准 `ubuntu-24.04` vs `oasis7-priority-linux`，时延终验仅认标准 Runner）；② **变更范围类别**（`docs-only`、`ordinary-code-pr`、`cross-workspace-full-pr`，不用纯文档稀释代码 PR 分位数）；③ **执行尝试**（`attempt=1` vs `rerun`）；④ **终态结果**（`success` vs `failure`/`cancelled`/`superseded`，失败到结论耗时单列以免早失败拉低成功 P95）；⑤ **缓存冷暖态**（`warm_hit` vs `cold_miss`）输出。**自然观测窗内的所有普通成功样本（同时包含 `warm_hit` 与任何实际发生的 `cold_miss`）均无裁剪合并计入总体成功反馈 `P95`（`v1.0.0` 封版准出 `P95 <= 25m` / 长期北极星 `P95 <= 10m`），冷暖分层仅用于归因解释，严禁剔除冷缓存运行只截取暖缓存子集；同时当连续完整自然窗口实现 `100%` 暖缓存命中（`warm_hit >= 1` 且自然 `cold_miss == 0`）时，直接满足总体样本资格（不得要求人为制造冷缓存脱靶）**。
3. **样本充足度门槛**：滚动观测窗内标准 Runner `ordinary-code-pr` 成功样本数 **`< 30` 个**时，强制标记为 `observational_only (insufficient_sample)`，仅作趋势观察，不宣称阶段或终验达标。

---

## 10. 分阶段暗发布推进路线与“未验证通过不启用”准入边界

### 10.1 三步暗发布与按子命令渐进 Rust 化铁律（未验证通过严禁启用）

所有拆分与 Rust 引擎迁移严格遵循[暗发布切片规范][r2]与[并行开发规范][r4]：**依托 Phase 1 语言中立 JSON 双语料回灌裁判，按 CLI 子命令逐个用独立 Rust Workspace 等价实现，每项子能力必须依次跨越以下三步状态机，绝不允许一次性无保护重写、边开发边启用或多能力捆绑同时切流**：

1. **Step 1 — 暗落盘默认关闭（Dark / Unwired Landing）**：Rust 子命令与适配切片合入 `main` 时一律处于**未接线或开关默认 `false` 状态**；现行已验证的生产工作流与稳定基线保持 **100% 唯一生效裁决权**，新代码不参与 `required-gate` 阻断、不写生产共享缓存、不阻塞日常业务 PR。
2. **Step 2 — 离线双语料回灌 + Hosted 旁路影子实证（Offline Replay & Non-Blocking Shadow Verification）**：在独立候选流水线跑完双语料回灌对账（`R4`，对照现行生效基线与独立义务对账器，含代表样本真实 Cargo/Hosted 容器构建跑测），并在 Hosted 环境通过**只读非阻断旁路影子对账（Shadow Diff / Advisory，零合并否决权、零缓存写入）或 `candidate-full` 受控运行**逐字段核验等价性，拿齐零漏测、零误拦、性能与总成本不恶化的实测证据。
3. **Step 3 — 单子命令/单能力最小切流与秒级回退保留（Single-Capability Gated Cutover & Kill-Switch）**：**未完整通过 Step 2 前，严禁开启对应开关或替换现行入口**；验证达标后通过**单独的最小切流 PR（`Cutover` / `CI-Release`）**逐项切换至 Rust `oasis7-ci` 对应子命令，并在至少一个稳定观测窗内保留单开关/单 Commit 秒级回退至上一稳定路径的能力，稳定确认后再退役旧 Python 过渡脚本。

### 10.2 各阶段默认暗态、启用前置验证门槛与切流/回退矩阵

| 阶段 / 拆分能力项 | 实现期合入状态（未验证前默认不启用） | 允许启用（Cutover）的硬性前置验证门槛 | 独立启用方式与秒级回退开关 |
| --- | --- | --- | --- |
| **Phase 0：设计合同定稿**（已完成） | 纯设计文档与索引；现行运行时代码 `0` 改动 | 本地 `doc-governance-check` / `check-local.py`、Hosted `required-gate` 通过并经用户审阅确认 | 合入文档后解锁 Phase 1 开发；不触碰任何运行时开关 |
| **Phase 1：冻结 Python `v0.x` 基线、语言中立双语料回灌与最小准入层** | 不重写生产脚本；语言中立 JSON 回灌对账器、精选集保全材料（含 `#8630` + 回灌侧历史格式归一）、最小准入检查器与全仓总成本基线脚本**仅离线/旁路合入**；现行生产选测与门禁 **100% 不变** | ① 永久精选集 + 最近 100-PR 样本 `100%` 可重放（`0` `incomplete_coverage`）；② 对现行 Python `v0.x` 自对账与升级/回滚仿真单测全绿；③ Phase 1 全 Runner 池总成本基线产出 | 仅挂载至候选发版验收入口作为后续 Rust 化的裁判 Oracle，对日常业务 PR 零行为变更 |
| **Phase 2：初始化独立 Rust Workspace 真源与拓扑编译/配置校验子命令** | 建立列入根 `[workspace.exclude]` 的独立 Rust Workspace、含完整离线依赖闭包的冻结快照结构、本地内容寻址二进制缓存启动器与单构建打包入口，剥离业务专属检查至 Crate `tests/`；用 Rust 强类型实现 `render-workflows` / `verify-workflows` / `validate-config`，**仅在候选分支/影子目录生成比对，不替换现行生效 `rust.yml` / `rust-full.yml`** | ① `R1` 独立 Rust Workspace 对根业务包 `0` 依赖、`0` 业务字面量且冷编译 `<= 10s`；② 双语料回灌证明相对 Python `v0.x` 选测与车道 **100% 行为等价**；③ 预烘焙 `/opt/oasis7-ci` 二进制、**宿主具备受支持 Rust/Cargo 工具链与链接器下“无预编译二进制 + 空 Cargo 缓存 + 完全禁网（`--locked --offline`）”仅凭冻结材料冷离线自举**，以及 **`Python v0.x <-> Rust 首发版本` 双向升级与回退准入**在影子小闭环完整跑通 | 由单写入者提交首个独立 `[Slice: CI-Release]` 切换至 Rust 拓扑渲染产物；异常时经 `python-v0` 兼容准入分支 1-commit `git revert` 秒级退回 `v0.x` |
| **Phase 3a：Rust `reconcile`/`check-graph` 与 `[package.metadata.ci]` 按包渐进配置** | Rust 强类型配置解析器与防降级单调图对账器暗落盘，**默认仍以现行中心配置为唯一生效源**，Rust `reconcile` 仅运行于旁路只读影子对账模式（只记录与旧权威的差异日志，不阻断 PR、不改变选测） | ① 影子窗口确认新旧归一化至同一 `package_capabilities` 零漏测、零自降验证义务；② `R4` 验证单 PR 拆包、普通路由单 PR 通过及互不冲突双包独立合入正负例全绿 | 在有限迁移窗按包渐进切换单包唯一生效源（迁完前保留未迁包旧源，迁完后删旧适配）；任一包异常可单包切回旧声明 |
| **Phase 3b：Rust `cache-identity` / `plan`、`inline` 容器化与逐调用证据编译消重** | Rust 选测规划子命令、容器路由、同源缓存 Key 派生与逐调用 `CompileUnitIdentity` 消重逻辑均置于**默认关闭（`false`）的独立子能力开关**后；Hosted 旁路运行 Rust `plan` 与生效 Python `v0.x` 实时做只读 Shadow Diff，生产仍跑原完整检查 | ① Hosted Shadow Diff 连续窗口与离线双语料回灌 `0` 漏测退化；② `R2` 冷缓存跑通与宿主车道隔离负例（`#8818`/`#8664`）全绿；③ `R3` 逐调用具名 target/Feature 闭包证据核验通过（缺证保留原检查、零连坐）且代表样本耗时达 `P50 <= 18m, P90 <= 24m` | **按子能力分单逐项开启**（先开 `inline` 容器+同源缓存配对，稳定后再切 Rust `plan`，最后单开编译消重，严禁捆绑齐开）；每步保留单开关秒级退回上一稳定路径 |
| **Phase 3c：Rust `health` 与 Tier-2 双池物理隔离** | `--test-threads=1` `serial-timing-pool` 与 Rust `oasis7-ci health` 归属识别先在 `candidate-full` 与只读观测态试运行；正式 `periodic-full` 发布资格判定维持原路径不变 | `candidate-full` 连续多轮实测确认时间窗敏感 BFT 套件（如 `wire3_*`）零争用稳定全绿、无漏跑用例且整轮墙钟 `<= 90m` | 独立切流 PR 启用 `rust-full.yml` 双池路由；保留单开关退回原池 |
| **Phase 4：纯 Rust `oasis7-ci v1.0.0` 稳态封版与日常物理只读锁**（已完成：`#9558`/`#9565`/`#9744`/`#9261`） | `check-pr-boundaries.sh` 对五类控制面的新增物理只读规则先以 **Advisory 只告警不阻断模式**在真实 PR 流上旁路试运行；待替换旧 Python 脚本及最小准入层的 `python-v0` 回退准入分支在约定回退窗内保持热备不立即物理删除 | ① `Python v0.x <-> Rust v1.0.0` 双向升级与单 Commit 回滚准入实证通过；② 标准 Runner `created_at` 全样本（无裁剪合并冷暖缓存、`warm_hit >= 1`、`>= 30` 个代码 PR）达成 **`v1.0.0` 拆包封版准出 `P95 <= 25m`（`1500s`）**（后续渐进优化至长期北极星 `P95 <= 10m`）且 `R6` 全仓总成本/摊销值与等待时长净下降；③ Advisory 试运行确认 `0` 合法业务/受控 `Chore` 误拦 | 已由 `#9558` 正式封版 `oasis7-ci v1.0.0`、`#9565` 切换 5-Surface `blocking` 硬门禁，并于零回滚观察窗期满后经 `#9744` / `#9261` 退役旧暗态开关、非阻断 `shadow` 旁路分支与零消费者切流前证据脚本（保留 `R1..R6` 硬门禁与 `python-v0` 单 PR 应急回退兼容） |
| **Post-v1.0：自适应缓存调度与 Tier-2 自动背压** | `v1.0.0` 全程保持关闭（仅保留实际缓存发布滞后与 Tier-2 `known_degraded` 只读遥测） | 待 `v1.0.0` 稳态运行后，基于真实滞后与全仓成本数据另行立项并完成影子验证后评估，严守重型 Formal 不入普通 `pr-fast` 红线 | 未经独立立项与影子验证达标，永久保持关闭 |

---

## 11. 验证设计与六道自动化防回退硬门禁（`R1..R6`）

<a id="anti-regression-hard-gates"></a>

以下 **6 道机器可证门禁（`R1..R6`）** 分别嵌入日常极速 Tier 0（`<= 45s`，零新增日常重型治理 Job）与 `oasis7-ci` 候选发版验收流水线：

1. **R1 独立 Rust Workspace 零业务依赖与全包零业务字面量门禁**：校验 `oasis7-ci` 独立 Rust Workspace 被根 `Cargo.toml` `[workspace.exclude]` 物理隔离且其 `Cargo.toml` / `Cargo.lock` 对根 Workspace 全体业务 Crate 保持 **`0` 依赖**；动态提取根 `Cargo.toml` 全体业务 package/target/目录名，对 `oasis7-ci` 全部 `*.rs` 源码（及轻量启动脚本）做词法/AST 扫描，任何业务包名、函数名或源码片段硬编码立即判红。
2. **R2 缓存读写同源配对、冷缓存保底与容器/宿主车道隔离门禁**：静态证明生成工作流中全部 `cache/restore` 与主干活跃 Writer 共享同一容器镜像角色与环境变量哈希集合；验证非 `host_docker` Linux Rust 路径（含 `inline`）100% 进预制容器且保留 `#8818`/`#8664` 宿主车道放置负例与冷缓存跑通冒烟用例。
3. **R3 基于调用单元证据的编译消重与零 Feature 连坐门禁**：断言每次 `satisfied_by` 消重与同次多包合批均具备具体具名 target `(target_kind, target_name)`、host/target 编译上下文、有效 profile、逐单元 Feature/依赖闭包及构建输入指纹的一致性证明（**缺证必须保留原独立检查，判红任何无证据消重或引发跨包 Feature Unification 连坐的合批**）；保留 `#8812`/`#8833`/`#8663` 普通 `Required` 与局部策略补充构建隔离负例，并监控常规单包改动满足 `<= 4` 条残余检查正常路径预算。
4. **R4 语言中立双语料历史真实 PR 回灌、测试侧格式归一与业务独立演进门禁（Phase 1 首要交付）**：
   - **双语料与材料保全**：**永久精选集**（含 `#8630` 等严重缺陷样本，配齐可离线复现的最小保全材料；历史输入格式归一由回灌测试侧承担，不阻碍生产过渡分支退场）+ **发版前滚动最近 100 个已合入 PR**；**任何无法重放或材料/证据缺失的样本一律记为 `incomplete_coverage`（不计入通过）**；
   - **独立义务对账、两级执行成本记录与业务独立性正负例**：同源输入下通过语言中立 JSON 契约对比稳定版与候选 Rust `oasis7-ci` 输出，由独立义务对账器核验覆盖、车道、失败传播、编译量与 `scope=full` 回退率（100% 离线对账 + 风险代表样本真实 Cargo/Hosted 构建跑测，并分列两级执行耗时与 Runner 消耗）；同时自动验证**“只改合法普通非 Cargo 路由单 PR 通过”、“两个互不冲突包各自修改配置/代码或拆包独立单 PR 合入（零前置微 PR、零 YAML 漂移、无需等待 `CI-Release`）”**正例，以及候选企图自降验证义务或逆向越界的拒绝负例。
5. **R5 五类控制面分权、静态投影 `< 1s` 防篡改与跨载体/跨版本升级回滚准入门禁**：验证日常业务切片、受控 `Chore`（维护非生成工作流/独立 Rust 引擎真源）与 `[Slice: CI-Release]` 严格符合 §4.2 与 §7.1/§7.2 权限边界；日常/受控 `Chore` PR 执行仅绑定 `static_policy_projection` 的 `< 1s` `verify-workflows --check`；每次 `CI-Release` 必测按目标载体分派的 `v_base -> v_next` 受信沙箱准入与 `v_next -> v_base` 单 Commit 回滚兼容性（**含迁移窗及 `v1.0.0` 回退窗口内的 `Python v0.x <-> Rust 首发版本/v1.0.0` 双向升级与回退演练**）。
6. **R6 开发流转、全仓完整成本与维护负担三视角棘轮（复用既有遥测回执与瘦身治理口径，零新增重型治理系统）**：在固定对比窗口内相对 Phase 1 基线持续核验三个视角：① **开发流转**：标准包演进所需额外治理前置 PR 数（目标 `0`）、业务是否等待 `CI-Release` 及引擎候选就绪至发版等待时长；② **全仓完整成本与摊销值**：按 [CI 瘦身治理全 Runner 池口径][r5]汇总同一窗口内**普通 PR + 引擎开发/发版/回灌 + 镜像与缓存 Writer + 周期 `periodic-full`/`candidate-full`** 的全部实际计费消耗（含失败、取消与重跑），同时报告**窗口总量**与**每合入普通代码 PR 摊销成本**；③ **维护负担与轻量自举预算**：持续跟踪真实缺陷拦截、自锁/环境假失败率、Tier 0 自检墙钟（`<= 45s`）、**独立 Rust `oasis7-ci` 离线冷自举编译耗时（`<= 10s`）**与唯一权威 Planner / `<= 3` 过渡开关 TTL；完整迁移后净代码量与主干纯 CI 修补提交占比（`< 2%` 作为辅助观察指标，不单独代签降本或结项）列为辅助结构诊断。

---

## 12. 架构决策记录（ADR）与残余风险

### ADR-1：采用“容器预烘焙静态二进制 + 仓内含完整离线依赖闭包的纯文本冻结快照 + `policy_sha` 最小发版准入层”，而非初期拆独立私有 Git 仓或向 Git 提交二进制
- **选择理由**：初期跨私有仓 Submodule 会引发 Token 跨仓拉取、离线沙箱与本地 `check-local.py` 断流及跨两仓升级死锁；而直接把多平台编译二进制塞进 Git 又会严重膨胀仓库历史。通过“云端预烘焙 `/opt/oasis7-ci/<ver>/bin/oasis7-ci`（`0s` 编译开销）+ 仓内纯文本锁定源码与完整传递依赖源码闭包快照配合本地内容寻址二进制缓存（热命中 `< 10ms`，具备受支持宿主工具链与链接器时冷离线单次自举 `<= 10s`）+ `policy_sha` 按载体分派的最小发版准入层”，兼得日常 PR 零手改物理隔离、零 Git 二进制膨胀与无死锁跨版本/跨载体升级回滚。
- **复核触发条件**：当 `oasis7-ci` 连续稳定运行 `>= 3` 个正式版本且出现跨仓库复用需求时，可将独立 Rust Workspace 构建源迁至独立仓库而消费契约零变更。

### ADR-2：历史真实 PR 双语料回灌与独立义务对账前置至 Phase 1，而非封版前才补测
- **选择理由**：过去一个月多次“单点优化引发新漏测或连坐退化（如 `#8630`）”证明，没有真实历史变更语料与独立义务对账保护的重构极易边修边坏；同时仅测滚动 100 个近期 PR 会让早期高价值边界缺陷随窗口滑出，而仅比对新旧 selector 输出又会把历史漏测当作正确基准固化。将语言中立的“固定精选缺陷集 + 滚动 100-PR + 独立义务对账”作为首个独立实施阶段（Phase 1），能为后续按子命令渐进 Rust 化提供可重复的黄金裁判。

### ADR-3：复用 `package_capabilities` 并强制 `policy_sha` 防自降义务对账，取代两步 `pending -> active` 枚举表
- **选择理由**：两步 `feature_policy` 静态枚举表造成大量前置微 PR 摩擦，但若完全放任候选 `Cargo.toml` 自行声明选测属性又会导致验证覆盖被静默缩减。通过将 `[package.metadata.ci]` 归一化回既有 `package_capabilities`，由 `policy_sha` 同时执行单调方向矩阵校验与既有验证义务防降级对账（缺证保守全覆盖），兼顾单 PR 合规拆包闭环与零信任覆盖完整性。

### ADR-4：`v1.0.0` 聚焦同源缓存配对与 Tier-2 双池止血，将复杂自适应缓存调度与自动背压后置
- **选择理由**：`inline` `0%` 缓存命中与 `rust-full.yml` `60.9%` 失败的首要根因分别是“裸机/容器缓存身份失配”与“4 核并发争用压垮短挂钟 BFT 用例”。先行落地确定性的同源缓存配对与 `--test-threads=1` 串行分池即可消除主矛盾；把依赖阈值调优的多维缓存刷新调度和涉及跨包影响闭包的自动背压后置为 `Post-v1.0` 独立增强（且严守重型 Formal 不入 `pr-fast`），可大幅降低 `v1.0.0` 状态机复杂度与误伤风险。

### ADR-5：采用独立隔离 Rust Workspace 实现 `oasis7-ci` 强类型 CLI，并经语言中立回灌按子命令渐进替换 Python 脚本
- **选择理由**：继续维护 6.7 万行动态 Python 控制脚本容易在复杂配置与跨工作流投影中反复出现运行期字典键遗漏与 `sys.path` 导入污染，且与团队主力技术栈割裂；但若脱离现行基线一次性从零手写重写又极易引入选测漏跑风险。通过建立**与根业务 Workspace 物理隔离的极简独立 Rust Workspace**（`serde` + 代数枚举编译期防呆、毫秒级图扫描、不与业务共用 `Cargo.lock`、不触发主工作区重型编译），并在 Phase 1 语言中立 JSON 双语料回灌 + Hosted 只读旁路 Shadow Diff 守卫下按子命令（`render-workflows` -> `reconcile` -> `cache-identity` -> `plan`/`health`）暗态验证达标后逐个切流，既获得纯 Rust 强类型单一二进制的长期稳定性，又将跨语言迁移风险限制在已验证、可按单子命令独立回退的受控切片内。

### 残余风险与缓解边界
- **底层高扇出包物理编译耦合**：即使 CI 控制面完全固化为独立 Rust 基础包，`oasis7_wasm_abi`、`oasis7_proto` 与 `oasis7_domain_types` 的源码变更在物理上仍需重编大量下游 Rust 单元。本设计通过热缓存同源配对与单 PR 无摩擦拆包将跨仓慢路径封顶在 `<= 22m`，进一步压缩编译量仍需配合业务侧底层协议 Trait/DTO 解耦（如 `#8242` / `#8398` / `#8828`）。

[r1]: ci-tiered-execution.prd.md#ci-fast-pr-periodic-full
[r2]: ../../engineering/workflow/pr-slicing-and-circuit-breaker.md
[r3]: ../../../scripts/check-local.py
[r4]: ../../engineering/workflow/parallel-decomposition.md
[r5]: ci-slimming-and-retirement-governance.md#evaluation-matrix
