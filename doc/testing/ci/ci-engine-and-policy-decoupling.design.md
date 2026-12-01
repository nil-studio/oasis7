# CI 控制面通用引擎与业务策略解耦设计

- 状态：active execution contract（主架构已由 [#7344](https://github.com/nil-studio/oasis7/issues/7344) 与 [#7471](https://github.com/nil-studio/oasis7/issues/7471) 合入生效，残余棘轮与退役死代码收口由 [#7563](https://github.com/nil-studio/oasis7/issues/7563) 承接）
- 专业 owner：`repository_health_engineer`；安全、受信基线与容器隔离边界经独立审读闭环
- 固定审读基线：`nil-studio/oasis7@e1d796bdc71e42f0627ac2e53e38813c6f8f266c`
- 上游要求：[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)、[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs)
- 配套设计：[CI 分级执行设计](ci-tiered-execution.design.md)、[PR 快速反馈与周期完整回归分册](ci-pr-fast-and-periodic-full-design.md)、[CI 基础镜像](ci-base-images.design.md)
- 通用流程权威：[开发流程规范](../../engineering/workflow/source-of-truth.md)、[测试手册](../../../testing-manual.md#local-check-entry)

## 1. 问题、目标与非目标

### 1.1 问题与可量化基线

当前仓库 CI 控制面将**与业务无关的通用机制算法**（Rust 源码词法扫描、静态 `mod`/`#[path]`/`include!` 模块树解析、`cfg` 谓词求值、分片预算装箱、子进程测试监督）与**高度易变的 Oasis7 业务包拓扑配置**（包归属、双域覆盖责任、宿主 Docker 附属构建依赖、Clippy 转交目标、重型库拆批别名）混写在超长过程式脚本与工作流内联片段中：

| 控制面文件 | 基线规模（`e1d796bd`） | 硬编码业务包名数 | 核心耦合痛点 |
| --- | ---: | ---: | --- |
| [`scripts/plan-rust-required-scope.py`](../../../scripts/plan-rust-required-scope.py) | `6,017` 行 | `41` 个 | 单文件混合词法/图引擎与 `ORDINARY_PARTITION_PACKAGES`、`DISTFS_CLIPPY_TARGETS`、`SUPPORT_PROFILES`（27 包硬编码元组）、`WORKSPACE_SUPPORT_HOST_PROFILES`、`new_pixel_platform_statement`、`oasis7_custody_worker` 等包名分支；仅 `changed_test_policy` 单个嵌套函数即达 `1,500+` 行 |
| [`scripts/ci-test-artifacts.py`](../../../scripts/ci-test-artifacts.py) | `4,321` 行 | `21` 个 | 作为构建与测试执行器，再次硬编码 `ORDINARY_PARTITION_PACKAGES`、`PORTABLE_REQUIRED_PACKAGES`、`oasis7_runtime` / `oasis7_chain_runtime` 宿主 Docker WASM 夹具与容器准入、`runtime-tests` 奇偶切分等策略，与规划器形成双端重复推导 |
| [`scripts/ci-tests.sh`](../../../scripts/ci-tests.sh) & [`rust.yml`](../../../.github/workflows/rust.yml) | `1,894` / `6,486` 行 | 多处散落 | 候选侧 `ci-tests.sh` 动态 `importlib` 加载工作区 `plan-rust-required-scope.py` 读取 `SUPPORT_PROFILES` 与 `WORKSPACE_SUPPORT_HOST_PROFILES`；`rust.yml` `workflow-plan` 再次硬编码 `oasis7_chain_runtime` 裁定 `ordinary_candidate_image` |
| [`scripts/ci-required-scope.json`](../../../scripts/ci-required-scope.json) | `3,200+` 行 | 全仓配置 | 仅承载部分路径与目标列表，同源包级物理能力散落在上述四处，模块拆分/下线极易单侧漏改 |

这种耦合直接引发三类高频工程故障：
1. **架构重构期单侧漏改引发静默慢速回退或容器路由分裂**：当工作区拆分新包（如从 `oasis7` 迁出 `oasis7_runtime_host`）、下线模块（如 `oasis7_custody_worker`、`launcher_web`）或调整双域包（如 `oasis7_game_client`）时，遗漏任一脚本的硬编码集合会导致普通 PR 静默跌落 `test_policy_changed=true` / 宿主单分片（耗时从 `~7–8m` 退化至 `40m–50m`），或使 `rust.yml` 容器调度与 `ci-test-artifacts.py` 预检冲突。
2. **大闭包高耦合放大局部修改副作用**：通用 Rust 语法分析逻辑与特定业务包的豁免钩子交织在同一函数作用域内，修复词法边界易误触业务包隐式假设，且单测被迫频繁拉起临时 Git 仓与 `cargo metadata` 子进程。
3. **业务属性微调被迫触碰共享控制代码**：调整包的容器准入、support host 路由或拆批属性需直接修改核心 Python/Shell 脚本，增加并发 PR 冲突与跨 `policy_sha` 演进摩擦。

### 1.2 设计目标

1. **三层单向解耦（引擎零业务标识）**：将 CI 控制面拆分为 **L1 纯机制引擎层（`scripts/ci_engine/`）** → **L2 可组合能力契约层（Capability Schema）** → **L3 统一策略真值与物化执行层**；强制 `scripts/ci_engine/*.py` 对全仓动态提取的 package 名、target 名与目录名保持 **`0`** 字面量引用。
2. **单一主键可组合注册表无损承接双域与多组拓扑**：以 `<pkg>` 为唯一主键建立 `package_capabilities` 注册表，支持 `ordinary` 与 `workspace_support` 可组合双域责任（无损保留 `oasis7_game_client` / `oasis7_browser_game_client` 完整覆盖与有界快速交接）及跨版本增删改名规则。
3. **一次物化规划、全执行侧零引擎导入耦合**：由运行在受信 `policy_sha` 的规划器一次物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`；下游 `rust.yml` `workflow-plan`、`ci-test-artifacts.py` 与 `scripts/ci-tests.sh` 均按契约直读，实现候选执行侧直接与间接 **`0` `ci_engine` 导入**。
4. **受信启动隔离、独立等价基准与动态 AST 防腐门禁**：通过统一受信启动器保留 `$authority` 同目录可信 helper 导入同时阻断候选目录污染；迁移期以保留的独立旧算法/固定基线快照做行为等价校验；在 `check-ci-scope-paths.py` 固化全仓 `Cargo.toml` 动态词表门禁与分片路由场景探针。

### 1.3 非目标（Non-Goals）

- **不在 JSON 中发明图灵完备规则 DSL 或换皮单包钩子**：通用词法分析、模块路径解析、布尔 `cfg` 求值与分片预算算法留在标准库 Python 引擎模块；配置层仅声明通用物理能力特征，严禁传入业务函数名、宏名或 AST 谓词。
- **不放宽 `policy_sha` 与 `tested_sha` 信任边界**：候选分支（`tested_sha`）无权通过修改候选配置自授 `excluded`、跳过反向消费者或为需宿主 Docker 的构建解除容器隔离限制。
- **不改变外部 GitHub 分支保护接口**：`required-gate`、`explicit-full-gate` 的外部检查名称、失败阻断语义与 `periodic-full` 四小时全量回归覆盖范围保持不变。

---

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [三层解耦架构](#three-layer-architecture) | 剥离零业务标识的纯机制引擎层（`scripts/ci_engine/`），同时切断 `ci-test-artifacts.py` 与 `ci-tests.sh` 对引擎的直接/间接导入依赖 | 自动化单测与直接/间接导入审查：[`scripts/plan-rust-required-scope.test.py`](../../../scripts/plan-rust-required-scope.test.py)、[`scripts/ci-support-profiles.test.py`](../../../scripts/ci-support-profiles.test.py) 及 `#7344` 新增 `scripts/ci-engine-unit.test.py` | 产品适用性：N/A；reason=纯 CI 控制面架构分层与通用引擎抽离，不涉及游戏规则、玩家客户端或世界状态；scope=CI Python 规划引擎、产物执行器与 shell 驱动。Hosted 十分钟 P95 由生产窗口遥测独立验收 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [声明式能力契约](#capability-schema-contract) | 以 `<pkg>` 为唯一主键建立可组合 `package_capabilities` 注册表（保留双域包语义）并定义跨版本包增删改名配对规则 | 双域与包增删改名正反例单测：[`scripts/tests/plan-rust-required-scope-native-contracts.test.py`](../../../scripts/tests/plan-rust-required-scope-native-contracts.test.py)、[`scripts/plan-rust-required-scope.test.py`](../../../scripts/plan-rust-required-scope.test.py) | 产品适用性：N/A；reason=CI 包级能力声明、双域覆盖与跨版本拓扑配对治理；scope=`scripts/ci-required-scope.json` 与 `capability_schema.py` |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [显式执行契约](#explicit-execution-contract) | 物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`，对齐 `rust.yml` 容器路由、`ci-test-artifacts.py` 与 `ci-tests.sh` 并执行独立基准等价校验 | 产物、容器路由与 support 回归测试：[`scripts/ci-formal-process.test.py`](../../../scripts/ci-formal-process.test.py)、[`scripts/ci-workflow.test.py`](../../../scripts/ci-workflow.test.py) | 产品适用性：N/A；reason=CI 规划产物到工作流、产物执行器及 support 驱动的内部契约治理；scope=`selection.json`、`rust.yml`、`ci-test-artifacts.py`、`ci-tests.sh` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [权威隔离与完整性](#authority-and-digest-isolation) | 子树精确解包至 `$authority/ci_engine`、覆盖本地 `check-local.py` / `ci-local-input.py` 与 `ci-local-check-plan.py` 受信提取、通过统一受信启动器与同目录显式加载阻断候选污染并纳入 `DefinitionDigest` | 跨目录启动、artifact 往返与摘要单测：[`scripts/ci-workflow.test.py`](../../../scripts/ci-workflow.test.py)、[`scripts/ci-local-check.test.py`](../../../scripts/ci-local-check.test.py)、[`scripts/ci-full-result.test.py`](../../../scripts/ci-full-result.test.py)、[`scripts/ci-python-control-contracts.test.py`](../../../scripts/ci-python-control-contracts.test.py) | 产品适用性：N/A；reason=CI 控制路径登记、跨入口安全提取与受信同目录导入隔离；scope=`scripts/ci_engine/**`、`scripts/run-ci-authority-python.py`、`check-local.py`、`ci-local-input.py`、`ci-local-check-plan.py`、`ci-full-result.py` |
| Trace refs: `O7-REQ-4e7f2e0d-9147-43d9-a593-00a8db9b21df`；[未登记路径门禁](ci-tiered-execution.prd.md#ci-unknown-inputs) | [防耦合门禁与演进](#anti-coupling-gate-and-rollout) | 动态解析全仓 `Cargo.toml` 词表执行 L1 AST 禁令，补齐完整计划防回退探针，并按显式版本支持矩阵约束回滚顺序与垫片退出条件 | 静态门禁、路由探针与混合版本矩阵单测：[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py) 与 `scripts/check-ci-scope-paths.py` | 产品适用性：N/A；reason=CI 动态防耦合门禁、混合版本支持矩阵与 Hosted 遥测收口；scope=`scripts/check-ci-scope-paths.py` 及 `#7344` 生产验收 |
| Trace refs: `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29`；[PR 快速反馈与四小时完整回归](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full) | [暗代码隔离证明与快速收窄](#dark-slice-isolation-proof) | 在受信 `policy_sha` 侧通过零业务标识的 L1 静态隔离证明（`D1`/`D2`/`fallback`）收窄 `[Slice: Dark]` PR 的 `pr-fast` 范围，物化 `dark-inline-v1` 执行契约并维持 `fail-closed` 与候选侧零 `ci_engine` 导入 | L1 边界单测、`EVOLVING_POLICY_TESTS` 回放夹具与门禁一致性单测：[`scripts/ci-engine-unit.test.py`](../../../scripts/ci-engine-unit.test.py)、[`scripts/plan-rust-required-scope.test.py`](../../../scripts/plan-rust-required-scope.test.py)、[`scripts/ci-workflow.test.py`](../../../scripts/ci-workflow.test.py)（由 [#7565](https://github.com/nil-studio/oasis7/issues/7565) 分阶段落地） | 产品适用性：N/A；reason=CI 暗切片静态隔离证明与快速执行收窄，不改变游戏规则或 `main-fast`/`periodic-full` 覆盖；scope=`scripts/ci_engine/rust_source_graph.py`、`scripts/ci-required-scope.json`、`scripts/plan-rust-required-scope.py`、`.github/workflows/rust.yml`、`scripts/ci-tests.sh`、`scripts/ci-required-result.py` |

---

## 3. 当前状态、目标状态与差距

| 维度 | 当前状态（基线 `e1d796bd`） | 目标状态 | 核心差距与实施承接 |
| --- | --- | --- | --- |
| **Rust 静态源码与 `cfg` 分析** | 内嵌于 `plan-rust-required-scope.py`（约 `1,800` 行闭包），夹杂 `oasis7_custody_worker` 与 `pixel_world_bridge` 特判 | 独立为 `scripts/ci_engine/rust_source_graph.py`，零业务标识，纯内存接口，平台假定通过闭合枚举配置传入 | 抽离词法、模块挂载、`type_body`/`body` 属性归属与 `cfg` 求值器，剥离硬编码钩子（`PR 2/5`、`PR 3/5`） |
| **包能力建模与多版本拓扑配对** | 包归属分散在 `oasis7_required_packages`、`SUPPORT_PROFILES`（27 包）、`WORKSPACE_SUPPORT_HOST_PROFILES` 等多处；双域包耦合在过程分支 | 单一 `<pkg>` 主键表 `package_capabilities` 可组合声明 `ordinary_package` 与 `support_profile`；分层执行 Schema 自洽校验与同树 `Cargo.toml` 配对校验，明确新包保守覆盖与删改名规则 | 建立可组合能力 Schema 与跨版本 add/remove/rename 校验及单测（`PR 2/5`、`PR 3/5`） |
| **全链路执行消费者解耦** | `rust.yml` `workflow-plan`、`ci-test-artifacts.py` 与 `ci-tests.sh`（全部 3 处 `importlib` 动态加载 planner：`L571`、`L664`、`L1620`）各自重复推导容器资格、分片与 support/WASM 编译路由 | `selection.json` 物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`；在目标终态（`S4`/`S5`）三处消费者全部直读物化契约与独立无引擎 helper，候选侧直接与间接 `0` 引擎导入 | 对齐 `rust.yml` 容器输出、改造 `ci-test-artifacts.py` 与 `ci-tests.sh` 全部 3 处动态导入点（`PR 3/5`、`PR 4/5`） |
| **受信提取布局与同目录启动** | `rust.yml`、`check-local.py` 与 `ci-local-check-plan.py` 仅单文件拷贝顶层脚本；`ci-local-input.py` 在宿主进程 `spec_from_file_location` 加载基线 planner 易落入候选 `sys.path`；裸加 `-P` 打断同目录 `ci_process_runner.py` 等受信辅助模块导入 | `git archive "${ref}:scripts" ci_engine` 精确落盘 `$authority/ci_engine`（覆盖 GHA、`check-local.py`、`ci-local-check-plan.py` 及全部 `FIXED_TESTS` 临时仓夹具）；统一受信启动器与同目录显式文件加载彻底阻断候选路径注入 | 落地统一启动器、全提取器/夹具同步与跨目录真实入口启动单测（`PR 2/5`） |
| **独立等价校验、回滚矩阵与防回退** | 缺少新旧算法独立对照与混合版本矩阵；`check_ci_fast_path_health()` 仅测 `changed_test_policy()` 局部抽样 | `PR 3/5` 对照保留的独立旧算法与固定历史快照校验；`check-ci-scope-paths.py` 补齐完整路由探针与动态 `Cargo.toml` AST 禁令；按显式支持矩阵管理回滚与垫片退出 | 落地动态 AST 门禁、完整路由场景探针、版本支持矩阵测试与 Hosted 遥测收口（`PR 2/5`–`PR 5/5`） |

---

## 4. 三层解耦架构与单向依赖边界

<a id="three-layer-architecture"></a>

控制面按职责与信任域严格划分为单向依赖的三层；**在当前生效终态（`S5`），`scripts/ci_engine/` 仅被受信规划侧（`$RUNNER_TEMP/ci-authority` 及本地 `check-local.py` / `ci-local-check-plan.py` 隔离提取目录）与静态门禁加载，候选构建/执行侧（`ci-test-artifacts.py` 与 `ci-tests.sh`）对 `ci_engine` 保持直接与间接零导入**：

```mermaid
flowchart TD
    subgraph PolicyTrusted["可信基线侧 (policy_sha -> $authority / authority_artifact)"]
        CFG["L3a 统一策略真值数据\nci-required-scope.json (package_capabilities)\nci-formal-process-suites.json"]
        LAUNCH["统一受信启动器 (python3 -P)\nrun-ci-authority-python.py\n(非 symlink 校验 + 唯一挂载 $authority)"]
        SCHEMA["L2 可组合能力契约层\nci_engine/capability_schema.py\n(分层结构/同树拓扑校验 + 双域派生投影)"]
        ENG["L1 纯机制引擎层 (0 个工作区包/目标字面量)\nci_engine/rust_source_graph.py\nci_engine/shard_scheduler.py"]
        PLAN["L3b 规划协调入口\nplan-rust-required-scope.py\n(物化 ordinary & support 双契约)"]
        HELPERS["同目录受信治理与判定组件\nci-formal-plan.py / ci_process_runner.py\nci-python-control-contracts.py\nci-required-result.py / ci-full-result.py"]
    end

    SEL["不可变计划产物 selection.json\n(ordinary_execution_contract +\nworkspace_support_execution_contract + 身份 SHA)"]

    subgraph CandidateExec["候选调度与执行侧 (S4/S5 终态直接与间接 0 ci_engine 导入)"]
        WF["工作流容器调度投影\nrust.yml workflow-plan\n(直读 candidate_container_eligible)"]
        ART["普通产物构建与分片执行器\nci-test-artifacts.py\n(验签直读普通契约 + 标准库用例奇偶/LPT 分配)"]
        SUP["Support Shell 驱动\nscripts/ci-tests.sh\n(直读 support 契约与纯 JSON，清零全部 3 处 planner 导入)"]
        CANARY["动态 AST 防耦合与完整路由探针\ncheck-ci-scope-paths.py (baseline / quick)"]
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

1. **L1 纯机制引擎层（`scripts/ci_engine/`）**：
   - 仅依赖 Python 3.12 标准库；输入输出均为纯不可变数据结构（`dict`、`frozenset`、`dataclass(frozen=True)`）。
   - **硬禁令（MUST NOT）**：不得出现仓库内任何 workspace/standalone package 名、`lib`/`bin`/`test` target 名或 `crates/*`、`tools/*` 子目录字面量（涵盖 `oasis7_*`、`launcher_web`、`wasm_build_suite`、`pixel_world_bridge` 等全部存量与未来新增包）；不得直接调用 `git`、`cargo` 或网络 I/O；不得读取全局环境变量改变选测结论。
   - 包含三个内聚子模块：
     - `rust_source_graph.py`：Rust 源码词法分词、`include!` / `include_bytes!` / `include_str!` 调用提取、静态 `mod` / `#[path]` 路由闭合、结构体/枚举 `type_body` 与函数 `body` 稳定词法归属、参数化平台/feature 集合上的三值（`True` / `False` / `None`）`cfg` 布尔求值、以及属性栈与外层测试函数扫描等纯语法辅助。
     - `shard_scheduler.py`：基于成本映射表、预算阈值与可切分库能力特征，在规划期一次性计算紧凑分片集合（`artifact_partitions`）、`universal-v2` 资格、重型库逻辑别名与 support 分区映射。
     - `capability_schema.py`：分层执行 `package_capabilities` 静态 Schema/字典序/归属自洽校验与（当目标提交树存在根 `Cargo.toml` 时的）同树成员双向对齐校验，拒绝未知键、非法类型、路径逃逸或物理冲突组合，并派生 `ordinary`、`workspace_support` 与 `wasm` 视图。

2. **L2 可组合能力契约层（Capability Schema）**：
   - 将原本隐含在 Python `if/elif` 中的业务特例显式建模为以 `<pkg>` 为唯一主键的可组合能力声明（详见 §6.1）。
   - **跨包通用性准入准则**：新增的每一个 capability 字段必须表达可复用的物理构建、运行环境或隔离属性；严禁为单一业务模块定制一次性布尔开关或将业务函数/宏标识符编码进配置。

3. **L3 统一策略真值与物化执行层（Coordinators & Executors）**：
   - `scripts/ci-required-scope.json` 作为包能力注册表（`package_capabilities`）、路径规则、快速目标库存与 SHA-256 锚点的**唯一数据真值源**。
   - `scripts/plan-rust-required-scope.py` 读取各相关 Git 比较树与 `cargo metadata`，调用 `ci_engine` 计算并在 `selection.json` 中同时物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`。
   - `rust.yml` `workflow-plan`、`scripts/ci-test-artifacts.py` 与 `scripts/ci-tests.sh`（含全部 3 处原内联 Python 调用点）在 `S4`/`S5` 均按物化契约与无引擎标准库逻辑直读执行，不在候选侧直接或经 `importlib` 间接导入 `plan-rust-required-scope.py` / `ci_engine`。

---

## 5. 权威隔离、精确提取布局与受信启动契约

<a id="authority-and-digest-isolation"></a>

模块拆分必须严守 `policy_sha` 权威边界，并保证跨全部提取入口、跨 Runner Job、`FIXED_TESTS` 临时仓夹具与既有同目录受信脚本的 100% 启动兼容：

1. **以 `scripts` 子树为根的精确解包布局与全提取入口/夹具覆盖**：
   - **精确归档前缀与前置树校验**：直接执行 `git archive "${policy_sha}" scripts/ci_engine` 会生成带 `scripts/` 前缀的条目（落盘至错误的 `$authority/scripts/ci_engine`）。因此，在 [`.github/workflows/rust.yml`](../../../.github/workflows/rust.yml) `select` 步骤、本地真实检查入口 [`scripts/check-local.py`](../../../scripts/check-local.py)（`plan_from_baseline()` 支撑 `--profile affected` / `--profile formal`）以及 [`scripts/ci-local-check-plan.py`](../../../scripts/ci-local-check-plan.py) 中，当目标提交下 `scripts/ci_engine` 存在时，必须统一：
     1) **先**扫描 `git ls-tree -r "${ref}:scripts/ci_engine"`，确认全部条目 mode 严格为 `100644` 或 `100755`（发现 `120000` symlink 或 `160000` gitlink 在解包前立即硬失败）；
     2) 以 **`${ref}:scripts` 子树对象**作为归档根执行 `git archive --format=tar "${ref}:scripts" ci_engine`，在 Python 解包循环中逐项断言 `(member.isfile() or member.isdir()) and member.name.startswith("ci_engine")` 后调用 `tarfile.extractall(authority_dir, filter="data")`，确保精确生成 **`$authority/ci_engine/__init__.py`**（与 `$authority/plan-rust-required-scope.py` 严格同级）；`check-local.py` 与 `ci-local-check-plan.py` 同步将 `ci_engine` 各文件 SHA-256 分别记入 `result["policy"]["files_sha256"]` 与 `result["planner"]`。
     3) **全量覆盖 `FIXED_TESTS` 与治理临时目录夹具**：在 `PR 2/5` 同步更新所有将 `plan-rust-required-scope.py` 拷入临时目录或合成 Git 仓运行的测试夹具——包括 `FIXED_TESTS` 锁定的 [`scripts/ci-workflow.test.py`](../../../scripts/ci-workflow.test.py)（`run_selection`），以及 `scripts/ci-workflow-core-part10.test.py`、`scripts/ci-workflow-core-part13.test.py`、[`scripts/ci-local-check.test.py`](../../../scripts/ci-local-check.test.py)、[`scripts/ci-support-profiles.test.py`](../../../scripts/ci-support-profiles.test.py) 与 [`scripts/plan-rust-required-scope-selection-part6.test.py`](../../../scripts/tests/plan-rust-required-scope-selection-part6.test.py)——当源目录存在 `scripts/ci_engine/` 与 `run-ci-authority-python.py` 时一并拷入临时夹具，杜绝 `PR 3/5` 被 `policy_sha` 基线 `FIXED_TESTS` 跨切片死锁。
   - **跨 Runner Job `authority_artifact` 往返**：`select` 既有的 `actions/upload-artifact`（上传 `${{ runner.temp }}/ci-authority`）与下游 `workflow-governance`、`formal-*`、`required-gate`、`explicit-full-gate` 的 `actions/download-artifact` 原样保持 `$RUNNER_TEMP/ci-authority/ci_engine` 相对层级。

2. **统一受信启动器 `run-ci-authority-python.py` 与进程内 `spec_from_file_location` 同目录锚定加载**：
   - **子进程统一 `-P` 启动器**：Python 3.12 的 `python3 -P <script.py>` 会同时移除 CWD 与 `<script.py>` 所在目录；裸加 `-P` 会打断 `$authority` 顶层脚本对同目录辅助模块（如 `$authority/ci_process_runner.py` 或 `$authority/ci_engine`）的导入。因此新增 `scripts/run-ci-authority-python.py`（随 `select` 与 `check-local.py` 提取至 `$authority/`，旧基线无该文件时兼容回退）：
     - 以 `env -u PYTHONPATH python3 -P "$authority/run-ci-authority-python.py" "$authority/<entry>.py" [args...]` 启动**全部**活跃 `$authority` Python 子进程入口（`plan-rust-required-scope.py`、`ci-formal-plan.py`、`ci-python-control-contracts.py`、`ci-required-result.py`、`ci-full-result.py`；原 `ci-custody-platform.py` 已随 `oasis7_custody_worker` 下线一并退役）；
     - 启动器在 `.resolve()` 前递归断言 `$authority` 及内部全部脚本/子目录非 symlink，随后将 `str(authority.resolve())` 作为**唯一非标准库路径**置于 `sys.path[0]`（剔除 CWD 与候选工作区），再通过 `runpy.run_path` 运行目标入口。
   - **进程内 `spec_from_file_location` 显式同级锚定（防 `ci-local-input.py` 信任旁路与 `python3 -` 缺包）**：当 `plan-rust-required-scope.py` 被宿主进程通过 `importlib.util.spec_from_file_location` 直接加载时（例如 [`scripts/ci-local-input.py`](../../../scripts/ci-local-input.py) `referenced_inputs()` 在候选 `check-local.py` 进程内加载 `policy/plan-rust-required-scope.py`，或 `S3` 过渡期 `ci-tests.sh` 以 `python3 -` stdin 模式加载同目录 planner），宿主 `sys.path[0]` 为候选 `root/scripts` 或 `''`（仓根）。因此，`plan-rust-required-scope.py` 加载 `ci_engine` 时**严禁依赖环境 `sys.path` 搜索**，必须先对自身 `Path(__file__)`、父目录及同级 `ci_engine/` 断言非 symlink，再按显式文件路径 `Path(__file__).resolve().parent / "ci_engine/__init__.py"`（设置 `submodule_search_locations=[str(sibling_ci_engine)]`）绑定同源包；`ci-local-input.py` 同样直接绑定 `policy` 目录下的同源模块，彻底封堵“基线 planner 误加载候选脏 `scripts/ci_engine`”的供应链旁路，同时消除 `S3` 过渡期 `python3 -` 下的 `ModuleNotFoundError`。

3. **`DefinitionDigest` 全集哈希绑定**：
   - [`scripts/ci-full-result.py`](../../../scripts/ci-full-result.py) 计算 `DefinitionDigest` 时保持零 `ci_engine` 运行时导入，除哈希既有 `POLICY_FILES`（含新增 `scripts/run-ci-authority-python.py` 存在性感知）外，通过 `git ls-tree -r "${revision}" -- scripts/ci_engine` 按路径字典序纳入全部引擎文件 blob（旧提交无该目录时树查询为空，历史摘要保持兼容）。

4. **符合现有门禁不变量的控制面归属与单测登记**：
   - 严格遵循 `validate_python_control_contracts` 的代码级不变量（`python_control_contracts` 的键集合必须与 `scoped_control_paths` 中 `.py` 路径集合精确相等，且不得放入仅面向 YAML/JSON/Shell 总控文件的 `FORBIDDEN_SCOPED_CONTROL_PATHS`）：将 `'scripts/ci_engine/**'` 与 `'scripts/run-ci-authority-python.py'` 纳入 `CONTROL`，并将各 `.py` 模块与 `plan-rust-required-scope.py` 同级登记入 `scoped_control_paths`（`["workflow_governance"]`）与 `python_control_contracts`（其 `tests` 同时绑定 `ci-engine-unit.test.py`、`plan-rust-required-scope*.test.py` 与 `ci-workflow*.test.py`，防止单独修改引擎绕过规划器基线契约）。
   - `scripts/ci-engine-unit.test.py` 使用标准库 `unittest.TestCase` 编写；遵循 [`scripts/ci-python-control-contracts.test.py`](../../../scripts/ci-python-control-contracts.test.py) 的 `set(EVOLVING_POLICY_TESTS) <= set(FIXED_TESTS)` 红线，在 `FIXED_TESTS["scripts/ci-engine-unit.test.py"]` 登记非空的核心安全不变量测试方法，同时纳入 `EVOLVING_POLICY_TESTS` 支持后续纯增量用例演进。

5. **配置项双层权限分级与分层同树拓扑配对规则**：
   - **静态配置自洽校验与同树 `Cargo.toml` 对齐分层**：`capability_schema.py` 将校验拆为两层：（a）**纯配置结构、字典序与有效归属校验**（在 `validate_config()` 与 `full_plan()` 中无条件执行，不依赖工作区存在 `Cargo.toml`，确保 `ci-workflow.test.py:run_selection` 等仅含 `scripts/*` 的纯控制面合成仓 `FIXED_TESTS` 100% 兼容）；（b）**同树根 `Cargo.toml` 成员双向全集对齐校验**（在 `select` 实际存在根 `Cargo.toml` 的拓扑分析路径校验 `policy_sha` 配置 ↔ `policy_sha` `Cargo.toml`，在候选 `baseline` 的 `check-ci-scope-paths.py` 与 `scoped_scope_config_groups` 中校验候选配置 ↔ 候选 `Cargo.toml`），绝不拿旧 `policy_sha` 注册表直接硬套候选新 `Cargo.toml`。
   - **旧 `policy_sha` 下候选包新增 / 删除 / 重命名的单调安全规则**：
     - **新增成员（`pkg in candidate_members - policy_members`）**：`policy_sha` 规划器识别到工作区新增未见于 `policy_sha.package_capabilities` 的成员包时，禁止将其视为忽略或免检，自动按**保守单调覆盖**纳入必跑构建/测试与宿主安全默认（不允许候选配置自授跳过或放宽容器隔离），同时候选 `baseline` 的 `check-ci-scope-paths.py` 强制校验候选 `package_capabilities` 已为该新包补齐合法声明（合入 `main` 后下一轮 `policy_sha` 即原生生效，无需拆两步前置 PR）。
     - **删除成员（`pkg in policy_members - candidate_members`）**：保留对 `base`/`policy` 侧该旧包全部反向消费者的完整覆盖与 `rust_baseline` / `workflow_governance` 检查，仅在生成针对 `tested_sha` 源码树的 `cargo` 目标参数时过滤已不存在的旧 manifest 目标；候选 `check-ci-scope-paths.py` 校验候选注册表已同步移除残留键。
     - **重命名成员**：等价于旧名删除 + 新名新增的双端并集覆盖，两端反向消费者与新包目标均不得遗漏。
   - **缩减覆盖与隔离类字段仅认 `policy_sha`**：对既有成员修改 `ordinary_fast_component_rules`、关闭 `full_tier_requires_host_docker`、移除 `ordinary_package`/`support_profile` 或调整 `distfs_clippy_contract_version` / `distfs_clippy_target_keys`，在当次 PR `select` 中一律以 `policy_sha` 为准；仅单调增补的 `ordinary_harness_costs`、保序非空路径规则及受控治理单测登记沿用 `ordinary_scope_config_slice_version=2` 单 PR 快速收敛。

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

| 原硬编码位置 | 原硬编码标识 | 统一 Schema 字段（`ci-required-scope.json`） | 引擎与全链路消费者语义 |
| --- | --- | --- | --- |
| `plan-rust-required-scope.py` & `ci-test-artifacts.py` | `ORDINARY_PARTITION_PACKAGES` (`oasis7_runtime`, `oasis7_world_state`) | `package_capabilities.<pkg>.inline_dedicated_partition: true` | 有界 `inline` 选中的快速目标包全部具备该特征且包数 `>= 2` 时按包并行分区，否则 `["all"]` |
| `plan-rust-required-scope.py` & `ci-test-artifacts.py` | `ORDINARY_GROUP_LIBRARIES` & `DISTFS_CLIPPY_TARGETS` | `package_capabilities.<pkg>.group_library_proof` + `distfs_clippy_contract_version` / `distfs_clippy_target_keys` | 独立组件组库证明由 `group_library_proof` 派生；`distfs` 严格 Clippy 转交由规划期引用精确 fast target 并写入 `ordinary_execution_contract.delegated_clippy`，执行侧用同一声明验证完整身份，缺失、重复、未知或不匹配目标时拒绝 |
| `plan-rust-required-scope.py` & `ci-tests.sh`（`L571`、`L664`、`L1620`） | `SUPPORT_PROFILES`、`support_partitions`、`WORKSPACE_SUPPORT_HOST_PROFILES`、`run_worker_wasm_compile_checks` | `package_capabilities.<pkg>.support_profile` (`profile_id`, `partition`, `requires_host_runner`, `extra_features`, `wasm_compile_feature_sets`) | 规划期物化写入 `workspace_support_execution_contract`；`ci-tests.sh` 全部 3 处内联 Python 改为直读契约与纯标准库 JSON/`Cargo.toml` 检查，彻底清零动态导入 planner |
| `ci-test-artifacts.py` | `PORTABLE_REQUIRED_PACKAGES` 兜底常量 | `package_capabilities.<pkg>.required_wasm_build: true` | 规划期写入 `ordinary_execution_contract.required_wasm_packages`，执行器零硬编码兜底表 |
| `ci-test-artifacts.py` | `VIEWER_REQUIRED_CONSUMERS` | `ci-required-scope.json` 的 `legacy_viewer_process_consumers`（保留历史根包名；不扩张当前 workspace 成员） | 仅在旧版 package-wide 计划（无精确 fast target 库存）下由构建选择与普通产物依赖闭包共同读取，缺失或非法名单拒绝执行；精确目标计划、引擎隔离及可信 planner 不变 |
| `rust.yml` (`workflow-plan`)、`plan-rust-required-scope.py`、`ci-test-artifacts.py` | `oasis7_runtime` / `oasis7_chain_runtime` / `local_test_provider` 容器准入与 `BuiltinTestArtifact` / `ProviderArtifact` | `full_tier_requires_host_docker`、`host_docker_wasm_fixtures` 及目标级 `requires_host_docker_material` | 规划器一次性裁定 `candidate_container_eligible` 与 `required_host_docker_wasm_fixtures`；`rust.yml` 作业容器路由与 `ci-test-artifacts.py` 预检/夹具物化 100% 同源 |
| `plan-rust-required-scope.py` & `ci-test-artifacts.py` | `runtime-tests` 别名、`oasis7_world_state` 紧凑分片排除及平台 `cfg` 特例 | `splittable_lib_harness`、`compact_non_runtime_excluded`、`platform_cfg_assumptions` | 规划期物化 `artifact_partitions`、`supports_universal_v2`、`logical_harness_aliases`；`rust_source_graph` 按闭合平台枚举求值 `cfg` |
| `plan-rust-required-scope.py` & `ci-test-artifacts.py` | 其余包级路由、独立 manifest 范围、snapshot 归属与构建变体硬编码 | `native_default_test_packages`、`distfs_industry_target`、`fleet_health_subcontract_packages`、`workspace_support_signer_image_profile_sets`、`standalone_cargo_manifest_scopes`、`pixel_platform_package`、`artifact_consumer_extra_groups`、`targeted_policy_required_packages`、`provider_artifact_checker`、`snapshot_regression_owners`、`artifact_build_contracts` | 规划器与执行器直读声明式 JSON 合同，`AST_WORKSPACE_PACKAGE_LITERAL_CEILINGS` 双端清零至 `0` |

<a id="explicit-execution-contract"></a>

精确 required 集成测试的宿主 Docker 依赖由可信策略顶层 `ordinary_host_docker_targets` 声明，条目为闭合的 `{package, target_kind: "test", target_name}`，仅允许 ordinary 包且不得重复。它落实上表的目标级物料需求，不是测试排除清单，也不把 required 测试降为 full-only。包全选包含该目标；经授权的有界 fast 库存按精确目标匹配，risk/full 补集继续取并集，缺失或不完整的选择不能授予无 Docker 容器资格。

实际包含此类目标时，规划器将原 `candidate_container_eligible` 置为 false；构建端与 v2 native 消费端均读取同一资格选择既有 host-Docker 路径，保留 v2 分片、原产物格式及全部必要用例。canonical WASM 准备及固定发布哈希验证在测量前完成；测量过程不得联网、编译或补余额。该路由不要求把其他模块加入旧 `BuiltinTestArtifact` 夹具集合。

### 6.2 覆盖全消费者的双物化执行契约（`ordinary` + `workspace_support`）

为同时切断 `rust.yml` `workflow-plan`、`ci-test-artifacts.py` 与 `scripts/ci-tests.sh`（全部 3 处内联 Python）的重复策略推导及间接引擎导入，`plan-rust-required-scope.py` 在 `selection.json` 中物化两份显式执行契约：

| 契约对象（位于 `selection.json`） | Producer → 真实 Consumers | 核心物化字段（`version: 1`） | 排序、幂等性与失败边界 |
| --- | --- | --- | --- |
| `ordinary_execution_contract` | `select`（`policy_sha`）→<br>1. `rust.yml` `workflow-plan`（读取 `$RUNNER_TEMP/selection.json` 输出 `ordinary_candidate_image`）<br>2. `ci-test-artifacts.py`（`oasis7-test-build-*` / `oasis7-required` / `rust-baseline`） | `version`、`mode` (`"inline"` \| `"artifact-v1"` \| `"artifact-v2"`)、`supports_universal_v2`、`candidate_container_eligible`、`selected_packages`、`artifact_partitions`、`partitions`、`logical_harness_aliases`、`required_wasm_packages`、`required_host_docker_wasm_fixtures`、`deferred_cases`、`delegated_clippy` | 所有列表与字典键严格稳定排序；若契约字段与顶层兼容字段冲突，或 `candidate_container_eligible == false` 时被传入 `--forbid-docker`，立即非零退出阻断 |
| `workspace_support_execution_contract` | `select`（`policy_sha`）→<br>`scripts/ci-tests.sh`（`workspace-support` / `workspace-support-other` / `full-regression`，覆盖 `L571` WASM 编译组合、`L664` 分区/host 路由、`L1620` 完整 feature 展开全部 3 处入口） | `version`、`selected_profiles`、`partitions` (`{"custody": [...], "other": [...]}`)、`host_profiles`、`image_profiles`、`expanded_targets_by_profile`、`complete_features_by_profile`、`wasm_compile_checks` | `ci-tests.sh` 在 `--support-plan-file` 模式下直读该契约（`scope == "full"` 时用纯标准库 `json` 读取候选 `ci-required-scope.json` 的 `package_capabilities` 合并新增 support 包），本地无计划单跑模式同样直读纯 JSON 与标准库 `tomllib` 检查，在 `PR 4/5`（`S4`）彻底清零全部 3 处 `importlib` 动态加载 |

> **工作流投影边界说明**：`rust.yml` 的 `workflow-plan` 步骤直接从本地文件 `$RUNNER_TEMP/selection.json` 读取 `ordinary_execution_contract.candidate_container_eligible` 生成布尔型 Job output `ordinary_candidate_image`（无需将该大对象塞入 `outputs.plan` JSON 字符串投影）；若未来需新增 `outputs.plan` 顶层投影键，仍须同步更新 `workflow-plan` 与 `&validate-complete-selection` 双白名单。

---

## 7. 防耦合门禁、版本支持矩阵与演进验收

<a id="anti-coupling-gate-and-rollout"></a>

### 7.1 动态 AST 防耦合门禁、独立等价基准与完整路由探针

1. **动态绑定全仓 `Cargo.toml` 的 L1 零业务标识红线**：[`scripts/check-ci-scope-paths.py`](../../../scripts/check-ci-scope-paths.py) 直接解析根 `Cargo.toml` 及全部 workspace/standalone `Cargo.toml`，动态收集**全体 package 名、`lib`/`bin`/`test` target 名与 `crates/*`、`tools/*` 子目录名**作为实时禁用词表（仅排除经显式受审枚举的通用短词如 `test`、`main`），用 `ast.parse` 扫描 `scripts/ci_engine/**/*.py` 的标识符与字符串常量，命中即判红；并在 `PR 4/5`（`S4`）起静态强制候选执行侧（`ci-test-artifacts.py` 及 `ci-tests.sh` 全部内联 Python）对 `ci_engine` 与 `plan-rust-required-scope.py` 的直接与传递导入数严格为 **`0`**。
2. **`package_capabilities` 同树完整性与字典序门禁**：`check-ci-scope-paths.py` 对照当前工作区 `Cargo.toml` 校验 `package_capabilities` 全成员覆盖、有效归属不变量与 `<pkg>` 严格字节字典序排列。
3. **独立的旧算法基准对照与完整计划防回退探针**：
   - **避免同源错误自证**：`PR 3/5` 双写期的等价校验不能只比对同一新算法产出的两份序列化字段，必须在过渡模块中保留未改动的旧版过程式参考计算（配合固定历史提交 `5173a13`、`506202b` 等黄金快照），逐项比对选测集合、分区、双域 `game_client` 交接、`candidate_container_eligible`、Clippy 委派与 WASM/Docker 夹具归属 100% 一致；
   - **完整路由场景探针**：在保留既有 `check_ci_fast_path_health()` 活体探针基础上，补充覆盖**单包 inline、双包并行 inline、重型库拆批、宿主 Docker 风险目标回退与严格 Clippy 委派**五类完整计划端到端路由断言，补齐原探针只测 `changed_test_policy()` 的盲区。
4. **L3 协调/执行脚本过渡符号清零与定量 AST 包名上限棘轮**：`check_executor_hardcoded_package_ratchet()` 同时强制两项约束：（a）`ci-tests.sh`、`ci-test-artifacts.py` 与 `plan-rust-required-scope.py` 中过渡垫片符号与普通分片/容器/support 路由硬编码集合严格为 **`0`**；（b）通过 `AST_WORKSPACE_PACKAGE_LITERAL_CEILINGS` 对 `plan-rust-required-scope.py` 与 `ci-test-artifacts.py` 所含活跃工作区包名字面量实施 **`0`** 上限门禁（已从 `34/34` 收口至 `0/0`），禁止在规划器与执行器脚本中硬编码包名分支，全部包级路由、构建与能力声明收敛至 `scripts/ci-required-scope.json`。

### 7.2 五切片演进、跨版本支持矩阵与阶段受限回滚契约

实施按以下五个有序切片串行推进（已由 [#7344](https://github.com/nil-studio/oasis7/issues/7344) 与 [#7471](https://github.com/nil-studio/oasis7/issues/7471) 完成主架构落地，残余棘轮锁紧与退役伞包死代码清理由 [#7563](https://github.com/nil-studio/oasis7/issues/7563) 收口，同一时刻至多 1 个在途开放 PR）：

1. **`PR 1/5 [Slice: Docs]`（本设计）**：合入本设计文档并挂接索引，零运行态变更。
2. **`PR 2/5 [Slice: Dark]`（纯引擎、全入口精确解包、统一启动器与动态 AST 门禁）**：新增 `scripts/ci_engine/`、`scripts/run-ci-authority-python.py` 与 `< 0.5s` `unittest.TestCase` 单测 `scripts/ci-engine-unit.test.py`（登记 `FIXED_TESTS` + `EVOLVING_POLICY_TESTS` + `scoped_control_paths` + `python_control_contracts`）；在 `rust.yml` `select`、`scripts/check-local.py`（`plan_from_baseline`）、`scripts/ci-local-input.py`（显式同级绑定防宿主 `sys.path` 旁路）、`scripts/ci-local-check-plan.py` 及全部 6 处临时目录测试夹具（含 `FIXED_TESTS` 的 `ci-workflow.test.py:run_selection`）落地 `ls-tree` 无 symlink 校验、`${ref}:scripts` 子树解包与 `-P` 统一启动器；在 `ci-full-result.py` 纳入 `DefinitionDigest`；在 `check-ci-scope-paths.py` 开启全仓动态词表 AST 门禁。
3. **`PR 3/5 [Slice: Adapter]`（可组合 `package_capabilities`、规划器同级锚定切换、双契约物化与独立基准校验）**：在 `ci-required-scope.json` 落地可组合 `package_capabilities`（分层支持无 `Cargo.toml` 合成仓 `full_plan` 与真实仓同树配对，含双域包及 add/remove/rename 规则），将 `plan-rust-required-scope.py` 以显式同级非 symlink 文件路径绑定 `ci_engine`（确保 `S3` 过渡期 `ci-tests.sh` `python3 -` 调用不缺包）并物化双写 `ordinary_execution_contract` 与 `workspace_support_execution_contract`；同步切换 `rust.yml` `workflow-plan` 容器资格读取；内置独立旧参考实现等价断言与五类完整路由探针。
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

### 7.3 残余边界与生产效率验收口径

- **区分开发指标与 Hosted 生产效率证据**：`< 0.5s` 纯内存单测、L1 引擎 `0` 业务包字面量与 L3 定量 AST 上限棘轮属于代码可维护性与快速本地反馈指标，本身不直接证明云端墙钟耗时。
- **#7344 结项生产遥测口径**：在全部切片收口时，对照迁移前后可比样本窗口（区分热缓存与冷缓存，绑定具体 `source_sha` / `tested_sha` / `policy_sha` 与 GitHub Actions Run ID），核验同类普通代码 PR 的端到端 P95 耗时、单次运行总计费 Runner 分钟数以及慢路径回退原因计数（`test_policy_changed=true` / `full`）无劣化并消除因包名漏改触发的回退。

---

## 8. 暗代码隔离证明与 `[Slice: Dark]` CI 范围收窄（`#7565`）

<a id="dark-slice-isolation-proof"></a>

在三层解耦架构（L1/L2/L3）落地后，按[暗发布切片规范](../../engineering/workflow/pr-slicing-and-circuit-breaker.md)提交的 `[Slice: Dark]` PR 仅引入未接线暗模块、内部结构与单测，零现网行为变更；但原有 `pr-fast` 规划对 `Slice: Dark` 无感知：一旦在既有 `mod.rs`/`lib.rs` 声明新暗模块，`ordinary_unit_test_contract_version=1` 即失效，`_select` 沿 `reverse_consumers` 传递扩散到下游全部运行态组与 `oasis7-required` 分片（如仅改单个 crate 5 个文件的 `[Slice: Dark]` PR `#7415` 墙钟耗时 `24m 4s`、累计消耗 `114m 56s` runner 时长）。

本节定义由 [#7565](https://github.com/nil-studio/oasis7/issues/7565) 承接的**零信任暗代码隔离证明与 `dark-inline-v1` 快速收窄设计**（当前文档先于代码切片合入，具体运行态生效以 `PR 1/3`–`PR 3/3` 实际合入为准）。

### 8.1 控制面与执行面数据流及安全红线

```mermaid
flowchart TD
    SEL_JOB["rust.yml select (policy_sha=base.sha)\n仅 pull_request + pr-fast 提取 Slice-Type\n枚举白名单 + --help 自举探测"]
    PLAN["plan-rust-required-scope.py\n(--pr-slice-type Dark)\n读取 base..tested 变更树 + L2 dark_slice_contract"]
    L1["L1 scripts/ci_engine/rust_source_graph.py\nprove_dark_slice_isolation(...)\n输出 DarkSliceProofResult (D1 | D2 | fallback)"]
    JSON["L3 selection.json\n• dark_slice_plan (审计遥测与 fallback_reason)\n• groups 收窄为 independent_non_rust | baseline | rust_baseline\n• ordinary_execution_contract (mode=dark-inline-v1)"]
    SKIP["oasis7-test-build-candidate & oasis7-required\n因 run_oasis7_required=='false' 自动 skipped"]
    RB["rust-baseline (scripts/ci-tests.sh)\n纯标准库内联解析契约 (0 ci_engine 导入)\nclippy + D2 direct rdeps check + 过滤单测非空断言 + 新增集成测试"]
    GATE["required-gate (scripts/ci-required-result.py)\n校验 dark_slice_plan 一致性并放行"]

    SEL_JOB --> PLAN
    PLAN --> L1
    L1 --> JSON
    JSON --> SKIP
    JSON --> RB
    RB --> GATE
```

**架构与安全不变量：**

1. **零信任防绕过（Zero-Trust, Fail-Closed）**：隔离证明始终在受信 `policy_sha`（`base.sha`）的 `$authority` 代码中针对 `base_ref..tested_sha` 执行；`--pr-slice-type Dark` 仅作为 `pr-fast` 下的候选触发信号，任何未通过源码树 5 步证明的改动 100% 自动回退至标准 `pr-fast`（并将具体 `fallback_reason` 写入 `selection.json` 遥测）。
2. **零业务标识与零引擎导入**：L1 `prove_dark_slice_isolation` 严守 `scripts/ci_engine/` 零工作区包/目标/目录字面量红线（`scripts/check-ci-scope-paths.py` 棘轮保持 `0`）；候选执行侧（`scripts/ci-tests.sh`、`scripts/ci-test-artifacts.py`）维持直接与间接 `0` `ci_engine` 导入。
3. **主干与全量防线不变**：`main-fast`、`periodic-full`、`candidate-full` 以及 `[Slice: Adapter]` / `[Slice: Cutover]` / `[Slice: Bugfix]` PR 不启用该裁剪；`pr-boundary-gate` 与 `required-gate` 外部名称和分支保护规则零改动。

### 8.2 L1 纯机制证明引擎（`scripts/ci_engine/rust_source_graph.py`）

复用现有 `tokenize_rust_source`、`extract_source_inputs`、`eval_cfg_expr` 与 `classify_item_bodies`，新增不可变结果类型 `DarkSliceProofResult`（字段：`tier: "D1" | "D2" | "fallback"`、`owner_packages`、`dark_module_filters`、`added_test_targets`、`expect_nonempty_lib_tests`、`fallback_reason`）与入口 `prove_dark_slice_isolation(changed_files, package_roots, forbidden_paths, max_owner_packages=3, ...)`，按 5 步状态机 fail-closed 判定：

1. **路径与清单门禁（`manifest_or_control_path_changed`）**：触及 `forbidden_paths`、`Cargo.toml`、`Cargo.lock`、`build.rs`、proc-macro 包、非 `.rs` 源码文件、二进制入口或涉及包数不在 `1..=max_owner_packages` 范围内时立即回退；删除既有 `.rs` 文件直接回退 `existing_live_item_modified`。
2. **模块路径确定性门禁（`uncertain_module_or_include`）**：对变更 `.rs` 执行词法闭合检查与 `extract_source_inputs`；存在 `uncertain_paths == True`、`generated`/`unknown` 类型的 `include*!`、跨出新增暗模块子树的 `include*!` 或 `#[path]` 挂载、或 `tests/` 下嵌套非顶层测试辅助文件时立即回退。
3. **既有 `.rs` 增量分类（`D1` / `D2` / `existing_live_item_modified`）**：仅剥离在**全部 feature/target 赋值下均蕴含 `test`** 的纯 `#[cfg(test)]` 项（保留 `#[cfg(any(test, not(feature = "...")))]`、`#[cfg(feature = "...")]`、`#[cfg(not(test))]` 等生产条件编译项），对非测试 token 流比对增量；任何删除/替换即回退，仅纯追加时区分：
   - **`D1`（`dark-isolated`）**：既有非测试区差异仅包含指向本次新增 `.rs` 文件的私有/包内模块声明（`mod <ident>;`、`pub(crate) mod <ident>;`、`pub(super) mod <ident>;`），无 `pub use` 重导出，既有 `fn`（`body`）与 `type_body` 零改动。
   - **`D2`（`dark-public-additive`）**：在 `allow_d2_public_additive` 开启前提下，既有 `fn`（`body`）、既有公开签名与既有 `type_body` token 零改动，仅允许指向新增 `.rs` 文件的 `pub mod <ident>;` 或新增未引用顶层类型定义（`struct`/`enum`/`type`）。
   - 其他任何既有活跃项修改（包括在既有 `struct`/`enum` 中追加字段或变体，即便带 `#[serde(default)]`，因派生 `Serialize`/`PartialEq` 等可能改变现网行为）一律回退 `existing_live_item_modified`。
4. **新增暗模块全局副作用与 Coherence 门禁**：扫描新增 `.rs` 文件的 token 流：
   - 命中 `#[macro_export]`、`#[no_mangle]`、`#[export_name]`、`#[link_section]`、`#[used]`、`#[global_allocator]`、`#[panic_handler]`（含 Rust 2024 `#[unsafe(...)]` 及 `#[cfg_attr(..., ...)]` 嵌套条件属性）或 `extern "<abi>" fn` 导出时回退 `global_symbol_or_macro_export`；
   - 对非测试区 `impl` 块校验 Coherence / 防方法劫持：对 `impl ... Trait for TargetType`，要求 `TargetType`（仅限本次新增名义类型 `struct`/`enum`/`union`，不含 `type` 别名）或 `Trait` 至少其一定义于本次新增暗模块内；对固有 `impl TargetType`，要求 `TargetType` 为本次新增名义类型；否则回退 `external_trait_coherence_risk`。
5. **单测过滤前缀提取与非空断言标记**：沿包根 `src/lib.rs` 模块树推导新增暗模块及既有文件变更 `#[cfg(test)]` 块的过滤前缀写入 `dark_module_filters[pkg]`；记录新增/修改的顶层 `tests/<target>.rs` 到 `added_test_targets[pkg]`；扫描新增/变更测试 token 中是否存在非 `#[ignore]` 的 `*::test` / `test` 属性，设置 `expect_nonempty_lib_tests[pkg]`。

### 8.3 L2 策略配置、L3 物化契约与执行侧闭环

1. **L2 策略配置（`scripts/ci-required-scope.json`）**：新增顶层版本化块 `dark_slice_contract`（`version: 1`、`mode: "shadow" | "enforced"`、`max_owner_packages: 3`、`allow_d2_public_additive: true`、`excluded_capabilities: ["required_wasm_build", "required_host_docker_wasm_fixtures"]`），支持先在 `shadow` 模式采集遥测再平滑切换为 `enforced`。
2. **L3 规划与物化契约（`scripts/plan-rust-required-scope.py`）**：
   - CLI 新增 `--pr-slice-type`（闭合枚举 `"" | "Dark" | "Adapter" | "Cutover" | "Bugfix" | "Docs" | "Chore"`），与 `--explain-fallbacks` 对齐诊断输出；
   - 仅当 `profile == "pr-fast"`、`pr_slice_type == "Dark"`、`not test_policy_changed` 且受影响包未命中 `excluded_capabilities` 时调用 `prove_dark_slice_isolation`，始终在 `selection.json` 写入 `dark_slice_plan`（`version`、`mode`、`tier`、`owner_packages`、`fallback_reason`）；
   - 当 `mode == "enforced"` 且 `tier in ("D1", "D2")` 时，阻断 `reverse_consumers` 组扩散，将 `plan["groups"]` 收窄为 `(chosen & independent_non_rust_groups) | {"baseline", "rust_baseline"}`，置空 `oasis7_required_packages`（`run_oasis7_required == "false"`），并在 `ordinary_execution_contract` 中物化 `mode: "dark-inline-v1"` 与 `dark_targets`（`tier`、`clippy_packages`、`direct_rdeps_check_packages`、`lib_test_filters`、`integration_test_targets`、`require_nonempty_lib_tests`；其中 `D2` 将一跳反向依赖包填入 `direct_rdeps_check_packages`）。
3. **工作流、执行器与最终门禁**：
   - **`.github/workflows/rust.yml`（`select`）**：仅 `pull_request` + `pr-fast` 按 `check-pr-boundaries.sh` 同源优先级从 `PR_TITLE`/`PR_BODY` 提取 `Slice-Type`，经 `$authority/plan-rust-required-scope.py --help` 探测支持 `--pr-slice-type` 后传参；`oasis7-test-build-candidate` 与 `oasis7-required` 复用既有 `run_oasis7_required == 'false'` 条件自动 `skipped`。
   - **`scripts/ci-tests.sh`（`required --group rust_baseline`）**：纯标准库 Python 读取 `selection.json` 的 `ordinary_execution_contract`（`0` `ci_engine` 导入）；`mode == "dark-inline-v1"` 时依次执行 `clippy_packages` 的 `cargo clippy --package <pkg> --all-targets -- -D warnings`、D2 `direct_rdeps_check_packages` 的 `cargo check --package <rdep> --lib --bins`、按 `lib_test_filters` 过滤的 `cargo test --package <pkg> --lib`（并解析测试汇总行强制校验 `require_nonempty_lib_tests[pkg]`，总运行用例为 `0` 时直接判红防止前缀偏差假绿），以及 `integration_test_targets` 的 `cargo test --package <pkg> --test <target>`。
   - **`scripts/ci-required-result.py`（`required-gate`）**：当 `dark_slice_plan.mode == "enforced"` 且 `tier in ("D1", "D2")` 时，强制断言 `plan["execution_profile"] == "pr-fast"`、`"rust_baseline" in plan["groups"]` 且 `needs["rust-baseline"]["result"] == "success"`。

### 8.4 分阶段切片落地计划

实施按 `#7565` 三片串行推进（同一时刻控制面至多 1 个活跃开放 PR）：

1. **`PR 1/3 [Slice: Dark]`**：在 `scripts/ci_engine/rust_source_graph.py` 落地 `DarkSliceProofResult` 与 `prove_dark_slice_isolation`，在 `scripts/ci-engine-unit.test.py` 补充 `< 0.5s` 边界单测矩阵并保持 `check-ci-scope-paths.py` 棘轮为 `0`。
2. **`PR 2/3 [Slice: Adapter]`**：在 `scripts/ci-required-scope.json`（`mode: "shadow"`）与 `scripts/plan-rust-required-scope.py` 接入 `--pr-slice-type`、`dark_slice_plan` 影子遥测与 `dark-inline-v1` 契约物化，在 `EVOLVING_POLICY_TESTS` 补充回放夹具。
3. **`PR 3/3 [Slice: Cutover]`**：在 `.github/workflows/rust.yml`、`scripts/ci-tests.sh`、`scripts/ci-required-result.py` 接通 `dark-inline-v1` 执行与门禁闭环，并将 `dark_slice_contract.mode` 切换为 `"enforced"`。
