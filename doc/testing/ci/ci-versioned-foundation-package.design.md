# 版本化 CI 独立基础包（`oasis7-ci`）与五层防回退系统设计

- 状态：proposed target architecture（由 [#8835](https://github.com/nil-studio/oasis7/issues/8835) 跟踪分四阶段落地；在对应实施切片合入 `main` 前，现行运行合同仍以 [CI 分级执行设计](ci-tiered-execution.design.md)、[PR 快速反馈与周期完整回归设计](ci-pr-fast-and-periodic-full-design.md)、[CI 控制面通用引擎与业务策略解耦](ci-engine-and-policy-decoupling.design.md) 与 [CI 瘦身治理规范](ci-slimming-and-retirement-governance.md) 为准）
- 专业 owner：`repository_health_engineer`；涉及 `policy_sha` 受信隔离、容器权限、架构边界矩阵或分支保护调整时须经独立审读
- 固定审读基线：`nil-studio/oasis7@5a4a9860e854c1b3eecb8e18925b3891cb373bf0`（量化审计窗口：`89be6f27..32decad7`，`2026-11-08` — `2026-12-08`）
- 上游要求：[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)、[由单一真源生成工作流与防漂移校验](ci-tiered-execution.prd.md#ci-generated-contract-jobs)、[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs)、[可信工作区缓存与分层产物](ci-tiered-execution.prd.md#ci-formal-process)、[工程遥测观测](ci-tiered-execution.prd.md#engineering-telemetry)、[架构边界检查](../../engineering/rust-governance/rust-engineering-contracts.prd.md#req-rust-002)
- 通用流程权威：[开发流程规范](../../engineering/workflow/source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](../../engineering/workflow/pr-slicing-and-circuit-breaker.md)、[testing-manual.md](../../../testing-manual.md)

## 1. 问题、目标与非目标

### 1.1 问题与实测基线

在 `2026-11-08` 至 `2026-12-08` 的 30 天窗口内，主干 `2,322` 次合入提交中有 **`1,113` 次（`47.9%`）** 触及 CI 核心文件，其中不含任何 `crates/**/*.rs` 业务源码变更的**纯 CI / 治理 / 前置准入提交达 `979` 次（`42.2%`）**；全仓 CI 资产膨胀至 **`307` 个文件、`172,063` 行**（核心 CI 文件数在 30 天内增长 `+86.6%`，是同期 Rust `.rs` 文件增速 `+14.0%` 的 `6.2` 倍）。尽管持续投入单点优化，实测生产运行仍反复退化：

| 诊断维度 | 实测基线（`89be6f27..32decad7`） | 结构性退化根因 |
| --- | --- | --- |
| **关键路径漂移与局部优化互斥** | 最近 59 次标准 Runner 成功 PR 的端到端墙钟 **`P50 = 17.9m`、`P75 = 21.0m`、`P90 = 27.5m`、`Max = 63.2m`**；其中 **`62.7%`（`37/59`）** 的最后收尾瓶颈并非测试本身，而是 `rust-architecture`（`P50 = 14.6m`、`P90 = 19.6m`） | `71.1%` 的 PR 走 `ordinary_execution == "inline"` 省去打包，但 [`scripts/plan-rust-required-scope.py`](../../../scripts/plan-rust-required-scope.py) 的 `ordinary-targets v2/v4/v5/v6` 硬编码排除 `inline`，迫使 [`scripts/cargo-dev-architecture.py`](../../../scripts/cargo-dev-architecture.py) 回退串行跑 21~89 次无工作区缓存的 `cargo check` |
| **跨环境缓存断流与节流反噬** | 占 `71.1%` PR 的 `inline` 模式对 `ordinary-workspace-v1` **命中率为 `0%`**，且每次裸机冷装 `rustup`/`apt` 并解压已退役 Writer 的 `2.79 GB` `ci-shared-native-trusted-v4`；两阶段构建 PR（`20.3%`）虽命中缓存，[`oasis7-test-build-candidate`](../../../.github/workflows/_reusable-rust-ordinary-builds.yml) 仍需 **`P50 = 18.2m`** | [`.github/workflows/rust.yml`](../../../.github/workflows/rust.yml) 将 `inline` 排除在预制容器外且混入裸机 `PKG_CONFIG_PATH`，导致缓存身份与容器 Writer 失配；主干 120m 挂钟冷却叠加仅 `scope == "full"` 写缓存，使唯一 `ordinary-workspace-v1` 动辄落后主干 `50+` 个提交（7 个核心枢纽包均已变更失效）；[`scripts/ci-release-web-image.py`](../../../scripts/ci-release-web-image.py) 因非编译器输入差异自锁 `web-wasm-cache`（失败率 `36%`） |
| **精确快照门禁催生微 PR 循环** | [`scripts/ci-required-scope.json`](../../../scripts/ci-required-scope.json)（`4,037L`）30 天被改 `325` 次，[`scripts/cargo-dev-architecture.json`](../../../scripts/cargo-dev-architecture.json) 长至 `3,308L`；每拆一个子包需连发 3~6 个 `Pre-admit` / `Register` / `Retire` 过渡微 PR | `evaluate_feature_policy` 枚举全仓每个内部 Feature/依赖边并强制两步 `pending -> active` 过渡；全文件 64 位 SHA-256 锚点与集中式大 JSON 使正常解耦重构频繁触发 `scope=full` 风暴 |
| **周期全量失守与双工作流复制税** | [`.github/workflows/rust-full.yml`](../../../.github/workflows/rust-full.yml) 近 23 次完成运行失败 14 次（**`60.9%` 失败率**）；`rust.yml`（`4,752L`）与 `rust-full.yml`（`4,737L`）重复拷贝约 `4,200` 行同名 Job，`selection.json` 累积 `30+` 个只增不删的 `*_version` 开关 | 从 PR 延迟至全量的时间窗敏感多节点 BFT 用例在 `full-regression` 高并发争用下 panic 且缺乏模块级止血背压；CI 引擎与业务代码同仓混改，缺少物理只读边界与发版回归准入 |

### 1.2 设计目标

1. **产品化版本锁定与日常物理禁改（`oasis7-ci@vX.Y.Z`）**：将 CI 引擎、架构图校验器、容器构建/跑测器、缓存控制器、全量健康/背压判定器及工作流拓扑编译器抽象为**全包零业务标识**的独立版本化基础包 `oasis7-ci`；日常业务与普通维护 PR 由 `PR Boundary Gate` **物理拦截对引擎与生成工作流的任何手改**，仅允许编辑受 Schema 约束的声明式业务配置。
2. **单一拓扑规范确定性编译双工作流**：由 `oasis7-ci render-workflows` 从唯一声明式 DAG 拓扑规范同时编译生成只读 `rust.yml` 与 `rust-full.yml`（Tier 0 `< 1s` 字节级校验），清零双工作流手写同步税并建立跨版本过渡开关 TTL 回收机制（活跃过渡开关常年 `<= 3`）。
3. **执行维度正交化与编译/缓存闭环**：非宿主 Docker Linux Rust 任务（含 `inline` 与 `artifact-v2`）**100% 运行于统一工具链哈希预制容器**；通过全局 `CompileObligationSet` 保证同一编译单元跨 Job 最多编译 1 次（`pr-fast` 残余架构 Profile `<= 4` 条 / `<= 3m`）；缓存读写同函数派生并以“时间 + 提交距离 + 下游包失效规模”三维刷新，将常规代码 PR 稳定收敛至 **`P50 <= 8m`、`P90 <= 12m`**。
4. **单调架构图单 PR 闭环与 Tier-2 精准归属包自动背压**：常规包元数据随 `crates/*/Cargo.toml` `[package.metadata.ci]` 就近自治，中心 `ci/policy.toml`（`< 250L`）仅锁版本、禁区规则与特权白名单；`policy_sha` 校验单调边界方向与能力禁区闭包，合规拆包与加依赖 **1 个原子 PR 闭环**；Tier 2 按并发物理特性分池隔离，并在套件连续 2 次确定性失败时自动对归属包启用精准 `test_tier_full` PR 背压。

### 1.3 非目标（Non-Goals）

- **初期不采用跨私有 Git 仓 Submodule 或远程私有 Action 载体**：避免 GitHub App Token 跨仓权限、离线沙箱网络隔离、本地 [`scripts/check-local.py`](../../../scripts/check-local.py) 断流及“引擎与配置跨两仓同步死锁”；采用“预制容器内置 `/opt/oasis7-ci` + 仓内 SHA-256 同源只读冻结发行包”双态同源载体（未来 Schema 稳定后可零语义变更迁出独立仓库）。
- **不削弱 `policy_sha` 零信任权威边界**：候选分支（`tested_sha`）严禁通过修改候选配置自授架构边界豁免、`host_docker` 容器逃逸特权、跨分支写缓存或裁剪受影响包范围。
- **不改变外部 GitHub 分支保护检查名与发版收据外部接口**：`required-gate`、`Slice, Scope-Lock & Architecture Ring Gate` 及发版消费的 `oasis7.ci-full-result/v1` 回执契约保持向后兼容。

---

## 2. 上游约束、相关角色与需求承接

- **专业 owner 与协同审读**：`repository_health_engineer` 负责 `oasis7-ci` 基础包、拓扑编译器与缓存/遥测闭环；`security_engineer` 与独立架构审读者核对 `policy_sha` 权威提取、容器非 root 隔离及架构边界方向矩阵；各业务 Crate owner 仅维护本包 `[package.metadata.ci]` 声明与包内集成测试。

### 2.1 需求承接与分配表

<a id="requirements-traceability-matrix"></a>

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [全模式容器与全局编译去重](#hermetic-container-and-compile-dedup) | 消除 `inline` 裸机退化与 `rust-architecture` 跨模式重复编译，统一非宿主 Docker Linux Rust 任务进入预制容器并以 `CompileObligationSet` 约束单编译单元跨 Job 编译次数 `<= 1` | 防回退门禁 `R2`/`R3` 单测（承接 [`scripts/tests/plan-rust-required-scope.test.py`](../../../scripts/tests/plan-rust-required-scope.test.py)、[`scripts/tests/cargo-dev-architecture-tiering.test.py`](../../../scripts/tests/cargo-dev-architecture-tiering.test.py)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) Hosted 50-PR 滚动遥测 | 产品适用性：N/A；reason=纯 CI 容器执行与跨 Job 编译去重调度，不涉及游戏逻辑或玩家协议；scope=`oasis7-ci` 规划与编译去重内核。当前为设计合同，Hosted 实测待 Phase 2/4 交付验收 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [Tier-2 分池与精准归属包背压](#tier2-isolation-and-targeted-backpressure) | 将物理时间窗敏感的多节点 BFT 测试隔离至 `--test-threads=1` 串行池，并在套件连续 2 次确定性失败时对归属包启用精准 `test_tier_full` PR 背压（恢复全绿自动解除） | 全量健康状态机与背压路由单测（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`scripts/tests/plan-rust-required-scope.test.py`](../../../scripts/tests/plan-rust-required-scope.test.py)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 周期全量观察 | 产品适用性：N/A；reason=Tier-2 周期回归并发分池与模块级失败背压机制，不改变游戏状态机；scope=`rust-full.yml` 分池与 `degraded_owners` 背压规划器 |
| Trace refs: `O7-REQ-7d1dab3c-451e-4915-bf76-5bd28c117371`；[生成托管工作流与防漂移](ci-tiered-execution.prd.md#ci-generated-contract-jobs) | [单一拓扑规范编译生成双工作流](#single-topology-workflow-compiler) | 取代未落地的局部 Job 生成试点，由唯一声明式 DAG 拓扑规范确定性编译产出只读 `rust.yml` 与 `rust-full.yml`，并在 Tier 0 `< 1s` 阻断手改漂移 | `oasis7-ci verify-workflows --check` 字节级一致性与双工作流投影单测（承接 [`scripts/tests/ci-workflow.test.py`](../../../scripts/tests/ci-workflow.test.py)） | 产品适用性：N/A；reason=GitHub Actions 工作流编译生成与防手改漂移治理；scope=`oasis7-ci` 拓扑编译器与 `.github/workflows/{rust,rust-full}.yml` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [产品化基础包边界与物理禁改矩阵](#foundation-package-boundary-and-permissions) | 保持全树未知路径 fail-closed；新增日常 PR 对 `oasis7-ci` 引擎、生成工作流与 `ci/policy.toml` 特权段的物理只读门禁，以及全包 0 业务字面量红线 `R1` | 切片越权拒绝与全包动态 `Cargo.toml` AST 零业务标识扫描单测（承接 [`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)） | 产品适用性：N/A；reason=仓库 CI 控制路径物理只读锁与 PR 切片门禁；scope=`oasis7-ci` 发行目录、`ci/policy.toml` 与 `check-pr-boundaries.sh` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [权威隔离与发版协议](#authority-and-release-protocol) | 保持 `policy_sha` 零信任提取隔离、同版本 SHA-256 双态校验、100-PR 离线历史回放发版门禁及单行 `ci_version` 一键回滚协议 | 跨版本 `policy_sha` 提取隔离、双态摘要一致性与 100-PR 回放回归套件（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)） | 产品适用性：N/A；reason=CI 基础包权威隔离、独立发版回放校验与回滚协议；scope=`/opt/oasis7-ci`、`third_party/oasis7-ci` 与 `[Slice: CI-Release]` 流程 |
| Trace refs: `O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7`；[可信工作区缓存与分层产物](ci-tiered-execution.prd.md#ci-formal-process) | [配对自证与三维图失效缓存层](#paired-and-invalidation-driven-cache) | 建立单一缓存家族注册表使读写两端同函数派生 Key，清退无 Writer 僵尸缓存，并以时间/提交数/下游失效包数三维控制器刷新 `ordinary-workspace-v1` | 防回退门禁 `R2`（静态缓存读写配对完备性校验）与缓存预算单测（承接 [`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py)）及 [CI 实施与验证手册](ci-execution-validation.manual.md) 缓存滞后监控 | 产品适用性：N/A；reason=GitHub Actions 20 GB 缓存池配对与主干热缓存保鲜控制；scope=`oasis7-ci` 缓存子系统与 `rust-cache.yml` / 主干 Writer |
| Trace refs: `O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84`；[REQ-RUST-002 架构边界可检查](../../engineering/rust-governance/rust-engineering-contracts.prd.md#req-rust-002) | [单调架构图门禁与去中心化配置](#monotonic-graph-governance-and-config) | 沿用 `REQ-RUST-002` 架构方向矩阵与 L0–L3 切片环，以 `policy_sha` 单调图与能力禁区传递闭包校验替代两步 `pending -> active` `feature_policy` 枚举表，保留合法 `dev`/共享核心复用并实现合规拆包 1 PR 原子闭环 | 防回退门禁 `R4` 单 PR 演进零死锁仿真与逆向越界/禁区泄露负例单测（承接 [`scripts/tests/cargo-dev-architecture.test.py`](../../../scripts/tests/cargo-dev-architecture.test.py)、[`scripts/tests/cargo-dev-architecture-features.test.py`](../../../scripts/tests/cargo-dev-architecture-features.test.py)） | 产品适用性：N/A；reason=Workspace 编译依赖方向与 Feature 闭包工程门禁，不重定义客户端或 Runtime 产品能力；scope=`[package.metadata.ci]`、`ci/policy.toml` 与 `oasis7-ci` 架构图检查器 |
| Trace refs: `O7-REQ-7a766dd0-5264-4caf-9dfb-60643ca5faf6`；[工程遥测观测](ci-tiered-execution.prd.md#engineering-telemetry) | [五道防回退硬门禁与遥测哨兵](#anti-regression-hard-gates) | 聚合滚动 50 次标准 Runner PR 的关键路径 Top-1 Job、缓存滞后提交数与 `scope=full` 触发率，为 `oasis7-ci` 升版与一键回滚提供量化判据 | 遥测聚合契约单测（承接 [`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)）与 [CI 实施与验证手册](ci-execution-validation.manual.md) 周期滚动健康报告 | 产品适用性：N/A；reason=研发流水线耗时与缓存健康度观测；scope=CI 遥测哨兵 |

---

## 3. 当前状态、目标状态与差距

| 架构维度 | 当前状态（基线 `5a4a9860`） | 目标状态（`oasis7-ci` 稳态） | 核心差距与阶段承接 |
| --- | --- | --- | --- |
| **控制面封装与修改权限** | 107 个控制脚本（`67.2k` 行）+ 103 个 CI 单测（`77.0k` 行）散落 `scripts/`；日常 `[Slice: Chore]` 可随时修改规划器与工作流 | 引擎收敛为版本化只读基础包 `oasis7-ci@vX.Y.Z`（容器 `/opt/oasis7-ci` + 仓内同源只读 bundle）；日常 PR 物理禁改引擎与 `.github/workflows/`，7.7 万行引擎单测迁至发版流水线 | 先剥离脚本内嵌业务断言（Phase 1），再完成打包封版与 `check-pr-boundaries.sh` 只读锁（Phase 4） |
| **业务配置组织形态** | 58 个包共抢 4,037 行 `ci-required-scope.json` 与 3,308 行 `cargo-dev-architecture.json`；多处源文件钉死 64 位全文 SHA-256 | 包级常规属性随 `crates/*/Cargo.toml` `[package.metadata.ci]` 自治；中心 `ci/policy.toml`（`< 250L`）仅锁 `ci_version`、边界矩阵禁区、非 Cargo 路由与特权白名单 | 设计去中心化配置 Schema 并迁移全文 SHA-256 锚点为 AST 语义检查（Phase 1） |
| **架构与 Feature 准入** | `cargo-dev-architecture.py` `evaluate_feature_policy` 强制两步 `pending -> active` PR，且内嵌 `#8337` `_RUNTIME_SEED_REFERENCES` 业务源码片段 | 业务专属源码/补丁校验回归各自 Crate `tests/`；`policy_sha` 仅强制单调边界方向与能力禁区闭包，合规拆包/新增内部依赖 1 PR 原子通过 | 迁出业务测试并切换单调图校验器（Phase 1） |
| **容器底座与跨 Job 编译去重** | `inline`（`71.1%` PR）跑裸机且被 `ordinary-targets v5/v6` 排除；`rust-architecture` 串行重编 21~89 个 Profile 成为 `62.7%` PR 最慢瓶颈 | 非 `host_docker` Linux Rust（含 `inline`）100% 进统一容器；`rust-architecture` 全图 `cargo tree` `< 20s` + 全局 `CompileObligationSet` 跨全模式去重，残余 Profile 合批 `<= 4` 条 | 对齐 `inline` 容器环境、落地全局编译义务账本与 `host-docker` 单分片隔离（Phase 2，协同 #8664） |
| **缓存配对与保鲜控制** | `inline` 对 `ordinary-workspace-v1` `0%` 命中；主干 120m 冷却 + 仅 `scope=full` 写缓存致缓存滞后 `50+` 提交；`web-wasm-cache` 因镜像源比对自锁 | 单一缓存注册表同函数派生读写 Key 并清退僵尸缓存；主干按“时间/15 提交/12 下游包失效”三维触发刷新；镜像预检仅绑工具链 ABI 版本 | 重构缓存注册表、三维刷新准入与镜像 ABI 预检（Phase 2） |
| **周期全量与失败背压** | `rust-full.yml` `full-regression` 混跑 1,474 用例争抢 CPU 致 BFT 延迟用例失败（失败率 `60.9%`），对主干无模块级止血背压 | Tier 2 拆分为 CPU 并行池与 `--test-threads=1` 时间窗串行隔离池；连续 2 次确定性失败自动对归属包 PR 施加 `test_tier_full` 精准背压 | 落地分池执行与 `oasis7-ci health` -> `plan` 归属包背压闭环（Phase 2） |
| **工作流双文件同步与版本开关** | `rust.yml` 与 `rust-full.yml` 手写同步 ~4,200 行重复 YAML；`selection.json` 累积 `30+` 个历史 `*_version` 分支无回收 | 单一 DAG 拓扑规范确定性编译生成双工作流（Tier 0 `< 1s` 校验）；批量 GC 历史版本分支，活跃过渡开关上限 `<= 3` | 实现拓扑编译器并执行历史 `*_version` 垃圾回收（Phase 3，覆盖 #8240） |

---

## 4. 边界与结构：`oasis7-ci` 产品化隔离架构

<a id="foundation-package-boundary-and-permissions"></a>

### 4.1 三层物理隔离与双态同源交付载体

```mermaid
flowchart TD
    subgraph Pkg["L1 独立版本化基础包 oasis7-ci (vX.Y.Z — 0 业务字面量 / 日常 PR 物理只读)"]
        WFC["拓扑编译器: render-workflows / verify-workflows\n(单一 DAG 拓扑规范 -> 只读 rust.yml + rust-full.yml)"]
        PLN["受信规划与单调图内核: plan / check-graph\n(Cargo 图解析 + 边界矩阵/禁区闭包 + CompileObligationSet)"]
        EXE["统一容器执行与缓存内核: build / test / cache / health\n(密封容器预检 + 同源配对缓存 + 三维保鲜 + Tier-2 归属包背压)"]
        REL["独立发版验收套件 (不随日常业务 PR 运行)\n7.7 万行引擎单测 + 最近 100 次真实主干 PR 离线回放基准"]
    end

    subgraph Cfg["L2 业务仓唯一可编辑声明式配置面 (强类型 Schema 校验)"]
        META["包级就近自治: crates/*/Cargo.toml [package.metadata.ci]\n(ring=L0..L3、domain、wasm_required、forbid_closures — 拆包零中心冲突)"]
        POL["极简中心策略锁: ci/policy.toml (<250 行)\n(锁定 ci_version + 镜像 @sha256、方向矩阵禁区、host_docker 白名单、非 Cargo 路由)"]
    end

    subgraph Lock["L3 机器生成只读工作流产物 (@generated — 禁止手工编辑)"]
        YML[".github/workflows/rust.yml & rust-full.yml\n(头部嵌入 ci_version 与 topology_sha256，Tier 0 <1s 校验)"]
    end

    META --> PLN
    POL --> WFC
    POL --> PLN
    WFC --> YML
    YML --> EXE
    PLN --> EXE
```

1. **双态同源交付载体（Cloud-Baked + Frozen Local Bundle）**：
   - **云端执行态**：正式发布的 `oasis7-ci@vX.Y.Z` 随预构建基础镜像（`ci-runtime`、`ci-rust-build`、`ci-rust-ordinary-builder`、`ci-rust-full-regression`）固化安装于只读路径 `/opt/oasis7-ci/<version>/`，随镜像不可变 `@sha256` 摘要锁定，Job 启动零源码检出依赖、零运行时拼装。
   - **本地离线同源态**：同一发版产物同步生成仓内只读冻结目录 `third_party/oasis7-ci/`（仅含纯标准库 Python 发行字节与 `RELEASE_MANIFEST.json` SHA-256 清单，**不含** 7.7 万行引擎内部开发单测），供开发者本地 [`scripts/check-local.py`](../../../scripts/check-local.py) 无 Docker 环境下以完全相同的版本号与算法运行预检；`select` 在云端校验容器 `/opt/oasis7-ci/<version>` 与 `policy_sha:third_party/oasis7-ci/RELEASE_MANIFEST.json` 摘要严格一致。
2. **业务专属断言归位原则（清零伪 CI 脚本）**：
   - 凡绑定特定业务模块函数签名、源码片段或特定第三方补丁包内部语义的检查（如 `cargo-dev-architecture.py` 中的 `_RUNTIME_SEED_REFERENCES` 及 `scripts/ci-prepare-linux-gateway-{rustls,h2}-fixtures.py`），一律迁回对应业务 Crate（如 `oasis7_client_api`、`oasis7_world_service`）自身的 `tests/` 集成测试，随普通受影响包增量跑测，严禁驻留 `oasis7-ci` 引擎层。

### 4.2 `PR Boundary Gate` 与 `policy_sha` 双重权限矩阵

| 资产路径 / 配置域 | 日常切片（`Dark` / `Adapter` / `Cutover` / `Bugfix` / `Docs` / `Chore`） | 独立发版切片（受控 `CI-Release` 准入） | 强制执行机制 |
| --- | --- | --- | --- |
| `crates/*/Cargo.toml` `[package.metadata.ci]` | **允许**（新增/拆包同单 PR 完成；禁自授特权或违反单调边界矩阵） | 允许 | `policy_sha` 单调图门禁 + 同树 Schema 校验 |
| `ci/policy.toml` 普通非 Cargo 路径路由与分片成本权重 | **允许**（秒级 Schema 校验，按受影响组定向执行，不退化 `scope=full`） | 允许 | `oasis7-ci validate-config` |
| `ci/policy.toml` 中的 `ci_version`、镜像 `@sha256`、`host_docker` 特权白名单、边界豁免 | **物理拒绝** | **允许**（须附 100-PR 历史回放报告与独立审读） | `check-pr-boundaries.sh` + `policy_sha` 权威只读采用 |
| `third_party/oasis7-ci/**` & `docker/ci-base/**` | **物理拒绝**（同 `third_party/` 只读红线，禁止任何单点修补） | **允许**（整包版本号原子切换） | `check-pr-boundaries.sh` 硬门禁 |
| `.github/workflows/{rust,rust-full}.yml` | **物理拒绝**（禁止手改任何一行 YAML） | **仅允许 `oasis7-ci render-workflows` 确定性生成输出** | `check-pr-boundaries.sh` + Tier 0 `verify-workflows --check` |

---

## 5. 五大核心技术支柱与关键运行流程

<a id="single-topology-workflow-compiler"></a>

### 5.1 支柱一：单一拓扑规范编译生成双工作流

1. **单一声明式 DAG 模型**：在 `oasis7-ci` 内以纯数据结构定义唯一五阶段验证拓扑（Stage 1 `admission/select/fast-preflight` -> Stage 2 `baseline/graph-governance` -> Stage 3 `compile-and-artifact-build` -> Stage 4 `sharded-execution` -> Stage 5 `gate-and-receipt`），通过显式 Profile 描述符派生：
   - `rust.yml`（承载 `pr-fast` 与 `main-fast`，汇聚至 `required-gate`）；
   - `rust-full.yml`（承载 `periodic-full` 与 `candidate-full`，挂载 `periodic-admission`、分池全量扩展与 `explicit-full-gate`）。
2. **结构性不变量由编译器一次保证**：`workflow-plan` 与 `&validate-complete-selection` 双处投影白名单、容器镜像 `@sha256` 常量、Rust 缓存恢复条件配对、以及跨工作流超时单调性（同名 Job `timeout_full >= timeout_pr` 且 `inner_deadline < step_timeout < job_timeout`）均由编译器同源生成，物理消除人工漏改一侧的可能，同时避开 GitHub Actions `workflow_call` 嵌套层数与输出字节上限限制。
3. **秒级防篡改门禁**：生成文件首部写入 `# @generated by oasis7-ci <version> topology=<sha256> policy=<sha256>`；Tier 0 与本地 `quick` 首步执行 `oasis7-ci verify-workflows --check`（纯内存重渲染比对，`< 1s`），任何手工编辑立即判红。

<a id="hermetic-container-and-compile-dedup"></a>

### 5.2 支柱二：全模式密封容器化与全局 `CompileObligationSet` 编译去重

1. **执行拓扑与运行容器正交解耦（100% 密封容器底座）**：
   - 无论规划器选择 `mode = "inline"`（受影响快目标单机/双包直跑）还是 `mode = "artifact-v2"`（统一编译后分片消费），所有不含宿主 Docker 依赖的 Linux Rust 任务**一律进入统一编译器与链接器指纹的预制容器**（统一 `RUST_TOOLCHAIN`、`OASIS7_WASM_TOOLCHAIN`、默认 `/opt/oasis7-mold` 路径与纯净环境变量，跳过裸机 `actions/setup-python`、`rustup` 与 `apt-get`）。
   - **宿主 Docker 最小分片隔离**：当 `scope == "full"` 或命中 `ordinary_host_docker_targets` 时，仅将显式声明宿主 Docker 物料需求的极少数集成测试目标分配至独立 `host-docker` 分片，其余纯原生 `native-0..3` 分片始终保持在无 `/var/run/docker.sock` 的 `--user 1001:1001` 预制容器内高速执行。
2. **图校验与编译校验拆离 + 全局 `CompileObligationSet`**：
   - **全量图与词法校验（Stage 2，`< 20s`）**：全部架构规则的 `cargo metadata`、`cargo tree` 传递闭包禁区扫描与注册源级词法规则在 Stage 2 一次性跑完，100% 保留完整图覆盖。
   - **跨全模式编译义务去重**：`oasis7-ci plan` 在 `selection.json` 中生成全局 `compile_obligations` 账本。任一 `(package, target, default_features, features, mode)` 编译单元若已被同轮 `rust-baseline`（`cargo clippy` 为 `cargo check` 的严格超集）或 `oasis7-required`（**同时涵盖 `inline` 与 `artifact-v2` 模式**）覆盖，静态标记为 `satisfied_by = "<job>"`，禁止在 `rust-architecture` 重复调用 Cargo。
   - **残余正交 Profile 合批与硬预算**：`rust-architecture` 仅编译直接受影响包未被覆盖的正交 Profile（如 `--no-default-features` `lightweight`），并将相同 `(target, default_features, features)` 的包合并为单次多 `-p` `cargo check` 调用；`pr-fast` 单包变更触发的残余 `cargo check` 命令条数受门禁硬约束 **`<= 4` 条**（墙钟预算 `<= 3m`）。

<a id="paired-and-invalidation-driven-cache"></a>

### 5.3 支柱三：同源配对缓存注册表与三维图失效刷新控制器

1. **单一缓存家族注册表（Writer–Reader Exact Pairing）**：
   - 在 `oasis7-ci` 内集中注册全部缓存家族 `(family_id, writer_workflow, writer_job, image_role, hashed_env_keys, max_bytes)`；读写两端调用同一 `oasis7-ci cache-identity --family <id>` 函数生成精确 Key 与 `restore-keys`，物理清退已无活跃 Writer 的 `ci-shared-native-trusted-v4` 等历史僵尸缓存（释放约 `2.73 GiB` 缓存池空间回补热工作区缓存）。
   - 容器预检仅校验编译器与打包二进制工具链 ABI 版本（`rustc -vV`、`wasm-bindgen --version`、`trunk --version`、`node -v`、系统库 `pkg-config`），彻底解除因仓库非工具链脚本演进导致的 `rust-cache.yml` `web-wasm-cache` 预检自锁。
2. **三维图失效驱动的主干缓存刷新（Graph-Invalidation Cache Admission）**：
   - 主干 `main-fast` 缓存刷新判定器不再仅按固定 `7200s` 挂钟盲目抑制写缓存，而是按**时间、提交距离、传递下游失效包数**三维或条件触发：
     `refresh_ordinary_cache = (elapsed_seconds >= 7200) or (commits_since_last_cache >= 15) or (len(downstream_closure(changed_crates_since_cache)) >= 12)`
   - 一旦高扇出基础枢纽包（如 `oasis7_wasm_abi`、`oasis7_proto`、`oasis7_domain_types`、`oasis7_client_api`、`oasis7_world_state`、`oasis7_runtime`）合入 `main` 导致 `>= 12` 个下游包编译指纹失效，或累计满 `15` 个提交，主干立即刷新 `ordinary-workspace-v1`，使并发候选 PR 始终命中近距离热缓存。

<a id="monotonic-graph-governance-and-config"></a>

### 5.4 支柱四：L0–L3 单调架构图门禁与去中心化声明式配置

1. **包级元数据就近自治 + 极简中心特权表**：
   - 各工作区成员在自身 `crates/<pkg>/Cargo.toml` 的 `[package.metadata.ci]` 声明常规属性：`ring = "L0" | "L1" | "L2" | "L3"`（严格对齐[切片架构环划分](../../engineering/workflow/pr-slicing-and-circuit-breaker.md)）、`domains = ["ordinary" | "support" | "component"]`、`required_wasm = bool`、`boundary_role` 与 `forbid_closures`；多团队并行拆包或新增包时各自修改所属 `Cargo.toml`，**零中心大 JSON 合并冲突**。
   - 中心配置文件 `ci/policy.toml`（目标 `< 250` 行）仅维护：① 锁定的 `ci_version` 与 `PUBLISHED_CI_BASE_IMAGES` `@sha256`；② [架构方向矩阵](../../engineering/rust-governance/rust-engineering-contracts.design.md#boundary-matrix)的跨角禁区规则与合法共享核心/`dev` 互操作白名单；③ `host_docker` 特权目标白名单；④ 非 Cargo 顶层目录路径路由与分片成本覆盖表。
2. **单调边界不变量取代两步 `pending -> active` 微 PR**：
   - `select` / `graph-governance` 从 `policy_sha` 加载方向矩阵与禁区规则校验候选树：（a）禁止违反方向矩阵的逆向依赖或回流已退役伞包；（b）禁止 `lightweight` / `wasm32` Profile 传递引入禁区重运行时（如 `wasmtime`、`postgres`、`libp2p`），禁止 `production` Profile 传递激活 `test-support` 或 `test_tier_*`；（c）新包必须声明完整合法的 `[package.metadata.ci]` 且非空归属。
   - **单 PR 原子放行**：凡满足上述单调图不变量的新增文件、新增内部 Feature/依赖边及子包拆分，均在 **1 个业务/重构 PR 内原子校验通过**，废除 `evaluate_feature_policy` 的两步式 `pending -> active` 静态事实表；仅当需要**放宽 `policy_sha` 既有禁区或授予新 `host_docker` 特权**时才需独立策略前置 PR。
3. **消除全文件 SHA-256 脆弱锚点与 `vendor/` 全量悬崖**：
   - 对受审 `build.rs` 与缩放契约文件的保护由全文 64 位 SHA-256 哈希改为 `oasis7-ci` AST 结构契约校验（注释、格式化或无关函数演进不触发配置刷新与 `scope=full`）。
   - 对根 `Cargo.toml` `[patch]` 绑定的 `vendor/<crate>/` 代码修改，按 `cargo metadata` 解析真实反向依赖包闭包并在容器分片执行 `test_tier_required` 与对应 vendor 完整性测试，不再无差别退化至裸机 `scope=full`。

<a id="tier2-isolation-and-targeted-backpressure"></a>

### 5.5 支柱五：三层测试闭环与 Tier-2 精准归属包自动背压

| 执行层级 | 触发与墙钟目标 | 物理隔离合同 | 失败裁决与闭环背压规则 |
| --- | --- | --- | --- |
| **Tier 0 极速前置** | PR 同步必跑，`<= 45s` | `ci-runtime` / `ci-rust-build` 浅检出 | 执行切片边界、`verify-workflows --check`、`validate-config`、`rustfmt`、缓存配对与全图 `cargo tree` 禁区校验；失败即阻断下游编译启动 |
| **Tier 1 PR 必跑** | Ready PR 必跑，`P50 <= 8m, P90 <= 12m` | 100% 密封容器（除单一 `host-docker` 目标分片）；4 核有界并发 + LPT 分片 | 执行受影响包 `test_tier_required`、去重 Clippy/WASM、残余架构检查及命中背压包的定向升级目标 |
| **Tier 2 周期全量** | `main` 2–4h 定时 / 手动资格，`<= 90m` | **双池物理隔离**：<br>1. `cpu-parallel-pool`：多线程满核运行大容量/双压缩/状态矩阵；<br>2. `serial-timing-pool`：强依赖真实短挂钟/租约窗口的多节点 BFT 轮换与成员变更套件（如 `wire3_*`）独占 `--test-threads=1` 零争用执行 | **精准归属包自动背压**：当 Tier 2 某测试目标在 `main` 连续 **2 次**确定性失败（排除瞬态 Runner 丢失）时，`oasis7-ci health` 输出结构化 `degraded_owners`；在该套件恢复全绿前，`oasis7-ci plan` 对**后续触碰 `degraded_owners` 及其直接上游变更的 PR** 自动追加该归属包的 `test_tier_full` 目标（无关模块 PR 不受连坐） |

---

## 6. 跨层接口与声明式数据合同

| 合同对象 | Producer → Consumer | 身份与版本 | 顺序、幂等与缓存边界 | 失败与拒绝语义（Fail-Closed） |
| --- | --- | --- | --- | --- |
| **`[package.metadata.ci]`**（各包 `Cargo.toml`） | 业务 Crate → `oasis7-ci plan` / `check-graph` | `schema_version = 1`；键集闭合 | 同树解析幂等；不得声明 `allow_host_docker` 等特权字段 | 缺必填 `ring`/`domains`、含未知键或与 `policy_sha` 方向矩阵冲突时直接判败 |
| **`ci/policy.toml`**（中心策略与版本锁） | 仓库维护者 / `CI-Release` → `select`（取自 `policy_sha`）与 `validate-config` | `ci_version = "X.Y.Z"` + 镜像 `@sha256` + `policy_revision` | 特权段（`ci_version`、`host_docker_targets`、`boundary_exemptions`）在 PR 中仅认 `policy_sha` | 日常 PR 修改特权段由 `check-pr-boundaries.sh` 立即拒绝；候选新增未知顶层路径继续报 `UnknownInputsError` |
| **`selection.json` 三大物化契约** | `select`（`policy_sha` `/opt/oasis7-ci`）→ 生成工作流 / `oasis7-ci build` & `test` | `RuntimeEnvContract`、`CompileObligationSet`、`TestShardContract`（绑定 `policy_sha`/`source_sha`/`tested_sha`） | 列表按字节序确定性输出；候选执行侧 `0` 规划器导入 | 执行端核验 `tested_sha`、容器镜像摘要及分片集合划分不变量（非空、有序、两两无交集、并集等于不可变清单），失配硬失败 |
| **`full_tier_health.json` 背压状态** | `rust-full.yml` / `oasis7-ci health` → `select`（有界只读 API 查询最近已完成 `periodic-full` 回执） | 绑定 `rust-full.yml` workflow ID、失败测试目标名及归属 workspace package | 同 `main` SHA 幂等沿用 `same_sha_verified`；最新一次真实全量绿跑立即清空对应包 `degraded_owners` | API 不可达或历史不足时退回标准 `pr-fast` 选测（不因 GitHub API 抖动全仓锁死，亦不伪造发布 `verify()` 资格） |

---

## 7. 状态、幂等与信任边界（`policy_sha` vs `tested_sha`）

<a id="authority-and-release-protocol"></a>

1. **引擎与策略锚点只读继承自 `policy_sha`**：
   - 在 `pull_request` 事件下，`select` 严格从 `BASE_SHA`（`policy_sha`）读取 `ci/policy.toml` 中的 `ci_version`、特权白名单与边界方向矩阵，并调用对应受信任版本的 `oasis7-ci` 执行规划与门禁裁决（`oasis7-ci verify-gate`）。
   - 即使候选分支篡改本地文件，在未通过 `[Slice: CI-Release]` 合入 `main` 更新 `policy_sha` 前，无法改变当次 PR 的门禁判定代码、无法自授 `host_docker` 宿主执行权限、亦无法向共享缓存池写入任何字节（候选侧强制 `cache-mode: read` / `save-if: false`）。
2. **`oasis7-ci` 独立发版与秒级回滚状态机**：
   - **开发与离线回放态**：在独立发版分支修改引擎源码，运行完整 7.7 万行引擎单测 + **最近 100 次真实主干 PR Diff 离线回放基准**；
   - **预发布实证态**：构建候选基础镜像并在 `candidate-full`（只读缓存、不签发正式发布资格）与代表性路由回放中实证通过；
   - **原子激活态（`[Slice: CI-Release]`）**：单 PR 原子更新 `ci/policy.toml` 的 `ci_version` + 镜像 `@sha256`、`third_party/oasis7-ci/` 只读 bundle 及 `render-workflows` 产出的双工作流；
   - **一键回滚态**：若合入后遥测哨兵检出回归，直接单 Commit `git revert` 该 `CI-Release` 提交即可将云端镜像、`third_party/oasis7-ci/` 与双工作流原子回退至上一稳定版，无半成品中间态。

---

## 8. 部署、安全与控制面复杂度棘轮约束

1. **容器最小权限与 Socket 物理隔离**：候选容器强制 `--user 1001:1001 --init`、`packages: read`、`contents: read`，预检验证连接 `/var/run/docker.sock` 返回拒绝；仅可信 `main` 专用 WASM 生产者与显式列于 `policy_sha` `host_docker_targets` 的单一测试分片按受控宿主边界访问 Docker。
2. **20 GB 缓存池配额守卫**：维持 `CI_CACHE_REPOSITORY_BUDGET_BYTES = 20000000000` 与 `2.5 GiB` 轮换安全余量；清退 `ci-shared-native-trusted-v4` 等无 Writer 历史家族后，按活跃镜像摘要代数自动分级回收休眠条目。
3. **跨版本过渡开关生命周期棘轮（Version Flag GC Budget）**：
   - 仅当跨越 `CI-Release` 新旧 `policy_sha` 混合窗口确需双态兼容时，才允许引入带登记元数据的过渡开关 `{flag, target_version, introduced_pr}`；
   - **硬上限棘轮**：全仓同时存活的过渡开关数量强制 **`<= 3` 个**；开启第 4 个前必须物理删除已在 `main` 全量生效的旧兼容分支，阻止控制面再次堆积数十个永久死分支。

---

## 9. 质量、容量目标与约束组合可行性核算

| 场景 / 路径 | 环境与资源边界 | 目标阈值 | 跨边界关键路径成本拆解（可行性核算） | 验证入口 | 当前状态 |
| --- | --- | --- | --- | --- | --- |
| **常规代码 PR（单包或同环局部修改，约占 `70%+` PR）** | 标准 4-vCPU `ubuntu-24.04` Hosted Runner（只读热缓存） | **`P50 <= 8m`**<br>**`P90 <= 12m`** | Stage 1（`select` + `fast-preflight` 并行：`~1.2m`）+ Stage 3/4（密封容器内恢复距 `main` `<= 15` 提交的 `ordinary-workspace-v1` `~0.8m` + 增量编译与跑测 `~4.5–6.5m`；并行 `rust-baseline` Clippy `~4.5m` 与去重后残余 `rust-architecture` `~2.0m` 均短于主测试分支）+ Stage 5（`required-gate` `~0.3m`）≈ **`6.8m–8.8m`** | 滚动 50-PR 标准 Runner 遥测哨兵（剔除 `oasis7-priority-linux`） | 未验证（设计目标，待 Phase 2 实测签收） |
| **底层高扇出包或 `[patch]` `vendor/*` 改动（约占 `15%–20%` PR）** | 标准 4-vCPU 容器构建 + 4 路 LPT 容器分片（必要时 +1 路独立 `host-docker` 分片） | **受控慢路径 `<= 22m`**（消除 `50m+` 悬崖） | Stage 1（`~1.2m`）+ Stage 3（高新鲜度工作区缓存增量构建 + 剥离符号并发打包 `~9–12m`）+ Stage 4（容器化 4 分片 `test_tier_required` `~5–7m`）+ Stage 5（`~0.3m`）≈ **`15.5m–20.5m`** | 产物构建耗时与分片偏斜比（`<= 1.20`）遥测 | 未验证（待 Phase 1/2 落地复测） |
| **Tier 2 周期全量（`rust-full.yml`）** | 标准 Hosted Runner 矩阵 + 双池物理隔离 | **`<= 90m`**，确定性假阴性率 `0%` | 可信构建（`~35–45m`）+ 并行分片与 `--test-threads=1` 时间窗串行隔离池（消除 4 核争用超时，`~30–40m`）+ `explicit-full-gate`（`~0.5m`）≈ **`70m–88m`**（严格满足 4h 周期与 `< 4h` 健康阈值） | `oasis7-ci health` 与 `verify` 回执检查 | 未验证（待 Phase 2 止血验收） |

---

## 10. 四阶段平滑迁移路线与回滚边界

遵循“先清业务耦合与立单调图规则 -> 再正交化容器/编译/缓存/背压闭环 -> 再上拓扑编译器与 GC -> 最后物理封版只读”的无停机顺序推进，每阶段独立可回滚：

1. **Phase 1 — 业务断言剥离、去中心化配置与单调架构图门禁**：
   - 将 `cargo-dev-architecture.py` 内 `_RUNTIME_SEED_REFERENCES` 及 `scripts/ci-prepare-linux-gateway-{rustls,h2}-fixtures.py` 等业务专属校验迁回对应业务 Crate `tests/`，达成 CI 控制代码全量 **0 业务函数/源码片段引用**；
   - 引入 `crates/*/Cargo.toml` `[package.metadata.ci]` 与 `ci/policy.toml`（初期支持与 `ci-required-scope.json` 双向等价校验平滑切流），用 `policy_sha` 单调边界方向与禁区闭包校验替换 `evaluate_feature_policy` 两步 `pending -> active` 机制，并将 `[patch]` `vendor/*` 收敛至真实反向消费者闭包。
2. **Phase 2 — 全模式密封容器、全局编译去重、配对缓存与 Tier-2 精准背压**：
   - 将非 `host_docker` `inline` 迁入预制容器并统一 `host-docker` 独立分片；上线全局 `CompileObligationSet` 打掉 `rust-architecture` 跨模式重复编译；
   - 落地单一缓存家族注册表、清退 `ci-shared-native-trusted-v4` 僵尸缓存、修复镜像 ABI 预检并启用三维图失效主干缓存刷新；
   - 在 `rust-full.yml` 拆出 `--test-threads=1` 时间窗串行隔离池并接通连续 2 次确定性失败的归属包自动背压。
3. **Phase 3 — 单一拓扑编译器生成双工作流与历史 `*_version` GC**：
   - 落地 `oasis7-ci render-workflows` / `verify-workflows`，由单一拓扑规范生成 `rust.yml` 与 `rust-full.yml`（先对现有工作流做语义等价对照，再切为唯一生成源）；
   - 批量清理 25+ 个已全量生效的历史 `*_version` 兼容分支，启动活跃过渡开关 `<= 3` 棘轮。
4. **Phase 4 — `oasis7-ci v1.0.0` 双态封版与日常 PR 物理只读门禁**：
   - 将稳定内核封装进 `/opt/oasis7-ci/v1.0.0` 预制镜像与 `third_party/oasis7-ci/` 同源只读发行目录，将 7.7 万行引擎自检单测与 100-PR 历史回放门禁迁入独立发版流水线；
   - 在 `scripts/check-pr-boundaries.sh` 正式开启物理只读拦截，日常业务与普通维护 PR 禁改引擎与 `.github/workflows/*.yml`。

---

## 11. 验证设计与五道自动化防回退硬门禁

<a id="anti-regression-hard-gates"></a>

本设计要求将以下 **5 道机器可证的防回退硬门禁（`R1..R5`）** 固化为 Tier 0 / 本地 `quick` 与 `oasis7-ci` 发版必过检查，确保架构落地后无法在后续迭代中静默退化：

1. **R1 全包 AST 零业务标识门禁**：动态读取全仓 `Cargo.toml` 提取全体 package/target/目录名，对 `oasis7-ci` 全包（含规划、架构校验、构建、缓存、门禁全部模块）做 `ast.parse` 扫描，任何业务字面量或源码片段硬编码立即判红。
2. **R2 缓存读写配对完备性与容器全覆盖门禁**：静态解析生成工作流，断言：（a）每个 `cache/restore` 步骤均对应主干活跃 Writer Job 且双方容器镜像角色与哈希环境变量集合 100% 一致；（b）除显式 `host-docker` 隔离分片外，全部 Linux Rust 编译/跑测路径（含 `inline`）均声明非空预制 `container.image`。
3. **R3 编译去重与单包残余 Profile 预算门禁**：对工作区每个成员包做合成单文件改动仿真，断言跨 Job 同一编译单元出现次数 `<= 1`，且 `pr-fast` 下 `rust-architecture` 残余 `cargo check` 命令数 **`<= 4` 条**（防止未来新增规则再次把架构检查撑成十几分钟瓶颈）。
4. **R4 100-PR 历史真实回放与单 PR 演进无死锁仿真门禁**：每次 `oasis7-ci` 发版必跑最近 100 个主干真实 PR Diff 回放（断言零漏测、`scope=full` 比例不恶化），并自动仿真“新增 `.rs` 文件 / 新增合规内部依赖与 Feature / 拆出新合规子包 / 修改 `build.rs` 注释”四类标准研发动作在 **1 个原子 PR** 内 100% 无死锁通过（同时保留逆向越界与未知路径拒绝负例）。
5. **R5 生成工作流 `< 1s` 防篡改、物理只读与滚动遥测哨兵**：`verify-workflows --check` 守护生成工作流零手改漂移；`check-pr-boundaries.sh` 拦截非发版切片越权改动；`periodic-full` 自动输出滚动 50-PR 关键路径 Top-1 与缓存提交滞后告警。

---

## 12. 架构决策记录（ADR）与残余风险

### ADR-1：采用“预制容器内置 + 仓内同源只读发行目录”双态载体，而非初期跨私有仓 Submodule
- **选择理由**：直接物理拆出第二个私有 Git 仓在初期会引入 GitHub Token 跨仓拉取限制、离线沙箱与本地 `check-local.py` 断流、以及引擎与配置升级时的“跨两仓 PR 死锁”。双态同源载体结合 `check-pr-boundaries.sh` 物理只读门禁，既获得了与 `third_party/` 同等级别的“日常 PR 零手改”物理隔离和云端零检出速度，又保持了单原子 `CI-Release` PR 升级与 1-commit Revert 回滚的极简确定性。
- **复核触发条件**：当 `oasis7-ci` 连续稳定运行 `>= 3` 个正式版本且存在第二个仓库复用需求时，可直接将 `third_party/oasis7-ci` 的上游构建源迁入独立仓库，消费接口零变更。

### ADR-2：由单一拓扑规范编译生成 `rust.yml` / `rust-full.yml`，而非多层嵌套 `workflow_call`
- **选择理由**：GitHub Actions 对 `workflow_call` 存在嵌套层数、单 Job 输出总字节上限及 UI 日志折叠限制，且无法在静态阶段强制跨 caller/callee 的超时单调性与投影一致性。由 `oasis7-ci render-workflows` 确定性编译平面 YAML 配合 `< 1s` `verify-workflows --check` 与门禁禁改，兼得单一事实源、零运行时嵌套开销与完全透明的 Git Diff 审阅体验。

### ADR-3：用 `policy_sha` 单调边界矩阵与禁区闭包取代两步 `pending -> active` `feature_policy`
- **选择理由**：两步静态事实表未能提供超越“单调方向矩阵 + 禁区传递闭包”的真实安全增量，却在模块解耦期制造了数以百计的前置微 PR 与全量 CI 风暴。保留 `policy_sha` 对边界方向和禁区闭包的强制力、放开合规内部演进的单 PR 原子提交，可在安全边界零退化的前提下砍掉约 40% 的控制面摩擦。

### ADR-4：Tier 2 采用“精准归属包自动背压”，而非全局冻结主干或放任全量红灯
- **选择理由**：放任 `rust-full.yml` 红灯会使被裁剪出 PR 的重型测试失去兜底意义；而一处 BFT 慢测失败即全局冻结 58 个包的无关合入又会造成严重研发停摆。连续 2 次确定性失败后仅对触碰故障归属包及其直接上游的 PR 自动升级补跑该包 `test_tier_full`，精准对齐故障制造者与修复责任，同时保护无关模块极速交付。

### 残余风险与缓解边界
- **底层高扇出包物理编译耦合**：即使 CI 控制面完全固化，`oasis7_wasm_abi`（73% 下游）、`oasis7_proto`（58% 下游）与 `oasis7_domain_types`（50% 下游）的源码变更在物理上仍需重编大量下游 Rust 单元。本架构通过三维高新鲜度工作区缓存与单 PR 无摩擦拆包机制将慢路径封顶在 `<= 22m`，进一步压降编译量仍需业务侧持续推进底层协议 Trait/DTO 瘦身（如 #8242 / #8398 / #8828）。
