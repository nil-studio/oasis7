# Rust 工程契约需求

- 专业条款：`PRD-ENGINEERING-036`
- 状态：`active`，目标合同；设计覆盖与实现状态分别判断。
- 主责：engineering 维护者；各 crate、Runtime 与对外接口 owner 维护各自语义。
- 上游：[工程域需求](../prd.md#PRD-ENGINEERING-036)
- 技术设计：[Rust 工程契约系统设计](rust-engineering-contracts.design.md)
- 实施验收：[验证手册](rust-engineering-contracts.manual.md)，方法与执行结果分别维护。
- 审读基线：`nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`。

## 1. 目标与适用边界

开发者应能在明确位置维护共享 Cargo 配置，知道哪些依赖关系违反现行架构，并能复现对外协议产物。评审者应能区分配置去重、实际能力变化、生成漂移和协议兼容性，避免把其中一项检查当成全部正确性的证明。

本专题覆盖第一方 workspace 的共性配置、已有架构边界的检查方法、有界的模块内部错误语义保护，以及已登记协议 profile 的派生产物。独立 workspace、第三方代码、运行时权威、发布权限与 required/full 门禁仍由原主责维护。当前根 workspace 排除的 `tools/oasis7-command-center` 保持独立，不能隐式继承根 workspace 或为统一配置而被并入。

产品适用性：N/A；reason=本专题工程要求拥有开发期治理机制，不新增玩家功能或发布承诺；scope=workspace 配置、依赖/源级检查、错误传播与生成生命周期。机制消费的既有游戏接口、共享客户端与授权合同仍然适用，具体承接见[设计需求分配](rust-engineering-contracts.design.md#21-需求承接与分配表)，不以工程 N/A 排除它们。

### 非目标

本专题不要求一次性迁移所有 crate，不合并独立版本策略，不升级 Rust、resolver 或依赖，不重写现有 Runtime 分层，不将所有客户端包视为同一种能力边界，不新增游戏 API 写路由，也不改变 JSON/CBOR、签名或世界提交语义。不引入新的任务身份、审批链、强制 Issue 或历史整改台账。

## 2. 稳定要求与验收

<a id="req-rust-001"></a>
### REQ-RUST-001：Workspace 共性有唯一维护位置，迁移保持构建语义

Trace ID: O7-REQ-3dae99ae-2b00-4ba4-b5fd-4311965733cf

共享依赖来源、版本和已采纳的共性 lint 应由 workspace 配置承载，成员显式继承；具有独立语义的包属性、feature 接口、平台依赖和测试能力继续由成员拥有。归一配置前后，受影响构建配置的实际依赖身份、来源、版本、feature 和 target 条件必须等价。配置去重本身不得启用新能力、升级依赖或扩大生产依赖闭包。

产品适用性：N/A；reason=本要求约束 Cargo 维护方式与构建语义；scope=第一方 workspace 及其显式迁移范围。

<a id="ac-rust-001"></a>
#### AC-RUST-001：可验证的同义迁移

Trace refs: O7-REQ-3dae99ae-2b00-4ba4-b5fd-4311965733cf；对应 [REQ-RUST-001](#req-rust-001)。

1. 以 Cargo 识别的 workspace 成员确定归属；对本次迁移涉及的成员和声明说明继承与保留本地配置的理由，独立 workspace、vendor 和第三方代码不被错误纳入。
2. normal、build、dev、target 条件、optional、依赖别名与有意保留的多版本关系不因归一而改变；共享 features 不取所有消费者需求的并集。
3. 在仓库固定工具链上，对受影响 root/target/features 比较基线与候选依赖图；`Cargo.lock` 无变化不是 feature 等价的充分证据。直接读取 manifest 的现有安全检查、CI 规划、构建与打包工具须继续理解本次采用的声明形式，保持原检查语义和失败条件。
4. 本地和 CI 采用同一共性 lint 定义，CI 的目标选择与告警升级策略继续明确。新增更强 lint 必须独立说明适用范围和存量影响，不能借继承配置静默全仓启用。
5. 未验证的成员或构建组合如实保留原声明与覆盖缺口；不得因部分迁移宣称全 workspace 已归一或编译必然更快。

- 系统设计状态：已覆盖
- 系统设计依据：[Workspace 合同](rust-engineering-contracts.design.md#workspace-policy)、[Lint 继承](rust-engineering-contracts.design.md#lint-policy)
- 实现状态：部分实现
- 实现与验证依据：[根 `Cargo.toml`](../../../Cargo.toml)、[验证手册](rust-engineering-contracts.manual.md)；首版 6 个成员已显式继承 workspace package/依赖/lint
- 剩余范围：其余成员按批次执行同义迁移、依赖图等价检查与 lint 继承，以各实施 PR 的候选图和实际 CI 为证据

<a id="req-rust-002"></a>
### REQ-RUST-002：现行架构边界可检查、可定位，合法组合有准确范围

Trace ID: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84

依赖规则必须追溯到现行模块合同，按真实 package identity、依赖方向、kind、target 与 feature 检查直接声明和激活的传递闭包。合法的服务组合、DTO/验证核心复用与测试互操作必须保留其准确作用域；不能用目录名或统一禁止 dev 依赖替代职责判断。

产品适用性：N/A；reason=本要求新增依赖检查机制，不重定义世界执行与客户端产品能力；scope=结构规则的表达、覆盖和诊断。被检查的客户端产品合同继续由原要求与专业设计拥有。

<a id="ac-rust-002"></a>
#### AC-RUST-002：结构违规与检查不完整可区分

Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；对应 [REQ-RUST-002](#req-rust-002)。

1. 每条规则包含上游条款、受检查根、禁入对象、依赖 kind 和支持组合；重命名依赖、workspace 继承、间接边与 build 边不能绕过检查。
2. Game Client/Harness 隔离、Runtime/State/Projection 边界和 Launcher/协议工具轻量边界按[方向矩阵](rust-engineering-contracts.design.md#boundary-matrix)分别表达。Projection/Service 复用 Game Client、Provider bridge 消费 Simulator DTO，以及协议工具 dev 互操作不得误报。
3. 默认生产、无默认 feature 的轻量配置、显式生产能力、required/full 测试能力分别验证；只报告实际支持和执行的组合，不能以 `--all-features` 代替生产证明。可信普通快速合同可由当轮必需的精确 target 编译、Clippy 和真实测试承接有界源码改动，额外编译矩阵交给周期 full；全部声明与登记配置的依赖图仍逐轮核查，延期项单独报告。混合未覆盖输入、共享控制与必要加测保留原编译要求，不能将快速变体称为完整矩阵等价验证。
4. 输出至少区分 `pass`、`violation`、`inspection_error`、`coverage_gap`，包含规则、root、host/target、features、可定位依赖路径和上游依据；解析失败不得返回通过。
5. 启用检查前验证真实正例、违规反例及 CI 接线；结构通过不替代运行时权限、持久化、世界结果或跨入口恢复验收。

- 系统设计状态：已覆盖
- 系统设计依据：[架构规则](rust-engineering-contracts.design.md#architecture-rules)、[方向矩阵](rust-engineering-contracts.design.md#boundary-matrix)、[检查合同](rust-engineering-contracts.design.md#inspection-contract)
- 实现状态：已验证
- 实现与验证依据：[`scripts/cargo-dev-architecture.json`](../../../scripts/cargo-dev-architecture.json)、[`tools/oasis7-ci/src/arch_check.rs`](../../../tools/oasis7-ci/src/arch_check.rs)、[`tools/oasis7-ci/tests/arch_check_contracts.rs`](../../../tools/oasis7-ci/tests/arch_check_contracts.rs)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`。增量复核：`#11151` Wave P3 遗留清理全部收官（`#11164` 移除 `oasis7_distfs` 零消费者 CAS 兼容重导出、`#11216` 删除 `oasis7_world_service` 任务报价兼容垫片、`#11297` 退役 `oasis7_chain_runtime` `viewer_demo`/`viewer_server` 生产导出、`#11338`/`#11382` 将全部 19 个 `ViewerRuntimeLiveServer` 会话测试迁回 `oasis7_runtime_host` 并移除 `oasis7_chain_runtime -> oasis7_runtime_host` dev 依赖，同时在 `chain-runtime-umbrella-retirement` 的 `forbidden` 中单调锁定 `oasis7_runtime_host`、`oasis7_provider_decision`、`oasis7_model_provider` 与 `async-openai`），`#11385` 拆出零 `reqwest` 依赖的 `wasm32` 兼容验证核 `oasis7_game_client_formal_verifier`，`#11309` 将架构配置校验拆至 `arch_check_config.rs`，`#11346` 登记原生任务 SDK 隔离待处理项。原验收基线 `2026-12-26` / `ac8bf999e4`（含 `#10634`/`#10821` `arch_check` 默认等价 profile 去重、`#10914` 37 条跨层冗余生产依赖边裁剪锁定、`#10923` `oasis7_world_incremental_runtime` 零例外隔离规则追加、`#10929` `oasis7_protected_bft_legacy` 与 `#11089` `oasis7_legacy_viewer_host` 两大过渡包物理退役、`#10934` 共识/节点高水位模块解耦、`#10949` 单调 `forbidden` 收紧与新包零例外规则双写免 `pr-boundary-override` 校验复核、`#11132` `oasis7_client_cli` 测试解耦，以及 `#11118` `oasis7_chain_live_services`、`#11165` `oasis7_world_state_owned_graph`、`#11193` `oasis7_world_incremental_domains`、`#11217` `oasis7_provider_decision`、`#11265` `oasis7_world_gameplay_projection`、`#11385` `oasis7_game_client_formal_verifier` 净室拆包隔离，覆盖当前 95 个活跃成员）；环境：Hosted Linux CI（`rust_baseline` 架构依赖图门禁）与本地 `test_ci_architecture.py` 及 `oasis7-ci` `arch_check_contracts` 契约单测套件；验收范围：`cargo-dev-architecture.json` 依赖方向矩阵、重命名/间接边/build 边防绕过、`pass`/`violation`/`inspection_error`/`coverage_gap` 四态诊断输出及局部快速合同全图核查闭环（见 `AC-RUST-002`）
- 剩余范围：无（未登记平台或新组合按契约不声称覆盖，后续新增规则按常规维护登记）

<a id="req-rust-003"></a>
### REQ-RUST-003：协议产物可重现，权威源、服务范围与兼容性明确

Trace ID: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc

对外类型、schema 和文档产物必须能由明确的 wire/profile 输入重现，并检测遗漏生成、手改生成物和不完整输出。共享 Rust 合同拥有结构与 codec，接口 owner 拥有已开放路由、认证、限制与 profile 收窄；生成器不构成新的业务真值，不能从 public DTO 推导功能已上线。

首个实施切片限定为现有 signed-read bootstrap profile：保留其人工维护 OpenAPI，派生 TypeScript 与独立 JSON Schema，并以真实 parser/handler/codec fixtures 校验。其他 Rust 根类型、Viewer、World Service profile 后续按实际消费者登记，不因本设计存在自动纳入。

后续增量先选真实 `game_read_api::render_response` 的最小错误 envelope，按[真实 DTO 迁移](rust-engineering-contracts.design.md#real-dto-increment)提取被 handler 消费的唯一结构，再迁移该 component 的生成来源。当前生成器仍只消费人工 OpenAPI；本条不声称已有 Rust 导出入口，也不把 `ReadInfo`、动态 `data` 或完整游戏 API 顺带纳入。

产品适用性：N/A；reason=本要求拥有开发期生成与漂移检查机制；scope=已登记 profile 的派生产物管理。既有游戏 API、编码、鉴权和恢复要求通过设计承接，仍须独立验证。

<a id="ac-rust-003"></a>
#### AC-RUST-003：完整产物集与三类验证

Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；对应 [REQ-RUST-003](#req-rust-003)。

1. 每个 profile 登记权威输入、导出根、适用 target/features、协议版本、生成工具及输出集合；包版本、API revision、schema revision 与 Viewer protocol version 各守其语义。
2. 同一受支持输入与锁定工具产生字节一致的结果；生成内容不含时间戳、绝对路径或无关提交引起的版本噪声。`check` 不修改仓库，`write` 在临时目录完成验证后更新受管文件。
3. 缺失、额外、过期、混合 generation、无法解析的引用及未支持的输入语义必须明确失败；首切片检查实际采用的 OpenAPI/JSON Schema 构造，custom serde 与泛型验证仅适用于已登记 Rust component 的 profile。不得覆盖人工输入，或用 `any`/宽泛 schema 掩盖本应精确表达的类型。
4. Bootstrap 的五条 GET、只读声明、`fixed_commit` 可缺省或为 null、严格未知请求字段处理与递归整数字符串投影保持现有范围；非 null 历史读仍被拒绝，响应对象保留各自允许扩展的合同。人工 OpenAPI 补齐 `DecimalU64` 的可机读上界后再派生，使 schema 与真实 codec 一致拒绝越界。动态 `data` 的未定义结构如实使用有界 JSON/`unknown`，不声称完整世界 schema。
5. 分别验证生成漂移、wire/消费者兼容性和真实服务语义。`DecimalU64`、裸 `u64`、字段缺省、enum、规范 JSON/CBOR 与签名域保持原行为；未具备 lossless codec 与跨语言 golden 的 profile 不发布可调用的 JS 签名/编解码能力。
6. 中断、并发修改、写入冲突与回滚有明确处理；未形成完整且校验通过的产物集不得打包发布。生成成功不证明实际部署、授权成功或世界效果。

- 系统设计状态：已覆盖
- 系统设计依据：[产物合同](rust-engineering-contracts.design.md#artifact-contract)、[Wire 保持](rust-engineering-contracts.design.md#wire-preservation)、[真实 DTO 增量](rust-engineering-contracts.design.md#real-dto-increment)
- 实现状态：部分实现
- 实现与验证依据：[`crates/oasis7_agent_api/src/game/read_bootstrap.openapi.json`](../../../crates/oasis7_agent_api/src/game/read_bootstrap.openapi.json)、[`crates/oasis7_agent_api/src/game.rs`](../../../crates/oasis7_agent_api/src/game.rs)、[`crates/oasis7_runtime_host/src/game_read_api.rs`](../../../crates/oasis7_runtime_host/src/game_read_api.rs)；signed-read bootstrap TS/schema 生成与 `ReadBootstrapError` 权威输入切换已落地
- 剩余范围：`ReadInfo`、`ReadProjection` 与动态 `data` 及其他未登记协议 profile 仍需按独立小切片登记与迁移

<a id="req-rust-004"></a>
### REQ-RUST-004：模块内部的错误决策边界可定位，事实不被诊断文本替代

Trace ID: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164

Cargo 图无法表达的模块内部约束，只在有具体消费方、可检出反例和明确例外的边界增量实施。优先用已有类型、模块可见性和构造入口保留错误类别、原因与来源；重试、回退或展示决策消费原合同允许的结构化事实，诊断措辞变化不能静默改变这些决策。旧文本输入在明确的兼容适配位置解释，不被冒充为新的本地观测；不因此禁止所有字符串错误、格式化、日志或必要兼容字段。

首个边界为 Node 已有网络错误分类到实际 fallback 消费者，设计见[模块内部与错误保真](rust-engineering-contracts.design.md#module-error-boundary)。现有类型化和回归已实现；待补的是源级作用域、反例和检查接线，不重做原迁移。纯计算路径不为套分层模板增加动态分派、分配或无收益的 adapter；不要求重排全仓目录、拆 crate 或先拆 Node capability trait。

产品适用性：N/A；reason=本要求保护现有实现语义并定义开发期检查，不新增网络恢复或玩家可用性承诺；scope=登记的模块/函数、错误传播、兼容例外和实际检查接线。

<a id="ac-rust-004"></a>
#### AC-RUST-004：精确作用域、语义反例与真实执行

Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164；对应 [REQ-RUST-004](#req-rust-004)。

1. 将 Cargo 规则、`FormalReadError`、Node typed network failure、现有协议生成分别列为已存在能力；本次源级检查与真实 DTO 输入迁移保留未实施状态，不把已完成的类型化重新列为缺陷。
2. 选定函数、输入适配、结构化事实、实际 fallback 消费者与旧文本例外有明确路径。新增语义须归原领域 owner；Node capability 评估与玩家能力展示仍由其原任务拥有。
3. 用真实错误构造和实际消费函数验证：只改诊断文案不改决策，来源/原因/协议冲突不被压成同一个可重试状态，旧快照保持保守解释。刻意恢复文本决策应被定向反例检出；已有覆盖足够时直接复用。
4. 每条源级规则声明 owner、依据、路径/函数、支持语法、例外、诊断级别与启用阶段；可证明违规、解析失败和覆盖缺口分开。warning 不自动升级为 required 失败，error 也只有在实际选择和执行接线后才构成门禁；不能因规则文件存在宣称已阻断。
5. 新增检查保留生产与测试范围，误报例外精确且可复核；未知宏/别名、跨函数数据流与所有 feature 的完整性不被普通语法扫描冒领。检查接入、行为回归和协议兼容分别提供证据；按[小而完整的 PR](../workflow/source-of-truth.md#small-complete-pr)组织交付，无下游阻塞且在建议规模内时单 PR 收口，确需分步交付时保留后续实现与最终验收。

- 系统设计状态：已覆盖
- 系统设计依据：[模块内部与错误保真](rust-engineering-contracts.design.md#module-error-boundary)、[源级检查接线](rust-engineering-contracts.design.md#source-rule-enforcement)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_node_network/src/network_error_classification.rs`](../../../crates/oasis7_node_network/src/network_error_classification.rs)、[`crates/oasis7_node/src/network_bridge_typed_failure_tests.rs`](../../../crates/oasis7_node/src/network_bridge_typed_failure_tests.rs)、[`tools/oasis7-ci/src/arch_check.rs`](../../../tools/oasis7-ci/src/arch_check.rs)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11309` 拆出配置校验，保留 `arch_check.rs` 的源规则检查入口。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#10594` `oasis7_node_network` 拆包、`#10634`/`#10821` `arch_check` 默认等价 profile 去重及 `#10709` 标准 `mod` 化复核）；环境：Hosted Linux CI（`rust_baseline` `source_rules` 源级门禁与 `oasis7_node` 契约测试）及本地 `oasis7-ci` `arch_check_contracts` 单测；验收范围：Node 网络错误结构化事实分类到 fallback 消费者保真、旧文本兼容适配边界隔离、定向文本决策反例检出及 `source_rules` 门禁接线闭环（见 `AC-RUST-004`）
- 剩余范围：无（后续新增模块内部错误决策边界按同一 `source_rules` 机制增量登记，不将有意保留的兼容文本适配列为清理目标）

<a id="req-rust-005"></a>
### REQ-RUST-005：编译单元边界沿真实领域演进，收益以实测证明

Trace ID: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9

调整 crate 边界的目的，是减少日常改动必须重编的源码量、编译身份和缓存失效传播范围。新边界须沿已有职责、调用与权限边界切分，无依赖环，并以真实生产消费者改为直接使用新边界作为终点。统一事务、状态 owner、资源预算、安全授权以及 WAL/replay/recovery 等原子合同不得因拆分被切断；不得复制类型、codec 或状态 owner，也不为拆分引入第二执行环或无收益的 trait facade。不以 crate 数量、LOC 上限或未实测的分钟数作为目标。

产品适用性：N/A；reason=本要求只调整工程编译拓扑，不改变世界规则、协议字节、权限或玩家能力；scope=第一方 workspace 的 crate 边界、依赖方向、编译测量及新增成员的检查登记。

<a id="ac-rust-005"></a>
#### AC-RUST-005：候选可复核，试点真实接线并证明净收益

Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9；对应 [REQ-RUST-005](#req-rust-005)。

1. 候选表基于固定 SHA 的实际包图、模块耦合与改动频率，写明预期不再重编的单元或消费者；不实施的候选同样记录理由。
2. 新成员登记到[方向矩阵](rust-engineering-contracts.design.md#boundary-matrix)、`scripts/cargo-dev-architecture.json`、PR 切片环映射及 CI scope/产物归属，并验证禁止反向边的反例。
3. 迁移覆盖实际调用者、测试入口与工具/发布消费者；兼容 facade 在同一计划内退役，只交付新库而无真实消费不算完成。
4. 在同一配置下比较迁移前后的重编单元、相关 unit 耗时或关键路径、产物大小与维护触点；数据不足时如实标注未知，不以单次暖缓存或缩小测试范围代替。
5. 协议字节、持久化、权限与恢复语义保持不变，原有正式回归继续执行；收益不成立时停止扩展该方向，并保留回退路径。

- 系统设计状态：已覆盖
- 系统设计依据：[编译拓扑与领域 crate 边界](rust-engineering-contracts.design.md#compile-topology-governance)、[跨 Invocation 第三方 Feature 下界](rust-engineering-contracts.design.md#third-party-feature-unification-floor)
- 实现状态：部分实现
- 实现与验证依据：[根 `Cargo.toml`](../../../Cargo.toml)、[`scripts/cargo-dev-architecture.json`](../../../scripts/cargo-dev-architecture.json)；已完成多轮领域子包提取与消费者切流
- 剩余范围：后续登记的候选领域拆包批次仍须按同一无环边界、消费者真实切流与编译收益实测契约持续推进

<a id="req-rust-006"></a>
### REQ-RUST-006：Workspace 五层单向依赖拓扑与全成员架构环净室登记

Trace ID: O7-REQ-eaf51cf7-40fa-4d38-b771-5653c499ac59

全仓所有活跃第一方 workspace 成员必须同时具备清晰的宏观分层归属与可执行边界登记：在 Cargo 编译依赖上遵守 `L0–L4` 五层单向净室拓扑（区分纯零 I/O 协议原语与带能力底层叶子库，禁止下层反向依赖上层或回流已退役兼容伞包 `oasis7`），在 PR 爆炸半径控制上 100% 完成 `L0–L3` 切片四环映射，且受管第三方补丁统一归口于 `vendor/`（根目录零散落 `vendor-*`）。

产品适用性：N/A；reason=本要求约束工作区宏观依赖拓扑、第三方补丁净室归口与新包登记完整性，不改变对外游戏业务规则；scope=根 `Cargo.toml` 全体 workspace 成员、`vendor/`、`scripts/cargo-dev-architecture.json` 与 `scripts/check-pr-boundaries.sh` 环映射。

<a id="ac-rust-006"></a>
#### AC-RUST-006：全成员分层覆盖与净室不变量可验证

Trace refs: O7-REQ-eaf51cf7-40fa-4d38-b771-5653c499ac59；对应 [REQ-RUST-006](#req-rust-006)。

1. 新增或拆分任何 workspace 成员时，同一 PR 必须完成 `L0–L4` 依赖层定位、`scripts/cargo-dev-architecture.json` 边界覆盖及 `scripts/check-pr-boundaries.sh` 的 `L0–L3` 切片环映射，三层全景报表校验未映射 crate 数始终为 `0`。
2. `oasis7_domain_types` 与纯协议 L0 子集不得逆向引入带文件系统、网络或宿主渲染能力的叶子库；所有成员严禁重新引入已退役的 `crates/oasis7` 伞包依赖。
3. 第三方源码补丁仅允许存放在受管 `vendor/` 子目录并通过来源 provenance 契约测试校验，仓库根目录不得新增 `vendor-*` 平铺目录。

- 系统设计状态：已覆盖
- 系统设计依据：[Workspace 五层依赖拓扑](rust-engineering-contracts.design.md#workspace-layering-topology)
- 实现状态：已验证
- 实现与验证依据：[根 `Cargo.toml`](../../../Cargo.toml)、[`scripts/cargo-dev-architecture.json`](../../../scripts/cargo-dev-architecture.json)、[`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`。增量复核：`#11382`（`#11151` PR 9/10）断开 `oasis7_chain_runtime -> oasis7_runtime_host` 跨包测试边并在 `chain-runtime-umbrella-retirement` 单调收紧 `forbidden`，`#11385` 登记 `oasis7_game_client_formal_verifier`，`#11269` 登记 `oasis7_world_gameplay_projection`，`#11363` 变更关单检查；全仓 95 个成员均有环映射。原验收基线 `2026-12-26` / `ac8bf999e4`（含 `#10838` `oasis7_runtime_paged_plan`、`#10883` `oasis7_chain_host_services`、`#10923` `oasis7_world_incremental_runtime`、`#10939` `oasis7_world_state_effects`、`#10940` `oasis7_node_types`、`#11085` `oasis7_runtime_paged_domain_steps`、`#11118` `oasis7_chain_live_services`、`#11165` `oasis7_world_state_owned_graph`、`#11193` `oasis7_world_incremental_domains`、`#11217` `oasis7_provider_decision`、`#11265` `oasis7_world_gameplay_projection`、`#11385` `oasis7_game_client_formal_verifier` 净室拆包登记，`#10929` `oasis7_protected_bft_legacy` 与 `#11089` `oasis7_legacy_viewer_host` 物理退役，及 `#10949`/`#11132`/`#11382` `crate_to_ring_static()` 新包环号登记与单调 `forbidden` 边收紧免 `pr-boundary-override` 门禁复核）；环境：Hosted Linux CI（`pr-boundary-gate`、`rust_baseline` 架构图核查）与本地三层全景报表 `--strict` 校验；验收范围：全仓 95 个活跃 workspace 成员 `L0–L4` 五层单向依赖覆盖与 `L0–L3` 切片四环 100% 映射（`L0=34, L1=21, L2=20, L3=20; unmapped=0`）、已退役 `crates/oasis7`、`oasis7_protected_bft_legacy` 与 `oasis7_legacy_viewer_host` 零回流及根目录零散落 `vendor-*` 净室归口（见 `AC-RUST-006`）
- 剩余范围：无（后续每次新增或拆分 workspace 成员按维护触发同 PR 同步登记依赖层与切片环映射）

<a id="req-rust-007"></a>
### REQ-RUST-007：Cargo Feature 事实冻结与跨 Invocation 指纹防膨胀门禁

Trace ID: O7-REQ-8a496546-e2ce-49b0-95d9-271a52ac4a0a

Workspace 成员的 Cargo `[features]` 声明、传播 token 及内部 path 依赖的 `optional` / `default-features` / 显式 `features` 事实必须受确定性清单与代际策略约束（`feature_policy`）；未经独立前置 `pending` 策略审批，日常代码与拆包重构严禁静默新增 Cargo feature 或内部可选边。同时，L0 共享底座的零膨胀第三方 feature unification 下界与 native/`wasm32` 目标隔离必须保持稳定，防止跨 Cargo invocation 触发核心库重复重编。

产品适用性：N/A；reason=本要求约束 Cargo feature 演化审批与跨命令编译缓存指纹稳定性，不改变任何运行时业务语义；scope=全仓 `Cargo.toml` feature 清单、`oasis7-ci check-graph --feature-inventory` 及 L0 第三方依赖下界。

<a id="ac-rust-007"></a>
#### AC-RUST-007：零隐式 Feature 扩张与下界防回退验收

Trace refs: O7-REQ-8a496546-e2ce-49b0-95d9-271a52ac4a0a；对应 [REQ-RUST-007](#req-rust-007)。

1. `oasis7-ci check-graph --compare-feature-inventory` 在离线锁定模式下精确识别任何新增 feature 或内部依赖特性边；无受信 `policy_sha` 已登记 `pending` 授权时必须阻断失败，且候选分支自增 `pending`/`active` 不能自授权放行。
2. 新提取的领域子包默认保持 `100%` 零自定义 feature（`added: [], removed: []`），不因拆包引入新的特性组合分裂。
3. Native-only 第三方下界严格限定于 `cfg(not(target_arch = "wasm32"))`，重型依赖（`tokio`、`reqwest`、`rustls`、`wasmtime`、`libp2p`、`test-support`）严禁下沉至 L0/L1 共享下界；变更 `oasis7_proto` 依赖后独立工具锁文件须同步通过 `check-standalone-tool-lockfiles.sh`。

- 系统设计状态：已覆盖
- 系统设计依据：[Feature 事实与代际合同](rust-engineering-contracts.design.md#feature-inventory-policy)
- 实现状态：已验证
- 实现与验证依据：[`tools/oasis7-ci/tests/arch_feature_policy_contracts.rs`](../../../tools/oasis7-ci/tests/arch_feature_policy_contracts.rs)、[`scripts/check-standalone-tool-lockfiles.sh`](../../../scripts/check-standalone-tool-lockfiles.sh)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`（增量复核：`#11312` 刷新 35 条已关单 `Pre-admit` `feature_policy` 退出说明并预注册 `oasis7_runtime_host/viewer_live_integration`，`#11382` 激活该特性并清理 `oasis7_chain_runtime` 4 条退役测试特性转发边；原验收基线 `2026-12-22` / `487ccfa24f`）；环境：Hosted Linux CI（`rust_baseline` / `rust-architecture` `feature_policy` 与独立锁文件门禁）及本地 `oasis7-ci` `arch_feature_policy_contracts` 与 `check-standalone-tool-lockfiles.sh`；验收范围：离线 `--compare-feature-inventory` 零未授权 feature 扩张阻断、新拆包零自定义 feature、L0 第三方 feature 下界与 `wasm32` 目标隔离及独立工具锁文件同步闭环（见 `AC-RUST-007`）
- 剩余范围：无（后续 feature 代际演进与独立工具依赖更新按常规 `pending` 策略审批及锁文件门禁守护）

## 3. 设计覆盖与实现状态

| 要求 | 系统设计覆盖 | 实现基线 | 剩余范围与证据入口 |
| --- | --- | --- | --- |
| [REQ-RUST-001](#req-rust-001) | 已覆盖：[Workspace 合同](rust-engineering-contracts.design.md#workspace-policy)、迁移与验证 | 首版已落地：6 个成员显式继承 workspace package/依赖/lint | 逐批同义迁移、配置检查与 lint 继承；以实施 PR 的候选图和实际 CI 为证据 |
| [REQ-RUST-002](#req-rust-002) | 已覆盖：[边界规则](rust-engineering-contracts.design.md#architecture-rules)、方向矩阵、覆盖与诊断 | 已有声明、依赖图与编译检查；规则/profile 集合以[当前配置](../../../scripts/cargo-dev-architecture.json)为准 | 局部执行保留全部图核查，按可信输入选择编译；未登记平台不声称覆盖 |
| [REQ-RUST-003](#req-rust-003) | 已覆盖：[协议权威与首切片](rust-engineering-contracts.design.md#protocol-authority)、[真实 DTO 增量](rust-engineering-contracts.design.md#real-dto-increment)、生成与兼容生命周期 | 已落地：signed-read bootstrap TS/schema 生成、`ReadBootstrapError` Rust DTO 权威输入切换、只读完整集检查和真实 handler consumer（#5389 / #8448 / #8450） | API revision 1 / read schema revision 5；其他 profile 仍需按小切片独立登记 |
| [REQ-RUST-004](#req-rust-004) | 已覆盖：[模块内部与错误保真](rust-engineering-contracts.design.md#module-error-boundary)、[源级检查接线](rust-engineering-contracts.design.md#source-rule-enforcement) | 已落地：typed 分类、Node 行为回归与 `cargo-dev-architecture.py` `source_rules` 源级门禁及 CI 消费（#5389 / #8446） | 后续新增错误边界按同机制扩展，不把有意保留的文本边界当全仓清理目标 |
| [REQ-RUST-005](#req-rust-005) | 已覆盖：[编译拓扑与领域 crate 边界](rust-engineering-contracts.design.md#compile-topology-governance)，包括候选准入、无环拆包、facade 同计划退役与新成员登记 | 已完成 Round 1–6 全批次净室拆包/瘦身与 Wave P3 跨包会话测试解耦（含 `oasis7_runtime_paged_plan` `#10838`、`oasis7_chain_host_services` `#10883`、37 条冗余跨层生产边裁剪 `#10914`、`oasis7_world_incremental_runtime` `#10923`、`oasis7_world_state_effects` `#10939`、`oasis7_node_types` `#10940`、`oasis7_protected_bft_legacy` 退役 `#10929`、`oasis7_legacy_viewer_host` 退役 `#11089`、`#11085` `oasis7_runtime_paged_domain_steps`、`#11118` `oasis7_chain_live_services`、`#11165` `oasis7_world_state_owned_graph`、`#11193` `oasis7_world_incremental_domains`、`#11217` `oasis7_provider_decision`、`#11265` `oasis7_world_gameplay_projection`、`#11385` `oasis7_game_client_formal_verifier` 及 `#11151` `#11297`/`#11338`/`#11382` 彻底断开 `oasis7_chain_runtime -> oasis7_runtime_host` 生产导出与 19 个跨包测试边，基线 `14510170c815` 活跃成员 95 个） | 后续新增领域拆包与消费者切流继续按同契约及 `feature_policy` 预登记推进 |
| [REQ-RUST-006](#req-rust-006) | 已覆盖：[Workspace 五层依赖拓扑参考与净室治理](rust-engineering-contracts.design.md#workspace-layering-topology) | 已落地：`crates/oasis7` 伞包退役（`#7440`）、`oasis7_protected_bft_legacy` 退役（`#10929`）、`oasis7_legacy_viewer_host` 退役（`#11089`）、根目录零 `vendor-*` 归口（`#7374`）、95 个活跃成员 `L0–L3` 切片环 100% 映射（`L0=34, L1=21, L2=20, L3=20; unmapped=0`）及拆包双写免 override 放行（`#10949`） | 随每次新增拆包同 PR 同步登记 `cargo-dev-architecture.json` 与 `check-pr-boundaries.sh` |
| [REQ-RUST-007](#req-rust-007) | 已覆盖：[Workspace 编译 Feature 事实盘点与代际合同](rust-engineering-contracts.design.md#feature-inventory-policy)、[跨 Invocation 第三方 Feature 下界](rust-engineering-contracts.design.md#third-party-feature-unification-floor) | 已落地：`oasis7-ci check-graph --feature-inventory` / `feature_policy` 门禁与 L0 第三方下界对齐（`#8847`/`#8889`，7 大核心包单流水线仅编译 1 次） | 持续守护新拆包零隐式 feature 扩张与 43+ 独立工具锁文件同步 |

上表以[固定基线与源文件](rust-engineering-contracts.design.md#baseline-gap)为实现依据，只说明本专题覆盖范围。工程设计的“已覆盖”不表示实现、CI 或相关产品 AC 已完成；执行进度与验证结果保留在 PR、实际 CI 和评审记录。

## 4. 成功判定与实施原则

每个实施切片应能独立审阅和回滚，并准确列出受影响配置、消费者、验证与缺口。Workspace 归一、边界检查、协议生成可分别推进，不要求完成全仓重构后才能取得收益。

本专题的文档交付以要求、设计、索引和现行文档检查为范围。自动检查只有在实现、反例、作用域和 CI 接线完成后才按现行流程生效；设计采纳不自行改变 required/full 或合入条件。任何性能收益使用既有测量方法和固定配置证明，不设置没有基线的百分比目标。

## 5. 相邻权威与维护触发

- 通用开发、验证与交付：[开发流程规范](../workflow/source-of-truth.md)。
- 文件体量与结构切片：[Rust 1200 行治理](rust-1200-line-root-cause-governance-2026-03-29.prd.md)，本专题不替代其扫描合同。
- Workspace 成员、工具链、共享依赖或 lint 政策改变时，复核 REQ-RUST-001 的适用与等价证明。
- 架构 owner 改变边界、测试归属或支持组合时，同步复核规则及反例；不能仅为通过检查放宽原合同。
- 错误事实、诊断/持久字段或实际 retry/fallback 消费方改变时，复核 REQ-RUST-004 的作用域和兼容例外；不把有意保留的文本边界当全仓清理目标。
- 服务 profile、wire 编码、生成工具、导出根或跨语言消费者变化时，复核产物集合、兼容方向与验证计划。
- 新增、删除或拆分 workspace 成员，或试点实测收益与预期不符时，复核 REQ-RUST-005 的候选表、新成员登记与后续批次。
