# Agent Harness 与统一游戏客户端边界

- 状态：目标合同；本设计不声明代码迁移、真实 Runtime 支持或部署验收已完成。
- Owner role：`agent_engineer`；协作：`runtime_engineer`、`viewer_engineer`、`qa_engineer`、`producer_system_designer`。
- 审读基线：`nil-studio/oasis7@d6f6ff3d10f0f2990bf17a111d55c7b36ebf0a5d`；2026-10-15。当前/目标/差距见 §3；后续候选另记录实际源码与环境。
- 产品主责：[Agent/provider 体验连续性](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#first-party-agent-client)；[配对体验设计](../../product/agents-world-simulation/provider-agent-experience-continuity.design.md)。
- 系统入口：[LLM / external runtime](README.md)。实际实施与验证：[Issue #4726](https://github.com/nil-studio/oasis7/issues/4726)。

## 1. 问题、目标与非目标

当前已抽出通用 Harness primitives，但内置模型和 simulator/Viewer 的接线、外部签名客户端仍依赖主应用。仅移动文件不能保证内外 Agent 在观察、权限、重试和世界效果上的同一路径。

目标是把官方内置 Harness 作为第一方游戏客户端：内置决策与外部 Runtime 消费同一游戏交互合同，项目维护的 Rust/CLI 客户端复用可靠性实现，服务端统一准入和权威执行。World 不知道模型是谁，Harness 不取得 World 实现。

非目标：重写 Harness、创造第二套 Game API/任务数据库/共识；要求所有外部 Runtime 使用官方 Harness/SDK；强制同进程调用绕 HTTP；独立仓库或微服务平台；改变玩法、世界节奏、默认入口、支持矩阵和部署许可；无损迁移 Runtime 私有记忆。文档合入不启用路由、不松授权、不关闭旧代码。

## 2. 上游约束与相关角色

产品 owner 拥有可理解的选择与结果；agent owner 拥有客户端和决策编排；runtime owner 拥有世界权威、任务/执行许可和恢复；Viewer/launcher owner 消费状态并组织启动，不成为世界写者；QA 按实际候选分层取证。

现有 [Game API](external-agent-game-api.design.md#api-composition)、[外部 Runtime adapter](external-agent-runtime-adapter.design.md#adapter-loop)、[Runtime cognition](../../world-runtime/runtime/agent-cognition-lifecycle.prd.md)、[协作权威](../../world-runtime/runtime/player-runtime-collaboration.design.md)、[Provider Switch](provider-switch-intent-continuity.design.md#des-psw-003)各自继续拥有协议、控制与恢复细节。本文收敛它们的调用与依赖关系，不复制其状态机。

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | 已声明能力内保持单向依赖和唯一世界权威，官方客户端没有内部特权捷径 | [DES-AGC-001](#des-agc-001) | agent / runtime；现有共享合同与 World Service | 不承诺模型策略、费用/延迟或所有平台已支持 |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | 相同主体、授权、任务版本、世界切点与观察范围下复用编码、签名、准入和结果恢复合同 | [DES-AGC-002](#des-agc-002) | agent / runtime；Game API、普通客户端与 Runtime 验证 | 随机 ID 不要求字节相同；合同一致不证明真实模型 parity |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | 单操作恢复区分本地交付阶段、已验证结果与当前允许动作，保留原件身份及各操作写边界 | [原操作 port](#original-operation-lifecycle-port) | agent / runtime；Game API、普通客户端与 Runtime 验证 | 随机 ID 不要求字节相同；合同一致不证明真实模型 parity |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | 有效完整目标和授权观察驱动主动决策；不以 shadow World、截断或过期 Context 补能力缺口 | [DES-AGC-003](#des-agc-003) | agent / runtime；输入完整性、Context 与目标控制合同 | 不扩大 lane 观察范围，不放宽 TTL/tick/deadline |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | 关闭已迁移场景的旧通道后仍可完成目标与恢复，全部保留能力逐项收口 | [DES-AGC-006](#des-agc-006) | agent / runtime / QA；能力映射与旧消费者 | 首样例不证明全量生产能力、冷进入或完整 starter chain |
| Trace refs: O7-REQ-d452396d-291d-41a5-a912-6d615b58c29e；[REQ-AGENT-PARITY-004](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-004) | 控制循环独立处理停止、许可和预算变化，模型阻塞不阻塞世界且不静默替代 | [DES-AGC-003](#des-agc-003) | agent / runtime；执行许可、模型预算与世界推进 | 不承诺未测规模、云托管或固定性能收益 |
| Trace refs: O7-REQ-d452396d-291d-41a5-a912-6d615b58c29e；[REQ-AGENT-PARITY-004](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-004) | 玩家可确认实际执行方、运行位置、费用/预算、委托与停止状态，不误报持续托管 | [DES-AGC-005](#des-agc-005) | agent / launcher / Viewer / QA；实际进程和玩家入口主责 | 不新增云托管、免费模型、默认执行方或其它入口支持 |
| Trace refs: O7-REQ-d452396d-291d-41a5-a912-6d615b58c29e；[REQ-AGENT-PARITY-004](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-004) | 迁移和升级保留便捷启动、执行方状态与阻塞解释，不通过旧通道静默兜底 | [DES-AGC-006](#des-agc-006) | agent / launcher / Viewer / QA；实际发行组合与兼容性 | 不把单平台或局部安装成功升级为全部组合已支持 |
| Trace refs: O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5；[REQ-AGENT-PARITY-002](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-002) | 新旧执行方切换保留原未知请求，隔离迟到结果且不重放 | [DES-AGC-004](#des-agc-004) | runtime / agent；Provider Switch 与 task fence 合同 | 不授予无权读取或自动撤回已提交作业的能力 |
| Trace refs: O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5；[REQ-AGENT-PARITY-002](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-002) | 单操作恢复区分本地交付阶段、已验证结果与当前允许动作，保留原件身份及各操作写边界 | [原操作 port](#original-operation-lifecycle-port) | runtime / agent；Provider Switch 与 task fence 合同 | 不授予无权读取或自动撤回已提交作业的能力 |
| Trace refs: O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5；[REQ-AGENT-PARITY-002](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-002) | 迁移和回滚保留旧缓存/历史读取，不复活旧执行资格或丢弃未知结果 | [DES-AGC-006](#des-agc-006) | runtime / agent；历史格式、Provider Switch 与支持构建 | 保留历史读不代表旧执行权限或所有 binary 可降级 |
| Trace refs: O7-REQ-21f1c7b1-8be0-438e-8f92-d4d1b34be0e6；[REQ-AGENT-PARITY-001](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-001) | 分能力、平台和执行方独立取证，局部共享不冒充全量支持或 parity | [DES-AGC-006](#des-agc-006) | 产品 / agent / QA；支持矩阵与实际证据 | 不代签未运行Runtime、冷进入、完整首局、公开发行或部署 |
| Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；[AC-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-018) | 客户端区分自有主体零人工干预冷入场/自设目标与人类受托 `broker-call` 执行隔离，保持原件幂等与资源边界 | [DES-AGC-002](#des-agc-002) | identity / agent / runtime；Game API bootstrap 与受保护存储 | 不承诺绕过服务端准入配额或自动将受托资源提权为 owner |

## 3. 当前状态、目标状态与差距

本表记录固定基线的源码事实与目标差距，不是执行台账。已迁出文件链接固定在原基线；当前共享客户端实现见 [SDK](../../../crates/oasis7_game_client_sdk/src/device_client.rs)，交付及剩余范围见 [Game API 当前实施范围](external-agent-game-api.design.md)。

| 对象 | 固定基线事实及定位 | 目标与差距 |
| --- | --- | --- |
| Harness | [`oasis7_agent_harness`](../../../crates/oasis7_agent_harness/src/lib.rs) 已导出 actor、TurnEngine、记忆/continuation 与 ModelProvider；[`Cargo.toml`](../../../crates/oasis7_agent_harness/Cargo.toml) 不依赖主应用 | 保留算法，把仍在应用内的模型/prompt/策略接线移为客户端实现；crate 存在不等于路径统一 |
| 内置接线 | [`agent_harness_adapter`](../../../crates/oasis7_runtime_agent_host/src/agent_execution/agent_harness_adapter.rs)、[`llm_agent`](../../../crates/oasis7_runtime_agent_host/src/agent_execution/llm_agent.rs)、[`llm_sidecar`](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/llm_sidecar.rs) 仍使用 simulator/runtime 类型（零特性决策契约、prompt/budget、JSON 准入与本地回环 HTTP 传输已由 `#11230` 抽离至 [`oasis7_provider_decision`](../../../crates/oasis7_provider_decision/src/lib.rs)） | 按权威拆分，客户端只消费合法投影；不能整体搬走 World 权威或以 shadow kernel 补观察 |
| 普通客户端 | [`client.rs`](https://github.com/nil-studio/oasis7/blob/d6f6ff3d10f0f2990bf17a111d55c7b36ebf0a5d/crates/oasis7/src/bin/oasis7_game_client/client.rs)、[`client_build.rs`](https://github.com/nil-studio/oasis7/blob/d6f6ff3d10f0f2990bf17a111d55c7b36ebf0a5d/crates/oasis7/src/bin/oasis7_game_client/client_build.rs) 已实现签名、报价和原操作恢复，但 import 主 crate 的 runtime/world_service/private_goal_store | 抽轻量客户端与必要公共合同，CLI 变薄；仅换目录而保留反向依赖不算完成 |
| 外部能力 | [`oasis7-play`](../../../skills/oasis7-play/SKILL.md) 是 prepared-world 普通签名客户端 profile，覆盖移动、转运、内置建厂/配方和原结果查询 | 不等于完整 Game HTTP 写目录、冷进入、通用模块或两个真实 Runtime 全首局已交付 |
| 权威接缝 | [`RuntimeAuthority`](../../../crates/oasis7_agent_harness/src/authority.rs) 要求宿主验证 lease/receipt/continuation；[`共享 API`](../../../crates/oasis7_agent_api/src/lib.rs) 只承载提案和投影 | 以受信客户端适配供给已验证读模型，不能让客户端自签世界最终性或创建执行许可 |

现有 Game HTTP bootstrap 的只读/默认关闭边界以及原生 World Service 任务写入切片按 [Game API 当前实施范围](external-agent-game-api.design.md)保持。这里的统一业务合同不是“所有 `/v1/game/*` 已上线”的别名，也不是旧 `/v1/provider/*` 的重命名。

## 4. 边界与结构

<a id="des-agc-001"></a>

工程检查的测试归属：Game Client 协议/cache 单测禁止经 dev helper 回拉后端；Harness 与 Provider Local Bridge 的宿主禁令按 normal/build 生产闭包检查，测试仍编译实际 dev 输入，真实 World 集成留在 Service/宿主，不将生产约束自动扩大到 dev。

### DES-AGC-001：职责、依赖与复用边界

`oasis7_client_storage` 承载私有目录、私钥文件、加密记录、操作状态和本地模型调用预算持久化；不依赖 HTTP transport 或世界执行。共享客户端与世界服务直接消费该存储库，`oasis7_game_client` 保留旧公开路径的重导出。文件格式、权限校验、锁、原子写入和预算语义保持不变；本地预算与操作记录不授予世界权限。

World Service 客户端 port、远程 transport、verified view 和客户端 proof 消费由 `oasis7_game_client` 拥有；服务端受权投影、结果发布和私有目标存储由 `oasis7_world_service` 拥有，World 权威状态与恢复由 `oasis7_runtime` 拥有。Game Client 与 Harness 的 normal/build 依赖不包含主应用、Runtime、Simulator 或 Service。Game Client 的协议/cache 单测使用独立协议夹具，真实 World 集成测试位于 Service，不通过后端 dev 依赖重新拉入执行实现。

Provider loopback 消息由 `oasis7_agent_api` 统一声明：`DecisionRequest`、泛型 `DecisionResponse`、chat 请求/响应、连续上下文和语义 response digest 使用同一线协议。`oasis7` 只提供具体 Action/Query 类型别名和 Runtime 适配；`FeedbackEnvelope<E>` 中事件投影以及 action result 到 feedback 的转换仍由宿主负责。digest V2 继续排除 diagnostics/trace，旧 V1 保持显式拒绝分类，不改变重试身份或反馈权威校验。

`oasis7_provider_local_bridge` 直接消费 Agent API、Client API 与 Simulator 的动作/事件数据类型，不依赖核心宿主，默认 features 为空；不转发 Wasmtime、libp2p 或 Viewer 宿主 features。Provider tools 的 demo 实际创建 World/WorldKernel、执行 runtime gameplay bridge 并读取世界结果，因此保留宿主依赖和对应默认 features；不能将运行世界的 demo 与纯 HTTP bridge 的依赖要求混同。

独立读取的 `WorldReadProjectionV1` 保存原投影语义值作为规范签名及 commitment 的输入，并另行解析窄的 `WorldReadObservationV1`；不在客户端构造完整可执行 World。HTTP 只恢复既有公开 factory-build/material-transit action map 的数字 key，不转换数字形态的 Agent 或 governance 字符串 ID。这里保持规范 CBOR 签名与规范 JSON 投影承诺，不承诺任意普通 CBOR map 字段顺序。

`DeviceClient::capabilities` 经既有原始 `/view` 读取使用该 DTO，同时执行原任务投影的 owner、task fence、feedback lineage、world/scope 和信任 pin 校验。普通 DTO 不能构造 verified view 或回读凭据；收到、pending、committed 及未知结果后按原 operation identity 查询的边界保持不变。


```text
外部 Runtime + Skill            官方内置 Harness
     |                              |
CLI / 工具适配                     Rust 调用
     +---------------+--------------+
                     v
             共享 Game Client 库
       受权读 / Context / 报价 / 签名 / 原操作恢复
                     v
            同一游戏交互合同与 transport
                     v
        服务端接入 -> 统一应用准入 -> World/Runtime
         身份和限制     task/grant/fence     效果和回执
```

外部独立客户端也可直接实现公共协议；官方 SDK 是复用选项，不是授权前提。Skill 是说明资产，不是 daemon、安全边界或世界写权。CLI/工具包装只转换输入输出，不能重实现游戏授权/资源规则。

**依赖方向：** Harness/第一方执行器 → 客户端端口与轻量合同；SDK/CLI → 轻量合同、签名/验证和 transport；服务端 → 同一合同 + Runtime。复用现有 `oasis7_agent_api` 与 `oasis7_client_api` 分工，必要公共 wire 类型或纯 codec 向合同层移动，保留唯一声明和兼容再导出，禁止复制 Action/schema。内置工厂种类与十一种内置配方的规范定义继续以 `oasis7_agent_api::world_quote`（`factory_catalog` / `recipe_catalog`）为唯一权威源；易变的客户端 Native Task 工具元数据、参数校验与有界只读等待（`wait`）统一置于 `oasis7_game_client`（Cargo CI 拓扑 `L1`，native 目标 `oasis7_agent_harness` 已直接依赖并在 `not(wasm32)` 下保留兼容再导出，同时维持浏览器/`wasm32` 目标无原生运行时反向耦合），避免在 Cargo `L0` 的 `oasis7_agent_api` 放入高频迭代工具描述引发全仓重编，也不另建大型动态工具注册框架或第二份配方字符串表。

SDK 和 Harness 的受支持 feature/target 依赖闭包不得反向包含主 `oasis7`、World/kernel 或 Viewer 实现。单独构建 CLI/SDK 不应拉入模型 SDK 或模拟器。组合 binary 可组装两侧，但组合入口不能成为反向依赖漏洞；世界执行核心关闭 Agent 集成后仍能独立构建和推进。crate 名称按实际依赖拆分决定，不按图的层数机械建包。

| 职责 | 权威/实现归属 | 不可越界 |
| --- | --- | --- |
| 模型、prompt、规划、工具选择、私有记忆、模型预算 | Harness / 各外部 Runtime | 只能形成候选；不持有 World，不从服务器文件补信息 |
| 读、签名/服务验证、报价、发送前缓存、提交/查询、客户端恢复 | 共享 Game Client | 缓存不成为任务权威，不自行授予 grant 或修改旧请求 |
| 任务/目标权威版本、owner/executor、活动 turn/lease、Stop/撤权 | Runtime / 协作服务 | 控制授权与持久性；不是可整体外移的“思考状态” |
| 准入、资源、世界状态/作业、最终执行结果、回放 | World / Runtime | 不因执行方或传输变更产生第二套实现 |
| 展示、启动与进程诊断 | Viewer / launcher | 不以在线/模型结果代签效果或获得隐式 owner 权力 |

首轮复用现有远程 World Service 客户端。以后加入同进程 transport，只能省序列化/网络；仍经过同一认证上下文、能力、fence、提交与回执处理。不允许以 process-local 指针或 `trusted=true` 绕过普通 executor 的规则。

## 5. 关键运行流程

<a id="des-agc-003"></a>
### DES-AGC-003：主动决策与独立控制

控制循环独立于模型调用：读取有效任务/委托与执行方状态，处理目标变化、Stop、撤权、超时和预算；不能等待模型返回才停止新的出站工具。世界侧当前 fence 是最终防线，本地 cancel 只表示请求中断。

决策循环目标主路径为：**免写锁只读观察（读取当前 task/完整激活目标正文、同切点受权观察、能力与读取切点，不提交 `TaskProviderPrefix`、不占用活动写 turn） → 模型/策略多轮推理及按需只读查询 → 在实际报价或行动提交前尽可能晚地申请 16-tick 写 Context（Late Acquisition）并核对观察基线 → SDK 保存原请求并提交 → 验证原权威结果 → 在仍有许可时开始新轮**。模型会话 ID 与世界请求 ID 分开，不能混作幂等键或新权限。

完整目标、软约束和必需工具结果必须进入获授权模型上下文；不能为接旧 Harness 摘要而静默截断为旧长度。原始 `world-agent-state/v1` 不能强转成旧 ProviderObservation；缺少公开投影时先补主责接口或声明 unsupported，不读取 shadow World 的隐藏字段。不同 lane 的观察限界原样保留。

模型历史的唯一归属由 [DES-BYOK-005](self-supplied-model-connection.design.md#des-byok-005) 明确：调用者快照模式每轮完整输入；Provider 结构化会话模式在首次/新 Context 提供完整当前输入，同一 Context 后续只递交增量和原 supplier ID 工具结果，不叠加累计 transcript。

完整编码的输入预检在持久物理调用预留之前；typed `input_limit` 保留原件并明确阻塞，不自动新 slot、清历史或重置预算。该阻塞不取消已经受理的世界作业，Stop/fence 控制继续独立生效。

当前 native 写 Context 租期消费既有上限及 grant 到期限制，最多 16 ticks；客户端不续租、不改变世界时钟、不放宽 TTL/tick/deadline，也不自动用新 base 篡改或重签已生成的业务请求。仅解耦读取本身不足以消除长推理活锁：延迟申请写 Context（或报价/提交前置准备）时，必须对比模型决策所依据的观察切点/完整 fence 与当前最新状态；若观察期至写准备期之间目标版本、executor fence、授权定义/余量或影响该业务意图的关键前置已发生漂移，客户端返回结构化**重新规划结果（`replan_required`）**交由执行方基于最新观察重新决策，严禁 SDK 擅自替换目标对象或改写行动参数。契约与返回分类必须严格区分三类结果：**协议原件恢复（`pending_original` / `recovery_required`，必须先查清原件且禁止新副作用）**、**权威业务拒绝（`rejected`，服务端准入拒绝且保留拒绝证据）** 与 **观察漂移重新规划（`replan_required`，尚未产生业务写提交、因前置状态变化需模型重排）**。若写 Context 已开启但在推理中超过 `valid_until_tick`，按 §7 由共享客户端统一完成有界空过期收口后再重读重排；回归须验证连续多轮推理均跨过 `> 16 ticks` 时仍能持续取得权威世界进展。

World::step 不等待 HTTP 或模型。已提交的生产、转运和确定性 WASM 世界作业留在 World 执行，即使没有 Harness 也按规则推进；只有后续新的候选由执行方发起。若存在确定性内置测试/脚本消费者，明确其测试或系统角色，不把它冒充普通玩家的统一路径。

## 6. 接口与数据合同

<a id="des-agc-002"></a>
### DES-AGC-002：共享客户端合同与唯一行为

下表是客户端职责映射，**不是新 endpoint、RPC、wire schema 或已经实现的方法名**。实现优先复用既有 Game API/World Service 数据和签名 domain，不把服务端实现类型全部公开。

| 客户端职责 | 输入/约束 | 输出、错误与唯一主责 |
| --- | --- | --- |
| 发现/授权观察 | 世界/Agent/主体/实际版本与 scope | 免写锁受权任务目标正文、实际授权目录（统一涵盖 `world_quote` 首期内置与首产物后 `mining_power_progression` 采矿/发电目录，并显式标注各工厂/配方是否支持内置报价及解锁前置）、站点 `SiteFragmentEnvironment` 区块/派生 3D 坐标与矿脉信息（对未揭晓深层地质槽位严格复用 [M4 §6.12](../m4/industrial-resource-flow-contract.design.md#m4-deterministic-subsurface-discovery-and-beacon-echo) 防剧透掩码，仅暴露 `unrevealed_subsurface_layer: bool` 而物理剥离隐藏奖励种类/数量/阈值；跨主体观察仅投影公共微仓 `is_micro_depot == true` 挂单与调用方本人挂单，对跨主体公共微仓挂单脱敏剥离 `maker_material_ledger`，并持续剥离非本人 `custom_callsign`、非本人私有站点挂单及信标 taker 私有账本/回执）、个人地块感知的 `energy_loop` 自循环投影（多人边疆世界中按本人首产解锁并指向本人地块预置设施/站点 ID）、截断/新鲜度；区分工具支持、世界规则与当前对象授权，目录不代替最终 admission |
| 延迟写 Context 与生命周期 | 当前 owner/executor fence、稳定原 operation、预期观察基线 | 同切点、最多 16-tick 有效期、已验证服务关联；观察基线发生影响意图漂移时返回 `replan_required`；跨进程空过期及已终态 `Rejected` 旧 slot 由客户端按租期/fence 规则有界收口，存在未决写原件严格阻断 |
| 查询与报价 | 当前 Context、业务选择、预期 base | 建厂报价与排产报价统一支持 `builtin_or_progression` 全目录，并对缺对象委托授权等前置未满足情形对称返回带签名结构化 `Denied`（`TaskFactoryQuoteResponseV1` / `TaskRecipeQuoteResponseV1`，`no_action_submitted: true`，不暴露他人私有对象存在性）；对含未揭晓深层矿袋的站点报价固定在掩码视图求值，防止外部 CLI/SDK 零成本试探刷矿；报价不预留、不扣费、不保证稍后通过 |
| 提交行动/终结 | 稳定原请求及当前授权；同 Context/操作种类只保留原内容 | 受理/待决/权威终态的既有语义；单拍写提交的默认有界轮询窗口需适配公网 BFT 出块节奏（如 `45s`），未确认前仍保持原件身份并走 `lookup`/`recover`；`Rejected` 终态可在保持原 `WorldServiceErrorKind` 兼容前提下附带可选、固定粗粒度防 Oracle `rejection_code`（如缺委托、账本/站点无权、缺料/缺电、路线/空间不可用、容量/上限超限），同键异内容冲突，不生成替代操作 |
| 有界等待与查原结果 | `1..=16` ticks 等待参数或原请求身份、当前读取资格 | `wait` 复用签名只读读取并按请求 tick 数线性有界缩放单次超时（如 `clamp(30s, 120s)`，适配公网 BFT 出块节奏），受内部读取次数硬上限、递增退避与 Fence/Stop 控制中断双重约束，世界未推进时诚实返回起始/当前 `logical_tick` 与 `reached: false`；原结果查询断连或无权时保持未知，不返回旧缓存冒充当前授权 |

**共同业务工具语义同源与显式入口子集：** CLI、Broker 白名单与模型 `NativeTaskTool` 在 `oasis7_game_client` 共享共同业务能力（观察、行业、能力、建厂报价/建厂、排产报价/排产/紧急排产、移动、转运、站点信标 `site-beacon`、世界规则、有界等待、放弃）的稳定工具 ID、参数类型、校验规则与结果语义；其中 `SiteBeacon` 动作在原生电力委托通道按目标站点 `("SiteBeacon", site_id)` 精确授权，要求挂单/吃单账本严格归属调用主体且在电力委托下仅放行 `Electricity` 结算（`MainTokenOc` 严格 fail-closed 拒绝，禁止电力委托支取主链流动 OC）。不强求所有入口命令集合机械 1:1 等价——CLI 额外提供面向外部 Agent 自有角色的**零干预自主入场、自设目标、开局资格/滚动边疆地块查询与自有 Owner 显式自签委托入口**（仅消费受信 HTTPS 入口 URL 与本地专属 `0700` 状态目录，自动生成本地 `0600` 机器封装密钥及分离的 `Identity/Owner/Executor` 金库，在 `starter-status` / `starter-claim` 中透传规范 `starter_oc` / `ordinary_starter` 阻塞原因、当前已解锁边疆环 `unlocked_ring` / `total_rings` / `pioneer_lease_ticks`、已解锁环内多生态位地块矿脉、地块预注册五类设施清单 `parcel_facilities` 与 Ring-0 公共微仓 `is_micro_depot` 站点信息，以及活跃领取的 `lease_until_tick` 建厂截止 tick，并允许自有 `Owner` 为自身 `Executor` 按精确对象与额度上限签发标准委托及领取当前开放环拓荒地块；已因 `300`-tick 逾期未建首厂而被守恒回收的历史租约不会误判为已完成重放或阻塞该自有角色重新申领，且客户端引导明确要求在租期内先建成首厂 `claim.factory_id` 解除场地建设托管锁后再发起 `transfer` 或 `SiteBeacon`，不做隐藏授权的黑盒代玩宏），并保留 `describe`、`lookup`、`recover`、人类本机受控 `cold-entry`、`world-rule-key` 等诊断与管理入口；面向人类委托资源的 `broker-call` 与模型工具仍严格排除一切 `self-entry`、`self-grant`、`cold-entry` 及人类 owner 控制命令，按各自安全边界显式声明实际暴露子集。契约测试须同时核验共同能力零漂移、`capabilities` 声明与各入口实际可执行分支双向对应、显式差异清单及受托资源零提权负例。

SDK 统一严格编码、签名、世界/主体/服务绑定验证、有限响应解析、错误分类和有界 transport retry。模型失败重试属于 Harness；游戏操作与单 Agent 跨进程生命周期恢复属于 SDK；Broker 仅负责受限参数转发与工具请求预算扣减，CLI 仅负责参数解析与格式化输出；资源准入与业务重试条件属于 Runtime。不得在 CLI、Broker、Harness 与服务端分别建立重复的结果或恢复状态机。

权限、fence、能力、任务版本、基准状态和资源均由服务端在适用的提交与实际执行边界重验。内置、普通 CLI 与自行实现的网络客户端即便绕过 SDK，也不能绕过服务器校验。共享错误/行动 registry 有唯一来源；如果迁移 DTO，保留原 wire 和数字/签名编码，不能以“重构”修改历史验证语义。

`RuntimeAuthority` 继续消费宿主已完整验证的 lease、持久结果和 continuation 投影。客户端实现可从已验证服务响应构造只读视图，但关联 ID、lineage、模型自报成功或普通 DTO 本身不是证明。受信服务签名证明服务交付内容，不代替当前权威 profile 要求的共识/持久化最终性证据。

### Stage S1 正交响应与恢复证明

Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c（[SC-ENTRY-009](../../product/player-entry-distribution/prd.md#sc-entry-009)）；O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39（[REQ-DCS-001](../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-001)）。本节细化既有会话/恢复要求，生产提交与恢复仍遵循[World Runtime §4.2](../../world-runtime/design.md#des-runtime-wal-cow-recovery-v2)。

共享 control response 使用既有 World Service 签名像，绑定固定路由、实际发送的完整请求字节摘要（含原签名与 nonce）、完整 world/genesis tuple、由该 tuple 重算的 world16、独立配置的受信服务公钥及实际 Host 提交水位。客户端不从响应自报的世界或公钥建立信任；响应在有限字节解析后拒绝重复/未知字段，严格校验 Ed25519 公钥与签名，全部 u64 采用规范十进制字符串，保留浏览器中的完整精度。既有 DescribeWorld 合同继续唯一提供发现语义，不新增第二套描述或授权 policy。

authority、delegate、revoke、intent、resume 各有明确 typed 结果与路由。共享库的签名 producer 只接收服务端已经核验的实际 Host 结果；服务签名不能把内存候选变成持久提交，也不替代当前 authority profile 的最终性要求。网络适配器应验证实际请求原件，获得唯一 Host 的真实结果后再签发；库存在不证明 HTTP 或 World E 已接通。

authority 结果总是显式返回下一注册 epoch 和下一撤销 nonce：无 row 时为 0/1，现存 row 从真实存储状态推导，计数耗尽才为 null。它们不放在可缺失的 authority row 内，也不让客户端根据 absence 或 effective active 推断；证书过期造成的 active=false 不等于存储 row 已撤销。

resume 除连续提交水位外，最多返回 64 条有序且唯一的实际 cold-ledger 证明，每条绑定 actor、session epoch、client sequence、原 intent 字节摘要、原 receipt 摘要、outcome 与原提交 tick。只有严格验证后的 opaque resume 值才能用于 Outbox，应用前还须确认 payload 的完整 world/genesis tuple 与 pinned service key 精确等于本地账本分区；每个待提交原件还须逐项核对 world/actor/epoch/seq 与原字节摘要。低于水位但缺历史证明的项保持未知，继续查询冷原件/回执或按原件重投，不按裸水位删除，不只核最后一项，不重签替代操作。真实 Host 冷索引与原回执查询须提供这些材料，不能用 DedupSlot64 的 receipt_hash 推断 original_intent_digest。

原始响应字节上限 64 KiB、请求关联输入上限 8 KiB，校验先于构造 verified consumer 值。持久 Outbox、IndexedDB 完成事务后发送、真实 40/41/42 收敛及性能分别由客户端存储/SDK 与实际服务集成验证；该共享合同不代签它们。

### 正交Outbox的便携状态与Native持久边界

Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c（[SC-9](../../product/player-entry-distribution/prd.md#sc-entry-009)）, O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1（[REQ-ENTRY-LAUNCH-001](../../product/player-entry-distribution/local-launch-session-continuity-and-recovery.prd.md#req-entry-launch-001)）。Outbox按完整world/genesis、固定受信service key及master actor分区，先核opaque响应的整个分区，再核每条原件证明；裸watermark从不删除原件。跨epoch总64条、每原始L0 Intent最多4096B、完整AEAD密文严格小于1MiB；证书原件、服务水位与有界projection cursor一并保存，私有委托签名密钥仍归既有identity owner。新epoch序号基线只能来自verified resume，队列中原签名字节不重签、不重编码，过期/rekey不清除未知旧件，Outbox不本地裁决Intent expiry，同seq异原件报冲突。每epoch分别保存已签server committed与本地issued水位，更高tick但server committed倒退也拒绝；水位只授序号基线，不授原件删除。enqueue用于当前有效委托的新入队或同原件幂等确认；旧epoch重试从已持久pending读原字节，不要求用新enqueue重建或清理旧件。当前便携core只作同步状态变换与有界CBOR codec，普通pending不是持久完成凭据；decode只恢复已认证backend明文并核静态一致性，每epoch高于committed的原件须完整覆盖已分配区间，不因坏codec跳过未提交序号；注册证书可独立保存但不自授新epoch序号，历史epoch查询不丢失最新基线，已无pending的旧epoch元数据不无限积累。Native持久provider消费该core，Native复用OperationStore私有cap目录/密钥、同namespace OS锁及现成AEAD原子替换，锁覆盖read/validate/mutate/persist，真实sync成功后才返回opaque DurablePacket（仅证明本地持久，不授当前World权限）。create与open-existing明确区分；lock绑定标记或record缺失、坏AEAD/异分区均failclosed，不自动空表恢复；写入未知结果poison该实例，必须显式open-existing重验现场。Web/SDK后继沿同core，在IndexedDB tx.oncomplete后才交付网络packet，crypto与网络不在事务内await，原件/CBOR以字节保存，不经JS Number保存u64。Native库测试不代签Browser、真实Host no-op、closed-epoch终结或50ms整体Continue基准。

### Web Outbox的事务与密钥所有权

Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c, O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1。Web通过独立WASM桥直接消费同一OutboxState与严格control response验证，不在JS复制证书、epoch、序号或历史原件证明policy。所有u64向JS只输出规范十进制字符串，原Intent和证书始终保留字节。桥的内存状态和普通pending不授持久或服务准入资格。

IndexedDB provider按完整分区保存不可导出的AES-GCM密钥和有界密文；固定envelope的version、递增u64 revision与key身份绑定AAD及完整分区，全部header/nonce/tag计入core预留48B与严格小于1MiB上限。create-new只接受全新record，open-existing不重建丢失的key/record；未知字段、版本、坏tag或错分区拒绝并保现场。crypto在IDB事务外完成；readwrite事务内只同步比较读取时的完整密文及revision、校验和put，跨tab竞争只允许一个相同前缀提交，冲突不返回新packet也不重签。显式请求strict durability并仅在tx.oncomplete后返回私有品牌DurablePacket；readonly持久读也须等待事务完成并解密/校验后才返回原件。commit结果未知时实例停止使用，显式重开认证实际旧/新图像后恢复。浏览器strict hint与本地持久完成不代签掉电硬件承诺、服务器提交、闭epoch证明或50ms Continue；实际SDK/Host与40/41/42仍须完整组合验收。

## 7. 状态、一致性与恢复

<a id="des-agc-004"></a>
### DES-AGC-004：唯一世界事实与原操作恢复

| 状态/材料 | owner 与提交点 | 恢复/并发约束 |
| --- | --- | --- |
| 世界任务、目标激活、executor epoch、活动许可 | Runtime canonical receipt 与现有 checkpoint/journal | 不增加网关内存表作为第二权威；当前控制优先于旧本地缓存 |
| 原签名准备、prefix、action、outcome 及其关联 | SDK 本地加密恢复存储，按既有格式发送前持久化 | 同键同内容恢复、异内容冲突；损坏/缺失且无法确认原意图时 fail closed，不悄悄换 nonce |
| 私有会话、工作记忆、模型调用进度 | Harness / 外部 Runtime | 不能由本地完成推出世界完成；跨 Runtime 私有记忆迁移不在本次保证 |
| 已受理的世界作业与效果 | World / Runtime | 已提交效果不因 Stop/换执行器撤销；尚需执行准入的旧请求仍重验 fence |
| 心跳、日志、重试和用量 | 执行方诊断投影 | 有时效、可缺失；不是执行许可、活动 turn 锁或世界事实 |

原 action 结果未知时只查原结果或按合同重投完全相同请求，不重新报价、换 action 或捕获新身份来替代该副作用。明确拒绝不必然释放活动 Context；原 outcome 也可能拒绝，按既有终结/租期条件收口后才取新 Context。查询权限被撤销时保持未知，不擅自恢复旧授权。

过期空 Context 的恢复必须显式收口活动 turn，不能假设新建 Context 会由服务端隐式抹除旧 turn；但该确定性收口编排统一收归共享 `oasis7_game_client`（基于本地 `OperationStore` 按 `(world, agent)` 加系统文件锁维护的单未结 slot 索引与 `device_client_lifecycle` 既有原语），不再要求外部模型或 Skill 手工串行执行多步锁回收命令。该未结 slot 索引须满足两条不变量：
1. **发送前持锁登记与未决防覆盖**：新写 Context 在网络发送前先于 `(world, agent)` 文件锁内写入未结 slot 标记；索引缺失或损坏一律 fail-closed，且当 `recover_operation` 判定当前索引 slot 仍处于未决或未释放 turn 状态（`unknown`、`pending`、`received`、`history_unavailable` 或未释放活动 turn 的非规范拒绝）时，严禁被新 slot ID 覆盖而产生孤儿原件。
2. **已结终态核销与空过期有界退休分离**：客户端在申请新写 Context 前先对当前索引 slot 执行 `recover_operation` 核对原 `prefix`/`action`/`outcome`——若该 slot 已到达释放活动 turn 的已验证终态（`ActionCommitted`、`ContextTerminated`、§7 下文已验证释放 turn 的规范 `stale_base` `Rejected`，或当前已验签任务 fence 已越过该旧 Context），客户端先对账并上浮/确认该原件终态回执后核销未结索引，**不**对其误发 `RetireExpired`，避免进程崩溃丢失响应后永久死锁；仅当索引 slot 处于 `ContextReady`（原 `prefix` 已权威 `committed`）、本地与远端核实无任何已创建或未决 `action` 原件、当前已验签任务仍 Active 且完整 fence 与原 Context 一致、当前已验签 `logical_tick` 严格超过原 `valid_until_tick` 时，才复用 `terminate_context(..., ContextTermination::RetireExpired)` 以缓存公共 `prefix` 身份和当前已验签 Runtime base 首次持久化并提交固定 `context_expired` outcome（不解密过期私有正文，不续租或恢复过期业务授权，重试仅查询或重投完全相同原件，换 reason／base／nonce 均不能覆盖），并在确认 `ContextTerminated` 已 `committed` 后核销未结索引、继续捕获新写 Context。

凡存在任何未决 `action` 原件（`unknown`、`pending`、`received`、`history_unavailable`）、未释放 turn 的拒绝、终止被拒绝/状态未知、fence 变化或 Stop，客户端必须严格 fail-closed 并返回明确原件恢复或停止结果，绝不生成竞争写。CLI、Broker 与 Harness 均消费该单一客户端编排，不得各自复制恢复策略；Runtime 仍最终校验过期、fence 和终止准入。

只读恢复保留原身份与权限边界：原结果轮询只查询缓存请求；准备阶段只可重投已持久化的同一签名。传输失败、HTTP 503 和已分类的有界 cooldown 可在调用窗口内恢复，普通 403/409、签名或主体验证失败不自动重试；执行网关必须将入口 HTTP `429`（含 `Retry-After`）映射为类型化 `Cooldown`、将 `400/403/409` 映射为类型化 `Rejected`，禁止压平为 `Transport` 触发高频重试风暴。`IdentityClient` 可在单实例内存中缓存已验证的 `(login_operation, account_id, cookie, csrf_token)` 以避免每次调用重复往返 `/session` 与 `/capabilities`，仅在缓存未命中或收到 `401/403` 时至多执行一次完整重验与刷新，刷新失败仍 fail-closed，且不放宽路径白名单或 `account_id` 绑定校验。

持续出块下的 **Task-Fenced Lease 并发语义**：已通过 `GameTaskFenceV1` 与 `TaskContextIdentityV1` 规范准入的 task-fenced Cognition 提交与 factory/recipe 报价不再要求捕获时刻与提交/报价时刻的 `base_tick` 零漂移精确相等。只要 `(world_id, branch_id, reorg_epoch, runtime_manifest_hash)` 未变化、且 `captured.base_tick <= current.base_tick <= context.valid_until_tick`（且 `finality_epoch` 未倒退），Runtime 须以当前世界头（`base_tick = current.base_tick`，`valid_until_tick = context.valid_until_tick`）接纳该 task-fenced 决策提交，报价端点亦在当前活动租期内基于当前世界头生成规范报价而非仅因 tick 推进触发 `task_quote_base_drift`。非 task-fenced 的历史 cognition 路径保持原有精确 `captured_base_binding == base_binding` 语义不变；任何 `world_id`/`branch_id`/`reorg_epoch`/`runtime_manifest_hash` 漂移、`captured.base_tick > current.base_tick` 或超出 `valid_until_tick` 租期均保持 fail-closed。context read 仅在服务端重验当前权限、fence 与 TTL 后确认交付切点变化时返回 `task_context_read_delivery_drift`；factory/recipe quote 仍保留 `task_quote_base_drift` / `task_quote_delivery_drift` 应对分叉/reorg 或租期失效竞态。SDK 对这些固定路由/状态/代码的有限重读不续期、不换 Context/nonce、不改变业务选择；已有 action/outcome 时优先恢复原件，不再次报价。此机制不替代业务准入校验，权威 `stale_base` 拒绝仍按原结果处理，观察基线漂移按 `replan_required` 交由执行方策略重新规划。

切换先经现有 task executor 控制使旧 epoch 失效，并围栏旧入口；当前授权下最多一个活动 turn。两个 Harness 的进程锁、不同 session ID 或启动顺序不能取代世界侧互斥。目标变化后旧计算可被丢弃，但新世界效果只接收当前许可；已提交原结果按原关联保留。原结果查询与新行动资格分别校验。

反馈按世界/Agent/task/fence/请求关联隔离，重复与乱序不重复应用记忆投影或世界效果；客户端恢复不是一套第二世界回放引擎。缓存格式、密钥文件与历史目标的兼容必须沿用既有保护；抽 `PrivateGoalStore` 的纯本地能力不能让客户端读取服务器私有存储。

canonical 远端 cognition 的 `stale_base` 恢复反馈只在现有签名、任务与当前执行资格校验通过，且 Runtime 返回结构化的对应拒绝后发布。执行桥丢弃失败的业务 candidate，从原世界仅保留既有拒绝终结和幂等记录、生成与该原件精确关联的 rejected feedback，并与空 receipt 的 canonical 拒绝结果同块提交；不能提交失败 candidate 的业务变更，也不为任意鉴权、fence 或有效期错误生成可恢复反馈。SDK 同时校验原件终态和当前授权投影中的反馈，缺失或不匹配时继续停止。只有确认拒绝的执行方策略才可另开 slot、读取新 Context 并重新决策，原签名不替换，既有预算不重置。

<a id="original-operation-lifecycle-port"></a>
### 原操作 lifecycle port（实际入口验收边界分别保留）

本节细化 DES-AGC-002 / DES-AGC-004，承接 [REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) 与 [REQ-AGENT-PARITY-002](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-002)。Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5。

原生适配由 `device_client::Client::recover_operation` 提供只读事实，`terminate_context` 接受显式 abort、预算终结或过期退休（`ContextTermination::RetireExpired`）意图及调用者 fence（受控 Broker `ExecutorDeviceConfig` 必须传入不可变的算子固定 `config.fence` 而非回显远端 `current.task_fence()`，原生 `DeviceConfig` 则绑定与已验签视图核对一致的原缓存 `context.fence`）；无状态 CLI / Broker 的跨进程单 Agent 未结 slot 有界自动过期收口直接复用这两个接口（不把查询变成隐式写副作用，显式 `recover --context` 仍保持纯只读），Harness SDK 继续保留全 run slots 扫描屏障、持久模型预算与 Stop 决策。原件加载复用 `OperationStore` 的既有签名、correlation 和 lane 校验，不另造第二套权限缓存或推断业务效果。原生旧缓存没有 durable dispatch 元数据，读取阶段保持 `unknown`。

`operation_lifecycle` 与浏览器的窄纯 adapter 消费共同状态/动作向量。browser participant/owner 在现有 schema-1 记录中增加可选 delivery phase，缺失仍是未知；可靠未发原件只能经显式 `continueOriginal` 入口继续。phase 在实际 POST 前的 `beforeSend` 中按相同原件 CAS 持久化；失败、Stop 或 scope 变化不发送。首次准备时的 owner/task scope 在该边界复查。private goal preparation 的既有同 proof 重放保持独立政策，不扩展为 action 重投。

浏览器保存经验证的 terminal signed reply，并在当前锁内按相同原件重新验签择取，迟到 pending/unknown 不覆盖已验证终态。新 owner 记录不再额外复制同一 terminal payload 为第二份 receipt，旧 receipt 字段仍可读，记录大小上限不变。存储/锁与 proof 校验仍是 adapter 职责，普通状态或本地 phase 不能构造凭据。

当前原生 Device Client 生产路径经 `WorldServiceTaskClient` 验证 ordinary signed service response；独立的 generic `RemoteWorldServiceClient` 在配置 formal trust 时继续经既有 `lookup_formal` 验证 proof/pages。前者的迁移及 fixture 不证明后者已接入新的 device-cache port，也不宣称 ordinary 结果具有独立共识证明。真实 Runtime/GUI、自主游玩及各入口覆盖仍按实际测试记录分别验收。

共享 Game Client 拥有**单个逻辑操作**的原件查找、冲突检查、wire 解码、验证后观察和允许的下一动作；native Harness、CLI 与 browser participant/owner 消费相同语义。共享的是窄状态/观察/动作合同，不是统一 session、世界业务规则或万能 retry。存储/锁、transport、凭据刷新和 proof 验证保持 adapter 边界；不同语言可使用独立 adapter 与共同 conformance vectors，无需强制共享一份运行实现。

| 合同维度 | 必须表达的内容 | 不得推出的结论 |
| --- | --- | --- |
| 原件身份 | 逻辑操作 ID（如 run/slot）、每个原件的类别/缓存键、从其原签名 payload 派生的 wire correlation/digest 分别保留；原 wire bytes、签名域、nonce、world/account/agent/task/fence/scope 不变 | Prefix、Action、Outcome 不能合造一个 wire 身份；新凭据或重连不能换原件身份 |
| 本地 delivery phase | 已持久准备且可靠确认尚未 dispatch；dispatch 可能已开始；历史阶段未知。先持久原件，进入 transport 前记录 dispatch 可能开始；记录失败则不发送。跨崩溃/多标签无法证明未发时采用未知阶段 | `Unknown`、超时、transport unavailable、查无已知结果都不等于“未发送”；持久化成功不等于已受理 |
| verified domain disposition | 按现有协议保留 received、pending、unknown、history unavailable、committed、rejected、expired 等差别及原原因；不支持的观察保持未知/不可用 | 普通 DTO、HTTP 成功或本地 phase 不是世界证明；history unavailable 不是业务拒绝或 NotFound |
| 操作级允许动作 | 查询原件、在现有操作政策下显式继续原件、保留并阻塞、或读取已验证终态；同时给出限制原因 | UI 不从错误文案推断写权，终态不自动授权下一轮；迟到的较旧观察不得降级已验证终态 |

上述名称为语义词汇，不声明新增 wire enum 或 endpoint。现有普通响应关联验证、formal proof/page 验证在返回观察前完成；错误 proof 不进入已验证 disposition，也不覆盖已有可信结果。业务事实与 transport 诊断可以同时存在，不把诊断压成业务拒绝。

| 调用意图 | 允许的行为 | 保持的限制 |
| --- | --- | --- |
| `query-only recovery` | 在当前读取权限内查已有原件；允许协议必需的鉴权/证明读取签名 | 不签造新业务/Context/Action/Outcome 原件、不新建 Context、不重投行动；未知 action 优先保留 |
| `continue-authorized-entry` | 调用者显式继续；仅在该操作现有协议允许、当前权限/scope/fence 有效时，首次发送可靠确认未发的原件，或 exact replay 该操作允许重投的原件 | participant/owner 的合法 replay、private prepare 的同 proof 重放分别按原协议；不能把它们推广到 action query-only 恢复。缺 phase 不证明未发，也不自动授予 replay |
| 显式 Context termination / retirement | 独立写调用，按既有前置、期限、冲突与当前 fence 检查，持久化后发送原 outcome，按其 canonical 结果收口 | 不是查询的副作用；Unknown/Pending 不代替 committed，不以 retirement 续租、换 nonce 或绕过 Stop |

Stop 后该恢复 port 只保留当前权限允许的原件查询，不开始发送、重放或终止写；撤权后连查询也可能不可用。历史 fence 可用于结果关联，不恢复当前执行资格。服务端仍在提交/执行边界重验，客户端 `allowed next action` 只是当前观察下的建议，不是写授权。

native port 返回 ContextReady、ActionCommitted、ContextTerminated 等可区分结果，并保留 Pending/Unknown/Rejected/Expired 与具体终止原因；沿用 Unknown→PendingOriginal 的调用者停止/报告语义；无业务效果的预算终止、abort、expiry retirement 不计为行动成功，也不合并其继续行为。

Harness 继续拥有全 run slots 扫描屏障、immutable initial-run binding、预算、停止原因与继续/停止决策：后续 slot 未知必须阻止前面 slot 的过期终止；当前 fence 必须同时符合 initial-run 与 Context；终止 committed 后仍重检 Stop/取消。客户端只处理有界操作意图，不接管整个 run 策略。预算存储的合法使用无需随恢复封装一并迁移。

兼容迁移分为 native 包装与 browser participant/owner 两个可独立验证的切片，均消费同一 phase/disposition/next-action 合同；保留必要包装，不改加密格式、原始签名字节、存储身份、TTL、预算和 endpoint。旧记录缺 phase 一律保守未知；损坏/冲突/缺失不能静默换 nonce、补原件或声称无副作用。原 action 的 query-only、原 outcome 的收口、entry 的合法 exact replay 分别验证，不由统一方法扩张写权限。

验证方法：真实客户端 adapter 使用共同语义向量覆盖持久前失败、持久后发前取消、发送后丢响应、原件存在/冲突/损坏/缺失、全部 disposition、无效 proof、迟到观察、多标签锁、崩溃重载、Stop 及 account/world/agent/task/fence 变化。query-only 可有读签名但业务 submit 为零；entry/private prepare 仅在各自允许条件下发送同一原件；native 保留全 slot 屏障、当前/initial-run/Context fence、预算终止及 committed 后控制重检。对账逻辑 ID、各原件 wire correlation/digest、原因和业务效果，不以 mock trait 通过代签真实 adapter 或真实模型 parity。

### 报价失败分类与继续决策

Trace refs: O7-REQ-aad7b341-83b1-4402-8ebc-8540db36ccfb；O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7；O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01。

本节细化 DES-AGC-002 / DES-AGC-003 / DES-AGC-004，承接 [REQ-EXT-003](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-003)、[REQ-EXT-005](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-005) 与既有 REQ-AGENT-PARITY-003；沿用其 Trace refs，不新增产品要求或放宽世界权限。

能力发现必须提供当前受权的原生 action/object 授权、有效期及余量，不能只给工具名或工厂种类。建厂的 `factory_id` 是待建设对象身份，必须精确匹配当前 `BuildFactory` grant 的 `object_id`；它不是可任意命名的参数。模型初始上下文中的该目录必须与当前 Context 的公开读取 commit/fence 对齐，超限显式报告截断，不能从服务端存储或其它主体补全；准入仍由 Runtime 每次重验。

| 分类 | 证据与界限 | SDK / Harness 行为 |
| --- | --- | --- |
| 已确认无写入的报价选择拒绝 | 当前合法 executor 已完成 task/fence/Context/TTL 校验；服务仅根据其可见对象授权返回有限原因，并在交付前复验 pin 与权限；拒绝绑定原请求、业务选择、Context、base 和服务签名 | 作为只读工具结果交给模型，不计成功效果、不产生 action/outcome。停止执行同一模型 batch 中其余旧计划工具，按原 supplier call ID 补 `not_executed` 结果；在原预算和有效 Context 内发起新模型决策，可读取能力、改选合法对象或明确放弃 |
| 规范报价内的业务拒绝 | 原签名报价已有合法授权关联，但资源、site 或生产前置条件拒绝；不能把拒绝当已接受行动 | 同样交付实际拒绝原因并要求新决策；不得提交被拒绝报价，亦不替玩家补资源或授权 |
| 身份/主体、读取权限或 executor fence 失效 | 真正的认证失败、撤权、过期、签名/关联不可信，或无法确认原因的普通 HTTP 403 | 保持错误并停止该执行；不得根据状态码、错误字符串或模型自报降级成可纠正拒绝，不泄露其它对象存在性 |
| 只读切点竞态 | 仅既有 `task_quote_base_drift` / `task_quote_delivery_drift` 证据 | 继续按本节前述有界同身份重读；不改变业务选择、不延租、不重新签写请求 |
| 已有写原件、提交未知或 pending | 已缓存 action/outcome 或权威结果尚不确定 | 原件查询优先；不再报价、不替换写、不把未知宣称为无副作用；仍使用原操作恢复合同 |

只读拒绝不是 Runtime action disposition、canonical receipt 或 Context 终结，不凭它开新 slot。Context 失效或任务变化后按已有终结/到期与新准入路径处理。模型改变选择是一次新的有预算决策，不是 SDK 自动重试原403；重复拒绝同样消耗原物理调用预算，预算耗尽走已有原 Context 收口，重连/重启不清零。

首个实现切片仅把**已授权视角内、没有匹配建厂对象授权的选择**转成有限结构化拒绝；未知内部错误保持 fail closed。工厂报价成功分支保持既有 V1 JSON，不制造不存在的授权或成本；新拒绝结果由共享协议严格区分、验签及验证关联，旧消费者无法识别时仍失败关闭。配方及其它报价仅在其已验证合同实际提供同等安全证据时适用，不能把本条当成所有403均可续玩的承诺。

负例与结果验收覆盖：授权对象成功、未授权选择安全拒绝、同 batch 后续动作未执行、模型接收完整拒绝后纠正、普通403/错误签名/错Context/撤权仍停止、已有未知原件不报价、重复拒绝预算不重置、全部报价不改世界。脚本/合同通过不代签真实模型首产物或 Stop/恢复；真实模型仍需独立授权与预算。

## 8. 部署、安全与运行约束

<a id="des-agc-005"></a>
### DES-AGC-005：独立执行、身份与费用隔离

同仓库模块边界优先于进程/仓库拆分。第一方执行器可由现有 launcher 组织启动；模型并发 worker 不逐 tick 启 CLI，不靠创建大量微服务实现逻辑解耦。后续独立进程由实际隔离/容量收益决定，不改变公共合同。

界面明确实际执行方、运行位置、启动/阻塞/停止、模型预算来源与当前合法 Agent。关闭 Viewer 不应销毁已独立运行的执行器；执行器退出不能伪报持续思考。没有独立托管能力就不声称云端仍在执行。进程/心跳与权威任务状态分别读取，不能用健康接口代签目标完成。

游戏 owner/设备签名、executor delegation、模型 API key、operator 权限相互独立。官方客户端默认使用普通受限 executor 凭据，不取得 owner、世界目录或管理员权限；角色差异必须通过明确授权表达。不会因换模型自动创建/认领另一个游戏 Agent。

私有目标/观察只交给已授权模型上下文，不写入公开 reason、日志或模型思考转录。凭据与客户端缓存使用原安全机制，不随 issue、PR、截图或日志发布；Skill 只是说明，不能声称其限制已提供 OS 级隔离。HTTP/TLS、loopback、多用户主机和重定向限制沿用原 World Service 合同，不通过同进程适配降低安全要求。

预算分层：模型调用预算在执行方，世界动作/资源预算在 Runtime；一项获准不意味着另一项获准。连接失败、超时或用量未知保持真实状态，不静默调用付费替代模型、切换 Runtime 或以默认 Wait 伪装有效决策。耗尽时停止新调用并执行合法的原轮次收口，未知费用不记零。

## 9. 质量与容量

新增 transport 和执行循环的收益须测量，不预先宣称降低构建时间或延迟。质量目标消费现有适用 profile；无现成性能阈值时，由实现 PR 固定原基线/候选/资源并报告测量与 owner 判断，不捏造默认数字。

| 场景 | 环境、规模与资源 | 预期响应 | 指标/阈值来源 | 验证入口 | 当前范围 |
| --- | --- | --- | --- | --- | --- |
| 模型阻塞/并发执行 | 同硬件、世界规模、tick、并发 Agent 和预算，固定基线与候选 | 世界不等待模型；队列、重试和轮询有界 | 既有 profile 限制；tick 延迟/积压、CPU/内存与队列深度 | AGC-06、AGC-10 | 未验证 |
| 普通操作/原结果恢复 | 相同合法/非法意图与故障时点，分别 SDK/CLI | 准入/后果一致，故障不重复效果 | 世界语义与至多一次效果是硬约束；P50/P95 分离模型/客户端/服务耗时 | AGC-02..05、AGC-10 | 未验证 |
| 客户端构建和平台 | 实际声明 target/features，含默认与隔离构建 | 不反向依赖主应用、无隐藏模型依赖 | DES-AGC-001；实际依赖闭包而非包名 | AGC-01、AGC-09 | 未验证 |

优先沿用已有读变化或受支持通知；只有轮询时使用明确有界退避和生命周期关闭。通知只是唤醒提示，错过通知仍按原权威状态恢复；不新增消息基础设施作为首轮依赖。批量/增量观察和同进程优化不得泄露更宽 scope，未经测量不改变传输默认值。

## 10. 兼容、迁移与回滚

<a id="des-agc-006"></a>
### DES-AGC-006：按能力收口与旧路径退役

迁移顺序：盘点消费者与能力 → 抽 SDK/合同依赖且 CLI 行为不变 → 内置首个完整闭环走普通客户端 → 逐项迁移保留能力 → 关闭已迁移入口的旧 runner/callback → 删除无独立消费者的接线。首个闭环不是全量迁移的验收替代。

| 迁移对象 | 保留或迁出规则 | 关闭条件 |
| --- | --- | --- |
| 模型/prompt/私有记忆/策略接线 | 迁到客户端执行方，复用现有 Harness | 不接 World/simulator 私有输入，同候选输入完整性及行为回归 |
| 原 CLI 与 RemoteWorldServiceClient | 变薄并共用 SDK；wire/签名/原操作保持 | 单独构建与普通客户端协议、缓存恢复回归 |
| 查询/模块动作/等待/聊天/目标/continuation | 逐项映射公共能力；未覆盖明确受限或保留旧 profile | 有授权投影与主责测试；不以少数 native 动作代表全能力 |
| Runtime lease/任务/回执/世界作业 | 留在权威端，不按 Harness 文件名搬走 | 迁移前后执行、权限与历史恢复相同 |
| 旧 Provider/runner 与 WASM/测试消费者 | 按实际独立消费者保留窄兼容 | 未迁移消费者有去向，已迁移 Agent 无双写，历史读取仍可用 |

#4879 延续 #4853 的合同收口：`oasis7_agent_api::legacy_economy` 唯一定义 immutable quote/request 及其 digest，`legacy_scheduler` 定义 wake 条件、proposal/resume/status/disposition/context 及纯编码/校验；`oasis7_client_api::legacy_world_service` 发布完整具体消息与 correlation/result 关联校验，Chat 继续复用 proto。完整 lease、余额和结算、durable wake/continuation 状态机、admission、receipt/outbox 与历史恢复仍由 Runtime 拥有，共享值不赋予世界写权限。

完整 Provider 契约由 `oasis7_game_client::world_service_client::ProviderProjection` 显式选择。仓内仅独立 SDK 的 `oasis7_game_client::read_projection::WorldReadProjectionV1` 和宿主 `oasis7_world_projection::WorldServiceProjection` 选择该契约。前者保留原始签名与承诺输入，不依赖 Runtime、World Service 或 Simulator。后者保留宿主原有完整投影解码。仅实现 `FormalReadProjection` 不会启用 Provider。Viewer 的 ReserveLease、ProviderPrefix、唤醒与终态恢复仍使用原签名、操作身份、委托代际和本地持久化的原件。核对原件后还须验证当前读者、能力、任务围栏和租约。原生任务客户端继续拒绝未支持的完整调度变体。

#8603 的 Rust 导入迁移如下，签名和网络格式不变。

- 原 `RemoteWorldServiceClient<LegacyClientProfile>` 改用 `RemoteWorldServiceClient<WorldReadProjectionV1>`。外部调用示例和原始调度样本见 [独立调用测试](../../../crates/oasis7_game_client/tests/legacy_profile.rs)。`legacy_profile` 仅保留为原调度合同样本的 CI 测试名。
- 使用宿主别名 `oasis7_world_service::client::RemoteWorldServiceClient` 的调用点不变。显式指定 `ServiceClientProfile` 的 `WorldServicePort`、正式结果与分页校验改用 `WorldServiceProjection`。
- 原 `LegacyClientProfile<P>` 的自定义投影由类型所属 crate 为 `P` 实现 `ProviderProjection`，直接以 `P` 作为 profile 参数。自有协议继续单独实现 `ClientWorldProfile`，不同时选择 Provider。保留结果必须核对原请求身份与回执，不支持回放时返回错误。
- 对于 JSON 输入，调用方先将结果解码为 `oasis7_client_api::legacy_world_service::CanonicalIntentResultV1`，再调用同模块的 `validate_canonical_result_fields` 校验原请求身份与回执。已有 `&serde_json::Value` 时可直接用 `serde::Deserialize::deserialize(value)` 借用解码，解码失败即拒绝。正式结果与保留结果解码统一从 `oasis7_game_client::formal_business` 获取，解码后仍须验证包含证明与读取受众。

每项能力映射至少说明原调用点、公开合同、目标路径、观察/权限范围、验证与保留/退役理由；可变台账放在实现 Issue/PR，长期文档只保留支持边界。纯 DTO 共享、仅跑 mock、仅移文件或仅通过首样例都不满足全量收口。

没有与全部保留能力对应的证据，不把新路径设为全量默认。新旧 profile 可以显式共存，但同一 Agent 不允许两个写入者；不能在运行失败后偷偷转旧通道。外部标准 HTTP 首期目标及两个真实 Runtime 的独立验收继续有效，Rust SDK 的成功不把公共 API 降级成 CLI-only 产品。

尚未对外公开发布的外部 native task 客户端、Broker、服务端任务协议与 `skills/oasis7-play/` 无需维护历史草案跨版本双轨兼容矩阵或过渡适配开关，可在同版候选内直接收敛并移除无消费者的旧草案分支（仍有独立消费者的 `oasis7_provider_local_bridge` 按上表窄兼容边界处置）；进入正式发布后，客户端格式/类型迁移优先保持 wire 不变，如必须改变 schema 或历史变体，先明确读/写版本和部署兼容，再同步所有消费者。保留旧历史解码不等于允许旧身份发新请求。回滚只回到能读当前历史且符合当前授权的已知构建；不能撤销已提交成果、复活旧 epoch 或重发未知行动。不满足兼容时停用执行器并前向修复，不恢复特权路径。

## 11. 验证设计与可追溯性

AGC 是本设计的**计划场景 ID**，并非已有测试名称或通过报告。实现复用真实测试入口，补齐能检出反例的回归；具体候选、命令、非零执行数量、环境与原始结果放在 [#4726](https://github.com/nil-studio/oasis7/issues/4726)及实现 PR。规范检查不证明运行正确。

验证资料按职责引用：[总测试手册](../../../testing-manual.md)约束固定候选、环境与分层执行；[外部合同手册](../../testing/manual/external-agent-runtime-contract-validation.manual.md)拥有下表具名的 API、任务、围栏与恢复场景；[独立实玩手册](../../testing/manual/agent-runtime-self-playtest.manual.md)拥有真实试玩、预算与隔离方法。每行只链接一个主验证入口；同手册中的补充场景和跨手册方法仍按正文明确组合执行，不减少验证义务。

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | [DES-AGC-001](#des-agc-001) | 已声明能力内保持单向依赖和唯一世界权威，官方客户端没有内部特权捷径 | AGC-01：依[测试手册](../../../testing-manual.md)固定实际 manifest/target/features，分别构建 SDK/Harness/CLI，检查 cargo metadata 依赖闭包与唯一 wire 声明；补充架构回归，证明无主应用/World/Viewer或隐藏模型依赖。该回归是实现后的计划，不是现有通过记录 | 实际构建命令、非零执行数量、依赖输出与架构回归结果 | 不承诺模型策略、费用/延迟或所有平台已支持 |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | [DES-AGC-002](#des-agc-002) | 相同主体、授权、任务版本、世界切点与观察范围下复用编码、签名、准入和结果恢复合同 | AGC-02、05：按[api-wire](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-wire)与同手册 `api-safety` 场景的隔离和对账方法，固定初始世界/主体/fence/意图，分别经 SDK 与独立 CLI/网络入口；注入错签名/scope/越权/伪报价/私有日志。原生已实施切片与完整 HTTP 目标分别记录，不互相代签 | 规范化准入/拒绝、世界效果与回执对账、负例和脱敏结果 | 随机 ID 不要求字节相同；合同一致不证明真实模型 parity |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | [原操作 port](#original-operation-lifecycle-port) | 单操作恢复区分交付阶段、已验证结果与允许动作；保留原身份、query-only 和显式继续边界 | 待执行：扩展[原操作幂等场景](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-idempotency)，按原操作 port 验证计划对真实 native/browser adapter 使用共同语义向量，覆盖持久/发送窗口、未知/终态、损坏、Stop、权限/fence、多标签与崩溃；query-only 业务 submit 为零，entry replay 遵循各操作原协议 | 实施 PR 中的 phase/disposition/next-action、各原件 correlation/digest、submit 次数、全 slot 屏障及 committed 后控制重检结果 | 随机 ID 不要求字节相同；合同一致不证明真实模型 parity |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | [DES-AGC-003](#des-agc-003) | 有效完整目标和授权观察驱动主动决策；不以 shadow World、截断或过期 Context 补能力缺口 | AGC-02、04、05：扩展[能力目录场景](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-catalog)与同手册目标版本场景 `collab-goals`，比较同观察范围固定决策序列；核对完整目标/必需工具输入，并注入长推理、Context临界过期、quote后世界变化和隐藏状态访问；先恢复原结果，再合法重取 | 输入/授权范围对账、原请求及权威拒绝、合法后续轮次结果 | 不扩大 lane 观察范围，不放宽 TTL/tick/deadline |
| Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；[REQ-AGENT-PARITY-003](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-003) | [DES-AGC-006](#des-agc-006) | 关闭已迁移场景的旧通道后仍可完成目标与恢复，全部保留能力逐项收口 | AGC-07、08：复用[旧路径停用场景](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cutover)与同手册能力目录场景 `api-catalog`，在真节点 prepared-world完成移动/建厂/转运/排产；逐项覆盖查询/模块/等待/目标/聊天/记忆/continuation及两lane，不把未实现扩展当已运行 | FactoryBuilt/RecipeCompleted/到账等实际结果、能力映射及逐项回归 | 首样例不证明全量生产能力、冷进入或完整 starter chain |
| Trace refs: O7-REQ-d452396d-291d-41a5-a912-6d615b58c29e；[REQ-AGENT-PARITY-004](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-004) | [DES-AGC-003](#des-agc-003) | 控制循环独立处理停止、许可和预算变化，模型阻塞不阻塞世界且不静默替代 | AGC-06、10：按[执行方替换场景](../../testing/manual/external-agent-runtime-contract-validation.manual.md#collab-bind)的身份对账方法，补充卡模型、双执行器、断网和预算耗尽；在总测试手册规定的固定候选环境中对比同硬件/规模/tick/profile的P50/P95、CPU/内存/队列、tick延迟和积压 | 无替代、单活动执行者和世界独立推进的记录，性能原始样本 | 不承诺未测规模、云托管或固定性能收益 |
| Trace refs: O7-REQ-d452396d-291d-41a5-a912-6d615b58c29e；[REQ-AGENT-PARITY-004](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-004) | [DES-AGC-005](#des-agc-005) | 玩家可确认实际执行方、运行位置、费用/预算、委托与停止状态，不误报持续托管 | AGC-06、11：按[实玩手册](../../testing/manual/agent-runtime-self-playtest.manual.md)与外部合同手册的结果展示场景 `collab-report`，对获准组合检查选择/开始/关闭Viewer/回来/停worker/预算失败；核对进程、世界作业和费用未知分别表达，各玩家入口单独取证 | 平台/入口、实际执行方和预算绑定，状态与世界结果对账及玩家操作证据 | 不新增云托管、免费模型、默认执行方或其它入口支持 |
| Trace refs: O7-REQ-d452396d-291d-41a5-a912-6d615b58c29e；[REQ-AGENT-PARITY-004](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-004) | [DES-AGC-006](#des-agc-006) | 迁移和升级保留便捷启动、执行方状态与阻塞解释，不通过旧通道静默兜底 | AGC-09、11：依[切换验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cutover)与独立实玩方法，对声明平台的旧新客户端检查启动/恢复/停止、未知费用和缺组件状态；正常启动不要求玩家发现内部进程，失败不得自动切换模型或Runtime | 实际构建/平台/安装组合、正常与失败操作结果、无静默回退证据 | 不把单平台或局部安装成功升级为全部组合已支持 |
| Trace refs: O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5；[REQ-AGENT-PARITY-002](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-002) | [DES-AGC-004](#des-agc-004) | 新旧执行方切换保留原未知请求，隔离迟到结果且不重放 | AGC-03、04：扩展[原操作幂等场景](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-idempotency)与同手册执行方围栏场景 `collab-bind`，覆盖丢响应/重启/同键异内容/损坏缓存/反馈乱序、临界过期/换目标/Stop/撤权/替换/迟到结果；同键原内容恢复，未知不换请求 | 原签名/关联、canonical结果、单活动turn与至多一次效果证据 | 不授予无权读取或自动撤回已提交作业的能力 |
| Trace refs: O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5；[REQ-AGENT-PARITY-002](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-002) | [原操作 port](#original-operation-lifecycle-port) | 单操作恢复区分交付阶段、已验证结果与允许动作；保留原身份、query-only 和显式继续边界 | 待执行：扩展[原操作幂等场景](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-idempotency)，按原操作 port 验证计划对真实 native/browser adapter 使用共同语义向量，覆盖持久/发送窗口、未知/终态、损坏、Stop、权限/fence、多标签与崩溃；query-only 业务 submit 为零，entry replay 遵循各操作原协议 | 实施 PR 中的 phase/disposition/next-action、各原件 correlation/digest、submit 次数、全 slot 屏障及 committed 后控制重检结果 | 不授予无权读取或自动撤回已提交作业的能力 |
| Trace refs: O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5；[REQ-AGENT-PARITY-002](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-002) | [DES-AGC-006](#des-agc-006) | 迁移和回滚保留旧缓存/历史读取，不复活旧执行资格或丢弃未知结果 | AGC-09：按[切换验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cutover)与同手册持久恢复场景 `collab-recovery`，运行实际旧新客户端/声明平台；验证旧缓存、snapshot/journal/receipt读取，围栏后恢复与不兼容拒绝；只允许能读当前历史且权限兼容的回滚 | 固定版本兼容矩阵、原历史/结果和拒绝不兼容降级的证据 | 保留历史读不代表旧执行权限或所有 binary 可降级 |
| Trace refs: O7-REQ-21f1c7b1-8be0-438e-8f92-d4d1b34be0e6；[REQ-AGENT-PARITY-001](../../product/agents-world-simulation/provider-agent-experience-continuity.prd.md#req-agent-parity-001) | [DES-AGC-006](#des-agc-006) | 分能力、平台和执行方独立取证，局部共享不冒充全量支持或 parity | AGC-08、11：按[实玩手册](../../testing/manual/agent-runtime-self-playtest.manual.md)与外部合同手册的分 Runtime 首局场景 `api-first-session`，获授权独立试玩者仅用实际Skill/普通凭据；分别记录真实内置模型、各外部Runtime及玩家入口。缺前置明确未验证，不用固定决策替代模型支持 | source/build/Skill/runtime/profile/权限/预算/环境绑定及目标、Stop/重启/回访材料 | 不代签未运行Runtime、冷进入、完整首局、公开发行或部署 |
| Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；[AC-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-018) | [DES-AGC-002](#des-agc-002) | 自有主体零干预冷入场/自设目标更新与人类受托 `broker-call` 执行隔离、原件幂等恢复 | 按[api-cold-entry](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cold-entry)与同手册 `api-auth` 场景，验证仅输入公开 HTTPS 入口 URL 与 `0700` 目录时的零人工干预注册/入场/自设目标/恢复，以及受托 `broker-call` 拒绝一切入场与人类 owner 控制命令的负例 | 每阶段原 operation/receipt、TOFU pin 校验与受托零提权测试结果 | 不代签公网正式开放或两真实 Runtime live 验收 |

验证顺序为静态依赖→确定性/故障注入→真节点普通客户端→获授权真实模型/玩家表面；模型费用和外部环境必须实际获准。缺前置记录未验证/阻塞，不用 mock、空测试选择或普通 CI 替代实玩。独立安全/恢复/兼容审查按现有流程组织，不新增审批协议或门禁身份。

## 12. 决策、长期风险与未决问题

| 决策 | 被排除的方案与理由 | 风险、owner 与复核触发 |
| --- | --- | --- |
| 第一方客户端 + 共享 SDK，复用现有 Harness | 仅搬文件仍保留 World 耦合；新建另一套 Harness/协议增加状态和恢复分叉 | agent/runtime owner 在能力映射或依赖抽取无法保持唯一合同、普通权限时复核 |
| 统一游戏语义，不强制外部 Harness/SDK | 强制嵌套官方 turn loop 损害外部 Runtime 自主会话；统一 DTO 本身不能保证统一准入 | agent owner 以独立普通客户端反例验证接口，不以官方包装自证可用 |
| 首轮远程 transport，逻辑拆分优先 | 立即微服务化增加运维；先做两套 local/remote 快路径放大校验差异 | 性能 owner 在实际测量表明 transport 为瓶颈时评估同进程/批处理，仍受同一校验 |
| 不迁出世界许可和确定性世界作业 | 全部“agent/cognition”文件外移会丢权威、恢复或世界自治 | runtime owner 复核 lease、memory receipt、continuation、历史解码归属 |

尚需实测的是具体 crate 切口、保留能力覆盖、受支持平台安装体验、长推理与有界 Context 的活性，以及 transport 的真实成本。实现 PR 必须给出对应结果和范围；它们不是放宽权限、改默认值或自动发布的授权。当前部署暂停/公开支持限制仍由原发行与部署 authority 持有，本文不解除。


### 权威状态与服务投影数据边界

具体权威状态、事件和恢复快照由 `oasis7_world_state` 唯一声明；该库不依赖执行器。服务读取 DTO 与具体 codec/验证适配由 `oasis7_world_projection` 拥有，复用 Game Client 的既有证明验证核心，不复制 finality、scope 或 replay 策略。Game Client 的独立读模型不反向依赖这两个库。Service 保留当前 World 认证、权限裁剪、DTO 构造和业务结果发布；投影 DTO 本身既不授予读取权，也不能用于恢复世界。具体职责见 [Runtime 设计](../../world-runtime/design.md#状态与服务投影的编译边界)。

### Provider 契约的依赖方向

Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；承接 [DES-AGC-001](#des-agc-001) 的单向依赖边界；类型身份与序列化由 API 合同测试及 Harness 兼容导出测试验证。

`oasis7_agent_api` 唯一声明 ModelProvider trait、请求/响应/错误、history/trace/tool-call 值类型及默认模型常量。Harness 原公开路径 re-export 同一声明，保持类型身份、Serde 和默认方法语义；`oasis7_model_provider` 直接依赖 API，不通过正常或 build 依赖引入 Harness、NativeTask、SDK 或 Game Client。NativeTask 执行、HTTP 适配、配置和执行授权仍属于原实现层；API 不反向依赖实现。

当前持久provider沿既有OperationStore的Unix能力提供；其他Native平台不得伪造本地持久成功，Web仍由IndexedDB实际事务消费者承担。Native实现将partition编码为AEAD AAD，并以namespace key派生独立记录名及32B锁绑定标记；完整OS锁跨读、静态验证、状态更新与加密替换，临时文件sync→rename→目录sync之后才交付opaque DurablePacket。锁文件标记或密文任一缺失均不自愈；create初始化中断留下的现场必须显式恢复。未知写入结果停止该实例交付packet，重新open-existing只读取并验证实际现场，不重签或重建原件。并发调用者在同一锁中重新分配序号，SDK须在锁外准备签名字节，再以预期next sequence入队，冲突不得发送。持久packet仅证明本地原件已保存，不证明服务端仍授权；40/41/42文件恢复测试仅证保留与逐proof裁剪，不代签服务端过期no-op执行。
