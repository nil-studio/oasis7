# oasis7 Runtime：WASM 执行器接入（设计分册）

- 专业 owner：`wasm_platform_engineer`；状态：active professional authority（目标合同不等于已实现）。
- 对应设计文档：`doc/world-runtime/wasm/wasm-executor.design.md`；稳定证据入口：[`evidence.md`](evidence.md)。
- 内容审读基线：`nil-studio/oasis7`，源提交 `9c41d57b4436f71f0cf9b481043d882cfdc551ed`；内容整理日期：2026-09-26。
- 独立审读与实际实现/测试候选证据由该 task evidence 记录；此处不预报审读通过、runtime capability、发布或 full proof。下方既有条款仍有效；仅显式日期/历史基线条款按其证据范围解释。

<a id="sr2-acceptance"></a>
## SR2 具体目标验收与专业承接

> **SR2 领域用例共用边界**：以下五组专业接受条件的目标字段、算法与恢复条件统一由 [interface 有效执行 core / wrapper 合同](wasm-interface.md#sr2-execution-contract)承接；`required` codec/deterministic fixture 与 `full` actual finality/candidate artifacts 属于不同验证层，本次仅文档采纳、未运行。

<a id="sr2-domain-case-1"></a>

### RCP-01 / RCP-02 专业接受条件

输入：wrong request/target/block/digest、不可获取 proof、local signer/provider/CI 伪装。断言：不计 success；external trust/finality 检查失败；新 effects=0。精确设计见 [RCP-01 / RCP-02 合同](wasm-interface.md#sr2-execution-contract)；跨域 proof/publication 外部接收器见 [host publication](wasm-executor.design.md#sr2-host-publication)。

<a id="sr2-domain-case-2"></a>

### MIG-01 / MIG-02 / MIG-03 专业接受条件

输入：wrong from/to/hash、oversize/noncanonical output、namespace/caller forgery、旧 bytes 跨迁移 restart。断言：拒绝完整 staged publication；old bytes 保留；重放 recorded hashes 一致。精确设计见 [MIG-01..03 合同](wasm-interface.md#sr2-execution-contract)；跨域外部接收器见 [migration publication](../module/module-lifecycle.md#sr2-migration-publication)。

<a id="sr2-domain-case-3"></a>

### MET-01 / MET-02 专业接受条件

输入：历史 commit 后改价、overflow/fuel/balance 不足、unordered 访问。断言：历史费用不变；提交前拒绝；free coefficient 不抹 actual access。精确设计见 [MET-01 / MET-02 合同](wasm-interface.md#sr2-execution-contract)；跨域外部接收器见 [metering contract](wasm-interface.md#sr2-metering-contract)。

<a id="sr2-domain-case-4"></a>

### ENC-01 专业接受条件

输入：UTF8 > 256 bytes、U64 max/max+1/`>2^53`/leading0/exponent、GitHash 混用/tree swap、scope 冲突。断言：strict receiver 拒绝；max lossless roundtrip；CBOR/JSON shape 区分。精确设计见 [ENC-01 合同](wasm-interface.md#sr2-execution-contract)；跨域外部接收器见 [GWSC negative matrix](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-qa-negative-matrix)。

<a id="sr2-domain-case-5"></a>

### HASH-01 专业接受条件

输入：detached inclusion 变化、circular inclusion 进入 core、matching digest 错误 proof body、locator 改变。断言：同 core IDs 稳定；fake inclusion 拒绝；same bytes locator 不改变 content identity。精确设计见 [HASH-01 合同](wasm-interface.md#sr2-execution-contract)；跨域外部接收器见 [DC-5 semantic validator](wasm-executor.design.md#sr2-dc5-semantic-validator)。

既有所有成功标准、验收、limits、公式、historical identities 和能力限制保留；下表逐项承接到 [精确 target 设计](wasm-interface.md#sr2-execution-contract)，typed 字段共用 [interface types](wasm-interface.md#sr2-types)；build/signature/SDK/metrics 局部结果均不证明 canonical 世界效果。

> <a id="exec-prd-sr2-shared"></a>**下表共用设计接收与验证边界**：① **设计接收**：各行均承接至 `[有效执行合同](wasm-interface.md#sr2-execution-contract)`，下方第 4–7 章继续规定条款内具体 limits/policy/tooling；② **验证边界**：现有局部回归入口为 `[oasis7_wasm_executor/src/tests.rs](../../../crates/oasis7_wasm_executor/src/tests.rs)`，完整目标场景见配对设计 `§11.1` / `§12`；本次仅文档采纳，运行 proof 未执行。

| 原 obligation identity（下方完整原文） | 具体承接结果 / 适用条件 | 精确设计 receiver | 验证范围 / evidence |
| --- | --- | --- | --- |
| [E1 原文](#sr2-obligation-e1) | E1：选择 WASM 引擎并完成配置结构体与沙箱实现骨架 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E2 原文](#sr2-obligation-e2) | E2：Wasmtime fuel + epoch 中断与调用前 limits 预检及错误码映射 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E3 原文](#sr2-obligation-e3) | E3：按 `wasm_hash` 的 LRU 编译缓存与按引擎/宿主兼容域隔离的 serialized artifact 磁盘缓存 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E4 原文](#sr2-obligation-e4) | E4：按 `ModuleKind` 调用 `memory`/`alloc`/`reduce\|call` 导出并验证真实 WASM 回放一致 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E5 原文](#sr2-obligation-e5) | E5：`ModuleOutput` 切换为 Canonical CBOR 解码 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E6 原文](#sr2-obligation-e6) | E6：事件/动作输入采用 Canonical CBOR 确定性编码 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E7 原文](#sr2-obligation-e7) | E7：模块输入封装为 `ModuleCallInput { ctx, event\|action }` 并校验 `ModuleContext` | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E8 原文](#sr2-obligation-e8) | E8：`ModuleContext.world_config_hash` 绑定当前 manifest 哈希 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E9 原文](#sr2-obligation-e9) | E9：模块调用入口按 `ModuleKind` 选择并补充测试 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E10 原文](#sr2-obligation-e10) | E10：Reducer 状态输入/更新回放一致，Pure 返回 `new_state` 拒绝为 `InvalidOutput` | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E11 原文](#sr2-obligation-e11) | E11：Wasmtime 依赖升级与 `ModuleSandbox` API 兼容回归 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E12 原文](#sr2-obligation-e12) | E12：执行器初始化与 SDK wire 编解码结构化错误暴露（禁宿主 panic 与静默吞错） | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E13 原文](#sr2-obligation-e13) | E13：磁盘编译缓存持久化序列化 compiled artifact，补齐 round-trip 与损坏恢复回归 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [E14 原文](#sr2-obligation-e14) | E14：将 agent-os 对齐增强与 sandbox 安全硬化契约并入本权威并退役重复文档 | [本域合同](wasm-interface.md#sr2-execution-contract) | [partial 回归](../../../crates/oasis7_wasm_executor/src/tests.rs)；同表首 [验证边界](#exec-prd-sr2-shared) |
| [PRD-ENGINEERING-006 原文](#sr2-obligation-prd-engineering-006) | `test_tier_required`：执行 `./scripts/doc-governance-check.sh` 与引用可达性扫描，保障迁移文档命名一致性与可追溯性 | [本域合同](wasm-interface.md#sr2-execution-contract) | `./scripts/doc-governance-check.sh`；同表首 [验证边界](#exec-prd-sr2-shared) |

目标 acceptance 另外要求：有效 `ModuleExecutionReceiptV1` 仅 `committed_success`；canonical no-effect 由 runtime `IntentDecisionV1` 区分；world branch、`member_generation`、decimal U64 与 UTF8 byte bound 全链一致；receipt core 不包含递归 block proof。migration/state/schedule/replay 精确字段由 interface 独占，运行发布点由 lifecycle/executor 独占。观测不可进入计费/世界 hash；Docker 构建 proof 与 external release finality 独立；SDK 旧 `wasm-1` optional/default 不变。完整 DC5 attachment 由 GWSC/schema 接收，SC9 全部 8 cells 与 provider/headed proof 不裁剪。

本分册描述将真实 WASM 执行器接入 `ModuleSandbox` 的最小方案，并作为已完成 agent-os 对齐增强与 sandbox 安全硬化的稳定专业权威。模块工件持久化生命周期仍由 `doc/world-runtime/prd.md` 拥有。

## 1. Executive Summary

### Capability 验收逐项承接

`AUTHZ-01..18` 的原文与原 `required`/`full` tier 继续有效；其唯一规则 authority 是 [interface 授权验收表](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria)。下表按原表精确 row identity 分配真实 receiver。

> <a id="exec-authz-shared"></a>**`AUTHZ-01..18` 共用设计接收、fixture 规则与局部证据边界：**
> - **设计接收条款**：统一由 `[host authorization/publication](wasm-executor.design.md#sr2-host-publication)` 与 `[types / scope](wasm-interface.md#sr2-types)` 接收（原授权分册条款仍为唯一规则 authority）。
> - **目标 fixture 规则**：按各行原义务构造正常 + 失配/撤销/缺 proof 负例输入，验证原断言与 denied no-mutation；保留各行所列原 tier 不变，并在同一 `candidate` / `world_branch` 下绑定 `full` 真实 proof。
> - **当前局部证据边界**：现有 `[open_module_commands.rs](../../../crates/oasis7_wasm_abi/tests/open_module_commands.rs)` 仅覆盖局部 ABI/envelope（located/unrun），不能代替 subject/issuer/nonce/finality/staged publication 负例；本次仅文档采纳，`authority + nonce / staged / crash` 证明未执行。

| 上游精确 row / 义务 | 本设计接收条款 | required/full 验证场景与断言 | 当前事实 / evidence 边界 |
| --- | --- | --- | --- |
| [AUTHZ-01](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — A valid Agent/Module/System subject and finalized trusted issuer produce a stable grant id; tampered issuer, signature, nonce or grant body is rejected. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-01`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-02](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Scope matching is conjunctive and exact across module id/version, namespace, object, operation and entity/resource selectors; omitted or widened selectors fail. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-02`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-03](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Parent delegation can only attenuate scope, expiry and depth; parent or child revocation invalidates the correct descendants without mutating historical receipts. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-03`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-04](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Expiry, revocation epoch/list, trust-root rotation and stale registry state fail closed at execution time. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-04`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-05](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Dynamic catalog entries are filtered by the current subject and bind module registry, policy and revocation hashes; catalog exposure alone grants no authority. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-05`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-06](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Provider responses must bind subject, exact selected schema, catalog snapshot and fresh nonce; forged/unknown/stale responses are rejected before sandbox or journal mutation. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-06`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-07](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — A live recheck catches grant revocation, module deactivation, policy change and entity/resource ownership change between discovery and execution. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-07`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-08](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Governance issuance requires finalized authority; pending proposals and consensus receipts without governance grant semantics cannot authorize module effects. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-08`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-09](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Snapshot/restart/replay preserves grant, parent, revocation, trust-root and nonce state and reproduces the same accept/deny decision and hashes at the same historical head. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-09`（`test_tier_full`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-10](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Legacy migration is scope-preserving; `allow_all` remains native-only, new module commands require v2 grants, and the cutoff rejects unmigrated aliases. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-10`（`test_tier_full`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-11](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Every issuance, delegation, revocation, catalog, check, denial and command submission has deterministic audit bindings without leaking payload secrets. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-11`（`test_tier_full`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-12](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Any missing policy, issuer, revocation, journal or audit authority fails closed with no partial state/effect/charge; accepted commands enter the same staged transaction and receipt path. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-12`（`test_tier_full`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-13](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Presenter/provider, subject and audience/world are distinct; a provider cannot substitute identity, audience, grant or scope, and cross-world/branch replay is rejected. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-13`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-14](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Issuance is deterministic canonical signing bound to issuer key epoch and finalized authority rotation; high-impact grants require a verified finality block hash. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-14`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-15](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — The persistent nonce tuple `(subject, issuer/key_epoch, grant, audience, branch/finality epoch, nonce)` is idempotent for the same request hash and rejects a different hash without mutation. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-15`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-16](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Nonce reservation, budget before/after, world effects, module state, events and authorization receipt commit atomically; crash/recovery resolves reserved records deterministically. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-16`（`test_tier_full`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-17](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — Partition, pending/unverified finality and reorg/orphaned branch evidence are preview-only or suspended; no unverified grant can authorize a command or high-impact effect. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-17`（`test_tier_full`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |
| [AUTHZ-18](wasm-open-institution-extension-contract.md#37-authorization-acceptance-criteria) — `allow_all`, `add_capability`, provenance, process-local caches, provider responses and consensus receipts cannot bypass live v2 authorization. | [host publication](wasm-executor.design.md#sr2-host-publication)；[types](wasm-interface.md#sr2-types) | `AUTHZ-18`（`test_tier_required`）；同表首 [fixture 规则](#exec-authz-shared) | 同表首 [局部证据边界](#exec-authz-shared) |

- 在现有 `ModuleSandbox` 抽象之上提供真实 WASM 执行实现（首选 Wasmtime）。
- 与既有 ABI/序列化约定对齐，保证输入/输出可验证、可回放。
- 提供确定性与资源限制（内存、燃料、超时、输出大小）并可审计。

## 2. User Experience & Functionality

### In Scope（V1）
- 以 `ModuleSandbox` 为适配层的执行器实现（不改动 world 内核调用流程）。
- 基本资源限制：内存上限、燃料/指令预算、超时、输出大小。
- 最小编译缓存：按 `wasm_hash` 缓存已编译模块，并可把 Wasmtime 序列化产物持久化到磁盘。
- 可配置的执行器参数（燃料、超时、并发上限、缓存容量）。
- 过渡期占位实现：未接入引擎时返回 `SandboxUnavailable`；基础依赖通过 Cargo feature `wasmtime` 引入，引擎骨架先初始化后接入燃料/超时配置。

### Out of Scope（V1 不做）
- 多线程并行执行与跨模块共享状态。
- 复杂 I/O host functions（保持纯函数模型）。
- JIT 运行时热更新或远程分发。

## 3. AI System Requirements (If Applicable)
- Tool Requirements: 不适用（文档迁移任务）。
- Evaluation Strategy: 通过文档治理校验、引用扫描与任务日志检查验证迁移质量。

## 4. Technical Specifications

### 关键接口
- `ModuleSandbox`：保持现有 `call(request) -> ModuleOutput` 入口不变。
- `WasmExecutorConfig`：执行器配置（燃料、超时、内存上限、缓存上限）。
- `WasmExecutor`：封装底层引擎并实现 `ModuleSandbox`。

### 执行流程（概念）
1. 校验 `ModuleCallRequest`（limits 与运行时最大值）。
2. 按 `wasm_hash` 获取/编译模块（命中缓存或新编译）。
3. 绑定 host functions（仅暴露 ABI 必需的接口）。
4. 按 [WASM ABI](wasm-interface.md) 调用物理导出：`Reducer -> reduce`、`Pure -> call`，传入序列化输入；`compute` 不是 ABI 导出名。
5. 读取并反序列化输出，执行 `ModuleOutput` 校验。
6. 超时/超限返回 `ModuleCallFailure`，写入 `ModuleCallFailed` 事件。

### 资源限制与确定性
- **燃料/指令预算**：优先使用引擎原生 fuel/epoch 机制。
- **内存限制**：WASM memory pages + 运行时限制双重校验。
- **超时**：引擎 epoch 或外部 watchdog 触发超时。
- **确定性**：禁用非确定性 host function（时间、随机、I/O）。

<a id="sr2-obligation-e2"></a>
### 实现要点（E2）
- Wasmtime 引擎启用 fuel + epoch interruption 以支持超时/燃料限制。
- 执行器在调用前预检查请求 limits（fuel/memory/output），并映射到 `ModuleCallErrorCode`。
- 输出校验失败路径单元测试覆盖 `OutputTooLarge` / `Timeout` 场景。

<a id="sr2-obligation-e3"></a>
### 实现要点（E3）
- 编译缓存以 `wasm_hash` 为键，LRU 策略，容量由 `max_cache_entries` 控制；通过 `Arc<Mutex<...>>` 共享，编译过程与缓存锁分离。
- 若配置 `compiled_cache_dir`，磁盘层必须持久化 Wasmtime `Module::serialize()` 产物（而非原始 `.wasm` 字节），带自定义 magic/version/checksum wrapper，反序列化前做 wrapper 校验与 precompiled marker 检测，失败按 cache miss + 删除处理。
- 磁盘 cache 目录按当前 engine 的 precompile compatibility key 与宿主 `arch/os` 隔离，避免跨兼容域或宿主目标复用旧 `.cwasm`。

<a id="sr2-obligation-e4"></a>
### 实现要点（E4）
- Wasmtime 执行器使用 `memory`/`alloc`/`reduce|call` 导出进行最小调用（`reduce/call(i32, i32) -> (i32, i32)`，入口取决于 `ModuleKind`）。
- `ModuleCallRequest` 增加 `wasm_bytes`，由 `World::execute_module_call` 注入真实工件；集成测试通过 `--features wasmtime` 验证真实 wasm 调用与回放事件一致性。

<a id="sr2-obligation-e5"></a>
### 实现要点（E5）
- 输出采用 Canonical CBOR 解码为 `ModuleOutput`；集成测试的 wasm 工件输出切换为 CBOR 编码。

<a id="sr2-obligation-e6"></a>
### 实现要点（E6）
- 事件/动作输入改为 Canonical CBOR 编码，满足 `wasm-1` ABI 的确定性要求，并补充模块输入 CBOR 编码路由测试。

<a id="sr2-obligation-e7"></a>
### 实现要点（E7）
- 模块输入封装为 `ModuleCallInput { ctx, event|action }`，携带 `ModuleContext`（`v/module_id/trace_id/time/origin/limits` 等），并新增输入 envelope 编码测试。

<a id="sr2-obligation-e8"></a>
### 实现要点（E8）
- `ModuleContext.world_config_hash` 使用当前 manifest 的哈希（`current_manifest_hash`），输入 envelope 测试校验一致性。

<a id="sr2-obligation-e10"></a>
### 实现要点（E10）
- reducer 调用输入携带 `state`（空字节串代表无历史状态）；返回 `new_state` 时记录 `ModuleStateUpdated` 并更新状态；pure 模块返回 `new_state` 视为 `InvalidOutput`。

<a id="sr2-obligation-e11"></a>
### 实现要点（E11）
- 将 `crates/oasis7_wasm_executor/Cargo.toml` 的 `wasmtime` 依赖从 `18` 升级到 `41` 并刷新 `Cargo.lock`，保持 `ModuleSandbox` 的 `Config/Engine/Store/Linker/TypedFunc` 调用路径兼容并通过 `--features wasmtime` 测试。

<a id="sr2-obligation-e12"></a>
### 实现要点（E12）
- `WasmExecutor` 初始化失败必须返回结构化错误，不允许以 `panic` 终止宿主；Node/runtime 入口保留可观测错误文本并覆盖磁盘缓存初始化失败路径。
- `oasis7_wasm_sdk::wire` 的 CBOR 编解码失败必须向调用者显式暴露，由 builtin 模块明确选择 fallback，而不是静默吞错。

### ABI / capability 对齐契约
- `ModuleManifest.abi_contract` 的版本、输入/输出 schema、`cap_slots` 与 `policy_hooks` 是默认兼容的可选扩展；旧 manifest 缺省这些字段仍可读取。
- effect 可以携带可选 `cap_slot`；存在 slot 时必须解析到 manifest 中唯一的 `cap_ref`，与显式 `cap_ref` 冲突或未声明时拒绝。
- pure policy hook 只能作为 effect 提交前的确定性判定器，不得递归产生世界副作用或取得绕过治理的写权限。
- `ModuleContext` 可携带 stage、manifest hash、journal height、module version/kind/role 等可选元信息；缺省值兼容旧模块。这些扩展不替代 `wasm-1` ABI，不强制历史模块立即实现。

### Sandbox 与工件完整性契约
- 请求 `max_gas = 0` 使用执行器配置的 `max_fuel`，不得形成无上限执行。
- 每次调用设置 epoch deadline 并由 watchdog 触发抢占；fuel 耗尽与 epoch interruption 映射为结构化 timeout/failure。
- store memory limiter 约束 `memory.grow`；linker 默认不暴露非 ABI 必需的时间、随机或 I/O capability。
- 从持久化存储加载工件时必须重算 SHA-256 并与记录的 `wasm_hash` 比对，失败拒绝加载；storage 布局、retention 和 lifecycle 不由本文重定义。
- 编译缓存只保存带 wrapper/version/checksum 的 serialized compiled artifact；校验失败按 cache miss 安全恢复，并按 engine/OS/arch 兼容域隔离。
- 引擎初始化、缓存目录和 codec 失败返回结构化错误，不允许以 panic 终止宿主。

## 5. Risks & Roadmap

<a id="sr2-obligation-e1"></a>
- **E1**：选择 WASM 引擎并完成配置结构体与沙箱实现骨架（后续 E2–E8、E10–E12 实施要点见第 4 章对应条款）。
<a id="sr2-obligation-e9"></a>
- **E9**：模块调用入口按 `ModuleKind` 选择并补充测试。
<a id="sr2-obligation-e13"></a>
- **E13**：将磁盘编译缓存从“原始 wasm 回盘”修正为“序列化 compiled artifact 回盘”，补齐 round-trip 与损坏恢复回归。
<a id="sr2-obligation-e14"></a>
- **E14**：将 agent-os 对齐增强与 sandbox 安全硬化的永久契约并入本稳定权威，退役重复专题文档。

### Technical Risks
- 引擎版本升级导致行为变化（需锁定版本/回放验证）。
- 资源限制不一致（引擎与内核限制口径差异）。
- ABI 变更导致兼容性破坏（需版本化接口）。

## 6. Validation & Decision Record

执行器 ABI、资源限制、工件完整性和损坏恢复的稳定验证面见 [`evidence.md`](evidence.md)。任务状态、实现批次和候选级结论由 GitHub task issue / Project 与 Git history 追溯，不能由本文代替。

<a id="sr2-obligation-prd-engineering-006"></a>

| PRD-ID | 对应任务 | 测试层级 | 验证方法 | 回归影响范围 |
| --- | --- | --- | --- | --- |
| PRD-ENGINEERING-006 | 文档内既有任务条目 | `test_tier_required` | `./scripts/doc-governance-check.sh` + 引用可达性扫描 | 迁移文档命名一致性与可追溯性 |

| 决策ID | 选定方案 | 备选方案（否决） | 依据 |
| --- | --- | --- | --- |
| DEC-DOC-MIG-20260303 | 逐篇阅读后人工重写为 `.prd` 命名 | 仅批量重命名 | 保证语义保真与审计可追溯。 |
| DEC-WR-WASM-EXEC-001 | 将 agent-os 对齐与 sandbox 安全契约吸收到 executor 权威 | 长期保留两个完成专题作为并列权威 | 两者共同约束 executor/ABI 执行边界；集中后更能保持 compatibility、limits、capability 与 cache 语义一致。 |

## 7. 执行计量与 artifact 边界

- executor 只装载 hash 已验证的 artifact，并按 manifest limits/capabilities 执行；module storage、ownership、market 和 lifecycle 状态仍由 runtime module authority 拥有。
- 每次调用的 compute 计量由输入/输出的 1 KiB 向上取整单位、effect 权重与 emit 数确定，electricity 计量由基础调用、effect、emit 与新状态共同确定；实际资源类型、扣减和审计事件由 runtime 统一应用。
- 余额不足必须产生结构化 policy rejection，且不扣费、不应用输出/state/effect/emit。成功调用才形成计费事件；replay 读取事件，不重新执行计量或价格判断。
- source package 编译不是 executor 生产职责；生产只接受 canonical binary + receipt，dev/test source compile guardrail 由 deterministic-build pipeline 维护。
