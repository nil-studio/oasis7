# oasis7 Runtime：Agent cognition lifecycle design

- 对应需求文档：agent-cognition-lifecycle.prd.md
- PRD-ID：PRD-WORLD_RUNTIME-047
- 设计状态：target contract；不是 implementation report
- 上位设计：doc/world-runtime/runtime/runtime-integration.md
- Agent module 配套：doc/world-runtime/module/agent-default-modules.design.md

> 本设计只规定 runtime lifecycle、identity、MVCC、journal、recovery、scheduler 与 continuation 的边界。prompting、memory、goal、model/provider policy 由 Agent 专业文档定义，runtime 只保存完成执行与 replay 所需的 digest、canonical response/action 和引用。

审计轮次: 1

<a id="1-boundary-map"></a>
## 1. Boundary map：目标与范围

~~~text
committed World
    │ deterministic wake/event
    ▼
AgentScheduler ── durable TurnStarted/ContextCaptured ──► AgentActor
    │                                                     │
    │ world keeps ticking                                 │ provider/builtin I/O
    │                                                     ▼
    └──── AgentDecisionEnvelope ◄── ResponseRecorded ◄────┘
                         │
                         ▼
       host authority/capability + MVCC + kernel validation
                         │
               accepted world receipt / structured reject
~~~

World execution owns the only canonical state transition. AgentActor may run on another task, thread or process, but its output is data, not authority. AgentScheduler owns durable schedule, logical wake, lifecycle delivery and recovery; Harness/Agent owns continuation policy and proposal semantics. The scheduler does not grant capabilities or bypass the kernel. World::step must never call provider, await a provider future, wait on a response channel, or use provider wall-clock completion to decide whether the world tick commits.

The existing synchronous runner can remain as a compatibility adapter during migration. The adapter must wrap its result in the same envelope and validation path; it must not be treated as proof that synchronous cognition is the target architecture.

Current source distinguishes that simulator compatibility lane from native runtime-live: `llm_sidecar_runner.rs:211–229` constructs `AsyncAgentRunner` for both Builtin and ProviderBacked; `async_agent_runner.rs:258–277,360–383,806–819` executes decisions on workers and polls without waiting while kernel action application stays synchronous and authoritative. Native ordinary Wait uses current-context Harness proposal validation, Runtime admission and projection/readback, then Runtime wake selection/resume and Harness reconciliation (`llm_sidecar_async.rs:490–529`, `llm_sidecar_cognition_wait.rs:419–592`, `llm_sidecar_cognition.rs:339–442,757`); WaitTicks retains a local timer. Source wiring and bounded mock fixtures do not prove complete durable scheduler/journal, remote restart/reconnect/rebind/reorg, browser service or full nonblocking acceptance. The logical-tick helper is narrower than a World commit; `run_one_turn` intentionally waits for tests/CLI. This note qualifies current lanes without changing the target records, algorithms or P0/P1 evidence gates below.

### 1.1 Canonical owner goal transport

Chain-linked `AgentChatRequest` uses the registered WorldService payload rather than mutating a Viewer projection. The original player proof signs the complete existing world/reorg/scope/replacement envelope and the optional `canonical_authority` branch/Agent-identity-generation extension. Legacy absence is omitted from request and signing bytes. Canonical admission requires the currently journaled Agent identity owner binding and unique matching `starter_oc_claims.public_key`; Hosted registration, economic allowance and provider signer delegation do not install or replace this owner authority.

The Node checks owner signature, world, branch, identity generation, monotonic owner chat nonce, bounded text and the exact active replacement intent through the existing intent kernel. Original signed correlation results resolve before mutable replacement/nonce freshness checks. Execution repeats admission against the current candidate, fences nonces across same-block staged results, journals intent replacement and publishes the result in the existing transaction. A stale or rejected candidate cannot replace the active goal. No cognition proposal gains goal/control authority or a larger execution budget.

`Received`/`Pending` transport ACKs have status `pending` and no Runtime intent/event reference; they echo the original signed nonce/intent tuple. Canonical acceptance comes from the committed original result.

The Viewer restores goal metadata only from an authenticated committed owner View matched to the current intent/result. A verified Agent projection can publish a typed owner identity fence without goal text; initial owner reads bootstrap from the verified public commit and authenticated browser session when that fence is unavailable. The browser requests a session-bound read context and signs the complete existing `/v1/world/view` canonical-CBOR request with its owner key; the configured client forwards that original proof unchanged and verifies the trusted service signature, request digest and minimum commit. Owner read results stay in the connection session; an execution-only AgentHost projection may receive the accepted goal, while shared World/frame data and public prompt-profile copies omit it.

Changed player/key/world/branch/reorg and known identity/current-intent fences invalidate the read context; a newer public commit clears an older cached private view, and clears the AgentHost goal when no current authorized Agent identity/current-intent fence is available, until a fresh owner read confirms it. With a matching current authorized Agent fence the internal execution goal can survive unrelated commits. Public-only browser reads refresh on snapshots/reconnect/pending-result polling; without such refresh execution can pause between commits. This bounded path does not establish unattended autonomous continuity.

Public and delegated Views keep sanitized intent summaries and omit raw owner goal text. Every outbound legacy/mounted-observer snapshot copy filters canonical AgentChat results and queued signed chat inputs (including nested pending/inflight effect inputs), while preserving authoritative World, journal, checkpoint and commitments. The dedicated authenticated owner projection retains the effective goal. Operator/canonical execution records and raw on-disk/CAS data necessarily retain the unencrypted signed input; this is an access boundary, not cryptographic confidentiality. The browser signs with its own original owner key; the server does not sign on its behalf or copy sidecar goal caches into canonical state.

The provider-local prompt is only a disposable projection of an owner-authenticated committed goal. A delegate View cannot recover raw owner goal text. This bounded path does not establish autonomous provider continuity, a working real-provider route, lawful retained-world ownership bootstrap, control-grant revocation policy, independent deployment fault domains or complete production history. If canonical identity/owner claim is absent, admission and owner metadata fail closed; Hosted login alone is insufficient. Fixture registration/claim/identity tests are engineering evidence, not formal opening approval.

<a id="expired-grant-terminal-recovery"></a>
### 已准入请求跨 grant 到期的终态对账

Trace refs: O7-REQ-4a8be58c-bcda-4efe-b199-1cf9bd9b3330；承接既有 [PRD §4.2 recovery](agent-cognition-lifecycle.prd.md#42-recovery-rules)，不新增 command grant、预算或新派发权限。以下是待实现和定向验收的恢复合同，不是原世界已恢复的证据。

command grant 到期必须阻止新的 Reserve/Prefix/model dispatch、模块命令和普通 fresh Agent context；已在到期前 canonical 准入的原请求仍须能够查询其原结果并收敛已有费用义务。恢复不得修改 grant 的 expiry/id/body、owner/identity generation、世界/manifest、原 request/base binding、nonce 或 allowance；unknown model outcome 仍是 unknown，不得改为已知 provider failure、假 response 或 Wait。

三个边界分别处理：

1. **启动 authority bootstrap。** 仅对 durable 中完整相同的 authority、grant、invocation context 和 provision receipt 允许历史精确重放；校验 Agent 存在、当前 owner/generation、历史签名及 issuer/parent/audience/manifest、当前撤销状态和完整 provisioning identity。到期本身不触发 reinstall、续期、重新 provision 或额度重置。缺记录、重复/冲突 grant、撤销或身份变化均拒绝；首次安装仍要求当前 live grant。Node 与 Viewer 的 bootstrap/restore 消费者共用该 Runtime 判定，不能通过省略 bootstrap 输入跳过校验。
2. **fresh Agent view。** Runtime 使用结构化的 `Live / ExpiredOnly / Invalid` 判定；`ExpiredOnly` 必须先验证全部历史证明及当前 owner/generation/revocation，仅允许时间窗口失效这一原因。不得按错误字符串或 `no live grant` 猜测到期。合法历史 grant 按不可变 id/body 独立验证；多个不同的已过期 id 不构成 exact Lookup 歧义，也不选择任一 id 为 fresh grant。Lookup 只验证原 signed Prefix 精确绑定的 id；多个当前 live 匹配、同 id 异 body 或原事件/lease 匹配冲突仍拒绝。此分支可返回 `agent_context=None`，但不伪造空 catalog 或可派发 invocation；读服务的认证、scope、world 和当前任务授权不变。malformed/revoked/missing/ambiguous/跨 manifest 等仍失败，且不能借终态能力获得新的 fresh context。
3. **原请求 terminal recovery。** 不以 fresh context 为终态权限。复用原 signed ProviderPrefix 的 exact correlation Lookup、原 canonical lease、当前 Agent signer/delegation 与任务 fence，以及现有 signed `ProviderFailure`、`SettleLease` API。首次 View 缺 fresh context 时仅可准备无效果的原 Lookup；只有以下终态专用证明验证成功，才能继续 Failure/Settle。每次 canonical 执行仍重查当前 signer、撤销、generation 和 task fence。

#### 原 Lookup 的窄终态证明

在已有 `IntentResponse` 外层增加可选、显式 versioned 的 `terminal_recovery_authority`，与 immutable committed receipt 分离；无此证明的旧 live 路径保持原编码与完整旧校验。证明由 Runtime/服务从已完成原有完整验证的当前 pin，以及适用的原历史 pin 或当前 authenticated Journal 生成，不接受 Viewer 自报字段或未认证 sidecar。它只用于有 canonical 原 ProviderPrefix 与对应 lease 的终态对账，role 固定为 `terminal_only`，不携带 live command catalog，不授权新 dispatch、response replay 为 effect、续期、退款或额外费用。

证明绑定原 world/genesis/branch/finality/manifest、agent/owner/identity generation、session/turn/request/digest/retry/transport、grant id、lease id 及原 lease 不可变 admission identity、原 Prefix correlation/full-result digest/commit、实际 admission tick、原 signed Prefix 的 writer public key/delegation generation、当前 signer/delegation 与 task fence，以及本次 read commit。一个 exact Lookup 至多一份证明，沿用现有 response 字节上限；重复候选、无法唯一对应或超界即失败。不能从 W3 的 `native_delegation_authorizations` 推出 scheduler signer 权限；后者必须由 Runtime 的 `agent_authority::validate_agent_signer` 及 canonical signer delegation 验证。

**admission tick 的唯一来源**是：在已认证的原历史 pin，或已通过原有完整 Rust pin/World restore 的当前 Journal 中，找到唯一 `WorldServiceIntentRecorded`，其 key、完整 record/full result 与当前 canonical result 及该原 signed Prefix 完全相等，取此外层 `WorldEvent.time`。历史模式的 state/journal 必须与原 commit 和记录 commitment 相符；当前模式的完整 Journal 必须由同一当前 head proof 的 journal CAS 引用及 snapshot journal commitment/boundary 绑定。当前模式只证明原准入事件仍在当前已认证历史中，不证明旧高度的完整 state/proof 可读取。`request.base_tick`、cognition journal 的 ContextCaptured/RequestDispatched logical tick、block height、wall clock 均不能替代。实际原案例的 Reserved/base tick 为 224，Prefix committed height 为 227，原 exact WorldServiceIntentRecorded 的 time 为 224；三者分别保留，不按数值相同推导可信性。

Runtime 按证据模式从原历史 pin，或从当前 pin 中未改变的原签名 grant/source 验证原 grant 的 body/hash/id、issuer signature/source、parent chain、subject/audience/module 与 `issued_at <= admission_tick <= expires_at`，并核该实际 Prefix/lease 的完整请求关联。在当前 pin 另核 Agent 仍存在、owner/generation、当前 issuer/revocation、manifest/finality、原 writer 的 delegation 与当前任务 fence仍有效；grant 到期不能掩盖其他非法原因。历史材料缺失、事件重复、签名或 source 不明、闭合 receipt 不一致，一律 `HistoryUnavailable` 或明确拒绝；不得用新 grant、当前 union、重建上下文或猜 tick 补证。

外层服务签名覆盖证明的所有字段及 Lookup request digest。消费者验证 DTO version、固定 role、完整 identity、原 full-result/receipt/lease、实际 admission tick、当前 read commit 与本次恢复前一个已认证当前 View 的同 lineage 和最低 commit 水位（既有 Lookup key 不变，不能把该水位误写成已有 Lookup request 字段），并拒绝跨 actor/跨世界/篡改/缺 proof/过期 read commit；当前 proof 不授权重放一次新业务动作。无证明仅允许当前 live context 的完整旧验证，不能成为 expired fallback。新 DTO 使用严格已知字段解码；旧服务不提供证明时本恢复能力明确 unavailable，不尝试降级解释。

#### 当前 authenticated Journal 的 terminal-only 证据

旧 `HistoricalPin` 证明维持 schema 1 的 JSON 和签名字节：原 `prefix_commit` 必须存在且等于原 Committed outcome。新增 schema 2 仅用于 `CurrentAuthenticatedJournal`；该模式不提供或伪造旧 `prefix_commit`，保留原 committed height、原 full-result digest、唯一 Prefix event id/time、原 dispatched receipt，并绑定当前 `read_commit`。两模式互斥；未知 version、缺证据、两模式混用或字段不完整均拒绝。新可选字段在 schema 1 中省略；旧 reader 必须因新 version/字段或缺旧 commit 拒绝，不能默默当旧历史证明。

普通 `/v1/world/lookup` 的历史语义不变：旧 retained closure 不可用仍返回 `HistoryUnavailable`。专用 `/v1/world/lookup-terminal` 复用 exact 原 AuthenticatedLookup request/correlation，但使用独立 response signature/query-digest domain；仅显式 DevLocal 且原 Prefix 的 terminal recovery 消费者可接受 schema 2。它不把当前 commit 作为旧 Committed receipt，也不授予 fresh context。通用 Lookup、Submit、formal lane 或其它原 operation 均不得接受此证据作为效果权限。专用旧服务/未知 endpoint 不可用即失败，不降级或重发原模型。

服务必须在同一当前 pin 验证原 Prefix full record，以及唯一对应原 Reserve canonical full record/receipt 和各自唯一 exact Journal event；Reserve receipt 的 lease/request/session/turn/digest、account、quote、reserved amount/time 与当前原 lease 及原 Prefix 关联完全相等，且原 Reserve/Prefix 的真实 admission time 均在原 grant 合法时窗内。证明签名绑定 Reserve correlation、full-result/receipt digest、原 committed height 及 event id/time。不能只凭当前 lease、调用者传入的 quote 或原 captured tick 补证。当前 owner/generation/revocation/delegation/task fence、world/manifest/finality 和 SDK read-minimum 仍逐项校验；重复、缺失、错 record、超时窗或不明材料均 fail closed。

SDK 必须分别验证两种 evidence 的 shape、完整服务签名/query digest、原 Prefix receipt/full-result digest 与本次已认证 View 最低水位。Viewer 仅在原 dispatch 的专用 terminal 分支安装 schema 2 authority，沿原 unknown orphan Failure/Settle 和 publication ACK 流继续；普通 `HistoryUnavailable` 无新 proof 时保持 blocker。原 unknown reason 不变，canonical Failure 继续固定 `cognition_failed`，不伪造已知 ProviderError、模型 response 或旧历史 commit。

本切片只开放显式 DevLocal preview 的 ordinary signed-service assertion；不把该签名等同于 formal BFT applied authority。formal profile 的原 signed leaf/page、不可变 runtime/manifest hash 与 committed receipt 字节均不改；在 terminal proof 尚未接入该 profile 的既有承诺/验证层前必须拒绝这个新模式，不得把附加 JSON 当作 formal proof。API、service、SDK/客户端、Viewer 的版本与签名消费者须同步适配并验证；不存在仅 candidate 注册即可自授权的新 CI 入口。

#### 消费者与定向验收

本切片的 proof 仅覆盖原 canonical ProviderPrefix。若 Reserve 已成功而 Prefix 尚未成功即到期，必须保留原 lease 并明确缺少 dispatch 证明；不得伪造 Prefix，也不能按已派发失败收取一个单位。Reserve-only 的无模型调用证明及既有费用释放/终态处置需按原经济合同独立闭合，不在本 Prefix-only 能力内声称已恢复。新 capability grant 不得自动接管这个原 lease。

实现须覆盖 Runtime bootstrap 精确历史 replay 与 live admission 分离、结构化 capability availability、Node 启动/Viewer restore、ordinary Agent projection、Lookup 的历史 pin 与当前授权 proof、API/SDK 严格解码与签名/read-commit 校验，以及 Hosted orphan 的 proof-before-Failure/Settle 和既有 publication ACK/cleanup。原 raw escrow/known failure 与 unknown orphan 分支继续分开；未持有模型原响应的重启不重发模型，已保存原响应也不得降为 unknown。

定向回归使用真实 Reserved/Prefix 后推进至 grant 到期并重启：原 grant/body/owner/world/WASM/allowance 不变，paused、零模型 POST，原 unknown request 只有一次 canonical Failure/Settle、费用 1、无退款/补偿/充值，最终精确 lineage 清理且 publication 已确认。另独立证明新 Reserve/Prefix/model/command 仍被拒绝；fresh expiry 不生成 catalog。负例覆盖原 grant 在真实 admission tick 已过期、改 base_tick、错/重复历史事件、history unavailable、不同 actor/session/turn/request/digest/lease/grant、改 owner/generation/manifest/finality、revoked issuer/grant/delegate、过时 read commit、任务 fence失效、proof 缺失/篡改/未知字段/version、旧 reader/服务无 proof，以及精确 bootstrap replay 不重复 provision。只有同候选实际回归和原世界对账可声明恢复通过。


## 2. Logical records

### 2.1 需求承接与分配表

These two relations qualify the affected current lanes only; the original logical records and lifecycle targets below remain authoritative. The two added product relations below are limited recovery dependencies via the existing professional PRD §4.2 receiver, not complete allocation or acceptance of this lifecycle design. Identity/hash, MVCC, all journal prefixes, scheduler/continuation, retention/GC, authority and rollout obligations remain independently applicable. The existing [collab-recovery authority](player-runtime-collaboration.design.md#collab-recovery) remains the principal product receiver; product coverage and implementation states are unchanged. Both product trace tables already designate [professional_acceptance: PRD §4.2 recovery](agent-cognition-lifecycle.prd.md#42-recovery-rules); the following rows reference their existing requirement IDs and corresponding ACs without declaring new IDs.

| 上游条款 | 专业义务 | 本设计承接 | Owner / dependency | 排除与未证明范围 |
| --- | --- | --- | --- | --- |
| [professional_acceptance: PRD §1](agent-cognition-lifecycle.prd.md#1-目标与边界) | Distinguish synchronous simulator compatibility from native Builtin/ProviderBacked shared AsyncAgentRunner worker and nonblocking polling; current wiring is narrower than the target scheduler. | [Boundary map](agent-cognition-lifecycle.design.md#1-boundary-map) | Runtime owns world execution/admission/journal; Agent owns cognition/memory/goal/provider policy; QA qualifies proof and fixture applicability. | No new envelope/schema/hash/MVCC/journal/scheduler/restart implementation; no full remote/browser/finality or universal nonblocking proof.  Source-evidence applicability sub-obligation only: Product N/A; reason: locating and qualifying bounded source evidence does not independently establish a player result; scope: only native Builtin/ProviderBacked worker/poll versus synchronous simulator compatibility source qualification. Result obligations (not N/A): canonical World advancement while provider remains in flight, and successful durable Wait only after admission with scheduled/pending readback and wake/resume; retained PRD §1/§9 and body acceptance apply. Product-leaf alignment of those result obligations is not resolved by this package or by the two limited recovery dependencies. |
| [professional_acceptance: PRD §9](agent-cognition-lifecycle.prd.md#9-证据锚点与专业跟进) | Qualify native ordinary Wait current-context proposal/admission/projection/readback/wake/resume/reconcile separately from WaitTicks timer; failed admission is not successful durable waiting. | [Boundary map](agent-cognition-lifecycle.design.md#1-boundary-map) | Runtime owns admission/world facts/wake/readback; Agent owns continuation proposal/policy; QA separates located mock fixtures from executed real-provider proof. | No change to record/digest/MVCC or durable recovery algorithms; no complete exactly-once scheduler, remote restart/reconnect/rebind/reorg, browser or finality certification.  Source-evidence applicability sub-obligation only: Product N/A; reason: locating and qualifying bounded source evidence does not independently establish a player result; scope: only ordinary Wait admission/readback/wake qualification versus WaitTicks local timer. Result obligations (not N/A): canonical World advancement while provider remains in flight, and successful durable Wait only after admission with scheduled/pending readback and wake/resume; retained PRD §1/§9 and body acceptance apply. Product-leaf alignment of those result obligations is not resolved by this package or by the two limited recovery dependencies. |
| Trace refs: O7-REQ-4a8be58c-bcda-4efe-b199-1cf9bd9b3330；[product_requirement: REQ-EXT-008](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-008) / AC-EXT-008 | Existing professional PRD §4.2 recovery receiver → design §5.1–5.3, with §7 integration and §9 verification: after ResponseRecorded, replay the recorded response without provider redispatch; reconcile unknown submission against the original marker/key/receipt, repair committed projections only, never repeat canonical world effects or revive old branch/authority. | [Journal/recovery](#5-journal-layout-and-recovery) | Runtime owns canonical commit/recovery; Agent owns provider/continuation policy; collaboration authority owns product recovery and QA owns acceptance. | Limited Runtime dependency only: excludes private-context-loss notice/trusted replanning UI, real remote restart, complete production history and full EXT-008 acceptance. EXT remains partial design/implementation. |
| Trace refs: O7-REQ-6044cb04-5fbb-4c68-81a6-fc57cfdd608a；[product_requirement: REQ-COLLAB-006](../../product/agents-world-simulation/player-runtime-collaboration.prd.md#req-collab-006) / AC-COLLAB-006 | Existing professional PRD §4.2 recovery receiver → design §5.1–5.3, with §7 integration and §9 verification: after ResponseRecorded, replay the recorded response without provider redispatch; reconcile unknown submission against the original marker/key/receipt, repair committed projections only, never repeat canonical world effects or revive old branch/authority. | [Journal/recovery](#5-journal-layout-and-recovery) | Runtime owns canonical commit/recovery; Agent owns provider/continuation policy; collaboration authority owns product recovery and QA owns acceptance. | Limited Runtime dependency only: excludes collaboration message/snapshot pagination, unanswered questions, pending approvals, cross-device redelivery and complete COLLAB-006 acceptance. Existing design-covered/partially-implemented product state is unchanged. |

### Hosted preparation and private checkpoint publication

Trace refs: O7-REQ-4a8be58c-bcda-4efe-b199-1cf9bd9b3330；沿用上表恢复要求，不新增 authority。

Viewer 的共享观察锁不承载 Hosted Agent 的签名、整份 lineage 编码或文件发布等待。
准备工作使用既有单 worker 和一个在途 ticket：锁内固定原 invocation/lease/retry/transport、
config/session/source fence 与 publication generation，锁外处理 owned 输入，锁内只应用
同 ticket 的 typed delta。不得搬走或回写整份 server/runner，也不得覆盖其间的 Pause、
新 scope、晚到响应或新配置。所有 lineage writer 共用 publication generation/order 预约；
旧 generation 不得 rename 覆盖较新文件。原胶囊发布成功且同 ticket 校验提交以前，不得
Submit 或调用模型。scope 改变保留原胶囊供显式恢复，不生成新 nonce 或自动新 lease。

当前私有 checkpoint writer 使用临时文件加 rename 的进程级原子发布，没有 fsync 合同。
该描述不把进程级发布升级为断电持久性。故障或结果不明时保留原身份并停止派发。
诊断仅记录有界数字阶段，区分 clone/encode/sign/write/rename，不能将整段 prepare
耗时推断为某一系统调用。真实 writer 在编码、临时写入后且 rename 前受阻时，同一已
primed TCP observer 的 Hello/Snapshot 仍须在既有 150ms 内完成；持有 gate 期间零
Submit/模型调用，释放后核对同原胶囊先发布再发送，另测旧 generation/旧 scope 晚到。
这些是实现与回归的合同，新增测试或数字记录不构成已完成异步实现的声明。

当前 publication-I/O slice 在 Hosted shared pump 启动后，让 prepare/apply 和 chain/periodic
事件 writer 进入同一 owner 队列；队列与在途批次合计最多 32 个完整原件，另只保留首次
overflow 原件。overflow 后后续通知不再 capture，明确阻断派发与 ACK，不能由 best-effort
调用吞错后假确认。文件名使用进程内唯一序号且 create_new，保留原件为私有文件；同一
配置路径的 generation 分配不等待 rename mutex，check+rename 在 worker 中线性化。
临时文件部分写失败、已有同名文件或 superseded publication 明确永久 blocked，保留原件
供显式恢复，不删除、不覆盖、不作为 transient 无限重试。其他可证明未发布的存储失败
只重试同一个 owned 原件。旧 ACK 只可确认精确 owner ticket；新链事件推进 dirty ticket 后必须由同 worker 出版，
原 ticket 不得清除它。队列锁不跨 IO，owner 独立保留在途原件供失败重试或显式恢复。
publication ACK 不授权一个新的 fresh 派发：Reserve/Prefix 的首次 Submit 入既有 worker 队列前，
仍在同一共享临界区重查当前 Play、session presence、LLM mode 与 recovery fence。Pause
期间保留同一个 pending job、签名原件、nonce、lease 与 phase token；Resume 后按原件续办，
不重建上下文。Lookup/对账及已受理事务的终态 settle 不因 Pause 取消；模型启动继续执行
既有当前 eligibility 和原 RequestDispatched 恢复约束。

此 ordering 只统一相同规范配置路径的本进程 writer，不声称物理路径别名、跨进程互斥或防回退。

该 slice 的签名、验证与完整 checkpoint capture 仍在共享锁内，阶段 43/48/49 等继续
保留成本观测；小 fixture 的短 capture 不能证明增长后无界复制可接受。它不声称全部
preparation 已脱锁。启动 restore 和 unshared direct/bootstrap 保留同步路径；非 Hosted
legacy/native shared 模式不在本次 publication-I/O 闭环的范围内，不能泛称全部 Viewer
writer 脱锁。完整准备脱锁与大 lineage 的 capture 预算仍需后续独立证据。


### 2.1 Turn and request

~~~text
CognitionTurn {
  schema_version,
  world_id,
  agent_id,
  branch_id,
  finality_epoch,
  finality_block_hash?,
  finality_status,
  agent_session_id,
  agent_turn_id,
  decision_request_id,
  retry_seq,
  transport_attempt,
  status,
  base_tick,
  base_world_hash,
  reorg_epoch,
  runtime_manifest_hash,
  capability_snapshot_hash,
  authority_context_hash,
  observation_digest,
  context_digest,
  issued_at_tick,
  valid_until_tick,
  request_digest,
  journal_seq,
}
~~~

agent_turn_id identifies one logical Agent cognition turn. decision_request_id identifies one immutable input request within the turn, and agent_session_id preserves the Harness partition across process recovery. Harness exclusively allocates these three identities; Runtime validates and persists them but does not replace them with local IDs. The request_digest comes from the Agent-owned versioned DecisionRequest canonical input contract; runtime verifies its binding and treats it as opaque. A transport retry keeps all three identities and increments transport_attempt; it does not create a new strategy turn. A semantic retry/new request increments retry_seq, creates a new request/turn identity and retains a causal reference to the old one.

base_world_hash is `H_v1("oasis7.runtime.world-state.v1", canonical({world_id, branch_id,
finality_epoch, finality_block_hash, finality_status, logical_tick, state_root, reorg_epoch,
runtime_manifest_hash}))` for the canonical committed
parent identity, not a serialization of arbitrary process memory. Production MVCC requires a
versioned state_root and trusted typed branch/finality binding; missing or uncertain inputs enter
recovery_pending rather than using a local fallback. Wall-clock timestamps, pointer addresses,
hash-map iteration order and diagnostic trace fields are excluded.

### 2.2 AgentDecisionEnvelope

~~~text
AgentDecisionEnvelope {
  schema_version,
  world_id,
  agent_id,
  branch_id,
  finality_epoch,
  finality_block_hash?,
  finality_status,
  agent_session_id,
  agent_turn_id,
  decision_request_id,
  retry_seq,
  base_tick,
  base_world_hash,
  reorg_epoch,
  runtime_manifest_hash,
  capability_snapshot_hash,
  authority_context_hash,
  observation_digest,
  context_digest,
  issued_at_tick,
  valid_until_tick,
  preconditions[],
  decision_kind,
  action,
  request_digest,
  decision_digest,
  envelope_digest,
  provider_invocation_key,
  envelope_idempotency_key,
  origin_intent_ref?,
  source,
}
~~~

PreconditionV1 is the only v1 precondition shape:

~~~text
PreconditionV1 {
  schema_version,
  subject: { kind, id },
  path_or_rule,
  operator,
  expected_value_bytes,
  missing_behavior: fail,
}
~~~

`preconditions[]` is a canonical, bounded all-of list sorted by canonical item bytes; duplicate
items, unknown schema/path/operator or missing `expected_value_bytes` fail closed as
`precondition_failed`.
All items are evaluated against one committed parent snapshot before staging. Product-specific rule
meaning remains in the kernel/gameplay authority; the envelope only makes the dependency explicit
and replayable.

The v1 path registry is fixed to `world.logical_tick` (u64), `world.state_root` (digest),
`world.runtime_manifest_hash` (digest), `world.reorg_epoch` (u64), `agent.status` (enum),
`agent.position` (canonical `[i64,i64]`), `agent.resource.<resource_id>` (i64),
`agent.inventory_digest` (digest), `agent.capability_snapshot_hash` (digest), and `intent.status`
(enum). `<resource_id>` is an NFC UTF-8 registry id. `subject.kind` is exactly
`world | agent | intent` and must match the path namespace: `world.*` uses `world`/current
`world_id`, `agent.*` uses `agent`/current `agent_id`, and `intent.status` uses
`intent`/`origin_intent_ref.intent_id`; `subject.id` is a non-empty NFC UTF-8 canonical identifier
of at most 128 bytes. The `agent.status` enum registry is exactly
`idle | executing | blocked | waiting | unavailable`; the `intent.status` registry is exactly
`proposed | submitted | accepted | blocked | completed | rejected | expired | cancelled |
superseded`. Operators are exactly `eq | neq | lt | lte | gt | gte`; digest/enum/tuple paths allow only `eq|neq`, while numeric paths allow all six. Expected
values are type-checked RFC 8949 deterministic-CBOR canonical bytes in `expected_value_bytes` (not an
unverified digest-only claim; a digest is derived for indexing only). Each path is at most 128 bytes,
expected bytes at most 512 bytes, at most 32 items and 4096
total canonical bytes. Unknown path/operator, type mismatch, malformed bytes, duplicate or overflow
is `precondition_failed` with no effect.

origin_intent_ref is optional and contains the exact AgentIntentV2 id, request digest and authority tuple used to create the candidate. It is a reference, not a second intent record. Provider output must never be accepted as a capability grant, player intent transition or module installation command without host validation.

### 2.3 Continuation

~~~text
AgentContinuation {
  continuation_id,
  wake_id,
  world_id,
  branch_id,
  finality_epoch,
  finality_block_hash?,
  finality_status,
  reorg_epoch,
  runtime_manifest_hash,
  agent_id,
  agent_session_id,
  agent_turn_id,
  decision_request_id,
  origin_turn_id,
  origin_request_digest,
  continuation_proposal_id,
  proposal_digest,
  action_or_envelope_digest?,
  wake_conditions: WakeConditionV1[],
  next_wake_tick?,
  remaining_budget: { unit: steps | ticks, value: u64 },
  valid_until_tick?,
  precondition_digest,
  wake_seq,
  status: ContinuationStatusV1,
  terminal_disposition?,
}
~~~

`AgentContinuation.status` is the sole `ContinuationStatusV1` enum:
`scheduled | pending | waking | consumed | completed | cancelled | invalidated | expired | rejected`.
Allowed transitions are exactly `scheduled -> pending|waking|cancelled|invalidated|expired|rejected`,
`pending -> waking|cancelled|invalidated|expired|rejected`,
`waking -> consumed|cancelled|invalidated|expired|rejected`, and
`consumed -> scheduled|completed|cancelled|invalidated|expired|rejected`.
`completed/cancelled/invalidated/expired/rejected` are terminal; an unknown transition enters
`recovery_pending` and is never an implicit retry. `terminal_disposition` is present only on a
terminal status, and `pending` carries a durable scheduler/recovery reason.

`continuation_status_digest = H_v1("oasis7.cognition.continuation-status.v1", canonical({
continuation_id, wake_id, wake_seq, from_status?, to_status, logical_tick, world_id, branch_id,
finality_epoch, finality_block_hash?, finality_status, reorg_epoch, proposal_digest,
terminal_disposition? }))`; status is canonical enum text with explicit optional presence, and the
digest field itself is excluded. `continuation_digest` includes the current `ContinuationStatusV1`
and `continuation_status_digest`; an empty string or null cannot stand in for either.

WakeConditionV1 is the canonical runtime evaluation shape:

~~~text
WakeConditionV1 {
  schema_version,
  kind: at_or_after_tick | world_event_committed | receipt_linked | state_predicate,
  logical_tick?, event_digest?, receipt_id?,
  subject: { kind, id }?, path_or_rule?, operator?, expected_value_bytes?
}
~~~

The `wake_conditions[]` list is v1 all-of, sorted by canonical condition bytes, with no nested
boolean expressions. Its fixed one-of registry is:

| kind | required fields | forbidden fields | bounds/evaluation |
| --- | --- | --- | --- |
| `at_or_after_tick` | `logical_tick` | `event_digest`, `receipt_id`, `subject`, `path_or_rule`, `operator`, `expected_value_bytes` | u64 tick; contributes to derived `next_wake_tick` |
| `world_event_committed` | `event_digest` | `logical_tick`, `receipt_id`, `subject`, `path_or_rule`, `operator`, `expected_value_bytes` | canonical digest encoding ≤ 128 bytes; committed events only |
| `receipt_linked` | `receipt_id` | `logical_tick`, `event_digest`, `subject`, `path_or_rule`, `operator`, `expected_value_bytes` | canonical receipt id ≤ 128 bytes; `WorldReceiptLinked` only |
| `state_predicate` | `subject`, `path_or_rule`, `operator`, `expected_value_bytes` | `logical_tick`, `event_digest`, `receipt_id` | exactly the PreconditionV1 path/type/operator registry; expected bytes ≤ 512 |

`wake_conditions=[]` is rejected in v1 as `wake_conditions_empty`; it is never interpreted as an
immediate wake, an indefinitely true condition or a provider callback. Each item is at most 768
canonical bytes; the list is at most 16 items and 4096 total canonical bytes, with nesting depth 1.
Unknown schema/kind/path/operator, malformed or duplicate items, a
forbidden field, type mismatch or any bound overflow rejects the proposal. Runtime derives
`next_wake_tick = max(current logical tick, every at_or_after_tick.logical_tick)`; it is absent when
there is no tick condition, it denotes an event/receipt/state-head-driven schedule: Runtime
re-evaluates it when the relevant committed event, receipt link or state head changes, and it must
not be replaced by a wall-clock timer. Evaluation reads one committed world head and records
evaluation tick/hash/reorg. Missing event/receipt or a false
predicate remains pending until expiry; expired or GC'd references terminate as
`wake_condition_expired`. A continuation may request a next wake, suspend, or terminate. The
scheduler consumes the old schedule before creating the next one, so a stale wake cannot self-replicate.

## 3. Canonical identity and hashing

The Agent-owned DecisionRequest contract defines request_digest using a versioned canonical input encoding. Runtime verifies the declared binding and does not re-hash request fields under a competing schema. Runtime-owned records use the shared v1 registry: BLAKE3-256 over RFC 8949 deterministic CBOR `[domain, payload]`, rendered as `blake3:<64 lowercase hex>`. Arrays are sorted only when their schema declares order-insensitive semantics; maps use canonical key order; optional values have explicit presence tags; no floating wall-clock or provider trace value enters a world-effect digest. The v1 parent world hash is `H_v1("oasis7.runtime.world-state.v1", canonical({world_id, branch_id, finality_epoch, finality_block_hash, finality_status, logical_tick, state_root, reorg_epoch, runtime_manifest_hash}))`; production MVCC requires a versioned state_root and trusted typed branch/finality binding. The algorithm self-test is `BLAKE3-256(empty) = af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262`; P0.1 additionally requires one complete shared request/envelope golden fixture.

<a id="devlocal-pending-bootstrap-authority"></a>
### DevLocal pending bootstrap 的权威来源

Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；承接 [AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) 的当前原生准入校验。

已由可信世界初始化入口持久化的 `runtime_binding` 是 DevLocal 的显式 bootstrap 绑定。尚无 capability authority record 且该绑定为 `pending`、无 finality hash 时，准入须逐字段匹配当前规范世界保存的 world、branch、finality epoch/status/hash 和 reorg epoch；缺失、损坏或不匹配均拒绝，不能从请求自行推导或补齐。该路径仍执行当前 TaskFence、能力、保留 reorg 历史及严格 MVCC 检查，不授予额外业务权限。已知 reorg 失效标记尚未通过显式新绑定消除时，仍保存的旧 binding 只作历史，必须拒绝新准入。相同旧 tuple 的幂等重绑也不能消费该标记；只有严格升代且匹配已授权 reorg epoch 的显式绑定才能完成重绑。

Tick header 的 `epoch=tick/360` 是模拟 tick 分段；V2 `chain_epoch` 是链共识调度周期。二者的正常推进均不能替代上述持久 finality 绑定，也不自行构成 reorg。存在 capability authority record 时继续以其真实 world/branch/finality 证明校验；已有 verified/hash 绑定不得降级为 bootstrap。真实绑定、branch、hash 或 reorg 变化继续使旧输入失效。此规则不修改已签原件或将原 unknown 操作换 nonce 重发。

Harness `runtime_binding.branch_id/finality_epoch/finality_block_hash/finality_status/reorg_epoch`
is represented at the Runtime boundary by the same `FinalityBindingV1` names and ordering (no new
wire alias):

~~~text
FinalityBindingV1 {
  schema_version,
  branch_id,
  finality_epoch: u64,
  finality_block_hash?,
  finality_status: pending | verified | reorged | suspended,
  reorg_epoch: u64,
}
finality_binding_digest = H_v1(
  "oasis7.runtime.finality-binding.v1", canonical(FinalityBindingV1))
~~~

`finality_block_hash` is a canonical 32-byte block digest and is required when
`finality_status=verified`; other statuses may omit it but must validate it when present.
`finality_epoch` and `reorg_epoch` are u64, and `branch_id` is a bounded canonical identifier.
Unknown status, negative values, invalid hash length or an illegal status/hash combination enters
`recovery_pending`. These typed fields are trusted upstream bindings; Runtime compares and persists
them but does not create a consensus proof.

~~~text
provider_invocation_key =
  H_v1("oasis7.cognition.provider-invocation.v1", request_digest)

decision_digest =
  H_v1("oasis7.cognition.decision.v1",
    canonical({ request_digest, decision_kind, canonical(action) }))

envelope_digest =
  H_v1("oasis7.cognition.envelope.v1",
    canonical({ request_digest, decision_digest, canonical(action), world_id, agent_id,
                agent_session_id, agent_turn_id, decision_request_id, retry_seq,
                branch_id, finality_epoch, finality_block_hash, finality_status,
                finality_binding_digest, base_tick, base_world_hash,
                reorg_epoch, runtime_manifest_hash, capability_snapshot_hash,
                authority_context_hash, issued_at_tick, valid_until_tick, preconditions,
                origin_intent_ref }))

envelope_idempotency_key =
  H_v1("oasis7.cognition.envelope-idempotency.v1",
    canonical({ request_digest, envelope_digest }))
~~~

The provider adapter receives provider_invocation_key unchanged. A session key may be useful for provider conversation routing, but it is not a cognition idempotency key and must not be used alone. Prompt text, memory summary, goal prose, token counts and latency can be stored as bounded artifacts referenced by digest; they cannot change the host action identity after the request is captured.

#### 3.1.1 Session/Turn mapping seam

Harness exclusively allocates and owns agent_session_id, agent_turn_id and decision_request_id.
Runtime validates exact equality with agent subject, world binding and request_digest, then persists
the correlation. Runtime allocates journal_seq, action_id, receipt_id and wake_id only.

| Harness field | Runtime binding | Retry rule |
| --- | --- | --- |
| agent_session_id / agent_turn_id / decision_request_id | same wire fields; identity must match request_digest and world binding | transport retry keeps all fields |
| retry_seq | semantic request retry/new-request lineage and parent causal reference | transport retry does not increment |
| transport_attempt | provider dispatch metadata on RequestDispatched/ResponseRecorded/retry events | increments for every at-least-once delivery attempt |
| continuation proposal identity | validated proposal correlation | Runtime assigns wake_id |

CognitionJournal must persist retry_seq and transport_attempt separately. A generic attempt field
must not replace them: retry_seq describes semantic lineage, while transport_attempt describes each
at-least-once provider delivery attempt.

## 4. State machine

### 4.1 Turn states

~~~text
queued
  -> running
  -> waiting_provider
  -> response_recorded
  -> ready_to_submit
  -> accepted -> receipt_linked -> completed(status=committed)
  -> rejected_* -> completed(status=rejected)
  -> failed_* -> retry_scheduled | recovery_pending | completed(status=failed)
  -> pending -> recovery_pending | accepted | rejected_* | completed(status=failed)
~~~

queued, running, waiting_provider, response_recorded, ready_to_submit, accepted/rejected, retry_scheduled,
cancelled, cognition_failed and terminal states are durable projections of journal events. Unknown
state or illegal transition is a recovery fault, not an implicit retry. `retry_scheduled` remains
pending until a bounded retry or terminal failure; `cognition_failed` is terminal; cancellation closes
the active turn and cannot be reopened by a late response.

### 4.2 Validation order

The runtime submit path is deterministic and must use this order:

1. Decode and validate schema version, world_id, agent_id, branch_id, typed
   finality_epoch/finality_block_hash/finality_status and reorg_epoch.
2. Validate exact agent_session_id/agent_turn_id/decision_request_id correlation and its opaque request_digest binding.
3. Look up envelope_idempotency_key. Return the existing disposition/receipt for the same digest; reject a digest conflict.
4. Compare base_tick and base_world_hash with the current committed parent.
5. Check current logical tick against valid_until_tick.
6. Rebuild/verify current authority and capability context; compare snapshot digests.
7. Validate origin_intent_ref against the current AgentIntentV2 ledger when present.
8. Evaluate PreconditionV1 items in canonical order against one parent snapshot.
9. Run the normal kernel/module/action validation and affordability pipeline.
10. Stage the action, event, receipt and journal links; publish only at the WorldCommitRecordV1 atomic commit boundary.

The path must not refresh a stale envelope in place. Replanning, new capability discovery or a changed quote starts a new request/turn.

### 4.3 Disposition table

| Check | Stable disposition | Effect |
| --- | --- | --- |
| base tick/hash mismatch | stale_base | no effect |
| validity window elapsed | expired | no effect |
| capability digest changed | stale_capability_snapshot | no effect |
| branch/finality_epoch/finality_block_hash/finality_status/reorg binding changed | reorg_invalidated | no effect |
| authority/intent tuple invalid | authority_denied or intent_conflict | no effect |
| precondition false | precondition_failed | no effect |
| ordinary kernel/module rule fails | action_rejected | no effect |
| same key, different digest | idempotency_conflict | no effect |
| same key, same digest | prior disposition | no second execution |
| retry scheduled | retry_scheduled | pending, no receipt or effect |
| cancelled turn or late response after cancel | cancelled / late_response_after_cancel | no effect; no turn reopen |
| cognition persistence/provider terminal fault | cognition_failed | no effect unless a committed record already exists |
| persistence/journal unavailable | recovery_pending or cognition_failed | no world effect unless prior commit is already durable |

When the trusted branch_id, finality_epoch, finality_block_hash, finality_status or reorg_epoch changes, every non-committed turn,
response, pending wake and continuation bound to the old parent is durably invalidated as
`reorg_invalidated`; it must not be rebound to a new parent. A new observation must create a new
Harness session/turn/request. An already committed `WorldCommitRecordV1` and receipt are read-only
history and can be projected once, never executed again. If any typed upstream finality/branch state is
unavailable or contradictory, the disposition is `recovery_pending`.

## 5. Journal layout and recovery

### 5.1 Event records

Every CognitionJournal event has:

~~~text
JournalEvent {
  schema_version,
  journal_seq,
  parent_event_digest,
  event_kind,
  world_id,
  branch_id,
  finality_epoch,
  finality_block_hash?,
  finality_status,
  reorg_epoch,
  agent_id,
  agent_session_id,
  agent_turn_id,
  decision_request_id,
  logical_tick,
  request_digest?,
  response_digest?,
  envelope_digest?,
  receipt_id?,
  retry_seq,
  transport_attempt,
  status,
  payload_digest,
  causal_refs[],
}
~~~

The event payload is bounded and canonical. The full provider response is either represented by a canonical response/action needed for replay or by a content-addressed artifact whose availability and hash are verified. A diagnostic trace without canonical response/action is insufficient for recovery.

Only response-bearing turns use this common ordered event prefix; pre-response failure,
cancellation and backpressure use the explicit branches below:

~~~text
TurnStarted
ContextCaptured
RequestDispatched
ResponseRecorded
DecisionEnvelopeSubmitted
~~~

Terminal paths are explicit: `DecisionValidated` (provisional) → `WorldReceiptLinked` →
`TurnCompleted(status=committed)`; `DecisionRejected` → `TurnCompleted(status=rejected)` with no
receipt/link; `CognitionTurnFailed(status=failed)` → `TurnCompleted(status=failed)` only when the
turn is terminal; and `RecoveryDispositioned(status=pending)` or `ContinuationScheduled(status=pending)`
remains pending until one of those terminal paths. `WorldReceiptLinked` is forbidden on rejected,
failed or pending paths.

The exact non-response and cancellation sequences are:

| branch | exact durable event sequence | terminal/result rule |
| --- | --- | --- |
| response-bearing | `TurnStarted -> ContextCaptured -> RequestDispatched -> ResponseRecorded -> DecisionEnvelopeSubmitted -> DecisionValidated -> WorldReceiptLinked -> TurnCompleted(status=committed)` or its rejected/failed/pending suffix | response/action digest is durable before validation; only normal validation/commit may close it |
| provider/persistence failure before response | `TurnStarted -> ContextCaptured -> (RequestDispatched)? -> CognitionTurnFailed(status=failed) -> TurnCompleted(status=failed)` | no `ResponseRecorded`, envelope, receipt or effect; bounded retry uses a new `retry_seq` |
| cancellation before response | `TurnStarted -> ContextCaptured -> (RequestDispatched)? -> CognitionTurnCancelled(status=rejected, reject_reason=cancelled) -> TurnCompleted(status=rejected)` | no `ResponseRecorded`, `WorldReceiptLinked` or effect |
| scheduler queue full before delivery | `TurnStarted -> ContextCaptured -> SchedulerBackpressure(status=pending) -> RecoveryDispositioned(status=pending)` | no provider call; capacity wake reuses identity and may then enter response-bearing branch |
| cancellation after response but before commit | response-bearing prefix through `ResponseRecorded` (and optional `DecisionEnvelopeSubmitted`) -> `CognitionTurnCancelled(status=rejected, reject_reason=cancelled) -> TurnCompleted(status=rejected)` | durable response cannot become an effect; a committed marker/receipt takes precedence |
| late response after cancellation | `LateResponseRejected(status=rejected, reject_reason=late_response_after_cancel)` referencing the cancelled turn | no `ResponseRecorded`, no turn reopen and no receipt/effect; pre-existing response is only duplicate-late evidence |

DecisionValidated is provisional: it proves submit-time validation only and never implies a world
effect. The commit protocol is:

~~~text
WorldCommitRecordV1 {
  commit_id, envelope_idempotency_key, envelope_digest,
  world_id, branch_id, finality_epoch, finality_block_hash?, finality_status,
  finality_binding_digest, runtime_manifest_hash,
  action_id, parent_tick, parent_world_hash,
  staged_event_root, staged_state_root,
  receipt_id, receipt_digest, reorg_epoch,
  cognition_journal_seq, status: prepared | committed | aborted, abort_reason?,
}
~~~

`abort_reason` is required only when `status=aborted` and is absent for `prepared` or `committed`;
it is a bounded versioned Runtime disposition such as `stale_base`, `cancelled` or
`recovery_operator_abort`, never provider free text. `world_id`, `branch_id`, `finality_epoch`,
`finality_block_hash`, `finality_status`, `finality_binding_digest` and `runtime_manifest_hash` must
exactly match the envelope and the
bindings committed in `parent_world_hash`; a marker cannot be reused across worlds, branches,
finality bindings or runtime manifests.

The externally visible root is a separate trusted `WorldRootViewV1` obtained only from the
world-store committed-head index:

~~~text
WorldRootViewV1 {
  schema_version, world_id, branch_id, logical_tick, state_root,
  head_status: canonical | recovery_pending, commit_id?, quarantine_id?,
}
~~~

Only `state_root` with `head_status=canonical` is public; a staged root or marker alone is not.
For any marker/root/receipt/key conflict, the last verified canonical head (`R_parent` in the
fixture) remains the external root, while the conflicting candidate root and receipt are stored under
a durable `quarantine_id` and the disposition is `recovery_pending`. Recovery may inspect quarantine
records, but they cannot produce a committed Feedback, receipt, WorldReceiptLinked, provider retry or
world effect. A valid committed marker with only a missing projection is not a conflict: it exposes
`R_next` and reconstructs the recorded receipt.

`prepared` stores the staged transition but produces no world effect. The one canonical finalize
boundary atomically (or through the durable commit marker when stores are separate) publishes world
state/event journal, the idempotency key+digest, canonical receipt and `status=committed`. The
marker is the sole recovery anchor; `WorldReceiptLinked` is appended only after receipt durability
and is a replay-safe projection, never a second effect.

The required crash interleavings are: before `prepared` (no effect; revalidate the same key only),
prepared without committed (abort or remain `recovery_pending`, never guess/apply), committed world
state with a missing receipt/key/link (reconstruct from the commit record, never rerun kernel),
complete receipt/key/world commit with missing cognition projection (append the projection), and any
root/key/digest/marker conflict (`recovery_pending`, no provider/effect/retry). Provider failure,
cancellation, retry and continuation events reference the same turn/request and never mutate an
already terminal disposition.

The single marker protocol has one write order: (1) append durable `DecisionValidated`; (2) write
`WorldCommitRecordV1(status=prepared)` while the canonical root remains `R_parent`; (3) in one
world-store transaction write staged world event/state to `R_next`, idempotency key+digest and
canonical receipt `(receipt_id, receipt_digest)`, then mark that same record `committed`; this
transaction commit is the sole effect linearization point; (4) append `WorldReceiptLinked`; (5) append
`CognitionTurnCompleted`. A `prepared` record alone is never visible as a world effect.

Each crash fixture uses this exact oracle; `R_parent`, `R_next`, receipt ids and dispositions
are fixture-bound values, never an unbound root assertion:

| crash prefix | final canonical world root | final receipt | final Feedback/disposition |
| --- | --- | --- | --- |
| before `prepared` | `R_parent` | absent | `recovery_pending`; if the parent is unchanged, one revalidation may finish only as `committed/R_next/receipt_id` or stable `rejected/R_parent/absent` |
| `prepared` only | `R_parent` | absent | `recovery_pending`; a separately durable abort marker closes it as `rejected`, still `R_parent`/absent |
| committed transaction | `R_next` | exact record `(receipt_id, receipt_digest)` | `committed`, exactly one receipt/effect |
| committed transaction with link/completion missing | `R_next` | exact recorded receipt | `committed`; append projections only |
| marker/root/receipt/key conflict | last verified canonical head `R_parent` remains the external root; conflicting candidate root/receipt is durable under `quarantine_id` and is not canonical | absent externally; candidate receipt only in quarantine | `recovery_pending`; no provider, kernel or effect re-execution |

The durable marker is authoritative only for the values listed in its record; a malformed marker or
an impossible root/receipt binding remains `recovery_pending` rather than being silently repaired.

### 5.2 Recovery matrix

| Durable prefix | Recovery operation | Provider call allowed? |
| --- | --- | --- |
| Started/ContextCaptured | rebuild the same request and dispatch | yes, at-least-once with same provider_invocation_key |
| RequestDispatched | retry/observe the same invocation | yes, same provider_invocation_key only |
| ResponseRecorded | reconstruct envelope from stored response | no |
| EnvelopeSubmitted | rerun deterministic validation or read stored disposition | no |
| DecisionValidated without WorldReceiptLinked and without committed commit marker | crash before canonical commit; revalidate/submit the same envelope_idempotency_key or enter stale/rejected; never repeat provider | no |
| prepared commit record without committed marker | only a valid durable `status=aborted` marker closes it as rejected; otherwise recovery_pending | no |
| committed marker/world state with missing receipt or idempotency projection | reconstruct receipt/key/link from WorldCommitRecordV1; never repeat effect | no |
| DecisionValidated without WorldReceiptLinked but with canonical receipt/committed marker | crash after world commit; read receipt and append WorldReceiptLinked; never repeat effect | no |
| Receipt linked without completed | append projection completion | no |
| terminal failure/cancel | wait for explicit new turn/retry policy | no for old request |

Recovery must verify journal prefix, commit marker and all referenced digests before scheduling. If the
response artifact, receipt, idempotency record or commit projection is missing/mismatched, reconstruct
only from `WorldCommitRecordV1`; if the record is ambiguous, enter recovery_pending and expose the
structured fault. Do not issue an unrecorded provider call or re-run a world effect.

#### 5.2.1 Hosted worker loss after dispatch

Trace refs: O7-REQ-4a8be58c-bcda-4efe-b199-1cf9bd9b3330；本条细化同一恢复要求的本地执行器丢失边界，不宣称完整 AC-EXT-008 验收。

上表 `RequestDispatched` 的重试许可要求原执行器的持久调用预算及可恢复 provider outcome 合同仍然可用。Hosted `AsyncAgentRunner` 进程丢失后，仅有 active marker、原 request、Reserved lease 和 canonical dispatch prefix，不能证明外部请求未计费，也不授权重调模型。恢复必须保留原 invocation、lease、retry_seq、transport_attempt、base binding 和当前 authority；单独的本地 marker 不得被清除以开启新请求。

恢复先查原 canonical 请求及受信 Agent scope read-view。`ProviderPrefix` 在一个 canonical 操作内产生 TurnStarted、ContextCaptured、RequestDispatched；不得虚构三个独立 scheduler 提交。恢复必须使用实际生产者保留的 immutable signed payload/correlation；缺失原请求或无法验证当前 owner/delegation/fence、世界和 branch/finality binding 时，持久记录 `model_outcome_unknown` 并保持 recovery pending，不能重签原操作或从事件猜造 Lookup key。已有 response、commit、receipt 或 continuation 必须转入其原结果恢复路径。

受信 Lookup 返回 `HistoryUnavailable` 或 `Expired` 时，执行进度分别投影为历史证据不可用或原 intent 过期的明确 blocker，保留原 phase、签名请求与 lease，不把它们当成 `Unknown` 或实际进展。历史缺失须恢复原 cut 的经验证闭包；当前 World 中保留结果索引不能冒充原提交的历史证明，也不能因此重签、重调模型或退款。

在原 prefix、原 Reserved lease 与当前权限均由 canonical evidence 证实，且无 response/commit 时，允许用已有 `ProviderFailure` 操作和 `cognition_failed` 原因终止已丢失的本地执行器。独立持久恢复原因必须为 `executor_lost_after_dispatch:model_outcome_unknown`：它只陈述本地执行器丢失，不声称外部模型失败、未返回或未计费。Runtime 既有 after-response 拒绝是迟到响应竞争的最终保护；被拒绝时保留原 terminal 请求和阻断原因，不生成新 nonce 尝试绕过。

首次 terminal 和 settlement 请求必须在发送前持久化其签名与 correlation，崩溃后先 Lookup 原请求。Pending/Received/未知 transport outcome 均保留原请求；只有受信的原 key Unknown 才允许重发同一签名 payload。原 fixed cognition unit 按 reserved amount=1 保守 SettleLease，禁止 ReleaseLease、退款或伪称外部 cost 已知；外部 durable call ledger 已消耗的调用保持不变。terminal 与 settlement 的精确 committed receipts 以及后续受信 read-view 必须确认原请求已终结、原 lease 已 Settled、consumed=1、released/refunded=0，才能持久退休同一 orphan 并恢复正常新 turn 的 eligibility。模型原请求永不重发；新 turn 仍受正常 policy、预算和当前权限约束。

验收必须包含原 marker/lease/request 的恢复、原 key Lookup、各 checkpoint 崩溃重入、迟到 response、已知 Rejected、权限变化和缺失原 correlation。只显示 quarantine 不算正向恢复完成；合法 terminal 与 settlement 回读后必须证明正常 admission 可以继续。外部 provider 没有可恢复 outcome 时，其实际响应与费用仍明确未知，不能以本地终止代签其结果。

### 5.3 Commit and delivery guarantees

The provider invocation, actor wake, queue delivery and receipt notification are at-least-once. The provider is expected to deduplicate the stable provider_invocation_key, but runtime cannot make an external service exactly-once. The runtime guarantees exactly-once for envelope_idempotency_key at the `WorldCommitRecordV1` finalize boundary. Journal sequence, world event, debit/effect and execution receipt are not replayed as a second business effect. Replay reads the response/receipt and never performs provider I/O.

Checkpoint/GC may delete only a journal prefix before the checkpoint that has no active turn, pending
wake, retry lineage, unfinalized commit or admissible late response. Every terminal disposition
(committed, rejected, failed, cancelled and its stable reason) keeps its envelope key+digest tombstone,
receipt link and canonical response artifact pinned until `retention_horizon`, which is at least the
maximum of provider retry budget, queue/wake lease, validity/late-response, snapshot-restore and
trusted reorg/finality windows plus configured safety margin. A complete v1 envelope whose
`base_tick`/`issued_at_tick` is below `gc_floor_tick` or whose tombstone is past retention returns
`expired_idempotency`; a legacy DTO/snapshot missing v1 schema, session/turn/request or envelope proof
returns `legacy_no_cognition_proof`. Neither condition can execute. An artifact is GC-eligible only
when no checkpoint, replay manifest, commit record or continuation references it.

## 6. Scheduler and continuation protocol

After a committed tick, the scheduler computes wake reasons using the sole total comparator in this
section: `(deadline_due, next_wake_tick, effective_priority, starvation_deadline_tick, cursor_distance,
canonical(agent_id), canonical(continuation_id), wake_seq)` with its declared directions. It appends the wake/turn record
before delivering to an actor. Delivery may duplicate; the actor/scheduler deduplicates by
agent_session_id/agent_turn_id/decision_request_id or continuation_id/wake_seq. Each logical tick
has `max_total_wakes_per_tick` and `max_wakes_per_agent_per_tick`; agents are served by a durable
stable round-robin cursor, with bounded aging for pending items and no starvation. Harness/Agent owns
the policy that proposes a continuation; Runtime owns durable schedule validation, persistence, wake
and recovery. Scheduler enqueue is non-blocking: a bounded queue full condition records
scheduler_backpressure with wake identity and retry sequence as durable pending/deferred state and
never blocks the world worker or calls provider synchronously. Capacity recovery resumes in the same
canonical order.

The v1 fairness fixture freezes `max_total_wakes_per_tick=8`,
`max_wakes_per_agent_per_tick=1`, `aging_after_ticks=2`, and `max_starvation_ticks=4`, with the
sole total comparator below (including cursor distance and all canonical tie-break fields). An eligible pending item waiting `aging_after_ticks`
receives at most one priority-level promotion per logical tick and never bypasses validity, reorg or
cancellation checks. No eligible item may wait more than `max_starvation_ticks` logical ticks; if a
budget or full queue prevents service, Runtime atomically records durable
`pending/scheduler_backpressure` at the ceiling, removes the item from the ready set temporarily,
and re-adds it after capacity returns with its original wake identity and age. `scheduler_cursor` is
the following durable record and advances atomically with the wake selection:

~~~text
SchedulerCursorV1 {
  schema_version, logical_tick, last_served_agent_id?, cursor_seq, policy_config_digest,
}
~~~

`policy_config_digest = H_v1("oasis7.runtime.scheduler-policy.v1", canonical({
max_total_wakes_per_tick, max_wakes_per_agent_per_tick, aging_after_ticks, max_starvation_ticks,
initial_priority, comparator, service_order }))`; the fixture values and field order are covered by this digest, preventing an old
cursor from silently replaying under a changed fairness policy.

An empty cursor starts at canonical minimum agent id. The scheduler commits the updated cursor and
wake/turn record before actor delivery. Recovery resumes from that exact cursor; missing, invalid or
journal-inconsistent cursor enters `recovery_pending` and never resets ordering or calls the provider.

The sole total fairness comparator is
`(deadline_due DESC, next_wake_tick ASC, effective_priority DESC, starvation_deadline_tick ASC, cursor_distance ASC,
canonical(agent_id) ASC, canonical(continuation_id) ASC, wake_seq ASC)`. Runtime assigns every
accepted schedule `initial_priority=0` and `eligible_since_tick`;
`effective_priority = min(7, initial_priority + floor((current_tick - eligible_since_tick) /
aging_after_ticks))`, never a provider/Harness-supplied priority. The
`starvation_deadline_tick = eligible_since_tick + max_starvation_ticks` and `deadline_due =
current_tick >= starvation_deadline_tick`; because `deadline_due` is the first key, an eligible item
at its deadline is attempted before every non-deadline ordinary-priority item. `cursor_distance` is the
ring distance from the persisted `last_served_agent_id` to the next canonical ready-agent; an empty
cursor starts at canonical minimum. Every service attempt, including queue-full ceiling
backpressure, advances and persists the cursor in the same scheduler transaction. The durable record
retains `backpressure_count`, original `eligible_since_tick` and wake identity, so retries cannot
reset aging or invent priority. A crash before that transaction leaves the cursor unchanged; a crash
after it but before actor delivery resumes with the committed cursor and same wake identity. The
comparator, cursor and policy_config_digest are the restart oracle.

An active turn has a bounded lease/status record. Lease expiry is a scheduler recovery fact, not permission to execute the old response against a new world. A late response is submitted through normal MVCC and becomes stale/expired or, if already committed, resolves to the prior receipt.

For continuation:

1. consume the current schedule and append ContinuationWoken;
2. check current world event/tick/receipt and precondition digest;
3. if valid, create the next envelope or deterministic continuation action;
4. if invalid, append a terminal disposition;
5. persist the next wake only after the current continuation transition is durable.

The scheduler must not depend on LlmAgentBehavior.active_execute_until, a process-local sleep, a provider callback closure or a global feedback deque. Those may remain compatibility inputs during migration but cannot be the recovery truth; a Harness continuation proposal must first become a durable Runtime schedule.

ContinuationProposalV1 is the wire seam from Harness to Runtime:

~~~text
ContinuationProposalV1 {
  schema_version,
  continuation_proposal_id,
  world_id,
  agent_id,
  agent_session_id,
  agent_turn_id,
  decision_request_id,
  origin_turn_id,
  origin_request_digest,
  action_or_plan_kind,
  action_or_envelope_digest?,
  remaining_budget: { unit: steps | ticks, value: u64 },
  baseline_observation_digest,
  goal_digest,
  policy_digest,
  policy_revision,
  precondition_summary,
  precondition_digest,
  wake_conditions[],
  valid_until_tick?,
  source,
  proposal_digest,
}
~~~

The fields and names above match the paired Harness `ContinuationProposalV1` schema byte for byte;
`wake_conditions[]` is `WakeConditionV1[]`, and no Runtime alias is accepted on the wire.
Harness owns continuation_proposal_id and policy semantics. Runtime validates current
world/agent/session/turn/request binding, persists the accepted proposal, allocates continuation_id,
wake_id, wake_seq and next_wake_tick, and emits ContinuationScheduled and ContinuationWoken with the
same correlation. Runtime retains remaining_budget unit/value; it never converts steps into ticks.
There are no proposal_id, proposer_agent_id, request_digest, action_digest, remaining_ticks or
expires_at_boundary wire aliases. An invalid or stale proposal is rejected without a wake, receipt or
world effect.

Runtime verifies `proposal_digest = H_v1("oasis7.cognition.continuation-proposal.v1",
canonical(proposal_without_proposal_digest))`. After allocating durable schedule correlation it
computes `continuation_digest = H_v1("oasis7.cognition.continuation-context.v1",
canonical({continuation_proposal_id?, proposal_digest?, continuation_id?, wake_id?, wake_seq?,
world_id?, branch_id?, finality_epoch?, finality_block_hash?, finality_status?, reorg_epoch?,
runtime_manifest_hash?, remaining_budget?, valid_until_tick?, status?, continuation_status_digest?,
terminal_disposition?}))`. Both use the shared
BLAKE3-256/RFC 8949 deterministic CBOR registry and exclude their own digest field. The unique empty
sentinel is the all-absent canonical context object; adapters cannot substitute an empty string,
missing outer field or implementation-specific null.

<a id="7-integration-boundaries"></a>
## 7. Integration boundaries：边界与结构

### Runtime

Runtime validates and persists Harness-issued session/turn/request identity, and owns canonical runtime hashing, journal append, snapshot references, MVCC validation, action commit, receipt linking, replay and recovery. Runtime allocates journal_seq, action_id, receipt_id and wake_id; it does not replace Harness agent_session_id, agent_turn_id or decision_request_id with local IDs. Existing ActionEnvelope can be read through an explicit legacy adapter; a legacy action has no stale safety and must not be labeled as an AgentDecisionEnvelope until it is wrapped with a captured base identity and explicit compatibility disposition.

### Agent

Agent owns prompting, context assembly, memory selection/write semantics, goal evaluation, model/provider choice, and strategy. Agent returns a response/envelope candidate and diagnostic artifacts. It cannot write world state or turn a diagnostic trace into a replay input. Agent-specific continuation semantics must map to the bounded scheduler continuation contract before they can survive restart.

### FeedbackEnvelope mapping

Runtime dispositions map to a target FeedbackEnvelope as follows:

| Runtime disposition | status | reject_reason | receipt / WorldReceiptLinked |
| --- | --- | --- | --- |
| accepted | committed | absent | canonical receipt and exactly one WorldReceiptLinked |
| stale_base, expired | rejected | stable disposition name | absent; no WorldReceiptLinked, world event, effect or debit |
| stale_capability_snapshot, authority_denied, intent_conflict | rejected | stable disposition name | absent; no WorldReceiptLinked |
| reorg_invalidated, finality_anchor_mismatch | rejected | stable disposition name | absent; no WorldReceiptLinked, world delta, or effect |
| precondition_failed, action_rejected | rejected | stable disposition name | absent; no WorldReceiptLinked |
| idempotency_conflict | rejected | idempotency_conflict | absent; no second effect or WorldReceiptLinked |
| duplicate with same envelope_idempotency_key and digest | original canonical status | original reason | original receipt only when the original was committed |
| failed_provider, failed_persist | failed | stable failure reason | absent unless a committed receipt was already durable |
| cognition_failed | failed | cognition_failed | absent; a committed marker/receipt takes precedence and remains committed |
| recovery_pending | pending | stable recovery reason | absent unless a committed receipt was already durable |
| retry_scheduled | pending | retry_scheduled | absent; preserve lineage and do not finish the old turn |
| product no-effect outcome | rejected | no_effect | absent; no WorldReceiptLinked, world event, effect or debit |
| scheduler_backpressure | pending | absent; reason remains in durable scheduler disposition | absent; no WorldReceiptLinked or world effect |
| cancelled | rejected | cancelled | absent; no WorldReceiptLinked, world delta or effect |
| `WorldCommitRecordV1(status=aborted)` | rejected | recorded `abort_reason` | absent; no WorldReceiptLinked, world delta or effect |
| late_response_after_cancel | rejected | late_response_after_cancel | absent; no turn reopen or effect |
| legacy_no_cognition_proof | rejected | legacy_no_cognition_proof | absent; no WorldReceiptLinked or world effect |

The canonical status vocabulary is committed/rejected/failed/pending. A product no-effect outcome
maps to rejected with reject_reason=no_effect; it is not a fifth status. The legacy
success/failure and summary fields must be mapped by an explicit compatibility adapter: only
`success=true` with a matching `WorldCommitRecordV1(status=committed)` and canonical receipt becomes
committed; legacy success without that marker/receipt becomes
`rejected + reject_reason=legacy_no_cognition_proof`. `success=false` with a runtime disposition
becomes rejected; provider/transport failure becomes failed; unresolved recovery becomes pending.
Stale remains a reject_reason, not a new status. Rejected/no-receipt fixtures must assert no
WorldReceiptLinked and no world mutation after submit and replay.

`retry_scheduled` is non-terminal pending; transport retries only increment `transport_attempt`,
while semantic retries create a new `retry_seq`/turn/request. `cognition_failed` is terminal failed.
Cancellation closes the active turn, and a late response becomes `late_response_after_cancel` without
reopening it. A committed `WorldCommitRecordV1` or matching canonical receipt always takes precedence
over a later `failed_persist` projection error; Feedback remains committed while missing links are
recovered.

### AgentIntentV2

The optional origin_intent_ref is checked against the existing durable ledger. Cognition lifecycle status is stored in CognitionJournal; AgentIntentV2 status remains the authority for its own player/authenticated intent. A failed cognition attempt does not invent or transition a player intent, and a player intent transition does not imply provider completion unless an explicit receipt link exists.

### Capability and policy

Current capability generation is limited to explicit existing DecisionRequest capability
catalog/context, ProviderBacked capability-context and AgentIntentV2 paths; it is not proof that
every turn is automatically wired. The target scheduler captures a per-turn snapshot and injects
its digest. At submit, host/runtime rebuilds the current catalog/context and revalidates the
candidate response, required capabilities, policy, module binding, budget and action rules. A
provider cannot widen a catalog, mint a grant, choose an unbound module instance or use an old
capability snapshot.

### WASM and external effects

WASM/module calls remain within the existing staged deterministic execution pipeline. An envelope may request a module command, but module ABI/schema/capability/output validation remains the WASM/runtime boundary. External effects are emitted only after canonical commit through the existing receipt/outbox contract; cognition replay never re-dispatches an external business effect.

<a id="8-rollout-and-compatibility"></a>
## 8. Rollout and compatibility：决策与风险

### P0.1

Identity/correlation only: propagate the Agent-owned opaque request_digest, define turn/request/origin references, provider_invocation_key, envelope_digest and envelope_idempotency_key, and persist enough metadata to correlate request, response, envelope, feedback and receipt. This phase cannot claim production async.

### P0.2

Async AgentActor plus MVCC: move provider I/O out of World::step, return data through a non-blocking queue, and enforce base state, capability/authority bindings, valid_until and preconditions at submit. This phase cannot claim production async until P0.1 and P0.3 also pass.

### P0.3

Minimum journal/recovery: persist the turn lifecycle, canonical response/action, feedback mapping, checkpoint head and recovery disposition. Crash/replay must not call provider after ResponseRecorded and must reproduce receipt/state roots. Production async is claimable only after P0.1–P0.3 evidence is complete.

### P1

Make Runtime scheduler/actor status and continuation schedules durable while Harness owns continuation proposals; isolate mailboxes and feedback by agent/turn/request; add checkpoint references and crash injection coverage; converge Builtin and ProviderBacked on the same envelope and journal. Keep legacy synchronous runner only behind an explicit compatibility mode.

### P2

Integrate Agent-owned memory/goal/prompt policies and bounded provider cost/latency metadata after their professional contracts are separately approved. These additions may enrich context/artifacts but cannot alter runtime identity, authority, stale rejection or replay rules.

Legacy snapshot/journal readers must use an explicit versioned, read-only compatibility adapter.
An old queued/in-flight ActionEnvelope on restore is surfaced as
`rejected + reject_reason=legacy_no_cognition_proof` (or an explicitly operator-owned pending
compatibility record), never reconstructed as a fresh MVCC envelope, given a synthetic base hash or
auto-submitted. Missing cognition records mean legacy_no_cognition_proof, not proof that the old
action was fresh or replay-safe. New execution must require the new envelope contract unless a
compatibility lane explicitly records reduced guarantees; old fields remain readable until the
configured retention window and all readers have migrated.

## 9. Verification matrix

| Fixture | Required assertion |
| --- | --- |
| blocked provider + advancing world | world tick completes without provider wait or world mutation from the actor |
| same request retry | same key/digest returns one disposition and one receipt |
| key collision | same key/different digest is rejected before effect |
| delayed response | base tick/hash mismatch is stale and leaves state/journal business effect unchanged |
| capability/authority change | stale capability or AgentIntentV2 mismatch fails before kernel effect |
| crash at every journal edge | restore yields the §5.1 oracle: `R_parent`/absent for pre-commit prefixes, or `R_next` plus the recorded receipt for committed prefixes, with the table disposition |
| response already recorded | recovery provider call count does not increase |
| duplicate/late wake | one continuation/wake sequence, no duplicated action |
| bounded scheduler queue full | enqueue returns without blocking the world worker; one durable pending/scheduler_backpressure record; provider call, receipt, WorldReceiptLinked, event/effect/debit counts remain zero; releasing capacity produces exactly one recovery wake and terminal disposition |
| scheduler fairness/starvation | multi-Agent same-tick and long-backpressure inputs follow the sole comparator `(deadline_due, next_wake_tick, effective_priority, starvation_deadline_tick, cursor_distance, canonical(agent_id), canonical(continuation_id), wake_seq)` with its declared directions; per-agent/global service budgets, durable round-robin/aging and no-starvation bounds hold |
| WakeConditionV1 | every kind, missing event/receipt, false predicate, unknown field, expiry and GC'd reference is deterministic, bounded and replayable with the recorded evaluation head/hash |
| commit interleavings | crash at prepare, commit marker, world state/event, idempotency record, receipt and CognitionJournal projection boundaries either completes from WorldCommitRecordV1 or enters recovery_pending; no provider/kernel/effect re-execution |
| checkpoint/GC horizon | active/pending/retry/commit/reference pins prevent deletion; terminal key tombstones and response artifacts survive the horizon; expired duplicate keys fail closed |
| reorg/finality invalidation | old branch/epoch pending turns, responses and continuations become reorg_invalidated without receipt/effect; committed receipt is projected once and never re-executed |
| legacy restore | old queued/in-flight action becomes legacy_no_cognition_proof and is not auto-submitted or given synthetic MVCC freshness |
| replay | no provider/network call; same event sequence, receipt digest and state root |
| Builtin/provider parity | backend differences stay in Agent-owned artifacts; host rejection/acceptance semantics match |
| retention/size overflow | bounded structured failure, never silent truncation of canonical records |

The implementation review must record immutable fixture input, schema/version, request/envelope digests, journal head, provider call count, recovery disposition, event/receipt/state roots and compatibility adapter status. Until those artifacts exist, this design remains target/partial rather than proven.

Executable targets are fixed as follows: docs use `./scripts/doc-governance-check.sh`; P0.1 uses
`env -u RUSTC_WRAPPER cargo test -p oasis7_runtime_host --lib agent_cognition_identity`; P0.2 uses
`env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib agent_cognition_mvcc`; P0.3 uses
`env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib agent_cognition_recovery`; integration uses
`env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib agent_cognition_scheduler_backpressure` for the
bounded queue-full fixture, `env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib agent_cognition_scheduler_fairness`
for service budgets/starvation, `env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib agent_cognition_wake_conditions`
for condition evaluation, `env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib agent_cognition_commit_interleavings`
for atomic crash recovery, and `env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib agent_cognition_retention_gc`
for checkpoint/GC safety. Integration also uses
`./scripts/ci-tests.sh required`; multi-Agent/long-run/restore/parity proof uses
`./scripts/ci-tests.sh full`. These focused filters are required implementation deliverables. Until
they exist and emit immutable inputs, digests, journal/provider-call counts, dispositions, receipt
and state roots, the corresponding capability remains target rather than proven.

### 11.1 验证映射表

The method below is a persistent validation plan with source-inspection evidence for this documentary correction. Fixture references identify existing bounded tests, not executed results or substitutes for the original §9 deliverables.

| 上游条款 | 本设计承接 | 接受边界 / environment | 验证方法与精确入口 | 证据目标与当前结果 | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [professional_acceptance: PRD §1](agent-cognition-lifecycle.prd.md#1-目标与边界) | [Boundary map](agent-cognition-lifecycle.design.md#1-boundary-map) | Pinned source 9410adcb443e09d4b56ff559d3a48cec402441b9, native runtime-live Builtin/ProviderBacked; synchronous simulator compatibility remains separately applicable, not native target proof. | Inspect llm_sidecar_runner.rs:211–229 and async_agent_runner.rs:258–277,360–383,792–825 against runner.rs:470,573–607. Locate [actor fixture](../../../crates/oasis7_runtime_host/src/tests/agent_cognition_live_actor.rs), world_tick_does_not_wait_for_an_outstanding_provider:60: blocking provider plus logical counter progress; distinguish that oracle from the actual kernel-step adapter and waiting run_one_turn helper. | Issue #4116 source-author evidence records immutable source/diff hashes, locators, preservation and governance output. Wiring and fixture assertion read; fixture not executed in this documentation correction. | No arbitrary-fault bounded World commit, replay/provider prohibition, full durable scheduler or remote/browser proof from logical-counter/mock evidence.  Source-evidence applicability sub-obligation only: Product N/A; reason: locating and qualifying bounded source evidence does not independently establish a player result; scope: only native Builtin/ProviderBacked worker/poll versus synchronous simulator compatibility source qualification. Result obligations (not N/A): canonical World advancement while provider remains in flight, and successful durable Wait only after admission with scheduled/pending readback and wake/resume; retained PRD §1/§9 and body acceptance apply. Product-leaf alignment of those result obligations is not resolved by this package or by the two limited recovery dependencies. |
| [professional_acceptance: PRD §9](agent-cognition-lifecycle.prd.md#9-证据锚点与专业跟进) | [Boundary map](agent-cognition-lifecycle.design.md#1-boundary-map) | Same pinned 941 native lane; ordinary Wait admission/current-context readback is distinct from legacy execute-until and WaitTicks timer. | Inspect llm_sidecar_async.rs:490–529, llm_sidecar_cognition_wait.rs:419–592 and llm_sidecar_cognition.rs:339–442,757. Locate [native Wait fixture](../../../crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/tests/auth_actions_provider_context.rs), runtime_builtin_wait_enters_the_shared_harness_lifecycle:786: mock HTTP and injected binding/capability fixture assert shared admission; inspect admission failure branch separately rather than treating a Wait decision as success. | Issue #4116 evidence records pinned source and fixture hashes, ordinary Wait versus timer locators and unexecuted qualification. Current seam/source inspected; mock fixture not executed and not an independently verified finality certificate. | No actual real-provider paired artifacts, complete crash/snapshot-tail recovery, remote restart/reconnect/rebind/reorg, full exactly-once or browser service proof.  Source-evidence applicability sub-obligation only: Product N/A; reason: locating and qualifying bounded source evidence does not independently establish a player result; scope: only ordinary Wait admission/readback/wake qualification versus WaitTicks local timer. Result obligations (not N/A): canonical World advancement while provider remains in flight, and successful durable Wait only after admission with scheduled/pending readback and wake/resume; retained PRD §1/§9 and body acceptance apply. Product-leaf alignment of those result obligations is not resolved by this package or by the two limited recovery dependencies. |
| Trace refs: O7-REQ-4a8be58c-bcda-4efe-b199-1cf9bd9b3330；[product_requirement: REQ-EXT-008](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-008) / AC-EXT-008 | [Journal/recovery](#5-journal-layout-and-recovery) | Existing professional PRD §4.2 recovery receiver → design §5.1–5.3, with §7 integration and §9 verification: after ResponseRecorded, replay the recorded response without provider redispatch; reconcile unknown submission against the original marker/key/receipt, repair committed projections only, never repeat canonical world effects or revive old branch/authority. Typed in-memory fixture seams; not process-kill or external durable-store fault injection. | Inspect [recovery fixtures](../../../crates/oasis7_runtime/src/tests/agent_cognition_recovery.rs), especially durable_response_replay_does_not_invoke_provider_again and duplicate_replay_is_projection_idempotent_and_has_one_effect_receipt_event; inspect agent_cognition_commit_interleavings.rs, committed_missing_receipt_key_or_link_repairs_projection_only and marker_root_key_or_receipt_conflict_exposes_parent_and_quarantines_candidate. Keep every original §9 focused/required/full target. | Source assertions located at 9b6a7674458cd0b7a61fcca2fabbe1a5377ab737; not executed. Provider probe unchanged, duplicate root/receipt/disposition/event/effect/debit unchanged; missing projection repairs=3 with zero new effect; conflicts quarantine with retry=0. | Limited Runtime dependency only: excludes private-context-loss notice/trusted replanning UI, real remote restart, complete production history and full EXT-008 acceptance. EXT remains partial design/implementation. No all-platform, real-provider/finality, actual disk crash or production certification. |
| Trace refs: O7-REQ-6044cb04-5fbb-4c68-81a6-fc57cfdd608a；[product_requirement: REQ-COLLAB-006](../../product/agents-world-simulation/player-runtime-collaboration.prd.md#req-collab-006) / AC-COLLAB-006 | [Journal/recovery](#5-journal-layout-and-recovery) | Existing professional PRD §4.2 recovery receiver → design §5.1–5.3, with §7 integration and §9 verification: after ResponseRecorded, replay the recorded response without provider redispatch; reconcile unknown submission against the original marker/key/receipt, repair committed projections only, never repeat canonical world effects or revive old branch/authority. Typed in-memory fixture seams; not process-kill or external durable-store fault injection. | Inspect [recovery fixtures](../../../crates/oasis7_runtime/src/tests/agent_cognition_recovery.rs), especially durable_response_replay_does_not_invoke_provider_again and duplicate_replay_is_projection_idempotent_and_has_one_effect_receipt_event; inspect agent_cognition_commit_interleavings.rs, committed_missing_receipt_key_or_link_repairs_projection_only and marker_root_key_or_receipt_conflict_exposes_parent_and_quarantines_candidate. Keep every original §9 focused/required/full target. | Source assertions located at 9b6a7674458cd0b7a61fcca2fabbe1a5377ab737; not executed. Provider probe unchanged, duplicate root/receipt/disposition/event/effect/debit unchanged; missing projection repairs=3 with zero new effect; conflicts quarantine with retry=0. | Limited Runtime dependency only: excludes collaboration message/snapshot pagination, unanswered questions, pending approvals, cross-device redelivery and complete COLLAB-006 acceptance. Existing design-covered/partially-implemented product state is unchanged. No all-platform, real-provider/finality, actual disk crash or production certification. |

Source-inspection qualification (9b6a7674458cd0b7a61fcca2fabbe1a5377ab737): the 9410ad source-author baseline and its historical line references above are retained as provenance, not relabeled as current. In [AsyncAgentRunner](../../../crates/oasis7_runtime_host/src/agent_execution/async_agent_runner.rs), `step_world_without_waiting_for_provider` at 856 increments a logical counter and polls; `step_kernel_without_waiting_for_provider` at 870 calls kernel.step; `run_one_turn` at 889 intentionally waits. The actor fixture's logical_tick+1/in-flight assertions do not establish bounded canonical World commit under arbitrary faults. The native Wait fixture at 786–954 uses mock HTTP and injected finality/capability, asserts scheduled/pending continuation then wake/resume, two requests and lifecycle journal correlation; it is not real-provider, independent finality or cross-process recovery evidence.

The companion [commit interleavings source](../../../crates/oasis7_runtime/src/tests/agent_cognition_commit_interleavings.rs) supplies the additional marker/projection assertions named in the two recovery rows. The recovery source also defines legacy snapshot rejection with `legacy_no_cognition_proof`, `auto_submitted=false` and no receipt. Commit fixtures distinguish before/prepared `R_parent` with no receipt and zero provider/kernel/effect/debit from committed `R_next` and the exact recorded receipt. The aborted fixture's internal report disposition `aborted` does not replace the §7 Feedback mapping `rejected` plus recorded abort_reason. These are bounded assertion definitions, not executed results; historical source comments saying “RED fixtures” do not establish current failure, and source presence does not establish passing acceptance.

The §5 sequences use both `TurnCompleted` and `CognitionTurnCompleted`; this naming/adapter ambiguity remains for professional review. This documentary correction does not rename either event, change a wire contract or resolve that ambiguity by inference. The #4744 non-wasm cfg hunk on RuntimeContinuationAuthority is a platform-specific wiring change, not evidence of native/wasm/remote parity or a reason to suppress the preserved lane correction. P0.1–P0.3, P1/P2 and all original §9 obligations remain target/partial until their own required artifacts are obtained.
