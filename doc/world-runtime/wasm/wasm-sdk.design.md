# WASM SDK 兼容与 Wire 设计

- 专业 owner：`wasm_platform_engineer`；状态：active professional authority（目标合同不等于已实现）。
- 对应需求文档：`doc/world-runtime/wasm/wasm-sdk.prd.md`；稳定证据入口：[`evidence.md`](evidence.md)。
- 内容审读基线：`nil-studio/oasis7`，源提交 `9c41d57b4436f71f0cf9b481043d882cfdc551ed`；内容整理日期：2026-09-26。
- SDK feature/codec 现状核查基线：`nil-studio/oasis7@e659ee8c6707547905e463a29e60ef910c62276a`（2026-10-12）与 `f97f2253cdcb163bf984e3c90d59d792fe1c9b19`（2026-10-15 再核代表 builtin 与模板）；仅静态核对源码与代表消费者，见[当前能力](#sdk-current-capabilities)，不替换历史运行证据。
- 独立审读与实际实现/测试候选证据由对应 task evidence 记录；此处不预报审读通过、runtime capability、发布或 full proof。下方既有条款仍有效；仅显式日期/历史基线条款按其证据范围解释。

## 1. 问题、目标与非目标

本次把既有专业义务承接为可执行的 target contract 与验证设计。成功结果是精确身份、边界、失败和恢复算法能被消费者读取；不改变 ABI/code/经济价格，不宣称目标已落地。实施任务、状态和历史验收由 GitHub task issue / Project 与 Git history 追溯，可重复执行的验证入口见 [`evidence.md`](evidence.md)。下方原有细节、limits、公式、ID 与历史 evidence 原序保留并继续约束其适用范围。

## 2. 上游约束与相关角色

feature 组织本身是专业机制，不独立新增玩家要求；历史 manifest/wire 兼容与确定性边界仍消费 [interface 类型与兼容](wasm-interface.md#sr2-types)，不能以专业适用性排除。产品端到端 authority 为 [deterministic world execution](../../product/world-infrastructure/deterministic-world-execution.prd.md) 与 [distributed state availability](../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md)；专业细化由 paired PRD、runtime/module 与 P2P 合同拥有。WASM owns codec/artifact/metering，runtime owns staged publication/replay，QA owns same-candidate acceptance，consumer owners own real projection。

### 2.1 需求承接与分配表

> <a id="sdk-demand-shared-boundary"></a>**本表共用跨域依赖与排除边界：**
> - **依赖 `ABI-RT`**：`ABI/runtime owns receipt finality；builtin owns 显式 fallback`（其中 `SDK rule 1` 由 `builtin owner 提供实际消费者`）。
> - **排除边界 `DWE`**：产品层仅承接本行确定性隔离或历史 wire/default/字节兼容子范围；`wasm-interface.md` 与 runtime 负责完整执行、激活、历史 replay 与 finality，本页不代签产品 AC。
> - **排除边界 `N/A`**：纯工程编译/代码组织/接口迁移条款已在对应本设计条款内逐节声明 `产品适用性：N/A`（含具体 `reason` 与 `scope`），均不豁免另行承接的旧 `wasm-1` 字节/default/export 兼容与产品组合验收。

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [SDK-01](wasm-sdk.prd.md#sr2-domain-case-1) | 输入旧 manifests/defaults/export 与 target known/unknown/null codec matrix；断言 old bytes/defaults 保持，strict new codec 显式失败 | [§6.3 legacy/default/export 与 target 版本](#sdk-legacy) | runtime/QA；[SDK-01 外部 receiver](#sr2-sdk-contract) | 同表首 [排除边界 DWE](#sdk-demand-shared-boundary) |
| [SDK-02](wasm-sdk.prd.md#sr2-domain-case-2) | 区分 core `no_std+alloc`、当前 std-backed wire 与显式 `std`；实际 `no_std` 消费者触发扩展时验证 `no_std+wire`；target 缺失标 `skipped` | [§6.2 feature 隔离](#sdk-feature-codec-evolution) | runtime/QA；[SDK-02 外部 receiver](#sr2-sdk-contract) | 产品 N/A（见目标条款与[表首 N/A 边界](#sdk-demand-shared-boundary)） |
| [SDK-03](wasm-sdk.prd.md#sr2-domain-case-3) | malformed bytes、fallback、multibyte/U64 边界；编码演进时同步 API/调用点/模板，显式错误不伪造 empty success | [§6.2 codec 错误迁移](#sdk-feature-codec-evolution) | runtime/QA；[SDK-03 外部 receiver](wasm-interface.md#sr2-types) | 产品 N/A（见目标条款与[表首 N/A 边界](#sdk-demand-shared-boundary)） |
| [PRD-WORLD_RUNTIME-042](wasm-sdk.prd.md#sr2-obligation-prd-world_runtime-042) | `test_tier_required` 分层回归：覆盖 SDK 单测、可用时 `wasm32` 编译检查、builtin wire 复用扫描与 required-tier 构建，守护 SDK ABI 与 wire 兼容 | [§11.2 分层验证](#sdk-feature-codec-validation) | paired 专业 owner 与 runtime/QA（见 [本域合同](#sr2-sdk-contract)） | 产品 N/A（见目标条款与[表首 N/A 边界](#sdk-demand-shared-boundary)） |
| [SDK rule 1](wasm-sdk.prd.md#sr2-sdk-rule-1) | core 默认 `no_std+alloc`；当前 wire 启用 `std`；保留 wire 不隐式 `std` 的目标，实际消费者触发时验证 feature 隔离 | [§3 当前 feature 能力](#sdk-current-capabilities) | 同表首 [依赖 ABI-RT](#sdk-demand-shared-boundary)（builtin 提供实际消费者） | 产品 N/A（见目标条款与[表首 N/A 边界](#sdk-demand-shared-boundary)） |
| [SDK rule 2](wasm-sdk.prd.md#sr2-sdk-rule-2) | `alloc`/`reduce`/`call` 导出、`LifecycleStage`、`WasmModuleLifecycle`、`dispatch_reduce`/`dispatch_call` 与 `export_wasm_module!` 稳定，不静默改变业务效果 | [§6.4 lifecycle 导出](#sdk-lifecycle) | 同表首 [依赖 ABI-RT](#sdk-demand-shared-boundary) | 同表首 [排除边界 DWE](#sdk-demand-shared-boundary) |
| [SDK rule 3](wasm-sdk.prd.md#sr2-sdk-rule-3) | `ModuleCallInput`、`ModuleContext`、`ModuleEffectIntent`、`ModuleEmit`、`ModuleOutput` 及编码 helper 由 SDK 单一持有；builtin 仅保留领域结构 | [§6.5 wire 单一 owner](#sdk-wire-owner) | 同表首 [依赖 ABI-RT](#sdk-demand-shared-boundary) | 产品 N/A（见目标条款与[表首 N/A 边界](#sdk-demand-shared-boundary)） |
| [SDK rule 4](wasm-sdk.prd.md#sr2-sdk-rule-4) | wire 编解码使用与 runtime `wasm-1` 一致的 Canonical CBOR 字段和默认值；输入、输出与 `output_bytes` 口径兼容 | [§6.6 CBOR/length](#sdk-cbor) | 同表首 [依赖 ABI-RT](#sdk-demand-shared-boundary) | 同表首 [排除边界 DWE](#sdk-demand-shared-boundary) |
| [SDK rule 5](wasm-sdk.prd.md#sr2-sdk-rule-5) | decode 已返回 `Result`；encode 当前 `Vec+expect`，显式编码错误为保留目标；失败不静默转空输出或 `None`，迁移同步消费者 | [§6.2 错误传播](#sdk-feature-codec-evolution) | 同表首 [依赖 ABI-RT](#sdk-demand-shared-boundary) | 产品 N/A（见目标条款与[表首 N/A 边界](#sdk-demand-shared-boundary)） |
| [SDK rule 6](wasm-sdk.prd.md#sr2-sdk-rule-6) | 新字段或 feature 必须说明默认值、旧模块兼容性和 `wasm32` 构建影响；禁止借 SDK 整理夹带破坏性 ABI 变化 | [§6.7 字段兼容](#sdk-new-fields) | 同表首 [依赖 ABI-RT](#sdk-demand-shared-boundary) | 同表首 [排除边界 DWE](#sdk-demand-shared-boundary) |

## 3. 当前状态、目标状态与差距

<a id="sdk-current-capabilities"></a>
- 产品适用性：N/A；reason: core/wire/std 依赖组合是 SDK 编译支持边界；scope: 仅 feature 现状与 target 检查，不排除独立的旧 wire 兼容义务。

下列 SDK 现状固定于 `e659ee8c6707547905e463a29e60ef910c62276a`（并在 `f97f2253cdcb163bf984e3c90d59d792fe1c9b19` 复核一致），属于源码静态事实，不是编译、运行或发布通过。原 SR2 target 的实现与证据范围仍按原基线解释。

| 对象 | 当前状态 / 基线 | 目标 | 差距与证据边界 |
| --- | --- | --- | --- |
| SDK core | [Cargo default=[]](https://github.com/nil-studio/oasis7/blob/e659ee8c6707547905e463a29e60ef910c62276a/crates/oasis7_wasm_sdk/Cargo.toml#L7-L18)；[cfg_attr 与 alloc](https://github.com/nil-studio/oasis7/blob/e659ee8c6707547905e463a29e60ef910c62276a/crates/oasis7_wasm_sdk/src/lib.rs#L1-L6) 使非 test、未启用 std 的 core 使用 `no_std+alloc` | 保持默认 core 的可移植生命周期/导出 | 尚未在本轮执行 host 或 `wasm32` check；core 支持不能代替 wire 支持 |
| SDK wire feature | Cargo 的 wire 显式包含 `std`，serde 依赖也未关闭 default features；[m1_rule_move](https://github.com/nil-studio/oasis7/blob/e659ee8c6707547905e463a29e60ef910c62276a/crates/oasis7_builtin_wasm_modules/m1_rule_move/Cargo.toml#L13-L17) 按该组合消费 SDK | 实际 `no_std` 消费者需要时实现 `no_std+alloc+wire`，`std` 保留为显式宿主便利能力 | 当前是 std-backed wire；尚未识别被此差距阻断的实际消费者，不据此保证所有第三方需求 |
| Codec helper | [encode_output](https://github.com/nil-studio/oasis7/blob/e659ee8c6707547905e463a29e60ef910c62276a/crates/oasis7_wasm_sdk/src/lib.rs#L206-L223) 返回 `Vec` 并 `expect`；`decode_input`/`decode_action` 返回 `Result` | 编码错误显式返回，调用点明确处理，保持 wire ABI | 固定 `ModuleOutput` 的序列化断言尚无已知失败输入；接口错误策略不一致不等于已证实 panic bug |
| wasm-1 foundation | 原有代码/契约保留，源 commit 见身份块 | 兼容 consumer 及精确 target contracts | 原有 tests 为 located，不是本次 run |
| receipt / migration / gate | interface 仍声明 target 或 partial | `sr2-sdk-contract` 与 runtime authority 相连 | 代码、full finality/provider/headed 证明不在本任务 |
| 文档与 schema | 本文目标合同 | 语义/结构/anchors 检查 | 文档通过不意味着 runtime pass 或 SC9/DC5 闭合 |

## 4. 边界与结构

输入声明和 provider response 为 advisory，host/runtime 负责 authority/admission；sandbox 仅确定性计算。build 证明字节来源、SDK 证明 codec、metrics 证明 local 诊断，各自不能签署 world finality。`ContentRef` 必须 fetch/hash/length 验证，再由相应 authority 验 trust；current caches 与 local signature 不能越过生产许可。

### 4.1 设计原则、分层与演进边界

- 核心 SDK 默认 `no_std`，宿主便利能力通过显式 feature 隔离；wire schema 只有一个 owner，模块代码复用类型并只实现领域逻辑。
- ABI 稳定优先于内部去重，任何字段变更都必须保留 serde/default 兼容；编解码错误的目标是显式接口结果，不能伪装为空业务成功（当前编码/解码 API 差异见[当前能力](#sdk-current-capabilities)）。
- SDK 文档不拥有 sandbox limits、artifact integrity、module storage、治理许可或玩家规则；相关变化必须回到 executor、module lifecycle/storage 与产品治理权威。

| 层 | 权威入口 | 要求 |
| --- | --- | --- |
| 生命周期与导出 | `crates/oasis7_wasm_sdk/src/lib.rs` | 保持 `alloc/reduce/call`、lifecycle trait、dispatch 和 export macro 稳定。 |
| Wire schema | `oasis7_wasm_sdk::wire` | 统一 input/context/effect/emit/output 类型与 Canonical-CBOR helper。 |
| Builtin 模块 | `crates/oasis7_builtin_wasm_modules/*` | 复用 SDK wire 类型；不得复制协议结构；codec fallback 必须显式。 |
| Runtime 接收端 | `oasis7_wasm_abi` 与 executor/runtime | 校验 ABI、schema、limits 与输出；不由 SDK 文档重定义。 |

## 5. 关键运行流程

先绑定 candidate/world branch/window 与 exact manifest/artifact/schema；strict decode 和 limits preflight 后验证 authority。成功只进入有权的下一阶段，世界效果须 canonical commit receipt。缺字段、版本、proof、兼容或 head continuity 即停止，不隐式 fallback 或重试另一身份。重试同 request hash 幂等，changed hash 拒绝；恢复重读当前 canonical 边界，历史 receipt 按记录版本重放。

## 6. 接口与数据合同

<a id="sr2-sdk-contract"></a>
### 6.1 版本化 consumer codec 合同

SDK 接收端分开 legacy `wasm-1` wire 与 interface 的 [target records](wasm-interface.md#sr2-types)。不把 target receipt/migration 强行加进旧 `ModuleContext`/`ModuleOutput`，也不让 SDK 生成 finality。旧 manifest optional fields 与 serde default、tick 缺省 suspend、effect/emit semantic order 均保留。

| 输入 | decode / encode 判定 | compatibility / failure |
| --- | --- | --- |
| 旧 `wasm-1`、无新增 optional 字段 | 原 wire owner/types/default；bytes round-trip 与 `output_bytes` 口径不变 | lifecycle exports/dispatch 与 core `no_std+alloc` 不变；当前 wire 仍依赖 `std` |
| 新 target records / 已知 type literal | strict field+enum+canonical decoding；U64 decimal JSON checked 转 CBOR；UTF8 byte bound | 验证 payload shape 不代表 proof 信任；runtime 接收器验 finality |
| 未知 target version / enum / null / field | explicit codec `Result` error；不得 nearest-schema fallback | 未提交 state/effects/charges |
| 非 canonical map / malformed bytes | byte-exact reencode equality，不偷偷 normalize authenticated input | builtin 必须显式选择原有 fallback；不返回伪空 success |
| 缺 `wasm32` target | 明确 `skipped` 或失败 | 禁止将 host `std` check 当 `no_std` WASM pass |

目标存储 codec 仅保存 bytes/refs，authority 与 replay ownership 归 runtime；SDK 无持久化 winner/activation 状态。升级先建立旧 fixtures，再分别启用新 consumer，逐项比较 export、defaults、wire byte lengths 和 domain IDs；回滚到当前 `wasm-1` consumer，不重写历史 target receipt bytes。保留的 feature 隔离目标是 `std` 仅供 host/test 显式启用，wire/serde 不引入隐式 `std`；当前 wire 会启用 `std`，不能把该目标视为现状。输入长度先验证再 alloc（使用现行 `ModuleLimits`）；codec error bounded，不输出 secret payload。

<a id="sdk-feature-codec-evolution"></a>
### 6.2 Feature 与编码接口的演进边界

- 产品适用性：N/A；reason: feature 依赖隔离及编码 Rust 返回接口迁移是实现机制；scope: 仅 core/wire/std 组合与显式错误传播，迁移须保留另行承接的旧 bytes/default/export，不以接口改动证明世界结果。

本节细化[版本化 consumer codec 合同](#sr2-sdk-contract)中的 feature 与编码接口；其 target records、运行时 authority 和兼容要求继续由主合同约束。

`no_std` wire 扩展先以实际消费者明确 target、允许的依赖与不支持 `std` 的原因，再调整 wire 到 `std` 的 feature 依赖和 serde/CBOR/JSON 的 alloc 配置。core、wire、显式 `std` 与 `std+wire` 分别由 Cargo metadata/check 覆盖（避免 `check-cfg` 漂移），实际模块的依赖也须满足其 `no_std` 条件；`wasm32` target 缺失时应明确失败或标为 `skipped`。只修改 SDK 的 `cfg_attr` 或让现有 `std` builtin 编译成功，均不足以证明目标；扩展不要求所有现有 builtin 改为 `no_std`，不改生命周期导出或 `wasm-1` 字段。

| 构建组合 | 当前行为 | 保留目标 / 验证条件 |
| --- | --- | --- |
| 默认 core（非 test、无 `std`） | `no_std + alloc`，稳定 lifecycle/export | 持续保持；需用真实 target check 验证 |
| `wire` | 启用 `std` 与共享 Canonical CBOR helper | 实际 `no_std` 消费者触发后支持 `no_std+alloc+wire`，并核对完整依赖 |
| 显式 `std` 或 `std+wire` | 提供标准库环境；wire 按选择启用 | 宿主便利能力保持显式；与 `no_std` 组合分别验证 |
| `test` | `cfg(test)` 使用标准库，wire 测试需选 `wire` feature | host 测试不证明 `no_std` 模块或 `wasm32` 已通过 |

编码错误目标按 API 与消费者共同演进：先保留旧输出字节/default/export fixtures，再使编码 helper 返回显式 `Result`，同批更新 builtin 调用点和 `crates/oasis7_builtin_wasm_modules/_templates/`。实施时明确每个入口如何把编码错误交给现行模块失败/运行时拒绝边界；既有领域 fallback 须记录选择及其业务含义，不能以 `empty_output()`、空 `Vec` 或 `None` 冒充编码成功。变更 Rust 返回类型不得夹带 wire ABI、字段默认值、effects/emits 顺序或 `output_bytes` 口径变化；若尚无可达的编码失败输入，记录该证据限制，不把资源耗尽猜测当作已知反例。

<a id="sdk-legacy"></a>
### 6.3 Legacy defaults 与版本拒绝

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；既有产品要求：[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节已限定的局部义务，不替代该要求的完整验收。

保持 §6.1 旧 manifest optional/default、tick 缺省及 effect/emit 顺序；新 target known/unknown/null 严格解码与历史 `wasm-1` 分开，SDK 不生成 finality。

<a id="sdk-lifecycle"></a>
### 6.4 Lifecycle 导出

Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；既有产品要求：[REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)。仅承接本节已限定的局部义务，不替代该要求的完整验收。

`alloc`/`reduce`/`call` 及两种 dispatch 沿用原签名与 init/teardown 顺序；导出宏只是 ABI 入口，不能重定义模块业务或世界发布。同版本相同输入下，SDK 内部整理不得改变 dispatch 产出的业务效果；验证需比较旧/新 consumer 结果，不能仅比较导出名。

<a id="sdk-wire-owner"></a>
### 6.5 单份 wire owner

- 产品适用性：N/A；reason: 单份 wire 类型 owner 消除并行定义属于代码组织机制；scope: 仅 SDK 类型与 builtin 领域类型分工，真实字节/default/output_bytes 兼容继续由 rule 4 承接。

`ModuleCallInput`/`Context`/`EffectIntent`/`Emit`/`Output` 由 SDK wire 单一拥有；代表 builtin 与模板复用，不把领域类型或显式旧 fallback 误认为并行协议。

**Host Action 架构收敛的 Guest 兼容边界**：Host 的 [共享 Action seed 与内部领域命令](../design-architecture-and-migration.md#runtime-action-schema-and-execution) 不属于 Guest SDK 类型/依赖闭包。保持原公开 `ActionEnvelope` canonical CBOR 作为 `ModuleCallInput.action`，原 JSON 作为[订阅过滤输入](../module/module-subscription-filters.design.md#des-filter-001)，不以内部归一命令替换；`ModuleOutput` 与工业/经济专用 DTO、导出、默认值、签名域和顺序维持原契约。原 92 个订阅 label 逐项固定，`RuleVerdict::Modify` 的 `override_action` 仍按公开 Action 解码，改写后授权/origin 剥离与实际阶段顺序按 Runtime 合同处理，不能由 SDK 决定授权。

Host AST 工具、预算解码器不得进入 Guest 编译闭包；本次 Host 收敛不修改 `oasis7_wasm_sdk` 源码或 manifest、不改变既有模块构建身份。旧自定义 `.wasm` 无需改源码或重编是兼容验收目标，非仅凭依赖图可得的已证明结论。迁移前保存旧二进制来源/身份、公开 wire/label 基线，实际运行旧模块订阅、`decode_action`、Modify 正负例与专用 DTO 输出，与原 Host 比较输入/输出字节、事件及效果；native 编译和 `wasm32` 编译矩阵分别验证，编译成功不代替旧二进制执行。若发现需改变 Guest ABI 或 SDK，必须另行按本设计版本兼容合同评审，不能作为 Host 重构的隐式副作用。

<a id="sdk-cbor"></a>
### 6.6 CBOR 与长度兼容

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；既有产品要求：[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节已限定的局部义务，不替代该要求的完整验收。

沿用 runtime `wasm-1` 字段/default/`output_bytes` 和序列顺序。现有 `serde_cbor` helper 调用并不自行证明所有 target strict canonical 重编码规则已实现；新 codec 须以旧字节 fixtures 逐项比较。

<a id="sdk-new-fields"></a>
### 6.7 新字段与回滚

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；既有产品要求：[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节已限定的局部义务，不替代该要求的完整验收。

新增字段/feature 沿用 §10 兼容规则，先使用兼容默认值、说明旧模块与 `wasm32` 影响并同步更新 runtime schema/evidence；删除或改变字段语义属于独立 ABI 迁移，禁止借内部 API 迁移破坏 ABI 或重写历史 bytes。

## 7. 状态、事务与持久化

本域记录不能把 accepted/built/decoded/observed 当 applied。SDK/build/metrics 的本地输出不拥有世界事务；interface 定义 receipt core，runtime staged commit 拥有 state/effects/charges/registry/journal/winner 同一发布点。失败全体不发布，crash 在 prepublish 与 postpublish 由 durable receipt/winner/index 恢复，禁止重跑已 commit WASM。实际 prototype atomic seam 仅 bounded prepared proposal，不能推导完整事务。snapshot 保留原 manifest/artifact/schedule/lineage 与历史 bytes。

## 8. 部署、安全与运行约束

生产 binary-only 及 external finality 仍由 release/runtime policy 管辖；无 Docker/`wasm32`/provider 环境不能伪报通过。modules 无 clock/random/I/O，host 注入 caller/time/target；namespace/capability/AUTHZ 约束全部仍有效。计数、字节和费用 checked bounds-before-allocation/mutation，limit 来源为现行 `ModuleLimits` 与各 paired PRD；diagnostics 不得泄露 raw payload/keys/proof。

## 9. 质量与容量

| 环境 / 输入 | 预期响应 | 阈值来源 | 验证入口 / 当前范围 |
| --- | --- | --- | --- |
| required canonical fixture / malformed bytes、integer overflow、wrongscope | structured rejection 且不发布 state/effect/charge | interface 类型、现行 limits 及 paired PRD | §11.1 各 case；target 设计未运行 |
| full 实际 canonical 环境 / restart、activation、proof 撤销 | durable replay/identity 与 no-new-effect gate 一致 | runtime/GWSC 各精确 receiver | same-candidate artifacts mandatory，未证明 |
| 现行资源/perf 输入 | 不扩大既有 budget，不用 local timing 计费 | 下方原有 limits、NFR 与 perf 方案 | 既有 tests/scripts 仅 located partial |

## 10. 兼容、迁移与回滚

保留 legacy serde defaults、wire exports、工件不可覆盖与历史 bytes。新 target 先固定合同再逐 consumer 启用，unknown version 拒绝；当前 ABI 不变。回滚到身份块源码/旧 consumer，仅影响新请求；已 canonical commit 的事件、charges、receipt 不可撤销或改价。迁移须 explicit from/to descriptor 及 governed artifact；缺 proof 停在旧版，不能以代码合入或健康恢复启用。

## 11. 验证设计与可追溯性

本次文档变更只交付文档合同采纳与 local checks；实际实现、runtime required/full、provider、headful、production proof 分别在真实实现 task evidence 记录 candidate/source/integration/tested tree 与环境，缺失保持未证明，不能用 FutureIssue 占位代替本页 receiver。全 DC5 验证由 [GWSC receiver](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-dc5-attachment) 与其 [schema](../../testing/schemas/world-execution-state-sync-attachment.schema.json) 拥有。

### 11.1 验证映射表

> <a id="sdk-val-shared-boundary"></a>**本表共用分层基线、evidence target 与未证明范围：**
> - **分层执行基线**：各行均结合 `[实施验证手册](../../../testing-manual.md)` 与 [§11.2 具体验证矩阵](#sdk-feature-codec-validation)核验；本轮仅静态核读、未运行，原 `required` / `full`（及 `provider` / `headed`）适用义务保持不变。
> - **证据基线（evidence target）**：本文档仅交付合同采纳与边界澄清；实际实施 PR / task evidence 必须记录 `candidate`、`features/target`、测试分支、输入、退出码及 proof/artifact。
> - **未证明基线**：本次未执行；host check 或当前 std-backed wire check 不能代签 `no_std` WASM 或 `wasm32`，proof 语义与真实环境未证明。

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [SDK-01](wasm-sdk.prd.md#sr2-domain-case-1) | [§6.3 legacy/default/export 与 target 版本](#sdk-legacy) | old bytes/defaults 保持；strict new codec 显式失败 | [实施验证手册](../../../testing-manual.md)；静态核对 `crates/oasis7_wasm_sdk/src/lib.rs` serde defaults/export，按 §11.2 增补旧 bytes 与 known/unknown/null 矩阵（现有三项坐标测试不代签完整 wire round-trip） | 同表首 [证据基线](#sdk-val-shared-boundary) | 同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK-02](wasm-sdk.prd.md#sr2-domain-case-2) | [§6.2 feature 隔离](#sdk-feature-codec-evolution) | 当前 feature 边界准确；实际消费者触发时证明 `no_std` wire；target 缺失标 `skipped` | [实施验证手册](../../../testing-manual.md)；核对 `crates/oasis7_wasm_sdk/Cargo.toml`（`default=[]`、`wire` 含 `std`），按 §11.2 同 candidate 验证 core/wire/std/std+wire 与消费者 target 矩阵 | 同表首 [证据基线](#sdk-val-shared-boundary) | 同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK-03](wasm-sdk.prd.md#sr2-domain-case-3) | [§6.2 codec 错误迁移](#sdk-feature-codec-evolution) | 显式编码错误与 API/调用点/模板同步；`Result` error 不伪造 empty success；既有 fallback 显式 | [实施验证手册](../../../testing-manual.md)；核对 `crates/oasis7_wasm_sdk/src/lib.rs` helpers，按 §11.2 增补 malformed、UTF8/U64 与故障注入并同步 builtin 与 `_templates/` | 同表首 [证据基线](#sdk-val-shared-boundary) | `encode` 现仍 `Vec+expect`；其余同表首 [未证明基线](#sdk-val-shared-boundary) |
| [PRD-WORLD_RUNTIME-042](wasm-sdk.prd.md#sr2-obligation-prd-world_runtime-042) | [§11.2 分层验证](#sdk-feature-codec-validation) | `test_tier_required`：SDK 单测、可用时 `wasm32` 编译检查、builtin wire 复用扫描与 required-tier 构建，守护 SDK ABI 与 wire 兼容 | [实施验证手册](../../../testing-manual.md)；逐项执行 SDK tests、可用 `wasm32` check、builtin wire scan 及 required-tier build（`crates/oasis7_wasm_sdk/src/lib.rs` 现有 6 项测试不代签完整矩阵） | 同表首 [证据基线](#sdk-val-shared-boundary) | 现有测试仅覆盖局部；其余同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK rule 1](wasm-sdk.prd.md#sr2-sdk-rule-1) | [§3 当前 feature 能力](#sdk-current-capabilities) | core 默认 `no_std+alloc`；当前 wire 依赖 `std`；扩展按真实消费者验证隔离 | [实施验证手册](../../../testing-manual.md)；`crates/oasis7_wasm_sdk/Cargo.toml` 与 `cfg` 静态核读，未来扩展按 §11.2 校验依赖树与实际模块 | 同表首 [证据基线](#sdk-val-shared-boundary) | 同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK rule 2](wasm-sdk.prd.md#sr2-sdk-rule-2) | [§6.4 lifecycle 导出](#sdk-lifecycle) | `alloc`/`reduce`/`call` 导出与 lifecycle/dispatch/导出宏稳定，不静默改变业务效果 | [实施验证手册](../../../testing-manual.md)；`crates/oasis7_wasm_sdk/src/lib.rs` 中 `default_alloc_handles_non_positive`（0/-1）与两项 dispatch 钩子单测，宏导出与 `wasm32` 结合实际模块构建 | 同表首 [证据基线](#sdk-val-shared-boundary) | 同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK rule 3](wasm-sdk.prd.md#sr2-sdk-rule-3) | [§6.5 wire 单一 owner](#sdk-wire-owner) | SDK 单一持有 wire 定义与编码 helper；builtin 仅保留领域结构 | [实施验证手册](../../../testing-manual.md)；核对 `m1_rule_move/src/lib.rs` 与 `_templates/m4_factory_module_template.rs` 导入 SDK wire，并执行受影响 builtin 全量 usage scan | 同表首 [证据基线](#sdk-val-shared-boundary) | 代表消费者不代签全部第三方；其余同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK rule 4](wasm-sdk.prd.md#sr2-sdk-rule-4) | [§6.6 CBOR/length](#sdk-cbor) | wire 编解码与 runtime `wasm-1` Canonical CBOR 字段、默认值及 `output_bytes` 兼容 | [实施验证手册](../../../testing-manual.md)；对照 SDK 与 runtime ABI 类型，按 §11.2 补齐 input/output bytes、default、effects/emits 顺序与 `output_bytes` fixtures | 同表首 [证据基线](#sdk-val-shared-boundary) | 现有坐标单测仅覆盖整数/旧浮点边界；其余同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK rule 5](wasm-sdk.prd.md#sr2-sdk-rule-5) | [§6.2 错误传播](#sdk-feature-codec-evolution) | 区分 decode `Result` 与当前 encode `Vec+expect`；保留显式编码错误目标与禁伪空成功规则 | [实施验证手册](../../../testing-manual.md)；按 §11.2 核对 `crates/oasis7_wasm_sdk/src/lib.rs` decode `Result`、encode 迁移、调用点显式 fallback 及故障注入 | 同表首 [证据基线](#sdk-val-shared-boundary) | 无已知失败输入不等于边界已证；其余同表首 [未证明基线](#sdk-val-shared-boundary) |
| [SDK rule 6](wasm-sdk.prd.md#sr2-sdk-rule-6) | [§6.7 字段兼容](#sdk-new-fields) | 新字段或 feature 说明默认值、旧模块兼容与 `wasm32` 影响，禁夹带破坏性 ABI 变更 | [实施验证手册](../../../testing-manual.md)；按 §11.2 逐项列出新字段 default/旧 fixture/target 构建影响，对比历史 bytes 与回滚 consumer | 同表首 [证据基线](#sdk-val-shared-boundary) | 同表首 [未证明基线](#sdk-val-shared-boundary) |

现有 partial/unrun 来源：`crates/oasis7_wasm_executor/src/tests.rs`（output/fuel/memory/cache），`crates/oasis7_wasm_abi/tests/open_module_commands.rs`（legacy/envelope），`crates/oasis7_runtime/src/world/module_runtime_tests.rs`（metrics/due-preflight），`scripts/tests/oasis7-node-wasm-metrics-monitor.test.py`（window summary），`scripts/ci-verify-m1-wasm-summaries.py`（build 对账）。这些不是新 target receipt/migration/DC5 已覆盖证据。GWSC [negative matrix](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-qa-negative-matrix) 接收全部 17 QA cases，[runtime scenarios](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-runtime-scenarios) 接收 10 组 runtime；本页 domain rows 为具体输入/assertion 分配。

<a id="sdk-feature-codec-validation"></a>
### 11.2 SDK 现状与未来 feature/codec 的具体验证

- 产品适用性：N/A；reason: SDK host/wasm32/消费者构建是专业验证入口组织；scope: 仅测试选择与缺 target 标记，具体旧 wire/lifecycle 兼容及产品组合验收不豁免。

下表维护验证设计（涵盖 SDK unit tests、target 可用时的 `wasm32` check、无重复协议定义的 builtin scan/sync/check 与证明 runtime/builtin 消费面可编译的 required-tier build），实际执行版本、命令、结果和未执行项留在实施 PR。2026-10-12 核查仅读取固定源码；未运行以下 Cargo、模块构建或发布验证，不把测试位置视为已执行证据。

| 对应要求 / 场景 | 验证方法、源码或测试位置 | 通过口径与范围 |
| --- | --- | --- |
| 当前支持边界 / SDK-02、SDK-03 | 静态核对 `crates/oasis7_wasm_sdk/Cargo.toml` 的 default/std/wire 依赖、`src/lib.rs` 的 cfg 与三个 codec 签名，并检查代表 builtin 的 Cargo 依赖和调用点 | 文档准确表述 core `no_std`、wire `std`、encode `Vec+expect`、decode `Result`；只证明源码描述一致 |
| 现有 core 与 wire 测试 | `crates/oasis7_wasm_sdk/src/lib.rs::tests` 的 `default_alloc_handles_non_positive`、`dispatch_reduce_runs_lifecycle_hooks`、`dispatch_call_runs_lifecycle_hooks`；wire feature 另选择该文件现有三项厘米坐标解析测试。入口为 `env -u RUSTC_WRAPPER cargo test -p oasis7_wasm_sdk`（wire 另加 `--features wire`） | 只验收实际选中的生命周期/分配/坐标兼容场景；现有坐标测试不能代替 `ModuleCallInput`/`ModuleOutput` round-trip 或编码错误传播 |
| `no_std` wire 扩展 / SDK-02 | 实际消费者明确 target 后，对无 feature、`wire`、`std`、`std+wire` 分别核对 Cargo feature tree 与 SDK check，再检查该消费者。以 `env -u RUSTC_WRAPPER cargo check -p oasis7_wasm_sdk --no-default-features --target wasm32-unknown-unknown` 为 core 入口，分别选择对应 features | core 和目标 `no_std` wire 依赖中无 `std`，显式 `std` 组合仍可用，实际模块也满足其约束；当前 wire 含 `std` 是基线事实，不算目标通过；`wasm32` 缺失记 `skipped`，host 不能代签 |
| codec 与兼容 / SDK-01、SDK-03 | 在 SDK tests 增补旧 `ModuleCallInput`/`ModuleOutput` fixtures、损坏输入、缺失 action、UTF8/U64 边界与 target strict codec 场景；对编码真实失败分支或显式故障注入检查 `Result` 传播，随后核对 builtin 与 `_templates/` 调用点 | 旧字节/default/export/effects-emits 顺序/`output_bytes` 不变；错误可观察，既有 fallback 有业务定义，无 empty success；无可达编码失败分支时如实记录未覆盖，不虚构 panic 反例 |
| 受影响消费者 / SDK rule 2–6 | 对实际改动的 builtin、模板生成模块选择原有 sync/check 与 required-tier 编译入口；旧模块与迁移后模块使用同一 fixtures 比较 | 证明源码 API 迁移与既有 `wasm-1` 消费面兼容；不扩大成全部第三方、cross-host、full finality 或发布通过 |

## 12. 决策、长期风险与未决问题

选择单 authority typed target 而非重复 wire，是为避免 scope/hash/版本漂移。已知风险是 implementation 缺失、proof 不可读、U64/UTF8 投影误读、递归 hash 与历史误作新候选证据；WASM/runtime/QA 分别按本页 case 和 runtime receiver 解除。触发器为新 ABI/schedule/schema、trust epoch、activation 或 consumer 变更；需重新冻结合同与专业联审。SC9 八 full cells 及 active LLM/provider API parity、真实 desktop+narrow/headed 证据保持产品/QA authority，不因本页文档完成消除。

<a id="sdk-evolution-triggers"></a>
SDK 的补充演进条件由 `wasm_platform_engineer` 维护：实际模块/第三方消费者提出不支持 `std` 的 target 和最小需求时，按 SDK-02 实施 `no_std` wire；codec 演进、消费者需要可恢复的编码错误，或出现可复现序列化失败时，按 SDK-03 实施编码错误与调用点迁移。

当前未发现上述消费者阻塞或编码失败反例，保留目标及其验收，不承诺排期，也不将本文整理升级为玩家接入、持久世界或发布的新 gate。实施选择不改变已有适用的 ABI、required/full 或发布义务。
