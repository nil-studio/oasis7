# Rust 工程契约系统设计

- 状态：`active`；首批 Workspace 继承范围见下文，架构机制按切片实施，signed-read 首个开发期生成入口见[产物合同](#artifact-contract)。
- 主责：engineering 维护者；架构和 wire/profile 语义由原 crate、Runtime 与接口 owner 拥有。
- 专业需求：[Rust 工程契约需求](rust-engineering-contracts.prd.md)（`PRD-ENGINEERING-036`）。
- 实施验收：[验证手册](rust-engineering-contracts.manual.md)，新增工具就绪后按实际候选执行。
- 审读基线：[nil-studio/oasis7@2e21481a95614b42727abaddd1f2bc55008d791a](https://github.com/nil-studio/oasis7/tree/2e21481a95614b42727abaddd1f2bc55008d791a)，Rust `1.96.0`、resolver `2`。
- 通用开发与合入规则继续由[开发流程规范](../workflow/source-of-truth.md)主责；本文不启用新门禁。

## 1. 问题、目标与非目标

当前已有部分 workspace 共性配置、Cargo 边界检查和 signed-read bootstrap 产物生命周期。剩余增量包括未迁移成员、Cargo 图无法表达的模块内部错误决策边界，以及尚未进入真实 handler 的唯一 typed HTTP component。配置等价、结构约束、错误传播和协议兼容各有证明范围，不能由一次全 workspace 构建或一次 schema 生成共同代替。

目标是让维护者可追溯地回答：共享设置在哪里改、依赖为什么被禁止、协议文件从哪里生成，以及当前检查证明了哪些配置和行为。设计要求可渐进实施、可独立回滚，保留现有语义 owner。

本设计不升级工具链、依赖或 resolver，不机械拆 crate，不重新定义 Runtime 授权与持久化，不自动发布 SDK，不实现完整 Game API，也不要求采用 Codex 的全部目录、构建系统和 lint 策略。文件体量继续由[1200 行专题][r12]维护。

## 2. 上游约束与相关角色

engineering 维护者拥有共性配置与检查工具；crate owner 确认 feature/target 等价和依赖职责；Runtime、Game Client 与接口 owner 确认架构与 wire/profile 边界；评审者核对证据范围。消费者包括开发者、现有 CI、官方客户端和外部协议使用者。此分工沿用现有评审，不新增审批实体。

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-3dae99ae-2b00-4ba4-b5fd-4311965733cf；[AC-RUST-001](rust-engineering-contracts.prd.md#ac-rust-001) | 共性有唯一来源，迁移保持实际 package/feature/target 语义；产品适用性：N/A；reason=开发配置治理；scope=本次迁移涉及的第一方成员 | [Workspace 合同][r16] | engineering 与成员 crate owner；固定工具链 | 独立 workspace、依赖升级与性能承诺 |
| Trace refs: O7-REQ-3dae99ae-2b00-4ba4-b5fd-4311965733cf；[AC-RUST-001](rust-engineering-contracts.prd.md#ac-rust-001) | 本地/CI 共用已采纳 lint 定义，新增强规则独立说明；产品适用性：N/A；reason=诊断配置治理；scope=已迁移成员与最小局部例外 | [Lint 继承][r17] | engineering 与成员 crate owner | 不要求全仓立即新增 lint，不把命令强度当规则相同 |
| Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；[AC-RUST-002](rust-engineering-contracts.prd.md#ac-rust-002) | 按 package identity、kind、target/features 计算声明与激活闭包；产品适用性：N/A；reason=新增结构检查机制；scope=依赖图解析 | [架构规则][r18] | Cargo 固定工具链与实际支持矩阵 | 不代替权限和运行行为验证 |
| Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；[AC-RUST-002](rust-engineering-contracts.prd.md#ac-rust-002) | 保留原方向、服务组合与合法测试范围；产品适用性：N/A；reason=结构规则表达；scope=首批边界矩阵 | [方向矩阵][r19] | 各模块专业设计与 crate owner | 不按包名统一禁止所有 client/server/dev 关系 |
| Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；[AC-RUST-002](rust-engineering-contracts.prd.md#ac-rust-002) | 检查不完整与违规区分，诊断可复现；产品适用性：N/A；reason=检查覆盖与结果合同；scope=选定规则和必需组合 | [检查合同][r20] | engineering；既有 CI scope/required 选择 | 文档采纳不启用新门禁 |
| Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164；[AC-RUST-004](rust-engineering-contracts.prd.md#ac-rust-004) | 模块内部的 typed 错误事实到实际决策不受诊断措辞支配；产品适用性：N/A；reason=保护已有实现；scope=Node 网络错误分类及其兼容入口 | [模块内部与错误保真][r21] | Node/Net owner 与 engineering；已有 typed failure 回归 | 不重做已完成迁移，不拥有 Node capability 或玩家展示重构，不证明线上恢复 |
| Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164；[AC-RUST-004](rust-engineering-contracts.prd.md#ac-rust-004) | 精确作用域、语法能力、诊断级别与实际执行一致；产品适用性：N/A；reason=开发期检查治理；scope=登记源级规则及接线 | [源级检查接线][r22] | engineering 与既有 CI scope/required owner | 文档不启用新门禁，不宣称全程序类型/数据流分析 |
| Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9；[AC-RUST-005](rust-engineering-contracts.prd.md#ac-rust-005) | 按真实领域、无环依赖与真实消费者调整编译单元边界，并实测净收益；产品适用性：N/A；reason=工程编译拓扑治理；scope=已登记候选与试点 | [编译拓扑与领域 crate 边界][r23] | 各 crate owner；#8242 遥测；#8397 CI 选测 | 不重做 CI planner/feature 治理，不切分原子合同，不承诺分钟级 SLA |
| Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9；[AC-RUST-005](rust-engineering-contracts.prd.md#ac-rust-005) | 跨 Cargo invocation 保持 L0 零膨胀第三方与 host build-dep 下界对齐、native/`wasm32` 隔离及锁文件同步，防止核心 crate 重复编译回退；产品适用性：N/A；reason=工程编译指纹治理；scope=root `[workspace.dependencies]`、L0 底座与独立锁文件 | [跨 Invocation 第三方 Feature 下界][r24] | engineering 与 L0 crate owner；#8242/#8828 遥测 | 不下沉 `tokio`/`reqwest`/`rustls`/`wasmtime`/`libp2p`/`test-support`，不改变 `required-full-fast-*` 单包缓存契约 |
| Trace refs: O7-REQ-eaf51cf7-40fa-4d38-b771-5653c499ac59；[AC-RUST-006](rust-engineering-contracts.prd.md#ac-rust-006) | 维护 `L0–L4` 五层单向依赖净室拓扑、`vendor/` 统一归口、伞包退役禁令与全成员 `L0–L3` 切片环完整映射；产品适用性：N/A；reason=工作区宏观分层拓扑与净室边界治理；scope=全体第一方 workspace 成员、`vendor/` 与架构/切片门禁登记 | [Workspace 五层依赖拓扑][r42] | engineering、各层 crate owner 与切片门禁维护者 | 不以宏观层号替代同层细粒度 `cargo-dev-architecture.json` 禁止边 |
| Trace refs: O7-REQ-8a496546-e2ce-49b0-95d9-271a52ac4a0a；[AC-RUST-007](rust-engineering-contracts.prd.md#ac-rust-007) | 冻结 workspace Cargo feature 事实清单与 `pending -> active` 代际授权，保持拆包零隐式特性扩张及 L0 第三方下界稳定；产品适用性：N/A；reason=Cargo feature 演化与跨 invocation 编译缓存指纹保护；scope=全体成员 `Cargo.toml`、`oasis7-ci` `feature_policy` 与独立锁文件 | [Feature 事实与代际合同][r43] | engineering、`repository_health_engineer` 与各 crate owner | 不把 `cargo metadata` 声明清单等同于运行时全 feature 行为测试 |
| [Runtime 状态与投影边界][r1] | 下层状态/投影不回拉上层执行，保留 Game Client 验证核心复用；产品适用性：N/A；reason=继承专业编译边界；scope=State/Projection/Runtime 结构 | [方向矩阵][r19] | Runtime、State、Projection owner | 不改变 patch、准入、恢复资格或 codec 所有权 |
| [宿主与轻量入口][r6] | 轻量生产与真实宿主/测试职责分别表达；产品适用性：N/A；reason=继承宿主编译边界；scope=Launcher、协议工具与组合入口 | [方向矩阵][r19] | Launcher、Protocol Tools 与宿主 owner | 不清除实际执行本地世界的合法依赖 |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[共享客户端要求][r25] | Game Client/Harness 不反向拥有主应用或世界实现 | [方向矩阵][r19] | Game Client/Harness/Service owner；DES-AGC-001 | 结构检查不证明完整内外执行方行为等价 |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[共享客户端要求][r25] | 公共 wire 保持唯一声明，生成物消费原合同 | [协议权威][r26] | Agent/Client API、Proto 与接口 owner；DES-AGC-002 | 不从 public DTO 推导端点上线或执行权 |
| Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；[AC-RUST-003](rust-engineering-contracts.prd.md#ac-rust-003) | 生成确定、check 只读、完整集合与冲突恢复明确；产品适用性：N/A；reason=开发期产物治理；scope=已登记 profile | [产物合同][r27] | 生成工具/profile owner 与真实消费者 | 未登记 profile、自动发布与运行期生成 |
| Trace refs: O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b；[游戏 API 要求][r28] | 对已实施 bootstrap 提供同版本、编码准确的可发现派生合同 | [协议权威][r26] | Game API owner；现有 OpenAPI/parser/handler | 仅承接合同一致性子义务，不证明完整行动闭环 |
| Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；[AC-RUST-003](rust-engineering-contracts.prd.md#ac-rust-003) | 生成不改变整数、字段、canonical JSON/CBOR 或签名语义；产品适用性：N/A；reason=协议产物兼容管理；scope=实际触及的 wire/profile | [Wire 保持][r29] | 原 wire/codec owner 与新旧消费者 | 未实现 lossless codec 不发布 JS 签名能力 |
| Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；[AC-RUST-003](rust-engineering-contracts.prd.md#ac-rust-003) | 迁移生成来源前先使唯一 DTO 参与真实 handler；产品适用性：N/A；reason=单一来源与消费者一致性治理；scope=bootstrap ReadError component | [真实 DTO 增量][r30] | Agent API、Viewer Runtime 与 protocol generator owner | 不同时迁移所有 envelope、动态世界 schema 或签名 codec |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[安全调用要求][r31] | 生成/消费不得授予权限、改变原请求或安全恢复 | [运行约束][r32] | 原 parser、signer、World Service 与 Runtime | schema/TS 不证明认证、幂等或真实恢复完成 |

<a id="baseline-gap"></a>
## 3. 当前状态、目标状态与差距

下表随当前源码维护首版能力；顶部审读基线仅是历史设计来源。运行结果在实际 PR/CI 记录。

| 对象 | 当前实现与依据 | 目标状态 | 差距 |
| --- | --- | --- | --- |
| Workspace | [根 manifest](../../../Cargo.toml) 集中共性依赖、`workspace.package` / `workspace.lints`，当前活跃 100 个 workspace 成员（`crates/*` 96 个 + `tools/*` 4 个，基线 `f42462a5a4`，含 `oasis7_formal_bft`、`oasis7_distfs_replicated`、`oasis7_bft_protocol`、`oasis7_formal_execution`、`oasis7_runtime_world_host`（`#10591`）、`oasis7_node_network`（`#10594`）、`oasis7_game_client_identity`（`#11495`）、`oasis7_game_client_sdk`（`#11524`）等净室子包；`oasis7` 兼容伞包已于 `#7440` / `#6152` 从 `workspace.members` 退役）；[工具链](../../../rust-toolchain.toml) 固定为 `1.96.0` | 可继承的共性与显式成员差异 | 其余成员按需迁移；每批仍须等价检查，不修改 resolver/profiles/patch |
| Lint | [ci-tests.sh][r15] 使用 `-D warnings`、`-D clippy::correctness`、`-D clippy::suspicious` | 相同规则定义可在本地消费，CI 强度继续明确 | 首批继承保持 correctness=deny、suspicious=warn 的本地级别；CI 继续升级，普通 clippy 不等于所有 CI 组合 |
| 架构 | [Runtime][r5] 与 [Agent/SDK][r2] 已有边界；[Cargo 检查器][r14]按[当前配置](../../../scripts/cargo-dev-architecture.json)核对声明/闭包及编译（含 `oasis7` 伞包退役禁止边）；[Launcher 检查][r10]保留原范围 | 有作用域的规则、声明与解析闭包检查 | 规则/profile 集合以配置为准，包含后续 custody 边界与已锁定的 `oasis7` 禁止边；现有 Cargo 图不能表达同一 crate 内的错误决策依赖，不证明未登记组合 |
| 错误事实 | [FormalReadError](../../../crates/oasis7_world_service/src/formal_read_error.rs)已有拒绝/未就绪/历史缺失/内部/完整性分类；[Node 分类][r8]已有 typed facts，[legacy adapter][r11]保留旧文本解释；首条源级规则 `node-network-policy-facts` 已接入[架构检查器][r14] | 保护已完成的类别传播，源级约束只补可定位的内部缺口 | 已有[typed failure 回归](../../../crates/oasis7_node/src/network_bridge_typed_failure_tests.rs)与 `node-network-policy-facts` 正反例回归；不将文本兼容字段列为待删除债务 |
| HTTP bootstrap | [OpenAPI][r7] 保留人工维护的路由/认证/limits 与其余 schema（API revision 1、read schema revision 5、五条 GET）；`ReadError` 已收敛为真实 handler 使用的唯一 [`ReadBootstrapError`][r13] DTO 并经可选 `schema` 导出至 `protocol_codegen/rust_components/ReadError.schema.json`；[handler](../../../crates/oasis7_runtime_host/src/game_read_api.rs) 按实际能力收窄 | 首版已从此 profile 与受管 Rust component 生成 TS/JSON Schema，真实 handler fixtures 与 TS consumer 校验 profile | `ReadInfo`、`ReadProjection` 与动态 `data` 仍由 `json!` 与人工 OpenAPI 维护，按需再评估迁移 |
| Rust wire 与测试 | [game.rs][r13]、[World Service wire](../../../crates/oasis7_client_api/src/world_service_wire.rs)、[Viewer](../../../crates/oasis7_proto/src/viewer.rs) 分别拥有合同；已有编码/签名测试 | 明确登记根类型和消费者，未来按需生成共享 components | 现有 DTO 不自动代表 HTTP 能力；仅 signed-read bootstrap 已有生成闭环，其他 profile 未登记 |

## 4. 边界与结构

<a id="workspace-policy"></a>
### 4.1 Workspace 共性与成员自治

Trace refs: O7-REQ-3dae99ae-2b00-4ba4-b5fd-4311965733cf；承接 [REQ-RUST-001](rust-engineering-contracts.prd.md#req-rust-001)。

以 Cargo 解析的 `workspace_members` 为成员边界，不用目录扫描结果代替；被排除的独立 workspace 自行承接规则。根 manifest 只集中确实共享的 `edition`、license、repository 等字段。`version`、`publish`、MSRV、description、lib/bin target、crate-type 与发布文件选择按实际发布语义保留；版本字符串相同不意味着同步发版。继承 `readme`、`license-file` 时核对路径解释。

共享第三方依赖和适合集中维护的第一方 path/version 依赖放在 `workspace.dependencies`，成员显式 `workspace = true`。不能为了统一拼写抹去 `package` 别名、git rev、source 或有意保留的多版本。`optional` 仍由成员声明，normal/dev/build 和 `target.<cfg>` 归属保持原样；根的共享声明不会自动为未引用成员增加依赖。

feature 是叠加关系。共享基线只含所有相关消费者确实共同需要的能力，不取各成员需求并集。对默认 feature 需求不同的消费者，优先采用共享 `default-features = false` 并让原本需要默认能力的成员显式选择；不能依赖仓库固定工具链尚不支持的“根开启、成员关闭”覆盖行为。无法证明同义时保留该成员的显式声明，不通过升级 Rust 或启用额外 feature 消除差异。[Cargo 继承规则](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-dependencies-table)是工具语义来源，实施以仓库固定版本复核。

等价比较对象为：`consumer package × dependency kind × host/target × feature selection → resolved package/source/version + enabled features`。例如 [Model Provider](../../../crates/oasis7_model_provider/Cargo.toml) 的 reqwest 关闭 defaults、[Net](../../../crates/oasis7_net/Cargo.toml) 的 optional 网络栈及 [WASM SDK](../../../crates/oasis7_wasm_sdk/Cargo.toml) 的可选 `wire` 都必须保留。`Cargo.lock` 不变不能单独证明以上等价。

配置表示也是现有工具的输入。迁移须核对直接读取 manifest 的安全检查、CI 规划、构建和打包消费者；例如 [libp2p 来源检查](../../../scripts/tests/libp2p-security-source.test.py) 当前读取成员的 git/rev。触及这些输入时同步支持显式与继承配置，保留来源锁定、optional/平台条件及原失败断言；不能以 Cargo 图等价为由删除或弱化检查。manifest 变化继续触发现有共享控制覆盖，并可能使相关构建缓存失效，不能将配置去重视为免测或加速证明。

<a id="lint-policy"></a>

首批显式继承成员为 `oasis7_agent_api`、`oasis7_client_api`、`oasis7_proto`、`oasis7_wasm_sdk`、`oasis7_game_client`、`oasis7_model_provider`：

- 只继承原有的 `edition=2024`、`license=MIT`；不集中 version/MSRV/publish，也不补原先缺失的发布属性。Model Provider description、Client API/Proto lib path 和 SDK crate-type 保持成员所有。
- 共享 CBOR 依赖使用 Kanidm 维护的 `serde_cbor_2`，通过 `serde_cbor` Cargo alias 保留既有调用 API；黄金字节约束签名载荷、canonical map、持久化数据及浮点/整数边界，迁移不得隐式改变 wire 或存储格式。
- 本批已有的 `hex`、`serde`（含原有 derive）、`serde_json`、`serde_cbor` 继承根版本；SDK 仍在成员声明 optional，`wire` 才激活三个 serde 依赖。Agent API/Client API 的 `sha2=0.11` 继承，Game Client 的 `sha2=0.10` 保留显式多版本。
- `reqwest=0.13.4` 仅共享版本和 `default-features=false`；Game Client 与 Model Provider 分别显式保留 blocking/json/rustls，不把 features 提升到根。其他依赖、kind、target cfg、alias 与 features 不动。
- SDK manifest 同时属于 37 个正式内置模块的本地源码闭包；[构建身份合同](../../p2p/consensus/builtin-wasm-identity-consensus.design.md)按原始 manifest 字节取摘要。共享 hasher 同时纳入各本地包由 Cargo 定位的 owning workspace manifest，避免声明移到虚拟根后漏检根继承配置变化；只覆盖这些 manifest，去重并使用相对路径标签，不增加依赖或扫描整个仓库。配置等价不表示 source identity 不变：通过现有 canonical sync 重建并刷新 m1/m4/m5 identity，核对 WASM 字节摘要与 recipe 的 build_manifest_hash 保持，不放宽 source/receipt 检查，也不发布或改写世界状态。
- `workspace.lints.clippy` 显式承接已采纳组的默认本地级别：correctness 为 deny、suspicious 为 warn；CI 的 `-D warnings -D clippy::correctness -D clippy::suspicious` 保留升级差异。不增加 pedantic/unsafe/unwrap 等规则，也不新增局部例外。

共性 lint 使用 `workspace.lints`，成员通过 `[lints] workspace = true` 加入；独立 workspace 不跨根隐式继承。先承接已经采纳的规则，本地与 CI 共享定义，CI 继续按现有命令升级 warnings。新增禁止 API、锁跨 await 等规则须说明具体风险、生产/测试/平台适用性；不顺带全仓禁止 `unwrap`、`expect` 或 `unsafe`。局部例外采用最小范围和技术理由，不能以关闭继承或 blanket allow 绕过共同规则，也不要求为每个例外另建任务。

<a id="architecture-rules"></a>
### 4.2 架构规则的唯一依据与计算

Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；承接 [REQ-RUST-002][r33]。

机器规则是现行专业合同的可执行投影，必须带上游路径和 anchor；专业 owner 仍拥有依赖与能力语义。crate 名称、目录层级和图上位置都不能独立推导禁止关系。公共 facade 只重导出唯一声明，优先用模块可见性、typed port 和最小公开 API 表达能力，检查器补充结构回归保护，不证明授权成立。

检查分两层：全成员 manifest 声明检查识别明确禁止的直接依赖，包括 optional 与平台限定边；真实支持组合的解析闭包检查识别间接引入。实际 package ID/source 用于归一 alias 和 workspace 继承。每条边保留 normal/build/dev、声明 cfg、optional/default/显式 features；build/proc-macro 按 host 语义检查，不能混同 target 运行时代码。

生产 root 的 normal/build 闭包不混入自身或其他 workspace 成员的 dev 图；测试闭包仅加入被选测试根及其所需测试能力，并保留生产与测试的归属。Cargo metadata 的 workspace feature 合并结果不能直接当每个 root 的发行图：实现需以固定工具链、显式选择的 root/target/features 和 `cargo tree` 等实际解析结果验证，声明视图和激活视图分别报告。[Cargo tree](https://doc.rust-lang.org/cargo/commands/cargo-tree.html) 单独的 `-e features` 会包含 dev；显式选择 kind 的图仍需与真实目标构建核对，不宣称等同所有编译单元。

<a id="boundary-matrix"></a>
### 4.3 首批方向矩阵

箭头表示左侧 package 依赖右侧 package；下表省略共同前缀 `oasis7_`。允许关系只列易误判的关键边，不是完整第三方白名单。禁止项同时检查适用的直接声明和传递闭包；原合同更强的能力限制仍由原 owner 验证。

| 受检查根 | 允许的关键关系 | 禁止范围 | 适用与原合同 |
| --- | --- | --- | --- |
| `game_client`、`agent_harness` | API/Proto/纯协议；Game Client → Client Storage；Harness native → Game Client | normal/build 不进入主 `oasis7`、Runtime、State、Projection、Service、Simulator、Viewer 实现 | [DES-AGC-001][r2]；Game Client 协议/cache 单测也不通过 backend dev 依赖回拉，真实 World 集成留 Service |
| `world_state` | API、Proto、WASM ABI、CAS/Formal Protocol 及已有平台依赖 | Runtime、Service、Game Client、Simulator、Viewer、Chain host、WASM 执行器；`world_incremental` 抽出后 normal/build/dev 亦不得依赖 `oasis7_world_incremental` 或 `oasis7_distfs`；不得经 Projection 绕回上层 | [状态边界][r1]与[编译拓扑边界][r3]（#8416）；下层 codec 测试不靠上层执行实现，并不禁止必要文件系统能力 |
| `world_incremental` | World State（单向）、API、Proto、WASM ABI、CAS/Formal Protocol；native `dev → oasis7_distfs`（增量页存储测试夹具）与 `dev → oasis7_formal_fixture_support`；native optional `oasis7_formal_fixture_support` 仅随本地 `test-support` 激活 | normal/build/dev 不进入 Runtime、Runtime Host、Service、Projection、Game Client、Simulator、Viewer/Chain 宿主、WASM 执行器或已退役伞包 `oasis7`；normal/build 不进入 `oasis7_distfs` | [状态边界][r1]与[编译拓扑边界][r3]（#8416 / #8559）；承载 IWS 增量字段/页树家族与 owner closure 验证，隔离轻量 `world_state` 消费者 |
| `world_projection` | World State、API/Formal Protocol、**Game Client 验证核心** | normal/build 不进入 Runtime、Service、Simulator、主 `oasis7`、Viewer/Chain 宿主；normal/build/dev 亦不得依赖 `oasis7_world_incremental` | [投影边界][r1]；活 World 授权构造归 Service，不禁止已允许的 Game Client/HTTP 闭包 |
| `runtime` | World State、World Incremental、API/Proto、CAS/Formal Protocol、WASM Executor/Router/Store/Materializer | normal/build 不反向进入 Simulator、Service、Projection、Game Client、主 `oasis7`、Viewer、Node、DistFS、Chain host | [实现边界][r5]与[宿主边界][r6]；World State / World Incremental `test-support` dev 边合法，Wasmtime 生产组合单列 |
| `viewer_codec`、薄 `viewer_runtime` | Client API/Proto 与纯 Game Client 消费 | normal/build/dev 声明及闭包不得包含 Runtime、Runtime Host、State、World Incremental、Projection、Service、Simulator、Chain、Node、DistFS、Consensus、Wasmtime/libp2p；可选依赖和 workspace feature 统一也不能回拉 | [三层职责](../../world-runtime/design.md#des-runtime-layered-topology-v2)，Trace refs: O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1；原 native archive codec 与完整 server wire 类型由 Chain Runtime 拥有，旧 compact 编码及新旧真实往返在该 R2 owner 测试；编译隔离不代签薄会话或发行包 Continue |
| `launcher_backend` | Launcher Config/UI、协议、Observability、Hosted Access、Harness、Game Client、Model Provider | normal/build 闭包不包含 Runtime 或 Simulator，包括经主 `oasis7` 中转 | [Launcher 后端边界][r6]；不能把模型配置与进程编排误当世界执行 |
| `client_launcher` | Launcher Config、Client API、UI 与各 target 界面/HTTP 栈 | 继承现有检查的 `libp2p`、`ring@0.16.20`、`rustls-webpki@0.101.7`、`hickory-proto@0.24.4` | [现有脚本][r10]只证明实际执行的 host/无默认 features 范围；不扩大为禁止所有版本，也不伪称已经分离 dev 图 |
| `protocol_tools` | Client API、Proto、签名/HTTP；**dev → oasis7_runtime(default-features=false,test_tier_required) 与 oasis7_world_service(default-features=false,features=[])** | normal/build 不包含 Runtime/Wasmtime | [协议工具边界][r6]；dev 只承载真实 Runtime 签名互操作，不放行生产 |
| `provider_local_bridge` | Agent API、Client API、**Simulator 动作/事件 DTO**、Observability、WASM ABI | 不依赖主 `oasis7` 宿主，不转发 Wasmtime/libp2p/Viewer 宿主 features | [Provider 边界][r2]；default features 为空，不套用到实际执行 World 的 `provider_tools` |
| `runtime_host` 的认证会话 | Runtime World Host、Simulator、World Service/Projection/State、Runtime、Game Client、Agent Harness、Hosted Access、DistFS Incremental、Formal Protocol、Client/Agent API、Proto、WASM ABI | normal/build/dev 声明及闭包均不得包含 Chain Runtime、Node Ops、Chain Host Services 或退役伞包 | [编译拓扑边界][r3]（#10572） |
| `bft_protocol` | 零第一方内部依赖（仅纯协议与签名第三方库） | normal/build/dev 不得依赖 `oasis7_proto` 或任何其他第一方 crate；`proto` 的 normal/build 亦不得反向依赖 `bft_protocol`（仅保留 cbor oracle 的 dev 边） | [编译拓扑边界][r3]（#8416 / #8430）；隔离 BFT 协议变更对轻量 Proto 消费者的重编传播 |
| `protected_bft` | Agent API、Formal Protocol、CAS、Consensus、BFT Protocol、Proto 及非 `wasm32` `postgres`、可选 `cryptoki`（`protected-bft-luna-key`） | normal/build/dev 均不得依赖 `oasis7_distfs`、`oasis7_world_state`、`oasis7_world_incremental`、`oasis7_private_fs`、`oasis7_node` 或任何上层 crate；`distfs` 的 normal/build/dev 亦不得依赖 `protected_bft` | [编译拓扑边界][r3]（#8416 / #8519）；解耦受保护 BFT 后端与 DistFS 增量/受控权威实现 |

Service → Runtime/Projection/Game Client/Client Storage 是合法组合；原主 `oasis7` 宿主与兼容 facade 职责已归位至 `oasis7_runtime_host` 与 `oasis7_world_service`，伞包已于 `#7440` 从 `workspace.members` 退役。`client_cli` 中执行本地世界或解析权威 Simulator 配置的入口保留显式世界依赖；其**生产默认**不含 Wasmtime/libp2p 的要求不能被扩大为整个 package 禁止 Runtime/Simulator。以上是职责允许关系，不是待清理债务。

测试闭包的 kind 由各专业 owner 明确：Game Client、State、Client Launcher、Protocol Tools 包含 dev（后者仅精确互操作首边允许）；Harness、Projection（对 `oasis7_world_incremental` 的隔离另含 dev）、Runtime、Launcher Backend、Provider Local Bridge 的其余禁令限 normal/build。所有测试 profile 的构建及编译影响选择仍包含实际 dev 输入。

规则配置中的例外必须精确到 root、边/kind、target/features、用途和依据；稳定允许关系与临时迁移例外分别表达。临时例外另写复核/移除触发条件，同一 PR 按现有评审处理，不能使用 `allow_all_dev` 或通配全部路径豁免。原专业合同变化时同步改规则与正反例，不能仅为清除报错放松合同。

<a id="workspace-layering-topology"></a>
#### 4.3.1 Workspace 五层依赖拓扑参考与净室治理（Current，Refs #6025 / #6152）

Trace refs: O7-REQ-eaf51cf7-40fa-4d38-b771-5653c499ac59；承接 [REQ-RUST-006](rust-engineering-contracts.prd.md#req-rust-006)。

为给全仓 100 个活跃 workspace 成员（基线 `f42462a5a4`，具体成员集合以根 `Cargo.toml` 为准；`crates/oasis7` 历史兼容伞包已于 `#7440` 从 `workspace.members` 退役）提供清晰的宏观依赖视图与长期净室规则，本节记录 `L0–L4` Cargo 五层单向依赖拓扑（`L4 -> L3 -> L2 -> L1 -> L0`，注意区别于 `scripts/check-pr-boundaries.sh` 使用的 `L0–L3` PR 切片四环）。该表用于架构导航与增量收敛，**不替代**上文 `§4.2`–`§4.3` 的 `package × kind × target/features` 方向矩阵与 `scripts/cargo-dev-architecture.json` 可执行规则；同层内部的禁止关系（如 `oasis7_runtime` 不得依赖 `oasis7_simulator`、`oasis7_world_projection`、`oasis7_node`、`oasis7_distfs`，以及 `oasis7_game_client` 不得依赖 `oasis7_world_state`/`oasis7_runtime`）继续由方向矩阵与原专业合同裁定。

```mermaid
flowchart TB
    %% 实线箭头表示主要 Cargo normal/build 依赖方向，虚线表示兼容重导出；
    %% 同层及细粒度禁止关系继续以 §4.3 方向矩阵与 scripts/cargo-dev-architecture.json 为准。
    subgraph L4["L4 · Surface Apps, Viewers, Launchers & Tooling"]
        L4_VIEW["oasis7_viewer_runtime / oasis7_viewer_codec"]
        L4_LNCH["oasis7_launcher_backend"]
        L4_CLI["oasis7_client_cli / oasis7_client_dev_test_tools / oasis7_ops_tools / oasis7_protocol_tools / oasis7_provider_tools"]
        L4_TOOL["tools/scenario_test_runner / wasm_build_suite / wasm_module_observe"]
    end

    subgraph L3["L3 · Service Facades, Runtime Host, Bridges, Workers & Agent Harness"]
        L3_SVC["oasis7_world_service / oasis7_chain_runtime"]
        L3_HOST["oasis7_runtime_host"]
        L3_HARN["oasis7_agent_harness"]
        L3_PROV["oasis7_provider_local_bridge"]
        L3_MOD["oasis7_model_provider"]
        L3_WORK["oasis7_dev_test_worker"]
    end

    subgraph L2["L2 · Authoritative State, Execution, Simulation & P2P Node"]
        L2_RT["oasis7_runtime"]
        L2_STATE["oasis7_world_incremental -> oasis7_world_state"]
        L2_PROJ["oasis7_world_projection"]
        L2_SIM["oasis7_simulator"]
        L2_P2P["oasis7_node -> oasis7_net -> oasis7_distfs"]
    end

    subgraph L1["L1 · Substrate, Storage, Crypto, WASM & Client Core"]
        L1_STORE["oasis7_cas / oasis7_context / oasis7_local_signer / oasis7_client_storage / oasis7_custody_core"]
        L1_WASM["oasis7_wasm_executor / oasis7_wasm_router / oasis7_wasm_store / oasis7_wasm_materializer"]
        L1_CONS["oasis7_consensus"]
        L1_CLI["oasis7_game_client / oasis7_browser_game_client"]
    end

    subgraph L0["L0 · Domain Primitives, Wire Contracts & Leaf Utilities"]
        L0_API["oasis7_agent_api / oasis7_client_api / oasis7_task_read_api / oasis7_client_gateway / oasis7_formal_protocol"]
        L0_PURE["零 I/O 协议与原语: oasis7_proto / oasis7_bft_protocol / oasis7_wasm_abi / oasis7_wasm_sdk / secure_envelope / signer_protocol / ..."]
        L0_LEAF["无内部依赖的带能力叶子库: oasis7_wasm_build / oasis7_private_fs / oasis7_hosted_access / pixel_world_bridge / ..."]
        L0_DOM["oasis7_domain_types (严格零 I/O 纯值子集)"]
    end

    L4_VIEW --> L3_SVC
    L4_VIEW --> L3_HOST
    L4_LNCH --> L3_HARN
    L4_LNCH --> L3_MOD
    L4_LNCH --> L1_CLI
    L4_CLI --> L3_SVC
    L4_CLI --> L3_HOST
    L4_TOOL --> L2_SIM

    L3_HOST --> L3_SVC
    L3_HOST --> L2_RT
    L3_HOST --> L2_SIM
    L3_HOST --> L3_HARN
    L3_SVC --> L2_RT
    L3_SVC --> L2_PROJ
    L3_SVC --> L2_P2P
    L3_SVC --> L1_CLI
    L3_HARN --> L1_CLI
    L3_PROV --> L2_SIM
    L3_MOD --> L0_API
    L3_WORK --> L1_STORE

    L2_RT --> L2_STATE
    L2_RT --> L1_WASM
    L2_RT --> L1_CONS
    L2_RT --> L1_STORE
    L2_PROJ --> L2_STATE
    L2_PROJ --> L1_CLI
    L2_STATE --> L1_STORE
    L2_P2P --> L2_STATE
    L2_P2P --> L1_CONS
    L2_P2P --> L1_STORE
    L2_SIM --> L0_API

    L1_STORE --> L0_API
    L1_WASM --> L0_PURE
    L1_CONS --> L0_API
    L1_CLI --> L0_API
    L0_API --> L0_PURE
    L0_API -. "pub use 兼容重导出" .-> L0_DOM
```

| 架构层级 | 层级定位 | 归属 Crate / Tool 清单 | 依赖边界与 I/O 能力说明 |
| --- | --- | --- | --- |
| **L0** | **Domain Primitives, Pure Wire Contracts & Leaf Utilities（领域原语、纯协议合同与无内部依赖底层库）** | **纯零 I/O 原语与协议合同**：`oasis7_domain_types`（严格零 I/O 纯值子集）、`oasis7_proto`、`oasis7_wasm_abi`、`oasis7_wasm_sdk`、`oasis7_secure_envelope`、`oasis7_signer_protocol`、`oasis7_agent_api`、`oasis7_client_api`、`oasis7_task_read_api`、`oasis7_client_gateway`、`oasis7_formal_incremental`、`oasis7_formal_execution`、`oasis7_formal_protocol`、`oasis7_formal_bft`、`oasis7_net_core`、`oasis7_transport_storage`；<br>**无内部 workspace 依赖的带能力/测试原语叶子库**：`oasis7_observability`、`oasis7_executable_image`、`oasis7_hosted_access`（文件系统 replay ledger）、`oasis7_test_support`（纯 `std` 零依赖测试原语）、`pixel_world_bridge`（Canvas DOM / Bevy 窗口与渲染循环）、`oasis7_wasm_build`（文件系统/构建进程） | 拓扑上均不依赖任何 `L1`–`L4` 成员，但**拓扑层号与 I/O 能力分开约束**：严格零 I/O 纯度仅要求于 `oasis7_domain_types` 与真正的纯协议子集；带文件系统、进程、HTTP 或 DOM/渲染能力的叶子库保留在 L0 拓扑位，不得被 `oasis7_domain_types` 或纯协议包反向引入。#6185 已将首批共享纯值与算法（`world_resource`、`world_entity`、`world_geometry`、`formal_projection`）放入 `oasis7_domain_types`；`oasis7_agent_api` / `oasis7_client_api` 保留 `pub use` 兼容路径，API 专属合同不随这一批纯值迁移。 |
| **L1** | **Substrate, Storage, Crypto, WASM & Client Core（底座、存储、加密、沙箱与客户端验证核层）** | `oasis7_cas`、`oasis7_distfs_feedback`、`oasis7_distfs_formal_storage`、`oasis7_distfs_incremental`、`oasis7_distfs_replicated`、`oasis7_context`、`oasis7_local_signer`、`oasis7_client_storage`、`oasis7_custody_core`、`oasis7_wasm_store`、`oasis7_wasm_orchestrator`、`oasis7_wasm_rule_sdk`、`oasis7_wasm_executor`、`oasis7_wasm_router`、`oasis7_wasm_materializer`、`oasis7_consensus`、`oasis7_consensus_membership`、`oasis7_consensus_tendermint`、`oasis7_protected_bft`、`oasis7_game_client_identity`、`oasis7_game_client_sdk`、`oasis7_game_client_dev_test`、`oasis7_game_client_formal_verifier`、`oasis7_game_client_formal`、`oasis7_game_client`、`oasis7_browser_game_client`、`oasis7_world_service_orthogonal_blob`、`oasis7_world_state_control`、`oasis7_world_state_effects`、`oasis7_world_state_owned_graph`、`oasis7_world_state_publications`、`oasis7_world_state_records`、`oasis7_world_state_rules`、`oasis7_world_incremental_core`、`oasis7_world_incremental_domains`、`oasis7_world_incremental_runtime` | 仅可依赖 `L0` 及同层合法底座组件；提供内容寻址、签名/密钥封装、WASM 沙箱与工件拉取、共识内核及独立客户端读模型/验证核心，不反向依赖 `L2` 世界状态或执行引擎。 |
| **L2** | **Authoritative State, Execution, Simulation & P2P Node（权威状态、执行、仿真与节点层）** | `oasis7_world_state`、`oasis7_world_incremental`、`oasis7_world_gameplay_projection`、`oasis7_world_projection`、`oasis7_runtime_kernel`、`oasis7_runtime_paged_plan`、`oasis7_runtime_paged_domain_steps`、`oasis7_runtime`、`oasis7_simulator`、`oasis7_distfs`、`oasis7_net`、`oasis7_node`、`oasis7_node_network`、`oasis7_node_replication`、`oasis7_node_types` | 仅可依赖 `L0`–`L1` 及同层允许边（例如 `world_projection -> world_state`、`world_incremental -> world_state`、`runtime -> world_incremental -> world_state`、`node -> net -> distfs -> world_incremental`）；同层禁止边沿用 `§4.3` 方向矩阵与 [Runtime 实现边界][r5]。 |
| **L3** | **Service Facades, Runtime Host, Bridges, Workers & Agent Harness（服务门面、运行时宿主、桥接、工作节点与驱动层）** | `oasis7_world_service`、`oasis7_chain_node_ops`、`oasis7_chain_host_services`、`oasis7_chain_live_services`、`oasis7_chain_execution_bridge`、`oasis7_chain_node_lifecycle`、`oasis7_chain_http_host`、`oasis7_chain_runtime`、`oasis7_chain_entry`、`oasis7_runtime_world_host`（无 Agent/LLM 依赖的世界组装、bootstrap、`simulator_archive`、`viewer` 与 gameplay 宿主）、`oasis7_provider_decision`（无权威 `World` / `WorldService` 依赖的 Provider 决策合同、请求预算、JSON 准入与回环 HTTP 传输）、`oasis7_runtime_agent_host`（承接无头 `agent_execution`、`cognition_policy`、`harness_authority`、`runner`、`feedback` 等 Agent/LLM 宿主实现）、`oasis7_runtime_host`（仅暴露 `session_worker`、`viewer` 与 `native_viewer_codec` 会话/视图宿主门面，拆包遗留跨包死重导出与门面泄漏已于 `#11438` / `#11541` 清零）、`oasis7_agent_harness`、`oasis7_model_provider`、`oasis7_provider_local_bridge`、`oasis7_dev_test_worker`（历史兼容伞包 `oasis7` 已于 `#7440` / `#6152` 从 `workspace.members` 退役） | 组装受权服务用例、链运行宿主、运行时宿主、模型提供方桥接与 Agent harness；严禁绕过 `L2` 准入门禁直接修改权威状态或伪造恢复凭据。 |
| **L4** | **Surface Apps, Viewers, Launchers & CLI/Tooling（终端宿主、视图、启动器与工具层）** | `oasis7_viewer_codec`、`oasis7_viewer_runtime`、`oasis7_launcher_backend`、`oasis7_client_cli`、`oasis7_client_dev_test_tools`、`oasis7_ops_tools`、`oasis7_protocol_tools`、`oasis7_provider_tools`、`tools/scenario_test_runner`、`tools/wasm_build_suite`、`tools/wasm_module_observe` | 进程入口与运维/测试工具；可执行包之间不跨包借用源码，轻量入口（`oasis7_launcher_backend`、`oasis7_protocol_tools`、`oasis7_client_cli` 生产默认）继续遵循 `§4.3` 边界，并已在 `scripts/cargo-dev-architecture.json` 锁定对 `oasis7` 伞包的禁止边。 |

##### 原生任务读取契约

`oasis7_task_read_api` 只依赖既有 agent、client 纯协议及序列化库，承载请求绑定、受限结果、普通与正式解码入口。它与基础协议、具体网关均归参考拓扑 L0，PR 切片环 L3。禁止契约依赖网关、SDK、运行时或宿主，也禁止基础协议反向纳入该契约。网关实现原生解码、签名请求检查和应答转换，具体业务报文留在网关。宿主依据已固定的世界版本查询，校验主体和权限，复核交付并使用本地密钥签名。两种解码入口各自保持原有的输入上限与错误类别。

`oasis7_chain_entry` 负责组装两个原生程序。链命令行和本地节点在启动处固定传入网关的 `DECODERS`，不允许根据网络请求、环境变量或节点配置选择实现。嵌入方调用宿主的 `run_cli_with_reads`、`run` 或 `run_local_server` 时也必须显式提供可信的读取实现。可执行文件名和命令行参数不变。

`oasis7_chain_runtime` 只在原生开发依赖中保留网关，单元测试使用同一组解码器。ECS 的一般与托管配置均禁止链宿主、会话宿主和世界服务通过直接或间接生产路径依赖具体客户端。协议改动仍触达网关、程序入口、客户端及启动器，其实际编译和链接耗时须单独测量。

##### Unix 私有文件叶子

`oasis7_private_fs` 是无内部workspace依赖的带I/O L0叶子，当前仅承接现Unix IWS真实使用的私有路径类型/current UID/禁止022写权限、0600/0700创建、nofollow和named/held身份、文件/目录fsync及固定空lease身份校验。实际消费者为Distfs物理页、pack、原件对象和保守回收；数据hash、逻辑权限、PageIoBudget、取消、publication顺序、共享锁持有与故障注入仍由IWS维护。错误按类别映射回原PageStoreError，保原Unix路径别名、多hardlink及持久化语义，不改变格式或回执。本次机械提取不启Windows，不预设客户端confidentiality政策；客户端现cap-std、精确0600/0700和单链接合同继续留其owner。后继Windows必须实现真实SID/DACL、完整身份/namespace与原生故障后才由真实消费者显式启用，不能把Unsupported或cross-check当支持。 私有创建通过叶子自有打开能力表达现有read/write/create_new/create+truncate(false)，IWS的store、staging及retirement实际消费，不向调用方泄漏平台OpenOptions。存在性入口携原路径：Unix保持symlink_metadata后type/currentUID/022校验，合法000或write-only owner文件无需read-open；未来Windows才由其真实句柄/READ_CONTROL核SID/DACL，不能反向缩窄Unix合同。兼容迁移不启Windows IWS，独立平台门槛和原错误/IO/故障hooks不变。

配套的长期净室与模块演进约束（其中 `crates/oasis7` 伞包退役与 `L0`–`L4` 禁止边门禁已随 `#6025` / `#6152` / `#7440` 落地）：

1. **根 `Cargo.toml` 净室与第三方补丁归口**：`workspace.members` 必须保持条目唯一；根目录原有的 `vendor-*` 第三方 patch 目录已全部退役，仅保留的受管补丁、直接路径依赖与 CI 缓存扩展统一归口于 `vendor/`（`vendor/actions-cache-explicit-context`、`vendor/h2-0.4.15`、`vendor/if-watch-3.2.2`、`vendor/libp2p-quic-0.15.0`、`vendor/ring-0.17.14`、`vendor/rustls-0.23.46`、`vendor/snow-0.10.0`；原 `vendor-libp2p-rendezvous-0.18.1`、`libp2p-swarm` 连接准入源码补丁及 `vendor/libp2p-swarm-0.49.0` 过渡垫片已内收或随 `#7374` 退役），不违背 `third_party/` 只读规则，并由 `scripts/tests/libp2p-security-source.test.py` 校验 provenance 与根目录零 `vendor-*` 残留；轻量 bridge crate（如 `oasis7_provider_local_bridge`）仅在可证明不向无关消费者传播重依赖的前提下评估按 Cargo `features` 收敛。
2. **语义化限界上下文拆分守卫**：配合 `scripts/check-rust-file-size.sh` 与 [1200 行专题][r12]，禁止通过新建 `*_part2.rs`、`split_part` 或跨文件 `include!` 做机械行数切割；内核大文件按业务限界上下文拆分。
3. **`crates/oasis7` 兼容伞包退役门禁（已完成，#7440）**：`crates/oasis7` 已从根 `Cargo.toml` `workspace.members`、`Cargo.lock` 与 `scripts/ci-required-scope.json` 正式退役移除，且 `L3` / `L4` 原消费者对 `oasis7` 的禁止边已在 `scripts/cargo-dev-architecture.json` 锁定；禁止向 `crates/oasis7` 新增业务实现、可执行目标或回归引用（历史迁移归位见 [world-runtime 退役矩阵](../../world-runtime/design-architecture-and-migration.md#crates-oasis7-retirement-matrix)）。

<a id="compile-topology-governance"></a>
#### 4.3.2 编译拓扑与领域 crate 边界（Target，Refs #8416）

Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9；承接 [REQ-RUST-005](rust-engineering-contracts.prd.md#req-rust-005)。

**审计基线与证据边界。** 审计基于 `main@f145ce36cc7c8534fbccff596ca7cb08004d2323`，证据来源如下：

- `cargo metadata` 包图：52 个 workspace 成员，normal/build 与 dev 边分开统计；
- main Rust run `47614673527` 的 `ordinary-cache-unit-profile`：1931 个 unit，其中本地 211 个；
- 各候选包的模块树、`crate::` 交叉引用，以及 GitHub 上近 50–90 天的改动频率。

该 profile 中 `duration_ms` 全部为空，因此目前**没有逐 unit 的 rustc/codegen/link 耗时**。LOC 与产物字节只用于判断规模和可移动范围，不作为耗时代理；耗时证据由 #8242 的 Unit Profiler 或同配置的 `--timings` 样本提供。原始审计数据见 [#8416 审计记录](https://github.com/nil-studio/oasis7/issues/8416#issuecomment-7453857370)。

**切分准入。** 候选须同时满足以下条件：

1. 沿已有职责或调用边界切分，迁出部分与留下部分之间没有引用环。
2. 至少一个真实消费者因此不再编译被迁出或被留下的代码，或在高频改动时不再重编迁出部分。
3. 不切断统一事务、状态 owner、预算、授权，以及 WAL/replay/recovery/checkpoint 等原子合同。
4. 不复制类型或 codec，不引入第二执行环，不为拆分新增 trait facade。

为降低迁移风险，允许保留短期 `pub use` 兼容路径。但在包图中，只要消费者仍依赖旧 facade，重编扇出就不会减少，因此兼容路径必须在同一计划内退役。纯移动应以 Git rename 形式提交：[切片检查][r4]按 `--numstat -M` 计算有效 churn，路径改写只计实际修改的行，且对 `[Slice: Chore]` 新拆包在 `cargo-dev-architecture.json`（追加零例外隔离规则与单调 `forbidden` 禁止边）、`ci-required-scope.json`、`ci-tests.sh` 及 `check-pr-boundaries.sh` `crate_to_ring_static()` 的纯增量双写登记直接免 `pr-boundary-override` 放行（`#10949`）；文件数量较多的原子移动须在 PR 中说明理由。

<a id="formal-fixture-production-isolation"></a>

**Formal 测试夹具所有权（#8456）。** `oasis7_formal_fixture_source` 与 `oasis7_formal_fixture_support` 是预准入的 test-only owner，不得被普通生产 normal/build 依赖闭包触达。Formal、Consensus、DistFS、Protected BFT、Chain、Runtime、World Service、Node 禁止直接 normal/build 声明；World State 与新拆出的 World Incremental 仅允许后续受 Feature registry 精确登记的 native optional `test-support` 边，默认及 no-default 的 host/WASM 生产解析图均不得触达上述 owner。此规则先于新 member 与消费者迁移落地，不改变已有测试签名、权限、fixture 唯一事实源或原架构规则，不允许把测试 feature 设为默认。后续按真实生产非默认 feature profile 及消费者补齐精确证据；完整测试和实际编译成本另行验收。

**候选决策（基线同上）：**

| 候选 | 依据 | 决策 |
| --- | --- | --- |
| `oasis7_chain_runtime` 的实时会话 | #8429 曾将协议和测试拆至单独宿主；#10572 将仍有消费者的部分纳入 `oasis7_runtime_host` 并删除独立宿主、二进制及命令；#11151（`#11297` / `#11338` / `#11382`）进一步从 `oasis7_chain_runtime` 生产导出退役 `viewer_demo` / `viewer_server`、将全部 19 个 `ViewerRuntimeLiveServer` 测试与 `viewer_live_integration` 迁回 `oasis7_runtime_host` 并彻底移除跨包 dev 依赖 | 生产与测试闭包均锁定不依赖 `oasis7_runtime_host` 及 Agent/LLM crate（`chain-runtime-umbrella-retirement`） |
| `oasis7_proto::distributed_bft` → `oasis7_bft_protocol` | 约 2.5k 行，模块内没有 `crate::` 导入。proto 的 28 个传递消费者中，有 11 个轻量 crate 不使用 bft，迁出后不再随 bft 改动重编；需迁移 8 个 crate 中的 bft 调用 | **第二个试点**（已落地，#8430） |
| `oasis7_world_state` 拆为 `oasis7_world_state`（model+codec，约 82.5k 行 / 237 文件）与 `oasis7_world_incremental`（incremental core/families，约 156.5k 行） | `main@cdb34e8` 复核：#8285 在途 `world_state` 切片（#8333–#8336）已全部收口，不存在 `model → incremental` 的边；保留 `model+codec`、`Snapshot`/`Journal` 唯一编解码 owner、`action_reader` 生成入口与全部根 `pub use *;` 在 `oasis7_world_state`，使 `world_projection` 生产与测试闭包完整脱离约 156.5k 行增量家族代码，`world_state` 脱离 `distfs` 测试依赖并缩减约 65%（`Cargo.lock` 触发 `world_state/build.rs` 时不再重编 135.6k 行增量代码），且增量家族改动不再重编 `world_state` / `world_projection` 或触发 `action_seed_codegen` | **第三批首选**（已落地，#8559） |
| `oasis7_distfs` 的 `protected_bft{,_v2,_v3}` → `oasis7_protected_bft` | `main@2a480b0f` 复核共 77 个文件（约 21.4k 生产行、9.8k 测试行），对 `oasis7_distfs` 其余模块零 `crate::` 引用；迁出后 `distfs/Cargo.toml` 移除不再直接使用的 `agent_api`、`consensus`、`bft_protocol`、`postgres` 与 `cryptoki`（其中 `consensus`、`postgres`、`cryptoki` 退出 `distfs` 传递闭包），`distfs`（生产与测试图）及 `runtime`、`world_state`（测试图）不再包含受保护 BFT 代码与 `postgres`，`controlled_authority` 改动也不再重编该单元 | **第二批**（已落地，#8519） |
| `oasis7_runtime` 中只使用 world_state 重导出的测试套件、`stage_s1` | 这属于测试拓扑调整或叶子模块整理（其中 `stage_s1` 主体已归入 `oasis7_local_wal`） | 可选；待 #8242 逐 unit 耗时就绪及 #8159 稳定后与慢测治理协调 |
| `oasis7_runtime` 的 `World` 核心 | 188 个 world 文件含 `impl World`；domains、service_admission、world_rules 与 world 双向引用；[单一 commit owner][r34] 合同 | **不实施**：任何抽取都不能让 5 个 normal 消费者摆脱 runtime |
| `oasis7_chain_runtime` 宿主核心 | execution_bridge、controlled、formal_live、node_lifecycle 等约 92k 生产行处于同一引用环，承载持久化与恢复原子合同 | **不实施**（包内 `include!("host.rs")` 平铺命名空间已于 `#10600` 退役并迁入标准 `mod host;`，宿主持久化环不再拆出独立 crate） |
| `oasis7_wasm_abi`、`oasis7_domain_types`、`oasis7_cas`、`oasis7_formal_protocol` 拆 `*_types` | wasm_abi 拆出 codec 后仅 2/38 个消费者受益；domain_types 已是薄类型包；cas、formal_protocol 的消费者都使用实现，且 formal_protocol 的 ca 与 incremental 互相依赖 | **不实施** |

**认证会话与本地世界的进程边界（#10572）**

受管的单人世界由 Launcher 启动 `oasis7_local_server`，客户端直连 S1。外部或 Hosted 模式下，Launcher 使用受管的 `oasis7_session_worker` 处理会话、设备接管和签名投影。启动时必须同时具备有效的 World Service 身份配置与父进程管道。管道断开即退出，管道不授予读写权限。生产入口不接收场景、生成世界目录或本地 Provider 授权包。

- `oasis7_runtime_host` 提供认证会话，原生投影和存档编码继续归 `oasis7_runtime_world_host`。生产依赖只使用 DistFS Incremental，完整的 DistFS 仅供测试。
- `oasis7_chain_runtime` 和 `oasis7_client_cli` 仅通过 dev 依赖调用该宿主。Launcher 不链接该宿主。CI 使用 `runtime-host-lib` 运行会话与存档夹具，保留 Required 和 Full 的特性转发。
- `scripts/cargo-dev-architecture.json` 的 `runtime-host-chain-runtime-isolation` 规则约束反向依赖。运行时测试夹具与客户端身份、权限和正式投影的校验分开维护。

**第二个试点边界：`oasis7_bft_protocol`。**

- **范围。** 新 crate 原样承接 `distributed_bft`（含 v2/v3 子模块）与签名实现，归 L0。审计确认该模块不导入其他 proto 模块。代码生成登记（`tools/action_seed_codegen`）中没有 bft 路径，无需修改。
- **依赖方向。** `bft → proto` 永远禁止。`proto → bft` 仅在历史拆分过渡期为保留兼容 `pub use` 而存在，facade 退役后立即删除并禁止，最终 proto 不依赖新 crate（严禁借此新增未登记的过渡重导出）。
- **cbor 兼容测试。** `cbor_compatibility_tests.rs` 是覆盖整数、浮点、`WorldBlock` 与 `BftVoteV1` 的共享 serde_cbor 兼容测试，fixture 标记为不得重新生成。它留在 proto，通过 dev 依赖新 crate 继续执行，不迁移、不重新生成 fixture。
- **消费者迁移。** 8 个消费者横跨 L0–L3，须按切片环分批（例如 L0：consensus、distfs、node、formal_protocol；L1–L3：runtime、world_service、chain_runtime、game_client），最后单独删除 proto 中的 bft 路径与依赖。
- **收益判断。** 预期收益：proto 的 28 个传递消费者中有 11 个不再随 bft 改动重编（含 dev 边时为 10/29）。但 bft 近 90 天约 4–7 次提交，而 proto 整体约 32 次，收益中等，排期以首个试点的实测结果为准。
- `WorldError`、`BlobRef` 等其他 proto 类型仍只由 proto 声明。

**第二批边界：`oasis7_protected_bft`（已落地，#8519）。**

- **范围与模块结构。** 新 crate 原样承接 `crates/oasis7_distfs/src/protected_bft{,_v2,_v3}.rs`、对应子目录及 `examples/qualify_luna_bft_key.rs`（`main@2a480b0f66f933785f78cc9b2015039a556715c9` 审计共 77 个文件，约 21.4k 生产行、9.8k 测试行）。审计确认上述文件对 `oasis7_distfs` 其余模块没有 `crate::` 引用，其余 282 个文件亦不引用 `protected_bft*`。
- **依赖方向与双向收敛。**
  - 新 crate 仅依赖实际引用的下层 crate（`oasis7_agent_api`、`oasis7_formal_protocol`、`oasis7_cas`、`oasis7_consensus`、`oasis7_bft_protocol`、`oasis7_proto`；dev 依赖 `oasis7_formal_protocol` `test-support`）及非 `wasm32` 的 `postgres`、可选 `cryptoki` 等第三方库（仅测试使用的 `sha2`、`polling` 归入 dev 依赖）；不依赖 `oasis7_private_fs`、`oasis7_world_state` 或 `oasis7_wasm_build`。
  - `oasis7_protected_bft → oasis7_distfs` 在 normal、build、dev 中永久禁止；`oasis7_distfs → oasis7_protected_bft` 仅在历史拆分过渡期为保留兼容 `pub use` 重导出而存在，facade 退役后在 normal、build、dev 中一并禁止（严禁新增未登记过渡重导出），同时从 `crates/oasis7_distfs/Cargo.toml` 移除不再直接使用的 `oasis7_agent_api`、`oasis7_consensus`、`oasis7_bft_protocol`、`postgres` 与 `cryptoki` 依赖（其中 `oasis7_consensus`、`postgres`、`cryptoki` 完全退出 `oasis7_distfs` 传递闭包）。
  - 层级与禁止列表：五层参考拓扑归 L1（与 `oasis7_consensus`、`oasis7_cas` 同层，非 `pure_l0`），同步加入 `scripts/cargo-dev-architecture.json` 中 `agent-api`、`client-api`、`domain-types`、`runtime`、`world-state`、`viewer-codec-umbrella-retirement` 与 `viewer-runtime-umbrella-retirement` 的 `forbidden` 列表，并为可选 `protected-bft-luna-key` 保持架构/编译检查覆盖；PR 切片环显式登记为 L0（与 `oasis7_consensus`、`oasis7_distfs`、`oasis7_node` 同环）。
- **Feature 台账与示例迁移。** `protected-bft-luna-key = ["dep:cryptoki"]` 全仓仅由 `protected_bft_v3::luna_key` 与 `qualify_luna_bft_key` 示例消费，无上层 crate 转发，而 `oasis7_distfs` 非 BFT 测试仍需保留自身的 `dev → oasis7_formal_protocol/test-support`。过渡期 `oasis7_distfs` 只重导出 `protected_bft{,_v2,_v3}`，不保留冗余 feature 转发：先按 `#8242` / `#8398` 的 `feature_policy` 准入流程为新 crate 预登记 3 条 `pending` 事实（`feature`、`feature-token` 及 `dev → oasis7_formal_protocol` `test-support` 的 `internal-dependency-feature`），在抽出切片转为 `active` 并同片删除 `oasis7_distfs` 原有 2 条 `protected-bft-luna-key` 事实（`[features]` 声明总数零净增，台账事实因共享 dev `test-support` 净增 1 条）。
- **测试与可信 CI 交接。**
  - `protected_bft_v3::postgres_backend::tests::pg_real_sql_and_native_signer_preserve_lease_and_unknown_commit` 是受 `postgres_test_contract`（`scripts/ci-required-scope.json` 与 `scripts/ci-postgres.py`）托管的真实 PostgreSQL 17 `#[ignore]` 回归。因 `select` 与 `distfs` 作业读取 `policy_sha` 基线校验 `#[ignore]` 归属并执行该用例，源码搬迁前须先在可信基线中完成 `postgres_test_contract` 的受控包归属交接与 `distfs` clippy 校验器（`tools/oasis7-ci/src/plan_projection.rs`、`scripts/ci-test-artifacts.py` 与 `scripts/ci-tests.sh` 中对 `distfs` 分组库包/命令数量的校验）扩展，可与上述 3 条 `feature_policy` `pending` 准入合并为同一前置切片，确保迁移前后真实 PostgreSQL 17 回归连续必跑、不豁免、不跳过。
  - 新 crate 登记 `package_capabilities`（`{"ordinary_package": false}`）、`package_groups`（`distfs`、`formal_process`）、`native_default_test_packages`、`formal_risk_rules`（`crates/oasis7_protected_bft/src/**`）、`distfs_clippy_commands`、`run_oasis7_distfs_tests` / `run_oasis7_distfs_clippy`、镜像缓存、`scripts/game-world-state-sync-commit-module-required.sh` 及 `.github/workflows/rust.yml` Windows `closure_extra_packages`。每次修改 `crates/oasis7_distfs/src/lib.rs`（过渡重导出与最终退役）同步刷新 `ordinary_scale_contract.anchors` 中的 SHA-256。
- **消费者迁移与退役。**
  - 拆分时的历史记录（#10572 前）：`oasis7_distfs` 的 5 个反向消费者中，仅 `oasis7_node`（L0 normal，28 个文件）与 `oasis7_chain_runtime`（L2 normal，17 个文件）引用 `protected_bft*`；`oasis7_legacy_viewer_host`（L2 normal）、`oasis7_runtime`（L1 dev）及 `oasis7_world_state`（L2 dev）均不直接引用。
  - 因 `L0` 与 `L2` 非相邻切片环，消费者按 L0（`oasis7_node`）、L2（`oasis7_chain_runtime`）分片改为直接依赖新 crate，最后单独退役 `oasis7_distfs` facade，并同步更新 [P2P 设计](../../p2p/design.md)、[最小签名 TCB 设计](../../p2p/consensus/bft-minimal-signer-tcb.design.md)与 [S4 演练手册](../../testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md)中的路径与包名引用。
  - 拆分时的历史记录（#10572 前）：完成后，`oasis7_distfs`（生产与测试图）及 `oasis7_runtime`、`oasis7_world_state`（测试图）的编译闭包脱离约 31.3k 行 `protected_bft*` 与 `postgres`（`oasis7_distfs` 与 `oasis7_world_state` 测试图同步脱离 `oasis7_consensus`；`oasis7_legacy_viewer_host` 不直接依赖新 crate，native 构建仍经 `oasis7_node` 传递包含），且 `oasis7_distfs::controlled_authority` 高频改动不再重编 `oasis7_protected_bft`。
- **不变项。** 受保护 BFT v1/v2/v3 状态机、wire 与 PostgreSQL 存储编码、租约/水位与防双签拒绝语义、PKCS#11 Luna 签名行为全部不变。

**第三批边界：`oasis7_world_incremental`（已落地，#8559）。**

- **范围与 owner 保持。**
  - `oasis7_world_state` 原地保留 `model+codec`（`main@cdb34e8` 审计共 237 个 `.rs` 文件、约 82.5k 行），包括 `WorldState`、`AgentCell`/`AgentState`、`WorldEvent`/`DomainEvent`、`Snapshot`/`Journal` 唯一具体编解码 owner、`control_page_*`、`effects_*`、`formal_retained_history*`、`action_reader`/`rule_json_reader`/`grant_json_reader`/`module_output_wire*`（及 `build.rs`、`fixtures/`）、全部既有根 `pub use *;` 重导出，以及非增量集成测试（`pr_fast_reducers` 与 `session_delegation`）；后续 `#11172` 已将 `rule_json_reader` 与 `typed_owned_graph` 等模块拆入零 feature L1 crate `oasis7_world_state_owned_graph`（现位于 `crates/oasis7_world_state_owned_graph/src/rule_json_reader`，其中 `#11458` 进一步拆出 `crates/oasis7_world_state_owned_graph/src/rule_json_reader/scalar_reads.rs` 与 `crates/oasis7_world_state_owned_graph/src/rule_json_reader/tagged.rs` 子模块；`crates/oasis7_world_state_owned_graph/src/control_page_cbor.rs` 与 `oasis7_world_state` 侧副本并存）。此方向保持 [状态与服务投影边界][r1] 的 crate 归属、`tools/action_seed_codegen`（18 个文件）、CodeQL fixture 路径与 `#8285` 后续 F 收口范围零改动。
  - 新 crate `oasis7_world_incremental` 原样承接 `crates/oasis7_world_state/src/lib.rs` 中声明的 101 个顶层 `incremental_*` 模块（519 个 `src/incremental*` 文件，135,608 行）及增量集成测试套件（`crisis_current`、`incremental_world_*`、`pending_action_reference` 与 `tests/{suites,support}`，约 20.9k 行；总计约 156.5k 行）。
  - 审计确认 `oasis7_world_state` 留存模块对 `incremental_*` 零 `crate::` 引用；`incremental_*` 仅单向引用 `oasis7_world_state` 既有公开类型与公开子模块（96 个文件约 220 行 `crate::` 改写为 `oasis7_world_state::`）。唯一跨包固有方法 `impl WorldState { pub fn visit_iws_genesis_fields(...) }`（`incremental_state_projection.rs`，全仓仅 `crates/oasis7_runtime/src/world/incremental_projection.rs:256` 1 处外部调用及 4 处本模块单测）改为同模块公开自由函数 `visit_world_state_genesis_fields(&WorldState, &mut S)`，保留无 `..` 穷举结构体解构编译期守卫，不引入新 trait facade。
- **依赖方向与双向收敛。**
  - `oasis7_world_incremental` 单向依赖 `oasis7_world_state`（无条件依赖，保留 `wasm32` 下纯状态机模块 `incremental_cognition_history_lifecycle` 可独立编译，其余 100 个模块保持 `#[cfg(not(target_arch = "wasm32"))]`；`oasis7_runtime` 仅在非 `wasm32` 生产构建及 `dev` 测试中依赖 `oasis7_world_incremental`）及实际引用的下层 crate（`oasis7_agent_api`；非 `wasm32` 的 `oasis7_proto`、`oasis7_wasm_abi`、`oasis7_formal_protocol`，同步裁剪未直接使用的 `oasis7_client_api` 与 `oasis7_cas`）；非 `wasm32` `dev` 依赖 `oasis7_distfs`（`incremental_page_store` 测试夹具）与 `oasis7_formal_protocol`（`test-support`）。
  - `oasis7_world_state` 移除不再使用的 `[dev-dependencies] oasis7_distfs`，消除 `oasis7_world_state → dev → oasis7_distfs` 回边。`oasis7_distfs` 生产代码中仅 `endpoint_incremental.rs` 调用 `incremental_owner_closure::verify_world_state_owner_closure_v1`，其 `[dependencies]` 由 `oasis7_world_state` 切换为 `oasis7_world_incremental`（省略对无 `default` feature 包冗余的 `default-features = false`，避免产生新的 `internal-no-default` 台账事实），`oasis7_world_state` 降为 `oasis7_distfs` 的 `[dev-dependencies]`（仅服务 `tests/incremental_industry_jobs.rs`）。
  - 层级与禁止列表：五层参考拓扑与 PR 切片环均归 **L2**（与 `oasis7_world_state`、`oasis7_world_projection` 同层/同环）。`oasis7_world_state → oasis7_world_incremental`、`oasis7_world_state → oasis7_distfs` 与 `oasis7_world_projection → oasis7_world_incremental` 在 normal、build、dev 中永久禁止（`oasis7_ops_tools`、`oasis7_world_service` 虽无直接源码/清单依赖，但经 `oasis7_runtime` 传递包含 `oasis7_world_incremental`，不对其传递闭包施加禁令）；`oasis7_world_incremental` 同步加入现有禁止 `oasis7_world_state` 的下层/轻量规则（`game-client`、`agent-harness`、`custody-core`、`executable-image`、`agent-api`、`client-api`、`domain-types`、`viewer-codec-umbrella-retirement`、`viewer-runtime-umbrella-retirement`、`protected-bft-distfs-isolation`），并拆为两条自身隔离规则：`world-incremental-isolation`（normal/build/dev，覆盖 native 与 wasm profile，禁止反向进入 `oasis7_runtime`、`oasis7_runtime_host`、`oasis7_world_service`、`oasis7_world_projection`、`oasis7_game_client`、`oasis7_simulator`、`oasis7_viewer*`、`oasis7_chain_runtime`、`oasis7_wasm_executor`、`oasis7_protected_bft`、`wasmtime`、`oasis7`）与 `world-incremental-distfs-production-isolation`（仅 normal/build 禁止 `oasis7_distfs`，保留非 `wasm32` dev 页存储夹具边）。
- **Feature 台账与可信 CI 交接。**
  - `oasis7_world_state` 仅保留自身仍被消费的 `test_tier_full`（`test-support` 已在 `#8828` 退场：`compact_settled_industry_history` 迁至 `oasis7_runtime` 唯一测试调用方，外部测试改用真实签名 `oasis7_formal_fixture_support` 构造 `VerifiedFormalRetainedHistoryParentV1`）；`oasis7_world_incremental` 同步声明 `test_tier_full = []`（服务增量集成测试完整层）与 `test-support = ["oasis7_formal_protocol/test-support"]`（服务 `incremental_domain_event_proof::test_support`，由 `oasis7_runtime` dev 测试消费），无 `default` feature。
  - 前置注册切片合并完成：①按 `#8242` / `#8398` 预登记 `oasis7_world_incremental` 所需 5 条 `pending` `feature_policy` 事实（`test_tier_full`、`test-support`、`test-support → oasis7_formal_protocol/test-support`、`oasis7_world_incremental dev → oasis7_formal_protocol/test-support`、`oasis7_runtime dev → oasis7_world_incremental/test-support`）；②在可信 CI 基线注册仅含 `[package]`（不提前声明 `[features]` 以满足 `--check-feature-policy` 准入顺序）与 1 条占位单测（满足 `ci-storage-acceptance.py` 非空单测校验）的最小空骨架包 `oasis7_world_incremental`（含根 `Cargo.toml`、`scripts/check-pr-boundaries.sh`、切片规范环清单、`scripts/cargo-dev-architecture.json` 禁止列表、`scripts/ci-required-scope.json` 的 `package_capabilities` `{"ordinary_package": true}`、`package_groups` `["oasis7_required"]`、`oasis7_required_packages`、`storage_lib_packages`、`ordinary_harness_costs` `lib` 条目、`scripts/bundle-freshness-lib.sh`、`scripts/ci-storage-acceptance.py` 及 `.github/workflows/rust.yml` Windows `closure_extra_packages`）。
  - 源码搬迁切片将上述 5 条 `pending` `feature_policy` 事实转为 `active` 并退役 `oasis7_distfs → oasis7_world_state` 旧 `internal-no-default` 事实；在 CI 调度上为 `oasis7_world_state` 与 `oasis7_world_incremental` **双包共享保留** `inline_dedicated_partition`、`compact_non_runtime_excluded`、`splittable_lib_harness`、lib 快测 target（保留 `world-state-lib` / `world-reducers` 并新增 `world-incremental-lib`）、`ordinary_unit_test_targets`（追加 `world-incremental-lib`，防止私有 `*_tests.rs` 修改退化为 `test_policy_changed`）及 `.github/workflows/rust-cache.yml` check 预热；同时**随增量代码迁出**增量集成测试 `ordinary_harness_costs`、`ordinary_v1_harness_costs.incremental_world_suite`、`ordinary_fast_rules`（`incremental_agent_body.rs`）、`ordinary_fast_component_rules`（`crates/oasis7_world_incremental/src/**`）与 `distfs_clippy_target_keys` / `distfs_clippy_featureless_target_keys`（对齐至 `world-incremental-lib`，保持 `distfs` clippy 委托至 `rust_baseline` 的精确集合相等），确保迁移前后单元与集成测试数量及 tier 覆盖不丢不降。
- **无过渡 facade 的原子切流与编译收益。**
  - 因 `oasis7_world_incremental → oasis7_world_state` 为单向依赖，`oasis7_world_state` 不能反向 `pub use oasis7_world_incremental::*`（否则形成 Cargo 包环）。审计确认全仓引用 `incremental_*` 的外部消费者仅 **3 个 crate / 68 个文件**：`oasis7_distfs`（L0，3 个文件）、`oasis7_runtime`（L1，54 个文件）与 `oasis7_chain_runtime`（L2，11 个文件）；`oasis7_world_projection`、`oasis7_world_service`、`oasis7_ops_tools` 均为 0 引用。
  - 由于 `oasis7_distfs` 位于 **L0** 而 `tools/action_seed_codegen`（审计 `oasis7_world_state` 中 `incremental_semantic_key` 与 `incremental_pending_action_reference` 的封闭 trait impl 摘要）位于 **L3**（超出单 PR `MAX_RING_SPAN = 2`），在前置空骨架注册合入可信 CI 后已分两片 `Chore` PR 完成闭环：先以 `L0–L2` 切片搬迁主体增量模块与集成测试、完成全部 3 个外部消费者切流与双向架构禁令收紧；再以 `L2–L3` 收口切片迁出剩余 62 个无 `oasis7_distfs` 依赖叶文件、移除临时 `pub use` 桥接并同步 `action_seed_codegen` 两行封闭图摘要，彻底清零 `oasis7_world_state` 中的 `incremental_*`。
  - 完成后：`oasis7_world_state` 规模缩减约 65%（由约 239.0k 行降至约 82.5k 行）并脱离 `oasis7_distfs` 测试闭包（`Cargo.lock` 变动触发 `oasis7_world_state/build.rs` 时不再重编 135.6k 行增量代码）；`oasis7_world_projection` 的生产与测试编译闭包完整脱离约 156.5k 行增量家族代码；`oasis7_ops_tools`、`oasis7_world_service` 保持零直接依赖；对 `oasis7_world_incremental` 任一增量家族的修改不再重编 `oasis7_world_state` 或 `oasis7_world_projection`，亦不再触发 `action_seed_codegen` workspace-support 校验。
- **不变项。** `WorldState` 与 `Snapshot`/`Journal` wire/存储格式、IWS 页树与语义键编码、预算/取消/回滚与 owner closure 失败闭合语义全部不变。

**新成员登记（T4 防腐，随试点交付）。** 每个新成员须同步登记到以下位置，并对禁止的反向边、环依赖和 facade 回流各提供一个反例：

- 根 `workspace.members`；
- 方向矩阵与 `scripts/cargo-dev-architecture.json`；
- `scripts/check-pr-boundaries.sh` 的 `crate_to_ring` 与[切片规范][r4]§3 的环清单；
- `scripts/ci-required-scope.json` 及 bin/产物归属测试。

共享控制文件按 #8363 单飞协调，由当前切片作者单一写入。不新增调用图分析器或逐文件白名单；包级 LOC 与 fanout 也不作为阻断门禁。

**测量与回滚合同。**

- 测量条件：在同一 runner 类型、工具链、`Cargo.lock`、flags 与缓存策略下，测量迁移前后两类场景：①只改 host 内部实现；②只改迁出部分。对比项为重编 unit 数、chain_runtime 相关 lib test/bin unit 的耗时与产物字节、`oasis7-test-build` 作业墙钟及 runner 分钟。
- 样本要求：采用 #8242 已有的“1–2 对受控同源样本 + 自然前后窗口”方法，冷缓存与暖缓存分开报告。样本不足时标注未知，不外推分钟级收益。
- 回滚：纯移动切片可整体回退；facade 退役前，旧导入路径一直可用。收益不成立或维护成本为负时，停止后续批次，在 #8416 记录证据，不为维持拆分削弱原有测试与正式检查。

<a id="host-dependency-direction"></a>
#### 4.3.3 宿主、业务适配与编译依赖（目标）

Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9, O7-REQ-eaf51cf7-40fa-4d38-b771-5653c499ac59

本节细化 [AC-RUST-005](rust-engineering-contracts.prd.md#ac-rust-005) 与 [AC-RUST-006](rust-engineering-contracts.prd.md#ac-rust-006) 的工程约束。
业务接入流程和等价性判据见 [World Runtime 的宿主接入合同](../../world-runtime/design.md#host-admission-contract)。
两处共同适用于普通、托管与正式入口。它们不改变产品准入、既有协议或生产激活范围。

**用变化确定责任。** 给定同一个已授权请求，只替换一个领域的规则或一种展示语言。
若会话恢复、通用读验证或节点同步必须同时修改，沿调用和构建输入分别追到第一个需要解释该业务的符号。
对每个符号回答三个问题。

1. 谁持有事实并对判定负责？记录权限、读取版本、状态变更和拒绝的来源。
2. 谁只改变表示？记录从外部格式到领域输入、从结果到对外响应的转换和消费端。
3. 谁需要重新构建？以实际定义包、目标、特性和生成输入回答，单列链接动作。

| 责任 | 可以依赖或持有 | 必须留在其他边界的内容 |
| --- | --- | --- |
| 宿主机制 | 已验证身份、期限和预算、固定版本读者、单写者、发布和恢复顺序 | 玩法参数表、每个动作的字段组合、展示词典 |
| 协议或业务适配 | 对应范围的 wire 类型、纯转换、借用的查询能力、领域拒绝 | 自授身份、修改授权、获取签名密钥、直接持久化 |
| Rust 权威判定 | 受信状态、不变量、资源守恒、当前授权和唯一提交 | 客户端提示、会话重试、从展示状态推断已提交 |
| 可变内容 | 获准的版本化参数、内容生成和确定性计划 | 自选生效高度、放宽宿主预算、接管通用读写 |
| 展示 | 经过裁剪的投影、文案、建议动作和提示 | 扩大可见范围、构造权威凭据、重算结算结果 |

同一服务包可以有多种责任。逐项登记到函数或类型，混合模块按调用段交接。
以 L0–L4 描述工作区的依赖方向，以[切片规范](../workflow/pr-slicing-and-circuit-breaker.md)与 `check-pr-boundaries.sh` 的 L0–L3 环约束 PR 触碰范围。
例如 `oasis7_runtime_host` 的切片环为 L1，`oasis7_chain_runtime`、`oasis7_world_service` 的切片环为 L2。Cargo 的 CI 元数据另行记录。
框架、权威执行与可变内容的划分另看判定权限。目录名和环号均不授予写入资格。

**调用方向与构建方向。** 宿主可以在运行时调用某个已装配的业务实现。
编译时，宿主核心与该实现各自依赖调用所需的窄合同。
外层入口依赖两者，负责选择实现、注入读者和注册既有路由。
单一实现且方向合法时直接调用原定义的函数即可。
只有确实存在多种实现或需要切断反向依赖时才引入能力接口。

| 消费者 | 首选提供方与可用能力 | 不应引入的方向 |
| --- | --- | --- |
| 节点同步与历史验证 | `oasis7_game_client_formal` 的固定信任、只读校验和同步交换 | 经完整游戏客户端取得同一个声明 |
| 服务读者与成员观察 | 同一验证核心的读客户端、观察和发布类型，`oasis7_world_projection` 的投影编解码 | 为设备或操作生命周期的测试把 SDK 放入生产依赖 |
| 服务 wire 与密钥文件读取 | 经核实的 `oasis7_client_api` 原声明、`oasis7_client_storage` 的受限存储工具 | 以 API 别名隐藏具体 gateway 包，或把写能力注入适配器 |
| 会话和原生存档 | `oasis7_runtime_world_host` 负责世界构造、投影和恢复，服务提供认证后的数据 | 世界宿主反向依赖会话、Agent 或 LLM |
| 决策与请求预算 | `oasis7_agent_api` 已有值、身份与摘要合同，只传决策需要的预算值 | `oasis7_provider_decision` 持有活 World，或仅为值类型引入完整任务工具 |
| 任务执行工具 | 实际需要读写和恢复的 NativeTask 实现使用 SDK，由明确的消费入口装配 | 纯决策或未选用工具的普通服务继承工具的完整构建闭包 |
| 玩法预览与反馈 | 既有领域查询与 `oasis7_world_gameplay_projection` 提供业务事实，展示端消费 | 权威层依赖 Viewer、文案或 Provider |
| 链宿主 | 受信执行桥、节点运维与服务合同，装配处连接具体业务 | 拆开执行、持久化、发布和恢复环来人为缩小包 |

**受信配置的归属。** 配置与查询结果的权限不同。
即使验证客户端来自稳定的下层包，构造它的完整配置仍可能包含读取私钥。
例如 `WorldServiceClientConfig` 包含 `read_private_key_hex`。
配置、信任锚、密钥读取和签名器留在宿主的受信装配点。
业务实现仅获得指定范围的调用能力，错误、日志、投影与回执不得带出私密字段。

先找原声明。经重导出的相同类型可让消费者直接引用原定义，旧公开路径按需保留。
验证相同的泛型参数、错误、目标条件与特性，避免复制定义造成两个类型身份。
例如 `formal_sync_exchange` 的真实提供方已经存在，节点同步无需第二套交换接口。
相反，含任务写入的 SDK 消费者不能只靠换导入路径获得只读语义。

**何时拆包。** 先复用现有合同与实现，本组接入无需通用注册中心或新的公共类型包。
只有稳定接口有多个真实消费者、现有归属会形成反向依赖，且有独立构建目标可获益时，才评估新增叶子包。
提案列出生产者、直接与传递消费者、移除的边、保留的边、特性组合和替代方案。
没有独立编译收益时，模块内整理仍可改善权限和可读性，按相应目标验收。

- 在完整 SDK 中增加 trait，核心仍需依赖 SDK。把合同放回已有下层定义，外层实现它。
- 把具体解析抽到同包文件，库的所有源仍可能进入同一构建动作。核查动作输入后再判断影响。
- 只把组装移到同包 bin 时，Cargo 普通依赖和 ECS 为库与程序分配的依赖仍可能相同。
  要证明库独立，必须能在缺少该实现的实际目标上构建，并核对库动作没有引入它。
- 若核心实例化带业务参数的泛型，追到具体实例和代码生成位置。
  优先让适配端持有具体类型，在接缝上传递有界的结果或对象安全的窄能力。
  避免为消除泛型而丢失错误类型、改签名字节或把所有业务放入一个公共枚举。
- 只在外层保留完整业务消费者时，确认消费者仍随其协议变化而失效。
  不得删掉真实输入、复用过期生成件或依靠缓存命中掩盖漏编。

**审计与验证。** 从实际目标反推输入，保留可复算的快照。每次新增入口、改变所有者或切换构建特性时复核。

1. 固定提交、目标平台、工具链、根目标、默认特性和显式特性。分别解析库、程序、构建脚本、示例与测试。
   记录 `cfg`、`#[path]`、重导出、宏引用、嵌入数据与生成文件的声明者和实际编译者。
   测试替身和真实实现分别追踪。文件在生产动作输入中出现也可能只影响缓存键。
2. 按 Cargo package ID 和依赖种类解析边，区分别名、同名不同来源、目标条件与特性合并。
   生产普通依赖、构建依赖和开发依赖分列。单独检查无默认特性、测试与联合构建是否恢复了已移除的边。
3. 在 ECS 普通与托管配置核对选中根、投影清单、生成的库和程序依赖、额外数据与实际动作输入。
   同一个图生成的两种配置只能说明配置差异。与 Cargo 解析和实际编译记录交叉核对。
4. 对每个受保护消费者求通往业务实现的可达边集。对相同源和目标只计一次边，保留原始别名和引入位置。
   报告最短反例和第一条新增边，给出责任模块。对有环或缺输入的图报告无法判定。
   路径总数只供解释传播，减少旧路径不能抵消新违规边。
5. 合法存量边记录用途、责任、复核触发条件和退出测试。删除后同步收紧基线。
   用直接依赖、改名、中间包、默认特性、重导出与生成输入逐个做反例。
   用开发依赖、必要装配和稳定合同的真实消费者做正例。图不能验证的情形留给编译与行为夹具。
6. 对照同一构建配置下的核心、非核心和无关改动，区分解析可达、计划失效、实际编译、链接和远端复用。
   记录未覆盖的特性和平台，禁止根据一张默认图推断其他配置或运行耗时。

**传播验证的最小对照。**

| 单项修改 | 应受影响 | 应隔离或单列的对象 |
| --- | --- | --- |
| 具体业务 wire 或实现 | 该协议的业务适配、客户端与实际装配程序 | 通用同步、仅验证读者、无关服务核心 |
| 单项规则 | 对应领域实现、规则工件与实际使用者 | Provider 传输、会话恢复与无关解析器 |
| 纯显示文案 | 修改所在的界面或展示适配 | 权威执行、稳定读验证和存档 |
| 核心共享合同 | 所有真实消费该合同的目标 | 开发夹具与生产目标分列，不能通过漏报真实消费者达标 |

**迁移与退出。** 固定原始输入、输出、故障顺序和消费者后再迁移。
先验证下层原声明，提供兼容入口，再逐一更新直接消费者、间接消费者与组装点。
同一锁文件、模块根或生成清单串行整合。每次合入后重算组合图，避免只验证各自的分支。
所有旧消费者退出、覆盖公开类型和历史样本的验证通过后，才能删除旧入口和失效例外。
发生偏差时先恢复单一路由与消费者，再撤适配和合同，保留原有验证和恢复能力。

<a id="protocol-authority"></a>
### 4.4 协议权威与首个实施切片

Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc、O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01、O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b；分别承接[产物治理][r35]、[唯一共享合同][r25]和[API 合同一致性][r28]的适用部分。

| 权威源 | 拥有内容 | 可派生范围 | 不能推断 |
| --- | --- | --- | --- |
| Agent API / Client API / Proto Rust 合同 | 字段、枚举、Serde 编码、纯 codec、签名/摘要原语 | 显式登记的具体根及其共享 components | 路由上线、身份资格、世界权限或全部泛型组合可用 |
| 当前 bootstrap OpenAPI 与服务 profile | 已开放路由、认证、错误、limits、请求收窄和 envelope | 本 profile 的 TS、独立 JSON Schema、发布文档 | 尚未实现的 `/v1/game` 写接口或完整世界对象 |
| 实际 parser/handler/codec 与 fixtures | 编码、拒绝、投影和签名行为 | 验证生成物与已实现语义一致 | 单靠 schema 合法推出授权/签名/世界效果正确 |

首切片使用现有人工维护 [read_bootstrap.openapi.json][r7] 作为 HTTP profile 输入，生成 TS 类型与独立 JSON Schema；该 OpenAPI 仍是手工源，不被生成器覆盖。只列当前五条 GET 和 `writes_available=false`。`ReadInfo`/`ReadProjection`/`ReadError` 暂无唯一 typed Rust envelope，不能新造一套仅供生成的镜像 struct 来宣称单一真源。

首版消费验证按 fixture 的真实 GET/path 匹配唯一 operation，再确认实际 status 有声明，并使用该 status 的 schema 验证成功和错误 body；缺失、歧义或不匹配均失败。真实 handler fixtures 是独立输入，不能从待检 operation 反向生成期望。删除错误 status、改错 path 或错误 schema 关联须由反例检出。首版消费验证采用独立 TS 协议一致性样例：真实 import 生成类型并执行运行时校验，消费实际 handler 固定下来的成功与错误响应及独立负例。仅编译生成文件不构成消费验证。此样例不要求改造 Viewer、增加产品网络客户端或发布 SDK；真正触及产品调用、请求或重试行为时，再按原产品合同和开发流程选择适用验收。

后续有跨语言复用需要时，可先提取真实 handler 使用的唯一 typed DTO，以既有 JSON fixtures 证明同义，再将该 component 的输入权威迁到 Rust。profile 继续拥有 routes/auth/error/limits 与业务收窄；同一 component 的人工定义和生成定义不能同时成为可编辑真源。

<a id="action-schema-codegen-contract"></a>
#### Action 递归生成与受控共享的工程合同（Current / Target）

Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc、O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；承接 [REQ-RUST-003][r35]、[REQ-RUST-002][r33]。产品适用性：N/A；reason=开发期生成、类型依赖与共享资源接口治理；scope=Action 类型闭包、生成器及其消费者。运行时所有权、协议及业务合同由 [Runtime Action 架构][r34] 拥有。

- 现有 `tools/action_seed_codegen` 保留根 Cargo workspace 与受跟踪根 Cargo.lock，独立 `tests/fixtures/json_features` 保持自身 Cargo.lock/standalone 资格验证。生成器是 host 开发期工具，不进入产品 normal/build 或 Guest 构建闭包；native allocation qualification 的 build.rs 只核实适用工具链/锁/表示资格，不运行生成器。
- 唯一输入是 Rust 类型及原 owner 显式稳定 ABI/语义 metadata，manifest/生成 Rust 为可审、确定性受管输出，不可手改形成第二真源。复用当前实际 `--check`、source_declarations.tsv 与 semantic_contracts.txt（含绑定图和 custom/default 语义摘要；保持现有 BLAKE3 合同，不强改为其他 profile 的 manifest 形式）。原工具按实际 package/module/definition ID、alias/re-export/cfg、宏/derive/source lock 闭合，扫描嵌套敏感 impl/Drop，按属性 site/type kind 拒绝未知语义；再生成不得自动批准 custom/default/绑定变化，未知类型/属性/feature 失败而非猜测。生成检查、绑定/反事实、实际消费者和可信 CI scope/CodeQL/Dependabot 登记均保留。
- 共享组合采用 Proto 业务无关基元、Client API 局部 seed trait（避免 orphan rule）、WorldState 本地持久信封；不添加 Client API→WorldState 或 Agent API→Proto 反向边。无捕获根构造不是任意回调无副作用的证明，按 Runtime 合同先核私有 frame、最小可信根调用图、compile-fail 与运行反例，保持原保费 owner/同池连续 Work/IO、失败释放及 native 工具链资格。具体 API 尚待验证，不能将概念签名当已实现接口。
- 独立兼容 oracle 不由候选 seed/serializer 生成自身 expected。冻结既有90顶层、4 optional 的 v1 JSON/ordinary/packed/trace 与摘要，基于未替换的生产 serializer 独立固定补充 v2（测试语料版本，非网络协议版本）：92 顶层、完整可达递归 enum 分支、default/optional/custom/skip/alias、实际非空容器、签名域、非法边界和 SHA-256 覆盖清单。静态大语料优先根 `fixtures/action_serde_v2/` 或可核验的 binary/紧凑清单；新增路径须精确登记受信 CI scope 并验证 fixture-only 新增/改/删选中 Agent API oracle。crate 内 test_data/fixtures 不享根静态夹具排除；禁止以根 fixtures 隐藏生成代码或测试程序。保持旧 v1 原位及历史证据。
- 生成体全部计入实际有效 churn；工具和 crate Rust 单文件均≤1200，按自然职责提取 emitter/绑定审计等模块，不用 partN、跨 Cargo concat/include 或压长行。先实测迁移成本、处理临近文件上限，再以 Dark 完整共享生成闭包、Adapter 接入 WorldState 并同片删除旧重复生成体的两步交付为目标。切片限额与架构环以[现行规范][r4]为准，不继承历史一次性 override。活跃 Serialize/标签/网络入口切换独立 Cutover，已证明无消费者的大规模清理可用显式 Allowed-Crates 的 Chore；不能用 Chore 规避活跃切换。
- 独立五配置 fixture 必须继续实跑正常/raw_value 成功与 preserve_order/arbitrary_precision/未知 rustc 的 fail-closed（未知 rustc wrapper 仅为反例，不签其他真实版本）。实际 feature 统一、目标 `size_of`、Rust/std/serde_json 版本/来源与 build 资格随共享 native 入口核验；重型 seed 不进入 wasm32，仍检查已有 browser/viewer 编译矩阵、Linux/Windows 适用 native qualification，不从编译推断跨平台实际 Reader 测试或 RSS。

本合同已有 WorldState 局部递归生成、Reader 与正式 CI 证据；共享 seed、独立全嵌套 oracle、同源 Serialize 与生产网络切换均为后继目标。真实消费者、源到测试选择和生成拒绝反例随候选 CI 验证；不新增独立门禁或另一套生成器。任务实施与证据由 #8285 关联 Issue/PR 保存。

<a id="real-dto-increment"></a>
#### 真实 DTO 增量：先收敛 bootstrap 错误 envelope

Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；细化 [REQ-RUST-003][r35]，以下两个切片均为待实施方案。

第一片只提取 `game_read_api.rs::render_response` 实际输出的 `ReadError` component：在 Agent API 的 bootstrap 合同位置声明唯一 `ReadBootstrapError`，保留 `code: string`、`retryable: boolean` 的 JSON 字段与类型，handler 的正常错误与 response-limit 分支都构造它，再进入原响应序列化流程。名称用于区分已有通用游戏错误，不改变公开 JSON 字段；不新增错误枚举、HTTP 状态映射或默认重试。当前普通 429/503 为 retryable，`response_limit_exceeded` 即使返回 503 仍为 false；这一差异由 handler 的既有业务判定保留，DTO 不根据 status 自行猜测。`ReadInfo`、`ReadProjection` 和动态 `data` 留在原范围。

第二片才迁移该 component 的生成来源。复用 API 已有可选 `schema` / `schemars` 能力，在开发期导出上述真实 DTO，登记 Rust 根、schema feature、固定工具链/锁文件、输入闭包与输出；正常运行不引入生成依赖。`code` 非空、响应允许扩展及所用 Serde 表达须与当前 component 一致，profile 继续拥有路由、认证、状态、限制与业务收窄。迁移时把人工 OpenAPI 的这个 component 定义替换为明确受管的生成引用/装配结果，不留下两份可编辑结构真源；其他人工 profile 内容继续保留。现有生成器尚不支持这一输入，不能只加 derive 或把手写 schema 改名即宣称迁移完成。

以[真实 handler fixture 测试](../../../crates/oasis7_runtime_host/src/game_read_api_protocol_fixtures_tests.rs)、[提交的响应夹具](../../../crates/oasis7_agent_api/tests/fixtures/signed_read_bootstrap.json)和[实际 TS 消费样例](../../../crates/oasis7_agent_api/protocol_conformance/consumer.ts)为独立对照。先证明 DTO 提取前后的响应字节和判据保持，再验证生成组件、operation/status 关联和消费者。保留整个 bootstrap 的 DecimalU64 上界、缺省/null、未知字段和签名拒绝回归；不因本次 envelope 只有 string/bool 就删去整数防线。现有只读 `check`、完整集、冲突与中断检测一直保留；新输入未完整接通前，人工 OpenAPI 仍是生成器唯一输入，不能提前撤掉其漂移检查。

Bootstrap `ReadWorldViewRequest.fixed_commit` 可缺省或为 null，实际 handler 拒绝非 null 的历史读；嵌套未知请求字段由严格 parser/`serde_ignored` 拒绝。响应 `ReadInfo`/`ReadProjection`/`ReadError` 保留原 `additionalProperties=true`，不能把请求严格性扩大为所有响应禁止扩展。底层 World Service DTO 可以表达更宽范围，不能覆盖 profile 收窄。动态投影 `data` 只导出实际已说明的有界 JSON/`unknown`；签名 proof header 在首切片保持 opaque hex string，不附赠未经验证的 JS 签名或 codec。

生成器是独立开发工具，依赖轻量合同/profile 输入；普通运行包不反向依赖它，不在服务启动、请求处理或常规 `build.rs` 自动运行。未来 schema/TS derives 若使用可选 feature，默认关闭且不得进入未选择生成能力的 normal/build 图。具体工具包名属于实施选择，工具职责和以下操作合同必须保持。

<a id="module-error-boundary"></a>
### 4.5 模块内部与错误保真：Node 网络分类试点

Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164；承接 [REQ-RUST-004](rust-engineering-contracts.prd.md#req-rust-004)。

试点保护现有 `WorldError → NodeError::ReplicationNetwork → NetworkFailure → fallback` 路径。这里的 cause 指 `FailureCause` 等已有语义事实，不要求所有错误都包装成新的 `std::error::Error::source()` 链。不得把已完成的 `FormalReadError`、网络类型化与快照兼容迁移重新当作实施缺口；新增价值是明确内部边界并使回归容易定位。

| 局部责任与真实位置 | 允许依赖与行为 | 约束或准确例外 |
| --- | --- | --- |
| 事实合同：[Proto NetworkFailure](../../../crates/oasis7_proto/src/network_failure.rs) 与 [WorldError](../../../crates/oasis7_proto/src/world_error.rs) | 使用既有 origin、evidence、cause、requested_protocol 与 conservative 规则 | 诊断文本或远端自述不因转成 enum 就升级为本地观测；不重新定义重试/权限合同 |
| 输入适配：[network_bridge_error.rs](../../../crates/oasis7_node_network/src/network_bridge_error.rs) 的 `network_err_with_request_protocol` | 先取得结构化 facts，构造 typed Node error；保留原诊断供显示 | `render_network_error` 及诊断 detail helper 可以格式化/读取文本；不得让诊断格式覆盖已经取得的事实 |
| 策略：[network_error_classification.rs][r8] 的类别/协议谓词 | 经 `replication_network_failure` 取得事实；匹配原因、来源和精确请求协议；实际消费者为 `world_head_lookup_can_fallback` 及 [replication_probe_gate.rs](../../../crates/oasis7_node/src/replication_probe_gate.rs) 的 fallback/waitable 判定 | 不在这些谓词内重新读取或格式化错误文本作决策；保留当前函数接口，不为了规则增加 trait、动态 adapter 或额外分配 |
| 兼容：[network_error_legacy.rs][r11]、`persisted_network_reason` | 旧 `NodeError::Replication` 和持久 `blocked_reason` 经有界 adapter 解释；版本后缀保留原 snapshot 字段 | 恢复标为 `LegacyInterpretation`，坏后缀/冲突保守处理；这里的字符串解析/JSON 编码是允许的明确边界，不能全目录豁免新策略 |

拟登记的首条规则 `node-network-policy-facts` 只选择 `network_error_classification.rs` 内的 `replication_network_error_is_*`、`replication_network_error_mentions_protocol` 与 `replication_network_error_should_keep_timeout_over_provider_gap` 函数。禁止这些函数直接解构旧 `NodeError::Replication` 的诊断、调用 `replication_reason`/`diagnostic_source`，或把错误 `to_string`/`format!` 后用于分类；允许调用当前 typed 提取器和 facts 方法。`replication_network_failure` 中单一 legacy 入口、kind label、持久序列化、Net wrapper 和测试不是这些谓词，按上表保留，不以整个文件是否出现字符串作判断。改变函数范围或增加解释入口时同步规则与反例，不自动扫描所有相似命名代码。

真实反例是在超时谓词内改回 `err.to_string().contains("timed out")`：同一 typed Timeout 只改诊断文案就会改变 fallback，现有 typed failure 测试中的诊断变化和协议不匹配可检出。另核对 Rejected/Validation/Unknown、remote claim、publish 与坏持久后缀不被压成“可重试网络故障”；保留 `LegacyInterpretation` 的合法恢复正例。不要仅对错误 enum 做 equality 单测而跳过真实 `world_head_lookup_can_fallback`、provider-aware fallback 与 waitable 消费方。

检查只补 Cargo 图不能表达的部分。工程维护者拥有规则实现，Node/Net owner 拥有事实与决策语义；本试点不接管 Node capability 重构评估、玩家能力展示、完整 Node 架构或状态存储迁移。需要跨层 UI/Agent 映射的后续任务沿实际调用链独立验证，不能由本 Node 试点宣称覆盖。

## 5. 关键运行流程

<a id="workspace-migration-flow"></a>
### 5.1 Workspace 迁移与结构检查

1. 固定基线、候选、工具链和锁文件，列出受影响成员、依赖边与支持组合；读取真实 Cargo 元数据，不能因缺缓存而默认完成。
2. 将同义共性移入根配置，保留成员的 kind、target、optional、alias 和 features。比较基线/候选的 source/version/feature 图，差异按配置错误或独立功能变更处理。
3. 实施或调用架构边界检查时，先检查声明，再对每个选定 root/host/target/features 检查激活闭包。规则要求的未注册组合报告 `coverage_gap`；解析、离线缓存或工具链失败报告 `inspection_error`。
4. 输出完整范围与可定位违规路径，按现有 CI 选择规则运行受影响验证。未通过的配置不标记迁移完成；取消或失败只留下可审阅工作区差异，不自动改 lockfile 或放宽规则。

纯 Workspace 配置迁移完成配置等价验证与现有必要检查即可，不以新增架构检查器可用为前置。

<a id="generation-flow"></a>
### 5.2 协议生成、检查与中断

1. 选择显式 profile，校验输入根、协议版本、工具/锁定依赖、输出清单与适用配置；冻结输入 digest。默认不访问网络或远端 schema。
2. 在临时目录生成完整输出，检查可解析性、本地 `$ref`、唯一根、精确整数、排序、fixtures、大小与文件集合。首切片对影响导出根语义且无法支持的 OpenAPI/JSON Schema 构造或引用明确失败；custom serde、泛型与 Rust adapter 的支持验证仅在 profile 实际登记 Rust component 后适用，不将未实现的 Rust 导出记为通过。
3. `check` 比较临时结果与已提交产物，报告 `stale`、`missing`、`extra` 或 `invalid`，不改仓库文件。`write` 在发布前重核输入与输出 preimage，冲突则终止，不能覆盖并发人工修改。
4. `write` 只更新明确受管文件；各文件采用临时文件替换，产物 manifest 最后写入。多个文件 rename **不构成多文件原子事务**；检查与打包必须核对完整集合和 digest，混合 generation 不得发布。
5. 中断后不自动重试发布；保留错误和冲突定位。维护者在原输入上重新完整生成，或通过普通 Git 修改恢复已知完整版本，再运行只读检查。临时输出不成为消费者输入，人工 profile 不被覆盖或删除。

## 6. 接口与数据合同

<a id="build-input-qualification"></a>
### 构建输入与依赖资格

Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84、O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc。

目标设计要求 Cargo 与 Bazel 共用依赖资格判定。由构建入口提供实际消费的包、依赖种类、别名、目标、特性、来源、版本和校验依据，工具链提供 release 与 commit。解析清单结构，不能依赖行序、引号、注释或特定排版。锁文件存在合格版本不能证明消费者选中了它。多版本、替换、缺项或来源不明时须明确解析，无法确认则拒绝资格。

资格确认不替代运行时的布局与预算检查。协议解码、命令载荷与世界状态读取继续分别验证自身布局、精确计量及失败释放。每个消费者只接收其需要的结果，构建入口不得以固定成功值替代证据。使用等价清单、错误来源、特性漂移、工具链变化及预算边界用例核验。

<a id="trusted-local-architecture"></a>
### 5.3 可信局部架构核查

Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84。

完整声明检查及全部登记 profile 的依赖图始终执行。普通源码变化的必需编译集合为：可信 BASE 选择器从 base/source/tested（含实际 merge parents）归属及嵌入输入得到的直接受影响包，与每个 profile 的实际 Cargo 图相交的 root/profile；图包括 normal/build，测试配置另含 root dev，host build/proc-macro 与 target 条件及 features 由 Cargo 解析。编译选择使用未豁免的完整图，精确互操作允许关系只影响违规判定，不能使构建输入漏选。未选中编译明确报告 `not_required`，图通过与编译成功分别记录，不能声称执行过未选项。

[普通快速合同](../../testing/ci/ci-tiered-execution.design.md#pr-快速反馈与周期完整回归设计)可以显式调整编译分层。可信 scope 配置声明 `architecture_build_policy_version=1`，且完整计划是有效的 targeted inline、包含 baseline/Rust baseline/native 三个必需组、没有额外 WASM/Formal、测试政策迁移或必要加测例外时，选择器才可输出 `architecture.build_policy_version=1`、`build_policy=ordinary-targets`；当可信配置与固定 tested 源码均声明 `architecture_artifact_build_policy_version=1`，且完整计划是有效的 targeted 预编译产物普通快速合同（`ordinary_artifact_partition_version=1/2` 且 `ordinary_controls_in_rust_baseline_version=1`、无 Cargo manifest/lock/build script、生产 `#[cfg]` 或共享控制变动、无额外 Formal、`ordinary_full_fast_targets` 或非测试政策的必要加测例外）时，选择器在 `test_policy_changed=false` 下对无便携 WASM 闭包的纯 native 消费者计划输出 `build_policy_version=2`，对受可信 `oasis7_required_wasm_packages` 精确覆盖的便携 WASM 闭包或扩展消费者组输出 `build_policy_version=4`。全部普通直接 architecture 输入必须非空，并分别完整包含于对应模式的已验证快速 target owner 或 `oasis7_required_packages` 集合；`build_policy_version=5` 在 `test_policy_changed=false` 下要求直接普通输入本身不属于 `workspace_support` profile，并进一步允许直接输入同时包含仅因目录库扫描（`__library_readers__`）推断并入、自身包目录无直接改动、无任何反向 Cargo 消费者且非架构规则 root 的独立 `workspace_support` 工具 profile（该 profile 须在当轮 `workspace_support` 组真实执行）；`build_policy_version=6` 在保留 `v5` 不变以保证旧 tested 源码遇到未知版本平滑回退的前提下，将上述独立 `workspace_support` 推断读取器扩展至“已在当轮 `workspace_support` 执行，或在可信 `workspace_support_profile_paths` 拥有非空精确监视模式且全部比较路径零命中”，并允许仅含唯一 `test execution policy changed` 例外、`test_policy_paths` 全为 `.rs` 且经规划器与消费者对比较提交对双重词法与包内模块挂载链核验“全部改动文件均为非 `build.rs` 的 `.rs` 常规文件、改动 token 区间内外零非 `#[cfg(test)]` 的 `cfg`/`cfg_attr` 门控变动或包裹、到无 `required-features` 的包 target root 存在唯一无条件或仅 `#[cfg(test)]` 的静态 `mod` 挂载路径，且所属普通包已在当轮分片构建中展开 `test_tier_full`”的无条件测试/派生属性变更计划。混有 custody、直接 `workspace_support` profile、条件编译 `cfg` 特性/平台测试门控、平台或其他未被上述快速/独立工具合同承接的直接输入时，不启用 `ordinary-targets`。

可同时保留由这些直接普通输入自身领域归属或真实反向消费者产生的额外组（`v1/v2` 为反向消费者的 `consensus/distfs/net/node`，`v4` 扩展 `viewer_js_required/pixel_world_bridge/fleet_health`，`v5/v6` 再扩展 `workspace_support`，其中 `v5/v6` 的非 `workspace_support` 组允许包含具有该组可信归属的直接普通输入自身，`workspace_support` 则允许包含实际选入当轮 `workspace_support_profiles` 的推断独立工具 profile 与反向消费者，而未命中监视路径的 `v6` 推断读取器不强行唤醒 `workspace_support`）。选择器以 `architecture.consumer_groups` 记录额外组及对应的非空包集合；除 `v5/v6` 已核验的直接普通输入领域归属与当轮已选推断独立工具外，这些包须来自非直接输入的反向受影响集合，额外组也不能由路径规则直接命中或显式加测产生。最终组集合必须恰为三个必需组与已证明的额外组并集；没有额外组时不要求该字段。消费者从固定 `policy_sha` 的 scope 配置核对包到组的归属，并以实际 Cargo 依赖关系（及 `v5/v6` 相对 `architecture.base` 的路径边界）复核反向可达性；缺包、未知组、错误归属、空集合或不完整证明返回 `inspection_error`。额外消费者组仍真实执行并进入原结果汇总，不能用架构编译延期替代其行为测试。

对未进入 `ordinary-targets` 但同样满足干净 targeted 快速源码前提（可信配置与固定 tested 源码声明 `architecture_artifact_build_policy_version=1`、`ordinary_artifact_partition_version=2`、`ordinary_controls_in_rust_baseline_version=1`，包含 `rust_baseline` 且非空有效工作区输入，无 Cargo manifest/lock/build script、生产 `#[cfg]`、共享控制、Formal、`ordinary_full_fast_targets`、其他必要加测例外或 `registry_retirement_version`）的 `profile-matrix` 计划，选择器在 `test_policy_changed=false` 时输出 `architecture.test_profile_tiering_version=1`、`test_profile_tiering=defer-full-tests`；在满足与 `build_policy_version=6` 相同的双重词法及包内模块挂载链无条件测试变更证明的 `test_policy_changed=true` 计划下输出 `architecture.test_profile_tiering_version=2`、`test_profile_tiering=defer-full-tests`。该策略保留全部声明检查、全部登记 profile 的 Cargo 依赖图，以及受影响 root 的全部 `production`（含默认、`lightweight` 与便携/目标 `wasm*`）、`test_tier_required`/默认测试和直接输入 root 自身 `test-support` 的 `cargo check`，将 `mode=test` 中非直接输入下游消费者的 `test-support` 与 `test_tier_full` `--tests` 编译（以及 `v1` 全部 `test_tier_full`、`v2` 已由 `oasis7_required` 展开 `test_tier_full` 编译的普通直接输入 root 的 `test_tier_full`，同时对非普通直接输入 root 自身的 `test_tier_full` 在 `v2` 保持当轮执行）记为 `deferred_to_full`，交由 `periodic-full` / `candidate-full` 执行原命令。

消费者复用执行层对完整计划、精确目标及 source/tested 的校验。合法快速计划仍检查全部声明和全部登记 profile 的 Cargo 图；按 `ordinary-targets` 或 `defer-full-tests` 延期的 profile 改记 `deferred_to_full`，由 periodic-full/candidate-full 执行原命令。当轮必需 native/support 构建与真实测试、strict Clippy 继续验证计划中的全部目标，任一失败由原 required gate 阻断。此分工允许仅在上层消费者或全量测试/扩展 feature 中暴露的兼容编译错误由周期 full 发现，不声称无默认 feature 的 required 变体等价于 default/full/test-support/wasmtime/WASM 矩阵。

缺少或未知整数版本的编译分层能力时沿用既有编译选择；已知版本的非法字段、策略混用、缺失必需组、输入未覆盖或身份不符返回 `inspection_error`。脏工作区恢复完整编译矩阵，不能消费延期能力。full 与共享控制计划不产生该能力；完整入口实际执行全部原矩阵，不能以快速目标成功抵扣。`--graphs-only` 和 `--profile` 的原有缺口判定不受此能力影响。

Cargo manifest/lock/build script/toolchain、检查器/规则/profile 或 CI 控制变化，显式 full，以及可信计划缺失、旧版或已登记输入解析不确定时，执行完整登记编译矩阵。未登记路径仍由可信 scope 明确拒绝；full 或候选配置不能用于自行登记。候选图解析失败返回 inspection_error，不借缩小集合规避失败。可信 BASE 旧选择器没有局部字段时完整执行，待登记合入后才启用局部收益。排障 `--profile`/`--graphs-only` 仍产生 coverage_gap，不能代替可信必需集合。

报告包含可信输入集合、选择理由、实际图/编译项及两阶段耗时。profile 的整体状态汇总图违规与构建结果；构建成功不能覆盖闭包违规。协议 handler/fixture 的跨包 `workspace-support` 路径不进入 `ordinary-targets`，继续保留 `workspace_support` 执行与生产/必需测试架构检查，因为同时承担 Rust handler 与其他消费者回归，不仅是 TS 输入。

<a id="inspection-contract"></a>
### 6.1 检查输入、覆盖与结果

规则最小字段包括：稳定 rule key、上游 path/anchor、root package identity、禁止 package/source/version 条件、适用 kind、target/features、允许关系/精确例外、要求覆盖的组合。规则 revision 与工具版本用于复现；不新增任务身份。配置可集中维护，但每条语义只回链一个明确 owner，不能复制一份业务架构说明作第二真源。

支持组合从现有 manifest、平台合同和 CI 选择中承接，至少区分默认生产、轻量无默认 features、显式生产能力、`test_tier_required`、`test_tier_full` 和 `test-support`。`--all-features` 可能启用测试能力，不代表发行配置；不自动宣布所有 crate 支持 wasm。build host 与运行 target 分别记录；不适用组合带原合同依据，未验证组合不能改称不适用。

| 结果 | 判定 | 消费语义 |
| --- | --- | --- |
| `pass` | 指定规则与支持组合完整解析且无违规 | 只证明该范围；整体通过须所有必需组合通过且无缺口 |
| `violation` | 已证明禁入关系可达或直接声明违规 | 定位规则、root、禁止对象及依赖路径，返回非零 |
| `inspection_error` | 元数据、工具链、输入或缓存使检查未完成 | 不能变成 pass；修复环境/输入后重跑，返回非零 |
| `coverage_gap` | 必需组合未注册、未检查或检查范围不足 | 明示缺口；正式启用后的必需检查返回非零 |
| `deferred_to_full` | 可信普通快速合同明确将该 profile 的额外编译安排到完整层 | 仅用于 build 视图，记录 profile、分层依据与承接入口；不表示编译成功或平台不适用，图违规仍失败 |

每项诊断包含 source HEAD、lockfile digest、规则/工具版本、实际命令、root、host/target、features、edge kind、声明位置、上游条款和采用的例外；违规给出最短或足以定位的具体路径。不把完整巨大 cargo tree 当唯一诊断，不在报告中写凭据。声明检查通过与解析闭包通过分别呈现。

<a id="source-rule-enforcement"></a>
#### 源级规则的级别、能力限制与接线

Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164。

`oasis7-ci check-graph --architecture-rules`（[`arch_check.rs`][r14]，承接已退役的旧 `cargo-dev-architecture.py`）在 Cargo 声明/图与编译检查之外，已通过 `source_rules` 扩展复用 [`rust_lexer.rs`](../../../tools/oasis7-ci/src/rust_lexer.rs)（与原生选测规划器 [`plan_projection.rs`](../../../tools/oasis7-ci/src/plan_projection.rs) / [`planner_cache_dedup.rs`](../../../tools/oasis7-ci/src/planner_cache_dedup.rs) 共用词法分词能力，能区分注释、字符串和括号，不是 Rust 类型解析器）落地首条源级规则 `node-network-policy-facts`。规则登记精确文件/函数、禁止语法、允许入口、依据与 owner；测试夹具和注释/字符串字面量不会被误判为调用。

| 阶段/级别 | 执行与结果 | 是否阻断 |
| --- | --- | --- |
| 当前文档方案 | 只说明目标和验收，无新源级命令或规则执行 | 不新增门禁 |
| 实现评估 / warning | 在限定范围运行并报告命中、误报、遗留例外及未覆盖项；warning 保持独立诊断级别 | 仅该 warning 不使 required 失败；不借现有 Clippy `-D warnings` 暗中升级另一工具的结果 |
| 经验证的首条规则 / error | Node 当前选定谓词没有需保留的文本分类；真实正反例、例外及输入解析通过后，按现有 CI 变更接入实际选中的检查 | 只有接线生效的范围内，违规与 `inspection_error`、必需覆盖缺口才返回非零并由原 required 汇总阻断 |

增量按已登记边界整段核查，不只扫描改动行；旧文本 adapter 的稳定允许范围不是“待修违规”。其他发现先记录 warning 或未覆盖，不借试点全仓清债；临时例外应指向具体符号/用途/owner 与重新判断触发，不能 blanket allow。源级结果与 Cargo 图、行为回归分开呈现。

词法匹配不能证明所有别名、宏展开、跨函数数据流或任意 feature 组合的语义。规则实现必须给出实际支持语法；注册文件/函数消失、重复或无法解析属于检查不完整，不能静默少扫。依赖未支持宏展开才能判断的注册边界报告覆盖缺口；未登记间接 helper 的文本传播仍需行为测试与代码审阅，不宣称全程序证明。首次接入复用[现有 scope/汇总验收][r36]，核对源文件、规则、词法 helper 和反例路径都能选择真实执行；尚未生效的候选检查不能自行替代已有门禁。

<a id="artifact-contract"></a>
### 6.2 Profile 与受管产物

每个 profile 登记名称、唯一权威输入、导出根及具体泛型实例、target/features、API/schema/协议版本、生成配置和格式版本、生成工具/依赖锁、受管文件相对路径。profile 不以 Cargo 包版本替代 wire 版本；`UnsupportedWireVariant` 等不可构造分支必须表达为不可构造，不降级为任意值。

首切片每个 profile 一个受管目录，输出集合至少为 `types.ts`、`schema.json` 和 `manifest.json`；确需拆分 schema 时由清单穷举。首切片的[生成器与 profile][r9]及 `generated/` 受管目录位于 `crates/oasis7_agent_api/protocol_codegen/`，由既有 Cargo owner 覆盖；[独立 TS 消费样例](../../../crates/oasis7_agent_api/protocol_conformance/README.md)与生成工具分开维护。新增 profile 仍按[CI 接入约束](#runtime-constraints)核对可信路径归属。手工 OpenAPI 与受管目录分开，所有生成文件标明编辑入口。人工消费者、overlay 和 golden fixtures 不被写模式删除。

Manifest 至少包含格式版本、profile、wire 版本、导出根、相关输入的相对路径与内容摘要、生成工具/配置/锁定依赖摘要及各输出摘要；摘要算法固定为 SHA-256，manifest 不把自身摘要纳入递归计算。生成字节采用 UTF-8/LF、固定排序、稳定命名和确定的格式化工具，不含时间戳、绝对路径或整仓 HEAD。实际执行的源码 SHA 与环境留在 CI/PR 证据，不能让无关文档提交造成协议重生成。

输入摘要只覆盖实际影响该 profile 的输入。首切片覆盖人工 OpenAPI、生成配置/工具与锁定依赖；Rust components 成为输入后再纳入相关源码/Serde 属性及其传递输入。真实 handler/codec 测试负责发现源 profile 与运行行为不一致，不能用输入摘要代替它。修改生成器、工具链或相关依赖后重新验证确定性。

最小操作接口为 `write(profile, output_dir)` 和 `check(profile, output_dir)`，都接受显式支持配置并返回结果摘要与非零失败；可使用 CLI 包装。`check` 只读已有产物，写模式受管路径必须在仓库内，不跟随 symlink 越界，不允许清空未知目录。默认运行不触网；确需安装依赖由正常开发环境准备，失败不得静默改用未锁定工具。

<a id="wire-preservation"></a>
### 6.3 Wire、整数与兼容保持

Trace refs: O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b、O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；承接[API wire 一致性][r28]与[安全调用][r31]，不代替完整产品验收。

| 合同 | 必须保持 | 生成/消费约束 |
| --- | --- | --- |
| `DecimalU64` | [现有实现][r13]始终 `serialize_str`，包含 CBOR；只接受规范十进制字符串 | TS 可用 branded string，但仍需运行时验证；拒绝前导零、符号、数值 JSON、越界值，不能优化成 CBOR integer |
| Bootstrap 投影 | `world_binding`、`data` 内 i64/u64 递归转字符串，顶层 API revision 保持整数；任务控制中原 `u32` schema revision 也按投影转为字符串 | 不直接把原 `GameTaskControlV1` 的序列化当作 `TaskControlBootstrap`；以真实响应 fixtures 检验 |
| World Service | 裸 `u64`、签名 proof 内 decoded JSON 保持现有 numeric wire | 不默认把裸 u64 生成为可无损使用的 JS `number`；未有 lossless codec/golden 时保持 schema 描述或 opaque proof，不发布可调用签名 SDK |
| 精确 schema 数值 | `u64::MAX` 等边界不能在生成过程中被舍入 | 使用能保持 u64 的 Rust 解析或等效精确整数处理；不能普通 JS `JSON.parse` 后再 stringify 精确边界 |
| 字段与枚举 | `rename`、tag、flatten、default、skip、缺失/null、未知字段/状态处理均保持所属 profile | 不从 Rust `Option` 简化推出“总可省略”；不认识的 custom serde 使用显式 adapter 与 fixture，否则失败 |
| 签名与摘要 | World Service canonical CBOR 的 domain/value 结构、cognition digest、projection canonical JSON 各有原 owner | 不互换 JSON/CBOR canonicalizer，不改 domain、字段表示或原始投影；先验证完整值，再投影窄类型 |

人工 OpenAPI 的 `DecimalU64` 使用标准 JSON Schema pattern 表达规范十进制及精确上界，已知 task-control、GoalReference 和 ExecutorBinding 字段引用同一约束并保留正整数等局部收窄。生成器不从 description 猜测范围，也不维护第二份上界；动态 unknown JSON 不据此推断类型。生成 schema 和 TS 校验须接受 `u64::MAX`、拒绝其加一，并以原 codec/golden 独立核对。相对于原来的 pattern/20 位长度规则，这是机器接受范围的收窄，read schema revision 从 4 升到 5，API revision 保持 1；Rust JSON/CBOR codec 和五条 GET 不变。声明只接受 schema revision 4 的旧消费者应明确拒绝 revision 5，升级后重新验证；本次首次建立 TS 基线，没有旧 TS 版本可执行双向矩阵。

签名与规范编码依据为 [World Service authority](../../../crates/oasis7_client_api/src/world_service/authority.rs)、[canonical CBOR](../../../crates/oasis7_wasm_abi/src/canonical_cbor.rs) 和[投影承诺](../../../crates/oasis7_client_api/src/formal_projection.rs)。生成物只描述合同，不重新实现权限或世界规则。新增字段/枚举并不天然兼容，严格未知字段、版本协商和签名域均须双向验证。

## 7. 状态、事务与持久化

Workspace 和规则的长期状态由 Git 中的 manifest、锁文件、规则配置及原专业合同拥有；一次检查只产生其实际配置的结果。`pass` 不是功能发布、世界提交或历史覆盖证明。进度、失败与实际验证版本记录在 PR/CI，不在正文创建任务状态机。

生成过程具有“输入已核对 → 临时集已生成 → 完整集已验证 → 工作区已更新”的局部状态。只有完整 manifest 与全部文件摘要一致时，该工作区集合才可进入打包；只有正常 Git 提交后才形成可复现的仓库版本，提交不等于对外发布。输入或输出 preimage 变化使本次写入冲突，不重放旧输入覆盖新内容。同一输出目录不允许并发写入；实现使用互斥写入和最后的 preimage 重核，失去互斥或出现冲突即终止。

失败前尚未发布的临时集可删除；多文件更新中断可能留下不完整工作区，不能声称旧工作区字节天然保持。已提交版本仍可通过 Git 恢复；只读检查必须识别缺文件、混合摘要和未完成 manifest。需要运行期多文件原子切换的未来消费者必须采用完整不可变 bundle 与单点激活，不能依赖当前逐文件替换。

世界事务、任务控制、快照、journal、回执和客户端原操作恢复不由此工具持久化或修改，其 authority 继续是 [Runtime][r1] 与[客户端恢复合同](../../world-simulator/llm/agent-game-client-boundary.design.md#des-agc-004)。本设计不会把生成/检查成功映射为这些运行状态。

<a id="runtime-constraints"></a>
## 8. 部署、安全与运行约束

工具在本地开发或既有 CI 的最小权限环境运行，只读取受检仓库、锁定依赖与显式配置，不需要服务凭据、签名私钥、玩家资料或真实世界目录。fixture 使用公开测试向量；错误诊断不打印 proof、密钥或私有目标。检查模式不写源码或产物，写模式仅修改已登记文件，拒绝越出仓库、路径穿越和 symlink 重定向。

不创建在线生成服务，不在 Runtime/Viewer 请求热路径执行 Cargo、schema 导出或网络下载。现有 bundled OpenAPI 与 `include_str!` 可继续使用稳定路径；运行包消费已提交或已打包的完整产物，不要求运行机器有仓库或生成器。工具解析/schema 处理必须有显式容量、递归和超时边界，失败返回检查不完整，不静默输出宽泛类型。

Bootstrap 仍只开放其实际 GET profile；生成 TS 不授予连接身份、Agent 资格、委托或世界写权，不修改原请求标识、重试、签名域和未知结果处理。授权、幂等及恢复的产品义务继续按 [REQ-EXT-013][r31] 与[接口认证设计](../../world-simulator/llm/external-agent-game-api.design.md#api-auth)验证。

CI 接入复用现有 [scope 选择](../../../scripts/ci-required-scope.json) 和 [required/full 入口][r15]。新增工具、规则、相关 Cargo/lock/toolchain、profile、生成物与 TS 消费样例应有准确触发关系，包含检查器自身和反例；共享控制变化继续遵循原扩大覆盖规则。普通文档修改仍按现行 scope 处理。采用本设计不自动新增 required check 名称、放宽门禁或改变合入权限。

首次接入先以当前可信基线核对上述路径归属。已有 Cargo owner 或可信 scope 规则覆盖的路径可在正常实施 PR 中接入；确需新增未登记独立路径时，依现行[未登记路径合同](../../testing/ci/ci-tiered-execution.design.md#ci-unknown-inputs-design)先合入规则/验证入口登记，再提交使用该路径的实现。候选自登记、混合共享控制变更或全量请求不能替代可信基线登记，不得改用候选选择器绕过。此条件不要求所有切片机械拆分 PR，CI 控制变更仍按现行规范独立评审。

## 9. 质量与容量

| 场景 | 环境、规模与资源 | 预期响应 | 指标/阈值来源 | 验证入口 | 当前范围 |
| --- | --- | --- | --- | --- | --- |
| 配置归一 | 固定 Rust/lock，受影响 root、真实 native/wasm 与 feature 组合 | package/source/version/feature/kind 语义一致 | [AC-RUST-001](rust-engineering-contracts.prd.md#ac-rust-001) 的零非预期差异 | 基线/候选 metadata 与 feature 图比较、受影响构建 | 实施后验证；本设计不报告性能收益 |
| 边界检查 | 首批规则、声明全集及登记支持组合；host/target 分开 | 正例通过，直接/间接/build/alias/平台反例命中 | [AC-RUST-002](rust-engineering-contracts.prd.md#ac-rust-002)，所有必需组合无缺口 | RG-A01～RG-A04 | 首版已接入；范围与缺口按候选 JSON/CI 核验 |
| 生成确定性 | 相同输入、锁定工具，不同临时路径/工作区；首切片全产物 | 输出集合、内容和摘要相同，check 无工作区写入 | [AC-RUST-003](rust-engineering-contracts.prd.md#ac-rust-003)，字节差异为零 | RG-P01、RG-P02 | 首版已实施确定性与故障回归；运行结果留 PR/CI |
| 数值与严格 wire | `0`、`2^53-1`、`2^53`、`u64::MAX`、越界/非规范输入、null/缺省 | 精确保持既有编码与拒绝语义 | 原 wire 与 profile；不得由生成器扩宽 | RG-P03、现有 codec/handler tests | 已有 TS/真实 handler 验证；不代表未登记 profile |
| 容量与故障 | profile 明确登记输入/输出字节、schema 深度、根数量与执行超时上限；上限内最大样例及超限/中断注入 | 有界完成或明确失败，禁止部分集发布 | 实施 owner 以实际 profile 和 CI 资源确定有限上限；首版启用前必须填写并测试 | RG-P02；临时目录/冲突故障注入 | 不虚设无基线吞吐或耗时目标 |

检查开销先记录固定环境的实际耗时、峰值内存与输入规模，必要时再建立回归阈值。配置集中或 crate 分层不直接证明编译变快；如主张收益，沿用现有编译测量方法，固定 toolchain/profile/features/jobs/target/缓存条件分别测量。

<a id="migration-rollback"></a>
## 10. 兼容、迁移与回滚

Workspace 归一、边界检查与 Bootstrap 产物可独立或并行推进；下列条目描述各方向内部的迁移与启用步骤，不建立三项之间的串行前置。检查器须同时支持显式与 workspace 继承声明；协议生成不依赖全仓配置归一。只有具体输入依赖或既有 CI 首次路径登记产生先后关系，不要求新的任务身份或一次完成全仓治理：

1. **同义配置与共性 lint**：成员/依赖迁移和已采纳 lint 继承分别满足其等价与诊断验证后纳入所选切片，不互设前置。保持工具链、resolver、profiles、patch、依赖来源与有效 feature 不变，同步维护受影响的 manifest 消费者；未迁移成员继续显式声明。回滚该切片只恢复配置和对应工具/规则，不夹带协议变化。
2. **结构规则与覆盖**：先实现声明/解析视图、正反例和机器诊断，在开发环境核对真实支持组合与现有合法关系。覆盖未完成的部分保持明确未启用；完成后通过正常 CI 变更接入。新规则达到原 Launcher 检查的实际覆盖并保留其反例前，不移除旧检查；遇到误报应修正规则/解析或撤回新接线，不能放宽上游架构。
3. **Bootstrap 产物**：保留并补齐人工 OpenAPI 的机器约束，增加受管 TS/schema/manifest 与只读漂移检查，接入前述 TS 协议一致性样例的编译及运行时校验。首切片不替换现有 signer/codec；只有完整集合通过才可打包。工具回滚恢复上一已知完整生成集合与匹配的生成配置。
4. **按需求扩展**：只有明确跨语言消费者时才提取 handler 使用的唯一 typed DTO 或登记新的具体 Rust profile。先保持 golden wire，再迁移 component 来源；生产包默认不引入生成工具依赖。不同 target/features 若改变 wire，必须成为显式命名 profile，不能随生成机器改变输出。

新增边界按两个独立方向沿[小而完整的 PR](../workflow/source-of-truth.md#small-complete-pr)交付：无外部任务等待且整体在 30 个代码文件建议内时，同一方向的规则/DTO、消费者接线与必要回归默认在同一 PR 连续收口；仅在解除真实下游阻塞、整体明显超限或需首次登记 CI 路径时分步交付（源级方向先交付精确规则、真实语法反例与已有 Node 消费回归，再完成实际 scope/required 接线，若不能独立正确则同片交付；协议方向先交付真实 handler 使用的 `ReadBootstrapError` 和不变 fixtures，再接 Rust component 输入及同一 TS 消费者，不得留下仅供未来生成使用的空 DTO）。每片固定依赖版本、共享文件写入者和受影响验收。文档 PR 仅交付设计，实施、接线与最终组合验收继续保留在原 Issue，按现有五类合同转代码任务；不以设计完成关闭实施义务。

生成漂移、协议兼容和部署版本是不同维度。纯产物修正不自动增加 API revision；实际 wire 变化按原接口 owner 的版本协商、旧读新/新读旧、未知枚举和签名兼容合同处理。增字段不被自动认定为兼容，也不把 Cargo package 版本当 API 版本。

本专题的首切片不迁移世界数据或持久化格式，回滚不需要世界状态回退。后续真实协议变化若已被外部消费者或持久数据采用，不能以回滚生成文件恢复兼容；必须按原协议/存储 owner 处理旧消费者与旧数据，再决定可回退范围。已经发布的产物不可通过改写 Git 历史撤销。

## 11. 验证设计与可追溯性

下表是稳定验收设计，`RG-*` 为本专题场景标识，不表示同名测试已存在。实施 PR 必须给出实际测试路径、候选提交、支持配置、执行环境与结果；现有测试文件只证明其原范围。文档 PR 只做文档检查和语义审阅，不宣称以下实现验证已运行。

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-3dae99ae-2b00-4ba4-b5fd-4311965733cf；[AC-RUST-001](rust-engineering-contracts.prd.md#ac-rust-001) | [Workspace 合同][r16] | 归一不改变本次受影响配置语义 | [Workspace 等价验证](rust-engineering-contracts.manual.md#workspace-equivalence)；RG-W01（实施后执行）：固定基线/候选与工具链，生产/测试使用分开的 kind、实际 root/target/features 与真实目标构建核对；覆盖变更涉及的 native/wasm 和 required/full | 实施 PR 的逐配置差异、完整命令与真实 CI | lockfile 无 diff、单次 metadata 或显示过滤不证明所有编译单元或性能 |
| Trace refs: O7-REQ-3dae99ae-2b00-4ba4-b5fd-4311965733cf；[AC-RUST-001](rust-engineering-contracts.prd.md#ac-rust-001) | [Lint 继承][r17] | 共性规则可继承，例外与告警升级范围明确 | [Lint 验证](rust-engineering-contracts.manual.md#workspace-lints)；RG-W02（实施后执行）：核对已迁移成员、相同 target/features 的本地/CI 诊断和测试局部例外 | 实施 PR 的规则选择、诊断和定向结果 | 不把普通 clippy 视为全 CI，不要求无关成员迁移 |
| Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；[AC-RUST-002](rust-engineering-contracts.prd.md#ac-rust-002) | [架构规则][r18] | 直接、间接、host build、alias 与 feature/target 不能绕过 | [架构正反例][r37]；RG-A01（检查器实施后执行）：真实最小 Cargo workspace 注入 normal/中转/build/optional、Windows/wasm、别名与继承边，固定 Cargo 实际解析 | 检查器真实解析测试与候选 CI artifact | fake Cargo 参数测试不证明实际图；未支持组合单列缺口 |
| Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；[AC-RUST-002](rust-engineering-contracts.prd.md#ac-rust-002) | [方向矩阵][r19] | 合法组合通过，测试互操作不放行生产 | [方向与例外验证][r37]；RG-A02（实施后执行）：核对 Projection/Service/Provider 合法边；Protocol Tools dev 通过而同边 normal 失败；production/test-support 分开 | 规则正反例与真实候选报告 | 不证明服务授权或真实 Runtime 互操作行为 |
| Trace refs: O7-REQ-f2a285fe-6e46-4b51-aea7-3ba32e06cf84；[AC-RUST-002](rust-engineering-contracts.prd.md#ac-rust-002) | [检查合同][r20] | 不完整检查不能通过；CI 覆盖工具自身和输入 | [检查覆盖与接线验证][r36]；RG-A03/A04（实施后执行）：注入缺 lock/root、解析失败和覆盖缺口，验证非零状态及 scope/required 接线 | 负例、selector/gate 测试与实际检查记录 | 接线 fixture 不代替真实依赖图 |
| Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164；[AC-RUST-004](rust-engineering-contracts.prd.md#ac-rust-004) | [模块内部与错误保真][r21] | typed facts 到实际 fallback 保真，诊断变化不影响策略，合法 legacy 例外保留 | [源级与错误验证][r38]；RG-S02：复用诊断变体、协议/来源冲突、坏快照及实际消费者回归，按缺口补断言 | 实施 PR 的 Node 真实回归与候选结果 | 不重做类型化，不证明线上恢复或玩家展示 |
| Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164；[AC-RUST-004](rust-engineering-contracts.prd.md#ac-rust-004) | [源级检查接线][r22] | 支持语法、准确例外、诊断级别及实际执行匹配 | [源级与错误验证][r38]；RG-S01（检查实施后执行）：真实函数违规、注释字符串正例、未解析/缺失范围及 warning/error 接线 | 实施 PR 的源码诊断、scope/required 结果 | 当前无源级门禁；词法扫描不证明全程序或全部宏/别名 |
| Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9；[AC-RUST-005](rust-engineering-contracts.prd.md#ac-rust-005) | [编译拓扑与领域 crate 边界][r23] | 新成员无环且已登记，真实消费者切换，facade 退役，收益同配置可复核 | [编译拓扑验证](rust-engineering-contracts.manual.md#compile-topology-regressions)；RG-T01（试点实施后执行）：边界反例、登记与 scope 选择、消费者导入对账、同配置前后 Unit Profiler/`--timings` 样本 | 试点 PR 的依赖图、检查器反例、候选 CI 与 #8416 测量记录 | 不证明运行时权限、恢复或世界结果；样本不足时不外推分钟级收益 |
| Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9；[AC-RUST-005](rust-engineering-contracts.prd.md#ac-rust-005) | [跨 Invocation 第三方 Feature 下界][r24] | L0 零膨胀下界、`wasm32` 与 native-only 隔离、host `[build-dependencies]` 不改 `build.rs`、独立锁文件同步 | [跨 Invocation 指纹防回退][r39]；RG-F01：`.fingerprint` 哈希对比、43 独立 lockfile、native/`wasm32` 架构图、`Rust Full` 7 大 L0–L1 单次编译监控 | PR #8847/#8889、`Rust Full 48250150053`（`16260607178`）与 #8828 实测记录 | 不覆盖有意保留的 `test-support`/`wasmtime`/`libp2p`/重型 TLS 隔离边界 |
| Trace refs: O7-REQ-eaf51cf7-40fa-4d38-b771-5653c499ac59；[AC-RUST-006](rust-engineering-contracts.prd.md#ac-rust-006) | [Workspace 五层依赖拓扑][r42] | 全成员纳入 `L0–L4` 单向净室拓扑与 `L0–L3` 切片环映射，根目录零 `vendor-*` 残留，禁止回拉已退役 `oasis7` 伞包 | 架构契约、来源 provenance 与三层环映射回归：[架构检查契约单测][r44]、[libp2p 与补丁来源单测](../../../scripts/tests/libp2p-security-source.test.py)、[三层全景报表环映射单测](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py) | `cargo-dev-architecture.json` 门禁输出、三层报表 `unmapped_crates=0` 与候选 CI | 层号与环映射合规不替代具体业务协议或运行时行为测试 |
| Trace refs: O7-REQ-8a496546-e2ce-49b0-95d9-271a52ac4a0a；[AC-RUST-007](rust-engineering-contracts.prd.md#ac-rust-007) | [Feature 事实与代际合同][r43] | 离线锁定比对 workspace feature 清单，阻断无受信 `pending` 授权的新增 feature 或 `optional` 内部边，同步独立工具锁文件 | Feature 策略契约与独立锁文件回归：[Feature Policy 契约单测][r45]、[独立工具锁文件单测](../../../scripts/tests/check-standalone-tool-lockfiles.test.sh)、[RG-F01][r39] | `oasis7-ci check-graph` 门禁记录、锁文件校验输出与候选 CI | 清单无新增不证明各已有 feature 组合下的业务语义正确 |
| [Runtime 状态与投影边界][r1] | [方向矩阵][r19] | 下层状态、投影与 Runtime 保持原依赖方向 | [架构 owner 复核][r37]；RG-A02：对候选 rule 逐行核对专业合同、实际 manifest、测试归属和支持组合，审阅误报/漏报反例 | 实施 PR 的 Runtime owner 审阅与规则 diff | 不证明 patch 权限、snapshot 恢复资格或重编收益 |
| [宿主与轻量入口][r6] | [方向矩阵][r19] | 宿主职责与生产/测试例外的范围准确 | [轻量与宿主例外复核][r37]；RG-A02：核对 Launcher、Protocol Tools、Client CLI、Provider tools 的生产/测试图，保留原 Launcher 版本限定 | 实施 PR 的接口/宿主 owner 审阅及依赖报告 | 不声称所有 CLI 都无世界依赖或所有 target 已覆盖 |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[共享客户端要求][r25] | [方向矩阵][r19] | Game Client/Harness 隔离，真实世界测试留在适当 owner | [客户端隔离验证][r37]；RG-A02：按真实 manifest/target/features 构建 SDK/Harness，核对无世界/Viewer 回流和 backend dev 绕路 | 实际构建/边界报告与代码审阅 | 不证明完整内外执行方等价、玩法闭环或全部平台 |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[共享客户端要求][r25] | [协议权威][r26] | 共享 wire 唯一声明，未来 typed component 参与真实 handler | [共享 wire 所有权验证][r40]；RG-P04：核对 DTO/codec 来源、兼容再导出和真实调用点，拒绝只为 schema 复制的镜像类型 | 实施 PR 的源定义/消费者 diff 与相关 golden | 静态复用不证明全部业务行为等价 |
| Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；[AC-RUST-003](rust-engineering-contracts.prd.md#ac-rust-003) | [产物合同][r27] | 可重现、check 只读、完整集合与失败恢复 | [产物生成验证][r41]；RG-P01/P02（生成器实施后执行）：两临时路径比较全字节；增删改、输入冲突、中断、symlink、未知 serde/ref 与容量边界，核对人工源和混合集保护 | 生成器测试、manifest/diff、候选 CI 与首次 scope 接线 | 不证明 wire 兼容、服务可用或多文件原子发布 |
| Trace refs: O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b；[游戏 API 要求][r28] | [协议权威][r26] | Bootstrap 类型、版本、数值与实际服务响应一致 | [Bootstrap 一致性验证](rust-engineering-contracts.manual.md#bootstrap-conformance)；RG-P03：复用现有 game_wire/handler tests，验证五 GET、revision/limits、fixed_commit、未知字段与递归投影；真实 TS 消费者编译和正负响应校验 | profile fixtures、消费者测试与候选 CI | TS 编译不证明网络可信；首切片不证明完整 Game API |
| Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；[AC-RUST-003](rust-engineering-contracts.prd.md#ac-rust-003) | [Wire 保持][r29] | 原 JSON/CBOR、字段缺省和签名字节保持 | [Wire 兼容验证][r40]；RG-P04：按受影响 profile 运行原 wire/World Service/signing fixtures，覆盖数值边界、旧读新/新读旧和生成表达；未触及 profile 不扩写覆盖 | 固定 golden 字节、消费者版本与真实测试结果 | schema diff 不证明签名/权限，未有 codec 不声明跨语言签名 |
| Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；[AC-RUST-003](rust-engineering-contracts.prd.md#ac-rust-003) | [真实 DTO 增量][r30] | ReadError 唯一结构参与实际 handler，再迁移 component 来源，保留 503 的不同 retryable 语义 | [真实 DTO 迁移验证](rust-engineering-contracts.manual.md#real-dto-regressions)；RG-P06（实施后执行）：提取前后字节/consumer 比较、错误 schema 反例、只读 drift 与完整集检查 | 固定 handler fixtures、Rust/TS 消费者及生成器结果 | 尚未提取/接入 Rust 根，不代表完整游戏 API、世界 schema 或 JS 签名能力 |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[安全调用要求][r31] | [运行约束][r32] | 生成与消费者不改变 parser、认证和原操作恢复 | [安全语义保持验证](rust-engineering-contracts.manual.md#security-preservation)；RG-P05：复用真实 handler 重复 key、未知字段、深度/字节、历史读和签名负例；触及请求/重试时验证原标识、未知结果与拒绝语义 | 接口/客户端实施 PR 的定向行为测试与审阅 | 不由生成成功推导全部鉴权、远程恢复或世界最终性 |

设计/导航变更使用现有 `scripts/doc-governance-check.sh` 与 `git diff --check`，并人工复核 authority、相对路径/anchor、状态措辞和例外范围。实现变化复用仓库现有 required/full 选择，不把文档检查、fixture 或局部编译扩写为端到端交付证据。

## 12. 决策、长期风险与未决问题

| 决策 | 选择与理由 | 代价、owner 与重新判断触发 |
| --- | --- | --- |
| 共性集中，差异显式 | 只迁移可证明同义的配置，保留独立版本与 feature/target；避免一次全仓功能变化 | 过渡期仍有显式声明；engineering/crate owner 在实际触达或工具链变化时复核 |
| 原合同驱动结构规则 | 声明检查加真实支持组合，保留服务复用与 dev 互操作；不采用统一层级禁入 | 需要维护覆盖和反例；模块 owner 改变边界或支持矩阵时同步复核 |
| Bootstrap profile 先行 | 当前 OpenAPI 拥有真实 HTTP 收窄与动态 envelope；先派生 TS/schema，未来再迁移唯一 typed component | 暂保留人工 OpenAPI 与 handler 的一致性测试；接口 owner 在真实消费者需要复用时决定组件提取 |
| 生成与运行分离 | 开发期工具、显式 profile、提交完整产物，运行时无生成依赖 | 增加开发期工具维护；engineering 与接口 owner 在新增 profile/consumer 时评估输入闭包和依赖成本 |
| 三类证据独立 | 漂移、wire/兼容、服务语义分别验证，禁止以一种成功代替其他 | 测试按受影响合同选择；协议 owner 在编码/消费者变更时复核兼容方向 |

首个 HTTP profile 使用独立 Python 3.12 标准库工具，生成/check 入口及冲突恢复见[生成器说明][r9]；导出根、有限容量/深度/超时及目标配置由 [profile.json](../../../crates/oasis7_agent_api/protocol_codegen/profile.json)登记，实际输入与输出摘要归生成 manifest。TS 消费者使用独立锁定的 TypeScript/Ajv 工具，验证方法见[手册][r41]。本节采纳这些稳定入口与职责，不代签一次运行或部署结果；未登记的 Rust components、Viewer/World Service 导出根仍不属于首版承诺。

长期风险包括规则漂移、feature 合并造成误报、custom serde 与 schema 不一致、精确整数在 JS 处理中丢失，以及严格消费者拒绝新增字段。对应控制是原 owner 的单一依据、按真实配置解析、显式 adapter/fixture、lossless 边界和双向兼容验证；无法证明的部分继续显示缺口，不降级为静默成功。

### 参考与适用边界

设计借鉴 [openai/codex@d6817454d76885e9d0e118bbf82e507aed6f715a](https://github.com/openai/codex/tree/d6817454d76885e9d0e118bbf82e507aed6f715a) 的 [workspace 共性](https://github.com/openai/codex/blob/d6817454d76885e9d0e118bbf82e507aed6f715a/codex-rs/Cargo.toml)、[manifest 检查](https://github.com/openai/codex/blob/d6817454d76885e9d0e118bbf82e507aed6f715a/.github/scripts/verify_cargo_workspace_manifests.py)、[TUI/Core 边界检查](https://github.com/openai/codex/blob/d6817454d76885e9d0e118bbf82e507aed6f715a/.github/scripts/verify_tui_core_boundary.py) 和 [app-server-protocol](https://github.com/openai/codex/tree/d6817454d76885e9d0e118bbf82e507aed6f715a/codex-rs/app-server-protocol) 的协议产物实践。采纳的是共性配置、可执行边界与可重现产物的方法；具体依赖、profile、版本、测试和合入条件以上述 oasis7 主责合同为准。

模块内部和协议增量参考 [Macro 固定版本的 Rust 边界规则](https://github.com/macro-inc/macro/blob/7d9c4968f4dbf841b200f4eb958f4a0d276ba47c/.agents/rules/rust/architecture.md)、[上游错误分类](https://github.com/macro-inc/macro/blob/7d9c4968f4dbf841b200f4eb958f4a0d276ba47c/crates/upstream_error/src/lib.rs)和[真实协议类型导出](https://github.com/macro-inc/macro/blob/7d9c4968f4dbf841b200f4eb958f4a0d276ba47c/crates/agent_runtime_protocol/src/bin/export_types.rs)。其部分规则仅为 warning；本设计借鉴有界检查和唯一类型输入，不照搬 HTTP 状态、目录模板、ast-grep 或 Specta 依赖，也不由外部规则存在推断本仓已启用。


### 公共Windows私有namespace兼容边界

`oasis7_private_fs::windows`完整提供创建时SID/protected DACL、held/named完整24B身份、祖先保活、有界资源及Data/Lease共享角色；文件不得裸逃逸。SecurityFacts为held安全描述符事实，客户端秘密政策由其真实消费者判定，未知ACE拒绝。namespace确认仅为local ProcessCrash，真实file flush不冒目录fsync。

旧顶层API、Unix std File行为及Windows Unsupported不变。公共后端先供ClientStorage实际OS入口消费；IWS预算wrapper/工厂另交Adapter，再验Windows启用。存量RetainedPageSource兼容不证明默认Host依赖，#8146退役后当前Host/#8159消费另核。

<a id="feature-inventory-policy"></a>
## Workspace 编译 Feature 事实盘点（#8242）

Trace refs: O7-REQ-8a496546-e2ce-49b0-95d9-271a52ac4a0a；承接 [REQ-RUST-007](rust-engineering-contracts.prd.md#req-rust-007)。

`oasis7-ci check-graph --feature-inventory` 通过 locked、offline、no-deps Cargo metadata 输出 workspace member 的规范化 Feature 声明、传播 token 与内部 path dependency 的 optional/default-features/显式 features 事实，包含 tools 成员、target/normal/dev/build 和继承后的依赖别名。事实以包名和相对 manifest 路径标识，不以目录绝对路径或 crate 同名猜测内部依赖。

`--compare-feature-inventory <baseline.json>` 对比独立选择的基线，输出精确新增和移除；新增返回非零，移除不会授权其他新增。此阶段仅提供诊断与后续门禁的事实比较基础，不是可信例外审批或 required gate。后续切片须将基线和例外绑定可信 policy_sha、验证跨版本退役及输入准入后才能宣称棘轮生效。Cargo metadata 声明图不是实际编译 Unit 图；不以该清单证明运行/测试覆盖等价。

### Feature 例外的精确代际合同（#8242 P1b）

策略登记项以完整 Feature fact 为键，记录 state（active/pending）、reason、owner_role、issue、exit_condition，不允许通配或重复。active 必须与真实 inventory 一致；删除事实时同步删除失效 active 项。pending 不代表已存在的能力：先由不改变 Feature facts 的独立政策变更明确审查并合入，下一候选方可消费可信 BASE 中的同一精确 pending，并保持审批依据不变地转为 active。候选侧新增 active 或 pending 不能授权本轮新增事实，删除的 active 也不能同片重新武装。

当前 P1b-1 仅交付纯数据校验、生命周期比较及实际 workspace inventory 诊断，不是强制门禁。后继 P1b-2 必须使用受信任 policy_sha 加载冻结登记项及校验器，确认准确 tested_sha 和覆盖所有 workspace manifest 变更的路由，完成合法存量初始化、候选不可自授权及真实 required gate 验收。诊断日志只供主责审核初始事实，不得直接用候选清单自动扩充许可。

<a id="third-party-feature-unification-floor"></a>
### 跨 Cargo Invocation 第三方依赖 Feature Unification 下界约束（#8828）

#### 根因与问题边界
即使工作区 L0–L1 crate 本身内部 feature 为空（`[]`），Cargo resolver v2/v3 仍按每次 `cargo` invocation 的根 `-p` 集合独立计算第三方依赖的 feature unification 闭包。在多 invocation 场景下（如 `Rust Full` 串行执行 21 个不同根包集合、`pr-fast` 单包构建或本地按包 `cargo check`），共享基础第三方库或 host `[build-dependencies]` 的微小特性翻转（如 `subtle/std`、`memchr/default`、`serde_cbor_2/unsealed_read_write`、`syn`、`cc/parallel`）会级联改变所有上游 L0–L1 crate 的 Cargo 指纹，导致同一无特性 crate 在单次流水线中重复编译 6–9 次并触发缓存淘汰。

#### 四条防回退架构原则
1. **零膨胀 L0 第三方下界对齐**：仅允许在根 `Cargo.toml` `[workspace.dependencies]` 与 L0 共享底座（`crates/oasis7_proto/Cargo.toml`、`crates/oasis7_observability/Cargo.toml`）对齐**零新增 crate、零语义/安全边界变化**的基础第三方下界。当前已对齐集合为：`digest`（`mac, rand_core`）、`ed25519-dalek`（`rand_core`）、`memchr`（`2`）、`subtle`（`default-features = false, features = ["const-generics", "std"]`）、`serde_cbor`（`serde_cbor_2`, `unsealed_read_write`）。后续修改或清理依赖时，不得无故移除已标注 `#8828` 的下界条目，也不得因遗漏 `default-features = false` 引入隐式特性漂移。
2. **Native-only 与 `wasm32` 严格隔离**：仅服务原生目标的第三方下界（`crypto-common` `rand_core, getrandom`、`getrandom` `std, sys_rng`、`libc` `extra_traits`、`tracing` `log`）必须严格放置在 `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` 下，严禁向 `wasm32-unknown-unknown` 闭包泄漏原生依赖或特征。
3. **Host `[build-dependencies]` 统一且不新增构建脚本**：host 侧 proc-macro（`syn` v2 / `syn3` v3：`full, extra-traits, fold, visit, visit-mut`）与 C 构建器（`cc` `parallel`，防止 `blake3` 等含 `build.rs` 的叶子库跨 invocation 分裂）的下界仅声明在 `crates/oasis7_proto/Cargo.toml` 的 `[build-dependencies]`，复用既有且不改动的 `crates/oasis7_proto/build.rs`，确保零 target/WASM 产物膨胀且不改变 `scripts/ci-required-scope.json` 中 `reviewed_member_build_scripts` 的 SHA256 锚点。
4. **严禁越界扩宽重型/安全隔离特征与破坏单包缓存契约**：严禁为消除上层重复编译而将 `tokio`（`rt-multi-thread`/`full`）、`reqwest`（`multipart`/`stream`）、`rustls`（`ring`/`prefer-post-quantum`）、`wasmtime`、`libp2p` 或安全敏感的测试特性（如 `oasis7_world_state/test-support`）下沉至 L0/L1；同时遵守 `scripts/ci-test-artifacts.py` 不对 `required-full-fast-*` 跨包合批的约束，以保障 `pr-fast` 单包缓存命中契约。

#### 锁文件与架构门禁联动
- 变更 `oasis7_proto` 依赖边后，必须同步离线刷新根 `Cargo.lock` 与所有直接/间接依赖 `oasis7_proto` 的独立 workspace 锁文件（例如 `tools/action_seed_codegen/tests/fixtures/json_features/Cargo.lock`），并以 `bash scripts/check-standalone-tool-lockfiles.sh` 全量校验。
- 配套的诊断与防回退核验流程见 [RG-F01][r39]。

#### 已验证基线锚点（#8242 / #8828 结项基线）
- 落地提交：PR #8847（`a133014`）+ PR #8889（`59236a1b`），合计 34 行有效配置改动。
- 固定 21-invocation 非 warmup 分母下，`Rust Full` `48250150053`（`main@59236a1b`，artifact `16260607178`）对比 `48210802273`（`main@d58cc9f5`，artifact `16243465868`）：
  - 冗余本地非 test `lib` CPU：`1,773.32s -> 781.37s`（`-55.9%`）；
  - 本地非 test `lib` 总 CPU：`2,424.92s -> 1,485.79s`（`-38.7%`）；
  - 缓存淘汰 unit groups（`omitted`）：`92 -> 29`（`-68.5%`）；
  - 7 大核心 L0–L1 crate（`oasis7_proto`、`oasis7_bft_protocol`、`oasis7_formal_protocol`、`oasis7_cas`、`oasis7_consensus`、`oasis7_client_api`、`oasis7_custody_core`）实际编译次数（`duration_ms > 0`）均从 `5–9` 次收敛为 **`1` 次**。

[r1]: ../../world-runtime/design.md#状态与服务投影的编译边界
[r2]: ../../world-simulator/llm/agent-game-client-boundary.design.md#des-agc-001
[r3]: #compile-topology-governance
[r4]: ../workflow/pr-slicing-and-circuit-breaker.md
[r5]: ../../world-runtime/design.md#实现边界与共享值所有权
[r6]: ../../world-runtime/design.md#1-设计定位
[r7]: ../../../crates/oasis7_agent_api/src/game/read_bootstrap.openapi.json
[r8]: ../../../crates/oasis7_node_network/src/network_error_classification.rs
[r9]: ../../../crates/oasis7_agent_api/protocol_codegen/README.md
[r10]: ../../../scripts/check-launcher-p2p-dependency-surface.sh
[r11]: ../../../crates/oasis7_node_network/src/network_error_legacy.rs
[r12]: rust-1200-line-root-cause-governance-2026-03-29.prd.md
[r13]: ../../../crates/oasis7_agent_api/src/game.rs
[r14]: ../../../tools/oasis7-ci/src/arch_check.rs
[r15]: ../../../scripts/ci-tests.sh

[r16]: rust-engineering-contracts.design.md#workspace-policy
[r17]: rust-engineering-contracts.design.md#lint-policy
[r18]: rust-engineering-contracts.design.md#architecture-rules
[r19]: rust-engineering-contracts.design.md#boundary-matrix
[r20]: rust-engineering-contracts.design.md#inspection-contract
[r21]: rust-engineering-contracts.design.md#module-error-boundary
[r22]: rust-engineering-contracts.design.md#source-rule-enforcement
[r23]: rust-engineering-contracts.design.md#compile-topology-governance
[r24]: rust-engineering-contracts.design.md#third-party-feature-unification-floor
[r25]: ../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003
[r26]: rust-engineering-contracts.design.md#protocol-authority
[r27]: rust-engineering-contracts.design.md#artifact-contract
[r28]: ../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-012
[r29]: rust-engineering-contracts.design.md#wire-preservation
[r30]: rust-engineering-contracts.design.md#real-dto-increment
[r31]: ../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-013
[r32]: rust-engineering-contracts.design.md#runtime-constraints
[r33]: rust-engineering-contracts.prd.md#req-rust-002
[r34]: ../../world-runtime/design-architecture-and-migration.md#runtime-action-schema-and-execution
[r35]: rust-engineering-contracts.prd.md#req-rust-003
[r36]: rust-engineering-contracts.manual.md#architecture-scope
[r37]: rust-engineering-contracts.manual.md#architecture-regressions
[r38]: rust-engineering-contracts.manual.md#source-error-regressions
[r39]: rust-engineering-contracts.manual.md#rg-f01
[r40]: rust-engineering-contracts.manual.md#wire-compatibility
[r41]: rust-engineering-contracts.manual.md#protocol-generation
[r42]: rust-engineering-contracts.design.md#workspace-layering-topology
[r43]: rust-engineering-contracts.design.md#feature-inventory-policy
[r44]: ../../../tools/oasis7-ci/tests/arch_check_contracts.rs
[r45]: ../../../tools/oasis7-ci/tests/arch_feature_policy_contracts.rs
