# 版本化 CI 独立基础包（`oasis7-ci`）与五层防回退系统设计

- 状态：proposed target architecture（由 [#8835](https://github.com/nil-studio/oasis7/issues/8835) 跟踪按“先回灌基线、再等价封装、后性能重构”分阶段落地；在对应实施切片合入 `main` 前，现行运行合同仍以 [CI 分级执行设计](ci-tiered-execution.design.md)、[PR 快速反馈与周期完整回归设计](ci-pr-fast-and-periodic-full-design.md)、[CI 控制面通用引擎与业务策略解耦](ci-engine-and-policy-decoupling.design.md) 与 [CI 瘦身治理规范](ci-slimming-and-retirement-governance.md) 为准）
- 专业 owner：`repository_health_engineer`；涉及 `policy_sha` 受信隔离、发版准入、容器权限、架构边界矩阵或分支保护调整时须经独立审读
- 固定审读基线：`nil-studio/oasis7@5a4a9860e854c1b3eecb8e18925b3891cb373bf0`（30 天演进审计窗口：`89be6f27..32decad7`，并衔接 `#8646` 已合入防回退基线 `#8812`/`#8818`/`#8833` @ `038b021f`；统计数据待后续 Phase 1 回灌工具链独立复算留证）
- 上游要求：[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)、[由单一真源生成工作流与防漂移校验](ci-tiered-execution.prd.md#ci-generated-contract-jobs)、[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs)、[可信工作区缓存与分层产物](ci-tiered-execution.prd.md#ci-formal-process)、[工程遥测观测](ci-tiered-execution.prd.md#engineering-telemetry)、[架构边界检查](../../engineering/rust-governance/rust-engineering-contracts.prd.md#req-rust-002)
- 通用流程权威：[开发流程规范](../../engineering/workflow/source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](../../engineering/workflow/pr-slicing-and-circuit-breaker.md)、[testing-manual.md](../../../testing-manual.md)

## 1. 问题、目标与非目标

### 1.1 问题与实测基线

在 `2026-11-08` 至 `2026-12-08` 的 30 天窗口内，主干 `2,322` 次合入提交中有 **`1,113` 次（`47.9%`）** 触及 CI 核心文件，其中不含任何 `crates/**/*.rs` 业务源码变更的**纯 CI / 治理 / 前置准入提交达 `979` 次（`42.2%`）**；全仓 CI 资产膨胀至 **`307` 个文件、`172,063` 行**（核心 CI 文件数在 30 天内增长 `+86.6%`，是同期 Rust `.rs` 文件增速 `+14.0%` 的 `6.2` 倍）。尽管持续投入局部优化，生产运行仍反复退化：

| 诊断维度 | 观测基线（`89be6f27..32decad7`） | 结构性退化根因 |
| --- | --- | --- |
| **关键路径漂移与局部优化互斥** | 抽样 59 次标准 Runner 成功 PR 的端到端墙钟 **`P50 = 17.9m`、`P75 = 21.0m`、`P90 = 27.5m`、`Max = 63.2m`**；其中 **`62.7%`（`37/59`）** 的收尾瓶颈为 `rust-architecture`（`P50 = 14.6m`、`P90 = 19.6m`） | `71.1%` 的 PR 走 `ordinary_execution == "inline"` 省去打包，但 [`scripts/plan-rust-required-scope.py`](../../../scripts/plan-rust-required-scope.py) 的 `ordinary-targets v2/v4/v5/v6` 排除 `inline`，迫使 [`scripts/cargo-dev-architecture.py`](../../../scripts/cargo-dev-architecture.py) 回退串行跑 21~89 次无工作区缓存的 `cargo check` |
| **跨环境缓存断流与节流滞后** | 占 `71.1%` PR 的 `inline` 模式对 `ordinary-workspace-v1` **命中率为 `0%`**，裸机冷装工具链并解压已退役 Writer 的 `2.79 GB` `ci-shared-native-trusted-v4`；两阶段构建 PR（`20.3%`）虽命中缓存，[`oasis7-test-build-candidate`](../../../.github/workflows/_reusable-rust-ordinary-builds.yml) 仍需 **`P50 = 18.2m`** | [`.github/workflows/rust.yml`](../../../.github/workflows/rust.yml) 将 `inline` 排除在预制容器外且混入裸机 `PKG_CONFIG_PATH`，致缓存 Key 与容器 Writer 失配；主干固定冷却与受限写条件使 `ordinary-workspace-v1` 常落后 `50+` 提交；[`scripts/ci-release-web-image.py`](../../../scripts/ci-release-web-image.py) 因非编译器输入差异自锁 `web-wasm-cache`（失败率 `36%`） |
| **精确快照门禁催生微 PR 循环** | [`scripts/ci-required-scope.json`](../../../scripts/ci-required-scope.json)（`4,037L`）30 天被改 `325` 次，[`scripts/cargo-dev-architecture.json`](../../../scripts/cargo-dev-architecture.json) 长至 `3,308L`；每拆一个子包需连发 3~6 个 `Pre-admit` / `Register` / `Retire` 过渡微 PR | `evaluate_feature_policy` 枚举全仓内部 Feature/依赖边并强制两步 `pending -> active` 过渡；全文件 64 位 SHA-256 锚点与集中式大 JSON 使正常解耦重构频繁触发 `scope=full` |
| **周期全量并发争用与双工作流复制税** | [`.github/workflows/rust-full.yml`](../../../.github/workflows/rust-full.yml) 抽样 23 次完成运行失败 14 次（**`60.9%` 失败率**）；`rust.yml`（`4,752L`）与 `rust-full.yml`（`4,737L`）重复手写约 `4,200` 行同名 Job，`selection.json` 累积 `30+` 个 `*_version` 开关 | 时间窗敏感多节点 BFT 用例在 `full-regression` 4 核高并发争用下超时 panic；CI 控制面缺乏版本封版、真实历史 PR 回灌发版门禁与复杂度棘轮，修补复杂度在脚本间持续搬家 |

### 1.2 设计目标

1. **先建“固定精选集 + 发版前滚动 100-PR”双语料历史回灌与独立义务对账底座**：在实施任何性能或配置切流前，先冻结现行稳定 `v0.x` 基线，建立由**永不滚出的固定精选/高风险回归 PR 集（如 `#8630`）+ 发版前最近 100 个真实已合入 PR** 组成的发版回灌门禁，以**独立义务对账器**（而非单纯新旧输出相等或历史绿灯假定）验证覆盖完备性、容器/宿主车道、编译量与 `scope=full` 比例。
2. **产品化版本锁定、四类控制面精确分权与受控跨版本准入（`oasis7-ci@vX.Y.Z`）**：将零业务标识的 CI 引擎收敛为双态同源版本包，明确划分**冻结引擎包、最小稳定发版准入层、编译生成 Rust 工作流、非生成独立治理/发布工作流、声明式业务配置**的权责与保护范围；由 `policy_sha` 最小发版准入层无死锁承接 `[Slice: CI-Release]` 升级与 `N -> N-1` 一键回滚。
3. **单一拓扑编译双 Rust 工作流与控制面复杂度棘轮**：由 `oasis7-ci render-workflows` 从唯一 DAG 规范确定性编译只读 `rust.yml` 与 `rust-full.yml`（吸收 `#8240`），配套过渡开关 TTL（`<= 3`）与零额外重型 Job 的代码净量/耗时/Runner 成本棘轮 `R6`。
4. **承接既有隔离棘轮的全模式容器化、精确编译身份去重与同源缓存配对**：无损保留 `#8812` / `#8818` / `#8833` 已合入隔离棘轮及 `#8663` / `#8664` 合同；非 `host_docker` Linux Rust（含 `inline`）100% 进预制容器并与容器 Writer 同函数派生缓存 Key；按完整解析后的 `CompileUnitIdentity` 与义务包含关系跨 Job 去重（严禁 Feature Unification 连坐），先达成 Phase 3 阶段指标 **`P50 <= 8m`、`P90 <= 12m`**，最终收敛并锁死上游 PRD / `#5374` **普通 PR `P95 <= 10m`** 权威目标。
5. **复用 `package_capabilities` 的去中心化配置（禁自降验证义务）与 Tier-2 分池止血**：`crates/*/Cargo.toml` `[package.metadata.ci]` 直接编译汇入既有 `package_capabilities` 与物化执行契约（不建平行注册表，候选修改不得自行缩减基线验证义务，合规新增/拆包 1 PR 完成）；`v1.0.0` 落地 Tier-2 时间窗串行分池与只读失败归属观测，将复杂自适应缓存调度与自动 PR 背压解耦为 `Post-v1.0` 独立增强。

### 1.3 非目标（Non-Goals）

- **初期不采用跨私有 Git 仓 Submodule 或远程私有 Action 载体**：避免跨仓 Token 权限、离线沙箱网络限制、本地 [`scripts/check-local.py`](../../../scripts/check-local.py) 断流及跨两仓同步死锁。
- **不重造平行选择器或削弱 `policy_sha` 零信任边界**：复用 `#7344` / `#7471` `package_capabilities` 与 `#8646`（`#8812` / `#8818` / `#8833` / `#8663` / `#8664`）已建立的隔离合同；候选分支严禁自授边界豁免、`host_docker` 特权、跨分支写缓存或自降必跑测试覆盖。
- **不放松既有性能与分层终验合同**：不以阶段性 `P50/P90` 指标替代 PRD 普通 PR `P95 <= 10m` 终极要求；不把重型 Formal / 超长分布式套件塞回普通 `pr-fast`；不改变 `required-gate`、`Slice, Scope-Lock & Architecture Ring Gate` 及 `oasis7.ci-full-result/v1` 外部契约名。

---

## 2. 上游约束、相关角色与需求承接

- **专业 owner 与协同审读**：`repository_health_engineer` 负责 `oasis7-ci` 基础包、双语料回灌对账、拓扑编译器与缓存/遥测闭环；`security_engineer` 与独立架构审读者核对 `policy_sha` 发版准入协议、容器非 root 隔离及架构边界方向矩阵；各业务 Crate owner 仅维护本包 `[package.metadata.ci]` 与包内集成测试。

### 2.1 需求承接与分配表

<a id="requirements-traceability-matrix"></a>

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [全模式容器与精确编译身份去重](#hermetic-container-and-compile-dedup) | 承接 `#8812`/`#8818`/`#8833` 与 `#8663`/`#8664`，统一非宿主 Docker Linux Rust 任务进入预制容器，基于完整解析后 `CompileUnitIdentity` 跨 Job 去重且零 Feature 连坐，支撑阶段 `P50 <= 8m, P90 <= 12m` 与终态普通 PR `P95 <= 10m` | 防回退门禁 `R2`/`R3` 单测（承接 [`scripts/tests/plan-rust-required-scope.test.py`](../../../scripts/tests/plan-rust-required-scope.test.py)、[`scripts/tests/cargo-dev-architecture-tiering.test.py`](../../../scripts/tests/cargo-dev-architecture-tiering.test.py)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 统一口径 Hosted 遥测 | 产品适用性：N/A；reason=纯 CI 容器执行与编译身份去重调度，不涉及游戏逻辑或玩家协议；scope=`oasis7-ci` 规划与执行内核。当前为设计合同，Hosted `P95 <= 10m` 待 Phase 3/4 实测签收 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [Tier-2 分池止血与分层背压演进](#tier2-isolation-and-targeted-backpressure) | `v1.0.0` 将时间窗敏感多节点 BFT 测试隔离至 `--test-threads=1` 串行池并建立只读失败归属识别与 `candidate-full` 复用；自动背压作为 `Post-v1.0` 独立增强且严守重型 Formal 不入普通 `pr-fast` | 全量分池与健康归属单测（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`scripts/tests/plan-rust-required-scope.test.py`](../../../scripts/tests/plan-rust-required-scope.test.py)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 周期全量观察 | 产品适用性：N/A；reason=Tier-2 周期回归并发隔离与健康归属治理，不改变游戏状态机；scope=`rust-full.yml` 双池执行与 `oasis7-ci health` |
| Trace refs: `O7-REQ-7d1dab3c-451e-4915-bf76-5bd28c117371`；[生成托管工作流与防漂移](ci-tiered-execution.prd.md#ci-generated-contract-jobs) | [单一拓扑规范编译生成双工作流](#single-topology-workflow-compiler) | 由唯一声明式 DAG 拓扑规范确定性编译产出只读 `rust.yml` 与 `rust-full.yml`（吸收 `#8240`），日常 PR Tier 0 `< 1s` 字节级防漂移，`CI-Release` 走 `policy_sha` 受信发版准入校验 | `oasis7-ci verify-workflows`、跨版本渲染准入与投影对称单测（承接 [`scripts/tests/ci-workflow.test.py`](../../../scripts/tests/ci-workflow.test.py)） | 产品适用性：N/A；reason=GitHub Actions Rust 双工作流编译生成与防漂移治理；scope=`oasis7-ci` 拓扑编译器与 `.github/workflows/{rust,rust-full}.yml` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [四类控制面所有权与物理分权矩阵](#foundation-package-boundary-and-permissions) | 保持全树未知路径 fail-closed；精确划分冻结引擎包、最小稳定发版准入层、生成 Rust 工作流、非生成独立治理工作流与声明式配置的读写边界及全包 0 业务字面量红线 `R1` | 切片分权拒绝与动态 `Cargo.toml` AST 零业务标识扫描单测（承接 [`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)） | 产品适用性：N/A；reason=仓库 CI 控制面分层所有权与 PR 切片边界门禁；scope=`third_party/oasis7-ci`、`.github/workflows/*`、`ci/policy.toml` 与 `check-pr-boundaries.sh` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [受信发版准入、双语料回灌与回滚协议](#authority-and-release-protocol) | 由 `policy_sha` 最小稳定准入层校验 `CI-Release` 双态摘要、信任不变量与沙箱重渲染自洽（避免新旧渲染器互锁且不让渡基线权威），前置执行固定精选集 + 滚动 100-PR 独立义务对账回灌与 `N <-> N-1` 升级/回滚验证 | 跨版本升级/回滚准入、双语料回灌与独立义务对账套件（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)） | 产品适用性：N/A；reason=CI 基础包受信发版准入、历史 PR 回灌对账与回滚协议；scope=`/opt/oasis7-ci`、`third_party/oasis7-ci`、最小准入层与 `[Slice: CI-Release]` |
| Trace refs: `O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7`；[可信工作区缓存与分层产物](ci-tiered-execution.prd.md#ci-formal-process) | [配对自证缓存层与受控刷新治理](#paired-and-invalidation-driven-cache) | 建立单一缓存家族注册表使读写同函数派生 Key、清退无 Writer 僵尸缓存并保证冷缓存正确性；刷新调度配套单飞、请求合并、资源预算与实际发布滞后度量 | 防回退门禁 `R2`（静态缓存读写配对校验）与缓存预算/单飞单测（承接 [`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 实际发布滞后监控 | 产品适用性：N/A；reason=GitHub Actions 20 GB 缓存池同源配对与刷新预算控制；scope=`oasis7-ci` 缓存子系统与主干 Writer |
| Trace refs: `O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84`；[REQ-RUST-002 架构边界可检查](../../engineering/rust-governance/rust-engineering-contracts.prd.md#req-rust-002) | [复用能力模型的单调图与防降级配置](#monotonic-graph-governance-and-config) | `[package.metadata.ci]` 直接编译汇入既有 `package_capabilities`（零平行注册表）；`policy_sha` 强制单调方向矩阵、禁区闭包与**不自降既有验证义务**对账，未知/缺证保守全覆盖，合规新增/拆包 1 PR 完成 | 单 PR 演进仿真、防自降义务对账与逆向越界拒绝单测（承接 [`scripts/tests/cargo-dev-architecture.test.py`](../../../scripts/tests/cargo-dev-architecture.test.py)、[`scripts/tests/cargo-dev-architecture-features.test.py`](../../../scripts/tests/cargo-dev-architecture-features.test.py)） | 产品适用性：N/A；reason=Workspace 编译依赖方向、Feature 闭包与选测义务防降级门禁；scope=`[package.metadata.ci]`、`package_capabilities` 与 `oasis7-ci` 图检查器 |
| Trace refs: `O7-REQ-7a766dd0-5264-4caf-9dfb-60643ca5faf6`；[工程遥测观测](ci-tiered-execution.prd.md#engineering-telemetry) | [六道防回退硬门禁与复杂度/遥测棘轮](#anti-regression-hard-gates) | 按统一统计口径观测排队至 `required-gate` 终态耗时、缓存实际发布滞后与样本充足度，并在发版测试内嵌手写代码净量、过渡分支与 Runner 成本棘轮 `R6`（不新增重型治理 Job） | 遥测分层口径与复杂度棘轮单测（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)）与 [CI 实施与验证手册](ci-execution-validation.manual.md) 滚动健康报告 | 产品适用性：N/A；reason=研发流水线统一口径性能遥测与控制面复杂度棘轮；scope=CI 发版门禁与遥测哨兵 |

---

## 3. 当前状态、目标状态与差距

| 架构维度 | 当前状态（基线 `5a4a9860` / `038b021f`） | 目标状态（`oasis7-ci` 稳态） | 核心差距与阶段承接 |
| --- | --- | --- | --- |
| **发版回归基准与回灌门禁** | 7.7 万行合成单测散落 `scripts/tests/`，随日常控制改动同仓陪跑；缺乏跨历史真实 PR 的系统性回灌与独立义务对账基准 | 冻结稳定 `v0.x` 基线，建立**固定精选高风险/广覆盖 PR 集（如 `#8630`，永不滚出）+ 发版前滚动 100-PR 集**双语料回灌与独立义务对账门禁 `R4` | **最高优先级前置**：在任何重构前先行落地双语料回灌与最小发版准入层（Phase 1） |
| **控制面封装、分权与发版协议** | 107 个控制脚本（`67.2k` 行）散落 `scripts/`；日常 `[Slice: Chore]` 可混改规划器与工作流；缺乏新旧渲染器升级/回滚准入协议 | 引擎封装为双态同源 `oasis7-ci@vX.Y.Z`；四类控制面精确分权，`policy_sha` 最小准入层无互锁校验 `CI-Release` 升级与 `N <-> N-1` 回滚，并受 `R6` 复杂度棘轮约束 | Phase 2 完成行为等价封装、业务测试归位与单一拓扑生成；Phase 4 完成 `v1.0.0` 升级/回滚演练与只读锁 |
| **工作流双文件同步与版本开关** | `rust.yml` 与 `rust-full.yml` 手写同步 ~4,200 行重复 YAML；`selection.json` 累积 `30+` 个历史 `*_version` 分支 | 单一 DAG 拓扑规范确定性编译生成 `rust.yml` 与 `rust-full.yml`（吸收 `#8240`）；活跃过渡开关上限 `<= 3` 并设双版本 TTL 退场 | 在 Phase 1 回灌等价保护下落地拓扑编译器并分批退场旧版本分支（Phase 2 / Phase 4） |
| **业务配置与架构/选测义务治理** | `ci-required-scope.json`（`4,037L`）与 `cargo-dev-architecture.json`（`3,308L`）集中抢锁；`evaluate_feature_policy` 强制两步 `pending -> active` 微 PR | `[package.metadata.ci]` 直接编译汇入既有 `package_capabilities`（零平行注册表）；`policy_sha` 校验单调边界矩阵与**不自降验证义务**对账，合规新增/拆包 1 PR 闭环 | 复用 `#7344` `package_capabilities`，在回灌门禁保护下切换单调图与防降级对账（Phase 3） |
| **容器底座与编译身份去重** | `#8812`/`#8818`/`#8833` 已合入消费端隔离棘轮，`#8663`/`#8664` 跟进发射端隔离；`inline`（`71.1%` PR）仍跑裸机且 `rust-architecture` 重复编译成 `62.7%` PR 最慢瓶颈 | 保留 `#8812`/`#8818`/`#8833`/`#8663`/`#8664` 全部隔离合同；`inline` 进统一预制容器；按完整 `CompileUnitIdentity` 跨 Job 去重且零 Feature Unification 连坐 | 共享控制面单写入者按序落地 `inline` 容器化与精确身份去重（Phase 3） |
| **缓存同源配对与刷新控制** | `inline` 对 `ordinary-workspace-v1` `0%` 命中并解压 `2.79 GB` 退役 `v4` 僵尸缓存；`web-wasm-cache` 因非编译器差异自锁；缓存滞后按触发而非实际发布度量 | 读写同函数派生 Key、清退僵尸缓存、镜像 ABI 预检并保证冷缓存正确性；多维刷新配套单飞、请求合并、预算上限与实际发布滞后统计 | Phase 3 落地同源配对与基础保鲜；复杂自适应刷新调度作为 `Post-v1.0` 独立量测增强 |
| **周期全量分池与失败背压** | `rust-full.yml` 混跑争抢 4 核致时间窗敏感 BFT 用例超时（失败率 `60.9%`） | `v1.0.0` 拆出 `--test-threads=1` 时间窗串行隔离池并建立只读失败归属识别（复用 `candidate-full`）；自动 PR 背压后置且严守重型 Formal 不入 `pr-fast` | Phase 3 落地双池物理隔离与只读健康归属观测；自动背压列为 `Post-v1.0` 独立增强 |

---

## 4. 边界与结构：`oasis7-ci` 产品化隔离与四类控制面所有权

<a id="foundation-package-boundary-and-permissions"></a>

### 4.1 三层逻辑结构与双态同源交付载体

```mermaid
flowchart TD
    subgraph Boot["L0 最小稳定发版准入与受信启动层 (驻留 policy_sha — 跨版本前后兼容)"]
        ADM["check-pr-boundaries.sh + run-ci-authority-python.py\n(日常切片只读拦截 / CI-Release 双态摘要+信任不变量+沙箱重渲染准入)"]
    end

    subgraph Pkg["L1 独立版本化基础包 oasis7-ci (vX.Y.Z — 0 业务字面量 / 双态 SHA-256 同源)"]
        WFC["拓扑编译器: render-workflows / verify-workflows\n(单一 Rust DAG 拓扑 -> 只读 rust.yml + rust-full.yml)"]
        PLN["受信规划、义务对账与单调图内核: plan / check-graph / reconcile\n(复用 package_capabilities + 防自降义务对账 + CompileUnitIdentity)"]
        EXE["统一容器执行与缓存/健康内核: build / test / cache / health\n(承接 #8812/#8818/#8833 隔离棘轮 + 同源缓存配对 + Tier-2 双池与只读归属)"]
        REL["独立发版验收套件 (发版流水线运行)\n固定精选缺陷/广覆盖 PR 集 + 发版前滚动 100-PR 回灌 + 7.7 万行引擎单测"]
    end

    subgraph Cfg["L2 声明式业务配置面 (Schema 校验 + policy_sha 防自降义务对账)"]
        META["包级就近声明: crates/*/Cargo.toml [package.metadata.ci]\n(编译映射至 package_capabilities — 拆包零中心冲突，未知/缺证保守覆盖)"]
        POL["极简中心策略锁: ci/policy.toml (<250 行)\n(锁定 ci_version + 镜像 @sha256、方向矩阵禁区、host_docker 白名单、非 Cargo 路由)"]
    end

    subgraph Wf["L3 工作流层 (明确区分生成托管与非生成治理工作流)"]
        GEN[".github/workflows/{rust,rust-full}.yml (@generated 只读产物)"]
        GOV["非生成独立工作流: pr-boundary-gate / rust-cache / codeql / release\n(日常业务 PR 物理禁改；仅受控治理切片经独立评审维护)"]
    end

    ADM --> Pkg
    META --> PLN
    POL --> WFC
    POL --> PLN
    WFC --> GEN
    GEN --> EXE
    PLN --> EXE
```

1. **双态同源交付载体（Cloud-Baked + Frozen Local Bundle）**：
   - **引擎源码与发版资产**：`oasis7-ci` 引擎源码及 7.7 万行引擎单测、双语料回灌套件独立于日常业务编译面维护；每次发版产出唯一版本号 `vX.Y.Z` 与树摘要 `RELEASE_MANIFEST.json`。
   - **云端容器内置态**：正式发布的 `oasis7-ci@vX.Y.Z` 固化于预构建镜像（`ci-runtime`、`ci-rust-build`、`ci-rust-ordinary-builder`、`ci-rust-full-regression`）只读路径 `/opt/oasis7-ci/<version>/`，随镜像 `@sha256` 锁定，启动零源码检出依赖。
   - **本地离线冻结态**：同一发版产物同步落盘仓内只读冻结目录 `third_party/oasis7-ci/`（仅含标准库 Python 运行字节、`RELEASE_MANIFEST.json` 及轻量消费端契约冒烟测试，不含 7.7 万行内部单测），供本地 [`scripts/check-local.py`](../../../scripts/check-local.py) 离线运行完全一致的规划与校验算法。
2. **业务专属断言归位原则**：凡绑定具体业务模块源码片段或特定补丁包语义的检查（如 `cargo-dev-architecture.py` 内 `_RUNTIME_SEED_REFERENCES` 及 `scripts/ci-prepare-linux-gateway-{rustls,h2}-fixtures.py`），迁回对应业务 Crate `tests/`，随普通受影响包增量跑测。

### 4.2 四类控制面资产所有权与切片保护矩阵

为消除“所有 workflow 禁改”与“拓扑器仅生成两个 Rust workflow”的边界歧义，全仓控制面资产精确划分为以下五类准入域：

| 控制面资产分类与精确路径 | Owner | 日常业务切片（`Dark`/`Adapter`/`Cutover`/`Bugfix`/`Docs`） | 受控治理切片（`Chore` + 强制安全/CI 独立审读） | 引擎发版切片（`CI-Release` + 双语料回灌 + 独评） | 强制校验机制 |
| --- | --- | --- | --- | --- | --- |
| **1. 包级与普通路由声明配置**：`crates/*/Cargo.toml` `[package.metadata.ci]`、`ci/policy.toml` 非特权路由段 | 各业务 Crate owner / `repository_health_engineer` | **允许**（受 `policy_sha` 防自降验证义务对账约束） | 允许 | 允许 | `oasis7-ci validate-config` + `policy_sha` 义务对账 |
| **2. 冻结引擎包与中心版本/特权锁**：`third_party/oasis7-ci/**`、`docker/ci-base/**`、`ci/policy.toml` 特权段（`ci_version`、镜像 `@sha256`、`host_docker_targets`、`boundary_exemptions`） | `repository_health_engineer` | **物理拒绝** | **物理拒绝**（禁止用日常 `Chore` 给引擎打零散补丁） | **允许**（整包版本切换或 `N -> N-1` 原子回滚） | `check-pr-boundaries.sh` + `policy_sha` 发版准入层 |
| **3. 编译生成托管工作流**：`.github/workflows/rust.yml`、`.github/workflows/rust-full.yml`（及由拓扑器同源生成的内聚子模板） | `oasis7-ci` 拓扑编译器 | **物理拒绝** | **物理拒绝**（严禁手工编辑任何 YAML 行） | **仅允许 `render-workflows` 确定性渲染产物** | `check-pr-boundaries.sh` + §7.2 发版重渲染准入 |
| **4. 非生成独立治理/缓存/安全/发版工作流**：`.github/workflows/{pr-boundary-gate,rust-cache,codeql*,release*,command-center,*}.yml` | `repository_health_engineer` / `security_engineer` | **物理拒绝** | **允许**（不属于 Rust 双工作流编译器生成面；变更须经安全/CI 门禁独立评审） | 按需同步（仅限镜像摘要常量引用更新） | `check-pr-boundaries.sh` 切片路径门禁 + 独立评审规则 |
| **5. 最小稳定启动与发版准入层**：`scripts/run-ci-authority-python.py`、`scripts/check-pr-boundaries.sh` | `repository_health_engineer` + `security_engineer` | **物理拒绝** | **仅限跨版本兼容准入维护**（必须保持对 `v_base` 与 `v_next` 双向兼容并配升级/回滚单测） | **物理拒绝与引擎同单混改**（防候选分支篡改准入裁判自证） | `policy_sha` 只读权威执行 + 双向兼容契约测试 |

---

## 5. 五大核心技术支柱与关键运行流程

<a id="single-topology-workflow-compiler"></a>

### 5.1 支柱一：单一拓扑规范编译生成双 Rust 工作流

1. **单一声明式 DAG 模型（吸收 `#8240`）**：在 `oasis7-ci` 内以纯数据结构定义唯一五阶段 Rust 验证拓扑（Stage 1 `admission/select/fast-preflight` -> Stage 2 `baseline/graph-governance` -> Stage 3 `compile-and-artifact-build` -> Stage 4 `sharded-execution` -> Stage 5 `gate-and-receipt`），通过 Profile 描述符确定性编译生成只读 `rust.yml`（`pr-fast` / `main-fast` -> `required-gate`）与 `rust-full.yml`（`periodic-full` / `candidate-full` -> `explicit-full-gate`）。
2. **结构性不变量一次编译保证**：`workflow-plan` 与 `&validate-complete-selection` 双处投影白名单、预制容器镜像 `@sha256`、缓存恢复条件配对及跨工作流超时单调性（同名 Job `timeout_full >= timeout_pr` 且 `inner_deadline < step_timeout < job_timeout`）均由编译器同源生成，消除 ~4,200 行重复手写 YAML 与投影漏改。
3. **区分日常切片与发版切片的防漂移校验**：生成文件首部嵌入 `# @generated by oasis7-ci <version> topology=<sha256> policy=<sha256>`。在**非 `CI-Release` 日常 PR** 中，Tier 0 使用 `policy_sha` 引擎执行 `verify-workflows --check`（`< 1s` 字节级精确匹配）；在 **`[Slice: CI-Release]` 升版/回滚 PR** 中，则按[第 7.2 节受信发版准入协议](#authority-and-release-protocol)执行信任不变量核验与 `v_next` 沙箱确定性重渲染核验，彻底避免新旧渲染器字节互锁。

<a id="hermetic-container-and-compile-dedup"></a>

### 5.2 支柱二：全模式密封容器化与精确 `CompileUnitIdentity` 编译去重

1. **承接 `#8646`（`#8812`/`#8818`/`#8833` 及 `#8663`/`#8664`）的环境与车道隔离**：
   - 无损保留已合入的 `#8812`（原生构建与产物检查受信策略隔离）、`#8818`（原生产物投递受信环境放置校验）与 `#8833`（隔离与投递联合归属棘轮），并与 `#8663`（局部测试策略补充构建与普通 `Required` 编译身份隔离）、`#8664`（按真实宿主 Docker 需求精确隔离 native 分片车道）直接衔接。
   - 非 `host_docker` Linux Rust 任务（无论 `inline` 还是 `artifact-v2`）**100% 运行于统一工具链指纹预制容器**（无 `/var/run/docker.sock`、`--user 1001:1001`）；仅 `policy_sha` 显式授权的宿主 Docker 测试目标路由至独立 `host-docker` 车道。
2. **基于完整解析后 `CompileUnitIdentity` 与义务包含关系的去重（严禁简化臆断或 Feature 连坐）**：
   - **完整编译身份（`CompileUnitIdentity`）**：去重判定禁止仅比较表层 `(package, target, default_features, features, mode)` 参数，必须对齐由 `cargo metadata --filter-platform` 解析出的真实编译单元身份：
     `CompileUnitIdentity = (package_id, target_kind_set, target_triple, cargo_profile, resolved_feature_closure_sha256, cfg_and_rustflags_sha256, build_env_inputs_sha256, toolchain_image_digest)`
   - **严格的验证义务包含条件（Subsumption Proof）**：不能无条件假定 `cargo clippy` 恒为一切 `cargo check` 的超集——仅当先验/并行 Job（`rust-baseline` 或 `oasis7-required` 的 `inline`/`artifact-v2` 编译步）在**完全相同的 `target_kind_set`（如 `lib` vs `--all-targets`）、相同的 `resolved_feature_closure_sha256`、相同的 `cfg_and_rustflags_sha256` 与 `cargo_profile`** 下执行并校验成功时，才可将对应架构检查编译义务标记为 `satisfied_by = "<job>"`；测试二进制产物需求或特殊宏/lint flag 差异不得被错误消去。
   - **零 Feature Unification 连坐合批规则**：Stage 2 先在 `< 20s` 内跑完全图 `cargo metadata` / `cargo tree` 禁区闭包与词法扫描；对 `rust-architecture` 残余未覆盖的正交 Profile（如 `--no-default-features` `lightweight`），**仅允许将放入同一次多包 `cargo check` 调用后工作区 Feature Unification 不会改变任一包 `resolved_feature_closure_sha256` 的等价类合批**，严禁把局部测试策略补充 feature 或非 owner full feature 混入合批引发连坐重编（保留 `#8646`/`#8663` 隔离不变量）。
   - **正常路径预算 vs 必要义务兜底边界**：`pr-fast` 单模块常规改动下 `rust-architecture` 残余 `cargo check` 命令数 `<= 4` 条、墙钟 `<= 3m` 为**正常路径性能预算棘轮**（用于阻断无界枚举膨胀），**绝不截断**跨多环真实受影响义务或未知/缺证时的保守回退覆盖。

<a id="paired-and-invalidation-driven-cache"></a>

### 5.3 支柱三：配对自证缓存层、冷缓存保底与受控刷新治理

1. **单一缓存家族注册表与冷缓存正确性保底（`v1.0.0` 必选底座）**：
   - 在 `oasis7-ci` 内集中定义缓存家族 `(family_id, writer_workflow, writer_job, image_role, hashed_env_keys, max_bytes)`，读写两端调用同一 `cache-identity` 纯函数生成 Key，使容器化后的 `inline` 与 `artifact-v2` 100% 对齐 `ordinary-workspace-v1` 并物理清退无活跃 Writer 的 `ci-shared-native-trusted-v4`（释放约 `2.73 GiB` 预算）。
   - 容器工具链预检仅绑定编译器与二进制工具 ABI 指纹（`rustc -vV`、`wasm-bindgen --version`、`trunk --version`、`node -v`），解除非编译器脚本变更导致的 `web-wasm-cache` 预检自锁。
   - **冷缓存正确性不变量**：缓存仅作加速层；`cache-miss` 或缓存损坏淘汰时工作流必须能依赖容器内置工具链确定性跑通（仅耗时增加，严禁因冷缓存报门禁错误或因命中旧缓存掩盖真实编译失败）。
2. **缓存刷新单飞、预算与待量测参数边界（复杂调度后置）**：
   - 主干缓存刷新必须具备 **Writer 单飞互斥（concurrency single-flight）与并发请求合并（coalescing）**（主干连续合入时合并为最新 HEAD 的单次刷新，不排队风暴）及**每日缓存构建 Runner 分钟预算上限**。
   - 遥测统一统计**缓存实际发布完成时刻相对候选 PR base 的提交滞后（actual published commit lag）**，而非仅看触发时刻。诸如 `commits_since_published_cache >= N_commits`（初始候选值 `15`）或 `invalidated_downstream_crates >= N_crates`（初始候选值 `12`）的多维触发阈值属于**待生产遥测量测校准的运营参数（tunable parameters）**，不写死为永久硬合同；复杂自适应缓存调度列为 `Post-v1.0` 独立增强。

<a id="monotonic-graph-governance-and-config"></a>

### 5.4 支柱四：复用 `package_capabilities` 的单调图与防降级声明式配置

1. **复用既有 `package_capabilities` 与物化执行合同（零平行注册表）**：
   - 各包 `crates/<pkg>/Cargo.toml` 中的 `[package.metadata.ci]`（声明 `ring`、`domains`、`required_wasm`、`boundary_role` 等非特权描述）作为前端就近书写语法，由 `oasis7-ci` 直接编译归一化为 [#7344 既有 `package_capabilities` 模型](ci-engine-and-policy-decoupling.design.md#capability-schema-contract) 并产出既有的 `ordinary_execution_contract` 与 `workspace_support_execution_contract`，**绝不发明第二套平行能力注册表或第二套选择器**。
   - 中心 `ci/policy.toml`（`< 250L`）仅保留 `ci_version` + 镜像 `@sha256`、[架构方向矩阵](../../engineering/rust-governance/rust-engineering-contracts.design.md#boundary-matrix)禁区规则、`host_docker_targets` 特权白名单及非 Cargo 顶层路径路由。
2. **可信基线防自降验证义务对账（Schema 合法 ≠ 验证义务可自减）**：
   - 候选 PR 修改 `[package.metadata.ci]` 时，仅通过 TOML Schema 校验不足以放行；运行在 `policy_sha` 的 `oasis7-ci reconcile` 必须对比 **`policy_sha` 基线既有义务** 与 **候选树真实 Cargo 依赖/target/WASM 物理事实**：
     - **禁止候选自行缩减既有覆盖**：对 `policy_sha` 已存在包，若候选配置试图移除 `ordinary` / `support` 域、关闭 `required_wasm`、放宽 `ring` / `boundary_role` 以规避方向禁区、或缩减反向消费者测试范围（而真实 Cargo 拓扑仍存在该 target/依赖），规划器必须 **fail-closed 拒绝**（特权调整与验证降级须走经独立对账审读的受控策略切片，并在过渡期对新旧义务取并集 `obligation_base ∪ obligation_candidate`）；
     - **合规新增与拆包单 PR 原子闭环**：新增文件、满足方向矩阵与能力禁区闭包的顺向依赖/Feature、以及从既有包拆出新合规子包（新包完整声明 `[package.metadata.ci]` 且与原父包共同保留原反向消费者完整覆盖）可在 **1 个原子 PR** 内校验通过，淘汰两步 `pending -> active` 枚举微 PR；
     - **未知与缺证保守回退**：凡元数据缺失、路径未分类、跨版本改名配对缺证或图解析异常，一律 fail-closed 阻断或回退至受影响闭包保守全覆盖，绝不静默漏测。
3. **AST 结构契约与 `[patch]` `vendor/` 精确闭包**：受审 `build.rs` 全文哈希锚点升级为 AST 语义契约校验；`vendor/<crate>/` 改动按 `cargo metadata` 真实反向依赖闭包在容器内跑测（缺证时保守回退 `scope=full`）。

<a id="tier2-isolation-and-targeted-backpressure"></a>

### 5.5 支柱五：Tier-2 双池物理隔离、只读归属观测与后置背压演进

| 执行层级 | 触发与性能目标 | 物理隔离合同 | 失败裁决、归属观测与分层边界 |
| --- | --- | --- | --- |
| **Tier 0 极速前置** | PR 同步必跑，`<= 45s` | `ci-runtime` / `ci-rust-build` 浅检出 | 执行切片与四类控制面边界、生成工作流校验、配置防降级对账、`rustfmt`、缓存配对与全图 `cargo tree` 禁区扫描；失败即阻断下游重编译 |
| **Tier 1 PR 必跑** | Ready PR 必跑；阶段目标 `P50 <= 8m, P90 <= 12m`，**终态权威目标 `P95 <= 10m`** | 100% 密封容器（除 `policy_sha` 授权的独立 `host-docker` 车道）；4 核有界并发 + LPT 分片 | 执行受影响包 `test_tier_required`、精确身份去重后的 Clippy/WASM 与残余架构检查；**严守重型 Formal / 超长分布式套件不进入普通 `pr-fast` 的分层合同** |
| **Tier 2 周期全量** | `main` 2–4h 定时 / `candidate-full` 手动准入，`<= 90m` | **双池物理隔离（`v1.0.0` 核心止血）**：<br>1. `cpu-parallel-pool`：满核并行跑状态/压缩矩阵；<br>2. `serial-timing-pool`：强依赖真实短挂钟/租约窗口的多节点 BFT 套件（如 `wire3_*`）独占 `--test-threads=1` 零争用执行 | **`v1.0.0` 只读健康观测与归属识别**：`oasis7-ci health` 区分瞬态 Runner 丢失与连续确定性业务失败，标记 `known_degraded` 归属包并通过既有 `candidate-full` 提供定向全量复验入口。<br>**`Post-v1.0` 可选增强（不阻塞 `v1.0.0`）**：待双池稳定后独立评估自动背压；即便启用也须基于真实依赖影响闭包、API 不可达安全降级，且重型 Formal 套件仅走 `candidate-full` 定向门禁而不塞入普通 `pr-fast` |

---

## 6. 跨层接口与声明式数据合同

| 合同对象 | Producer → Consumer | 身份与版本 | 顺序、幂等与信任边界 | 失败与拒绝语义（Fail-Closed） |
| --- | --- | --- | --- | --- |
| **`[package.metadata.ci]` → `package_capabilities`** | 业务 Crate → `oasis7-ci plan` / `reconcile` | `schema_version = 1`；归一化映射至既有 `package_capabilities` | 同树解析幂等；禁止声明 `host_docker` 等特权键；相对 `policy_sha` 执行防自降义务对账 | 缺必填键、含未知键、违反方向矩阵或未经授权缩减 `policy_sha` 既有验证义务时立即判败；缺证保守全覆盖 |
| **`ci/policy.toml`** | 仓库维护者 / `CI-Release` → `select`（特权段严格取自 `policy_sha`） | `ci_version = "X.Y.Z"` + 镜像 `@sha256` + `policy_revision` | 特权段在 PR 中仅认 `policy_sha`；非特权路由段经 Schema 与受影响组校验 | 日常/普通 `Chore` PR 修改特权段由 `check-pr-boundaries.sh` 物理拒绝；未知顶层路径继续报 `UnknownInputsError` |
| **`selection.json` 物化执行契约** | `select`（`policy_sha`）→ 生成工作流 / 执行端（承接 `#7344`/`#8812`/`#8818`） | `ordinary_execution_contract`、`workspace_support_execution_contract`、`CompileUnitIdentity` 去重账本 | 字节序确定性输出；保留普通 `Required` 与局部策略补充构建隔离（`#8663`）及容器/`host-docker` 车道隔离（`#8664`） | 执行端核验 `tested_sha`、受信环境放置（`#8818`）、联合 owner ratchet（`#8833`）与分片划分不变量，失配硬失败 |
| **双语料历史回灌样本集与对账报告** | `oasis7-ci replay` → 发版流水线门禁 `R4` | `ReplaySampleV1`：`(base_sha, source_sha, tested_sha, policy_sha)` + diff + `mandatory_obligations` + `defect_tags` | 固定精选集（含 `#8630` 等，只增不滚出）+ 发版前滚动 100-PR；同源 Git 输入下对比 `v_base`、`v_next` 与独立义务对账器 | 检出覆盖缩水、车道错放、Feature 连坐或无故 `scope=full` 激增立即阻断发版；明确区分历史 Schema 不兼容、缺证保守回退与真实退化 |

---

## 7. 信任边界、跨版本发版准入与回滚协议（`policy_sha` vs `tested_sha`）

<a id="authority-and-release-protocol"></a>

### 7.1 日常切片的 `policy_sha` 零信任权威不变

在所有非 `CI-Release` 的 `pull_request` 事件中，工作流与门禁权威 100% 锚定 `BASE_SHA`（`policy_sha`）：`check-pr-boundaries.sh` 物理拦截对 `third_party/oasis7-ci/**`、`docker/ci-base/**`、`ci/policy.toml` 特权段及 `.github/workflows/*.yml` 的改动；`select` 调用 `policy_sha` 锁定的 `oasis7-ci` 执行 `verify-workflows --check`（`< 1s` 字节级校验）与防自降义务对账；候选侧缓存恒为只读（`save-if: false`）。

### 7.2 `[Slice: CI-Release]` 受信发版准入协议（破除新旧渲染器互锁且不让渡基线权威）

当 `[Slice: CI-Release]` 升级（或回滚）`oasis7-ci` 渲染器/拓扑规范时，候选分支包含由目标版本 `v_target` 渲染的新 `.github/workflows/{rust,rust-full}.yml`。若无条件用 `policy_sha` 旧版本 `v_base` 做字节级重渲染比对会造成升级死锁；若直接将候选代码作为受信门禁裁判则会破坏 `policy_sha` 信任边界。为此设立**驻留 `policy_sha` 的最小稳定发版准入协议**：

1. **裁判权始终留在 `policy_sha` 最小准入层**：`pr-boundary-gate.yml` 与 `select` 的发版准入检查器始终从 `policy_sha` 提取执行，且 `[Slice: CI-Release]` 禁止同单修改 `scripts/check-pr-boundaries.sh`、`scripts/run-ci-authority-python.py` 或 `pr-boundary-gate.yml`（防止候选篡改裁判自证）。
2. **`policy_sha` 执行四步零信任准入核验**：
   - **Step A（双态加密摘要绑定）**：校验候选 `ci/policy.toml` 声明的 `ci_version = v_target`、受信镜像仓库中已发布镜像的不可变 `@sha256` 摘要与候选 `third_party/oasis7-ci/RELEASE_MANIFEST.json` 树摘要严格一致；
   - **Step B（工作流安全与分支保护不变量静态审计）**：由 `policy_sha` 准入层直接解析候选 `.github/workflows/{rust,rust-full}.yml` AST，强制校验外部必过检查名（`required-gate`、`explicit-full-gate`）保留、`pull_request` 下 `policy_sha = BASE_SHA` 提取逻辑未削弱、候选缓存写保护（`save-if: false`）未放开、容器非 root（`--user 1001:1001`）与 `permissions:` 最小权限天花板未突破、且无未固定 SHA 的第三方 Action；
   - **Step C（无特权隔离沙箱内的 `v_target` 确定性自洽重渲染）**：由 `policy_sha` 准入层在**禁网、无 Secrets / 无 Cache Token、工作区只读挂载、`--user 1001:1001`** 的 `v_target` `@sha256` 容器沙箱内运行 `v_target verify-workflows --check` 与 bundle 字节比对，证明候选工作流确系 `v_target` 对候选 `ci/policy.toml` 的 100% 确定性编译产物，且容器 `/opt/oasis7-ci/<v_target>` 与 `third_party/oasis7-ci/` 字节完全一致；
   - **Step D（双语料回灌对账回执 + `candidate-full` 实证 + 独立人工审读）**：核验附带的 `R4` 双语料历史回灌 + 风险代表样本真实跑测回执及 `candidate-full`（只读缓存）通过记录，并经 `repository_health_engineer` 与安全/CI 门禁独立审读者批准后方可合入。
3. **`N <-> N-1` 跨版本回滚兼容性与双向演练**：
   - 任何新版本 `v_next` 对 `[package.metadata.ci]` / `ci/policy.toml` 的 Schema 扩展在相邻主/次版本窗口内必须保持向后可回滚兼容（或由回滚 PR 原子回退配置锁与双工作流）；
   - 每次 `CI-Release` 发版测试必须同时包含 **`v_base -> v_next` 升级准入仿真** 与 **`v_next -> v_base` 单 PR `git revert` 回滚准入仿真**，确保线上检出异常时单 Commit Revert 即可无锁通过门禁恢复上一稳定版。

---

## 8. 安全边界、过渡开关生命周期与控制面复杂度治理

1. **容器最小权限与 Socket 物理隔离**：候选容器强制 `--user 1001:1001 --init`、`packages: read`、`contents: read`，预检确认连接 `/var/run/docker.sock` 被拒；仅可信 `main` WASM 生产者与 `policy_sha` `host_docker_targets` 授权的独立分片车道按 `#8818`/`#8664` 合同受控访问宿主 Docker。
2. **20 GB 缓存池配额守卫**：维持 `CI_CACHE_REPOSITORY_BUDGET_BYTES = 20000000000` 与 `2.5 GiB` 轮换余量，清退无 Writer 历史家族并按活跃镜像代数自动回收休眠缓存。
3. **过渡开关 TTL 与控制面复杂度防膨胀原则**：
   - 跨 `policy_sha` 混合窗口确需引入的过渡开关必须登记 `{flag, target_version, retire_by_version, introduced_pr}`，全仓同时存活过渡开关硬上限 **`<= 3` 个**，满两个正式小版本即强制退场；
   - **零业务字面量不等于低复杂度**：严禁把旧脚本的过程式复杂度原样搬入 `oasis7-ci` 内部——全仓只允许存在 **1 个权威 Planner 与 1 套活跃能力模型（`package_capabilities`）**，手写控制代码净量、日常自检耗时与单 PR Runner 计费总分钟数统一受门禁 `R6` 棘轮约束。

---

## 9. 性能目标、可行性核算与统一遥测统计口径

### 9.1 阶段指标与终态权威目标

- **终态权威目标（保持不变）**：严格承接上游 [CI 分级执行 PRD](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)（`O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`）与 `#5374` 的**普通代码 PR 端到端 `P95 <= 10m`**，绝不以阶段性分位指标替代或放松该目标。
- **阶段收敛里程碑**：Phase 3 完成容器化、同源缓存配对与编译身份去重后的阶段准出线为 **`P50 <= 8m`、`P90 <= 12m`**；Phase 4 完成拓扑精简、分片均衡与热缓存保鲜调优后按 **`P95 <= 10m`** 终验签收。

| 场景分类 | 资源边界 | 阶段 / 终态目标 | 关键路径成本拆解（可行性核算） | 验证与统计入口 | 当前状态 |
| --- | --- | --- | --- | --- | --- |
| **普通代码 PR（单包或同环模块修改，标准 Runner）** | 标准 4-vCPU `ubuntu-24.04` Hosted Runner（只读热缓存） | Phase 3：`P50 <= 8m, P90 <= 12m`<br>**终态：`P95 <= 10m`** | Stage 1（`select` + `fast-preflight` 并行 `~1.0–1.2m`）+ Stage 3/4（密封容器恢复热缓存 `~0.8m` + 增量编译与跑测 `~4.0–6.5m`；并行 Clippy 与去重后残余架构检查均被主测试分支掩盖）+ Stage 5（`required-gate` `~0.3m`）≈ **`6.1m–8.8m`** | 统一口径滚动窗口遥测（见 §9.2） | 未验证（待 Phase 3/4 实测签收） |
| **底层高扇出包 / `[patch]` `vendor/*` 跨仓改动** | 标准 4-vCPU 容器构建 + 4 路 LPT 容器分片（按需 +1 `host-docker` 车道） | **受控慢路径 `<= 22m`**（消除 `50m+` 裸机全量悬崖） | Stage 1（`~1.2m`）+ Stage 3（热缓存增量构建与产物打包 `~9–12m`）+ Stage 4（4 分片并行跑测 `~5–7m`）+ Stage 5（`~0.3m`）≈ **`15.5m–20.5m`** | 慢路径分层遥测与分片偏斜比（`<= 1.20`） | 未验证（待 Phase 3 落地复测） |
| **Tier 2 周期全量（`rust-full.yml`）** | 标准 Hosted Runner 矩阵 + 双池物理隔离 | **`<= 90m`**，时间窗争用假阴性清零 | 可信构建（`~35–45m`）+ 并行池与 `--test-threads=1` BFT 串行隔离池（`~30–40m`）+ `explicit-full-gate`（`~0.5m`）≈ **`70m–86m`** | `oasis7-ci health` 与 `verify()` 回执 | 未验证（待 Phase 3 止血验收） |

### 9.2 统一性能遥测统计口径与样本充足度守卫

为消除口头抽样偏差，所有阶段与终态性能报告必须遵循同一机器可复算口径：

1. **计时起止点**：从**当前 `source_sha`（PR 最新推送 `HEAD`）触发的 `pull_request` 工作流进入排队时刻（`run_started_at / queued_at`）**起，至该 `source_sha` 对应的 **`required-gate` 到达终态完成时刻（`completed_at`）**止的完整端到端墙钟。
2. **强制分层维度（禁止混池平均）**：必须分别按 ① **Runner 类型**（标准 `ubuntu-24.04` vs 付费 `oasis7-priority-linux`，终验仅认标准 Runner）；② **变更范围类别**（`docs-only`、`ordinary-code-pr`、`cross-workspace-full-pr`，禁止用几十秒的纯文档 PR 稀释代码 PR 分位数）；③ **执行尝试**（首次尝试 `attempt=1` vs 手动重跑 `rerun`）；④ **终态结果**（`success` vs `failure`/`cancelled`/`superseded`）；⑤ **缓存冷暖态**（`warm_hit` vs `cold_miss`）分层输出。
3. **样本充足度门槛**：在滚动 50 个 PR 观测窗内，若剔除 `docs-only`、`oasis7-priority-linux` 及中途被新推送取消（`superseded`）的运行后，标准 Runner `ordinary-code-pr` 有效样本数 **`< 30` 个**，遥测报告强制标记为 `observational_only (insufficient_sample)`，仅作趋势观察，不得宣称阶段或终验达标（须扩大窗口至满 `>= 30` 个有效代码 PR 样本）。

---

## 10. 分阶段实施路线与回滚边界（先回灌底座，再等价封装，后性能重构）

核心原则：**#8835 是既有防回退与解耦成果（`#7344`、`#8240`、`#8646` / `#8663` / `#8664` / `#8812` / `#8818` / `#8833`）的统一承载底座，不重复建设；先建立可重复的稳定版本与真实历史 PR 回灌门禁，再在回灌保护下做性能重构**。触及共享控制面高扇出文件时严格遵循**单写入者单飞**。

1. **Phase 0 — 设计合同与验收口径定稿（当前批次 `PR 1/1`）**：
   - 定稿本设计文档及四类分权、跨版本发版准入、防自降义务对账、完整 `CompileUnitIdentity` 去重、双语料回灌前置与统一 `P95 <= 10m` 统计口径。
2. **Phase 1 — 冻结稳定 `v0.x` 基线、交付双语料历史 PR 回灌与最小发版准入层（首个独立代码子任务，零生产选测行为变更）**：
   - 冻结现行稳定控制面为 `v0.x` 基线（完整纳入 `#8812`/`#8818`/`#8833` 已合入棘轮）；
   - 构建并固化**双语料历史回灌门禁（`R4`）**：① **固定精选语料集（Pinned Curated Corpus）**——精心挑选广覆盖场景（单包源码、跨环改造、拆包/改名、Feature 变更、`vendor`、WASM、`host_docker`、纯文档、未知路径）及历史真实缺陷/连坐样本（如 `#8630` `source/tested/policy` 真实三元组），**永久保留、不随窗口滚出**；② **发版前滚动 100-PR 语料集（Rolling 100-PR Corpus）**——自动抓取 `main` 最近 100 个已合入真实 PR；
   - 实现**独立义务对账器**与两级回灌执行（全量样本离线规划对账 + 风险代表样本真实 Cargo/Hosted 容器构建跑测），并落地 §7.2 最小稳定发版/回滚准入层与 `R6` 复杂度基线采集。
3. **Phase 2 — 行为等价的版本化封装与单一拓扑生成（双语料回灌 `100%` 等价守卫）**：
   - 剥离业务专属断言回各自 Crate `tests/`（达成 `R1` 零业务字面量），按双态同源结构封装 `oasis7-ci` 并保留轻量消费端契约冒烟测试；
   - 落地单一拓扑编译器生成 `rust.yml` 与 `rust-full.yml`（吸收 `#8240`），确认四类控制面所有权边界，在 Phase 1 双语料回灌证明选测与门禁行为等价后切流。
4. **Phase 3 — 回灌门禁保护下的包级配置、容器化、编译去重、缓存配对与 Tier-2 分池（独立子切片按序推进）**：
   - **配置与单 PR 演进**：落地汇入 `package_capabilities` 的 `[package.metadata.ci]` + `ci/policy.toml`、单调方向矩阵与防自降验证义务对账，实现合规新增/拆包 1 PR 闭环；
   - **容器、去重与缓存配对**：衔接 `#8663`/`#8664`，将非 `host_docker` `inline` 迁入预制容器，实现同源缓存读写配对与冷缓存保底，上线基于完整 `CompileUnitIdentity` 且零 Feature 连坐的编译去重（收敛至阶段指标 `P50 <= 8m, P90 <= 12m`）；
   - **Tier-2 双池止血**：拆出 `--test-threads=1` BFT 时间窗串行池并上线只读失败归属观测与 `candidate-full` 复用。
5. **Phase 4 — `oasis7-ci v1.0.0` 稳态实证、跨版本升级/回滚演练与正式物理锁定**：
   - 执行 `v0.x -> v1.0.0 -> v0.x` 跨版本升级与单 Commit 回滚实证，退场已固化历史 `*_version` 分支（收敛至 `<= 3`），在 `check-pr-boundaries.sh` 开启日常切片物理只读锁，并按 §9.2 充足样本口径验收普通代码 PR **`P95 <= 10m`** 终态目标。
6. **Post-v1.0 — 独立后续增强（不阻塞 `v1.0.0` 封版）**：
   - 基于生产发布的实际缓存滞后与预算数据，独立评估多维自适应缓存刷新调度（含单飞/请求合并）及 Tier-2 定向背压（严守重型 Formal 不入 `pr-fast` 红线）。

---

## 11. 验证设计与六道自动化防回退硬门禁（`R1..R6`）

<a id="anti-regression-hard-gates"></a>

以下 **6 道机器可证门禁（`R1..R6`）** 分别嵌入日常极速 Tier 0（`<= 45s`，零新增重型治理 Job）与 `oasis7-ci` 独立发版流水线：

1. **R1 全包 AST 零业务标识门禁**：动态解析全仓 `Cargo.toml` 提取全体 package/target/目录名，对 `oasis7-ci` 全包做 `ast.parse` 扫描，任何业务包名、函数名或源码片段硬编码立即判红。
2. **R2 缓存读写同源配对、冷缓存保底与容器/宿主车道隔离门禁**：静态证明生成工作流中全部 `cache/restore` 与主干活跃 Writer 共享同一容器镜像角色与环境变量哈希集合；验证非 `host_docker` Linux Rust 路径（含 `inline`）100% 进预制容器且保留 `#8818`/`#8664` 宿主车道放置负例与冷缓存可跑通冒烟用例。
3. **R3 精确 `CompileUnitIdentity` 去重与零 Feature 连坐门禁**：断言跨 Job 编译去重严格校验解析后 Feature 闭包、`target_kind`、`RUSTFLAGS` 与义务包含关系；验证合批不引入跨包 Feature Unification 连坐且保留 `#8812`/`#8833`/`#8663` 普通 `Required` 与局部策略补充构建隔离负例；监控常规单包改动 `rust-architecture` 残余检查满足 `<= 4` 条正常路径预算。
4. **R4 双语料历史真实 PR 回灌与独立义务对账门禁（Phase 1 首要交付）**：
   - **双语料集构成**：**固定精选集**（涵盖全类边界与 `#8630` 等历史严重缺陷样本，只增不滚出；每样本固化 `base/source/tested/policy` SHA、diff、原始 `selection`、必跑 `targets/features/cases/lane`、运行证据与缺陷标签）+ **发版前滚动最近 100 个真实已合入 PR**；
   - **独立义务对账与两级执行**：在同源不可变输入下重放稳定版与候选版，由**独立义务对账器**核验覆盖完备性、容器/宿主执行环境、失败传播、编译单元数与 `scope=full` 触发率（不盲信两版输出一致或历史绿灯即正确，显式区分历史 Schema 不兼容、缺证保守回退、历史缺陷修复与真实退化）；100% 样本执行离线规划对账，高风险/跨车道代表样本执行**真实 Cargo / Hosted 容器构建跑测**，同时验证合规拆包/新增内部依赖 1 PR 无死锁放行与自降验证义务拒绝负例。
5. **R5 四类控制面分权、`< 1s` 防篡改与跨版本升级/回滚准入门禁**：日常 PR 由 `policy_sha` 执行 `< 1s` `verify-workflows --check` 与四类路径越权拦截；每次 `CI-Release` 必测 `v_base -> v_next` 受信沙箱重渲染准入与 `v_next -> v_base` 单 PR 回滚兼容性。
6. **R6 控制面复杂度与 Runner 成本棘轮门禁（内嵌发版测试与既有遥测，零新增日常重型 Job）**：持续对账并棘轮约束：① 手写控制面代码净行数（封装演进期只降不无故膨胀）；② 权威 Planner 与能力 Schema 唯一性（禁止双套并存常驻）；③ 活跃过渡开关数（`<= 3`）及双版本 TTL 到期清零；④ 日常 Tier 0 控制面自检墙钟（`<= 45s`）与单 PR 标准 Runner 平均计费总分钟数不恶化。

---

## 12. 架构决策记录（ADR）与残余风险

### ADR-1：采用“容器内置 + 仓内冻结包 + `policy_sha` 最小发版准入层”，而非初期拆独立私有 Git 仓
- **选择理由**：初期跨私有仓 Submodule 会引发 Token 跨仓拉取、离线沙箱与本地 `check-local.py` 断流及跨两仓升级死锁。双态同源载体配合 `policy_sha` 最小稳定发版准入层（双态摘要绑定 + 信任不变量审计 + 禁网沙箱 `v_target` 自洽重渲染），既实现日常 PR 零手改物理隔离与云端零检出启动，又在**不让渡 `policy_sha` 基线裁判权**的前提下解除了新旧渲染器升级/回滚互锁。
- **复核触发条件**：当 `oasis7-ci` 连续稳定运行 `>= 3` 个正式版本且出现跨仓库复用需求时，可将构建源迁至独立仓库而消费契约零变更。

### ADR-2：历史真实 PR 双语料回灌与独立义务对账前置至 Phase 1，而非封版前才补测
- **选择理由**：过去一个月多次“单点优化引发新漏测或连坐退化（如 `#8630`）”证明，没有真实历史变更语料与独立义务对账保护的重构极易边修边坏；同时仅测滚动 100 个近期 PR 会让早期高价值边界缺陷随窗口滑出，而仅比对新旧 selector 输出又会把历史漏测当作正确基准固化。将“固定精选缺陷集 + 滚动 100-PR + 独立义务对账”作为首个独立实施阶段（Phase 1），能为后续所有封装与性能优化提供可重复的安全护栏。

### ADR-3：复用 `package_capabilities` 并强制 `policy_sha` 防自降义务对账，取代两步 `pending -> active` 枚举表
- **选择理由**：两步 `feature_policy` 静态枚举表造成大量前置微 PR 摩擦，但若完全放任候选 `Cargo.toml` 自行声明选测属性又会导致验证覆盖被静默缩减。通过将 `[package.metadata.ci]` 归一化回既有 `package_capabilities`，由 `policy_sha` 同时执行单调方向矩阵校验与既有验证义务防降级对账（缺证保守全覆盖），兼顾单 PR 合规拆包闭环与零信任覆盖完整性。

### ADR-4：`v1.0.0` 聚焦同源缓存配对与 Tier-2 双池止血，将复杂自适应缓存调度与自动背压后置
- **选择理由**：`inline` `0%` 缓存命中与 `rust-full.yml` `60.9%` 失败的首要根因分别是“裸机/容器缓存身份失配”与“4 核并发争用压垮短挂钟 BFT 用例”。先行落地确定性的同源缓存配对与 `--test-threads=1` 串行分池即可消除主矛盾；把依赖阈值调优的多维缓存刷新调度和涉及跨包影响闭包的自动背压后置为 `Post-v1.0` 独立增强（且严守重型 Formal 不入 `pr-fast`），可大幅降低 `v1.0.0` 状态机复杂度与误伤风险。

### 残余风险与缓解边界
- **底层高扇出包物理编译耦合**：即使 CI 控制面完全固化，`oasis7_wasm_abi`、`oasis7_proto` 与 `oasis7_domain_types` 的源码变更在物理上仍需重编大量下游 Rust 单元。本设计通过热缓存同源配对与单 PR 无摩擦拆包将跨仓慢路径封顶在 `<= 22m`，进一步压缩编译量仍需配合业务侧底层协议 Trait/DTO 解耦（如 `#8242` / `#8398` / `#8828`）。
