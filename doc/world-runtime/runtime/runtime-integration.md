# oasis7 Runtime：运行时集成要点（设计分册）

审计轮次: 4

本分册为 `doc/world-runtime/prd.md` 的详细展开。

## 模块加载与缓存（草案）

- **加载键**：仅允许按 `wasm_hash` 加载，拒绝同名覆盖。
- **缓存策略**：LRU + `max_cached_modules` 上限；超限时淘汰最久未使用模块。
- **编译缓存**：可选缓存已编译实例（WASM → 本地可执行表示）。
- **失败事件**：加载或执行失败统一写入 `ModuleCallFailed`（加载失败在调用阶段映射为 `SandboxUnavailable`）。

## 沙箱执行器与资源限制（草案）

- **资源限额**：`max_mem_bytes`、`max_gas`、`max_call_rate`、`max_output_bytes`。
- **隔离**：模块不可直接访问 I/O，仅能产生 `EffectIntent`；沙盒不做语义/策略限制，仅负责隔离与计量。
- **失败处理**：执行失败统一触发 `ModuleCallFailed`；错误码使用 `ModuleCallErrorCode`（如 `Trap`、`Timeout`、`OutOfFuel`、`Interrupted`、`OutputTooLarge`、`EffectLimitExceeded`、`EmitLimitExceeded`、`CapsDenied`、`PolicyDenied`、`SandboxUnavailable`、`InvalidOutput`）。
- **执行入口**：`World::execute_module_call` 通过沙箱接口执行模块并返回 `ModuleOutput`。
- **最小执行 ABI**：导出 `memory`/`alloc`/`reduce|call`，`reduce/call(i32, i32) -> (i32, i32)` 返回输出指针与长度（入口取决于 ModuleKind，输出使用 Canonical CBOR 反序列化）。
- **输入编码**：事件/动作输入使用 Canonical CBOR 编码，封装在 `ModuleCallInput { ctx, event|action }` 中，确保可回放与确定性。
- **配置哈希**：`ModuleContext.world_config_hash` 采用当前 manifest 哈希，便于模块检测配置变更。
- **模块状态**：reducer 调用会携带 `state`（空字节串代表无历史状态）；`new_state` 会触发 `ModuleStateUpdated` 事件并写回状态，确保回放一致；pure 模块返回 `new_state` 视为 InvalidOutput。

### ModuleCallFailed 错误码映射（当前实现）
- `SandboxUnavailable`：加载工件或沙箱不可用（如按 `wasm_hash` 加载失败）。
- `Trap` / `Timeout` / `OutOfFuel` / `Interrupted`：沙箱调用层透传失败。
- `OutputTooLarge` / `EffectLimitExceeded` / `EmitLimitExceeded`：`ModuleOutput` 校验超限。
- `CapsDenied`：`cap_ref/cap_slot/required_caps` 校验失败。
- `PolicyDenied`：策略模块拒绝或策略 hook 执行失败。
- `InvalidOutput`：输出编码/结构非法，或 pure 模块返回 `new_state`。

## LLM 驱动与 Agent 内部模块（设计补充）

连续世界 Agent 的异步 scheduler、MVCC decision envelope、durable cognition
journal、recovery 与 continuation 权威合同见
`doc/world-runtime/runtime/agent-cognition-lifecycle.prd.md` 及同名 design；
Agent-owned session/turn/provider/context/memory/goal 合同见
`doc/world-simulator/llm/continuous-agent-harness.prd.md`。本节保留集成摘要，
不重复定义上述专题的 identity、状态机或恢复语义。

- **LLM 驱动**：Agent 决策由 LLM 执行，推理服务采用 OpenAI 兼容 API（endpoint/model/auth/超时/重试/预算可配置）。
- **确定性与回放**：LLM 调用视为外部效应；运行时需记录输入/输出或最终决策事件以保证回放一致性（回放时不再次调用 LLM）。
- **记忆边界**：默认 WASM `m1.memory.core` 是 Runtime 的有界领域事件索引；Agent 的 retrieval snapshot 与 provider `MemoryWriteIntent` 由 [Continuous Agent Harness](../../world-simulator/llm/continuous-agent-harness.prd.md) 合同定义，与该 WASM 模块职责不同。Memory Core 的职责与容量见 [Agent 默认模块体系](../module/agent-default-modules.prd.md)。
- **记忆写入与权限**：provider 可提出受 Harness policy 约束的 memory-write intent；ProviderBacked 写入仅在匹配 Runtime committed receipt lineage 后进入投影。本节不定义或授予 Agent 自行修改 memory policy 或 WASM module 的权限；相关语义分别遵循 Agent Harness 与 [Runtime module-governance authority](../module/module-lifecycle.md)。

## Capability/Policy 绑定（草案）

- **绑定点**：模块输出的每个 `EffectIntent` 必须关联 `cap_ref`。
- **校验**：`required_caps` 与系统 grants 匹配；policy 允许才执行。
- **审计**：策略拒绝记录为 `PolicyDecisionRecorded`。

## 事件订阅与路由（草案）

- **订阅来源**：`ModuleManifest.subscriptions` 指定 event/action kinds。
- **路由顺序**：按 `instance_id` 字典序调用，保证确定性。
- **调度主键**：模块状态读写与 trace key 以 `instance_id` 为主；仅在 legacy 模块无实例记录时回退到 `module_id`。
- **Action 路由**：`action.*` 订阅支持 `pre_action/post_action` 阶段：
  - `pre_action`：规则模块先行校验/计费/覆盖动作参数。
  - `post_action`：动作应用后派发衍生事件或效果。
- **Event 路由**：`event.*` 订阅在事件追加后触发（`post_event`），用于捕获已落盘事件。
  - “已落盘”保留旧集成摘要用语；current `post_event` 表示 canonical append/routing 阶段，单凭该阶段不证明 filesystem generation 已 sync/commit，durability 仍按 root/storage 合同验证。
- **阶段默认值**：`event_kinds` 默认 `post_event`；`action_kinds` 默认 `pre_action`；二者同时存在视为无效订阅。
- **订阅校验**：`post_event` 不允许配置 `action_kinds`，`pre_action/post_action` 不允许配置 `event_kinds`。
- **输入结构**：`pre_action` 仅传入 action；`post_action` 同时传入 action + 结果事件；`post_event` 仅传入 event。阶段信息通过 `ctx.stage` 传递。
- **隔离性**：模块之间不共享状态，状态由 reducer 自身维护。
- **事件 kind 命名**：`domain.agent_registered`、`domain.agent_moved`、`domain.action_rejected` 等；其它系统事件使用 `effect.*`/`module.*`/`snapshot.*`/`manifest.*` 前缀。

## 模块输出校验（草案）

- **数量限制**：`effects`/`emits` 数量不得超过 `ModuleLimits`。
- **大小限制**：`ModuleOutput` 编码后大小不得超过 `max_output_bytes`。
- **拒绝策略**：违反规则写入 `ModuleCallFailed` 并丢弃输出。

## 运行时接口（草案）
- `World::step(n_ticks)`：推进时间并处理事件队列
- `World::step_with_modules(sandbox)`：推进时间并处理事件队列，同时路由 action/event 到模块
- `World::apply_action(action)`：校验与入队事件
- `World::emit_effect(intent)`：校验 capability + policy → 入队
- `World::ingest_receipt(receipt)`：写入事件流并唤醒等待
- `World::snapshot()` / `World::restore()`：快照与恢复
- `World::create_snapshot()`：创建并记录快照
- `World::set_snapshot_retention(policy)`：快照保留策略
- `World::save_snapshot_to_dir(dir)` / `World::prune_snapshot_files(dir)`：快照文件落盘与清理
- `World::save_to_dir_with_modules(dir)`：保存 world + 模块存储
- `World::load_from_dir_with_modules(dir)`：加载 world + 模块存储
- `World::propose_manifest_update(manifest)`：提交治理提案
- `World::propose_manifest_patch(patch)`：以 patch 形式提交治理提案
- `World::shadow_proposal(id)`：影子运行并生成候选 hash
- `World::approve_proposal(id)`：审批或拒绝
- `World::apply_proposal(id)`：应用并更新 manifest
- `World::rollback_to_snapshot(snapshot, journal)`：回滚并记录审计事件
- `World::audit_events(filter)`：审计筛选（按类型/时间/因果）
- `World::save_audit_log(path, filter)`：导出审计事件到文件
- `diff_manifest(base, target)` / `merge_manifest_patches(base, patches)` / `merge_manifest_patches_with_conflicts(...)`：diff/merge 辅助
- `Scheduler::tick()`：按确定性顺序调度 agent cells
- `World::register_module_artifact(wasm_hash, bytes)`：写入模块工件
- `World::load_module(wasm_hash)`：按哈希加载模块（命中缓存或从工件库读取）
- `World::set_module_cache_max(max_cached_modules)`：调整模块缓存容量
- `World::set_module_limits_max(limits)`：调整模块资源上限
- `World::execute_module_call(module_id, trace_id, input, sandbox)`：执行模块调用并写入 ModuleCallFailed/ModuleEmitted
- `World::route_action_to_modules(envelope, sandbox)`：按订阅路由 action 并触发模块调用
- `World::route_action_to_modules_with_stage(envelope, stage, sandbox)`：按订阅与阶段路由 action
- `World::route_event_to_modules(event, sandbox)`：按订阅路由事件并触发模块调用
- `World::propose_module_changes(changes)`：提交模块变更提案（治理闭环）
- `World::module_registry()`：读取模块索引

## 代码结构调整（草案）

- `Manifest` 当前结构为 `{ version, content }`；`module_changes` 作为 `content` 下可选键（而非顶层强类型字段）。
- `ManifestPatch` 允许 `"/module_changes"` set/remove
- `GovernanceEvent::Applied` 当前字段为 `manifest_hash`/`consensus_height`/`threshold`/`signer_node_ids`（不含 `module_changes`）。
- `module_changes` 在提案应用时通过 `ModuleEvent` 序列落盘，再由 `ManifestUpdated` 写入去除 `module_changes` 的目标 manifest。
- 审计导出支持 `module_call_failed` 与 `governance` 记录

## 集成合同的适用设计视图
owner runtime_engineer；本分册是 active runtime integration design，旧“草案”标题和接口清单保留其历史/混合成熟度，不宣告每个接口已持久完成。审读输入 nil-studio/oasis7@f9d5a552d9af04c1b1398262808198a58e560230，当前实现以对应源码入口为准，测试定义不等于已运行。

目标是 sandbox/module/LLM 输出经统一 Kernel/proof/transaction 边界；非目标是重定义 ABI、Agent cognition、BFT 或消费者 DTO。

<a id="integration-module-boundary"></a>
### Module 输入输出与外部 authority
wasm_hash 唯一加载键、cache/LRU、Canonical CBOR、memory/alloc/reduce/call、输出 limits、pure new_state 拒绝及全部错误码仍按旧文。wire/default/extension/schema 的权威为 [WASM interface](../wasm/wasm-interface.md)、[executor PRD](../wasm/wasm-executor.prd.md)；sandbox 只隔离计量，不赋资源/策略/最终性。

ModuleContext 的当前 manifest hash 是已选版本的上下文，不是客户端选版权。历史调用需要 [root version 设计](../design.md#runtime-version-design) 的原 block manifest/artifact binding，missing/mismatch 失败关闭；cache hit/编译成功不证明 activation。epoch/watchdog 本地安全界不变成 consensus clock。

Action/Event 从 envelope/ctx.stage 输入，按 instance_id 确定排序/隔离，legacy module_id fallback 只用于旧无实例记录。pre_action/post_action/post_event 及无效 subscriptions 规则保持原文。旧 post_event “已落盘”指 canonical event append/routing 后的阶段；没有 filesystem generation proof 时不能据此声明 fsync/durable commit。output/cap_ref/required_caps/policy/limits preflight 在 root stage；失败丢弃业务输出，既有单独 ModuleCallFailed audit 的有界顺序保持 root §5/6 原文，不扩展为完整 receipt 原子性。

<a id="integration-state-persistence"></a>
### 状态、事务与持久化
reducer state/new_state、module instance/registry、scheduler wake、pending effect 是不同持久事实；输入输出是候选，Kernel apply 后才为 canonical。目标统一 buffer 同时 prepare module state、费用、effects/emits、allocator/queue/journal/consensus，publish 前不改 live state；当前 direct/trusted 和 governed proposal typed stages 已有有界保证，step cloned boundary/其他生命周期/receipt/outbox/generation 整体仍 partial。事务失败不能消费 queue/费用/ID，infrastructure failure 不伪装业务拒绝。

持久化用 [root generation/replay 合同][r1] 及 ModuleStore integrity；replay 原事件/state 不重新调用 LLM，外部 effect 由目标 durable outbox postcommit 投递。通用 signed pending/lineage/service schemas 未完成，现有 effect queue 不能代签。

LLM observation/decision/provider/context/memory/goal 依赖原 cognition/harness authority，推理失败/accepted acknowledgement 不产生世界效果。消费者受 [pending][r1]、[lineage](../design.md#runtime-lineage-design)、[service](../design.md#runtime-recovery-design)、[world scope](../design.md#runtime-world-scope-design) 约束，只以 committed receipt 改结论，本节不新增 DTO/UI。

<a id="rule-plan-run"></a>
### 普通 Tick 内如何串联多个 WASM 模块（目标）

[调度入口](../design.md#runtime-autonomous-tick-design)固定世界版本和[计划](../wasm/wasm-interface.md#wasm-rule-plan-v1)。执行顺序以组、批次、节点、行的声明顺序为准。串行实现是等价对照，节点 ID、线程完成顺序和哈希表遍历顺序都不能改变执行次序。

1. **取数。** 在当前私有候选上冻结本组视图，保留行号到对象的映射。每组只准备一次索引和顺序，按需读列，不复制整个 World。空行集不调用模块、不产生事件，仍记录计划、组和零调用结果，并检查取消。
2. **切批。** 取所有节点按各自输入、请求、输出和行数上限都容得下的最长连续行前缀。各节点与其模块限制取严者，组批数不得超过节点批数上限的最小值。单行放不下、超批数或算术溢出即失败。不得按实际中间值、压缩率、冷热缓存或可用内存改批。
3. **传值。** 每批按计划为每个节点发起一次[受限调用](../../../crates/oasis7_runtime/src/world/capability_authorization_module_target.rs)。调用前核对实际输入和请求，调用后核对原始输出长度。只把已验收的列按原行号交给直接消费者。共享只读列，计入每次实际编码与传输，末次读取后释放。禁止逐行调用、每节点重扫世界、在模块间转发原始 emit 或先用未验证的上游值推进。
4. **组内归并。** 在途任务只能产生私有结果。跨批保留终端所需的列。终端按声明顺序、再按全局行序校验整组写入。宿主先应用本组全部原始事件，再按原顺序路由精确事件区间，排除之前的前缀与订阅派生事件。全部成功后才进入下一组。终端不得重入本计划。
5. **并行等价。** 同批无依赖节点可并发，按声明顺序准入、结算和认定首错。较早调用尚未释放的预留造成不足时，先等它结算，不能提前拒绝后项。只调度依赖均已通过的节点。较后节点提前完成先暂存，首错之后的结果丢弃。更早调用仅在本机超时时，终止本次尝试，不能采纳后项错误。并发额外开销只占本机额度，资源不足以并发时按原计划串行。

**字节预算。** 按固定编码版本逐层计算输入和完整请求，含数组头、上下文、行号、摘要与完整工件。原始列按实值，未知上游列按类型允许的最大编码长度。`action` 和 `input` 的 [字节数组](../../../crates/oasis7_wasm_abi/src/lib.rs)经 CBOR 逐元素编码，每层未知字节按最多 2 字节加数组头计算，不能用最大数值的一份样例代替上界。标准 SDK 返回按完整外层、各列最宽编码和 `output_bytes=u64::MAX` 计长。递增计长时修正头宽变化，避免每个前缀重新编码。覆盖 23/24、255/256 边界。额外的本机封装单独限额。

<a id="rule-plan-example"></a>
#### 四个模块如何共享数据

用一行模拟供电数据验证调度，不新增玩法。输入 `[供给, 保留, 需求, 线路上限]=[10,3,6,5]`。表中每个字母对应独立模块。测试终端声明读取 A、C、D，保留 A 至核对 `C + D = A` 后，仅输出 `[C,D]`。

| 节点 | 读取与计算 | 结果 | 调度条件 |
| --- | --- | --- | --- |
| A | `max(供给 − 保留, 0)` | 7 | 只读源列，可与 B 并行 |
| B | `min(需求, 线路上限)` | 5 | 只读源列 |
| C | `min(A, B)` | 5 | 两个结果都验过才调用 |
| D | `A − C` | 2 | 复用 A，等 C 返回 |

验收时让 B 先完成，结果仍为 `[5,2]`。预算为 10、A 预留 8 实耗 2、B 需 6 时，B 可等 A 释放后执行。若 B 和 A 均在获准调用后失败，首错固定为 A。若 C 少一行，D 不调用，任何行均不发布。再用第二组读取第一组已应用的候选，注入末组失败，验证第一组的状态、订阅派生、计数器和队首均未提交。环、无权传列、冒用同一实例的另一节点回包和终端重复写入分别做拒绝用例。

<a id="rule-plan-performance"></a>
#### 性能预算与激活条件

**先算上界。** 设每组批数为 `Bᵢ`、节点数为 `Kᵢ`，成功路径求值调用数严格为 `Σ(Bᵢ × Kᵢ)`。发布时用最大行数及最宽合法行推得批数上界，计入深度、扇出和每条边传输成本。在同一 Tick 跨组汇总同一实例的 `max_call_rate` 用量。对 E 条原始事件、每条事件最多遍历 M 个活跃实例，[原路由](../../../crates/oasis7_runtime/src/world/module_routing_runtime.rs)另有最多 `E × M` 次候选匹配，未命中的订阅准备与过滤、实际匹配调用及派生工作单独计入整轮。若无法界定输入规模或保证所有可达状态有足够预算，先限制上游规模或优化方案，不能靠跳过尾批维持运行。

**执行时硬限制。** 在 Tick 预算中先为后续 FIFO、到期处理与提交保留额度。按计划、组、实例和单次调用各自的上限同时验收，预付扫描、排序、哈希、编解码、调用、事件和订阅的工作量。每次调用按[计量表](../wasm/wasm-interface.md#sr2-metering-contract)独立向上取整后累计，显式设置正的 fuel 限额。逻辑预算按固定串行顺序和引用释放点计入同时存活的源索引、中间列、终端暂存、输入输出、在途 Worker 与事务，禁止按单批额度重复支用。沿用[资源预算](../design.md#des-runtime-resource-budget-v2)的单模块线性内存 16 MiB 和实例池预分配 64 MiB 上限，另验并行和进程树实际峰值。

**区分逻辑调用和进程开销。** 当前[受限 Worker](../../../crates/oasis7_wasm_executor/src/bounded_worker.rs)（响应解码与共享回执处理拆入 [bounded_worker_response.rs](../../../crates/oasis7_wasm_executor/src/bounded_worker_response.rs)）逐次启动进程，[子进程](../../../crates/oasis7_wasm_executor/src/bounded_worker_child.rs)新建执行器，[该模式](../../../crates/oasis7_wasm_executor/src/lib.rs)关闭磁盘编译缓存。在各项额度允许且字节上限不先触发时，4,096 行、每批 256 行，四节点计划需 64 次调用，逐行需 16,384 次，同义单模块只需 16 次。即使四节点并行度提高，调用数仍是 64。优先合并总是一起演进的小算式，仅为需要独立治理、替换或复用的步骤拆模块。

若启动、编译或工件传输占主导，另行验证有界 Worker 池及不可变编译产物复用。按工件、引擎兼容键、配置与隔离要求区分缓存。每次新建 Store、实例、内存与燃料预算，验证取消、回收和调用间隔离。现有一次一进程的成本是基线，不能预支池化收益。

| 验收维度 | 方法与放行条件 |
| --- | --- |
| 负载与对照 | 固定 Linux Release 构建、机器、世界、工件及相同输入。比较同义原生、单模块、串行多模块和并行多模块。覆盖空、1 行、批界前后、4,096 行与目标峰值，覆盖长链、分支汇合、队首后续工作、订阅开关及大量未命中的订阅。单行、混排行和不同合法批界按原行映射比较计算结果，检查算法不依赖邻行。跨计划逐项比较业务结果，同计划还须字节级核对用量、首错、事件、回执与根。 |
| 成本与吞吐 | 冷启动单列，不把连续启动新进程记作编译缓存命中，稳态至少 10,000 个连续普通 Tick，记录取数、编码、工件字节、进程启动、编译、实例化、IPC、计算、验收、订阅和完整 Tick 的原始耗时，以及调用、峰值存活字节、进程树 RSS 和积压。分位数用整段原始样本计算，增量取同档候选 p95 减原生 p95。对照[现有观测](../wasm/wasm-observability-timing-metrics.design.md#sr2-metrics-contract)，单次模块平均耗时不能替代整轮分位数。 |
| 发布判据 | 试验前固定目标负载、最低吞吐、冷启动上限、整 Tick 的 p95/p99、相对同义原生的 p95 增量上限和内存上限。每档独立达标，稳态无持续积压。生产指标未给定、超限或样本缺失时不激活。 |

采用[本地模拟器](../../../crates/oasis7_simulator/src/runtime_perf.rs)的默认配置时，建议以整 Tick p95 ≤ 33 ms、超 33 ms 占比 < 5% 作为[初始对照](../../testing/performance/performance-coverage-gap-matrix-2026-06-09.md)。该诊断预算不代替 Stage S1 的生产指标。Stage S1 还须保留 10,000 Tick 长稳检查（每 1,000 Tick 设一个检查点，第 3 至 10 个检查点 GC 后 RSS 均不超过第 3 个检查点加 16 MiB）、220,672 Tick 峰值 RSS ≤ 512 MiB、快照视图 < 1 ms、崩溃恢复 < 200 ms。

上述时间条件用于发布评估。墙钟、轮询次数、缓存命中、机器封装与进程 RSS 不进入执行承诺。本机资源耗尽只能停止本地尝试。激活后不得动态改批、跳过模块或回退算法。

<a id="rule-plan-combined-validation"></a>
#### 跨阶段与组合验收（目标）

按[跨阶段接入合同](../design.md#runtime-rule-stage-contract)分别验证入口、执行来源和恢复。先记录构建、世界快照、激活版本、工件与计量表、输入序列、批界和故障位置。每份对照从同一前身独立启动。离线固定向量检验投影与比较器，真实受限 Worker 检验编码、调用和用量，权威事务检验原子性。分列三层证据。

| 验证面 | 至少覆盖 | 判据 |
| --- | --- | --- |
| 绑定与空输入 | 未激活世界、历史版本、已有单规则、双规则、重复声明、跨阶段错用、缺工件和零行 | 旧入口字节和顺序不变。错误绑定即使没有行也拒绝。合法空集无调用、无重复结算 |
| 读点与顺序 | FIFO 前后的状态差异、恰好到期、同优先级稳定排序、改道、跨版本在途任务、不可进入分页路径的输入 | 只消费当前读点合格行。拒绝用报价快照重建已承诺参数。保持旧路径的拒绝或受支持入口约束 |
| 投影与结果 | 1 行、恰好一批、跨一批、末批不足，拆分取整与合并取整结果不同的输入。交换、重复、漏行、多行、错批与越界值 | 逐行核对键、次序、用量与预期结果，拒绝只匹配前缀。普通和分页路径比较事件序列、费用、回执、状态与相应根，逐条解释版本差异 |
| 预算与失败 | 下限恰好满足和差一单位，缓存冷热，末批、订阅、取消、提交前故障，组合负载的后段预留不足 | 逐项对账逻辑用量、真实扣费和释放，验证首错。影子无副作用。正式执行失败不发布任何前段结果，保留适用失败审计 |
| 恢复与升级 | 普通重启、Stage S1 与 WAL，原前身、可信暂存、已提交和证据冲突，含执行版本切换及回滚 | 遵循[恢复判定](#rule-plan-recovery)。不得重跑已完成的前序或 FIFO、重复收费或再发回执。旧版事件重放不调用新模块 |

**组合长测。** 同一候选分别运行同义原生、仅前置规则、仅后置规则、两者同轮四组。覆盖稀疏与全活跃、批界两侧和目标峰值。除受测来源外固定全部条件，分别记录普通与分页入口的支持范围。正式入口每个放行档至少连续提交 10,000 Tick，每轮验证高度、时间、非空队列输入、处理与积压。另列固定快照、冷启动、影子及短测，不拼接样本。

每轮同时记录 Tick 执行时间和包含动作提交与回收的端到端时间。保留两种时钟的原始样本，分别计算 p95、p99 和相对同义原生的增量。用完整墙钟计算吞吐，记录受限进程树峰值、剩余预算与后续阶段进度。对照预先冻结的[性能预算](#rule-plan-performance)逐档判断。单规则达标不能推断组合达标。缺证据、超预算或无法回退时维持原激活范围。

<a id="rule-plan-recovery"></a>
#### 计量、失败与恢复

系统计划显式采用经济扣款系数为零的计量表，保留实际用量。[普通调用计费](../../../crates/oasis7_runtime/src/world/module_runtime_metering.rs)保持原义。新执行版本在同一执行承诺内按逻辑顺序记录计划绑定、组与批次、节点、行范围、调用及结果摘要、实际长度、fuel 和计量表引用，不占业务事件 ID。旧版本保持原编码。当前 Worker 结果不能证明实际 fuel，须由可信执行器提供与调用绑定的用量证据，不能用限额或来宾自报值代替。缺少可重放的记录格式或可信证据时不得激活。

任何一组求值、验收、事件准入、订阅或取消检查失败均丢弃整个私有候选，保留原错误分类及适用失败审计，不继续 FIFO。业务动作自身的正常拒绝仍按原规则处理。提交状态未知先查原决定。产品验证中断时，[执行桥](../../../crates/oasis7_chain_execution_bridge/src/host/execution_bridge/driver_hook.rs)先校验世界、原记录与输入。只有[恢复判定](../../../crates/oasis7_chain_execution_bridge/src/host/execution_bridge/product_validation_intent.rs)确认同高度的当前或前次暂存版本，才跳过推进时钟、前序及 FIFO，续接到期处理。仅有标记和匹配前一高度原状态时按原决定完整重建。权威记录已存在则核对并恢复该记录，证据矛盾则停止。

<a id="rule-plan-factory-recovery"></a>
##### Stage S1 逐帧交接与恢复（目标）

[Factory 的提交与恢复](../../../crates/oasis7_runtime/src/world/paged_tick_stage_s1_host.rs)共用同一次帧执行入口。恢复时的 `profile()` 没有位置参数，只能提供运行配置。[原件元数据](../../../crates/oasis7_world_state_effects/src/stage_s1_original_record.rs)中的父账本与[签名 Frozen](../../../crates/oasis7_formal_protocol/src/controlled_authority/formal/frozen.rs)中的正式前驱分别属于两条历史。当前没有可据此授予规则执行权的逐帧映射。

1. **确定位置。** 在线提交从[独占写者的尖端](../../../crates/oasis7_local_wal/src/stage_s1/anchored_writer.rs)确定世界与创世范围、下一提交序号、写者任期和父账本。执行前根取自同一 Runtime，核对写者绑定和前帧后根，首帧核对创世根。恢复从已验证的连续帧、前帧和已重建状态取得同一组事实。每个提交帧递增一次序号，纯注册、撤销或全过期批次也占一帧，混合批次不按条目数递增。禁止按回调次数、模拟时间或相等的高度推算正式位置。
2. **证明对应关系。** 由 Chain Host 核对获准版本下受原决定保护的对应依据，唯一绑定该帧及输入、正式世界与分支、前驱、位置、冻结原件和执行版本。分别验证两侧的任期与执行前态。规则版本、计划、实例、工件和计量表须在该切点共同有效。缺失、歧义、跨分支或无法核验时拒绝该能力，不能用当前配置补写历史。
3. **交接与计量。** 在同一次原件借用内核对角色、原生描述符及密封执行映像。正式子进程须在同映像入口分派，执行前后均验证当前映像及依赖。描述符、用量帧和成功输出各自不能代替历史授权。由同一付费上下文承担验证、调用、取消与内存预留。缺少可信实耗、证据饱和或末次准入失败均不交付成功。
4. **提交。** 在原候选内核对上节的按序用量与结果承诺，随原决定保留重放所需的材料。沿用唯一写者和原提交点，确认持久后才安装并返回原回执。禁止另写一条可独立生效的用量日志。旧帧沿原版本恢复。新增载体须先确定写入者、读者、版本边界、材料保留期和恢复测试。

| 故障或换版场景 | 新进程的验收条件 |
| --- | --- |
| 提交前取消或明确拒绝 | 确认未提交才可丢弃候选。写者返回 `Rejected` 时可继续使用。未安装的页或暂存结果不证明成功 |
| 提交中断、持久确认不明或[确认身份不符](../../../crates/oasis7_runtime/src/world/paged_tick_stage_s1_install.rs) | 遇到 `RecoveryRequired` 必须停用写者并保留输入及工件，待权威恢复判定，禁止重试推进。超出持久水位的完整尾帧在[现有 Factory 恢复路径](../../../crates/oasis7_local_wal/src/stage_s1/anchored_recovery.rs)上停止，不能自动采纳或截断 |
| 已同步但未安装、未送达回执 | 先核实原决定。已提交帧隔离重放，逐字节核对原件、前后根集及回执。恢复仍计校验和执行资源，禁止再次提交、产生业务扣费或对外派发 |
| 换版前后夹有不推进模拟时间的帧 | 逐帧复验受保护的映射和适用版本。比较连续执行与跨进程恢复的调用顺序、摘要、用量和最后账本。旧帧不能自动获得新能力 |
| 调换相邻帧的证明、替换映像或尾帧校验失败 | 拒绝整次未安装的恢复候选，只释放临时计算预留，保留未裁定的输入。沿用原 WAL 尾部损坏判定，不得截去已提交帧或降级执行 |

<a id="factory-wear-integration"></a>
#### 应用示例 · 厂房折旧

[折旧](../prd.md#factory-wear-example)仅使用一组、一个[计算节点](../wasm/wasm-interface.md#wasm-factory-wear-v1)和一个耐久度终端。实施在 `oasis7_wasm_abi` 与 SDK 固定接口向量，在 `oasis7_builtin_wasm_modules` 放置模型。普通入口和[分页入口](../../../crates/oasis7_runtime/src/world/paged_tick_factory_depreciation.rs)共享同一适配器。

沿用[原生批量准备](../../../crates/oasis7_runtime/src/domains/industrial/economy.rs)的同一读点。普通入口按原逻辑将世界时间饱和加一，提交上下文与恢复入口沿用[各自时钟校验](../../../crates/oasis7_runtime/src/world/step_staged_driver.rs)。Stage S1 的 WAL 序号不代表模拟时间。到达时间上限时仍按原执行位置区别不同批次。

1. 冻结前序入口的最新厂房与任务视图，不复制整个 World。按内嵌 `factory_id`、外层 map 键依次升序，等价于对有序 map 的值按内嵌 ID 稳定排序。以全局行号关联输出，同名行不能合并。分批期间不重读上一批的应用结果。
2. 按内嵌 ID 汇总待处理配方任务条数（含本轮稍后到期项）与符合[制造订单资格](../../../crates/oasis7_runtime/src/world_rules/industrial.rs)的 `Producing` 订单条数，按 i64 饱和相加。V1 只将两类计数的合计传给模型。若需分别定价，须升级输入版本。按原规则无效、被阻塞或已达生产截止时间的订单不计入。宿主读取、计量失败则停止求值，不能视作空闲。
3. 宿主将当前耐久度限制在 0 到 1,000,000 ppm，维护量最低为 0，槽位至少为 1。按[原生短路顺序](../../../crates/oasis7_runtime_kernel/src/world/factory_depreciation.rs)，建成时间不早于当前时刻、耐久度为零或维护量为零的行无需查询负载，将 `jobs` 置零，宿主只接受零损耗。其余行使用实际合并负载。
4. 模块先检查 `built_at >= ctx.time`、`current_ppm == 0` 和 `maintenance == 0`。任一成立便返回零。其余行使用整数计算，乘除中间值用 i128。令 `base = min(1_000_000, maintenance × 1_000)`，`util = min(10_000, floor(jobs × 10_000 / slots))`，返回 `min(current_ppm, floor(base × (10_000 + util) / 10_000))`。两次向下取整分别执行。工业适配只接受允许区间内的结果，不截断非法返回。

宿主按行序仅为非零损耗生成 `FactoryDurabilityChanged`，保留原 ID 映射、归一化的 `previous_durability_ppm`、扣减后的 `durability_ppm`、`reason=depreciation_tick` 和 `caused_by=None`。零损耗行不占事件号。整组原始事件先交给 [WorldState](../../../crates/oasis7_world_state/src/state/industry_transition/factory_lifecycle.rs) 并写入私有日志，再路由订阅。无厂房时零调用，有厂房且全零仍须逐行核对。两者均无折旧事件或折旧引起的物料归一化。

应用时按事件中的厂房 ID 查外层键，缺失时不补建，也不恢复已退役的厂房。即使查不到厂房，原事件仍按[物料规则](../../../crates/oasis7_world_state/src/state/industry_transition/mod.rs)将非空 World 账本（否则取兼容物料表）同步到两处，不相加。首个 `MaintainFactory` 必须读取此最新视图。

| 用例 | 构造与独立预期 |
| --- | --- |
| 损耗与维护 | 按[经济审计 §5.5](mature-world-economic-audit.design.md#55-独立可算的四-tick-正常例)逐轮核对 1000、1500、1000、1000 ppm，合计 4500。维护量 1、两槽时，仅一个合格制造任务损耗 1500，再加一个待处理配方为 2000。拒绝折旧漏配、双配及前组先修改厂房或负载的计划。另测新建、零耐久、零维护、超载、取整与低耐久截断。 |
| 队首与顺序 | 三行损耗依次为非零、零、非零，下一个可用 ID 为 41，原始事件必须为 41、42，首个订阅产物必须在 42 之后。首厂 800000 先减 1500 再维修加 25000，结果 823500。仅兼容表有 3 个零件时用 1 余 2。增加重名跨批、缺失外层键、没有动作、有动作无折旧和其他 Gameplay 模块启停组合。 |
| 接口与压力 | 在 Linux 用真实受限 Worker 覆盖一批、跨批、单行过长、后批少一字节、重复或漏行、错误摘要、缺工件、执行失败和末次取消。更换本机封装后核对批界与承诺一致。记录批次数与实际求值调用次数、总字节、工作量、fuel、峰值内存和耗时。对照相同规模原生执行，报告预算临界值及低一单位的结果。 |
| 切换与恢复 | 在激活前、边界、之后及回滚位置注入中断，分别覆盖前身、暂存、已提交和冲突。归档前后用相同版本重执行，逐字节对照原始事件、ID、因果、费用、回执、状态根与回执根。跨版本逐项比较业务投影及后续动作，只放行事先列明的版本、工件、审计和派生哈希差异，逐项解释差异来源。 |

以上为测试设计。组合、性能与生产恢复均待真实执行证明。

<a id="module-tick-journal-replay"></a>
### 成功 module tick 的 journal 结果与恢复

本节承接 [journal suffix 恢复需求][r2] 与
[WASM tick ABI](../wasm/wasm-interface.md#wasm-tick-journal-replay)。审读基线为
`27db6f894bd106e9a4fee9ee3062cd8fd86e1056`：成功 tick 已暂存并发布 schedule，
snapshot 已携带 schedule，但其 wake/clear 尚无完整的 WorldJournal 结果记录。
以下为 target；局部 prepared publication、post-route snapshot round-trip 均不证明
较早已完成 checkpoint C 加非空 suffix 能恢复到 T，整体能力仍为 `partial`。

#### 宿主记录与发布顺序

每次成功 tick 必须产生一条宿主拥有的 canonical 调度结果。记录沿用所属世界及
WorldJournal 的 event id/era、logical time 与顺序约束，不新增 guest `ModuleOutput`
字段；具体宿主事件编码随 [版本与旧历史合同][r3]
冻结。最小语义如下，不能从 trace 字符串或 `new_state` 猜测其中任何结果：

| 信息 | 约束 |
| --- | --- |
| 实例与调用关联 | 稳定 `module_id`、`instance_id` 及该次调用 identity；绑定同位置的历史 module version/artifact。仅明确的 legacy singleton 使用既有 module-id fallback。 |
| 消费依据 | 记录调用 logical tick 和被消费的旧 wake tick；旧 wake 必须到期，实例须与该历史位置的激活记录、tick subscription 相符。 |
| 最终调度结果 | 明确的 `wake_at(absolute_tick)` 或 `clear`，不能用字段缺失表达未知结果。WakeAfterTicks 沿用零 tick clamp 与当前饱和加法；Suspend 和已解码输出的缺省都产生 `clear`。 |

live 继续按确定的实例顺序执行、校验和计费；宿主先在同一暂存视图消费旧 schedule，
再计算最终 wake/clear，并把结果记录放在该次调用既有费用、state、effects/emits
事件之后。同次调用的旧事件相对顺序不变，调度记录不计作 guest emit 或新增费用。
Pure、`new_state=None` 和无 effects/emits 的成功调用也必须记录，不能依赖
`ModuleStateUpdated` 是否出现。消费与重排作为一次最终替换/删除发布，不暴露中间空表。

调度结果、业务事件、费用、队列与 allocator 共享既有 route/root 暂存发布边界；
全部 prepare 成功才安装，final tick record 仍由 `run_modules_for_current_tick()` 拥有。
模块失败继续按既有规则丢弃业务输出并形成 `ModuleCallFailed`；infrastructure failure
继续不发布暂存结果、不追加成功记录；route 失败保留 route 前 schedule，原有错误优先级与审计策略不变。
本合同仅补成功路径，不把失败调用转换成成功 `clear`，也不新增静默重试。

#### Replay 与旧历史

replay 从 C 的完整 schedule 出发，按 canonical 顺序读取结果，校验实例/调用 tick、
旧 wake 与历史绑定，再直接替换该实例的 wake 或删除条目。绝对 wake 不以恢复时刻
重新相加；记录不触发模块、subscription 路由、重新计量或外部 effect。费用只归约
既有 charge 事件一次；整个 suffix 的校验、提交与失败丢弃依
[共用恢复设计](../design.md#runtime-journal-suffix-recovery-design)。

旧 WASM 输出省略 `tick_lifecycle` 的含义仍是 suspend；旧 journal 没有调度结果则是
证据缺失，不能据此推定 suspend、每 tick wake 或从旧 state 反推。缺字段的 snapshot
也不能靠 serde 默认空 map 证明所有实例已 suspend。能否从完整基线及保留记录恢复、
缺记录区间的拒绝/诊断读取、新旧 reader 激活边界，统一依
[旧历史兼容合同][r3]，不重写历史 bytes。

<a id="module-tick-journal-replay-validation"></a>
#### 有界验证映射

下表是 `test_tier_required` 的 planned 确定性 fixture，文档变更未运行行为验证。
沿用 [共用验证口径](../design.md#runtime-journal-suffix-validation)，固定 candidate、
world、manifest/artifact、C/T 和原始 journal；live 使用真实 WASM 的最小模块，
replay 路径设置 sandbox 调用为零的断言。mock 的局部 route 测试只能作辅助证据。

| 验证 ID | 输入与路径 | 必须断言 |
| --- | --- | --- |
| TICK-JOURNAL-01 | 已完成 C，真实 WASM 在 C<T 的非空 suffix 中分别返回 WakeAfterTicks、Suspend、缺省；覆盖零 ticks、Pure 与 `new_state=None` | C+suffix 恢复出的 schedule 与 live T 相同；未来 wake 不提前，suspend 不复活；replay 不调 guest，费用/state/events 与 live 一致。 |
| TICK-JOURNAL-02 | 同 module 两个实例，一个 wake、一个 clear；另设仅 A 到期、B 仍在未来的样例。两边从 T 继续相同输入和 ticks，越过下一次 wake | 调用实例、tick、顺序及后续 journal、费用、状态一致，实例间不串 schedule；B 未到期时无调用/新增收费，原 wake 保持，到其原 wake 才执行；不能只比较 T 的 state root。 |
| TICK-JOURNAL-03 | 成功 route 在记录/业务 prepare 后注入失败；并保留既有模块失败、infrastructure failure 与 post-route/pre-finalization snapshot 负例 | route 失败保留 route 前 schedule，未安装半个结果或收费；不把半 tick snapshot 当 checkpoint，不借新成功记录改变既有失败与审计策略。 |
| TICK-JOURNAL-04 | 旧输出缺省、旧 snapshot 缺 schedule、旧 suffix 缺记录、新版本缺/冲突结果与跨版本恢复 | 已知输出按 suspend；不可证明的历史不能伪装完整恢复；保留旧 bytes，按共用兼容合同处置。 |
| TICK-JOURNAL-05 | 将同一 C<T tick fixture 交给既有有效签名 governed rollback v2 入口 | 沿用签名、nonce 与 C/T 校验；恢复后续跑等价，重复请求沿既有 nonce 规则处置且无额外费用/业务效果；不新增签名格式或共识能力。 |

现有定位：`modules_permissions.rs` 的 live tick 用例、
`module_tick_routing_transaction_regressions.rs` 的局部原子性及 T snapshot round-trip；
此外，对照早期 `27db6f` 基线，#7245 已在 `crates/oasis7_runtime/src/world/snapshot.rs` 合入普通非空 C→T 的 wake/clear、篡改拒绝与继续调用用例（脚本化沙盒，其候选 Runtime job 与 `required-gate` 均通过，未读取逐用例日志）。
该已合入子项仅覆盖调度记录/重放这一局部范围，不勾销指标重建、真实 WASM、治理签名回滚、独立环境、IWS Host 或上述完整 TICK-JOURNAL-01..05 矩阵验收。

<a id="integration-governance-api"></a>
### 当前入口、失败与兼容
接口表的 World::apply_proposal(id) 是现有 local-policy-gated wrapper；explicit certificate API 是 World::apply_proposal_with_finality(proposal_id,&certificate)，见 [治理设计](../governance/zero-trust-governance-receipt-hardening-2026-02-26.design.md#hardening-governance-boundary)。旧零信任两参数 apply_proposal 是历史 proposal spelling。Manifest version/content/module_changes 与 Applied 现有字段保持不变。signature/threshold/artifact/output 错误保留优先级、HMAC/legacy replay 及 ABI 默认兼容；不得隐式降级 missing authority/artifact。容量由 ModuleLimits/queue/profile authority 控制，cache eviction 不驱动世界进度，审计 errors 不包含额外敏感 payload。target 接口/activation/full durable 迁移需要 runtime/WASM/Agent 联审与 replay/failure evidence；风险是旧 draft 与 current 入口混淆，输入/ABI/消费者变更触发复核。

### 2.1 需求承接与分配表

输入身份 nil-studio/oasis7@f9d5a552d9af04c1b1398262808198a58e560230；新增 local anchors 是本文技术接受关系，非机器 schema。每行范围独立，外部未决保留。

| 上游 requirement / acceptance | 具体 obligation 与条件 | 本设计条款 | 外部 owner / dependency | 排除或未覆盖 |
| --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-8531ca96-5e0c-4893-b8ec-5c6ce8cd8a96 [普通 Tick 自治规则](../prd.md#runtime-autonomous-tick-rule) | 独立步骤可并行，按计划验收，预算覆盖整轮，失败不交付队首。 | [计划执行](#rule-plan-run) | Runtime 调度，WASM 受限执行，领域终端与执行桥校验。 | 无跨阶段临时依赖、递归调用或生产启用。 |
| [条款][r4] | hash load/CBOR/limits/pure-state/output/cap/policy/instance排序，missing/mismatch零业务效果 | [设计][r5] | WASM ABI/executor；runtime Kernel | cache/ModuleCallFailed不等于durable receipt |
| [条款][r6] | 历史governing version/artifact输入不可由cache/client选择 | [设计][r5] | WASM compatibility与P2P proof | activation历史未proved |
| [条款][r7] | LLM/effect候选不等于world effect，no recall replay及pending真实处置 | [设计][r8] | Agent cognition/harness；P2P/consumer | 通用pending DTO未落地 |
| [条款][r9] | module state/registry/artifact/cache完整 hydration，mixed generation拒绝 | [设计][r8] | runtime storage；WASM identity | whole root/outbox仍partial |
| [journal suffix recovery][r2] | 成功 tick 的稳定实例、消费与最终 wake/clear 同批记录；较早 C 加非空 suffix 恢复及续跑等价 | [调度结果合同](#module-tick-journal-replay) | runtime journal/reducer；WASM executor；QA；共用兼容合同 | target；不改变 guest ABI、失败策略或签名/共识 |
| [条款][r10] | wrapper与explicit finality API区分，ordered module→manifest→Applied | [设计](#integration-governance-api) | runtime governance；P2P finality；WASM | 历史两参数spelling非current API |

### 11.1 验证映射表

所有下列行为验证在本次文档编辑中未运行。定义/计划与当前实现、实际执行、发布分别成立；执行须另固定 source/integration/tested tree、config/world/entry/environment/window、exit/result/artifacts，并回 PR 与实际验证记录。target场景尚无完整runner时明确保持待证明，现有test/manual只是有界接收入口，不能伪称已实现或通过。

| 上游 requirement / acceptance | 本设计条款 | 独立 obligation / 条件 | 验证 source / ID、层级及候选环境 | 证据目标 | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-8531ca96-5e0c-4893-b8ec-5c6ce8cd8a96 [普通 Tick 自治规则](../prd.md#runtime-autonomous-tick-rule) | [计划执行](#rule-plan-run) | [组合对照](#rule-plan-example)、[整轮容量](#rule-plan-performance)及[折旧恢复](#factory-wear-integration)同时成立。 | Linux Release 扩展[执行事务回归](../../../crates/oasis7_runtime/src/tests/execution_transaction_regressions.rs)及[折旧测试](../../../crates/oasis7_runtime/src/world/paged_tick_factory_depreciation_tests.rs)，同输入用真实 Worker 做串并行、预算临界值及故障注入对照。 | 顺序、逐批用量、结果与根、整轮时延和内存峰值。 | 待实现并实测。 |
| [条款][r4] | [设计][r5] | hash load/CBOR/limits/pure-state/output/cap/policy/instance排序，missing/mismatch零业务效果 | [现有 test/manual](../../../crates/oasis7_runtime/tests/suites/pr_fast_runtime/modules/permissions_policy_hooks.rs)；required 局部 permit/deny/context hash；target同manifest/parent输出越限/pure-state拒绝和全部stage/default/subscription invalid，记录root/fee/event | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | cache/ModuleCallFailed不等于durable receipt |
| [条款][r6] | [设计][r5] | 历史governing version/artifact输入不可由cache/client选择 | [现有 test/manual](../../../crates/oasis7_runtime/src/tests/module_action_loop_release_controls.rs)；full target activation窗口+missing历史工件，局部release control定义，不执行 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | activation历史未proved |
| [条款][r7] | [设计][r8] | LLM/effect候选不等于world effect，no recall replay及pending真实处置 | [现有 test/manual](../../../crates/oasis7_runtime/src/tests/execution_transaction_regressions.rs)；required局部queue/ingest rollback；target provider outage/restart/replay无调用/费用/效果及committed-only consumer | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | 通用pending DTO未落地 |
| [条款][r9] | [设计][r8] | module state/registry/artifact/cache完整 hydration，mixed generation拒绝 | [现行 manual](../../../testing-manual.md)；精确局部 source ../../../crates/oasis7_runtime/src/world/module_store_load_transaction_regressions.rs（定义/入口，非执行证据）；required late record/missing/tamper/no-store兼容局部定义；full target generation/crash/历史binding | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | whole root/outbox仍partial |
| [journal suffix recovery][r2] | [调度结果合同](#module-tick-journal-replay) | wake/clear、Pure/无 state、双实例、费用、原子性、兼容与恢复后续跑 | [现有 tick 事务测试](../../../crates/oasis7_runtime/src/tests/module_tick_routing_transaction_regressions.rs) 扩展本页 TICK-JOURNAL-01..05；required、真实 WASM 与既有 rollback v2 入口；同候选 C<T 非空 suffix | planned/未运行；schedule 与调用序列、journal、费用、状态及结构化拒绝的对照 | 已有 live/mock/T snapshot 用例不证明该矩阵，整体仍 partial |
| [条款][r10] | [设计](#integration-governance-api) | wrapper与explicit finality API区分，ordered module→manifest→Applied | [现有 test/manual](../../../crates/oasis7_runtime/src/tests/governance.rs)；required governance_policy_blocks_local_apply_proposal_path 定义；target复核调用边界/invalid certificate零部分apply | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | 历史两参数spelling非current API |

[r1]: ../design.md#runtime-pending-design
[r2]: ../prd.md#runtime-journal-suffix-recovery
[r3]: ../design.md#runtime-journal-suffix-compatibility
[r4]: ../prd.md#runtime-deterministic-acceptance
[r5]: #integration-module-boundary
[r6]: ../prd.md#runtime-version-acceptance
[r7]: ../prd.md#runtime-pending-acceptance
[r8]: #integration-state-persistence
[r9]: ../prd.md#module-store-persistence-and-recovery-contract
[r10]: ../governance/zero-trust-governance-receipt-hardening-2026-02-26.prd.md#retained-active-hardening-contract-与历史-provenance
