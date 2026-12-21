# CI 控制面通用引擎与业务策略解耦设计

- 状态：active execution contract（主架构已由 [#7344][r1] 与 [#7471][r2] 合入生效，残余棘轮与退役死代码收口由 [#7563][r3] 承接）
- 专业 owner：`repository_health_engineer`；安全、受信基线与容器隔离边界经独立审读闭环
- 固定审读基线：`nil-studio/oasis7@e1d796bdc71e42f0627ac2e53e38813c6f8f266c`
- 上游要求：[CI 控制面引擎、独立基础包与构建产物需求](ci-control-plane-and-artifacts.prd.md#req-ci-eng-001)、[PR 快速反馈与四小时完整回归][r4]、[未登记路径门禁][r5]
- 配套设计：[CI 分级执行设计](ci-tiered-execution.design.md)、[PR 快速反馈与周期完整回归分册](ci-pr-fast-and-periodic-full-design.md)、[CI 基础镜像](ci-base-images.design.md)
- 通用流程权威：[开发流程规范](../../engineering/workflow/source-of-truth.md)、[测试手册](../../../testing-manual.md#local-check-entry)

## 1. 问题、目标与非目标

### 1.1 问题与可量化基线

当前仓库 CI 控制面将**与业务无关的通用机制算法**（Rust 源码词法扫描、静态 `mod`/`#[path]`/`include!` 模块树解析、`cfg` 谓词求值、分片预算装箱、子进程测试监督）与**高度易变的 Oasis7 业务包拓扑配置**（包归属、双域覆盖责任、宿主 Docker 附属构建依赖、Clippy 转交目标、重型库拆批别名）混写在超长过程式脚本与工作流内联片段中：

| 控制面文件 | 基线规模（`e1d796bd`） | 硬编码业务包名数 | 核心耦合痛点 |
| --- | ---: | ---: | --- |
| 原 v0 Python 规划器（已随 `#10028` 退役，现由 [`tools/oasis7-ci/src/`](../../../tools/oasis7-ci/src/lib.rs) 接管） | `6,017` 行 | `41` 个 | 历史基线单文件混合词法/图引擎与 `ORDINARY_PARTITION_PACKAGES`、`DISTFS_CLIPPY_TARGETS`、`SUPPORT_PROFILES`（27 包硬编码元组）、`WORKSPACE_SUPPORT_HOST_PROFILES`、`new_pixel_platform_statement`、`oasis7_custody_worker` 等包名分支；仅 `changed_test_policy` 单个嵌套函数即达 `1,500+` 行 |
| [`scripts/ci-test-artifacts.py`](../../../scripts/ci-test-artifacts.py) | `4,321` 行 | `21` 个 | 历史基线作为构建与测试执行器，曾重复硬编码 `ORDINARY_PARTITION_PACKAGES`、`PORTABLE_REQUIRED_PACKAGES`、`oasis7_runtime` / `oasis7_chain_runtime` 宿主 Docker WASM 夹具与容器准入、`runtime-tests` 奇偶切分等策略，与规划器形成双端重复推导 |
| [`scripts/ci-tests.sh`](../../../scripts/ci-tests.sh) & [`rust.yml`][r6] | `1,894` / `6,486` 行 | 多处散落 | 历史基线中候选侧 `ci-tests.sh` 曾动态 `importlib` 加载工作区旧 Python 规划器读取 `SUPPORT_PROFILES` 与 `WORKSPACE_SUPPORT_HOST_PROFILES`；`rust.yml` `workflow-plan` 曾重复硬编码 `oasis7_chain_runtime` 裁定 `ordinary_candidate_image` |
| [`scripts/ci-required-scope.json`](../../../scripts/ci-required-scope.json) | `3,200+` 行 | 全仓配置 | 仅承载部分路径与目标列表，同源包级物理能力散落在上述四处，模块拆分/下线极易单侧漏改 |

这种耦合直接引发三类高频工程故障：
1. **架构重构期单侧漏改引发静默慢速回退或容器路由分裂**：当工作区拆分新包（如从 `oasis7` 迁出 `oasis7_runtime_host`）、下线模块（如 `oasis7_custody_worker`、`launcher_web`）或调整双域包（如 `oasis7_game_client`）时，遗漏任一脚本的硬编码集合会导致普通 PR 静默跌落 `test_policy_changed=true` / 宿主单分片（耗时从 `~7–8m` 退化至 `40m–50m`），或使 `rust.yml` 容器调度与 `ci-test-artifacts.py` 预检冲突。
2. **大闭包高耦合放大局部修改副作用**：通用 Rust 语法分析逻辑与特定业务包的豁免钩子交织在同一函数作用域内，修复词法边界易误触业务包隐式假设，且单测被迫频繁拉起临时 Git 仓与 `cargo metadata` 子进程。
3. **业务属性微调被迫触碰共享控制代码**：调整包的容器准入、support host 路由或拆批属性需直接修改核心 Python/Shell 脚本，增加并发 PR 冲突与跨 `policy_sha` 演进摩擦。

### 1.2 设计目标

1. **三层单向解耦（引擎零业务标识）**：将 CI 控制面拆分为 **L1 纯机制引擎层（`tools/oasis7-ci/src/`）** → **L2 可组合能力契约层（Capability Schema）** → **L3 统一策略真值与物化执行层**；强制 `tools/oasis7-ci/src/*.rs` 对全仓动态提取的 package 名、target 名与目录名保持 **`0`** 字面量引用（由 `oasis7-ci r1-audit` 审计）。
2. **单一主键可组合注册表无损承接双域与多组拓扑**：以 `<pkg>` 为唯一主键建立 `package_capabilities` 注册表，支持 `ordinary` 与 `workspace_support` 可组合双域责任（无损保留 `oasis7_game_client` / `oasis7_browser_game_client` 完整覆盖与有界快速交接）及跨版本增删改名规则。
3. **一次物化规划、全执行侧零规划器代码耦合**：由运行在受信 `policy_sha` 的原生 `oasis7-ci plan` 一次物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`；下游 `rust.yml` `workflow-plan`、`scripts/ci-test-artifacts.py` 与 `scripts/ci-tests.sh` 均按契约直读，实现候选执行侧直接与间接 **`0` 规划引擎导入耦合**。
4. **受信二进制引导隔离、独立重放基准与零业务耦合门禁**：通过受信引导器 `scripts/governance/ci_launcher/oasis7_ci_launcher.py` 校验并解析冻结发布包 `third_party/oasis7-ci`（配合 `scripts/governance/ci_gate/trusted_baseline_contracts.py` 阻断候选工作区污染）；以回放语料与契约测试核验行为等价；在 `oasis7-ci r1-audit` 与 `scripts/check-ci-scope-paths.py` 固化全仓 `Cargo.toml` 动态词表门禁与分片路由探针。

### 1.3 非目标（Non-Goals）

- **不在 JSON 中发明图灵完备规则 DSL 或换皮单包钩子**：通用词法分析、模块路径解析、布尔 `cfg` 求值与分片预算算法留在零业务字面量的原生 Rust 引擎模块（`tools/oasis7-ci/src/`）；配置层仅声明通用物理能力特征，严禁传入业务函数名、宏名或 AST 谓词。
- **不放宽 `policy_sha` 与 `tested_sha` 信任边界**：候选分支（`tested_sha`）无权通过修改候选配置自授 `excluded`、跳过反向消费者或为需宿主 Docker 的构建解除容器隔离限制。
- **不改变外部 GitHub 分支保护接口**：`required-gate`、`explicit-full-gate` 的外部检查名称、失败阻断语义与 `periodic-full` 四小时全量回归覆盖范围保持不变。

---

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-5a8a5112-cacd-4e72-aa09-e64b37d68916`；[REQ-CI-ENG-001](ci-control-plane-and-artifacts.prd.md#req-ci-eng-001) | [三层解耦架构](#three-layer-architecture) | 维护 L1 `tools/oasis7-ci` 零业务字面量引擎、L2 `package_capabilities` 双域能力注册表与 L3 双物化执行契约，并通过 `r1-audit` 阻断业务标识回流 | CLI、投影与零耦合审计单测：[`tools/oasis7-ci/tests/cli_contracts.rs`][r7]、[`tools/oasis7-ci/tests/plan_projection_contracts.rs`][r8]、[`tools/oasis7-ci/tests/security_regressions.rs`](../../../tools/oasis7-ci/tests/security_regressions.rs) | 产品适用性：N/A；reason=CI 原生规划引擎三层解耦与零业务耦合门禁；scope=`tools/oasis7-ci`、`selection.json` 与执行侧契约读取 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归][r4] | [三层解耦架构](#three-layer-architecture) | 剥离零业务标识的纯机制引擎层（`tools/oasis7-ci/src/`），同时切断 `ci-test-artifacts.py` 与 `ci-tests.sh` 对规划引擎的代码耦合依赖 | 契约集成测试与导入隔离审查：[`tools/oasis7-ci/tests/cli_contracts.rs`][r7]、[`tools/oasis7-ci/tests/plan_projection_contracts.rs`][r8]、[`scripts/tests/ci-support-profiles.test.py`][r9] | 产品适用性：N/A；reason=纯 CI 控制面架构分层与通用引擎抽离，不涉及游戏规则、玩家客户端或世界状态；scope=CI 原生 Rust 规划引擎（`tools/oasis7-ci`）、产物执行器与 shell 驱动。Hosted 十分钟 P95 由生产窗口遥测独立验收 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归][r4] | [声明式能力契约](#capability-schema-contract) | 以 `<pkg>` 为唯一主键建立可组合 `package_capabilities` 注册表（保留双域包语义）并定义跨版本包增删改名配对规则 | 双域与包增删改名正反例契约测试：[`tools/oasis7-ci/tests/cli_contracts.rs`][r7]、[`tools/oasis7-ci/tests/planner_r4_replay_contracts.rs`][r10] | 产品适用性：N/A；reason=CI 包级能力声明、双域覆盖与跨版本拓扑配对治理；scope=`scripts/ci-required-scope.json` 与 `tools/oasis7-ci/src/plan_schema.rs` |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归][r4] | [显式执行契约](#explicit-execution-contract) | 物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`，对齐 `rust.yml` 容器路由、`ci-test-artifacts.py` 与 `ci-tests.sh` 并执行独立重放基准校验 | 产物、容器路由与 support 回归测试：[`scripts/tests/ci-formal-process.test.py`](../../../scripts/tests/ci-formal-process.test.py)、[`scripts/tests/ci-workflow.test.py`][r11] | 产品适用性：N/A；reason=CI 规划产物到工作流、产物执行器及 support 驱动的内部契约治理；scope=`selection.json`、`rust.yml`、`ci-test-artifacts.py`、`ci-tests.sh` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁][r5] | [权威隔离与完整性](#authority-and-digest-isolation) | 从 `policy_sha` 精确提取 `third_party/oasis7-ci`、`ci/policy.toml` 与 `scripts/governance`（覆盖 `rust.yml`、`check-local.py` 与 `ci-local-check-plan.py`），经 `oasis7_ci_launcher.py` 校验引导阻断候选污染并纳入 `DefinitionDigest` | 跨入口引导、artifact 往返与摘要单测：[`scripts/tests/ci-workflow.test.py`][r11]、[`scripts/tests/ci-local-check.test.py`][r12]、[`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`scripts/governance/ci_launcher/test_oasis7_ci_launcher.py`](../../../scripts/governance/ci_launcher/test_oasis7_ci_launcher.py) | 产品适用性：N/A；reason=CI 控制路径登记、跨入口安全提取与受信二进制/脚本隔离；scope=`tools/oasis7-ci/**`、`third_party/oasis7-ci/**`、`scripts/governance/ci_launcher/oasis7_ci_launcher.py`、`check-local.py`、`ci-local-input.py`、`ci-local-check-plan.py`、`ci-full-result.py` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁][r5] | [防耦合门禁与演进](#anti-coupling-gate-and-rollout) | 动态解析全仓 `Cargo.toml` 词表执行 L1 `r1-audit` 零业务字面量禁令，补齐完整计划防回退探针，并按显式版本支持矩阵约束回滚顺序与垫片退出条件 | 静态门禁、路由探针与混合版本矩阵单测：[`tools/oasis7-ci/tests/security_regressions.rs`](../../../tools/oasis7-ci/tests/security_regressions.rs)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py) | 产品适用性：N/A；reason=CI 动态防耦合门禁、混合版本支持矩阵与 Hosted 遥测收口；scope=`tools/oasis7-ci/src/r1_audit.rs`、`scripts/check-ci-scope-paths.py` 及生产验收 |

---

## 3. 当前状态、目标状态与差距

| 维度 | 当前状态（基线 `e1d796bd`） | 目标状态 | 核心差距与实施承接 |
| --- | --- | --- | --- |
| **Rust 静态源码与 `cfg` 分析** | 历史基线内嵌于旧 v0 Python 规划器（约 `1,800` 行闭包），夹杂 `oasis7_custody_worker` 与 `pixel_world_bridge` 特判 | 收敛为原生 Rust `tools/oasis7-ci/src/rust_lexer.rs` 与 `graph_reconcile*.rs`，零业务标识，平台假定通过闭合枚举配置传入 | 抽离词法、模块挂载、`type_body`/`body` 属性归属与 `cfg` 求值器，并随 `#9769` / `#10028` 完成原生 Rust 接管与 v0 Python 代码清退 |
| **包能力建模与多版本拓扑配对** | 包归属分散在 `oasis7_required_packages`、`SUPPORT_PROFILES`（27 包）、`WORKSPACE_SUPPORT_HOST_PROFILES` 等多处；双域包耦合在过程分支 | 单一 `<pkg>` 主键表 `package_capabilities` 可组合声明 `ordinary_package` 与 `support_profile`；由 `tools/oasis7-ci/src/plan_schema.rs` 与 `graph_reconcile.rs` 分层执行 Schema 自洽校验与同树 `Cargo.toml` 配对校验 | 建立可组合能力 Schema 与跨版本 add/remove/rename 校验及 Rust 集成契约单测 |
| **全链路执行消费者解耦** | `rust.yml` `workflow-plan`、`ci-test-artifacts.py` 与 `ci-tests.sh`（全部 3 处 `importlib` 动态加载旧 planner）曾各自重复推导容器资格、分片与 support/WASM 编译路由 | `selection.json` 物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`；在生效终态（`S5`）三处消费者全部直读物化契约，候选侧直接与间接 `0` 规划引擎耦合 | 对齐 `rust.yml` 容器输出、改造 `ci-test-artifacts.py` 与 `ci-tests.sh` 全部直读物化契约 |
| **受信提取布局与离线引导启动** | 早期仅单文件拷贝顶层脚本，宿主进程加载基线模块易受候选 `sys.path` 干扰 | 从 `policy_sha` 校验并提取 `third_party/oasis7-ci`、`ci/policy.toml` 与 `scripts/governance` 至隔离 `$authority`（覆盖 GHA、`check-local.py`、`ci-local-check-plan.py`），由 `oasis7_ci_launcher.py` 验签复用预置二进制或离线 `--locked --offline` 引导 | 原生 `oasis7-ci` 发布包引导器、`trusted_baseline_contracts.py` 与跨入口契约单测闭环 |
| **独立等价校验、回滚矩阵与防回退** | 缺少新旧算法独立对照与混合版本矩阵；`check_ci_fast_path_health()` 仅测 `changed_test_policy()` 局部抽样 | `PR 3/5` 对照保留的独立旧算法与固定历史快照校验；`check-ci-scope-paths.py` 补齐完整路由探针与动态 `Cargo.toml` AST 禁令；按显式支持矩阵管理回滚与垫片退出 | 落地动态 AST 门禁、完整路由场景探针、版本支持矩阵测试与 Hosted 遥测收口（`PR 2/5`–`PR 5/5`） |

---

## 4. 三层解耦架构与单向依赖边界

<a id="three-layer-architecture"></a>

控制面按职责与信任域严格划分为单向依赖的三层；**在当前生效终态（`S5`，原生 `oasis7-ci` 接管且旧 v0 Python 引擎已随 `#10028` 物理退役），冻结发布包 `third_party/oasis7-ci/`（源自 `tools/oasis7-ci/src/`）仅由受信规划与门禁侧（`$RUNNER_TEMP/ci-authority` 及本地 `check-local.py` / `ci-local-check-plan.py` 隔离提取目录）及静态审计加载，候选构建/执行侧（`scripts/ci-test-artifacts.py` 与 `scripts/ci-tests.sh`）仅直读物化 `selection.json` 双契约**：

```mermaid
flowchart TD
    subgraph PolicyTrusted["可信基线侧 (policy_sha -> $authority / ci-authority artifact)"]
        CFG["L3a 统一策略真值数据\nci/policy.toml + scripts/ci-required-scope.json\nscripts/ci-formal-process-suites.json"]
        LAUNCH["受信发布包解析与离线引导器\nscripts/governance/ci_launcher/oasis7_ci_launcher.py\n(非 symlink/checksum 校验 + 引导 third_party/oasis7-ci)"]
        SCHEMA["L2 可组合能力与计划契约层\ntools/oasis7-ci/src/plan_schema.rs + policy.rs\n(分层结构/同树拓扑校验 + 双域派生投影)"]
        ENG["L1 纯机制引擎层 (R1 0 个工作区包/目标字面量)\ntools/oasis7-ci/src/rust_lexer.rs + graph_reconcile.rs\ncompile_dedup.rs + execute_lane*.rs"]
        PLAN["L3b 原生规划协调入口 (oasis7-ci plan)\ntools/oasis7-ci/src/planner_cache_dedup.rs + plan_projection.rs\n(物化 ordinary & support 双契约)"]
        HELPERS["受信门禁、治理与结果判定组件\noasis7-ci (verify-gate / execute-lane / full-result)\nscripts/governance/ci_gate/trusted_baseline_contracts.py\nscripts/ci_process_runner.py + scripts/ci-full-result.py"]
    end

    SEL["不可变计划产物 selection.json\n(ordinary_execution_contract +\nworkspace_support_execution_contract + 身份 SHA)"]

    subgraph CandidateExec["候选调度与执行侧 (S5 终态零规划器代码耦合)"]
        WF["工作流容器调度投影\n.github/workflows/rust.yml workflow-plan\n(直读 candidate_container_eligible)"]
        ART["普通产物构建与分片执行器\nscripts/ci-test-artifacts.py\n(验签直读普通契约 + 标准库用例奇偶/LPT 分配)"]
        SUP["Support Shell 驱动\nscripts/ci-tests.sh\n(直读 support 契约与纯 JSON，零规划器导入)"]
        CANARY["R1 零业务耦合审计与完整路由探针\noasis7-ci r1-audit + scripts/check-ci-scope-paths.py"]
    end

    LAUNCH --> PLAN
    LAUNCH --> HELPERS
    CFG --> SCHEMA
    SCHEMA --> PLAN
    ENG --> PLAN
    PLAN --> SEL
    SEL --> WF
    SEL --> ART
    SEL --> SUP
    SEL --> HELPERS
    CFG --> CANARY
    ENG --> CANARY
```

### 4.1 各层职责与硬边界

1. **L1 纯机制引擎层（`tools/oasis7-ci/src/`，冻结同步至 `third_party/oasis7-ci/`）**：
   - 独立零外部运行时依赖的原生 Rust 基础包，输入输出均为显式结构化类型与确定性 JSON/TOML 序列化视图。
   - **硬禁令（MUST NOT，`R1`）**：不得出现仓库内任何 workspace/standalone package 名、`lib`/`bin`/`test` target 名或 `crates/*`、`tools/*` 业务子目录字面量（涵盖 `oasis7_*`、`launcher_web`、`wasm_build_suite`、`pixel_world_bridge` 等全部存量与未来新增包，由 `oasis7-ci r1-audit` 强制校验）；不得发起任何网络 I/O 或读取隐式全局环境变量改变选测结论。
   - 包含核心内聚模块组：
     - `rust_lexer.rs` 与 `graph_reconcile*.rs`：Rust 源码词法分词、`include!` / `include_bytes!` / `include_str!` 提取、静态 `mod` / `#[path]` 路由闭合、结构体/枚举与函数稳定词法归属、参数化平台/feature 集合上的 `cfg` 求值及跨树拓扑对账。
     - `execute_lane*.rs`、`compile_dedup.rs` 与 `tier2_partition.rs`：基于成本映射表、预算阈值与可切分库能力特征，一次性计算紧凑分片集合（`artifact_partitions`）、`universal-v2` 资格、Formal 执行计划与 support 分区映射。
     - `plan_schema.rs` 与 `policy.rs`：分层执行 `ci/policy.toml` 与 `package_capabilities` 静态 Schema/字典序/归属自洽校验及同树根 `Cargo.toml` 成员双向对齐校验，拒绝未知键、非法类型、路径逃逸或物理冲突组合，并派生 `ordinary`、`workspace_support` 与 `wasm` 视图。

2. **L2 可组合能力契约层（Capability Schema）**：
   - 将原本隐含在过程式分支中的业务特例显式建模为以 `<pkg>` 为唯一主键的可组合能力声明（详见 §6.1）。
   - **跨包通用性准入准则**：新增的每一个 capability 字段必须表达可复用的物理构建、运行环境或隔离属性；严禁为单一业务模块定制一次性布尔开关或将业务函数/宏标识符编码进配置。

3. **L3 统一策略真值与物化执行层（Coordinators & Executors）**：
   - `ci/policy.toml` 与 `scripts/ci-required-scope.json` 作为静态拓扑策略、包能力注册表（`package_capabilities`）、路径规则、快速目标库存与 SHA-256 锚点的**权威数据真值源**。
   - `oasis7-ci plan`（`tools/oasis7-ci/src/planner_cache_dedup.rs` 与 `plan_projection.rs`）消费受信规划请求与比较树事实，在 `selection.json` 中同时物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`。
   - `.github/workflows/rust.yml` `workflow-plan`、`scripts/ci-test-artifacts.py` 与 `scripts/ci-tests.sh` 在 `S5` 均直读物化契约与纯标准库 JSON/TOML 逻辑执行，候选侧零规划引擎代码导入耦合。

<a id="precise-selection-authority-handoff"></a>

### 4.2 精确选测的机制与独立核验接缝（Target，尚未启用）

[精确选测的结构化合同](ci-tiered-execution.design.md#ci-precise-contract-selection) 保留三层方向、同树全集登记、执行侧零引擎导入。优先独立交付 registry/架构/平台路由、目标与依赖 kind 传播、真实测试目标执行；不以新增双树 Cargo Oracle 为前置。旧版本始终按现有必要范围执行。

- L3 在轻量 select 读取固定 Git 树与可信配置，L1 只接收不可变事实并做有限图计算，零 Git/Cargo/网络 I/O、零业务字面量。L2 复用现有能力/目标/环境合同，不引入平行表或业务特判。声明图与实际 Cargo 激活图分开，候选事实不授予权威。L3 一次物化架构矩阵、平台资格、编译与行为义务及 job 投影；仅内部 selection.json 演进不必等待共用 select，新增顶层 workflow 输出或共享投影按共用 select 及共享文件单飞推进。
- 仅未来存在真实需求且净收益成立时新增独立 Cargo Oracle。架构图与源级规则检查已收敛至原生 `oasis7-ci check-graph --architecture-rules`（`tools/oasis7-ci/src/arch_check.rs`，替代历史候选 Python 架构脚本）；现有受信 feature policy 检查不能替代实际多树图核验。新增对账器及完整可执行依赖闭包须从 `policy_sha` 提取至隔离 `$authority`，固定工具链，使用 `python3 -I`（或清理环境并使用 `python3 -P` 的等价隔离）及仅受信模块加载路径；禁止从候选 checkout 导入脚本、接受候选工具配置/执行入口作为权威。必要比较树在隔离临时目录只读物化，以固定锁、受控 Cargo cache 和实际命令解析；未知或缺证不获裁剪资格。
- 对账器从受信旧合同及拟省略边界独立计算应查根/配置，不依赖候选输出限定；逐项验证实际旧新解析与保守计划覆盖。现有 architecture report 只保留哈希并删除正文，不能验证新义务。新增版本必须在受信步骤生成有界结构化核验摘要（必要时受管 artifact），包含 schema/核验器版本、policy/source/tested/tree、比较树、plan digest、run/attempt、应查与实际已查配置集合或其规范化摘要、结果及报告 digest。Gate 从可信计划与策略重建期望范围并比较身份、完整覆盖及成功状态，拒绝缺证、伪造/混用身份、候选自授、漏核、异常跳过和失配；仅哈希格式或 job 成功不充分。摘要若无法可靠绑定完整集合，则上传受控正文并由受信 Gate 实际读取校验。
- 原 Feature policy 检查、候选实际架构/编译/行为执行与独立对账职责不混用。已有 baseline/architecture 上下文继续校验，任何 Stage 3 失配在当轮静态 DAG 直接失败，不能动态恢复已 skipped Job；原安全范围仅可在 Stage 1 静态回退或新一次完整运行。必要时按旧受信版本回退，不放宽门禁。

上述为目标接缝，具体 schema/版本与核验根须有实际证据及独立评审，不将预研当作已生效能力。保持[当前权威隔离](#authority-and-digest-isolation)、固定治理测试与派生键双态迁移要求。

---

## 5. 权威隔离、精确提取布局与受信启动契约

<a id="authority-and-digest-isolation"></a>

模块拆分必须严守 `policy_sha` 权威边界，并保证跨全部提取入口、跨 Runner Job、`FIXED_TESTS` 临时仓夹具与既有同目录受信脚本的 100% 启动兼容：

1. **以 `policy_sha` 为权威根的精确树校验、归档解包与全入口覆盖**：
   - **前置树校验与安全解包**：在 [`.github/workflows/rust.yml`][r6] `select` 步骤、本地检查入口 [`scripts/check-local.py`](../../../scripts/check-local.py)（支撑 `--profile affected` / `--profile formal`）以及 [`scripts/ci-local-check-plan.py`](../../../scripts/ci-local-check-plan.py) 中，从 `policy_sha` 提取 `ci/policy.toml`、`scripts/governance`、`third_party/oasis7-ci` 及策略 JSON 时必须统一：
     1) **先**扫描 `git ls-tree -r "${policy_sha}" -- <tree_rel>`，确认全部条目均为 `100644` 或 `100755` regular blob（发现 `120000` symlink 或 `160000` gitlink 在解包前立即硬失败）；
     2) 通过 `git archive --format=tar` 读取并在解包循环中拒绝绝对路径与 `..` 穿越后落盘至隔离 `$authority/rust-plan` 目录；`check-local.py` 与 `ci-local-check-plan.py` 同步记录受信策略与规划器版本/摘要元数据。
     3) **测试夹具与跨 Job `ci-authority` 往返**：工作流与本地检查测试夹具（[`scripts/tests/ci-workflow.test.py`][r11]、[`scripts/tests/ci-local-check.test.py`][r12]、[`scripts/tests/ci-support-profiles.test.py`][r9]）以及跨 Runner Job 的 `ci-authority` artifact 上传/下载均保持同一隔离目录契约（历史 v0 Python 引擎子树解包路径已随 `#10028` 退役）。

2. **冻结发布包离线引导器 `oasis7_ci_launcher.py` 与受信 Python 契约隔离**：
   - **预置二进制摘要核验与空 `CARGO_HOME` 离线引导**：[`scripts/governance/ci_launcher/oasis7_ci_launcher.py`](../../../scripts/governance/ci_launcher/oasis7_ci_launcher.py) 递归校验 `third_party/oasis7-ci` 非 symlink、`.cargo-checksum.json` 覆盖率、零预编译二进制混入以及 `RELEASE_MANIFEST.json` 的 `source_tree_sha256`；当容器预置 `/opt/oasis7-ci/<ci_version>/bin/oasis7-ci` 或本地内容寻址缓存匹配源码树摘要时 `<10ms` 直接命中，冷未命中时在隔离空 `CARGO_HOME` 下执行 `cargo build --release --locked --offline` 完成引导。
   - **受信 Python 辅助脚本环境隔离**：`workflow-governance` 与结果汇总等剩余受信 Python 入口（如 [`scripts/governance/ci_gate/trusted_baseline_contracts.py`](../../../scripts/governance/ci_gate/trusted_baseline_contracts.py) 与 [`scripts/ci-full-result.py`][r13]）统一以 `env -u PYTHONPATH python3 -I` 启动，[`scripts/ci-local-input.py`](../../../scripts/ci-local-input.py) 显式绑定隔离 `policy` 目录配置，彻底阻断候选工作区 `sys.path` 污染（原 v0 Python `-P` 启动器已随 `#10028` 物理移除）。

3. **`DefinitionDigest` 全集哈希绑定**：
   - [`scripts/ci-full-result.py`][r13] 与 `oasis7-ci full-result definition-digest` 计算 `DefinitionDigest` 时，除哈希既有策略清单（含 `ci/policy.toml`、`scripts/governance/ci_launcher/oasis7_ci_launcher.py` 等存在性感知）外，通过 `git ls-tree -r "${revision}" -- tools/oasis7-ci third_party/oasis7-ci` 按路径字典序纳入全部原生引擎文件 blob（旧提交无对应目录时树查询为空，历史摘要保持兼容）。

4. **控制面归属与 Rust 集成契约 / Python 治理测试登记**：
   - `tools/oasis7-ci/**`、`third_party/oasis7-ci/**` 与 `ci/policy.toml` 归入共享总控路径（禁止登记进窄化豁免表 `scoped_control_paths`）；[`tools/oasis7-ci/tests/cli_contracts.rs`][r7]、[`tools/oasis7-ci/tests/plan_projection_contracts.rs`][r8] 与 `phase4_atomic_multicore.rs` 等 19 个原生 Rust 集成契约测试套件通过 `cargo test --manifest-path tools/oasis7-ci/Cargo.toml --locked` 校验 CLI 协议、双契约投影、门禁裁决、R1 零业务耦合与路径安全回归。
   - 活跃 Python 控制脚本继续遵循 `scoped_control_paths` 与 `python_control_contracts` 键集合对齐不变量，并配合 [`scripts/tests/ci-workflow.test.py`][r11] 的 `set(EVOLVING_POLICY_TESTS) <= set(FIXED_TESTS)` 红线执行“固定 BASE 安全红线子集 + 候选完整回归”分层。

5. **配置项双层权限分级与分层同树拓扑配对规则**：
   - **静态配置自洽校验与同树 `Cargo.toml` 对齐分层**：`tools/oasis7-ci/src/plan_schema.rs` 与 `graph_reconcile.rs` 将校验拆为两层：（a）**纯配置结构、字典序与有效归属校验**（在 `oasis7-ci validate-config` 与完整库存展开中无条件执行，不依赖工作区存在根 `Cargo.toml`，兼容合成控制面测试仓）；（b）**同树根 `Cargo.toml` 成员双向全集对齐校验**（在存在根 `Cargo.toml` 的拓扑分析路径校验 `policy_sha` 配置 ↔ `policy_sha` `Cargo.toml`，并在候选 `baseline` 的 `scripts/check-ci-scope-paths.py` 中校验候选配置 ↔ 候选 `Cargo.toml`），绝不拿旧 `policy_sha` 注册表直接硬套候选新 `Cargo.toml`。
   - **旧 `policy_sha` 下候选包新增 / 删除 / 重命名的单调安全规则**：
     - **新增成员（`pkg in candidate_members - policy_members`）**：`policy_sha` 规划器识别到工作区新增未见于 `policy_sha.package_capabilities` 的成员包时，禁止将其视为忽略或免检，自动按**保守单调覆盖**纳入必跑构建/测试与宿主安全默认（不允许候选配置自授跳过或放宽容器隔离），同时候选 `baseline` 的 `check-ci-scope-paths.py` 强制校验候选 `package_capabilities` 已为该新包补齐合法声明（合入 `main` 后下一轮 `policy_sha` 即原生生效，无需拆两步前置 PR）。
     - **删除成员（`pkg in policy_members - candidate_members`）**：保留对 `base`/`policy` 侧该旧包全部反向消费者的完整覆盖与 `rust_baseline` / `workflow_governance` 检查，仅在生成针对 `tested_sha` 源码树的 `cargo` 目标参数时过滤已不存在的旧 manifest 目标；候选 `check-ci-scope-paths.py` 校验候选注册表已同步移除残留键。
     - **重命名成员**：等价于旧名删除 + 新名新增的双端并集覆盖，两端反向消费者与新包目标均不得遗漏。
   - **缩减覆盖与隔离类字段仅认 `policy_sha`**：对既有成员修改 `ordinary_fast_component_rules`、关闭 `full_tier_requires_host_docker`、移除 `ordinary_package`/`support_profile` 或调整 `distfs_clippy_contract_version` / `distfs_clippy_target_keys`，在当次 PR `select` 中一律以 `policy_sha` 为准；独立 `scripts/ci-ordinary-harness-costs.json` 中单调增补的 `ordinary_harness_costs`、保序非空路径规则及受控治理单测登记沿用 `ordinary_scope_config_slice_version=2` 单 PR 快速收敛。

---

## 6. 跨层接口与声明式数据合同

<a id="capability-schema-contract"></a>

### 6.1 单一主键可组合注册表 `package_capabilities`（无损支持双域包）

所有工作区成员包的策略特征收敛至 `scripts/ci-required-scope.json` 的单一顶层字典 `package_capabilities`（伴随 `package_capabilities_version: 1`，键按 `<pkg>` 字节字典序严格排列）：

- **可组合双域覆盖模型（解决 `tier_role` 互斥失真）**：实仓中 `oasis7_game_client` 与 `oasis7_browser_game_client` 同时承担 `oasis7_required_packages`（含快速目标与有界 private adapter inline 交接）与 `SUPPORT_PROFILES`（含宿主 runner 与 portable/host/security 混改保护）双重职责；`oasis7_consensus` / `oasis7_distfs` / `oasis7_net` / `oasis7_node` 则属于独立组件组。因此，**不采用二选一互斥枚举**，而是通过正交可组合字段声明各包覆盖责任：
  - `ordinary_package`: `bool`（必选；唯一权威派生 `oasis7_required_packages` 集合）；
  - `support_profile`: 可选闭合对象 `{"profile_id": str, "partition": "custody" | "other", "requires_host_runner": bool, "extra_features": list[str], "wasm_compile_feature_sets": list[list[str]]}` 或 `null`（唯一权威派生当前全部活跃 support 包的 `SUPPORT_PROFILES`、`support_partitions()`、`WORKSPACE_SUPPORT_HOST_PROFILES` 及 WASM 编译组合检查，模块增删如 `oasis7_custody_worker` 下线时无需维护固定包数常量；允许与 `ordinary_package: true` 同时启用以无损表达双域包，保持 `full_plan()` 双侧完整库存及有界快速交接语义不变）；
  - `inline_dedicated_partition`: `bool`（可选，默认 `false`；物理约束：仅当 `ordinary_package == true` 时允许为 `true`）；
  - `compact_non_runtime_excluded`: `bool`（可选，默认 `false`；仅 `ordinary_package == true` 有效，声明该重型包被选中时禁止收缩为紧凑 `artifact_partitions`）；
  - `required_wasm_build`: `bool`（可选，默认 `false`；唯一权威派生 `oasis7_required_wasm_packages`，支持 `oasis7_agent_api` 等非 `ordinary` 包开启）；
  - `full_tier_requires_host_docker`: `bool`（可选，默认 `false`；声明全量测试或风险目标需宿主机 Docker 守护进程，禁止进入 `--user 1001:1001` 无 Docker socket 容器）；
  - `host_docker_wasm_fixtures`: 可选枚举列表 `list["builtin_test_modules" | "provider_preview_wasm"]`（默认 `[]`；声明测试运行前需由宿主 Docker `build-wasm-module.sh` 物化的内置 WASM 夹具，与 `full_tier_requires_host_docker` 同源校验）；
  - `splittable_lib_harness`: 可选闭合对象 `{"logical_alias": str, "universal_v2_anchor": bool}`（声明库测试二进制逻辑别名及 `universal-v2` 奇偶拆批锚点）；
  - `group_library_proof`: 可选闭合对象 `{"group": str}`（权威派生 `ORDINARY_GROUP_LIBRARIES` 组件组库目标证明；`distfs` 严格 Clippy 转交目标由 `distfs_clippy_contract_version` 和 `distfs_clippy_target_keys` 引用同一 `ordinary_fast_targets` 库存，可信规划器物化至 `ordinary_execution_contract.delegated_clippy`，候选执行器独立核对；B2c 起两条原始 lint argv 从 `distfs_clippy_commands` 一处读取（严格验证 DistFS 包归属及二进制入口），由独立候选执行器和 Shell 原位路径消费，保持原命令及唯一执行方）；
  - `platform_cfg_assumptions`: 可选闭合对象，**仅限标准 Cargo/rustc 平台与 feature 事实**（`assumed_target_archs`: `["x86_64" | "aarch64" | "wasm32"]` 子集、`known_target_features`: 真实存在于该包 `Cargo.toml` `[features]` 的列表、`external_ffi_bridge_group`: 有效组名；严禁传入业务函数名、宏名或 AST 片段）。
  - **全覆盖准入不变量**：每个工作区成员包必须至少命中 `ordinary_package == true`、`support_profile != null` 或 `package_groups.<pkg>` 非空有效业务组之一，禁止通过配置制造无门禁归属的孤儿工作区包。

存量硬编码向统一 Schema 的映射如下：

| 历史 v0 硬编码位置 | 原硬编码标识 | 统一 Schema 字段（`ci-required-scope.json`） | 原生 `oasis7-ci` 引擎与全链路消费者语义 |
| --- | --- | --- | --- |
| 旧 v0 规划器 & `ci-test-artifacts.py` | `ORDINARY_PARTITION_PACKAGES` (`oasis7_runtime`, `oasis7_world_state`) | `package_capabilities.<pkg>.inline_dedicated_partition: true` | 有界 `inline` 选中的快速目标包全部具备该特征且包数 `>= 2` 时按包并行分区，否则 `["all"]` |
| 旧 v0 规划器 & `ci-test-artifacts.py` | `ORDINARY_GROUP_LIBRARIES` & `DISTFS_CLIPPY_TARGETS` | `package_capabilities.<pkg>.group_library_proof` + `distfs_clippy_contract_version` / `distfs_clippy_target_keys` | 独立组件组库证明由 `group_library_proof` 派生；`distfs` 严格 Clippy 转交由规划期引用精确 fast target 并写入 `ordinary_execution_contract.delegated_clippy`，执行侧用同一声明验证完整身份，缺失、重复、未知或不匹配目标时拒绝 |
| 旧 v0 规划器 & `ci-tests.sh` | `SUPPORT_PROFILES`、`support_partitions`、`WORKSPACE_SUPPORT_HOST_PROFILES`、`run_worker_wasm_compile_checks` | `package_capabilities.<pkg>.support_profile` (`profile_id`, `partition`, `requires_host_runner`, `extra_features`, `wasm_compile_feature_sets`) | `oasis7-ci plan` 物化写入 `workspace_support_execution_contract`；`ci-tests.sh` 直读契约与纯标准库 JSON/`Cargo.toml` 检查，彻底清零动态导入规划器 |
| `ci-test-artifacts.py` | `PORTABLE_REQUIRED_PACKAGES` 兜底常量 | `package_capabilities.<pkg>.required_wasm_build: true` | 规划期写入 `ordinary_execution_contract.required_wasm_packages`，执行器零硬编码兜底表 |
| `ci-test-artifacts.py` | `VIEWER_REQUIRED_CONSUMERS` | `ci-required-scope.json` 的 `legacy_viewer_process_consumers`（保留历史根包名；不扩张当前 workspace 成员） | 仅在旧版 package-wide 计划（无精确 fast target 库存）下由构建选择与普通产物依赖闭包共同读取，缺失或非法名单拒绝执行；精确目标计划、引擎隔离及可信 planner 不变 |
| `rust.yml` (`workflow-plan`)、旧 v0 规划器、`ci-test-artifacts.py` | `oasis7_runtime` / `oasis7_chain_runtime` / `local_test_provider` 容器准入与 `BuiltinTestArtifact` / `ProviderArtifact` | `full_tier_requires_host_docker`、`host_docker_wasm_fixtures` 及目标级 `requires_host_docker_material` | `oasis7-ci plan` 一次性裁定 `candidate_container_eligible` 与 `required_host_docker_wasm_fixtures`；`rust.yml` 作业容器路由与 `ci-test-artifacts.py` 预检/夹具物化 100% 同源 |
| 旧 v0 规划器 & `ci-test-artifacts.py` | `runtime-tests` 别名、`oasis7_world_state` 紧凑分片排除及平台 `cfg` 特例 | `splittable_lib_harness`、`compact_non_runtime_excluded`、`platform_cfg_assumptions` | 规划期物化 `artifact_partitions`、`supports_universal_v2`、`logical_harness_aliases`；`tools/oasis7-ci/src/rust_lexer.rs` 按闭合平台枚举求值 `cfg` |
| 旧 v0 规划器 & `ci-test-artifacts.py` | 其余包级路由、独立 manifest 范围、snapshot 归属与构建变体硬编码 | `native_default_test_packages`、`distfs_industry_target`、`fleet_health_subcontract_packages`、`workspace_support_signer_image_profile_sets`、`standalone_cargo_manifest_scopes`、`pixel_platform_package`、`artifact_consumer_extra_groups`、`targeted_policy_required_packages`、`provider_artifact_checker`、`snapshot_regression_owners`、`artifact_build_contracts` | 原生规划器与执行器直读声明式 JSON 合同，双端业务包名字面量上限清零至 `0` |

<a id="explicit-execution-contract"></a>

精确 required 集成测试的宿主 Docker 依赖由可信策略顶层 `ordinary_host_docker_targets` 声明，条目为闭合的 `{package, target_kind: "test", target_name}`，仅允许 ordinary 包且不得重复。它落实上表的目标级物料需求，不是测试排除清单，也不把 required 测试降为 full-only。包全选包含该目标；经授权的有界 fast 库存按精确目标匹配，risk/full 补集继续取并集，缺失或不完整的选择不能授予无 Docker 容器资格。

实际包含此类目标时，规划器将原 `candidate_container_eligible` 置为 false；构建端与 v2 native 消费端均读取同一资格选择既有 host-Docker 路径，保留 v2 分片、原产物格式及全部必要用例。canonical WASM 准备及固定发布哈希验证在测量前完成；测量过程不得联网、编译或补余额。该路由不要求把其他模块加入旧 `BuiltinTestArtifact` 夹具集合。

### 6.2 覆盖全消费者的双物化执行契约（`ordinary` + `workspace_support`）

为同时切断 `rust.yml` `workflow-plan`、`scripts/ci-test-artifacts.py` 与 `scripts/ci-tests.sh` 的重复策略推导及规划器代码耦合，`oasis7-ci plan`（`tools/oasis7-ci/src/plan_projection.rs`）在 `selection.json` 中物化两份显式执行契约：

| 契约对象（位于 `selection.json`） | Producer → 真实 Consumers | 核心物化字段（`version: 1`） | 排序、幂等性与失败边界 |
| --- | --- | --- | --- |
| `ordinary_execution_contract` | `select`（`policy_sha`）→<br>1. `rust.yml` `workflow-plan`（读取 `$RUNNER_TEMP/selection.json` 输出 `ordinary_candidate_image`）<br>2. `ci-test-artifacts.py`（`oasis7-test-build-*` / `oasis7-required` / `rust-baseline`） | `version`、`mode` (`"inline"` \| `"artifact-v1"` \| `"artifact-v2"`)、`supports_universal_v2`、`candidate_container_eligible`、`selected_packages`、`artifact_partitions`、`partitions`、`logical_harness_aliases`、`required_wasm_packages`、`required_host_docker_wasm_fixtures`、`deferred_cases`、`delegated_clippy` | 所有列表与字典键严格稳定排序；若契约字段与顶层兼容字段冲突，或 `candidate_container_eligible == false` 时被传入 `--forbid-docker`，立即非零退出阻断 |
| `workspace_support_execution_contract` | `select`（`policy_sha`）→<br>`scripts/ci-tests.sh`（`workspace-support` / `workspace-support-other` / `full-regression`，覆盖 `L571` WASM 编译组合、`L664` 分区/host 路由、`L1620` 完整 feature 展开全部 3 处入口） | `version`、`selected_profiles`、`partitions` (`{"custody": [...], "other": [...]}`)、`host_profiles`、`image_profiles`、`expanded_targets_by_profile`、`complete_features_by_profile`、`wasm_compile_checks` | `ci-tests.sh` 在 `--support-plan-file` 模式下直读该契约（`scope == "full"` 时用纯标准库 `json` 读取候选 `ci-required-scope.json` 的 `package_capabilities` 合并新增 support 包），本地无计划单跑模式同样直读纯 JSON 与标准库 `tomllib` 检查，在 `PR 4/5`（`S4`）彻底清零全部 3 处 `importlib` 动态加载 |

> **工作流投影边界说明**：`rust.yml` 的 `workflow-plan` 步骤直接从本地文件 `$RUNNER_TEMP/selection.json` 读取 `ordinary_execution_contract.candidate_container_eligible` 生成布尔型 Job output `ordinary_candidate_image`（无需将该大对象塞入 `outputs.plan` JSON 字符串投影）；若未来需新增 `outputs.plan` 顶层投影键，仍须同步更新 `workflow-plan` 与 `&validate-complete-selection` 双白名单。

---

## 7. 防耦合门禁、版本支持矩阵与演进验证

<a id="anti-coupling-gate-and-rollout"></a>

### 7.1 动态 AST 防耦合门禁、独立等价基准与完整路由探针

1. **动态绑定全仓 `Cargo.toml` 的 L1 零业务标识红线**：`oasis7-ci r1-audit`（[`tools/oasis7-ci/src/r1_audit.rs`](../../../tools/oasis7-ci/src/r1_audit.rs)）直接解析根 `Cargo.toml` 及全部业务 `Cargo.toml`，动态收集**全体业务 package 名、`lib`/`bin`/`test` target 名与 `crates/*` 子目录名**作为实时禁用词表，对 `tools/oasis7-ci/src/**/*.rs` 全部源码执行词法标识符与字符串字面量审计，命中即判红；同时 [`scripts/check-ci-scope-paths.py`](../../../scripts/check-ci-scope-paths.py) 静态强制候选执行侧（`scripts/ci-test-artifacts.py` 及 `scripts/ci-tests.sh` 全部内联 Python）对规划引擎保持直接与传递 **`0`** 导入耦合。
2. **`package_capabilities` 同树完整性与字典序门禁**：`scripts/check-ci-scope-paths.py` 与 `oasis7-ci validate-config` 对照当前工作区 `Cargo.toml` 校验 `package_capabilities` 全成员覆盖、有效归属不变量与 `<pkg>` 严格字节字典序排列。
3. **重放语料等价对账与完整计划防回退探针**：
   - **独立重放语料验证**：通过 [`scripts/governance/ci_replay/replay_runner.py`](../../../scripts/governance/ci_replay/replay_runner.py) 与 [`tools/oasis7-ci/tests/planner_r4_replay_contracts.rs`][r10] 在策展历史样本上核验选测集合、分区、双域 `game_client` 交接、`candidate_container_eligible`、Clippy 委派与 WASM/Docker 夹具归属零覆盖回退；
   - **完整路由场景探针**：覆盖**单包 inline、双包并行 inline、重型库拆批、宿主 Docker 风险目标回退与严格 Clippy 委派**五类完整计划端到端路由断言。
4. **L3 执行脚本过渡符号清零与定量 AST 包名上限棘轮**：`check_executor_hardcoded_package_ratchet()` 强制 `scripts/ci-tests.sh` 与 `scripts/ci-test-artifacts.py` 中过渡垫片符号及普通分片/容器/support 路由硬编码集合严格为 **`0`**，并通过 `AST_WORKSPACE_PACKAGE_LITERAL_CEILINGS` 将 `scripts/ci-test-artifacts.py` 所含活跃工作区包名字面量上限锁死为 **`0`**（原生规划器侧由 `oasis7-ci r1-audit` 同步强制 `0` 违规），全部包级路由、构建与能力声明收敛至 `scripts/ci-required-scope.json`。

### 7.2 历史五切片演进、原生 Rust 接管收口与跨版本支持矩阵

初始解耦按以下五个历史切片串行完成（[#7344][r1]、[#7471][r2]、[#7563][r3]），随后由 [#9769](https://github.com/nil-studio/oasis7/issues/9769)（`#10024` 切换、`#10028` 物理清退 35.3k 行旧 v0 Python/Shell 引擎与单测）完成向独立原生 Rust 基础包 `tools/oasis7-ci` / `third_party/oasis7-ci` 的终态接管：

1. **`PR 1/5 [Slice: Docs]`（历史设计基线）**：合入本解耦设计文档并挂接索引，零运行态变更。
2. **`PR 2/5 [Slice: Dark]`（历史 v0 纯引擎抽离、子树解包与动态门禁）**：在历史 v0 Python 阶段抽离纯机制引擎目录、统一 `-P` 受信启动器与独立引擎单测，在 `rust.yml` `select`、`scripts/check-local.py`、`scripts/ci-local-input.py`、`scripts/ci-local-check-plan.py` 落地 `ls-tree` 无 symlink 校验与隔离解包，并在 `scripts/ci-full-result.py` 纳入 `DefinitionDigest`（上述历史 v0 Python 载体已由 `tools/oasis7-ci`、`third_party/oasis7-ci` 与 `scripts/governance/ci_launcher/oasis7_ci_launcher.py` 完整替代并于 `#10028` 退役）。
3. **`PR 3/5 [Slice: Adapter]`（历史可组合 `package_capabilities` 与双契约物化切换）**：在 `scripts/ci-required-scope.json` 落地可组合 `package_capabilities`，在 `selection.json` 物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`（现由 `oasis7-ci plan` 在 `tools/oasis7-ci/src/plan_projection.rs` 原生产出），同步切换 `rust.yml` `workflow-plan` 容器资格读取与五类完整路由探针。
4. **`PR 4/5 [Slice: Adapter]`（`ci-test-artifacts.py` 与 `ci-tests.sh` 全三处调用点零引擎依赖切换）**：改造 `ci-test-artifacts.py` 与 `scripts/ci-tests.sh`（全部 3 处原 `importlib` 入口：`L571`、`L664`、`L1620`）全面消费物化双契约与纯标准库 JSON/`tomllib`（仅对不含物化契约的 `S2` 旧计划保留单函数只读兼容垫片），在 `check-ci-scope-paths.py` 开启候选执行侧直接与传递 `0` `ci_engine` 导入静态门禁。
5. **`PR 5/5 [Slice: Chore]`（旧参考代码与兼容垫片清理、定量 AST 棘轮锁死及 Hosted 遥测收口）**：满足下方支持矩阵验证与生产观察门槛后，删除过渡期冻结的旧参考实现与 `S2` 兼容垫片，清零过渡与普通路由硬编码符号并将 `check-ci-scope-paths.py` 的 `AST_WORKSPACE_PACKAGE_LITERAL_CEILINGS` 收紧锁死至零松弛真实下界，刷新 `.agents/skills/optimizing-ci/` 文档并归档 `#7344` 生产遥测对比。

#### 显式跨版本支持矩阵与回滚边界（LIFO 逆序回滚合同）

定义各阶段控制面状态：`S0`（初始基线）、`S2`（`PR 2/5` 合入：具备 `$authority/ci_engine` 与统一启动器，旧计划输出）、`S3`（`PR 3/5` 合入：新规划器显式同级绑定 `ci_engine` 并产出双契约 + 保留顶层旧字段，`ci-tests.sh` 暂维持旧调用）、`S4`（`PR 4/5` 合入：执行器与 `ci-tests.sh` 全部消费双契约、候选 `0` 引擎导入 + 保留 `S2` 旧计划兼容垫片）、`S5`（`PR 5/5` 合入，当前生效态：移除旧参考与 `S2` 垫片，强制要求双契约 `v1`）：

| Producer（`policy_sha` `select`） | Consumer（`tested_sha` `artifacts` + `ci-tests.sh`） | 是否必须支持 | 行为与验证方式 |
| --- | --- | :---: | --- |
| `S2`（旧计划，无物化契约） | `S0` / `S2` / `S3` | 是 | 原顶层字段路径，零行为变化（`S3` `ci-tests.sh` 经显式同级锚定加载同树 `ci_engine`） |
| `S2`（旧计划，无物化契约） | `S4`（含兼容垫片） | 是 | 命中 `S4` 单函数兼容垫片（覆盖手动用旧基线验证 `PR 4/5` 候选的场景，由混合版本单测验证） |
| `S3` / `S4` / `S5`（含物化双契约） | `S0` / `S2`（未变基在途旧候选分支） | 是 | 旧候选脚本忽略未知新键、消费保留的顶层兼容字段，且旧候选本身无 `ci_engine` 导入，在途分支零中断 |
| `S3` / `S4` / `S5`（含物化双契约） | `S3`（过渡期候选分支） | 是 | `ci-test-artifacts.py` 零 `ci_engine` 导入读取顶层兼容字段；`ci-tests.sh` 经同树 planner 显式同级路径正常执行 |
| `S3` / `S4` / `S5`（含物化双契约） | `S4` / `S5`（新执行器与新 `ci-tests.sh`） | 是 | 验签直读物化双契约，候选侧直接与传递严格 `0` 引擎导入 |
| `S2`（无物化契约） | `S5`（已移除垫片） | **否（显式拒绝）** | `S5` fail-closed 报缺失 `version: 1` 物化契约 |

- **阶段受限回滚规则**：**仅当前最新已合入且尚无下游切片依赖的叶子切片支持单提交直接 `git revert`**（即处于 `S2` 可单退 `PR 2/5`；处于 `S3` 可单退 `PR 3/5` 至 `S2`，但禁止保留 `PR 3/5` 单独回退 `PR 2/5`；处于 `S4` 可单退 `PR 4/5` 至 `S3`）。进入 `S5`（`PR 5/5` 移除兼容垫片）后，不恢复垫片前提下的**最低单步安全回滚基线为 `S4`（回退 `PR 5/5`）**；若需从 `S5` 进一步退回 `S2`，必须按 **`PR 5/5 → PR 4/5 → PR 3/5` 逆依赖顺序（LIFO）** 执行。
- **`PR 5/5` 垫片退出条件**：必须同时满足（1）上表全部“是/否”组合均由自动化契约单测显式覆盖通过；（2）`S4` 合入 `main` 后至少完成 1 次绿色 `periodic-full` 及常规 `pr-fast` / `main-fast` 生产运行（作为 `S4` 当次运行态证据，不替代矩阵单测）。

### 7.3 风险边界、取舍决策与生产效率验收口径

- **区分开发指标与 Hosted 生产效率证据**：`< 0.5s` 纯内存单测、L1 引擎 `0` 业务包字面量与 L3 定量 AST 上限棘轮属于代码可维护性与快速本地反馈指标，本身不直接证明云端墙钟耗时。
- **#7344 结项生产遥测口径**：在全部切片收口时，对照迁移前后可比样本窗口（区分热缓存与冷缓存，绑定具体 `source_sha` / `tested_sha` / `policy_sha` 与 GitHub Actions Run ID），核验同类普通代码 PR 的端到端 P95 耗时、单次运行总计费 Runner 分钟数以及慢路径回退原因计数（`test_policy_changed=true` / `full`）无劣化并消除因包名漏改触发的回退。

[r1]: https://github.com/nil-studio/oasis7/issues/7344
[r2]: https://github.com/nil-studio/oasis7/issues/7471
[r3]: https://github.com/nil-studio/oasis7/issues/7563
[r4]: ci-tiered-execution.prd.md#ci-fast-pr-periodic-full
[r5]: ci-tiered-execution.prd.md#ci-unknown-inputs
[r6]: ../../../.github/workflows/rust.yml
[r7]: ../../../tools/oasis7-ci/tests/cli_contracts.rs
[r8]: ../../../tools/oasis7-ci/tests/plan_projection_contracts.rs
[r9]: ../../../scripts/tests/ci-support-profiles.test.py
[r10]: ../../../tools/oasis7-ci/tests/planner_r4_replay_contracts.rs
[r11]: ../../../scripts/tests/ci-workflow.test.py
[r12]: ../../../scripts/tests/ci-local-check.test.py
[r13]: ../../../scripts/ci-full-result.py
