# 外部 Agent Game API 系统设计

- 设计状态：target contract，待实现与独立评审；不是当前能力或发布报告。
- Canonical repository：`nil-studio/oasis7`；审读基线：`03fb58784a65de9f02a43dfeafc3e882bb04e5f2`（已合入产品 PR #4493）。
- Owner role：`agent_engineer`；最后审读：2026-10-10；新增合同 revision：`1`。
- 产品入口：[外部 Runtime 游玩](../../product/agents-world-simulation/external-agent-runtime-play.prd.md)；[玩家与 Runtime 协作](../../product/agents-world-simulation/player-runtime-collaboration.prd.md)。
- 系统总入口：[LLM / external runtime 系统入口](README.md)；写作规范：[系统设计规范](../../engineering/doc-governance/system-design-writing-standard.design.md)。

本文的新组件、路由、记录和测试场景均为后续实施输入。`accepted` 只表示所属权威已受理，世界效果必须读取既有权威回执；文档合入不代表这些接口已经上线。

### 已实施切片：本机签名读取与持久任务控制 bootstrap

`oasis7_local_server --profile=viewer --game-api-read` 在现有 `--web-bind` 端口启用普通 HTTP GET，同时保留 WebSocket；默认关闭，只允许 loopback IP 绑定。需要既有 `OASIS7_WORLD_SERVICE_*` 配置及 `agent:<id>` scope，后端仅允许 HTTPS 或 loopback IP。Viewer 与可选 Game API 在启动时只读取一次服务配置及正式信任文件，各自独立推进验证状态。缺少服务时，即使允许离线诊断也会在初始化宿主前拒绝 `--game-api-read`。入口不读取世界目录，不使用 Viewer 的读私钥替调用者签名。底层 `RemoteWorldServiceReader::read_actor_view` 将设备签名原样转发，核对服务签名、请求关联、scope、commit 与 projection 一致性。服务断连、拒绝或不可信回复不返回本地缓存。

- `GET /v1/game/info` 公布 `signed_read_bootstrap`、可路由资源、实际读取时检查可用性、`writes_available=false`、`schema_revision`、`openapi_url` 与实际执行的 `limits`。
- `GET /v1/game/openapi.json` 无需主体证明，发布同版本 OpenAPI 3.1 bootstrap 合同；只列上述 discovery 与三个已实施签名读资源，不把目标 context/action/operation 宣称为可用。合同包含签名 header 的 decoded World Service schema、签名 domain、数值编码差异、错误与重试语义、实际大小/深度/并发限制；路径相对当前服务，不发布配置、公私钥或可信世界信息。
- `GET /v1/game/worlds/{world}/agents/{agent}/observation` 返回已授权 AgentCell 的 `data`、`logical_tick` 和 committed projection version `world_binding`；这里是自身状态投影，尚不是完整首局观察。
- 同路径 `capabilities` 只返回权威 projection 中该 Agent 的 capability catalog；实际 World Service 的 agent read 处理器调用 `canonical_agent_service_context` 填充此 context，没有 context 时为 `503 capability_unavailable`，不合成或使用旧 Provider 目录。
- 三个读取资源使用 `X-Oasis7-World-Read-Proof` header：值为 `hex(UTF8 JSON SignedReadRequest<ReadWorldViewRequest>)`。调用者在设备端以现有 `authority::sign_read_request` codec 和 `/v1/world/view` domain 签署配置匹配的 world/scope。没有证明返回 428；重复 header/key、未知字段、篡改、错误 scope、带 token 的 query 或 Origin 均拒绝。固定历史 commit 不支持，避免旧快照代替当前权限检查。
- header 最多 8192 bytes、整个 HTTP header 最多 16384 bytes；JSON 同时消费共享严格解析器；最多 8 个后端读取、响应最多 2 MiB。bootstrap `data` 和 `world_binding` 中整数统一为十进制字符串，顶层 API revision 保持整数。服务签名认证不代签共识最终性。

读取 schema revision 5 将 DecimalU64 的现有 codec 上界补为标准 schema 机器约束；task-control 的已知同语义字段引用同一约束，正整数收窄保留。API revision 仍为 1，JSON/CBOR 与签名域不变；仅接受旧 schema revision 4 的消费者须显式升级。开发期派生物与独立 TS 样例的使用、兼容范围见[协议验证手册](../../engineering/rust-governance/rust-engineering-contracts.manual.md#protocol-generation)。

这是设备签名 bootstrap 实施中间阶段；未实现 opaque token/配对、proof prepare、上下文/行动/持久 Game operation、完整任务协作、普通 Viewer/browser 授权、worker 或首局验收。正式 token 接入仍须在入口验证会话后保留此主体证明和世界授权链路。共享 `oasis7_agent_api::game` 已定义 action request、decimal u64 和操作状态 registry，但 DTO 不授予权限。对应测试为 `game_wire`、`viewer::game_read_api` 和 `world_service::client`；测试通过不表示上述未实施能力已交付。

### 持久任务控制前置

Game Task 创建复用既有签名 World Service submit/lookup 与 Runtime 共识执行链路；Game HTTP bootstrap 继续只开放 GET，`writes_available=false` 不表示底层 World Service 没有任务控制提交能力。创建使用 `game_task_create` 签名 domain（`WorldServicePayloadV1::GameTaskCreate` / JSON kind `game_task_create`），绑定完整世界身份、branch/reorg、Agent、owner binding/generation 和稳定 client operation ID。当前 owner 校验在提交和实际执行时分别完成，queued 请求不能沿用失效 owner 或旧世界 fence。

创建 body 使用 `GameTaskCreateV1`，`api_rev=1`；`owner_generation` 与 `reorg_epoch` 使用 canonical decimal string。调用者使用 `authority::sign_read_request(GAME_TASK_CREATE_DOMAIN, request, owner_private_key)`，以 `correlation::derive_correlation(expected_world, &payload)` 构造 `SubmitIntentRequest`，经 `WorldServicePort::submit` 发送到 `/v1/world/submit`。查询使用同一原 payload 与原 RequestKey 发送到 `/v1/world/lookup`；两条原生路径返回既有签名 World Service 合同，不混用 Game action 的 actor challenge。

任务控制的唯一权威是已提交的 `world_service_results` canonical receipt，沿用现有日志与快照恢复边界。没有第二套 gateway 内存任务表；相同操作标识重放复用原回执，同键不同内容发生关联冲突，同一 Agent 当前 owner/world fence 下的重复创建被拒绝，包括同块多个创建。服务返回 volatile Received 时尚不构成任务持久化或 Game pending；响应丢失后保留原签名 payload/correlation 查询，只有 committed canonical receipt 才能证明任务创建。

`GET /v1/game/worlds/{world}/agents/{agent}/task-control` 通过原设备读签名返回当前 owner 或当前绑定且真实 delegation 有效的 executor 的控制记录及 committed `world_binding`，没有可见任务时返回 `404 task_control_unavailable`。普通 delegate 的 Agent 观察权限不授予任务读取权限。控制记录初始 `suspended`，目标 revision 为零、executor epoch 为零且没有执行方；发布目标后附带 public-only `active_goal_reference`（版本、不透明承诺、准备/发布操作标识和激活 committed height）。读取 bootstrap schema revision 4 还描述可选 executor binding；旧初始记录仍省略这些字段。任务初始 `suspended`；此记录不是完整 TaskSnapshot 或可行动 context，也不把已有 owner chat goal 当作任务目标。

<a id="owner-goal-prepare-publish-current-read"></a>
### 已实施切片：owner 目标准备、发布与当前正文回读

这段流使用原生 World Service，不提前开放 Game HTTP 写路由或 token 会话。默认关闭的私有准备与回读端点、operator 密钥配置、单记录幂等和不可枚举的 salted commitment 见[协作合同](../../world-runtime/runtime/player-runtime-collaboration.design.md#6-接口与数据合同)。`oasis7_world_service::private_goal_read` 导出路径、请求/响应及 owner 客户端验证方法。

1. owner 保留原 `SignedGoalPrepareV1`，POST `/v1/world/private-goal/prepare`；服务验证当前 owner/world/history/task，再保存完整密文 proof。同操作重试返回原 `PreparedGoalReceiptV1`，同操作异内容为 409，不重新生成目标引用。该 HTTP 入口要求 operator 同时配置独立私有目录和 mode-0600 的精确 32 字节密钥文件，实际监听 IP 仅限 loopback。
2. 客户端调用 `verify_prepare_response(original, response, configured_service_key)`，再 `publication(original, receipt, publish_operation_id)`；检查原意图、重算私有盐承诺后，使用 `game_goal_publish/v1` 签署 public-only `GameGoalPublishV1`。正文、正文摘要、私有 proof/签名和盐均不进入公开 payload。
3. `WorldServicePayloadV1::GameGoalPublish` 经原 `/v1/world/submit` 提交；响应未知时只查询或重投原 payload/correlation。Received 不代表激活，canonical committed receipt 才推进 task/latest/active goal revision。共识只检验公共 owner 签名和前驱控制，不查询节点私有正文；同块前驱、版本冲突和恢复后的控制链都进行确定性验证。
4. owner 以 `/v1/world/private-goal/current` domain 签署 `SignedReadRequest<CurrentGoalRequest>` 并 POST 同路径。返回带受信服务签名的 `CurrentGoalResponse`，包含当前控制、当前读取 CommitRef、真实历史激活 CommitRef 和完整私有准备记录。`verify_current_response` 验证请求关联、服务信任、owner/history、目标版本、proof 和盐承诺。已激活但正文缺失/损坏返回 503 recovery_required，不能以 active_goal=null 冒充完整目标；只有确实无激活目标才返回 null。

`RemoteWorldServiceClient::prepare_goal` 与 `read_current_goal` 执行上述原证明、请求关联和配置服务签名校验，使用独立禁用代理和重定向的客户端；发送前拒绝弱或非规范服务公钥，只接受 HTTPS 或 literal loopback IP HTTP，响应上限为配置值与 64 KiB 的较小值。明文 loopback HTTP 仅支持所有可监听本机端口的进程均受信的 operator host，不支持不受信的其他本机用户；它不会在发送正文前认证对端，服务签名只验证回复。需要不受信多用户隔离时必须使用发送前验证服务端的 TLS 或等效传输，TLS 入口不得转发可公开访问的明文私有端点。

私有服务在读取前及交付前重验当前控制和分支；owner 失效为 403，操作或版本竞态为 409，恢复问题为 503。query、Origin、Authorization 与转发 header 均拒绝，响应禁止缓存。私有存储需独立备份密钥、验证记录与密文；不声明跨节点私有恢复。该切片交付 owner 目标控制与回读，仍不提供完整 TaskSnapshot、executor/Context、采纳确认或目标驱动的实际决策，也不表示首局/真实 Runtime 实玩已经通过。

<a id="当前实施候选原生任务执行链"></a>
### 已实施切片：原生任务执行链

原生 executor 控制、完整私有 Context 捕获、task-fenced 行动及原结果恢复的交付过程见 [历史实施与验收记录](https://github.com/nil-studio/oasis7/pull/4628#issuecomment-6162407180)；实际模型候选、失败和清理边界见[原生执行证据](../../testing/evidence/external-task-native-execution-2026-10-12/README.md)。本节维护支持范围，不代表部署或完整产品验收。

Owner 使用 `game_executor_control/v1` 签署 `GameExecutorControlV1`，经原 `/v1/world/submit` 提交 Bind/替换/Stop。Bind 必须指向真实当前 delegation，推进 task revision 与 executor epoch，使任务 Active；Stop 推进 fence、清空 binding 并 Suspended。目标发布推进目标/task revision，保留现有 executor binding。全部控制由既有 canonical receipt 链恢复；新变体启用前执行、验证及恢复节点必须同步升级，旧 binary 不能读取新历史。

原生入口的 pending DevLocal bootstrap 权威来源及正常共识周期推进规则统一见 [Runtime 绑定设计](../../world-runtime/runtime/agent-cognition-lifecycle.design.md#devlocal-pending-bootstrap-authority)；仍逐字段校验当前绑定，真实权限和 reorg 变化不由适配器绕过。

当前 executor 以当前完整 fence 签署 POST `/v1/world/private-task/context-prepare`；同操作原 nonce 可恢复，异 nonce 冲突。私有记录包含完整 GoalContent/proof、同 pin 的原始 `world-agent-state/v1` AgentState、实际授权目录、Runtime/base binding、随机盐和原准备证明。独立 AEAD 密文保存并 fsync，不截断到旧 Harness 的 512 字节目标摘要。一个 Context 的租期为 `min(catalog.valid_until_tick, checked(base_tick + 16))`；canonical prefix 同样检验原 captured tick 的 16 tick 上限并拒绝溢出，不能靠后续 current tick 延期。超过期限不能获得正文或授权新效果。

活跃任务的恢复证据保留必须覆盖该任务当前完整 fence 下所有已提交原 Context prefix、终止 outcome 与动作结果的实际历史提交材料，包括已消费或已过期 Context；不能只按 Context 当前可写性决定 GC pin。派生 pin 仅保留签名回读所需 snapshot、journal 与 head proof，不授予旧 Context 新写权，也不延长 16 tick 租期；任务／完整 fence 退休后释放对应依赖。

原结果已确认但历史材料在既定保留范围外时返回 `HistoryUnavailable` 并保留原身份、停止新副作用；记录头仍存在但引用已压缩同样属于历史不可用，不伪装成可重试服务故障或 `Unknown`。损坏或冲突证据继续失败关闭。

正常维护与重启可从当前 hot 权威结果重建依赖，并将已有派生 scope 指向的历史切点作为候选，与当前 hot／cold canonical 结果和完整 fence 逐条重验；scope 本身不证明结果或权限。既有 scope 损坏必须阻止 GC。所有派生 scope 均丢失、且原结果已全部转 cold 时的完整发现与重建尚未由此路径提供，不得宣称该损坏恢复能力已验收。

准备不等于可用。客户端先提交 identity-only `SchedulerOperationV1::TaskProviderPrefix`，等待 canonical committed，再 POST `/v1/world/private-task/context-read`。该 prefix 仅登记已签名的上下文身份，不提交游戏动作。签名意图的 `task_prefix_binding_revision=1` 显式选用有界捕获规则；缺省/0 保持原 exact-base 规则且序列化省略该字段，旧请求、签名、拒绝和历史重放保持不变。其他操作不得携带非零值，未知版本失败关闭。

版本 1 允许捕获后世界状态/tick 推进，但必须保持 world、branch、finality epoch/hash/status、reorg epoch 和 Runtime manifest 一致，捕获 tick 不得晚于当前 tick；只有较旧 tick 可忽略历史状态 hash，同 tick 的 hash 仍精确相等，并继续验证当前完整 fence、signer、授权定义及原捕获 tick 的最多 16 tick 租期（当前 tick 等于原到期 tick 仍有效）。捕获 base 必须通过原 schema 验证；其历史状态 hash 仅为捕获关联，不被当作当前状态或历史共识证明。任何 authority 变化或过期均拒绝，不能重新绑定原件、延长租期或替换未知操作。

只有此 identity-only prefix 使用有界捕获规则，其他 scheduler 操作和行动仍逐字段校验当前 base/MVCC。新版本意图须在执行与恢复节点协调升级后启用；旧 binary 不能作为含新版本意图历史的恢复执行器。

回应包含原密文记录、实际捕获 CommitRef/receipt 及当前同 pin 的公共 base binding/观察/能力。客户端核对配置服务签名、原意图、完整目标 proof、盐承诺、捕获回执和新鲜 bundle。世界公开历史只存完整 fence、session/turn/request 标识及三项私有随机盐隔域承诺，不保存正文、原私有摘要、盐或完整 Provider request。受信服务签名证明所交付内容，不代替独立共识证书。

当前目标激活、当前完整 fence 下原 Context 与动作恢复所依赖的真实历史 snapshot/journal/head proof，由 canonical 世界状态派生专用 CAS pin scope；普通提交、catchup、checkpoint install 和全量维护保留这些依赖，目标替换或完整任务 fence 退休后释放对应材料，Context 消费或过期本身不触发释放。派生 cache 不构成任务权威，丢失后的重建受前述 hot／已知 scope 发现边界约束，损坏时阻止 GC。已经被旧版本清理且不可恢复的历史依赖返回 `recovery_required`，不能用当前 CommitRef 冒充历史激活证明。

`CognitionIntentV1.task_fence` 将行动绑定当前任务、目标版本和 executor epoch；实际裁决沿用既有能力、预算、MVCC 和 turn 生命周期。一 Agent 同时只有一个活动 turn。新目标、替换或 Stop 退役旧 pending context 并释放匹配 Reserved lease；首次 Bind 也退役旧 Hosted Provider pending work。已管理 Agent 的旧 unfenced cognition/旧 Provider prefix 不得恢复执行。精确已提交请求可找回原回执；它仍需真实当前读授权，不因此授予新行动。当前基线实现中，完整任务目标读取仍耦合 `context-prepare → TaskProviderPrefix → context-read`，且过期空 Context 需由外部 CLI 按“先查询原 prefix/action/outcome，确认 prefix 已提交、无竞争写原件、当前任务 Active 且完整 fence 一致、当前已验签 tick 严格超过原 `valid_until_tick`，再提交固定公共 `context_expired` outcome 并等待 committed”显式收口（不得解密过期正文或沿用过期 grant，已有 action/outcome、未知、pending 或 Stop 按原件恢复/停止规则处理，不生成竞争写）。后续同版收敛目标（尚未合入代码，见 [#api-context](#api-context) 与 [共享客户端恢复边界](agent-game-client-boundary.design.md#des-agc-004)）将“受权执行器免写锁只读读取完整目标/观察”与“延迟申请 16-tick 写 Context”解耦，并把跨进程空过期 Context 的有界 `context_expired` 收口统一收归 `oasis7_game_client` 生命周期编排，不再要求外部模型或 Skill 手工编排上述多步锁回收。

普通 `oasis7_game_client` 使用 operator 提供的严格设备配置、mode-0600 原始签名文件与独立加密 operation cache。它在网络发送前保存原 prepare nonce/签名与公共 prefix/action/outcome，请求结果未知时只 lookup 或重投原请求；改变同一 Context 的 action 不覆盖原签名。正式游戏 Skill 为 [oasis7-play](../../../skills/oasis7-play/SKILL.md)，CLI 提供 `native.move_agent` 三个 i64 厘米坐标、原生转运、内置建厂/排产及固定 provider outcomes。完整 catalog 的任意 action CLI、配对/token、问答/审批/报告、完整协作 TaskSnapshot、Hosted 旧执行器目标接入，以及 Codex/OpenClaw 两 Runtime 完整自主首局仍在后续范围。Game HTTP bootstrap 仍 `writes_available=false`；原生私有路径不冒充 `/v1/game` 写路由。

### 共享原生客户端与 JSON 观察 profile

`oasis7_game_client` 包同时提供共享 Rust 客户端和同名 CLI；构建入口为 `cargo build -p oasis7_game_client --bin oasis7_game_client`，设备配置、原操作缓存和命令参数保持兼容。公共 Action/报价与纯 cognition 合同由 `oasis7_agent_api` 唯一定义；World Service wire/纯验证由 `oasis7_client_api` 唯一定义；主应用仅保留兼容导出和权威执行。SDK 不依赖主应用、World/Viewer 或模型 SDK。API、存储和使用边界见 [SDK](../../../crates/oasis7_game_client/README.md)。Trace refs: O7-REQ-21f1c7b1-8be0-438e-8f92-d4d1b34be0e6；O7-REQ-70188c23-ddbf-49ca-8a70-3fa05c152ba5。

原生 SDK 的公共观察使用显式 POST `/v1/world/view-json`。它与 `/v1/world/view` 复用 `ReadWorldViewRequest`、pin/minimum/fixed commit 和主体授权逻辑，但以自身路径为读签名及回应签名 domain；服务在授权投影转为 JSON 后签署 `ReadWorldViewResponse<serde_json::Value>`。旧路径继续签署原类型化投影，两者不能互换签名。新路径没有额外权限，public 及 executor 不因此取得 owner 私有目标；未知执行证据 scope、错误世界/切点、主体不符或篡改响应均拒绝。JSON 中的完整投影参与签名，客户端不能先裁掉未知字段再验签。服务签名仍只证明交付内容，不证明独立共识最终性。

内置模型消费使用受信任 launcher BYOK 会话入口：认证 owner、绑定合法 GameClient executor，再由 `oasis7_agent_harness` 通过同一 SDK 执行受权 task/context→模型→严格工具→原操作回读循环。模型连接本身不授予世界权限，缺少受信任绑定时拒绝启动；不再提供 node-process 环境 Key worker 入口。世界时钟、任务/目标权威、executor fence、活动 turn、资源和收据仍归 Runtime。独立控制轮询发现 Stop、目标/epoch 变化、过期或超时后丢弃迟到结果，未知原请求不换身份。预算在物理模型调用前加密持久化预留，重启不清零，同 run 改配置/提高上限拒绝；本地存储不提供硬件防回滚保证。真实模型试玩仍待独立授权与验证，脚本测试不代签。库边界见 [Harness](../../../crates/oasis7_agent_harness/README.md)。Trace refs: O7-REQ-ad3ea59c-596c-4c50-8da8-fe47608c6f01；O7-REQ-d452396d-291d-41a5-a912-6d615b58c29e。

新 profile 支持观察、工业/能力查询、报价、移动、转运、内置建厂/排产、有界等待世界 tick 与明确放弃，不支持的工具硬拒绝。旧 Provider 的模块、聊天、私有记忆、continuation 和 portable/WASM 消费者仍保留明确旧 profile；不能同时为同一 Agent 执行。显式绑定任务后旧 unfenced prefix/行动由既有 Runtime 围栏拒绝。新 profile 不宣称全部内置能力已迁移；完整消费者迁移、真实模型/首局、性能和部署验收仍由 [#4726](https://github.com/nil-studio/oasis7/issues/4726) 承接。

<a id="当前实施候选原生物流执行"></a>

### 已实施切片：原生物流执行

普通客户端增加 `industry` 授权观察与 `native.transfer_material`：只接收账本、材料、正 i64 数量、非负 i64 公里距离、标准/紧急优先级及有序线路参数；requester 固定为设备配置 Agent，不接收原始 Action、授权、报价或配方计划。转运和移动共用同一个 Context 的原签名缓存；同 Context 改变动作种类或任一业务字段必须冲突，未知原结果只能核对或重投原请求。

`capabilities` 分开描述客户端支持的原生提案、实际模块命令 catalog 和当前 Agent 的 native action/object electricity grants。World Service 授权 Agent 投影返回该 Agent 的委托预算读模型；generic projection 和其他 Agent 的 grants 不进入该字段。revoked、expired、not_yet_valid、exhausted 与 current 是读取时状态，不代替 Runtime 的最终 admission。无 native grant 不表示已获权，signer delegation 也不替代业务预算授权。

`industry` 复用已经授权的公共物料账本、线路、工厂和 transit 投影，每个集合最多显示 128 项，并报告总量与截断、真实读取版本和 tick。它不提供签名转运报价，不能把读取库存等同于预留容量或物料。canonical cognition 可能只创建在途转运；实际成功必须按原行动回执与后续目标账本到账核对。[历史实施与验收记录](https://github.com/nil-studio/oasis7/pull/4634#issuecomment-6162407791) 与[物流证据](../../testing/evidence/native-task-logistics-2026-10-12/README.md)分别承载交付过程和实际试玩候选。配对、完整 Game HTTP 写路由、完整首局及客户端自动 stale-context abort 刷新缺口继续保留；部署暂停。

<a id="当前实施候选原生权威配方报价与排产"></a>
### 已实施切片：原生权威配方报价与排产

普通客户端的 `quote-schedule` / `schedule` 只接收当前 Context、工厂、规范 built-in recipe ID 和正 u32 批次。共享目录提供十一种内置配方的完整计划；native grant-backed `ScheduleRecipe` admission 按 ID 与批次重算并比较完整计划，预算使用规范电费。trusted 无 native grant 与模块生成的自定义计划保留既有路径，历史回执不按当前目录重算。

签名 POST `/v1/world/private-task/recipe-quote` 同时绑定原 Context 读取证明、当前 fence、主体与预期 base。服务在当前 canonical pin 的私有 clone 上复用实际授权和生产准入，返回规范 action、电费扣除预览、有效输入/输出账本、材料、耗时或拒绝原因；交付前再验当前 pin 与授权。报价不步进世界、不预留库存、不扣预算，电费账本预览不表示电池续航变化。

首次 `schedule` 使用已验证报价的 action 和同 pin 公共 context 保存签名原行动，再提交 cognition。已有 Action cache 时先核对工厂/配方/批次并查询原请求，Unknown 不重新报价或替换请求。`industry` 增加有界 pending recipe jobs 观察；`RecipeStarted` 仅证明排产，真实首产物须核对关联的 `RecipeCompleted` 和输出账本变化。[历史实施与验收记录](https://github.com/nil-studio/oasis7/pull/4650#issuecomment-6162408442)；[首轮证据](../../testing/evidence/native-task-production-2026-10-13/README.md)与[有界复测](../../testing/evidence/native-task-production-2026-10-13/bounded-retry/README.md)保留各自候选、预算失败和原结果。这不证明完整 starter chain、稳定生产、交付、两 Runtime parity 或部署；部署暂停。

<a id="当前实施候选建厂到首批生产"></a>
### 已实施切片：建厂到首批生产

本批从已有 claimed Agent、建设材料和显式世界授权开始，补齐没有工厂到建厂、转运投料、首批内置配方产物的连续链路。普通客户端增加 `quote-build` / `build`，只接收 Context、site、factory 与规范 kind ID；builder 固定为配置 Agent。共享目录提供 Smelter/Assembler 的完整内置建设规格。native grant-backed `BuildFactory` 按可信建设电力 profile 的 kind 重算完整规格，预算使用当前建设电力义务，不以工厂运行耗电或 WASM 最低门槛替代。trusted 无 native grant 和历史回放保留既有语义。

签名 POST `/v1/world/private-task/factory-quote` 绑定主体、原 Context 证明、当前 fence 和预期 base，在 canonical pin 的私有 clone 上复用真实建设准入，返回规范 action、材料账本、耗时、site/location revision、电力义务及拒绝原因；交付前再核对 pin 与授权。报价不预留材料或扣预算。对已验证当前 executor/Context 的对象选择缺少匹配授权，可返回绑定原请求和当前切点的签名只读拒绝；它不授予 action、不终结 Context，也不能由通用403推断。分类、同 batch 工具截断与有界重新决策消费[共享客户端失败合同](agent-game-client-boundary.design.md#des-agc-004)，未知内部错误和真实撤权仍停止。首次提交先保存原签名；已有缓存先核对完整业务选择并恢复原结果，Unknown 不替换请求。

`industry` 增加有界 pending build、建设场地、Agent 位置和建设电力授权观察。新增投影只交付该 Agent 的建设和位置范围，场地不泄露其他主体 owner/allowlist。既有公共 anchor 与工厂电力观察边界沿用原合同。建设开始须关联唯一完成事件，再核对投料到账和真实首产物；[历史实施与验收记录](https://github.com/nil-studio/oasis7/pull/4662#issuecomment-6162409087)；[首轮证据](../../testing/evidence/native-task-starter-chain-2026-10-13/README.md)与[最后有界复测](../../testing/evidence/native-task-starter-chain-2026-10-13/bounded-retry/README.md)分别保存 inconclusive 和 targeted 结果，不以合入源冒充实际试玩源。身份注册、配对/token、多工厂完整 starter chain、稳定生产与两 Runtime 完整首局仍未由该切片证明；部署暂停。

## 1. 问题、目标与非目标

把“游戏向 Provider 索取决策”与“外部 Runtime 主动玩游戏”分开。后者必须有可独立调用的观察、能力、行动、任务和结果接口，而不是把旧 `/v1/provider/*` 换个名字。首期复用既有 Runtime 行动校验与持久回执，不让 Viewer、模型或 API 服务器成为新的世界写入者。

目标：普通 HTTP 客户端可以完成授权、发现首局能力、提交一次有效意图并在响应丢失后找回同一结果；Web、桌面及外部 Runtime 共享业务语义，但不共享默认写权限。非目标：本 PR 实现服务、设计新共识、创建模型额度桥、立即发布任意 Runtime 适配或另建通用任务平台。

## 2. 上游约束与相关角色

Agent owner 负责协议与能力投影；Runtime owner 负责最终裁决、授权与持久化；Viewer owner 消费相同的只读状态；QA 负责普通客户端和真实 Runtime 的分层证据。具体协作状态、适配器与可视化分别消费配套系统设计，不能复制第二份状态机。

### 2.1 需求承接与分配表

| 上游条款 | 具体 obligation 与适用条件 | 本设计条款 | 外部 owner / dependency | 排除与未覆盖范围 |
| --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；[REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) | 新采用 Hosted 便利入口停止后，以同身份、原世界权限完成实际正常读写、领域结果与重入恢复。 | [独立入口接续](#api-independent-entry-continuation) | 原身份/世界 authority、agent / viewer / runtime；支持侧服务范围与退出政策 | 不把 GET bootstrap、另一个 issuer、DevLocal、fixture 或故障停止视为正常链；不扩大旧消费者能力。 |
| Trace refs: O7-REQ-d30925fe-d798-4056-9641-062255931a61；[AC-EXT-002](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-002) | 合法绑定、身份隔离与费用路由不能授予游戏权力 | [api-auth](#api-auth) | agent_engineer / runtime_engineer | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-aad7b341-83b1-4402-8ebc-8540db36ccfb；[AC-EXT-003](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-003) | 首局能力目录、参数和实际执行一致 | [api-context](#api-context) | agent_engineer / runtime_engineer | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7；[AC-EXT-005](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-005) | 成功、拒绝、未知结果可恢复且不重复世界效果 | [api-actions](#api-actions) | agent_engineer / runtime_engineer | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-7283b901-ea06-49e3-956d-2bad46b6c89d；[AC-EXT-010](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-010) | 两个真实 Runtime 分别完成首局与组合恢复 | [api-composition](#api-composition) | agent_engineer / runtime_engineer | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b；[AC-EXT-012](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-012) | 普通客户端不依赖旧 Bridge 完成完整协议闭环 | [api-wire](#api-wire) | agent_engineer / runtime_engineer | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | 鉴权、越权、限流与授权撤销在服务端生效 | [api-auth](#api-auth) | agent_engineer / runtime_engineer | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-68ffc843-8679-4ad9-8cef-10a239a29c73；[AC-EXT-014](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-014) | 关闭旧 Provider Bridge 后新主路径仍可运行 | [api-cutover](#api-cutover) | agent_engineer / runtime_engineer | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；[AC-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-018) | 无预置 Agent/task/grant 的合法机器入场、原结果恢复与准入安全 | [api-autonomous-entry](#api-autonomous-entry) | identity / runtime_engineer / agent_engineer / gameplay_designer | 不开放现有私有端点，不把 import_only 或 prepared-world 当冷入场 |
| Trace refs: O7-REQ-2f463269-c3c0-4da1-95f8-90011c35799a；[AC-COLLAB-004](../../product/agents-world-simulation/player-runtime-collaboration.prd.md#ac-collab-004) | 同一私有问答的接收/处理端点、原结果回查与当前接收者校验可由客户端完整消费 | [api-question-delivery](#api-question-delivery) | runtime_engineer / agent_engineer / viewer_engineer | 不将私有 persisted 回执当世界 committed 或新增授权 |
| Trace refs: O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7；[AC-EXT-005](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-005) | 原 disposition/feedback/原归属与玩家及下一认知输入分离，缺口不造成功 | [api-result-feedback](#api-result-feedback) | Runtime feedback/receipt 与 adapter、Viewer | 不证明实际 Runtime 接收或模型理解 |
| Trace refs: O7-REQ-cb69c2a7-f13a-42ea-a929-214fa7ff9d43；[AC-EXT-009](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-009) | 停止新执行后按当前独立读权核原结果，读取有界且不泄露历史 | [api-result-feedback](#api-result-feedback) | 身份/owner/executor、Runtime 与限流消费者 | 不授予失权 executor 或缺原件 owner 隐式读取能力 |
| Trace refs: O7-REQ-7283b901-ea06-49e3-956d-2bad46b6c89d；[AC-EXT-010](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-010) | 同一世界/Agent/task 的两 Runtime 首局、blocker、新目标、回访与双类恢复 | [api-first-session-composition](#api-first-session-composition) | 玩法首局/生产结算、agent、Viewer、QA | production_only 不代签稳定生产、交付或发行 |
| Trace refs: O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b；[AC-EXT-012](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-012) | 普通 HTTP 的动态目录、参数、真实消费者与完整可恢复首局能力闭环 | [api-first-session-composition](#api-first-session-composition) | Runtime registry、工业消费者、SDK/CLI/MCP | 普通客户端不代签真实 Runtime 或图形体验 |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | 单 Agent 活动 turn、context 幂等与新目标/授权漂移时重新决策 | [api-context](#api-context) | Harness/Runtime context 与当前控制 | 只读并发不授予第二副作用 turn |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | 稳定原键、durable ingress/outbox、同键冲突与唯一世界效果 | [api-actions](#api-actions) | Runtime admission/commit、operation 历史 | 不同键语义重复仍依玩法约束 |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | 错误类别、限流和并发共用当前额度，未知请求不换键 | [api-retry-safety](#api-retry-safety) | API ingress、身份、Runtime 与控制队列 | HTTPS/普通 CI 不证明业务授权或公开部署 |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405；[AC-DWE-002](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-002) | 已知无效果 pending、未知及各 canonical 处置分别投影，恢复不重签原请求 | [通用 intent 结果](#api-intent-results) | Runtime 原件/decision 与 P2P proof；当前读取权限 | 仅目标扩展；不改已实施 World Service、Game bootstrap 或当前五态 registry |
| Trace refs: O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[AC-DWE-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-003) | 原成员与 predecessor/winner 的真实状态可读，受限关系不泄露、不推断取消 | [通用 intent 结果](#api-intent-results) | Runtime domain lineage 与原子 winner；Viewer/Agent 消费 | 不为未支持 domain 提供通用撤回，不由 client operation ID 推导互斥 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | 正式 pure_api 组合明确唯一 mode、阶段、实际入口能力与独立证据 | [api-primary-entry-applicability](#api-primary-entry-applicability) | Game API / SDK / CLI 消费者；Viewer、runtime、QA 保留各自 authority | 组件、命令或另一模式通过不代签完整可玩；不新增 primary mode |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 前置、身份、provider、模式与后端失败按实际入口给出受阻分类和安全下一步 | [api-primary-entry-applicability](#api-primary-entry-applicability) | 原身份/会话、operation、控制与恢复合同的消费者 | 不新增通用 replay、operator 权限或跨实例 Prompt 持久恢复 |

## 3. 当前状态、目标状态与差距

| 对象 | 基线事实及定位 | 本设计目标 / 差距 |
| --- | --- | --- |
| 共享 DTO | `crates/oasis7_agent_api/src/lib.rs` 已导出观察、能力、目标、反馈和 RuntimeBinding，且明确不执行世界 | 新增 `game` 命名空间的外部协议 DTO，复用已有强类型；不能把 crate 存在当网络服务存在 |
| 旧 Provider | `doc/world-simulator/llm/README.md` 记录 decision-context/feedback-context 回调方向 | 新 `/v1/game` 是主动调用入口，不接收旧回调 DTO 冒充新请求 |
| 世界运行 | Viewer 手册明确 `oasis7_chain_runtime` 管理 execution-world，Viewer 是 client/observer | API 经受信 RuntimePort 调用当前世界权威，不能写 snapshot/journal 文件来执行行动 |
| 认知 | `agent-cognition-lifecycle.design.md` 已定义 Harness identity、AgentDecisionEnvelope、MVCC、journal 目标 | API 只作外部适配；其生产恢复边界仍需实际配套实现，不宣称已完全具备 |

## 4. 边界与结构

<a id="api-composition"></a>
### 4.1 最小部署与模块分工

```text
玩家 Web / 桌面 ---- authenticated owner session ----┐
                                                   v
外部 Runtime + Skill -- outbound HTTPS --> GameApiIngress
                                            |     |     |
                              CollaborationPort  |  WorldReadPort
                                            |  DecisionAdmissionPort
                                            v     v     v
                              当前世界权威 Runtime + 持久 journal/checkpoint
```

箭头表示调用，不表示上游获得世界写权。`GameApiIngress` 是拟新增的路由组件，首期挂载于现有 `oasis7_local_server --profile=viewer` 网络服务，并可在不启用 GUI/内置模型/旧 Provider 的情况下运行。渲染页面断开不销毁服务。它不内嵌 node 或共识；服务边界继续沿用当前 chain submit/status 与可信 Runtime adapter，必要的协议扩展须进入 Runtime 端。

`oasis7_agent_api` 拥有新 machine-facing DTO 与 schema；`oasis7_client_api` 消费公共标识/投影，禁止反向循环依赖。HTTP router、credential verifier、schema validation、限流和 serialization 位于 native host；World::step 不等待 HTTP 或模型。协作服务共用同一进程及 RuntimePort，不要求 Kafka、Redis 或另一套控制数据库。

- 协作存储与写入顺序：[协作权威设计](../../world-runtime/runtime/player-runtime-collaboration.design.md)。
- 实际 Runtime 生命周期与 Skill：[外部适配设计](external-agent-runtime-adapter.design.md)。
- 面向用户的世界投影：[Web/native 世界视图设计](../viewer/external-agent-world-view.design.md)。

### 4.2 发布基线补充：复用已合入的 World Service

产品审读基线保持 `03fb58784a65de9f02a43dfeafc3e882bb04e5f2`。发布前核对 `7039bc376882ab8f84f88ca014f6d7ce642539a8` 时，main 已增加独立、认证且不要求应用挂载世界目录的 World Service；以下是对本设计物理接入的收敛，不是再造一套基础设施。

- 当前 `crates/oasis7_runtime/src/service_admission/wire.rs` 已定义 POST `/v1/world/describe`、`submit`、`lookup`、`view`、`changes`，并使用 `SignedReadRequest<T>`、`SignedServiceResponse<T>`、`WorldServicePayloadV1`。`client` / `verified_view` 是新 Game API 的底层调用与验证位置；不能改为读共享 snapshot 文件或由 Viewer 本地 World 代替。
- `GameApiIngress` 是面向玩家和执行器的 `/v1/game` 资源适配层，底层 WorldReadPort 使用 signed view/changes，DecisionAdmissionPort 使用 signed Cognition/Scheduler 的 submit/lookup。已有服务回复签名只证明受信服务断言，不等于共识最终性；继续核对 CommitRef、WorldBinding、receipt 与请求关联。
- 已有 `AgentSignerDelegationChangeV1` 的 owner 签名、Agent identity generation、delegation generation、nonce 和 delegate public key 不得被新 opaque token 取代。协作设计的 executor_epoch 是更窄的任务执行实例 fence，验证组合为 `(agent_identity_generation, delegation_generation, task_executor_epoch)`；任务 fence 只能收窄已有委托，不能自行授予或恢复 world signer 权限。
- 当前 `crates/oasis7_client_api/src/world_service_wire.rs` 除既有 GameplayJson、Cognition、FeedbackAck、Delegation、Scheduler 外，已包含部分版本化的 typed task/goal/control 子集，但仍不覆盖本文的全部公开 `/v1/game` 写入、问答、审批或真实外部 Runtime 体验。实施时为未覆盖的控制命令继续沿版本化 typed payload 与世界侧校验推进，不把自由 JSON 当现成管理权限；服务器不支持所需变体时返回 `capability_unavailable`，而非绕过 World Service 直写文件，现有兼容 DTO 与真实权限边界保持不变。

**主体签名接续**：首期默认保留设备端的 owner/delegate 私钥，不把全局 owner 私钥交给 Game API。opaque token 只认证入口会话；需要 World Service 主体证明的读写由本机受限 signer（玩家端或 executor 工具代理）签署确切的现有 operation domain 和 canonical payload。Game API 不能替客户端改写已签 payload，也不能借服务响应签名密钥冒充 owner。

为使普通 HTTP 客户端与两个 Runtime 都可执行该步骤，增加目标 `POST /v1/game/proofs/prepare`：输入固定 allowlist 中的业务路由、原 client_operation_id、业务正文和已有 context；返回 `challenge_id / operation_domain / canonical_payload / payload_digest / signer_role / binding / expires_at`。它只准备提案、不提交行动或授予权限。调用方使用固定版本 codec 重算 digest，并检查原业务意图、world/Agent/task、目标、授权范围和 signer_role 后本地签名；在原业务路由附 `actor_proof={challenge_id,subject_public_key,signature_hex}` 继续。入口缺少证明时返回 `428 actor_proof_required`，不伪造成功。GameRequest 内部可以自动完成纯协议签名往返，但 owner 审批等高影响决定仍须既有明确确认，不让模型自行批准。

业务幂等 digest 不包含 token、transport_attempt 或 actor_proof；同一个操作在 prepare 时固定其待签 canonical payload 和底层 correlation，重试返回原 challenge/operation，不能通过重新签名重置 nonce、预算或重复 World Service submit。状态漂移导致原请求不可用时先 lookup 原结果，再明确生成新业务操作与 context。pairing 的 owner 批准仅是开始世界委托注册，只有对应 Delegation 提交和受权回读成立后才进入 execution_ready。设备配对通过、API token 有效或 proof prepare 成功都不代签此点。

原 `crates/oasis7/tests/world-service-conformance.manual.md` 与 `crates/oasis7/scripts/world-service-conformance.sh` 均已移除，不再作为现行入口。当前实际验证分两层：`crates/oasis7_chain_runtime/src/host/execution_bridge/tests/world_service_task_agc02_conformance.rs` 提供带预构建前置的局部 CLI/SDK 一致性见证；完整外部 Agent 运行合同验收另由 [`external-agent-runtime-contract-validation.manual.md`](../../testing/manual/external-agent-runtime-contract-validation.manual.md) 承接。上述局部见证不代签公开 `/v1/game` 写入、问答、审批或真实外部 Runtime 体验。私有正文仍由协作设计所述 Runtime 受控存储保存，应用不获取世界存储挂载权。

<a id="api-first-session-composition"></a>
### 4.3 首局、合法能力与恢复的同一组合

Trace refs: O7-REQ-7283b901-ea06-49e3-956d-2bad46b6c89d, O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b。承接 [AC-EXT-010](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-010) 和 [AC-EXT-012](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-012)。以下为目标组合，核对日期与基线为 2026-11-05、`cca8cda97cf121ebc1e25e96d6b0204a421323ea`；不改变上文已实施子集、`writes_available=false` 或真实 Runtime 尚待验证的事实。

每个声明的组合固定 Runtime/version/driver/schema/Skill、模型与本机权限 profile、世界候选及 `starter-industrial-smelter-to-assembler-v1 / production_only`、primary mode 和实际表面。同一 Runtime 的 `viewer` 与 `pure_api`、Web 与 native 各有适用结果；普通 HTTP 客户端先核协议闭环，随后 Codex/OpenClaw 各自执行自己的完整经历，不能拼接另一组合的成功。

| 玩家经历与实际消费者 | 权威输入、调用和成立条件 | 失败或恢复后的下一步 |
| --- | --- | --- |
| Skill 引导合法接入 | `/info` 的能力/schema 与真实部署相符；身份、准入、owner/独立 executor、当前 task/goal/fence 分别由原 authority 确认；无预置主体按 [bootstrap](#api-autonomous-entry) | 缺能力、身份或必要确认保持对应 blocker；安装完成与配对成功不代签 execution_ready |
| 理解当前目标、资源和合法路线 | 完整任务快照与 [context](#api-context) 同一合法绑定；能力来自 registry，工业查询返回当前 profile/revision、feasibility、库存/能源/设施和主要 blocker | 缺 profile、正文或必要可调用能力不把空目录表示成可玩；保持 `no_safe_starter_chain` 或准确缺项 |
| 自主完成必要动作 | 移动/合法转运、建厂、输入/电力与排产等按当前路线实际需要发现参数和调用；context、资源 owner、grant 与原 operation 进入既有 admission | 仅发现名称、CLI 帮助或工具 schema 不算具备能力；每个宣告可调用项必须有相同版本 parser、权限检查与真实执行消费者 |
| 取得并理解首产物 | [原结果与反馈](#api-result-feedback)保留提交与业务结果区别；按[工业五阶段](../../game/gameplay/gameplay-industrial-starter-completion-contract.prd.md#3-五阶段结算表)核对匹配 production receipt 与 owner-bound 产物 | scheduled/cognition committed 不等于 production_settled；首产物只能记 produced/undelivered，不能推进稳定窗口、交付或奖励 |
| 真实 blocker 与新目标 | 资源/生产前置漂移产生当前 blocker；Runtime 在合法选项中查询、补条件、等待或重规划；新目标按[目标发布到决策](../../world-runtime/runtime/player-runtime-collaboration.design.md#collab-goal)实际进入新 context | 未授权补料/增费或 owner 决定不能由 executor 自动补齐；旧 pending 原件仍核对，目标接受不取消旧效果 |
| 离开观察并回访 | 按[四层存续](external-agent-runtime-adapter.design.md#adapter-liveness)保持独立执行条件；回访读当前快照及离开期间原结果，在当前权限下呈现目标、成果、blocker、成本 | 观察端重连不自动重启 worker、续权或重放行动；缺历史、失权和实际无执行分别说明 |
| 断连与进程恢复 | 两种故障分别恢复原世界/Agent/task、原请求和反馈；按[adapter 反馈接续](external-agent-runtime-adapter.design.md#adapter-result-feedback)与既有私有上下文规则核对，再决定下一轮 | 不能证明原运行或原结果时保持阻塞；无需恢复同一私有会话 ID，但不得丢失原世界历史或重复调用来猜结果 |

`capabilities` 与 `queries` 的目录项必须区分只读、提案和业务完成条件，发布同一 schema revision、权限及不可用原因。`GameRequest`、CLI/MCP 包装只翻译参数和结构化结果；不能为补缺项直接写 World、调用 operator 入口、提升 signer、预造资源或静默改用旧 Provider。目录被过滤不等于世界不存在该能力；提交仍重新验证当前条件。动态 catalog、query 与真实 route 任一不一致时，该组合保持未就绪，不能靠固定动作数量验收。

<a id="api-primary-entry-applicability"></a>
### 4.4 正式入口、命令消费者与原结果恢复

Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264, O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270。承接 [AC-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#ac-entry-mode-001)、[AC-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#ac-entry-mode-002)，复用本设计的首局、行动、反馈与恢复合同；本节补齐入口消费关系，不另定义游戏协议。实际接点核对基线为 2026-11-05、`c67298dcfc08ce0eaece293bd30c184980ac5327`，以下目标规则不把固定基线的局部实现升级为正式可玩。

**声明入口的单位。** primary mode 仍只有 `viewer` 与 `pure_api`；Native/Web Launcher 是交付表面，SDK、CLI、HTTP/WebSocket/MCP 是实际消费者或适配方式。每个声明的 pure_api 组合在 §4.3 的同候选记录中明确：唯一 mode、当前阶段、实际入口及适配版本、endpoint/world 与适用的 Runtime/模型 profile（普通 HTTP 客户端可记不适用）、已协商能力和 schema、实际支持/受阻的玩家能力、对应验证范围及来源。调用者通过该入口的结构化结果或诊断取得这些事实；不从程序名、Hello 成功、provider 或 deployment 推导模式与可玩性。这些是既有组合记录和输出应表达的语义，不新增 wire 字段、发布状态存储或第三种模式。

每个已采纳且对该组合适用的能力都须落到真实 parser、当前授权、执行消费者、结果关联及下表适用的恢复通路；包装命令只覆盖其中一部分时如实声明该子集。必要能力尚不可调用或无法按原合同核对结果，组合保持相应 blocked/observer 或更窄结论，不能通过把它从清单删去来取得完整可玩结论。具体目标、当前阶段、进展、blocker、下一步与近期反馈沿 [DES-WR-IA-008](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-008) 消费同源授权投影；`player_gameplay` 是当前世界语义，不代替某个原请求的 receipt。

| 入口或组件 | 消费的既有合同与适用范围 | 当前事实与正式组合接收边界 |
| --- | --- | --- |
| Game HTTP `/v1/game` | [wire](#api-wire)、动态 [context/catalog](#api-context)、[actions](#api-actions)、[原结果](#api-result-feedback)与 §6.3；目标普通客户端闭环按 §4.3 | 当前已实施 GET bootstrap 的 `writes_available=false` 保留；底层原生写能力不使该 HTTP 路由自动可写。目标资源必须实际接通并按声明组合验证后才进入能力清单 |
| 原生 `oasis7_game_client` / Client / Harness SDK | 上文原生任务、物流、建厂/排产切片及 [原操作 port](agent-game-client-boundary.design.md#original-operation-lifecycle-port)；各 prefix/action/outcome 保留各自原件、签名域和关联。query-only 不重投 action；entry/private prepare 的合法精确重放分别沿原政策 | SDK 是能力消费者，Harness 仍拥有全 run slots、预算与 Stop 屏障。已有支持子集、ordinary 签名结果与 formal proof 边界分别保留；共享 SDK 或 `recover --context` 不证明整个 pure_api mode、所有 catalog 动作或真实 Runtime 组合已完成 |
| `oasis7_pure_api_client` TCP/JSON | [实际命令及 Hello](../../../crates/oasis7_client_cli/src/bin/oasis7_pure_api_client.rs)、[构造/输出/terminal matcher](../../../crates/oasis7_client_cli/src/bin/oasis7_pure_api_client/support.rs)，按下表接原协议 | 当前输出 `hello_ack/responses/latest_snapshot/player_gameplay`，Hello 只声明 `canonical_agent_chat_v1`。命令存在和收到某类 ACK 不能代签全部结果关联、恢复与 mode 证据；CLI 缺某个包装也不等于底层协议缺失 |
| 声明采用的 WebSocket/MCP 或其他包装 | 只翻译同一已支持 API 的参数、当前身份、原操作关联和结构化结果；沿 §4.3 核动态目录与真实 route | 包装不得补造授权、隐藏 unavailable、调用 operator 入口或另立事实账；未声明采用的包装不因此成为强制交付项 |

**逐命令接收。** 下表既规定适配器应如何消费原合同，也记录旧 CLI 的固定基线边界；缺接线属于实施差距，不据此重做正确协议。Gameplay、chat 与 signed Prompt 回包沿 [请求关联合同](../viewer/viewer-control-plane-split-live-playback.design.md#signed-request-response-correlation)核对原主体、动作/目标、`request_auth_nonce` 与当前连接/scope；字段本身不是授权，其他协议仍用各自原关联。各类状态保留原含义，不把所有 ACK 统一转换成世界成功。

| 操作组 | 原请求与结果关联 | 恢复与下一步 | 固定基线消费者边界 |
| --- | --- | --- | --- |
| `keygen`；`snapshot` / `--player-gameplay-only` | keygen 仅本地密钥；快照由 `RequestSnapshot` 读取当前授权投影，带原来源与 freshness | 合法重读可更新当前观察；缺来源或权限则保持不可读，不能由余额、快照或空结果推断某个写请求未发生 | 不把本地生成、连通或 snapshot/step smoke 当正式游玩或原操作恢复 |
| `step` / `play` / `pause` | Live 调度控制沿 [live 状态观察](../viewer/viewer-control-plane-split-live-playback.design.md#live-control-state-design)；Step 只由相同 `request_id` 的 `ControlCompletionAck` 收口 | 断连后读取实际调度状态；没有该原协议的可恢复控制结果时保留未知，不能重发 Step 猜结果。控制效果与 Agent/生产结果分别判定 | Step 已匹配 ID；Play/Pause 仅收集响应至超时/EOF，收集结束不表示控制完成。live、playback/debug 与 operator 权限不因 CLI 可发送而合并 |
| canonical `chat` / `chat-retry` | [专用消费者](../../../crates/oasis7_client_cli/src/bin/oasis7_pure_api_client/canonical_chat.rs)保留原签名、endpoint/world/fence，核 Agent/player/intent tick/sequence/nonce；只有原协议要求的 intent ID 与 accepted event sequence 齐备才收口 | [原件存储](../../../crates/oasis7_client_cli/src/bin/oasis7_pure_api_client/canonical_chat_pending.rs)在发送前持久化，按 canonical chat 原合同精确重送；确认结果后，输出与可选快照仍失败时保留原件及诊断 | 该专用重试不适用于 legacy chat 或其他命令；accepted/blocked intent receipt 不证明后续业务完成 |
| `gameplay-action` | 原 `GameplayActionRequest` 的 player、actor、action、target、签名 nonce 固定；提交 disposition 与领域结果分别读；[原请求查询](../viewer/viewer-control-plane-split-live-playback.design.md#gameplay-original-result-lookup)沿同一原 payload/correlation | 仅在协商 `gameplay_result_lookup_v1`、当前 socket 读取身份及 authority 成立时发送 `LookupGameplayAction`；查询零业务 submit。unknown/history_unavailable/unavailable/失权保留原件，不换 nonce、不用新报价或当前快照代判未发生 | 服务端 [lookup](../../../crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/gameplay_result_lookup.rs)已存在；旧 CLI 尚未协商/包装或持久恢复它，terminal matcher 只按响应类型。CLI 的 actor 当前固定为空，因此不能宣称已支持必须带 actor 的 `claim_agent` / `release_agent_claim` |
| `prompt-preview/apply/rollback` | 沿 [Prompt request identity](../viewer/viewer-control-plane-split-live-playback.prd.md#prompt-control-request-identity)与 [application scope](../viewer/viewer-control-plane-split-live-playback.prd.md#prompt-control-application-scope)核请求、nonce、authority/session/binding epoch、版本及原操作；preview 与 applied 分开 | enhanced 结果须已协商 `prompt_control_result_v1` 并满足原合同；同 instance 的 same-key retry 只沿原有界 ledger 返回原结果。缓存丢失、instance/epoch 变化或无法关联时只读当前允许状态并说明原结果未知，不新造跨实例 durable replay；新意图须由当前有权主体明确决定 | CLI 的 preview、apply、rollback 均使用当前 authority 的注册回执文件与显式请求 ID、预期版本。preview 只接受身份匹配、零变更且无应用、持久化或同步作用域的预览回执。未协商时 CLI 拒绝发送，外部调用方仍遵循原只读预览合同。未建立跨进程原件存储或跨实例结果恢复 |
| `agency-control` | 沿 [typed 协议](../../../crates/oasis7_proto/src/agency_control.rs)保留 request ID、player/Agent/world/reorg、原签名和各 command 的 correction/grant/revision/control/intent 身份；install/revoke 用 [delegation 结果与 profile](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#owner-delegation-result-replay-contract)，其余沿原 Inspect、[纠正](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-007)及[在途控制](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-012) | 返回须归属原 request；Inspect、纠正、delegation 和在途 override/interrupt 分别按既有当前授权与原命令幂等语义核对。未知不编辑原 JSON 或提升权限，原协议不提供回查时保持受阻 | CLI 原样发送 tagged JSON 并核 response frame，未自行管理持久原件或核 echoed request ID；底层既有幂等不因此消失，local/signed-runtime/chain-linked 的可用 command 差异继续保留 |
| `register-session` / `reconnect-sync` / `rotate-session` / `revoke-session` | 沿 [Recovery 路由及会话主责](../../../crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/recovery.rs)核原 command、player/key/Agent、授权及返回的实际会话状态；不只凭 Recovery ACK 的类型完成原请求 | 注册/轮换/撤销是各自受权变更；ReconnectSync 是同步读取，不能因声明 player ID 获得原结果读权。使用各原协议允许的核对路径；不可确认时保留原请求和身份阻塞，不自动再注册、轮换或 force-rebind | 当前 CLI 使用通用 Recovery matcher，没有覆盖所有嵌套 Recovery 命令；signed registration 建立读取身份与 asserted reconnect 清除该身份的边界仍按原结果查询合同 |

CLI 操作时，先用同一个 `--addr` 和签名密钥执行 `register-session --player-id <id> --requested-agent-id <id> --private-key-hex <hex> > session.json`。在 `prompt-apply` 或 `prompt-rollback` 中直接传入 `--session-receipt-file session.json --request-id <id> --expected-version <n>`。Hosted 注册使用 `--registration-grant-file`，每种写入使用对应操作的发行方原始 JSON `--strong-auth-grant-file`。旧 CLI 捕获的注册文件不含 authority epoch，需要重新获取当前回执。同 authority 内重试使用相同请求 ID 和参数；收到失权、authority 变化或无法关联回执时，先核实当前获准读取的状态。

协议中的只读观察、已有 Quote/Preflight、玩家行动、Live/Playback 控制及 operator/governance 恢复按 [全入口预检适用性](../viewer/viewer-control-plane-split-live-playback.design.md#preflight-family-applicability)分类。已有预检才消费其实际条件和来源；预览不预留世界资源，Prompt/SafeAlternative 自身合法控制记录仍沿原合同。`ReevaluateRollbackReadiness` 等运维恢复不能成为玩家缺能力时的后备动作。此映射不要求为每个协议变体新增 CLI flag，也不要求所有行动增加 preflight。

**失败后的消费顺序。** 前置、模型/provider 初始化、schema/协商能力或 backend 缺失时，输出当前模式/阶段、主要 blocker 与该入口真实支持的配置修复、重新验证、等待、选择已支持入口或安全返回；没有可执行恢复就明确受阻。模型/provider 失败只阻断实际依赖它的组合；普通 HTTP 客户端无模型的协议闭环及已有合法读/动作能力分别保留，不要求启动内置模型或旧 Provider。缺正式玩法所需 LLM 的 observer/debug 路径也不自动替换成可玩。切换入口不改变原操作身份或消除未知：先在当前合法读权下核原件，再按其原政策继续。已派发但未确认、原件缺失/损坏、历史不可用或读权限失效时保留最后已验证关联，停止依赖该未知结果的新副作用；不得补签原件、把查询失败显示为业务拒绝或用轮询次数宣布失败。允许的只读核对与修复不恢复旧写权，失权后不继续展示缓存私有正文。

接收使用[逐入口验证方法](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-primary-entry-validation)；缺可执行消费者或故障注入的格记录 blocked/not_run。普通 CI、同候选原协议核对和真实 Runtime/玩家经历分别取证，原首次注册、阶段与发行前置保持不变。

<a id="api-independent-entry-continuation"></a>
#### 4.4.1 同身份独立入口的正常读写与原请求接续

Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；承接 [REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) / [AC-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#ac-entry-free-001)。本节接收 [Hosted 便利入口 profile](../../readme/governance/player-support-and-service-lifecycle.design.md#support-service-profile-policy)的正常独立通路；核对基线为 2026-11-05、`4912e079baca375637fdd4eff36be58edec32c42`。新增的是原入口、身份、动作与恢复的组合义务，既有未实施项和发布结论不变。

**固定基础接点。** [身份主责](../../p2p/blockchain/hosted-public-join-key-based-onboarding.design.md#hosted-independent-continuation)保留同 namespace 的 IdentityStore/issuer、同 RP/来源基本 Viewer，以及原身份 HTTPS gateway。原生候选沿现有固定 `/entry/discovery`、`/participant/authorize|submit|lookup|owner-view|starter-eligibility`、`/entry-owner/control` 和 `/entry-executor/control` 接续；网关继续只连接已配置且校验服务公钥/world 的 literal-loopback WorldService。停止附加部署/入口便利不停止这些基础职责；T1/T2 不改账号、world、信任根、原结果或权限。客户端不从便利通知接受任意 endpoint，也不直接暴露私有 WorldService 监听。

原仅 Passkey 玩家保留免费 Viewer 的原合法操作链。原生候选使用原同账号绑定/登录方式及分别持有的 owner/executor 证明；原生登录成功不产生这些世界证明。agent 与 viewer owner 对各自实际入口按 §4.4 声明能力、模式和适配版本；实现接点缺失时保留该入口缺项，由基本 Viewer 继续承担其已采纳正常范围，不能强迫玩家新开户或启用未发布 P1。

| 接续阶段 | 实际消费者与原 authority | 必须成立的结果 |
| --- | --- | --- |
| 同主体进入 | 基本 Viewer 的 `/session`、原 join/控制；或可信 SDK 的身份登录、discovery、participant owner-view。沿原准入和首次角色合同核 service/environment/account/world/genesis 与原 player/Agent | 恢复已存在的映射、task/控制和当前资格；另一入口或关闭新注册不产生第二个主体、starter 或 owner。确无角色者仍执行原合法首次入场。 |
| 先核旧请求与当前目标 | 原受保护 capsule/SDK outbox、原 operation port、当前任务/目标与授权观察；正文与 fence 仍由原协作 authority 验证 | 已确认结果保持原归属；未知请求按原件查询。不存在必须先续购便利服务才能查询原结果的附加权限条件；读权仍须当前有效。 |
| 正常合法写入 | Viewer 原动作消费者，或已采纳 native gateway/SDK 的 task、`native_executor_v1` context 与实际动作。依当前路线发现并消费移动、转运、建厂/排产等必要能力，owner 与 executor 分权、资源和预算逐次重验 | 在所采纳的 `starter-industrial-smelter-to-assembler-v1 / production_only` 组合中实际推进所需生产步骤；能力缺失不删去必需步骤，便利状态不预造资源、续 grant、重置预算或替 owner 批准。 |
| 领域结果与后续读取 | 原签名 payload/correlation、canonical receipt、反馈 lineage 与生产结果消费者 | received、任务/认知 committed、RecipeStarted 与实际 RecipeCompleted/产物分开核对；不能用一次 GET、排产 accepted 或库存差值代替关联成果。 |
| 离开与重入 | 同身份当前认证、原角色/task 查询、受权历史读取和原结果恢复；需要改变执行方时由当前 owner 使用原控制合同 | 关闭观察不自动停止或续期执行；实际执行进程停止与世界在途效果分别呈现。显式替换执行方不遗忘旧请求，新执行方只在原未知已核对及当前完整授权成立后开始新意图。 |

本 profile 采用[用户侧原件保管](../../p2p/blockchain/hosted-public-join-key-based-onboarding.design.md#hosted-independent-request-recovery)：浏览器同 origin/tab capsule 与玩家设备上原 SDK 客户端持有的受保护 operation cache 各沿原域使用，不新增跨客户端凭证包；远程托管 executor 独占原件且缺该既有恢复路径的组合不在本次接收范围，原历史义务保留。native 原结果按原 payload/correlation lookup；撤销或暂停 executor 后，已合法取得原件的当前 canonical owner 可用 `LookupExecutor`，仍核历史 signer/binding 和当前完整 task fence，不重新启用 executor 或自动解密其私有 outbox。原件不可得、scope/权限不符或历史缺失分别记录恢复缺口，不能补签原件或重新入场猜结果；只有原领域明文允许的 exact replay 才能重送。

所需 Runtime/模型 profile 继续按 §4.3 单独采用，Provider 故障不能自动切换 mode 或授权定义。`/v1/game` GET bootstrap 的 `writes_available=false`、旧 CLI 的 actor/协商/持久恢复缺项、原生/机器入口默认关闭、正式网络 policy 与 P1 条件全部保留；底层原生能力不升级这些消费者。原身份 authority、固定 gateway 或 WorldService 真正不可达时按原新鲜度和恢复边界受阻，这类样本不完成本节正常义务。接收方法为 [AI01–AI07](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-independent-entry-validation)，连用身份侧 HI01–HI05；没有真实消费者的格保持未实施/未执行。

## 5. 关键运行流程

### 机器身份与受保护入场接续

Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；O7-REQ-d30925fe-d798-4056-9641-062255931a61。

[身份主责](../../p2p/blockchain/hosted-public-join-key-based-onboarding.design.md#machine-registration)拥有双开关默认关闭的机器注册、独立登录、永久原操作回执与持久配额。账号 receipt 不创建 session、Agent 或 grant。Unix SDK 将 login、owner、executor 分别保存在不同用途的 Argon2id/XChaCha vault；原正文、签名、nonce、correlation 先落受保护 outbox，再查询/发送。

身份 HTTPS 服务在既有 Origin/CSRF/session 校验后提供固定 `/entry/discovery`、`/participant/authorize|submit|lookup|owner-view|starter-eligibility`、`/entry-owner/control`、`/entry-executor/control`。只转发配置固定的 literal-loopback world service，核对固定服务公钥与 typed 请求/响应签名；私有 goal/context 正文不经过公开世界历史。公开正文上限 64 KiB，executor 响应上限 4 MiB；上游错误只保留列举的只读 drift，不把错误包装成签名成功。账号持久配额及脱敏审计在请求前执行，资源配额在 canonical actor 校验后执行。阻塞读取后、敏感投递前和回包后重新校验 session，独立进程撤销不得被缓存覆盖。

世界准入依赖 journaled participant policy，未配置时拒绝新注册。客户端接入协议与 policy 的管理授权来源分离：官方与外部客户端均走相同身份、角色、owner/executor、任务和回执规则；客户端不建立治理历史。正式网络由已批准 proposal manifest 明确承诺 policy 与 issuer-signed migration manifest 的摘要；DevLocal 由显式本地 operator 上下文验证独立用途签名并记录独立来源历史，不伪造治理证明。迁移完整性依赖授权 issuer 清单和相应管理来源的授权，不由链状态推断外部账号库。Host 在恢复/重放之前固定安全上下文，拒绝在正式网络或 hardened 配置下使用本地管理历史。稳定唯一性为 service/environment/account/world/genesis；instance epoch、branch 和 reorg 是新鲜度边界，不能产生第二个 Agent。已授权历史 epoch 的原请求可用当前准入继续或查询；关闭新注册保留旧身份认证和原结果。具体绑定、原子事件及迁移见[首次角色主责](../../game/gameplay/gameplay-agent-claim-economy-contract.design.md#des-claim-entry-001)。

owner gateway 仅接受明确的 task、goal、delegation、executor bind/stop/revoke 和独立 starter claim。普通 executor 只可读取合法资源、准备上下文、提交当前完整 task fence 的认知/scheduler 原生请求。历史 lookup 使用当前 session/delegation/完整 fence 作为外层读授权，仍按原正文与原 correlation 查询；换钥后的当前 delegate 可携带严格验签的旧 executor 原件对账，不能借旧 fence 新写入。停止或撤销后，显式 owner `LookupExecutor` 以当前 canonical owner 与完整 task fence 只读查询原结果，允许 task 为 Suspended，不要求重新启用 executor；原 signer 必须匹配历史 executor binding/generation，且稳定 owner/资源身份一致。不共享或自动解密旧 executor 私有 outbox，也不开放旧 Context。owner key 不能作为 delegate；同 Runtime 可复用同一稳定账号登录身份；账号级撤销按其全局范围生效，委托撤销仍按资源裁决。不同资源的 executor 密钥、任务状态、目标、预算和私有上下文不共用。

启用由部署配置分别控制 `OASIS7_HOSTED_PARTICIPANT_ENTRY_ENABLED`、`OASIS7_HOSTED_OWNER_CONTROL_ENABLED`、`OASIS7_HOSTED_EXECUTOR_CONTROL_ENABLED`（开发/未配置环境默认关闭以防误暴露，开放普通玩家注册的世界部署则与 `OASIS7_HOSTED_MACHINE_REGISTRATION_ENABLED=1` 对等开启，使外部 Agent 与人类玩家共享同一套服务端自动化准入策略、速率/配额与紧急暂停开关，而不附加逐账号人工审批）。可信 world 配置 `OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST` 含 endpoint/service_public_key/world；issuer 私钥只由 `OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY` 的受控服务环境提供，不进入客户端或模型。启用入口仍需有效的 canonical policy 和既有部署授权；代码存在不代表已开放。discovery 返回实际阶段开关、信任绑定参数、policy 和 Runtime profiles；没有验收 profile 时保持 `complete_cold_entry=false`。

[客户端控制参考](../../../skills/oasis7-play/references/identity-entry.md)说明显式阶段命令、自有主体零干预入场与人类委托模式下模型只见 socket 的本地 broker 隔离边界。固定 profile/hash 只限定可信构建材料与工具边界，不证明实际 Runtime 沙箱或费用硬上限。Game HTTP 只读 bootstrap 的 `writes_available=false` 继续有效，不能因新入口存在而宣称该旧路由支持公开写入。OpenClaw/Codex 的实际零干预冷入场、首局成果与重启恢复必须分别验收。

<a id="api-auth"></a>
### 5.1 连接、配对和最小授权

玩家继续使用现有 hosted account / player session / device proof，控制权取自 Runtime 的实际 Agent 所有权与有效委托；不另发“公开用户 ID 即 bearer”凭证。

执行他人委托的外部执行器首次连接采用显式设备配对：生成本地设备公钥，申请一次性 pairing；玩家在可信 Web/桌面会话核对该设备、世界、Agent、有效期与 requested scopes 并批准。配对码只是定位待批申请，不是最终权限。服务验证设备私钥持有证明后，交付短期 opaque access token 与轮换 refresh credential；refresh 权限始终不超过原配对范围。

默认 executor 只有 `world:observe / capability:read / context:read / action:submit / receipt:read / task:read / task:report / message:write / approval:request`；没有 `goal:write / approval:decide / executor:replace / grant:write`。owner 的任务写入和审批使用独立 owner 控制会话及适用强认证；人类玩家入口与合法机器主体入口使用同一资源权限检查，后者见下节。模型 API key、支付路由、Skill 文本和自报 Agent ID 均不能兑换游戏身份。

认证与世界授权分层：入口验证 token/device/session，Runtime 再验证 world、Agent、task、当前 executor epoch、goal revision、grant revision 与剩余额度。撤销或替换执行方不依赖 token 自然到期。无权读取返回不泄露对象存在性的错误；先校验权限，再返回版本冲突或最新值。

<a id="cognition-material-source-authority"></a>
#### Cognition authority for material sources

Trace refs: O7-REQ-d30925fe-d798-4056-9641-062255931a61; O7-REQ-7d6cef7f-9419-49ed-b445-663382383458. This specializes [resource ownership and delegation](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-002) and [server-side safety](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-013); the product requirements already prohibit obtaining another resource's authority through connection identity.

An authenticated cognition signature establishes the acting Agent, not permission to debit every material ledger. The existing Runtime delegation decision validates `TransferMaterial.from_ledger` before its no-native-grant compatibility return and again before releasing a new effect. The same rule applies to legacy/dev-local no-task cognition and task-bound cognition; a task fence and an electricity grant do not grant material ownership. Existing stricter grant-bound Agent-source restrictions remain.

| Source ledger | Existing canonical authority required for cognition |
| --- | --- |
| `agent:A` | The acting Agent is A. Another Agent remains a separate resource even if its owner key is shared. |
| `site:S` | Current registered `FactorySiteAuthorityV1` names the acting Agent as `owner_agent_id`. Its builder-access `authorized_agent_ids` do not authorize material withdrawal. Construction `active`/`chunk_ready` flags do not remove the recorded owner's material rights. |
| `factory:F` | The current factory exists and names the acting Agent as `builder_agent_id`. |
| `world`, unknown or missing authority | Reject; no ownership or material-withdrawal delegation is inferred. |

Destination credit does not confer source permission. Rejection occurs before material debit, destination credit, transit reservation, business receipt or budget spend; existing denial audit is permitted. Fresh authority is rechecked for new effects, while exact authenticated recovery returns the original result without repeating the transfer. No new grant registry, ownership DTO, reducer restriction or raw trusted-host permission system is introduced. Trusted raw action/reducer and administrative fixture APIs retain their existing contracts and are not authenticated player entrypoints.

Verify with generated test identities in an isolated World: a real owner-signed no-task request A transferring B's positive balance to A must fail at source authorization, while own-Agent and registered-site-owner cases transfer once and survive exact retry/recovery. Separately record earlier strict-formal step and task-fence rejection; those outcomes do not prove the source guard ran. Native-grant cases retain both source and electricity checks. A legacy fixture is not proof that strict formal production execution can reach the transfer.

<a id="api-autonomous-entry"></a>
### 5.1.1 目标补充：合法机器主体的冷入场 bootstrap

Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；承接 [REQ-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-018) / [AC-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-018)。本节定义完整冷入场组合（含开放注册世界内外部 Agent 零额外人工干预的自有主体自主入场，以及人类本机受控委托冷入场）；分阶段 SDK 已有基础实现，零人工干预自有主体编排与部署运营对等开放按本节补齐。代码、公开配置与真实 Runtime 验收分别判定，不改变私有 loopback、`import_only` 或 prepared-world 的权限边界。

**身份与 authority。** 稳定参与主体（账号及其有效凭据）不是世界内 Agent，也不是 executor 实例；三者不是新增经济角色。身份 authority 负责账号/凭据挑战与撤销，admission authority 负责世界准入/配额，现有注册/绑定 authority 负责 canonical 主体到 Agent 关系，世界 Runtime 继续拥有 owner、delegation、task、goal、fence 和 receipt。Game API/SDK 只编排并验证各阶段回执，不建立一份可覆盖它们的 bootstrap 权限账本。

| 阶段 | 目标接口/结果语义 | 生效与失败边界 |
| --- | --- | --- |
| 可信发现 | 由受信 HTTPS 发行入口发现 API major/schema、身份服务与世界信任绑定（`service_id`、`environment_id`、`instance_epoch`、`world`、`world_service_public_key`）、可用注册方式、准入规则及入口能力 | 公共 discovery 不需要已有 Agent；自有零干预模式在首次初始化空本地目录时按受信 HTTPS discovery 不可变钉死（TOFU pin，亦支持显式 pin 覆盖），后续运行若发现世界/服务公钥静默变化立即 fail-closed，不接受未受信重定向或泄露凭据；capability 未启用则明确 unavailable。 |
| 注册/登录 | 复用身份服务的 register/login challenge、finish、原 operation 查询；机器 profile 扩展[原生凭据合同](../../p2p/blockchain/hosted-public-join-key-based-onboarding.design.md#native)，使用本地受保护密钥与 purpose 限定的 PoP | 挑战绑定身份服务、环境/audience、用途、账号上下文（适用时）、公钥、原 operation、nonce 与有效期，原子消费。原生 register 使用独立机器注册挑战，不把 import_only login/bind 当注册。开放注册世界遵循服务端自动化反滥用、注册开关与持久配额，不强加额外逐账号人工确认停点。 |
| 世界准入 | 认证后的主体请求目标世界准入，返回有期限和范围的 admission 引用或明确拒绝 | 账号登录成功不占用或证明世界资格；world/chain/genesis、branch/身份版本与准入依据分别验证。不满足自动化准入策略、配额或容量时直接返回权威拒绝原因，不创建可控半成品。 |
| 自身 Agent | 沿[逐账号注册/绑定](../../game/gameplay/gameplay-agent-claim-economy-contract.design.md#des-claim-entry-001)查询/恢复原绑定，合法新主体才执行正常首次注册/绑定 | 同主体/世界并发唯一性、原注册 operation 与 canonical 归属在现有可恢复提交边界确认；不重建世界，不使用全局 starter ID，也不将初始绑定替换为额外经济 ClaimAgent。 |
| owner 与 starter | 回读当前 identity generation、owner 来源和必要 starter eligibility/receipt；资源帮助与经济 claim 仍走各自主责 | 绑定或 hosted session ACK 不是 canonical owner。当前 owner 依赖的 journaled identity/claim 及 starter 来源必须成立；[窄 eligibility 读权](../../game/gameplay/gameplay-agent-claim-economy-contract.design.md#des-claim-chat-005)不授予私有 goal/grant 权。未知事实保持 unavailable/blocked，正余额不跳过独立 owner 前提。 |
| task / goal / executor | 有权主体创建或恢复同一 task、发布（并在自有主体后续游玩中按需更新）自身目标，以独立 owner 控制凭据登记真实 delegation 并绑定独立 executor；逐项回读 committed receipt | 自动创建 task 是 UX 编排，不是无 task 执行。即便在自有主体零干预模式下，本地仍保持 `Identity / Owner / Executor` 三把不同用途密钥分离：owner key 不直接充当 delegate，日常回合行动走 executor 凭据，自身目标演进显式经自有本地 owner 控制存储提交；人类委托资源则严格禁止 executor 触碰人类 owner 存储。 |
| 游玩与恢复 | 使用既有 context/catalog/action/operation/receipt 和恢复合同 | 首项世界成果由玩法回执确认；未知结果按原 operation 回查，不能靠重新入场、换身份或预置任务规避。 |

**owner 观察与 provider 执行前置分离。** 沿用本节 EXT-018 的阶段权限：新 participant 的 ordinary owner 观察不得要求已存在 provider presenter/session 或 executor。该主体没有任何持久 provider invocation context 时，仅缺省 `agent_context`；canonical owner/chat、可读 task、native delegation、feedback 及各自独立 cognition 观察仍按原 audience 规则生成。严格 provider/context 执行读取仍要求有效 context。已有 provider 记录但 audience/history 不适用，或被选记录的 catalog、session、binding 校验失败时继续拒绝，不把错误当作“未配置”，不安装虚构 provider 授权，也不因 owner 观察成功授予执行权。

**有界 owner 控制观察。** 冷入场只需确认自身 canonical owner、当前 task 和对应 commit，不应传输整份世界公开投影。该读取须使用显式版本化的控制视图，响应大小不随无关 Agent、设施、资源、事件或治理记录增长；不返回目标正文或 executor 私钥。仍核对原 participant、当前 admission、owner PoP、nonce、world/genesis、完整 commit 与交付时 owner 权限，服务签名绑定准确请求和控制响应，客户端独立验证，不把截断的完整视图或未验证 JSON 当作控制事实。既有完整世界读取的响应、签名域和省略字段编码保持兼容；新客户端明确选择控制视图，旧服务或未知版本须安全拒绝，不能静默退回全世界投影或通过放宽传输上限完成入场。回归须在包含超过完整视图传输预算的无关世界数据时，证明自身控制读取仍有界，并覆盖错主体、错 commit、撤权、签名篡改和旧协议兼容。

`ParticipantOwnerViewRequestV1.response_profile` 显式选择 `owner_control_v1`；省略时保持既有完整视图与 `VIEW_JSON_PATH` / 内层 read 请求摘要。控制响应只含 schema/world、真实第二次 pin 的 `ProjectionVersion` 和 logical tick，以及 typed canonical owner fence / 可读 task control。其 projection revision 复用 `request_digest("projection", &compact_view)`，摘要对象明确是该控制视图，不是完整世界投影。服务使用 `PARTICIPANT_OWNER_VIEW_PATH` 对完整 wrapper 请求摘要及 typed 控制响应签名；网关和 SDK 均按所选 profile 核对准确类型、摘要与签名，并重算控制视图 revision。SDK 当前 owner 查询和 owner gateway 的内部预检查都使用该控制 profile；starter eligibility 及原完整读取保留原编码和合同。该控制 profile 只支持 ordinary service；guarded service 或 formal anchor 请求继续拒绝。已签名的控制响应最多 60 KiB，为 identity wrapper 留出空间，继续遵守既有 64 KiB 客户端边界。

**显式 native task context。** Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196。prepare 与 goal-snapshot 的签名请求显式选择 `native_executor_v1`；省略 mode 保持原 provider 合同，不按 provider 错误降级。native schema revision 2 只携带 typed native authority，provider revision 1 保持原 `provider_authority` 字段编码；两者 exactly-one，未知/混合/缺失拒绝。模式与 native 稳定授权 root 进入公共 context identity 和私有 salted commitment，旧 provider 的省略字段不新增 null/discriminator，原 CBOR、签名及 commitment 必须保持一致。

native authority 从同一 committed World 的完整 task/goal/executor fence、当前 signer delegation、capability root 与该 Agent 的真实 native delegation 预算读模型生成，不创建 provider presenter、module grant 或空 module catalog。上下文最大租期仍是 checked(base tick + 16)；独立 signer delegation 没有虚构的 provider 到期。业务 grant 的 scope、revision、有效期及剩余预算由既有 native action admission 在每次 canonical commit 重验。稳定授权摘要绑定 grant 定义与 owner control 定义，不纳入 spent/receipt；动态预算由签名 read commit 固定，合法动作自身扣账不阻止原 outcome 恢复。native 的 `TaskContextIdentityV1.native_authorization_root` 必须与 snapshot 的稳定 root 相等，并进入 executor 签名的 capture/read/action 关联及私有 commitment；prepare 请求显式签 mode，服务端从同一 World 固定 root 并签署 prepared 回包。Runtime 在 prefix/action 和服务读取投递前重算当前 root，owner control 或预算授权定义/revision 改变即使剩余额度充足也拒绝旧 context；spent/receipt 不改变稳定 root、不延长原租期，动作仍逐次核对 live budget。Stop/revoke、fence/授权定义变化仍拒绝旧 context。显式 native 准备同时复用既有 cognition 的 World finality/reorg authority 一致性检查；无 provider 的合法 pending 世界仍可准备，已有全局 authority 与 Runtime binding 矛盾时提前拒绝，不根据 provider 是否存在选路或放松动作校验。native 模式不能执行 module command，provider 分支继续全部原严格能力校验。 历史 `TaskProviderPrefix` / `provider_invocation_commitment` 仅保留 opaque 生命周期关联的兼容名称；native 使用它们不创建 provider invocation 或 module 权限。


**接口和状态最小合同。** discovery 公开实际支持的 entry capabilities 与对应版本化 schema，而不是“注册成功即能玩”的布尔值。bootstrap 编排保存非秘密的阶段、稳定主体引用（认证后）、world binding、Agent/identity generation、原阶段 operation ID/payload digest、权威 receipt 引用及下一步。每项明确 `not_started / pending / confirmed / action_required / blocked / unknown` 的含义；`confirmed` 仅对其所属 authority 成立，不代签后续阶段。开放世界自有主体零干预入场正常全链路连续推进至 `confirmed`（不插入人工确认停点）；`action_required` 仅用于登录 cookie 丢失后的显式同主体 `fresh-login` 对账、受控人类委托流程或需外部主体授权的受限世界。错误须区分准入拒绝/限流、资格缺失、版本不兼容、权限失效、必要外部授权与结果未知。注册前 lookup 以原 ceremony/PoP 授权，不允许按可枚举账号或 operation ID 公共查私有状态；不会仅靠已过期 challenge 重新登录或签发会话。

首次发送任何可能提交的阶段请求前，受保护的客户端/owner 控制面 outbox 必须持久保存可恢复的原 canonical 请求正文、原签名证明、nonce、operation ID、payload digest 与底层 correlation；适用于注册、准入、角色绑定、必要 starter、task、goal、delegation 及 executor 绑定。非秘密进度摘要只保存阶段与引用，完整 outbox 原件、签名证明和认证材料不进入模型上下文；目标正文不进入公开元数据或公共审计，但经当前 audience/fence 验证的有效目标仍按 context 合同交付受权 executor；长期私钥不存入该 outbox。按既有客户端安全存储规则保护原件，只有被授权的恢复用途可读。重启后查询或重放原请求，不重签改变内容/nonce，不借一次性证明重新签发会话；原件遗失时仅用受支持的重新认证和权威回查恢复，不能确认原结果则安全阻塞，不重新注册或创建替代角色。

跨身份与世界阶段不假设一个分布式原子事务。注册已完成但准入失败时保留原账号/回执，后续恢复同一主体；注册/绑定/领取/task/goal/grant 各自在自身 authority 里幂等，任何未知阶段先查询原请求，未确认失败不能换 nonce/ID 重新产生效果。同键异内容拒绝；重启、重放和清缓存不恢复已消费资格。发现凭据撤销、world/history 或 owner 变化时停止受影响的新副作用并按当前权限回查，不把旧 receipt 当新授权。

**DevLocal 运营准备。** 现有世界使用独立的只读采集、身份一致快照与签发装配工具；运营者停止相关 writer、保存原备份，固定真实 world/genesis/branch/reorg、registry 与 legacy owner 摘要，以及同一身份 namespace/epoch 的完整账号/绑定快照。分页、来源或一致性不足时不生成 complete 声明；SQLite 一致快照不冒充其他后端保证。现有世界前态必须来自原启动参数显式指定的 immutable execution records / CAS，并以正常权限感知 canonical restore 校验最高编号记录、snapshot / journal / head proof 和完整预期 CommitRef；只读 inspect-head 在停写窗口复用同 canonical proof reader 得到实际已验证 CommitRef，不生成授权或伪服务签名，在线签名观察仅作独立同世界与不回退下界。world/cache、bridge state、latest pointer 均不能代替当前权威。坏 tail、缺 CAS/proof、错 head 或无编号记录拒绝，不退回旧空缓存。prepare schema2 记录完整 canonical_commit，finalize 在同一停写窗口重 pin 并精确比较；原世界与历史只读，恢复仅在 detached 内存候选。已有主体迁移条目仍要求实际 owner 签名，不能从账号表推导 owner 私钥或用空映射替代未知历史。issuer 对真实 manifest 签名，operator 对安装或更新域签名；装配先在内存候选中完整验证，输出仅为私密授权文件，不持久化世界。安装沿既有 chain 参数进入正常 canonical commit，正式网络不消费本地运营授权。未配置完成的 ECS discovery 保持真实 unavailable；只发布已评审的精确身份网关路径，不公开 WorldService 私有监听。

**公开入口的发布边界。** 不能直接对外暴露现有 private-goal/private-task loopback 监听、operator 私钥或管理 API。公开 bootstrap 与后续 goal/context/action 需要已评审的 TLS、可信服务身份、session/PoP、CSRF/Origin（适用客户端）、最小权限、持久限流/配额、资源上限和撤销重验；私有正文仍通过受保护内容通道交付，不进入 public discovery 或世界公开日志。人类 WebAuthn/导入凭据原有校验不因机器 profile 被放宽；注册协议扩展及凭据保护按身份主责单独实施与验收。未满足时仅公布未启用能力并安全阻塞。

验证分层见 [api-cold-entry](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cold-entry)：普通客户端验证状态/幂等/负例，真实 Runtime 验证完整冷入场；prepared-world 只能证明后半段执行，不能替代本节。

<a id="api-context"></a>
### 5.2 一次可执行的决策上下文

1. **免写锁受权任务观察（不占用活动写 turn）**：执行器完成现有 World Service 委托的签名注册及回读后，可通过签名只读请求读取任务 snapshot，取得当前 executor fence、完整激活目标正文及其 revision/digest、同切点受权观察、能力与读取切点（`CommitRef` / `logical_tick`）；正文必须通过[协作快照合同](../../world-runtime/runtime/player-runtime-collaboration.design.md#6-接口与数据合同)验证。只读读取不提交 `TaskProviderPrefix`、不分配或占用该 Agent 唯一的活动 cognition turn，允许外部 Runtime 在不持有短写租期的状态下完成多轮推理与只读查询。
2. **尽可能晚地申请写 Context（Late Acquisition）与基线核验**：进入实际报价或副作用动作提交前，客户端携带稳定 `client_operation_id` 与模型决策所依据的观察切点/预期 fence 申请写上下文（目标 HTTP `POST .../agents/{agent}/contexts` 或原生私有 prepare + `TaskProviderPrefix`），记录同一已提交 WorldBinding、目标/授权版本及最多 16-tick 有效期（保持既有 TTL/tick/deadline 不放宽），返回不可猜测 `context_id`。若观察基线到写准备切点之间发生目标版本、executor fence、授权定义/余量或影响该业务意图的关键前置漂移，返回结构化 **`replan_required`**，由执行方重读最新状态并重新决策，客户端不得擅自篡改业务参数。
3. 能力目录从 Runtime capability registry、`oasis7_agent_api::world_quote` 权威内置工厂/配方定义及当前主体授权投影。每项包含稳定 action_ref、参数 schema、是否有副作用、前置与不可用原因，区分工具支持、世界规则与当前对象授权；过滤目录不能取代提交时再校验。
4. 客户端可查询更多合法信息；副作用提案携带 context_id 和稳定 client_operation_id。服务端回读上下文，填充而非相信客户端提供的 authority/capability/MVCC 字段，转换为既有 AgentDecisionEnvelope。
5. 一个 Agent 至多一个活动 cognition turn；不同 Agent 可并行。新写 context 不得在旧未知提交未核对时自动开启第二个副作用请求。跨进程已提交 `prefix` 但无任何已创建或 `unknown/pending` `action` 原件且严格超过 `valid_until_tick` 的空过期 turn，由共享客户端按 [DES-AGC-004](agent-game-client-boundary.design.md#des-agc-004) 有界自动收口（确认 `context_expired` committed 后再申请新写 context），不要求外部模型 Prompt 手工编排锁清理；存在未决写原件仍严格阻断。只读 query、有界只读 `wait` 和原结果查询不因等待模型而阻塞。

context 创建也必须携带 client_operation_id；超时重试返回原 context 或明确已过期，不能隐式再分配第二个 turn。除认证配对/兑换使用专用一次性 nonce 外，所有变更类 POST/PUT 都适用稳定操作身份和同键异内容拒绝。

已开启写 Context 后若需要显式放弃轮次，执行器用 outcomes 收口；成功 action 结果、已提交 outcomes 或明确失效才释放活动 turn。有界 `wait` 的唤醒与只读推进轮询遵循客户端有界退避合同，需要持久化唤醒提案时仍经既有 Runtime continuation 校验，不能由 worker 私自推进世界；无回应的轮次到期按 Runtime 规则失效并保留原操作查询。

上下文过期、分支变化、授权撤销、目标版本不符或观察基线漂移时，必须严格区分 **协议原件待恢复（`recovery_required` / `pending`）**、**权威业务拒绝（`rejected`）** 与 **观察漂移重新规划（`replan_required` / `context_stale` / `authority_changed` / `goal_changed`）**。新 Context 不能仅改写旧提案上的版本号；必须使执行器重读并重新作出决策。

<a id="api-actions"></a>
### 5.3 提交、超时与唯一世界效果

幂等键作用域为 `(world_id, agent_id, authenticated_actor_id, operation_kind, client_operation_id)`，不包含可变化的 goal revision 或 executor epoch，以免重连后同一操作变成新键。服务器用版本化 canonical body 计算内容 digest；同键同内容返回既有 operation，同键异内容 `409 idempotency_conflict`，不覆盖历史。

先在权威 ingress journal 持久记录操作关联，再进入既有 admission/commit 流程。`202 pending` 只表示操作已登记；业务拒绝也生成可查询 disposition。仅匹配的 Runtime durable receipt 和有效 finality binding 允许 `committed`。投递超时返回原 operation_id 或由客户端按原 client_operation_id 查询，不能自动生成新键重做。

如果 admission 已成功而 HTTP 回复丢失，重试必须先找到原操作；授权改变后仍先验证当前主体是否允许读取该历史，不能借幂等回放绕过读权限。资源扣减、grant 消费及 effect/receipt 在 Runtime 的同一提交边界处理；入口缓存仅是加速，不能作为去重唯一来源。不同 client_operation_id 的重复业务意图仍需世界规则限制，本设计不声称任意语义操作全局 exactly-once。

<a id="api-result-feedback"></a>
### 5.4 原结果、认知反馈与当前读取权限

Trace refs: O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7, O7-REQ-cb69c2a7-f13a-42ea-a929-214fa7ff9d43。承接 [AC-EXT-005](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-005) 与 [AC-EXT-009](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-009)。API 适配既有 Runtime operation、[反馈映射](../../world-runtime/runtime/agent-cognition-lifecycle.design.md#feedbackenvelope-mapping)和[反馈关联/水位](continuous-agent-harness.prd.md#7-feedback-correlation-与-isolation)，不从 HTTP、模型文本或库存变化合成另一份世界结果。

当前 [VerifiedTaskWorldView](../../../crates/oasis7_game_client/src/verified_task_view.rs) 校验受权反馈身份与 receipt lineage，[原结果客户端](../../../crates/oasis7_game_client/src/device_client_poll.rs)查询原 correlation，[stale 拒绝读取](../../../crates/oasis7_game_client/src/device_client_stale_rejection.rs)核对原 task fence。这些是上述固定基线的复用接点；不是下列完整 Game API 或两个外部 driver 已实施的证明。

1. `GET operations/{id}` 与 `by-client-id` 先执行当前读取授权，再从原 ingress/request、Runtime disposition、receipt/finality 和业务结果生成 §6.3 的 `OperationView`。原 task/goal/executor 身份固定在提交关联中，不能从当前选中 Agent、最新目标或查询者替换。只有 cognition 原件才附其真实 `AuthorizedFeedbackRecord`；记录沿用现有 `FeedbackEnvelopeV1 / original_envelope_digest / receipt_lineage`，完整受信响应验证后才消费，不把脱敏投影重新计算为原 envelope digest。
2. 目标 `OperationView` 的 `feedback` 投影包含 `availability=available|pending|history_unavailable|not_applicable`、原 `task_fence`、原 context/request 关联及可用时的上述记录。available 要求原操作、Agent/session/turn/request/digest、action/receipt lineage 与世界 binding 一致；非 cognition 原件才可 not_applicable。操作 committed 而反馈尚未持久可读时保持 committed + feedback pending，不降为失败，也不伪造 envelope；缺保留材料用 history_unavailable，不将其表示为没有发生。
3. 玩家结果读取与后续认知消费各自成立。Web/native/pure_api 可以展示已确认的原结果及明确业务阶段；adapter 只有在原反馈验真、顺序与当前 audience 合法后，才能按[结果输入接续](external-agent-runtime-adapter.design.md#adapter-result-feedback)交给真实 Runtime。反馈 outbox 已 ACK 只表示其接收合同成立，不能表示模型已经理解、玩家已经看见或后续行动成功。
4. `pending` 只表达权威仍待决；`recovery_required` 是原结果未能确认的 API 恢复状态，不是第五种 canonical Feedback status。Runtime 真实 recovery feedback 仍按原合同为 pending；API 没有该记录时只返回恢复状态，不制造反馈 ID/sequence。终态反馈遵循原 committed/rejected/failed 及 reason，晚到的持久 committed 不能被后来的投影错误覆盖。
5. 预算耗尽、Stop、executor 撤销/到期阻止新受限 action/context 和模型启动，**不以执行资格作为唯一历史读取资格**。当前仍获 `receipt:read` 的主体可以只读核对原件；旧 executor 同时失去读取权时返回不泄露对象存在性的拒绝，保留本地原件定位但不得显示缓存私有正文或继续轮询。合法 owner 使用既有受保护 owner 原结果读取；该路径独立验证当前 canonical owner、原 signer/历史 binding 和资源身份，不重新启用 executor、不共享或自动解密其私有 outbox。若没有可合法交接的原件，说明读取阻塞，不能声称保证读到所有历史。
6. 普通只读限流与新执行预算分开计量；原结果回查不调用模型、不花新的行动额度，也没有无限免费读取承诺。部署为授权原结果 lookup/控制读取保留独立有界队列与配额，优先于新 action 准入；过载返回 429/503 与 `retry_after_ms`，只重试原查询，不生成新 operation。Stop 请求使用其独立控制权限，不能被耗尽的模型/行动预算阻止。

**有界完整性。** 单个反馈沿用原 16 KiB envelope、32 条事件、事件摘要 512 bytes 与 delta 摘要 1024 bytes 上限；超限或不能安全脱敏时只保留可验证身份/状态/原因并标 projection 不可用，不能声称已交付完整结果。通过既有 `queries` 目录提供目标只读 `feedback_history` 查询，用原 Runtime session 与 sequence 范围找回缺口；输入/响应 schema 明确 `world/branch/Agent/audience`、固定读取切点、范围、页上限和下页 cursor。复用[同切点分页规则](../../world-runtime/runtime/player-runtime-collaboration.design.md#collab-snapshot-pages)：一页最多 100 条且不超过 2 MiB，同页/跨页身份去重，末页前不声称范围完整。查询只读取原 feedback history，不另立序列或事实账。原操作仍可逐件 lookup；历史窗口缺失、切点失效、权限/branch 变化或未知 schema 时保留缺口并重新同步，不能跳序或用最新余额补历史。

<a id="api-retry-safety"></a>
### 5.5 并发、限流和未知提交的共同恢复边界

Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458。承接 [AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013)，组合 [认证](#api-auth)、[context](#api-context)、[唯一效果](#api-actions)及 §6.3。多连接共享同一主体/Agent 的并发和累计授权额度；限流不按连接重置，一 Agent 的活动 turn 也不能靠另一 token/context 绕过。入口拒绝与 Runtime 最终提交重验分别执行，缓存 allow 不代替当前 grant/owner/goal/fence。

| 可观察结果 | 安全下一步与禁止推论 |
| --- | --- |
| 401/403 或读取 authority 不可确认 | 先恢复合法身份/权限；不泄露私有操作存在性，不自动重放写入或换 actor |
| 409 同键异内容、context/goal/fence 漂移 | 保留原件；核原结果和当前上下文后，由仍有权主体明确作出新的决策；不编辑原签名/nonce |
| 429/503、连接超时、回复丢失 | 读请求按有限退避查询原件；写请求先按原键 lookup，不能从网络错误推断未登记/未生效；只有 §6.3 已核实的原请求安全重投条件才可重送 |
| pending / recovery_required / 历史不可用 | 原请求、预算预留和关联保留；禁止通过新连接、新目标、outcome=abandoned 或换键遗忘未知副作用 |
| 已证终态 | 回读原 disposition、receipt 与实际费用；终态拒绝也不是无条件免费重试，后续新意图重验当前资格 |

准入队列、JSON/响应大小、每身份读并发与每 Agent 活动 turn 采用 §9 的已公布上限；`LimitsV1` 明确读取/新执行配额和 backoff，超限不截断目标或反馈。远程 HTTPS/CORS/CSRF 与 loopback 认证继续按 §8，两种部署分别验收。并发和恢复只保证同一稳定操作身份下的原结果；不同键的重复业务意图仍由玩法规则约束，不能宣传任意语义 exactly-once。

## 6. 接口与数据合同

<a id="api-wire"></a>
### 6.1 统一路由与身份

以下是 revision 1 的**目标合同**，不是现有端点。路径前缀 `/v1/game`；`W=/worlds/{world_id}`、`T=W/tasks/{task_id}`。服务器发布同版本 schema / OpenAPI；所有 owner 与 executor 使用相同资源，但动作权限不同。

| 方法与路径 | 输入 / 输出 | 语义及主责 |
| --- | --- | --- |
| GET `/info` | api major、schema revision、受支持能力与 LimitsV1 | 只描述部署合同，不宣称真实 Runtime 组合已验收 |
| POST `/proofs/prepare` | 固定业务路由、operation ID、正文/context；待签 challenge | 主体证明准备；无世界副作用，签名后在原路由附 actor_proof 重试 |
| POST `/pairings`；POST `/pairings/{id}/approve`；POST `/pairings/{id}/exchange` | 设备公钥、一次性挑战；owner 决定；设备 proof | Auth 主责；批准与兑换分离，返回 token 只发给验证过的设备 |
| POST `/tokens/refresh`；POST `/tokens/revoke` | 轮换 refresh proof / token handle | 撤销可读回，旧 refresh 重放整族失效；不返回原始 secret |
| GET `W/agents`；GET `W/agents/{A}/observation` | 授权过滤的实体/观察及 WorldBinding | ReadPort；不允许 query 参数扩大 audience |
| GET `W/agents/{A}/capabilities`；POST `W/agents/{A}/queries` | 条件化能力目录 / schema-validated query | 只读；查询不产生 world effect |
| POST `W/agents/{A}/contexts` | client_operation_id、task_id、executor fence、expected goal revision、预期观察切点/基线 | Harness 生成 ContextHandle 并消费单 Agent 活动 turn 约束；若观察基线已漂移则不开启写 turn 并以结构化 `replan_required`（`ErrorV1` / 客户端写前预检）拒绝 |
| POST `W/agents/{A}/contexts/{C}/outcomes` | client_operation_id、kind=wait/blocked/abandoned、reason、wake_proposal? | 无动作轮次收口；校验当前 context 后关闭或走既有 Runtime continuation admission，不伪造世界效果 |
| POST `W/agents/{A}/actions`；GET `W/operations/{id}` | context_id、client_operation_id、action_ref、arguments；OperationView | AdmissionPort；待决、结果待恢复确认、拒绝、失败和结算分开 |
| GET `W/operations/by-client-id` | actor-scoped client_operation_id + operation_kind + agent_id | 不确定响应时找回原操作；不能读取他人操作 |
| POST `W/tasks`；GET `T/snapshot` | agent_id / TaskSnapshotV1（含受权 active_goal 正文） | 协作设计拥有任务唯一性、正文验证与一致切点；不能只返回 revision/digest |
| PUT `T/goal`；POST `T/goal-receipts` | expected revision / executor read-adopt report | 保存、激活、读取、采纳、用于决策五类证据分开 |
| POST `T/reports` | 稳定消息 ID、关联版本、source 与有界正文 | 协作主责；汇报不授权、不证明世界效果 |
| POST `T/questions`；POST `T/questions/{Q}/answers` | QuestionWriteV1 的问题/答案分支；QuestionWriteResultV1 | 当前问答双方；答案须先有问题接收报告，原线程只保存一个答案 |
| POST `T/questions/{Q}/receipts`；POST `T/questions/{Q}/close` | 接收/答案处理分支或 owner 关闭分支；QuestionWriteResultV1 | received_reported 与 processed_reported 分开；关闭不伪造接收、回答或处理 |
| GET `T/questions/{Q}`；GET `T/questions/{Q}/operations/{client_operation_id}` | 受权 QuestionThreadV1 / 原私有 QuestionWriteResultV1 | 当前及授权历史读；用于响应丢失和原阶段恢复，不查询新的世界效果 |
| POST `T/approval-requests`；POST `T/approval-requests/{P}/decisions` | 精确方案与范围 / owner 明确决定 | 只申请不自行批准；世界执行仍重验 |
| POST `T/executor-bindings`；POST `T/heartbeats`；POST `T/stop` | 当前绑定 / 诊断心跳 / 撤销后续执行 | 协作主责；状态不是取消既有世界效果 |
| GET `T/events` | cursor、limit、wait_ms | 至少支持有界增量轮询；过期游标必须显式重同步 |
| POST `W/views/query`；GET `W/views/entities/{E}`；GET `W/views/search`；GET `W/views/events` | 视点、尺度、搜索、授权投影与游标 | 世界视图设计主责，不能复用 executor 私有观察给普通 Viewer |

### 6.2 核心 DTO

```text
ContextHandleV1 = {api_revision, context_id, world_binding: RuntimeBindingV1,
  task_id, agent_id, executor_id, executor_epoch, goal_revision,
  grant_revision, capability_digest, request_digest, valid_until_tick,
  observation, capabilities}
ActionSubmissionV1 = {api_revision, client_operation_id, task_id,
  executor_epoch, context_id, action_ref, arguments, actor_proof}
OperationViewV1 = {api_revision, operation_id, client_operation_id,
  status: pending|recovery_required|committed|rejected|failed
    |expired|replan_required|terminated_without_effect, disposition_reason,
  receipt_ref?, world_binding, observed_at,
  retry_advice: lookup_original|wait|none, recovery?: OperationRecoveryV1,
  feedback?: OperationFeedbackV1, intent?: OperationIntentViewV1}
OperationFeedbackV1 = {availability: available|pending|history_unavailable|not_applicable,
  original_task_fence?, original_context_ref?, record?: AuthorizedFeedbackRecord}
OperationRecoveryV1 = {reason, last_known_status: registered|pending,
  reconciliation: queued|running|blocked, last_attempt_at?, next_lookup_after_ms?}
ErrorV1 = {code, message, request_trace_id, operation_id?, retryable,
  retry_after_ms?, refresh: none|context|task_snapshot|reauth}
```

`operation_id`、world/Agent/task/executor ID 是不透明字符串；u64 revision/tick/epoch 在 JSON 使用十进制字符串，避免 JS 精度损失。严格校验请求的未知字段、类型、深度和重复 JSON key；响应可以增添可选字段，未知状态必须阻塞而非默认成功。HTTP 401/403 不作为业务失败的自动重放信号；409 表示版本/幂等冲突，410 表示已退出的协议版本，413/429/503 分别为大小、配额、服务不可用。

完整 WorldBinding/finality、ActionCatalogEntry、请求 digest、反馈和 receipt lineage 复用共享 crate 与 Runtime 合同，不在此另定哈希算法。客户端不能凭 receipt_ref 字符串自证提交成功，必须权威回读。

`OperationFeedbackV1` 是 §5.4 的目标投影，非现有线上 DTO。cognition 原件必须有可核对的原 fence/context 关联；available 必有且只消费匹配的 record，其他 availability 不带伪造 record。目标 schema 对此能力显式协商；不支持的客户端保持反馈未接通，不把字段缺失当 not_applicable。旧客户端的原结果查询不因此获得新权限。原 `AuthorizedFeedbackRecord` 的 delivery_state 表达 Runtime outbox 的状态，不作为外部 Runtime 输入已消费的证据。

<a id="api-operation-recovery"></a>
### 6.3 操作状态、回查和恢复协议

| OperationView / 写前准备状态 | 可依赖事实 | 后续行为 |
| --- | --- | --- |
| pending | 权威登记/受理已确认，仍沿正常处理路径等待结果 | retry_advice=wait；按原 operation 查询，不新建重复行动 |
| recovery_required | 已有操作关联，但因恢复/回读缺口无法证明其执行结果；不是终态失败 | retry_advice=lookup_original，recovery 必填；保留原身份和最后已验证 binding，暂停相关新副作用并对账 |
| committed | 原请求的持久 receipt 与有效 finality binding 已核对 | retry_advice=none；回放同一结果，不再执行 |
| rejected / failed | 权威 disposition 已确认拒绝或终态失败，不是由超时推断 | retry_advice=none；展示真实原因及已产生的费用/预留等结果，不自动换键重做 |
| replan_required（写前基线漂移） | 基础 revision 1 在延迟获取写 Context / 报价准备阶段确认观察切点、goal/grant 或关键前置已漂移，尚未开启写 turn 或提交业务副作用 | refresh=task_snapshot/context，retry_advice=none；重读最新受权状态后交由执行方重新决策，SDK 不自动改写参数（已提交 SR2 intent 的同名 canonical 终态见下表） |

`GET operations/{id}` 和 `by-client-id` 在当前读取获权且操作记录可读时，以 `200 OperationViewV1` 返回 recovery_required；不得伪装成 404、failed 或无区别的 pending。`world_binding` 在该状态是最后已验证的关联，不宣称当前最终性。若连操作记录也无法受信回读，返回 503/明确 error 并保留客户端原键，而非制造终态；401/403 仍先执行且不得泄露操作存在性。传输 ErrorV1 的 retryable 仅是对应请求的恢复建议，绝不授权重建世界意图。

`pending -> recovery_required` 必须留下持久原因与最后已知关联；恢复服务重查原 request/correlation/receipt 和有效世界分支后，才可 `recovery_required -> pending`（确认仍受理待决）或进入上述有证据终态。轮询时间、重试次数或用户停止不能把未知结果改成失败或取消。recovery.reason 有界且脱敏；reconciliation 与 last_attempt_at 表达恢复进展，阻塞时可升级人工诊断但不授予重放权限。终态历史与 reorg/finality 变化仍按既有世界合同处理，不由本地计时器反向改写。

同键重试首先查询既有 operation，返回相同的 recovery 状态或已经核实的新状态；禁止更换 client_operation_id、重新签 nonce、开启新的副作用 context 或靠 outcome=abandoned 遗忘未知操作。只有恢复服务核实底层仍持久保有原身份去重、允许原请求重投时，才可重送原 outbox 内容；否则只回查并保留阻塞。Worker、Web 和 native 将它显示为“结果待恢复确认”，不复用表示普通排队的 pending 或原模型调用的 run_unknown；只读查询、任务沟通和原结果核对仍可按当前权限进行。

<a id="api-intent-results"></a>
#### 通用 pending/lineage 的目标结果映射

Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405, O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6。承接 AC-DWE-002/003，读取 Runtime 的 [原件与持久接收](../../world-runtime/module/module-lifecycle.md#sr2-pending-admission-recovery)、[原子 lineage](../../world-runtime/module/module-lifecycle.md#sr2-lineage-publication) 和唯一 `PendingIntentV1 / IntentDecisionV1` 字段 authority。这里新增的是**尚未实施的 SR2 结果适配**；上文当前 bootstrap、native task、cognition、Gameplay、Chat、Prompt 及控制操作继续各自的原 wire、五态 registry、proof 和恢复合同，不因同名状态自动转换为 SR2。

§6.2 的 `intent` 关联投影、新增 `expired / terminated_without_effect` 状态及 SR2 已提交 intent 的 canonical `IntentDecisionV1.disposition=replan_required` 映射只属于这个目标扩展（基础 revision 1 在写前延迟获取 Context 或报价准备阶段因观察基线漂移返回的无副作用 `replan_required` 属于基础合同，不依赖 `sr2_intent_results` 协商）。实际采用 SR2 结果适配必须在 `/info`、同版本 schema 和客户端协商中明确声明 `sr2_intent_results` 能力；未实现不得发布。未协商的客户端查询此类 SR2 结果时，在当前读取鉴权后明确返回能力/协议不支持并保留原查询身份，不能把新态降成旧 `failed/pending/committed`；旧客户端遇未知状态仍阻断。本文不修改现行 API revision、生成 schema 或共享 Rust enum，也不声称当前线上响应已经含有这些字段。

| 受信原来源及必要条件 | SR2 的目标 `OperationView.status` 与关联 | 可执行下一步与不成立的结论 |
| --- | --- | --- |
| 完整持久原件与恢复索引确认尚无效果、无固定 continuation，且无尚待核对的提交窗口 | `pending`；保留原 intent/关系，`retry_advice=wait`，无 execution `receipt_ref` | 查询/等待；受理和持久化不授予资源、完成时间或旧优先级 |
| 已知原 operation，但 decision/提交阶段不能确认，或固定 continuation 尚待原决定恢复 | `recovery_required`；沿原 recovery 原因与最后已验证 binding，`lookup_original` | 只核对原件；缺 proof、超时或查询失败不是无效果终态 |
| `IntentDecisionV1.disposition=committed_effect`，与原 intent/hash、成功 receipt core、detached proof 及原 world/branch 一致 | `committed`；`receipt_ref` 只指向本成员的真实执行结果 | 回读原结果，不再执行。提交的效果仍按业务阶段解释，不推导产物送达或目标完成 |
| canonical `rejected` | `rejected`；保留原 `reason_code`，无 module execution `receipt_ref`，`retry_advice=none` | 阅读真实拒绝；新计划由当前授权另作决定，不自动换键 |
| canonical `expired` | `expired`；原期限/原因可读，无 module execution `receipt_ref`，`none` | 原请求已过期；本地倒计时不生成此结论，也不续期或承诺返还 |
| canonical `replan_required` | `replan_required`；具体不兼容或前置变化原因，无 module execution `receipt_ref`，`none` | 查看当前条件后明确形成新计划；不能自动翻译旧 payload 或替换原请求 |
| canonical `terminated_without_effect` | `terminated_without_effect`；保留具体原因；exclusive loser 有 `winner` 关系，无效果 withdrawal 保留 `predecessor`，均无本成员 execution `receipt_ref` | 显示“本请求无效果终止”与实际关系；不把它说成所有关联请求取消或 winner 已交付业务成果 |

SR2 原 disposition 没有通用 `failed`，因此本适配不会从网络/存储错误合成它；其他原操作合同仍保留自己的 `failed`。所有 canonical 无效果决定先验证其 decision commitment、原 `decision_position` 与适用 profile 的包含依据；不能用本地 audit 行或服务响应签名单独代替最终性，也不能为了填 `receipt_ref` 合成 `ModuleExecutionReceiptV1`。证明暂缺时沿原操作恢复，不改写之前已验证的历史终态；历史不可得与本轮尚未确认分别显示。

目标关系投影如下。它只挑选已验证原记录中的字段，不是新的 signed body、canonical ledger 或 hash 输入；字段类型继续由 Runtime/WASM 原 authority 定义。

```text
OperationIntentViewV1 = {intent_id, request_hash, lineage_id, member_generation,
  relation: original|linked_replacement|withdrawal|independent,
  exclusive_set_id?, predecessor?: RelatedIntentViewV1, winner?: RelatedIntentViewV1}
RelatedIntentViewV1 = {availability: available|not_readable|history_unavailable,
  operation_id?, intent_id?, request_hash?, status?, receipt_ref?}
```

1. 先鉴权当前原 operation 及其元数据，再从原 ingress→admitted intent→decision/receipt 的持久关联生成投影。`operation_id/client_operation_id` 与 intent 的关联来自原接收索引，不能假设两种 ID 相同，也不按当前选中 Agent 或最新 goal 重新绑定。`member_generation` 采用十进制字符串；同 lineage 不自动表示同 exclusive set。
2. 有 predecessor/winner 的原记录必须有对应关系项；不存在关系时才省略。验真同时核前驱的原 domain、同一 lineage 与获准 exclusive set，winner 必须属于该集合；不能借别的合法请求拼接关系。每个关联对象单独执行当前读取授权。`available` 要求原对象身份与受信真实状态均可读，必须包含其 operation/intent/hash/status；只有该对象真实 committed 执行时才附其 `receipt_ref`。API 原 operation 关联缺失不能伪造一个 locator，应保留 `history_unavailable`。已有无效果终态不会因后续关联请求获胜而变成 loser 或新增 winner 关系，重查仍返回原处置。
3. `not_readable` 不带对象 ID/hash、operation、状态、receipt 或私有原因；`history_unavailable` 表示有当前读权但原件/原关联不足，也不冒充不存在或未执行。原操作中已允许披露的关系种类与自身无效果处置可以保留；不得枚举其他成员、数量或通过错误差异泄漏受限对象。关联项不可读不取消原已验证终态，页面提供当前合法原结果核对路径。
4. 读取只给原成员、至多一个直接 predecessor 与一个 winner；不递归展开整个 lineage，沿各自获权 operation 查询有界续读。换身份/分支、读取撤销或旧异步返回时按原 scope/fence 隔离，旧缓存不继续显示私有关系。失去执行权与失去历史读权分别判定。
5. Viewer、pure_api 与 Agent adapter 保留各成员的独立状态与真实下一步。只有原 cognition authority 实际产生了 `AuthorizedFeedbackRecord`，才按 §5.4 交付下一认知输入；SR2 decision/关系投影本身不伪造 feedback、驱动模型重启或赋予新行动权。领域支持撤回/替代时，仍经其原明确动作、当前鉴权和新请求，普通重复 submit 只查原件。

完整世界/持久/顺序判据由 [GWSC PL01–09](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-pending-lineage-combination) 接收；具体消费者按 [api-intent-results](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-intent-results) 验证。设计映射不证明端点、持久接收、真实 Runtime 或 Web/native 已接通。

<a id="api-question-delivery"></a>
### 6.4 私有问答写入、阶段报告与回查

本节承接 AC-COLLAB-004，消费[协作逐条交付](../../world-runtime/runtime/player-runtime-collaboration.design.md#collab-question-delivery)及[未完线程恢复](../../world-runtime/runtime/player-runtime-collaboration.design.md#collab-question-recovery)的唯一状态机。以下仍是完整 Game API 的目标合同，当前 native task-control/private-goal 子集没有因此具备这些端点。`GET T/snapshot` 的四个集合为 pending_question_threads、pending_approvals、unsettled_operation_refs、latest_reports；未完线程包含已回答但未处理的内容，不能降级到 unanswered_questions。

```text
QuestionWriteV1 = {api_revision, client_operation_id, question_id,
  world_binding, expected_task_revision, expected_thread_revision,
  owner_revision, goal_revision, executor_id, executor_epoch, actor_proof,
  payload: QuestionWritePayloadV1}
QuestionWritePayloadV1 = {kind: question, message_id, body, evidence_refs,
                           related_question_id?}
  | {kind: answer, message_id, in_reply_to, body, evidence_refs}
  | {kind: receipt, message_id, stage: received_reported,
       delivery_basis: durable_inbox|volatile_client}
  | {kind: receipt, message_id, stage: processed_reported,
       disposition: viewed|considered|needs_goal_change|needs_authorization|cannot_use,
       summary?, source_ref?}
  | {kind: close, reason}
QuestionWriteResultV1 = {api_revision, client_operation_id, question_id, kind,
  status: persisted|rejected|not_recorded|recovery_required,
  thread_revision?, result_ref?, recorded_event_seq?, reason?,
  retry_advice: lookup_original|retry_same|none}
```

路径和 kind 必须精确匹配。创建问题时客户端固定新的 question_id/message_id，expected_thread_revision="0"；其余写入使用已读线程的版本。所有 revision/epoch/seq 继续用十进制字符串。authenticated actor、owner/executor 角色、收件人、receipt_id、保存时间及结果状态由服务器确定，请求不能自填。answer.in_reply_to 必须是原 question.message_id；报告的 message_id 指向原问题或唯一答案，不能引用其他 task。close.reason 与处理 summary 各至多 1 KiB；完整消息/报告/线程的编码上限由协作合同统一拥有，使用同一实际 UTF-8 JSON 校验。

**权限与顺序。** 新写入复用 message:write 的实际授权范围，再验证当前 task/Agent/branch、owner revision、goal revision、executor id/epoch 和线程 CAS；token 有此 scope 不等于自动成为该条消息接收方。提问者可以是当前 owner 或 executor，回答与接收报告仅允许对应原接收者；答案处理仅允许原提问者，close 仅当前原 owner。owner 的 received_reported 只允许 volatile_client，executor 只允许 durable_inbox；viewed 只接受 owner 的显式操作，不能由默认 executor 工具代做。缺少问题接收报告就提交 answer、缺少答案接收报告就提交 processed_reported，均拒绝，不自动补阶段。processed_reported 不接受 delivery_basis，received_reported 不接受 disposition/summary；未知枚举、混合分支和多余字段拒绝。

每次读写先认证并检查当前对象及历史 audience 资格，再返回原状态、版本或冲突细节；解密前和交付前重验读权。当前读权成立时，可先回放已接受原操作，即使其旧 scope 已失效；只有没有原结果的新写入才进入当前写权限/版本校验，不能让迟到重试新建旧效果。`GET T/questions/{Q}` 返回一个完整的受权线程及其原 scope/status/applicability，响应 no-store；终态历史已按公开保留策略不可用时明确 `410 history_unavailable`，承诺应有的原件缺失则 `503 recovery_required`。两者都不返回伪造空线程，不绕过当前读权。

**原身份与幂等。** 原操作作用域为 world/genesis/branch、task、稳定已认证 actor 与 client_operation_id；规范请求摘要绑定准确路径、kind、question/message、原版本及完整 payload。不同传输或重启不能重签成另一份意图。同键同内容回读原结果，同键异内容返回 operation_conflict；必须在当前读权检查后处理，不能用原键泄露撤权历史。同 task/actor 的 message_id 不得改正文或转用于另一个问题，违者 message_conflict。每个线程问题、唯一答案、两条接收报告、答案处理报告和 owner 关闭分别有自然唯一槽位；换键重复同一阶段不会再创建记录或事件，返回 `409 phase_already_recorded` 和获权的原 result_ref，客户端读取原件核对，不能为每个重试别名积累新 tombstone。不同答案/不同处理内容不覆盖已接受槽位；重新追问或更正使用新关联问题。

`QuestionWriteResultV1` 来自原 Runtime 私有协作操作记录及同一线程提交，不新建网关权限账本，也不放入表示世界最终性的 OperationViewV1。成功写入返回 `201 status=persisted`，原键重放/结果读取返回 `200`；本合同不增加私有待处理队列或在内存接收后返回 202。persisted 必须带 thread_revision、私有 result_ref 和 recorded_event_seq，只证明该条私有记录已持久保存；引用与正文不进公开世界历史，不能填 world receipt/finality。读取原操作的结果还可能明确 rejected 或 recovery_required；已知元数据但原件不可证时回 `200 recovery_required / lookup_original`，连记录都不能可信读取时回 `503 recovery_required`，两者均保留客户端原键。

只有受信完整原操作索引在读取切点确认没有该键时，查询才返回 `200 not_recorded / retry_same`；它不证明网络中绝无原请求在途，只允许在当前写资格仍有效且原身份持久去重保护可验证时重投**完全相同**的原请求。persisted/rejected 使用 none；不存在“超时即 rejected”。客户端不能因 not_recorded 或服务不可用换键。阶段响应丢失先查此原键或原线程已保存报告；确认问题接收后才回答，确认答案接收后才处理。玩家 volatile 窗口关闭导致原键丢失时，不自动重发旧草稿或制造处理报告；先回读原线程，再由新的显式操作与当前 CAS 决定是否仍需写入，原在途请求与新请求仍受相同自然槽位唯一约束。拒绝的新请求无线程、配额或事件副作用；若存在持久拒绝结果，沿原键回读其原因。

| HTTP / code | 可判定条件与调用方动作 |
| --- | --- |
| 400 invalid_question_request | 错路由分支、未知字段/枚举、非法关联或接收/处理字段混用；修正输入，不把它当待决 |
| 401 / 403 | 当前身份、scope、角色、接收者或历史读权不足；不返回对象存在、版本或私有差异 |
| 409 thread_conflict / thread_inapplicable / question_recipient_unavailable | 当前版本已变、原 scope 失效或缺有效接收方；读当前获权状态，不能覆盖或自动重定向旧消息 |
| 409 receipt_precondition_required | 所需前序接收报告未持久确认；回查/完成原接收阶段，不能让 answer 自动代签 |
| 409 operation_conflict / message_conflict / phase_already_recorded | 原键/消息异内容或自然槽位已占；读取原件，保留竞答失败的私有草稿而不覆盖原答案 |
| 413 content_too_large | 完整编码超限；持久接受前拒绝，不截断已接受内容 |
| 429 quota_exceeded / rate_limited | 新问题/申请无槽位，或当前请求速率超限；已有线程的合法答案/报告不重新占槽位，限流不删除其原记录 |
| 503 recovery_required | 私有正文、原操作索引或控制关联无法验证；保持原键与阻塞，不伪完整 snapshot、不制造接收/处理成功 |

问答报告不得混用 goal-receipts、审批 decisions、context outcomes 或 world actions。默认 executor 的受限工具可消费 question/read/answer/message-receipt 的当前范围，owner close 与 owner viewed 仍在原 owner 控制路径。新字段只调整尚未发布的完整草案；现有 SDK/control wire、签名和版本语义不改变，实际公开 schema 若已发布须另做兼容协商。

## 7. 状态、事务与持久化

API 入口无独立世界事务。token/配对的凭据记录由可信身份服务保存；task/goal/grant/fence 由协作权威保存；context/operation/dedup/disposition 由 Runtime/Harness 持久边界保存；渲染缓存随时可重建。各自的状态转换与崩溃恢复不可互相代签。

操作登记与 Runtime admission 跨进程时使用 durable ingress + outbox，不声称网络原子提交：outbox 可能重复，Runtime 按稳定 operation/request identity 去重。恢复扫描 registered/pending/recovery_required 操作；无法证明是否执行时，持久保留 recovery_required 和原 request/correlation，再按 §6.3 查询或在已核实的底层持久去重保护下重投原请求，不盲目再次发送。终态去重索引至少与权威操作历史同寿命；大正文可压缩，但删除键后不得把迟到请求作为新操作重新执行。

## 8. 部署、安全与运行约束

远程必须 HTTPS，CORS 使用部署级 allowlist，禁止携带凭据的 wildcard origin；Cookie 模式校验 CSRF/Origin。外部机器 token 不进入 URL、页面 JS、聊天或诊断包。循环地址也须认证，不能仅凭 loopback 或 `Origin:null` 授权；开发认证豁免不得进入默认发行配置。

入口与 Runtime 通道只接受固定配置的目标与受信调用者，拒绝客户端提供 file path、任意 callback URL 或费用路由作为后端目的地。授权/能力 registry 不可用时停止新写入，保留许可范围内的已确认结果读取。第三方 provider 网关的密钥仅在用户实际 runtime host，不上传到 Game API。

## 9. 质量与容量

以下为拟实施的可配置初始上限，不是当前测量值：JSON body 256 KiB、嵌套深度 16；goal 4 KiB、message/report 各 8 KiB；列表默认 100、最大 200；单响应 2 MiB；每身份并发读取 8、每 Agent 活动 cognition turn 1。`LimitsV1` 发布实际值，超限返回结构化错误，不截断目标、授权或回执。

HTTP 普通请求客户端 deadline 初值 10 秒；事件 long-poll 服务端最多 25 秒、客户端 30 秒。读轮询可退避，写重试必须先核对幂等操作；这些 wall-clock 预算不决定世界 logical tick/finality。容量验收测 P95、错误率、队列长度和 world tick 不被 I/O 阻塞，不为尚无基线的公网写入虚构 SLA。

## 10. 兼容、迁移与回滚

<a id="api-cutover"></a>
新路径只使用 Game API revision 1，不接收旧 Provider wire 作为 alias。自主入场是增量能力，按 discovery 能力协商启用，不用新的全局游玩 mode 替代旧委托流程。先升级身份/绑定 verifier 和兼容读取，再开放机器注册及公开控制通道；关闭新注册仍须支持既有主体登录、原回执查询和安全停止。凭据、任务和权限历史不可通过降级删除或重新生成。实施顺序：接通权威读与鉴权 → context/catalog/operation → 协作与 worker → Viewer/native → 两 Runtime 首局。上线前先验证唯一 writer、持久 replay 与权限负例，随后把推荐 Skill 改指向新路径。

旧 Bridge 允许直接删除，不强制双写或永久兼容层；删除前列清仍在使用的 builtin、mock、运维与独立消费者并各自处置。撤回新入口是禁止新提交、继续查询既有 operation，不是把旧 bridge 静默接管当前 task；新旧存储不能无检查相互降级。schema 不兼容时旧服务拒绝打开新快照，恢复需采用明确的备份/转换方案，世界已提交历史不回滚。

本次在尚未发布的 revision 1 草案中补齐 `recovery_required` 与 `replan_required`；OpenAPI、共享 DTO、Worker 和 Viewer 消费者必须同时识别，旧草案消费者不能把新状态降格为 `pending`/`failed`。由于外部 native task 客户端、服务端与正式 Skill 尚未对外公开发布，收敛期间无需维护新旧草案跨版本兼容矩阵或长期双轨过渡层，直接保证同版构建的客户端、Broker、Harness 与 Skill 发布包一致即可；但既有世界权威状态、`OperationStore` 原件恢复语义及仍有独立消费者的旧 Provider Bridge 边界不得借此削弱。

## 11. 验证设计与可追溯性

普通 CI 补齐 parser、schema、授权、目录执行遍历、outbox/幂等及故障注入；只有真实模型行为、真实 Web/native 与实际部署恢复无法由普通 CI 证明的部分使用专项验证。文档检查不能代签功能完成。

### 11.1 验证映射表

| 上游条款 | 本设计条款 | 独立 obligation 与适用条件 | 准确验证方法与场景 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；[REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) | [独立入口接续](#api-independent-entry-continuation) | 便利停止后同一主体/世界的真实成长写入、领域回执、重入和原请求恢复，权限与基础故障不混判。 | [AI01–AI07](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-independent-entry-validation)，按该方法联用身份判据并对所声明 viewer/pure_api 组合分别执行。 | 同候选实际入口、基础依赖、原身份/请求、业务效果及历史差量；方法待执行。 | 不证明当前部署已开启、完整普通 HTTP 写路由、任意跨站迁移、真实模型/玩家或所有服务退出已通过。 |
| Trace refs: O7-REQ-d30925fe-d798-4056-9641-062255931a61；[AC-EXT-002](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-002) | [api-auth](#api-auth) | 合法绑定、身份隔离与费用路由不能授予游戏权力 | [api-auth](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-auth)；按该场景的候选、环境、故障注入和判据执行 | 对应 source HEAD 的 CI 输出或脱敏实测记录，保留世界回执关联 | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-aad7b341-83b1-4402-8ebc-8540db36ccfb；[AC-EXT-003](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-003) | [api-context](#api-context) | 首局能力目录、参数和实际执行一致 | [api-catalog](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-catalog)；按该场景的候选、环境、故障注入和判据执行 | 对应 source HEAD 的 CI 输出或脱敏实测记录，保留世界回执关联 | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7；[AC-EXT-005](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-005) | [api-actions](#api-actions) | 成功、拒绝、未知结果可恢复且不重复世界效果 | [api-idempotency](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-idempotency)；按该场景的候选、环境、故障注入和判据执行 | 对应 source HEAD 的 CI 输出或脱敏实测记录，保留世界回执关联 | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-7283b901-ea06-49e3-956d-2bad46b6c89d；[AC-EXT-010](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-010) | [api-composition](#api-composition) | 两个真实 Runtime 分别完成首局与组合恢复 | [api-first-session](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-first-session)；按该场景的候选、环境、故障注入和判据执行 | 对应 source HEAD 的 CI 输出或脱敏实测记录，保留世界回执关联 | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b；[AC-EXT-012](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-012) | [api-wire](#api-wire) | 普通客户端不依赖旧 Bridge 完成完整协议闭环 | [api-wire](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-wire)；按该场景的候选、环境、故障注入和判据执行 | 对应 source HEAD 的 CI 输出或脱敏实测记录，保留世界回执关联 | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | [api-auth](#api-auth) | 鉴权、越权、限流与授权撤销在服务端生效 | [api-safety](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-safety)；按该场景的候选、环境、故障注入和判据执行 | 对应 source HEAD 的 CI 输出或脱敏实测记录，保留世界回执关联 | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-68ffc843-8679-4ad9-8cef-10a239a29c73；[AC-EXT-014](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-014) | [api-cutover](#api-cutover) | 关闭旧 Provider Bridge 后新主路径仍可运行 | [api-cutover](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cutover)；按该场景的候选、环境、故障注入和判据执行 | 对应 source HEAD 的 CI 输出或脱敏实测记录，保留世界回执关联 | 不单独证明真实模型、客户端或公开发行就绪 |
| Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；[AC-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-018) | [api-autonomous-entry](#api-autonomous-entry) | 身份/准入/角色/owner/task/executor 各阶段独立确认，未知结果无重复效果 | [api-cold-entry](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cold-entry)；普通客户端与真实 Runtime 分层执行 | 原阶段 operation/receipt、初始预置清单、零人工干预核验（`setup_assisted=false`）及异常恢复停点 | 文档合同与 prepared-world 不证明公开上线或冷入场通过 |
| Trace refs: O7-REQ-2f463269-c3c0-4da1-95f8-90011c35799a；[AC-COLLAB-004](../../product/agents-world-simulation/player-runtime-collaboration.prd.md#ac-collab-004) | [api-question-delivery](#api-question-delivery) | 双向写入角色、先接收再回答/处理、原键回查和具体错误可实施 | [collab-question-delivery](../../testing/manual/external-agent-runtime-contract-validation.manual.md#collab-question-delivery) 的合同/错误/故障窗口用例 | 请求分支、原私有结果、线程版本和拒绝无额外效果 | 不代签已上线端点、真实客户端或世界最终性 |
| Trace refs: O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7；[AC-EXT-005](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-005) | [api-result-feedback](#api-result-feedback) | 原 disposition/feedback/原归属与玩家及下一认知输入分离，缺口不造成功 | [adapter-result-feedback](../../testing/manual/external-agent-runtime-contract-validation.manual.md#adapter-result-feedback)；RF01–RF08：受权原件、序列、完整性及晚到/缺失；真实 Runtime 另验 | 同候选原身份/来源/状态/操作与失败记录；本次静态审读不写运行通过 | 不证明实际 Runtime 接收或模型理解 |
| Trace refs: O7-REQ-cb69c2a7-f13a-42ea-a929-214fa7ff9d43；[AC-EXT-009](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-009) | [api-result-feedback](#api-result-feedback) | 停止新执行后按当前独立读权核原结果，读取有界且不泄露历史 | [adapter-budget](../../testing/manual/external-agent-runtime-contract-validation.manual.md#adapter-budget)；BG04–BG06：预算/执行失权、读权分支、控制限流和原件恢复 | 同候选原身份/来源/状态/操作与失败记录；本次静态审读不写运行通过 | 不授予失权 executor 或缺原件 owner 隐式读取能力 |
| Trace refs: O7-REQ-7283b901-ea06-49e3-956d-2bad46b6c89d；[AC-EXT-010](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-010) | [api-first-session-composition](#api-first-session-composition) | 同一世界/Agent/task 的两 Runtime 首局、blocker、新目标、回访与双类恢复 | [api-first-session](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-first-session)；FS01–FS07：同候选真实 Codex/OpenClaw 各自及所声明入口 | 同候选原身份/来源/状态/操作与失败记录；本次静态审读不写运行通过 | production_only 不代签稳定生产、交付或发行 |
| Trace refs: O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b；[AC-EXT-012](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-012) | [api-first-session-composition](#api-first-session-composition) | 普通 HTTP 的动态目录、参数、真实消费者与完整可恢复首局能力闭环 | [api-wire](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-wire)；普通 HTTP 无模型/旧 Bridge；并按 api-catalog 对照每个所需动作 | 同候选原身份/来源/状态/操作与失败记录；本次静态审读不写运行通过 | 普通客户端不代签真实 Runtime 或图形体验 |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | [api-context](#api-context) | 单 Agent 活动 turn、context 幂等与新目标/授权漂移时重新决策 | [api-safety](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-safety)；多连接同 Agent、原 context 超时/漂移与当前授权竞争 | 同候选原身份/来源/状态/操作与失败记录；本次静态审读不写运行通过 | 只读并发不授予第二副作用 turn |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | [api-actions](#api-actions) | 稳定原键、durable ingress/outbox、同键冲突与唯一世界效果 | [api-idempotency](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-idempotency)；原进程持久故障/重复/未知与恢复，核前后资源和 receipt | 同候选原身份/来源/状态/操作与失败记录；本次静态审读不写运行通过 | 不同键语义重复仍依玩法约束 |
| Trace refs: O7-REQ-7d6cef7f-9419-49ed-b445-663382383458；[AC-EXT-013](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013) | [api-retry-safety](#api-retry-safety) | 错误类别、限流和并发共用当前额度，未知请求不换键 | [api-safety](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-safety)；本地及 HTTPS 远程分别执行错误/并发/权限/配额负例 | 同候选原身份/来源/状态/操作与失败记录；本次静态审读不写运行通过 | HTTPS/普通 CI 不证明业务授权或公开部署 |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405；[AC-DWE-002](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-002) | [通用 intent 结果](#api-intent-results) | 持久 pending/未知与各真实处置、协议未支持分别可判 | [api-intent-results](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-intent-results) IR01–03/06；同候选真实原件和 proof，required 适配/负例，full 逐入口 | 原 intent/decision/查询身份、响应及实际前后效果 | 目标未实施；fixture 不代签持久接收或真实 finality |
| Trace refs: O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[AC-DWE-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-003) | [通用 intent 结果](#api-intent-results) | 原成员、前驱/胜者及无权/缺历史分支独立成立 | [api-intent-results](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-intent-results) IR02–06；接 GWSC PL04–09，双主体、双序和重启 | 来源关联、授权投影、零隐式取消/新增 effect、各消费者原关系 | API 显示不证明 Runtime 原子仲裁或模型理解 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [api-primary-entry-applicability](#api-primary-entry-applicability) | 声明组合的唯一 mode、阶段、能力/消费者及独立证据可核对 | [逐入口验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-primary-entry-validation)：固定候选逐项对照实际路由、协商和原请求；加入 SDK/Hello/另一模式代签及缺能力反例 | 入口/适配、能力与证据对应；实际输出和当前受限范围 | 目录或静态源码不代签完整 pure_api、真实模型/玩家或发行 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [api-primary-entry-applicability](#api-primary-entry-applicability) | 前置与身份失败、原结果未知按各协议保留分类和真实下一步 | [逐入口验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-primary-entry-validation)：原件/响应错配、丢回复、断连/重启、失权/能力缺失、不可查询与跨入口恢复；核 query-only 零业务 submit | 原关联、状态与允许动作；拒绝/未知时的提交次数和读权边界 | 不赋予通用 replay、operator 权限或未实现的 Prompt 持久恢复 |

## 12. 决策、长期风险与未决问题

ADR-GAPI-1：复用既有服务进程和世界权威，增加主动游戏协议，不扩展旧 Provider callback 充当通用 API；代价是需要显式新 schema 与迁移验证，收益是消除调用方向和鉴权混淆。

ADR-GAPI-2：以 at-least-once 投递和持久幂等实现同一 operation 的唯一世界效果；不承诺网络 exactly-once。权威不可达时牺牲新写可用性，不能靠本地缓存放行。

剩余解除项：identity owner 必须证明当前 hosted 认证可签发最小执行凭据；Runtime owner 必须把新 context/operation 扩展接入实际持久 admission 而非仅内存 sidecar。没有这两项，部署保持 read-only/blocked。API major、上限与观测指标变更时由 agent/runtime/QA 复核相应 schema 和回归，不扩大本次产品范围。
