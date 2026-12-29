# CI 控制面引擎、独立基础包与构建产物需求

- 文档 ID：`PRD-TESTING-CI-CTRL-001`
- 状态：`active`
- 主责：`repository_health_engineer`；安全隔离边界、容器摘要与测试附属产物完整性与 `qa_engineer` 协同审读
- 上游：[testing 主 PRD](../prd.md#testing-sc-2)
- 配对系统设计：[CI 控制面通用引擎与业务策略解耦设计](ci-engine-and-policy-decoupling.design.md)、[版本化 CI 独立基础包与五层防回退设计](ci-versioned-foundation-package.design.md)、[CI 基础镜像设计](ci-base-images.design.md)、[Preview provider 原生测试附属产物设计](preview-provider-native-test-artifacts.design.md)
- 相邻契约：[CI 分级执行 PRD](ci-tiered-execution.prd.md)、[CI 瘦身与退场需求](ci-slimming-and-retirement.prd.md)
- 审读基线：`nil-studio/oasis7@8fe65a551a4c0b8063b7c4224050d6154c83a211`

## 1. 定位、目标与非目标

### 1.1 目标

围绕 `CI 分级执行 PRD` 定义的快速反馈与周期全量目标，CI 平台需要一套与业务代码物理隔离、可跨版本安全演进、单次构建多处复用的底层控制面与构建底座产品能力：
1. 将语法分析、依赖对账与分片规划收敛至**零业务字面量的独立强类型 Rust 引擎（`tools/oasis7-ci`）**，通过物化 JSON 执行契约解耦下游工作流与测试驱动；
2. 建立 **`policy_sha` 受信隔离引导、单一 `ci_version` 版本真源与受控 `[Slice: CI-Release]` 发版/回滚准入协议**，杜绝候选分支污染控制面或版本散落漂移；
3. 提供**原生测试产物单次编译分片投递、`target-stage` 回滚保护与宿主 Docker WASM 夹具并行构建能力**，压缩重型编译关键路径；
4. 统一管理 **预构建基础镜像不可变摘要（`@sha256`）、非 root 只读容器隔离与按摘要隔离的缓存命名空间轮转**，消除运行期现场联网安装抖动。

产品适用性：N/A；reason=本专题定义研发交付流水线控制面、独立基础包、测试产物分发与容器镜像底座的工程平台需求，不涉及游戏世界规则、经济协议或外部玩家交互；scope=`tools/oasis7-ci`、`third_party/oasis7-ci`、`ci/policy.toml`、`scripts/ci-test-artifacts.py`、`docker/ci-base` 及关联 GitHub Actions 工作流。

### 1.2 非目标

- 不改变外部 GitHub 分支保护必需检查名称（`required-gate`、`Slice, Scope-Lock & Architecture Ring Gate`）或 `oasis7.ci-full-result/v1` 发布回执外部契约。
- 不将 `tools/oasis7-ci` 合并进根业务 Cargo Workspace，不向业务代码传播 CI 控制工具依赖。
- 不允许候选分支（`tested_sha`）通过修改工作区配置自授容器特权、写缓存权限或缩减基线必跑范围。

## 2. 核心用户与高频场景

| 角色 | 高频使用场景 | 期望平台行为 |
| --- | --- | --- |
| 业务与架构开发者 | 拆分或重命名 workspace crate、修改常规 Rust 模块并发起 PR | 仅维护声明式包能力配置而无需触碰引擎源码；候选构建在预制只读容器内复用主干缓存，WASM 夹具并行构建不阻塞主编译关键路径 |
| CI 平台维护者（`repository_health_engineer`） | 升级 `oasis7-ci` 规划/拓扑引擎或轮转预构建基础镜像摘要 | 以 `ci/policy.toml` 为单一版本与摘要权威，经双语料回灌、`r1-audit` 与 `verify-workflows --check` 校验后，通过受控 `[Slice: CI-Release]` 原子切换或回滚 |
| QA 与发布负责人 | 运行依赖真实 provider preview WASM 或内置测试模块的 `required` / `full` 分片 | 测试附属产物与候选源码树严格同源绑定并经只读 checker 验签后注入，缺失或跨版本混用直接 fail-closed |

## 3. 稳定需求与验收条款

<a id="req-ci-eng-001"></a>
### REQ-CI-ENG-001：`oasis7-ci` 三层单向解耦规划引擎与零业务耦合契约

Trace ID: O7-REQ-5a8a5112-cacd-4e72-aa09-e64b37d68916

CI 控制面必须按 **L1 纯机制引擎层（`tools/oasis7-ci/src/`）→ L2 可组合能力契约层（`package_capabilities`）→ L3 统一策略数据与物化执行层（`selection.json`）** 单向解耦：L1 引擎源码对全仓动态解析的业务 package 名、target 名与目录名保持 **`0` 字面量硬编码**（由 `oasis7-ci r1-audit` 门禁强制阻断）；规划阶段一次性物化 `ordinary_execution_contract` 与 `workspace_support_execution_contract`，下游工作流容器路由、`scripts/ci-test-artifacts.py` 与 `scripts/ci-tests.sh` 均只读消费物化契约，保持候选执行侧对规划器源码的零导入耦合。

- 系统设计状态：已覆盖
- 系统设计依据：[三层解耦架构与单向依赖边界](ci-engine-and-policy-decoupling.design.md#three-layer-architecture)
- 实现状态：已验证
- 实现与验证依据：[`tools/oasis7-ci/src/lib.rs`](../../../tools/oasis7-ci/src/lib.rs)、[`tools/oasis7-ci/tests/cli_contracts.rs`](../../../tools/oasis7-ci/tests/cli_contracts.rs)、[`tools/oasis7-ci/tests/plan_projection_contracts.rs`](../../../tools/oasis7-ci/tests/plan_projection_contracts.rs)、[`scripts/tests/ci-support-profiles.test.py`](../../../scripts/tests/ci-support-profiles.test.py)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11097` 增加 PR 快速测试耗时检查，`#11309` 拆分架构校验与测试包模块。原验收基线 `2026-12-24` / `a7a7dc4ed4`（含 `#10028` 旧 v0 规划器物理退役、`#10417`/`#10428` 共享零信任 `workflow_select`、`#10821`/`#10823` `oasis7-ci` `v1.6.0` `arch_check` 默认等价 profile 去重与有界 `pigz` 封版、`#10867`/`#10901` 内联 SHA-256/`VerifiedUnpack` 与解包页缓存释放，以及 `#10921`/`#10922`/`#10923`/`#10929`/`#10930` `ci/policy.toml` 退役包许可与 `ci-tests.sh` 执行契约同步复核）；环境：Hosted Linux CI（`select`、`workflow-governance` 及 `oasis7-ci` `r1-audit`/`plan_projection_contracts` 契约测试矩阵）；验收范围：L1 引擎零业务包/target 字面量（`r1-audit` 门禁）、单一主键双域能力解析及候选执行端只读消费 `selection.json` 双物化契约（见 `AC-CI-ENG-001`）
- 剩余范围：无

<a id="ac-ci-eng-001"></a>
#### AC-CI-ENG-001：引擎零业务字面量与执行侧零导入耦合验收

Trace refs: O7-REQ-5a8a5112-cacd-4e72-aa09-e64b37d68916；对应 [REQ-CI-ENG-001](#req-ci-eng-001)。

1. 向 `tools/oasis7-ci/src/*.rs` 注入任一根 workspace 成员包名或 target 名字符串时，`oasis7-ci r1-audit` 必须返回非零并定位违规位置。
2. 双域包（同时具备 `ordinary_package` 与 `support_profile`）及跨版本包新增、删除、重命名均通过单一 `<pkg>` 主键表自洽解析，无平行硬编码列表。
3. 候选侧 `ci-test-artifacts.py` 与 `ci-tests.sh` 仅读取验签后的 `selection.json` 双物化契约，不导入任何规划引擎内部模块。

<a id="req-ci-pkg-001"></a>
### REQ-CI-PKG-001：`policy_sha` 受信隔离引导、单点版本真源与独立基础包发布协议

Trace ID: O7-REQ-50b155b6-f08c-4783-a7c8-7a20f0bfa968

`oasis7-ci` 必须作为与根业务 Workspace 物理隔离的独立极简 Rust Workspace 演进，并以 `ci/policy.toml` 的 `ci_version` 为外层引导与校验脚本的单一版本权威。所有规划、门禁汇总与本地 `check-local.py` 入口均须从受信 `policy_sha` 提取冻结载体至隔离目录并通过 `oasis7_ci_launcher.py` 校验摘要后启动；编译生成的 `rust.yml` 与 `rust-full.yml` 由单一拓扑模板确定性投影并通过 `verify-workflows --check` 防漂移；跨版本发版切流统一走 `[Slice: CI-Release]` 准入并保留 `N <-> N-1` 回滚能力。

- 系统设计状态：已覆盖
- 系统设计依据：[五类控制面所有权与物理分权矩阵](ci-versioned-foundation-package.design.md#foundation-package-boundary-and-permissions)
- 实现状态：部分实现
- 实现与验证依据：[`ci/policy.toml`](../../../ci/policy.toml)、[`scripts/governance/ci_launcher/oasis7_ci_launcher.py`](../../../scripts/governance/ci_launcher/oasis7_ci_launcher.py)、[`tools/oasis7-ci/tests/planner_r4_replay_contracts.rs`](../../../tools/oasis7-ci/tests/planner_r4_replay_contracts.rs)、[`scripts/tests/ci-workflow.test.py`](../../../scripts/tests/ci-workflow.test.py)
- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@9b5bf4e6de221c35beb8f6f6c44660525a7c4ff5`（`#10372` 与 `#10412` 已完成 `third_party/oasis7-ci` 及 `ci/policy.toml:ci_version="1.6.0"` 封版切流并关闭 `#10250`，`#10428` 已将 `rust.yml` / `rust-full.yml` 选路统一切流至共享 `workflow_select`）
- 剩余范围：封版后向普通 PR `P95 <= 10m` 长期目标的持续收敛

<a id="ac-ci-pkg-001"></a>
#### AC-CI-PKG-001：受信启动防污染、工作流零漂移与发版分权验收

Trace refs: O7-REQ-50b155b6-f08c-4783-a7c8-7a20f0bfa968；对应 [REQ-CI-PKG-001](#req-ci-pkg-001)。

1. 非 `[Slice: CI-Release]`（且无人类维护者 `pr-boundary-override`）的常规 PR 触碰受保护冻结发布包、`ci/policy.toml` 或工作流生成物时，被 `check-pr-boundaries.sh` 在前置门禁直接拦截。
2. 候选工作树中的 symlink、篡改二进制或 `sys.path` 注入无法污染从 `policy_sha` 提取的受信 `oasis7-ci` 执行环境。
3. `oasis7-ci verify-workflows --check` 对手改 `.github/workflows/rust.yml` 或 `rust-full.yml` 托管区块的漂移返回非零。

<a id="req-ci-art-001"></a>
### REQ-CI-ART-001：原生测试产物分片投递、`target-stage` 安全回滚与 WASM 夹具并行构建

Trace ID: O7-REQ-5179ea10-dd90-49d4-90f3-495180610205

普通与扩展测试构建须遵循“同候选源码构建一次、多核打包校验、多执行分片只读解包消费”契约：
1. 产物打包与合并支持有界多核摘要校验及原生 `target-stage` / `target-restore` 异常回滚保护，恢复中断或校验失败时不得留下半污染的 `target/` 目录；
2. 候选只读容器构建遇到 `deferred_host_docker_wasm_fixtures`（内置测试模块与 `local_test_provider` preview WASM）时，必须支持剥离至无 `apt`/`rustup` 开销的并行裸机作业 `oasis7-wasm-fixtures-candidate` 同步构建，并在 `unpack-ordinary` 阶段与容器编译的 `sync_builtin_wasm_identity` 只读 checker 合并验签，严禁回退本地缓存或占位模块。

- 系统设计状态：已覆盖
- 系统设计依据：[附属产物准备、验证与投递合同](preview-provider-native-test-artifacts.design.md#preview-provider-native-design)、[候选构建容器与延迟 WASM 夹具并行合并](ci-base-images.design.md#ci-base-image-trust)
- 实现状态：已验证
- 实现与验证依据：[`scripts/ci-test-artifacts.py`](../../../scripts/ci-test-artifacts.py)、[`tools/oasis7-ci/tests/cargo_target_cache_cli.rs`](../../../tools/oasis7-ci/tests/cargo_target_cache_cli.rs)、[`tools/oasis7-ci/tests/phase4_atomic_multicore.rs`](../../../tools/oasis7-ci/tests/phase4_atomic_multicore.rs)、[`scripts/tests/ci-formal-process-ordinary-delivery.test.py`](../../../scripts/tests/ci-formal-process-ordinary-delivery.test.py)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`。增量复核：`#11312` 从 `legacy_viewer_process_consumers` 剔除已退役 `"oasis7"` 伞包名并放行 `viewer_live_integration` 归属迁回 `oasis7_runtime_host`，`#11382` 完成 `oasis7_chain_runtime` `viewer_live_integration` 移除，`#10991` 补齐 USTAR 与 PAX 长路径投递，`#11260` 调整测试产物分片。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#10277`/`#10291`/`#10372`/`#10525`/`#10551` 原生 `target-stage` 回滚、并行 `oasis7-wasm-fixtures-candidate` 与多核 `pigz` 分片投递，`#10682`/`#10740`/`#10751`/`#10811` 候选编译与执行分片动态均衡，`#10823` `oasis7-ci` `v1.6.0` 封版镜像轮转及 PR `#10867`/`#10901` 顺序解包 `POSIX_FADV_DONTNEED` 页缓存即时释放与 `unpack-restore` 复核）；环境：Hosted Linux CI（`Rust` 与 `Rust Full` 候选构建、WASM 夹具合流与分片解包门禁）及本地 `oasis7-ci` `cli_contracts`（`cargo_target_cache_cli`、`phase4_atomic_multicore`）与 `ci-formal-process-ordinary-delivery.test.py` 契约单测；验收范围：原生 `target-stage` / `target-restore` 异常自动回滚零残余、有界多核分片打包解包与页缓存控峰、并行 `oasis7-wasm-fixtures-candidate` 与只读 `sync_builtin_wasm_identity` 同源 fail-closed 合并验签（见 `AC-CI-ART-001`）
- 剩余范围：无（现存 `_DEFAULT_STRUCTURAL_ARTIFACT_POLICY` 与内联执行车道默认配置仅服务脱离完整工作树的离线单测夹具，`artifact-v1` `partitions=["all"]` 为窄变更单 owner 不分片正式契约，`legacy_viewer_process_consumers` 已随 `#10573` / `#11089` 退役 `oasis7_legacy_viewer_host` 及 `#11151` / `#11312` 剔除已退役 `"oasis7"` 伞包名收敛为仅含活跃消费者的 package-wide 回退测试闭包，不扩张活跃 workspace 成员）

<a id="ac-ci-art-001"></a>
#### AC-CI-ART-001：同源验签注入、缓存恢复回滚与延迟夹具合流验收

Trace refs: O7-REQ-5179ea10-dd90-49d4-90f3-495180610205；对应 [REQ-CI-ART-001](#req-ci-art-001)。

1. `target-restore` 遇到损坏归档或部分解压异常时自动回滚至恢复前干净状态并返回非零，不遗留混合世代构件。
2. 延迟 WASM 夹具归档的 `tested_sha`、`source_sha`、`checkout_tree_sha256` 或任一文件 SHA-256 不匹配，或 `sync_builtin_wasm_identity` 校验失败时，`unpack-ordinary` 与测试执行端均 fail-closed 拒绝启动并禁止导出 `OASIS7_PREVIEW_TEST_PROVIDER_*` 环境变量。

<a id="req-ci-img-001"></a>
### REQ-CI-IMG-001：CI 预构建基础镜像摘要锁定、非 root 只读隔离与缓存配对轮转

Trace ID: O7-REQ-afda920e-abb8-4509-aae7-9641217e3115

Linux Hosted CI 常规编译、架构检查、浏览器回归与打包任务必须消费由可信 `main` 发布的分层基础镜像（统一登记于 `ci/policy.toml` 与 `PUBLISHED_CI_BASE_IMAGES`，按完整 `@sha256:<64hex>` 锁定，零现场 `apt`/`rustup` 回退掩盖缺件）：候选容器强制以非特权 `1001:1001` 身份、只读缓存（`cache-mode: read`）及阻断 `/var/run/docker.sock` 访问边界运行；所有依赖系统库或编译器 ABI 的缓存命名空间必须包含完整镜像 digest，并在镜像摘要轮转切流时成套切换 `digest`、`image_source` 与退役命名空间驱逐策略。

- 系统设计状态：已覆盖
- 系统设计依据：[镜像结构与消费边界](ci-base-images.design.md#ci-base-image-structure)、[构建、发布与信任决策](ci-base-images.design.md#ci-base-image-trust)
- 实现状态：已验证
- 实现与验证依据：[`scripts/ci-release-web-image.py`](../../../scripts/ci-release-web-image.py)、[`scripts/ci-rust-cache-admission.py`](../../../scripts/ci-rust-cache-admission.py)、[`scripts/tests/ci-image-cache.test.py`](../../../scripts/tests/ci-image-cache.test.py)、[`scripts/tests/ci-release-web-image.test.py`](../../../scripts/tests/ci-release-web-image.test.py)、[`scripts/tests/ci-portable-cache-container-contract.test.py`](../../../scripts/tests/ci-portable-cache-container-contract.test.py)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11113` 轮转预构建镜像，`#11171`、`#11186` 将编译缓存准入切换到编译 ABI 指纹。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#10412`、`#10525`、`#10556`、`#10662`、`#10823` 与 `#10888` 全部 GHCR `v1.6.0` 基础镜像与专用 CodeQL 镜像 `@sha256:` 摘要及缓存命名空间成套轮转，及 `#10612`/`#10713` Viewer 缓存准入元组复核）；环境：Hosted Linux CI 容器执行环境与 `ci-release-web-image.test.py` / `ci-portable-cache-container-contract.test.py` 镜像缓存契约单测；验收范围：全链路 `@sha256:` 摘要与 `image_source` 成套锁定、非特权 `1001:1001` 只读缓存与 Docker Socket 阻断边界、以及镜像 digest 绑定的缓存命名空间隔离（见 `AC-CI-IMG-001`）
- 剩余范围：无（后续镜像版本升级按发版轮转规程成套推进）

<a id="ac-ci-img-001"></a>
#### AC-CI-IMG-001：镜像摘要成套对齐、Docker Socket 隔离与零跨 Digest 串缓存验收

Trace refs: O7-REQ-afda920e-abb8-4509-aae7-9641217e3115；对应 [REQ-CI-IMG-001](#req-ci-img-001)。

1. 任一工作流、脚本或派生 Dockerfile 中的 `@sha256:` 引用与 `PUBLISHED_CI_BASE_IMAGES` / `ci/policy.toml` 不一致，或出现新 `digest` 搭配旧 `image_source` 的半边提升时，`ci-image-cache.test.py` 与 `ci-release-web-image.test.py` 必须在 `workflow-governance` 阻断失败。
2. 候选只读构建容器启动预检必须确认 `UID/GID == 1001:1001`、canonical checkout 路径同 inode 且连接 `/var/run/docker.sock` 返回权限拒绝。

## 4. 设计覆盖与实现状态总表

| 需求条款 | Trace refs | 系统设计状态 | 实现状态 | 关键设计入口 |
| --- | --- | --- | --- | --- |
| [REQ-CI-ENG-001](#req-ci-eng-001) | `O7-REQ-5a8a5112-cacd-4e72-aa09-e64b37d68916` | 已覆盖 | 已验证 | `ci-engine-and-policy-decoupling.design.md#three-layer-architecture` |
| [REQ-CI-PKG-001](#req-ci-pkg-001) | `O7-REQ-50b155b6-f08c-4783-a7c8-7a20f0bfa968` | 已覆盖 | 部分实现 | `ci-versioned-foundation-package.design.md#foundation-package-boundary-and-permissions` |
| [REQ-CI-ART-001](#req-ci-art-001) | `O7-REQ-5179ea10-dd90-49d4-90f3-495180610205` | 已覆盖 | 已验证 | `preview-provider-native-test-artifacts.design.md#preview-provider-native-design` |
| [REQ-CI-IMG-001](#req-ci-img-001) | `O7-REQ-afda920e-abb8-4509-aae7-9641217e3115` | 已覆盖 | 已验证 | `ci-base-images.design.md#ci-base-image-structure` |

## 5. 相邻权威与维护触发

- 分层选测策略、未知路径门禁与四小时周期回归目标：[CI 分级执行 PRD](ci-tiered-execution.prd.md)。
- 工作流成本评估、降频收窄、同源熔断与跨 `policy_sha` 安全退场：[CI 瘦身与退场需求](ci-slimming-and-retirement.prd.md)。
- 内置 WASM 跨环境确定性门禁：[Builtin WASM Docker Canonical Gate PRD](ci-builtin-wasm-docker-canonical-gate.prd.md)。
