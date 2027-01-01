# oasis7 Runtime：WASM 执行器接入（设计分册）设计

- 专业 owner：`runtime_engineer` / `wasm_platform_engineer`；状态：active professional authority（目标合同不等于已实现）。
- 对应需求文档：`doc/world-runtime/wasm/wasm-executor.prd.md`；稳定证据入口：[`evidence.md`](evidence.md)。
- 内容审读基线：`nil-studio/oasis7@9c41d57b4436f71f0cf9b481043d882cfdc551ed`（2026-09-26 作者审读，独立 review pending）。现行执行器契约保留；SR2 目标合同不修改现行 `wasm-1`、费率或缓存，也不宣称 target fixture 已运行。


Trace refs: O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b, O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607, O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6, O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；上位关联要求：[REQ-DCS-005 语义校验与 fail-closed](../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-005)、[REQ-DWE-001 确定性 WASM 宿主执行](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)、[REQ-DWE-003 单次效果与发布边界](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003)、[REQ-DWE-004 区块治理版本一致性](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。

## 1. 问题、目标与非目标

本设计统一 WASM 执行器的执行入口、宿主交互、资源限制与错误回传；任务拆解、当前阶段和发布候选状态由 GitHub task issue / Project 承接，可复用的实现和回归入口见 [`evidence.md`](evidence.md)。在 SR2 目标态下，单独的 sandbox result、prepared publication 和 local receipt 不足以证明 finalized world effect：目标合同把 validation、bounded execution、deterministic usage、prepare 和 canonical publication 交给具体 receiver；不更改经济费率、不扩展新的字节码格式、不从 compiled-cache 或可编译推断 release。

## 2. 上游约束与相关角色

WASM owns wire/codec/schedule；runtime owns host publication；P2P owns finality/head；QA owns actual attachment 和合并 verdict；Agent/Viewer owns 实际 consumer projection。所有 source refs 均为 canonical `nil-studio/oasis7` `path#fragment`，不隐式引用另一仓库的同名条款。

### 2.1 需求承接与分配表

> <a id="exec-demand-shared-boundary"></a>**本表共用跨域依赖边界**：各行统一由 `WASM / runtime / P2P / QA 精确 receiver 与同候选 candidate readback` 协同验证；局部 sandbox/fixture 通过不替代跨域 finality 或完整产品 AC。

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [req-dcs-005](../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-005) | actual same-candidate semantic attachment | [sr2-dc5-semantic-validator][r1] | 同表首 [跨域依赖边界][r2] | schema pass 无真实 proof |
| [req-dwe-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001) | successful receipt bound to charge/state and no partial output；专业约束 [execution contract][r3] | [sr2-host-publication][r4] | 同表首 [跨域依赖边界][r2] | located tests 未运行且不覆盖全目标 |
| [req-dwe-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004) | old schedule recorded, local clocks excluded；专业约束 [metering contract][r5] | [sr2-host-publication][r4] | 同表首 [跨域依赖边界][r2] | process metrics 不是 authority |
| [req-dwe-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003) | pending replacement and version authority | [sr2-host-publication][r4] | 同表首 [跨域依赖边界][r2] | current prepared seam 非完整 durable lineage |

## 3. 当前状态、目标状态与差距

Current：Wasmtime fuel/memory/watchdog、hash-before-cache、kind/state/CBOR、pure-state rejection 与 optional capability/context contracts 仍由 PRD/interface/evidence 约束。Current governed proposal seam 仅限定入口；`ModuleExecutionReceiptV1`、schedule identity、migration/DC5 joined evidence 是 target。Located tests 和历史 evidence 不证明当前候选通过，更不证明完整 crash-safe external outbox。

## 4. 边界与结构

Host 承认 immutable world baseline、active manifest、artifact、schedule 与 caller authority；sandbox 只产出 bounded bytes/effects/emits/usage。Receipt core 由 host 构建，sandbox 不能生成 canonical finality。Publication transaction 包含 state/resources/events/decision/receipt；canonical certificate 由 P2P 外部验证。Metering local clock/metrics、cache hit 与 process timestamp 不进入 consensus。

### 4.1 执行器分层与沙箱约束

- **六层职责**：① **执行入口层**（模块加载、实例化与调用入口）；② **宿主交互层**（host function、上下文注入与结果回传）；③ **资源约束层**（fuel、内存和中断语义限制）；④ **错误观测层**（trap、超时和权限失败映射为稳定错误）；⑤ **ABI/capability 层**（可选兼容字段承载 schema、`cap_slot`、pure policy hook 与 `ModuleContext` 元信息）；⑥ **工件完整性层**（校验持久化存储 hash 与 compiled-cache wrapper/compatibility domain）。
- **沙箱与缓存边界**：执行器必须可观测、可中断，资源限制优先保证宿主安全；新 ABI/schema 字段保持 optional/default compatible，不把 agent-os 参考实现升级为 Oasis ABI 替代品；pure policy hook 只判定、不产生递归副作用，`cap_slot` 未声明或冲突时 fail closed；`max_gas=0` 回退到配置 fuel，epoch 与 memory limiter 保证可抢占和有界资源；compiled cache 按 engine/OS/arch 隔离，损坏缓存降级为 miss，storage lifecycle 仍由 root world-runtime authority 拥有。
- **预热边界（`WasmExecutor::prepare_module`）**：可在测量和调用前校验原 WASM hash 并填充同一执行器的 compiled cache；只编译，不执行 guest、不注册模块或授予权限。实际 `call` 保留原校验与限额，缓存 miss 的冷编译仍计入调用耗时。legacy 固定输入基线在 bootstrap 首次调用前准备模块，保留 2 秒调用限额；报告范围仍包含 bootstrap 和准备耗时。

### 4.2 Wasmtime Cargo 功能选择与执行兼容

执行器使用 Core WASM、Cranelift 和同步 `Module/Store/Linker/TypedFunc` 调用。Wasmtime 的 Cargo 功能通过[执行器 manifest](../../../crates/oasis7_wasm_executor/Cargo.toml)显式选择，减少未使用的宿主能力及其 Rust 构建依赖；实际 WASM proposal、fuel、内存、NaN 和正式回放配置继续由执行器的 `Config` 构造统一设置。

| 功能选择 | 设计依据与边界 |
| --- | --- |
| 保留 `std/runtime/cranelift`、`parallel-compilation`、`wat` | 支持新模块编译、同步执行、并行编译 guest 函数及现有 `Module::new` 文本输入能力。并行编译影响运行时首次加载延迟，不能仅按 Rust 构建时间裁剪。 |
| 保留 `gc` 及三个 collector、`threads` | Wasmtime 49 的 `wasm_reference_types`、`wasm_exceptions` 配置 API 依赖 `gc`，`wasm_threads` API 依赖 `threads`。`wasm_gc(false)` 不代表可删除 Cargo `gc`；保留 collector 集合及选择顺序，避免改变现有 reference/function-reference 支持与资源行为。 |
| 保留 `anyhow/backtrace/demangle/addr2line` | 保留错误转换和诊断信息；结构化失败及其文本可能进入 runtime 事件，不能把诊断变化一概视为无共识影响。 |
| 不启用 component/WIT、`async/debug`、`stack-switching`、`compile-time-builtins` | 当前执行路径没有组件、异步宿主调用、guest 调试或自定义编译期 builtin；保留同步 epoch trap。调整时须检查上游功能依赖，避免其他功能重新启用整个功能族。 |
| 不启用内置 `cache`、`profiling`、`pooling-allocator`、`coredump/debug-builtins` | 当前使用自建 serialized artifact cache 和默认 on-demand 分配器，没有配置对应宿主能力。内置 `cache` 与 `Module::serialize/deserialize` 是独立功能。 |

功能裁剪沿用现有[确定性执行要求](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)，不以 Wasmtime 版本号相同推断语义自动相同。修改功能集合时须复核上游 `Config` 的条件默认值，在完整功能与候选功能下运行同一组 guest 回归，比较三种同步 ABI 的 `ModuleOutput`、reference/call-ref、NaN 位模式、正式回放 relaxed SIMD、fuel、epoch 和失败映射；世界事件/hash 仍由 runtime 回归验证。[执行器功能回归](../../../crates/oasis7_wasm_executor/src/tests/engine_contract.rs)验证可观察结果与新执行器的磁盘命中，既有资源限制和损坏恢复回归继续适用。

Cargo 功能变化可能改变 engine compatibility key；缓存继续以 `precompile_compatibility_hash` 隔离并校验 wrapper/version/checksum，允许旧缓存正常 miss 后重编译。缓存 key 或原生编译工件字节一致不作为确定性执行的判据，也不得为维持命中而绕过兼容检查。

## 5. 关键运行流程

<a id="sr2-host-publication"></a>
### 5.1 请求、执行、usage、prepare、publish

1. decode/version/UTF8 byte/U64/resource bounds；拒绝 malformed、unknown enum/fields/version，保留原 opaque payload bytes。
2. 验证 world/branch/request/module/version/instance/interface/wasm、manifest、activation、descriptor 与 schedule exact identity；读取并 rehash artifact，hash before compiled cache；unknown schedule/schema 拒绝。
3. 验证 canonical bytes/digests 和 detached proof/trust root/epoch/inclusion；proof 不可达只 blocked，不 unsigned downgrade。
4. 当前 gate 必须 `verified_serviceable` 且 compatibility/head-continuity/finality-append 全部 verified；否则对所有受影响 NEW intents 保持 count=0/effects=0、state/resources 不变，保留历史 receipt。无 finality 时 local audit 不是 finalized decision。
5. 根据 final committed canonical block/activation 选择版本；重新检查 live permission、resources、expiry、target 和 explicit lineage，旧 acceptance/quote 无执行优先权。
6. bounded deterministic execution 后 validate output/effects/emits/caps、`fuel_used<=fuel_limit`、input/output bounds、journal lexicographic `era/event_id` 与 checked amounts；unsupported/not-used access 为 0，supported but uncharged actual access 可非 0。
7. 构建 [R5 execution/receipt cores][r3]，先核验 `execution_id`，再 hash `receipt_core`；staged charge/state/effect/emit/decision/journal/cache/schedule mutation 全部基于同一 immutable base，winner 与 exclusive loser 同 transaction。
8. validate all prepare steps、durability/journal/backpressure 与 canonical append。单一不可失败 publication seam 安装；durable commit 后输出 original receipt，detached inclusion 同时绑定 `execution_id`/`receipt_id`/version/activation。同 wrapper 错 block 不可接受。
9. Retry same immutable key/hash 返回 pending/decision/receipt；changed body 拒绝。Crash before durable seam 无效果或完整 committed transaction；after durable seam 不重跑 WASM、重扣费或发送新 effect identity。

Failure matrix：decode/identity/trust/gate/precondition/execution/output/usage/prepare 任一失败均不发布新的 state/effects/charges/success receipt；only verified canonical decision 可以结束 pending。任何 post-prepare injected failure 保持 registry/instance/artifact/schedule/resources/event era/journal/receipt 原基线。Publish 是已准备的不可失败安装，不能在半发布后调用 fallible validator；持久恢复须通过 transaction commit marker 区分完整与未提交。

当前依赖补丁基线为 [`Cargo.toml`](../../../crates/oasis7_wasm_executor/Cargo.toml) 与 `Cargo.lock` 锁定的 [Wasmtime 48.0.12](https://github.com/bytecodealliance/wasmtime/releases/tag/v48.0.12)（配合 `wat >=1.254.2, <1.255.0`；在 `Rust 1.96.0` 工具链下承接安全补丁基线，`49.0.6` 仍受上游通告覆盖而 `50.0.4` 依赖 `Rust 1.97`），覆盖 typed `i31`/`nullref` 类型检查（RUSTSEC-2026-0422）、跨 Engine struct supertype 类型混淆（RUSTSEC-2026-0423）、borrowed resource transfer 内存计量（RUSTSEC-2026-0424）以及既往组件流类型 panic（[GHSA-9pvw-hwfg-92h5](https://github.com/bytecodealliance/wasmtime/security/advisories/GHSA-9pvw-hwfg-92h5)）与 aarch64 大型 `br_table` 错误跳转（[GHSA-mghf-wjfp-p5xm](https://github.com/bytecodealliance/wasmtime/security/advisories/GHSA-mghf-wjfp-p5xm)）同代补丁范围。当前 Core WASM 路径显式关闭 WASM GC，未启用 component-model；升级依赖不等于已证明当前配置可被利用。任何跨主版本或补丁版本切换（如 `48.0.12` 与 `49.x`/`50.x` 之间）继续遵守完整执行集合停机、精确版本回读和禁止异构版本混合加入的维护边界；依赖更新不授予部署或正式世界激活，执行器 feature、fuel/epoch/NaN 配置与缓存兼容校验保持原合同。

## 6. 接口与数据合同

### 6.1 目标类型、Hash 域与核心入口

关键入口覆盖 WASM 执行入口、host function 接口、资源限制配置、执行错误映射、`ModuleManifest.abi_contract` / `ModuleEffectIntent.cap_slot` / pure policy hooks，以及 serialized compiled artifact cache 与持久化工件 hash 校验。唯一字段 authority：[types](wasm-interface.md#sr2-types)、[execution cores/wrappers][r3]、[metering][r5]、[migration](wasm-interface.md#sr2-migration-contract)；runtime pending/activation/external authority：[lifecycle](../module/module-lifecycle.md#sr2-pending-contract)。

`H(domain,body)=SHA256(UTF8(domain)||0x00||CanonicalCBOR(body))`，execution/result、receipt、intent/request/decision、external effect、activation、migrated、attachment 各使用明确 versioned domain。Canonical CBOR 使用 shortest unsigned integer、definite length、canonical encoded-key map order、unique keys/no floats，semantic arrays 保序，sets 按 complete key 排序去重；`ContentRef` commits `digest+byte_length`，locator 不属于 authority。`Id` 为 UTF8 `1..256` BYTES 无归一化；所有 `U64` 为 lossless canonical decimal JSON string、checked max `18446744073709551615`；counts `0|1` 为显式 JSON integer exception。Local timestamp/self-id/signatures/递归 containing-block proofs 不进入 core。`ExecutionIdentity` wrapper scope 只继承 `execution_core`；`ModuleExecutionReceipt` wrapper 只继承 `receipt_core.execution_core`，无 duplicate scope。仅 `committed_success` 是 execution receipt；no-effect rejected/expired/replan/terminated 属 `IntentDecision`，不允许 `committed_rejection` 偷渡。

<a id="paid-regex-diagnostics"></a>
### 6.2 受控 regex 原诊断协议（target）

Rule 路由必须保留与原 Hot `regex::Regex::new` 相同的合法匹配、非法 pattern 首因和完整错误文本。既有 v1 请求/响应及消费者保持原协议；承载完整诊断的新能力使用显式 v2 模式，不静默降回 v1。worker 与 Hot 的 regex 版本、features 和语义配置必须在准确候选版本验证，不从相同 crate 名或 bool fixture 推定等价。

v2 使用显式 `regex-batch-v2` / `--oasis7-native-bound-regex-worker-v2` 模式；v1 handshake 的原字节不增加能力字段。v2 不继承 v1 的固定 pattern/text/request/work 上限或 min-clamp，也不添加固定 1MiB 诊断上限。其有限输入、输出和真实进程峰来自调用方 `WorkerLimitsV1` 与同一预算池；v2 流式接收不先构造 maximum-output 父缓冲，因此进程峰仅加实际成功 `Vec` 根/元素及原进程开销，诊断按实际长度另付，不把输出 quota 自身当已存在图重复持费；具体 Rule 调用者须先为真实源、请求编码和 worker 峰准入，不把协议成功当作选择资格。

外帧保持 `tag=0` 与 `u64BE` payload 长度；v2 内帧固定 24 字节：`RGX2` 四字节版本、`u8` 状态（0 成功/1 非法/2 资源拒绝）、三字节零保留位、`u64BE` count 或首非法 probe index、`u64BE` diagnostic 字节长度。成功正文为 count 个 0/1；非法正文为完整 UTF-8 `Display`。`status=2` 仅携首超限 probe index，diagnostic 长度为零且无正文，用于实际调用方输出额度不足，映射 typed Limit，绝不截断成业务诊断。父进程先检查固定头、checked `usize` 转换、caller 输出额度及外帧精确长度，再按实际诊断长度独立预付根与 `String` backing，之后才接收正文；进程峰 reservation 不借作逃逸诊断的持久费用。`u64` 长度覆盖当前 64-bit 原源表示域，不从任意无界 Hot 输入推定有限预算一定足够。

v2 的非法 pattern 响应包含固定版本/状态、probe index、UTF-8 字节长度和原 regex 错误文本。子进程在已准入且实际执行的进程峰/RLIMIT 内格式化；父进程先读取固定头，检查版本、index、长度和调用方输出额度，再预留 `String`/root 后接收正文、验证 UTF-8，返回值先于 reservation 析构的诊断 owner。超限是 typed resource failure；未知版本/非法协议是协议失败，不截断后冒称原文，也不在 host 无界重编译来补诊断。

为保持原逐条 `shape→regex` 次序，最小正确接线可在每个 regex 的原 prepare 位置同步执行 validation probe，匹配时对相同不可变 pattern 与借用 text 使用真实 worker。不得跨尚未验证的后续 shape 批处理以优化首错。已验证 pattern 在同一真实 binary/profile 的匹配阶段再次报非法，按一致性失败处理，不静默形成新的业务判定。调用期间不得持 Runtime context loan，进程 allocator/poll 继续消耗原连续预算。v2 的 `_with_work` 入口在请求编码/写入、worker 等待轮询、固定响应头读取和按真实诊断长度进行 zero/read/UTF-8 扫描之前调用同一 `work(visits, bytes)`；返回 false 为 typed Work，调用方恢复原首因，不能转 domain invalid。普通入口薄委托其 allocator 的连续 work 并保留原 Admission cause，不能两处重复收费。缺平台能力的 `Unsupported` 保留为明确失败，不能记为 false match 或成功 provider。

验收覆盖准确 HEAD 的 Linux 真实 worker 正向/非法 pattern 原文本、v1 兼容、未知 v2、错误长度/UTF-8/index、诊断上限、低资源/取消、父子进程峰及 owner 生命周期；组件 fixture 不代替真实进程或完整 Rule route 验收。

## 7. 状态、事务与持久化

accepted pending != committed effect != durable receipt != published consumer。Immutable pending request 与 terminal durable index 分离；activation、schedule 和历史 payload 不因最新版本而重写。Snapshot+tail 包含原 request/lineage/winner、journal era、state/resource hashes 与 receipt identities；restart 返回 original terminal record。历史 reexecution 只 audit compare，不替代 recorded result/charge；旧价格重算禁止。

## 8. 部署、安全与运行约束

Production external proof、trust root、branch 与 authority snapshot 必须 actual readback。Current local effect signer、prototype finality、provider response、CI 只能证明各自层。Unknown scheme/key/manifest、missing proof bytes、不兼容 runtime 均 fail closed。本地编译遵循[开发流程规范](../../engineering/workflow/source-of-truth.md)，默认使用各 worktree 的 target；本次没有实际 runtime/provider/browser 执行。

## 9. 质量与容量

Required tier 为 candidate-bound deterministic fault fixtures：每个 step 注入 failure、检查 full bytes/state/resource/journal/charge/receipt 相等；same inputs/core 更换合法 detached inclusion wrapper 不能改变 core IDs。Full 增加真实 canonical proof、多节点恢复和 consumer evidence。预算沿用 PRD fuel/memory/output 与 current compute/electricity ceil-KiB formula，clock/reset/cache variation 不改变费率/ID；不存在本次 benchmark pass。

## 10. 兼容、迁移与回滚

旧 `wasm-1` optional/default、CBOR fixtures、compiled cache version/checksum/domain 和损坏 miss 保留。修改 capability、sandbox limits 或 cache 格式时，必须同步更新 ABI 兼容与损坏恢复测试。新目标 schema/version 使用独立 closed records；unknown 新版本拒绝，不要求旧 ABI 突然携带新字段。Activation 与 migration [lifecycle sequencing](../module/module-lifecycle.md#sr2-migration-publication) 明确旧字节/旧 schedule retained；回滚经治理新记录，不撤销历史 committed effects。

<a id="wasmtime-49-coordinated-release"></a>
### 10.1 Wasmtime 跨版本执行等价与协调发布边界

Wasmtime 49+ 将 bulk operation（如 `memory.fill`、`table.init`）的 fuel debit 移到操作成功完成后；同时触发越界与 fuel 不足的调用，48.x 与 49+ 会分别返回 `OutOfFuel` 与 `Trap`。两者都拒绝调用且不发布 guest state/effects/output，但 runtime 将结构化失败写入 `ModuleCallFailed` 或 `ActionRejected`，其内容进入 tick `events_hash` 和 block hash。因此相同 state root 不能证明两个引擎可共同执行/验证同一候选。当前 tick `executor_version` 是 crate package version，不标识或强制校验 Wasmtime 依赖版本。

[非空业务与版本边界回归](../../../crates/oasis7_wasm_executor/tests/version_switch_equivalence.rs)在 `L0` 执行器层对当前锁定的 `Wasmtime 48.0.12` 固定输入与独立固定预期哈希覆盖：① 三种同步 ABI（`multi`、`packed`、`sret`）与 Native 参考实现、`WasmExecutor::new`、`WasmExecutor::new_for_deterministic_replay`、`PreparedWorkerModuleV1` 及 Linux `BoundedWorkerSandboxV1` 密封子进程（含 `call_to_audited_usage_v1` 与 `check_native_replay_request_v1` 原生回放请求摘要预检）在非空付费业务状态转移、`effects`/`emits` 与输出字节上的一致性，以及所有 `memory_init_cow(false)` 确定性计量路径（`new_for_deterministic_replay`、`PreparedWorkerModuleV1`、`BoundedWorkerSandboxV1`）在 `WasmExecutionUsageV1` fuel/output 计量、ceil-KiB 费用与 canonical `execution_id`/`receipt_id`/`state_root`/`events_hash`/`block_hash` 上的精确相等（同时显式实测 `WasmExecutor::new` 默认 `memory_init_cow(true)` 会跳过 active `(data ...)` 段实例化 `memory.init` fuel 扣减——受测 358 字节数据段样本差 `361` fuel，在紧缩预算 `4351 < max_gas < 4712` 下导致 `Ok` vs `OutOfFuel` 分叉，因此计量共识/正式回放路径严禁与 `memory_init_cow(true)` 混用）；② `compiled_cache_dir` 持久编译缓存在冷重启磁盘命中、磁盘损坏回退重编译与跨配置 `compiled_engine_fingerprint` 隔离下的等价恢复；③ `max_gas`、`max_output_bytes`、`memory.grow`、`call_indirect` 越界及 `memory.fill`/`table.init` 越界+低 fuel 组合边界（验证 `state_root` 不变而 `OutOfFuel` 与 `Trap` 在 `events_hash`/`block_hash` 分叉）。`World::from_snapshot` 与运行时持久 journal/event 恢复（仅消费已记录终态事件而不接收 `ModuleSandbox` 重跑 guest WASM）由 `oasis7_runtime` 层回归（[`crates/oasis7_runtime/tests/wasm_executor.rs`](../../../crates/oasis7_runtime/tests/wasm_executor.rs) 与 [`crates/oasis7_runtime/tests/suites/module_lifecycle.rs`](../../../crates/oasis7_runtime/tests/suites/module_lifecycle.rs)）承接，不以 `L0` 执行器局部测试代签。

上述证据严格区分三层边界：① **可复现工件构建**（由 canonical Docker builder 与 `Cargo.lock` 约束字节码和依赖身份）；② **非空业务执行与恢复等价**（`L0` 执行器执行/编译缓存恢复等价由 `version_switch_equivalence.rs` 与 `engine_contract.rs` 在受测平台上证明，运行时 `World::from_snapshot` 持久事件恢复由 `oasis7_runtime` 回归承接）；③ **目标宿主生产部署精确回读**（仅能在维护停机窗口内由完整执行集合对目标 lockfile 工件实际回读证明）。引擎依赖升级必须采用同一 world 的完整执行集合协调切换：所有能够 author 或独立 execute/validate tick 的进程须在维护边界全部停止，在完整目标 lockfile 精确版本工件回读通过后才恢复；不得使用重叠 48/49/50 执行窗口。具体 inventory、quiescence、readback、恢复与回滚 hold 见 [Wasmtime49 维护流程](../../p2p/blockchain/wasmtime-49-coordinated-maintenance.runbook.md#wasmtime-49-maintenance)。现有单节点升级、health/preflight、checkpoint 检查或 Linux 单平台 crate 回归均不构成自动 fleet engine admission fence，也不覆盖未执行的跨 OS 宿主（如 `darwin-arm64` / Windows `--features wasmtime` 生产主机回读）或线上 Stage S1 宿主接线；无法控制完整执行集合时阻断部署。此说明不增加协议字段或错误归一化。

历史 journal recovery 消费已记录的失败事件，不重跑 guest WASM；不得用新引擎版本的错误分类重写旧事件、confirmed receipt 或历史 hash。PR 合入只交付依赖、回归验证入口与发布约束，不证明实际 fleet homogeneity，也不授权部署。实际维护仍需独立授权和新鲜运行证据。历史分析及证据边界见 [runtime disposition](https://github.com/nil-studio/oasis7/issues/4269#issuecomment-5972995460) 与 [协调发布设计](https://github.com/nil-studio/oasis7/issues/4269#issuecomment-5973104108)。

## 11. 验证设计与可追溯性

<a id="sr2-dc5-semantic-validator"></a>
### DC-5 target attachment semantic receiver

Physical closed JSON receiver 是 [actual target schema](../../testing/schemas/world-execution-state-sync-attachment.schema.json)，attachment 字段 authority 和 actual scenario receiver 为 [GWSC](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-dc5-attachment)。以下算法是目标 semantic validator，未实现；JSON Schema 或 fixture pass 不能代替它。
1. Validate shape/version，再 semantic UTF8 bytes、lossless U64 maximum、GitOid40 commit/commit/tree readback 与 Hash32 区分；diagnostic code 分别 `utf8_id_byte_bound`、`u64_out_of_range`、`u64_noncanonical_decimal`、`git_object_type_mismatch`、`hash_domain_mismatch`。
2. Resolve `execution_attachment`/`state_sync_attachment` 和所有 evidence/proof refs；fetch bytes、check `byte_length+digest+proof` body，locator 变更但相同 bytes 不改变 identity；missing/unreadable/wrong proof bytes blocked。
3. Join exact scope/candidate（`source_oid`/`integration_base_oid`/`tested_tree_oid`/`execution_version`/`protocol_version`/`test_contract_version`）与 canonical window start/end heights+hashes；禁止混候选、嵌套 scope shadow 或另一个 window。
4. Require complete cases、transition strictly increasing sequences、真实 `last_trusted`/observed head、manifest/version、compatibility/head/finality verdict、affected operations/blocker/meaningful `next_step` evidence。`verified_serviceable→stale_catching_up→verified_read_only→verified_serviceable` 与 `conflict→unavailable_isolated` 皆须覆盖。Chain recovery alone 仅 read-only；health/reconnect 不升级 authority。
5. 每 row 新 receipt refs `length=count 0|1`；count 1 需 exact successful canonical receipt/core/decision/proof；nonserviceable、invalid governing manifest/head/finality 为 count 0 / effects 0、`before==after` state/resources。不得混入 historical receipts 充数；historical receipt bytes 不变。
6. 校验 admitted explicit exclusive set lineage sum `effective<=1`；independent 不取消；loser/reject/expire 无 mutation；pending 恢复以新 live conditions revalidate，outage 不延长 expiry。Validate generation/predecessor 与 canonical first-effective ordering。
7. Consumer sample joins `transition_sequence`/intent/version、visible grade/disposition、last trusted boundary、operation/blocker/`next_step`；证据必须实际可读并对应 original/replacement，不接受 template/`not_collected`/author-set pass。
8. Compute combined verdict only after all joins/proof/scenarios succeed；任何 missing/conflicting/incompatible 或 coverage gap 使 blocked，保留精确诊断与 evidence，绝不从本地 metrics 或 schema valid 推断 DC-5 full pass。

### 11.1 验证映射表

> <a id="exec-val-shared-boundary"></a>**本表共用执行基线**：各行现有测试均为 located partial baseline（本次仅文档合同采纳、未运行）；实际实施须在同一 `candidate` / `world` / `window` 下绑定 `required` deterministic fault fixture 与 `full` canonical/proof/consumer readback。

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [req-dcs-005](../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-005) | [sr2-dc5-semantic-validator][r1] | actual same-candidate semantic attachment | `DC5-01..05`、`SR2-RT-01/09`：swap candidate/world/window、缺 proof/consumer、regressing head、缺 append、waiting intent proof revoked 及 full 三端 join；[located partial source](../../../scripts/tests/game-world-state-sync-commit-module-required.test.sh) | GWSC `#sr2-qa-negative-matrix` / Task candidate artifact | schema pass 无真实 proof；同表首 [基线][r6] |
| [req-dwe-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001) | [sr2-host-publication][r4] | successful receipt bound to charge/state and no partial output；专业约束 [execution contract][r3] | `MET-02`、`SR2-RT-07/08`：overflow/fuel/balance/collection 与各 prepare failure（`oasis7_wasm_executor/src/tests.rs`、`module_output_publication_transaction_regressions.rs`）；[located partial source][r7] | required before/after roots/journal/receipt comparison | located tests 未覆盖全目标；同表首 [基线][r6] |
| [req-dwe-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004) | [sr2-host-publication][r4] | old schedule recorded, local clocks excluded；专业约束 [metering contract][r5] | `MET-01`、`SR2-RT-10`：改变 clock/reset/degraded/current prices 仍保持相同 core IDs/charges 与原 schedule full replay；现行窗口局部回归 [oasis7-node-wasm-metrics-monitor.test.py](../../../scripts/tests/oasis7-node-wasm-metrics-monitor.test.py)（原 `.test.sh` 已按 `#7378` 清退） | candidate-bound canonical bytes and replay | process metrics 不是 authority；同表首 [基线][r6] |
| [req-dwe-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003) | [sr2-host-publication][r4] | pending replacement and version authority | `LIN-01..04`、`ACT-01`、`SR2-RT-02..05`：双 winner 顺序、reservation/pre/post commit crash、新旧 activation（`governed_module_lifecycle_transaction_regressions.rs`）；[located partial source][r7] | lifecycle + GWSC runtime scenarios | current prepared seam 非完整 durable lineage；同表首 [基线][r6] |

## 12. 决策、长期风险与未决问题

### 12.1 SR2 runtime 十组目标 fixture allocation

每行是目标 fixture contract；`required` 为同候选 deterministic test，`full` 为同候选真实 canonical/proof/consumer readback。尚未运行；现有 narrow tests 仅作 partial locator，全部结果必须写 candidate-bound actual evidence，不伪造未来 task IDs。

| Group | 注入与步骤 | 必须断言 | receiver / QA 关联 / current partial locator |
| --- | --- | --- | --- |
| SR2-RT-01 | submit/recovery 前 loss finality，再 reconnect | pending/expiry 不延长，0 receipt/effect/charge，state/resources 不变 | `#sr2-dc5-semantic-validator`；`DC5-03..05`；`effect_publication_transaction_regressions.rs` |
| SR2-RT-02 | original/replacement/withdrawal 两 canonical orders、same-block tie、duplicate transport、snapshot-tail restart | first effective one winner，exclusive losers 0，reject/expire 仅自身，independent 能成功 | lifecycle `#sr2-pending-contract`；`LIN-01..04`（现 Agent ledger 非通用测试） |
| SR2-RT-03 | recovery 时撤权、耗尽 resource、旧 quote 过期 | fresh revalidation reject/replan/expire，不 partial publish | lifecycle `#sr2-pending-contract`；`DC5-05`；`module_runtime_tests.rs` due-preflight |
| SR2-RT-04 | activation 前/at/后、old submit/new finalize、cross-version replacement | finalized block 选版本，最多 1 effect，无 payload translation | lifecycle `#sr2-activation-contract`；`ACT-01`/`LIN-01`；`governed_module_lifecycle_transaction_regressions.rs` |
| SR2-RT-05 | missing/conflicting activation/historical artifact、改变 current price | restore fail-closed，historical bytes/schedule/charges 不变 | lifecycle `#sr2-activation-contract`；`MET-01`；`module_store.rs` |
| SR2-RT-06 | forged/wrong world/request/provider/key/digest/root/branch/orphan receipt，exact duplicate | 无 unverified effects，original duplicate stable，无 production self-sign fallback | lifecycle `#sr2-external-contract` / release `#sr2-release-trust`；`RCP-01/02`；`effect_publication_transaction_regressions.rs` |
| SR2-RT-07 | two-object migration second fail、output cap/hash mismatch、each prepare failure | 全部旧 bytes/registry/artifacts/schedule/resources/fees/events intact，success replay root equal | lifecycle `#sr2-migration-publication`；`MIG-01/02`；`module_instance_publication_transaction_regressions.rs` |
| SR2-RT-08 | old SDK/manifest golden/defaults、old/new event exact replay、unknown new version | current wire 兼容，new unknown fail-closed，不混 marker/content address | interface `#sr2-migration-contract`；`MIG-03`；`module_input_cbor.rs` / `module_lifecycle.rs` |
| SR2-RT-09 | attachment swaps/missing/digest wrong/mixed tree/consumer blocker missing | schema+semantic reject，不 DC5 pass，new nonserviceable count 0 | `#sr2-dc5-semantic-validator`；`DC5-01..05`；`game-world-state-sync-commit-module-required.test.sh` |
| SR2-RT-10 | clock/reset/degraded/cache/uncharged-supported access 变化 | core ID/state/root/fees 不变；actual access counts 不因 zero coefficient 清零 | `#sr2-host-publication`；`MET-01/02`；`oasis7-node-wasm-metrics-monitor.test.py`（原 `.test.sh` 已按 `#7378` 清退） |

### 12.2 QA 十七负例在 runtime authority 的精确分配

同一候选/世界/窗口选择规则与 proof tier 继承上一表；schema negatives 只能证明 shape，runtime fault 证明 mutation，full 才证明实际 combined evidence。完整 QA receiver [GWSC negative matrix](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-qa-negative-matrix) 与本表是分层分配而非重复 authority。

| Case | exact receiver | 注入 → assertion | required / full proof boundary |
| --- | --- | --- | --- |
| DC5-01 | `#sr2-dc5-semantic-validator` steps 2/3 | swap candidate/world/source/window → invalid/blocked | structure+semantic joins / actual attachments |
| DC5-02 | `#sr2-dc5-semantic-validator` steps 2/4/7 | remove attachment/proof/transition/consumer 或 template → blocked | schema/ref fixtures / actual bytes |
| DC5-03 | `#sr2-dc5-semantic-validator` steps 4/5 | head regress/manifest conflict/compat mismatch/orphan finality → no service/count 0 | runtime fault / canonical proof |
| DC5-04 | `#sr2-dc5-semantic-validator` step 4 | history chain 有效但 append/version 缺失 → read-only/count 0 | gate fixture / actual sync+execution |
| DC5-05 | `#sr2-host-publication` steps 4/5 | green reconnect 后 waiting intent proof revoked → revalidate/zero effects/real blocker | fault / consumer readback |
| RCP-01 | lifecycle `#sr2-external-contract` | request/target/block/hash 错或 proof 不可达 → unverified/rejected zero effects | trust fixture / provider+canonical bytes |
| RCP-02 | release `#sr2-release-trust` | local signer/provider/CI 冒充 proof → reject | negative fixtures / external trust readback |
| LIN-01 | lifecycle `#sr2-pending-contract` | activation original/replacement races both orders → one winner losers 0 | runtime / actual consumer+proof |
| LIN-02 | lifecycle `#sr2-pending-contract` | same-hash duplicate then changed hash → stable result then no-mutation conflict | idempotency fixture / cross-entry retry |
| LIN-03 | lifecycle `#sr2-pending-contract` | dangling/cycle/world-subject mismatch/regressed generation → reject, independent unaffected | lineage fixture / actual snapshot |
| LIN-04 | lifecycle `#sr2-migration-publication` | crash reservation/prepublication/postpublication → none or one durable winner, no rerun | restart fixtures / durable actual journal |
| MIG-01 | lifecycle `#sr2-migration-publication` | missing declaration/bad from-to/hash/artifact/state → old state/version retained | migration fixture / retained bytes readback |
| MIG-02 | lifecycle `#sr2-migration-publication` | oversize/noncanonical/namespace/forged context → whole abort | bounded fixture / runtime replay |
| MIG-03 | lifecycle `#sr2-migration-publication` | old bytes across migration+restart → exact state/hash/receipt, no rewrite | replay fixture / actual snapshot-tail |
| MET-01 | `#sr2-host-publication` + lifecycle `#sr2-activation-contract` | change price/schedule after commit → historical cost unchanged | replay fixture / recorded receipt |
| MET-02 | `#sr2-host-publication` steps 6/7 | count/charge overflow/fuel/balance/unsorted → no partial charge/state/effect | bounds fixture / runtime transaction |
| ACT-01 | lifecycle `#sr2-activation-contract` | client/time/candidate block disagrees → finalized activation selects; missing proof 0 effect | boundary fixture / canonical proof |

Additional encoding fixtures target exact semantic receiver: multibyte 256-byte overflow despite JSON character bound; U64 max/max+1/`>2^53`/leading zero/exponent; Git SHA256 confusion and commit/tree swap; conflicting shadow scope; `committed_rejection` receipt; `execution_core` hash mismatch/circular inclusion; locator-changed same-bytes identity equal; matching digest wrong proof body; supported uncharged access incorrectly zeroed. Each rejects before authoritative mutation except valid equivalent-locator case; these are planned, not executed.

选择 core/wrapper 分离防递归 hash，选择 canonical successful receipt count 防 rejection 冒充效果。Current JSON `receipt_leaf_hash`/domain、local signer 与 target `H` 无替代关系。完整 durable implementation、P2P proof、consumer adapters 由各专业 owner 实现并由 QA fresh full evidence 解除；本次仅 author/check source。SC-9 八完整 proof cells、required provider-backed API parity、full 真实 headed desktop/narrow S6 与 provider-backed Agent parity 保留 [GWSC SC9](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-sc9-eight-cells)，generic runtime scenarios 不 discharge 工业 gameplay obligation。

[r1]: #sr2-dc5-semantic-validator
[r2]: #exec-demand-shared-boundary
[r3]: wasm-interface.md#sr2-execution-contract
[r4]: #sr2-host-publication
[r5]: wasm-interface.md#sr2-metering-contract
[r6]: #exec-val-shared-boundary
[r7]: ../../../crates/oasis7_runtime/tests/suites/module_lifecycle.rs
