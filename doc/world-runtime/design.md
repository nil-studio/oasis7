# world-runtime 模块设计总览
- 对应需求文档: `doc/world-runtime/prd.md`
- 设计身份与审读基线：`Owner role：runtime_engineer`；审读基线：`3beaf64db62a95c33937aa960ccb7b1793c54ec7`，`2026-12-01`（对应 `#7777` `PR-2.1`）
- 当前任务状态与变更过程：对应 GitHub task issue / Project 与 Git history
- 对应文件级索引: `doc/world-runtime/prd.index.md`

Legacy Scheduler 的纯合同由 `oasis7_agent_api::{legacy_economy, legacy_scheduler}` 与 `oasis7_client_api::legacy_world_service` 唯一发布，Runtime 的历史路径通过 re-export 使用同一声明。共享 quote/request、continuation proposal/resume/status、wake disposition/context 只表达输入和关联；Runtime 继续独占完整 lease/accounting、durable continuation/wake 状态机、admission、receipt/outbox 和恢复。客户端纯签名、digest、correlation 与 canonical result 关联校验不替代当前 World、权限、余额或状态校验。#4879 延续 #4853 的拆分，消息默认值、字段顺序和 canonical signing 输入保持原样。

## 实现边界与共享值所有权
### 状态与服务投影的编译边界
权威执行的数据边界由 `oasis7_world_state` 拥有：`WorldState`、Agent cell、事件/envelope、Snapshot/Journal、catalog/rollback metadata 及其完整持久化值闭包、默认值、纯查询和必要状态变换。该包可以消费已有 API/Proto 合同，但不得依赖 Runtime、Service、Game Client、Simulator、Viewer、Chain host 或 Wasmtime 执行器。基于该数据模型构建的 IWS 稀疏字段/页树家族与 owner closure 读验证归入单向依赖 `oasis7_world_state` 的 `oasis7_world_incremental`（见 [Rust 工程契约 §4.3.2](../engineering/rust-governance/rust-engineering-contracts.design.md#compile-topology-governance) `#8416` / `#8559`），`oasis7_world_state` 不反向依赖它，Snapshot/Journal 具体编解码唯一 owner 保持在 `oasis7_world_state`。Runtime 依赖状态库与 `oasis7_world_incremental`，继续拥有活 World、行动准入、authority/base 检查、外部模块执行、事务发布、快照采集、恢复和 retention 编排。状态投影使用借用和 typed sparse patch/view。仅依赖状态、事件和世界时间且只改变纯字段的准备值及其有限方法可下沉；读取活 World、授权事实、journal、receipt 或整体发布的准备/提交对象留 Runtime，改为持有下层 patch。下层 patch 不是外部提交命令，不能绕过 Runtime 对 event ID、journal、nonce、receipt、queue 和 consensus root 的原子检查。禁止跨包 `include!`、重复类型或整份 World clone 规避归属。`SchedulerWakeV1`、`AgentContinuation` 和 `CognitionLeaseV1` 等持久读取值及其格式/digest 校验可归下层；`CognitionScheduler` 队列选择/容量恢复、`ContinuationTransition` 生命周期策略、`CognitionRecovery` 恢复判定和 cognition 余额/lease 业务引擎留 Runtime，不因纯内存或无活 World 引用而整体下沉。`oasis7_world_projection` 拥有 `WorldServiceProjection`、continuation context 等服务读取 DTO，以及具体投影/response codec 和证明验证适配，依赖状态库、既有 API/Formal Protocol 和 Game Client 的验证核心。Game Client 保持独立读模型，不反向依赖状态/投影库。Service 依赖 Runtime 和投影库；从活 World 认证读者、按 audience 构造与裁剪投影、生成执行许可和发布正式结果仍由 Service 的自由函数或本地 builder 完成。旧类型路径可再导出同一声明，但关联构造 API 必须迁移到 Service owner。状态库集中 Snapshot/Journal 的具体 JSON/CBOR codec 及状态投影 root 编码/哈希；投影库集中完整投影和既有 response envelope 的具体 codec/验证入口，生产消费者调用这些入口。迁移必须保留 compact/pretty JSON、普通/规范 CBOR、字段/tag/default/skip、数字 map key、未知/重复字段处理、错误语义、hash domain 和签名 payload。解码不授予恢复资格，普通视图不替代执行快照；现有 public/owner/delegate/撤销后权限、私有内容白名单及 native/WASM 能力边界保持。这两个边界不保证所有 Runtime 修改均免于重编：状态 schema 或下沉 reducer 改变必须使真实依赖闭包失效。收益用固定工具链、profile、features、jobs、target 和缓存条件的同配置单元/timings 测量；架构成立与跨 run ECS 缓存消费分别验收，不能用普通 CI 或缓存命中代替实际 Cargo Fresh、测试执行与包身份验证。

<a id="host-admission-contract"></a>
### 宿主与业务的接入合同（目标）

Trace refs: O7-REQ-de947843-4659-4468-8dab-919e6b3924e9, O7-REQ-eaf51cf7-40fa-4d38-b771-5653c499ac59

依赖、构建输入与退出规则由 [Rust 工程契约 §4.3.3](../engineering/rust-governance/rust-engineering-contracts.design.md#host-dependency-direction) 维护。
本节定义运行时谁能做决定、何时重新取证，以及新增业务如何验证等价性。
沿用既有协议、权威状态机与恢复合同，下面的输入输出描述进程内可用能力，不新增 wire 字段。

#### 入口与责任

先按副作用选择入口。读请求只获得可交付的结果，命令只产生待准入的意图。
初始化、历史读取与故障恢复各自有独立的资格条件。
同一业务可以跨多个入口复用一个事实查询，各入口继续承担自己的证明义务。

| 入口和调用者 | 宿主固定的事实 | 适配与领域责任 | 终点 |
| --- | --- | --- | --- |
| 玩家通过会话或 HTTP 查询 | 当前读者、授权对象、请求范围和可读版本 | 服务裁剪受众，领域查询提供指定版本的结果 | 校验回包关联后由原入口交付 |
| 正式参与者、设备、注册查询 | 已发布的锚点、注册证据、签名与主体绑定 | 适配器解码操作，按原证明范围取投影或缺席证据 | 返回受限的读结果，缺证时拒绝 |
| 私有任务与离线捕获 | 已签上下文、读取前缀、期限和活性 | 具体端点检查请求形状与结果关联，调用受限查询 | 交付前按原合同复核，禁止用缓存扩大权限 |
| 玩家操作 | 原签名、玩家与公钥、nonce 和来源 | 业务映射形成动作，领域提供主体与资源判定 | 进入原准入队列，结果由既有提交者发布 |
| Agent 与 Provider | 当前会话、受托身份、请求摘要、租约与预算 | 模型只建议意图，已知动作按各自合同解码 | 重新验证当前授权后提交或返回拒绝 |
| 正式所有者或执行者提交 | 参与者观察、任务约束、发布版本与可恢复原件 | 领域判断操作与认领对象的关系 | 原写入口重验并按序入队 |
| 首次创建世界 | 初始化资格、种子、固定内容与来源 | 生成器给出确定的初始内容，权威实现检查不变量 | 经初始化写者一次发布，绑定已有恢复证据 |
| 重放、重启与结果追溯 | 已提交的原件、历史版本、回执、日志和恢复锚点 | 按原定义解码，服务只向获准读者投影 | 恢复既有进度或显式失败，禁止重发首次奖励 |

#### 接口冻结条件

冻结一份调用合同所需的最少信息如下。每项都要能由真实调用方提供并由测试观察。
只传该入口已有的事实。例如公开读取不凭空要求玩家身份，正式恢复也不接受客户端自报的版本。

| 项目 | 提供方 | 消费者与限制 |
| --- | --- | --- |
| 经验证的主体 | 入口验签、服务授权或当前委托检查 | 适配器只能读取已验证的主体和作用域。原请求中的同名字段仍需比对 |
| 版本和证据 | 宿主选择的已提交视图或已发布读取切面 | 查询借用与该版本绑定的必要事实。禁止在同一次计算中自行切换最新状态 |
| 预算和取消 | 请求宿主、会话或调度者 | 提供受限操作与剩余量，重试延续原额度。处理器不能重置期限、补发租约 |
| 查询结果 | 对应领域查询与只读投影 | 业务类型带回原请求所需的关联信息。宿主核实版本、范围及证明 |
| 待准入意图 | 受限的业务转换 | 保留签名覆盖的原始材料和来源。只有权威执行能消费 nonce、扣费与产生事件 |
| 拒绝 | 最先发现错误的责任层 | 区分格式、主体、权限、版本、预算、领域与历史缺失，边缘逐项映射旧错误 |
| 回执 | 原提交和发布链路 | 按原关联、可见范围和证明读取。排队、超时、预览和仅有 nonce 都不能生成成功回执 |

不向适配器暴露可写 World、签名句柄、任意 JSON 执行入口或可另开事务的存储连接。
已有路径必须持有完整世界时，先在持有者内提取只读查询，限定返回值和借用周期。
能够复用已有值时不复制状态。需要跨异步等待时，仅保留原合同允许保存的证据和标识，回来后复核。

#### 一次读取如何交付

1. 入口完成大小、格式与版本检查，按原顺序核对路径、签名域、主体及授权。
   不把未知操作回退到另一类权限更宽的读取。
2. 取本次允许的读版本。若请求带历史前缀、原始上下文或目标对象，核对其与本次读者及范围的关系。
   证据不完整时按原约定拒绝或返回不可用，禁止改查另一主体或更新版本。
3. 端点将具体 DTO 转为查询所需字段，领域实现计算结果，投影只返回允许公开的字段。
   读取缓存以授权范围和版本为限。缓存命中仍执行该入口的活性检查。
4. 验证目标、请求摘要及输出关系。需要交付复核的入口重新获取发布状态并验证前缀、撤销与版本。
   例如私有任务读取在计算后重新检查记录活性和提交标识。正式固定切面则按其自身的发布证明合同核对。
5. 仅由受信入口为符合原响应合同的结果签名或交付。复核失败时丢弃候选结果，按原错误分类返回。
   保留原入口的签名时序。正式任务读取在固定切面构造签名候选，发布守卫通过后才交付。
   私有任务报价在交付复核通过后签名。
   读取与预览均不能预留资产、消耗提交 nonce 或为后续操作开通权限。

#### 一次写入如何完成

1. 模型、浏览器或远端节点提供原请求。沿用入口自身的验签、受众、期限与重放检查次序。
   按动作解析必填字段、整数范围和枚举，拒绝超界输入，保留原始签名材料。
2. 用已验证的主体与已绑定的事实构造待准入意图。动作特有的来源信息由业务转换填入。
   不允许模型提供的身份替换受托主体，不复用另一次预览的授权结论。
3. 宿主沿现有入口核对当前权限、对象、版本、预算与去重条件。领域检查当前状态并执行权威规则。
   当前世界已经前进时，按原语义重新判定或拒绝，禁止直接提交预览结果。
4. 保持原有排序、计量、提交、持久化、发布和回执边界。已有拒绝若会计量或消费 nonce，保留其原有副作用。
   适配失败不能绕过原拒绝路径，新增的比较实现只能读取同一批输入，不能调用第二个写者。
5. 超时、断线或结果未知时，用原身份和关联重新查询或按原件恢复。记录缺失不能由当前世界反推历史成功。
   不凭超时新建一次业务请求，不重复结算或扩展可见范围。

#### 同源事实与有意保留的重复检查

**主体归属。** 采集入口在验证原签名后，以玩家与公钥查询认领集合。
零个匹配与多个匹配分别失败，恰好一个匹配才得到主体。
正式结果从其自身材料核实身份，使用其绑定世界中的同一查询，保持正式结果的错误映射。
两处共用判定函数，不能共享上一次的判定值或绕开回执读者复核。

**解析、预览与执行。** 治理窗口、票重、市场数量和行动强度需要区分三类限制。

- 表示或格式的边界由输入合同定义。缺字段、未知动作与整数溢出在入口拒绝。
- 仅用于产品引导或建议的限制留在对应适配器，明确适用入口，保留原有反馈。
- 由世界决定的限制使用同一领域来源。预览可以在固定版本读取，执行在当前状态重验。
  两条路径的数值恰好相等不足以合并规则，应先证明单位、边界、版本和错误语义都相同。

治理投票预览调用领域查询，Viewer 只转换投影。
市场材料名称、提示及建议动作归展示，库存、成本与交易资格来自领域。
调整提示不修改模型预算、准入逻辑、历史结果和世界状态。

**读写集合。** 正式开局的认领事实可由读写两端共享，各自的允许集合分别冻结。
下表只列任务读取与执行者认知动作的局部认领检查。写端先经 `validate_executor_write` 限定允许的开局动作、转移与排产参数，随后才判断认领关系。其他身份、证明和世界校验仍须通过。

| 输入 | 任务读取 | 执行者提交 |
| --- | --- | --- |
| 未认领 | 依赖认领的工厂和配方读取拒绝 | 仅保留前置合同允许的开局认领分支，禁止由此推导任意写许可 |
| 建厂 | 认领站点、工厂与允许的厂型都匹配 | 对照站点和工厂，继续交给原权威实现检查动作 |
| 物料转移 | 不能从建厂读取推导转移许可 | 目标须是认领站点的账本，其他类型和站点拒绝 |
| 排产 | 核对认领工厂、配方、允许的内容和批次 | 按原条件匹配工厂和配方，保留执行端数量判断 |

工业协议的签名字段、错误和版本由具体适配器维护。
通用分派层不增加厂型或配方分支，不把读取的额外限制复制到另一条提交路径。
协议变化仅在真实使用该版本的端点与消费者间传播。

**初始化与恢复。** 只有新世界创建入口可以选择初始内容。固定版本后生成槽位、物料与能耗配置。
初始化写者验证输入和不变量，检查原有世界与来源绑定，再按原顺序发布工件和回执。
初始化来源可能包含源文件的完整字节。移动代码、格式化或改变包含文件集合都可能改变指纹。
先固定旧样本和生成输入，逐项比较来源、种子、库存、事件与回执。
若来源确实变化，先定义新来源如何验证并验证旧世界重启。不得把新内容标成旧来源。
加入、读取、恢复与重放只能使用既有绑定，不触发再次生成或补发。

#### 新增或修改业务的验收矩阵

| 变化 | 允许的修改点 | 应保持不变 | 同一输入下的正反对照 |
| --- | --- | --- | --- |
| 新行动 | 既有动作合同的扩展点、业务映射、领域处理与外层注册 | 通用提交顺序、权限根、账本提交者、恢复协议 | 合法意图只提交一次，未知动作、错主体和重复请求保留原拒绝语义 |
| 只读查询 | 对应请求响应、受限查询、投影和路由 | 写入能力、执行状态与 nonce | 当前受权读者通过，异主体、撤销、错版本及交付漂移拒绝 |
| 新世界内容 | 版本化内容、生成器、必要的来源绑定与迁移 | 既有世界、恢复原件和启动资格 | 首次生成确定，重复初始化与旧世界重启无新增资产 |
| 投影与提示 | 经裁剪的投影、界面转换和文案 | 权威判定、签名覆盖范围与受众 | 可见事实一致，私有字段不外泄，修改文案不改变事件 |
| 规则参数 | 唯一领域合同或已准入的规则计划 | 宿主预算算法、提交、恢复和通用协议 | 最小、最大、相邻越界及版本切换逐个回放，比较计量和最终结果 |
| 核心机制 | 相应宿主、基础合同及真实消费端 | 与改动无关的领域选择和内容 | 必要消费者随之更新，撤销、故障恢复和重复交付与基准一致 |

新增规则参数先判断是否属于可变内容。改变不变量、权限根或确定性执行的工作保留在 Rust 权威实现。
采用 RulePlan 的内容仍按既有版本、生效、预算、确定性与回滚合同单独准入。
本接缝不为任意 DTO、显示转换或输入解析增加执行引擎。

#### 可重放样本与集成顺序

每个样本固定原始字节、签名域、主体、原版本和目标版本、授权快照、预算、关联及故障注入点。
记录基线的拒绝阶段、对外错误、实际计量、事件顺序、回执可见范围、状态与回执根。
历史对照使用已有格式和独立预期，避免把新实现同时用作生成器与判定器。

- 采集与排产分别走玩家入口、正式结果与历史读取。覆盖唯一、缺失、多重、公钥错配、
  篡改、重复、只消费 nonce 以及来源字段丢失。
- 治理与交易分别走 Agent 和 Viewer。比较可比的正规化输入，将入口专有错误单列。
  在预览与提交间推进状态，验证原先允许的建议不会获得后续写权限。
- 正式与普通路径分别验证认领前后、异站点、撤销与错误签名。
  在读取前、计算后和交付前推进版本，按各自合同核对结果。
- 新世界与历史世界分别经过首次发布、发布中断、重启和再次读取。
  验证来源不匹配被拒绝，原件可恢复，历史库存、回执和已提交范围保持不变。
- 断线恢复保留原会话、消费位置与剩余额度。重放同一批输入，检查没有额外写入、重复扣费或重复唤醒。

先冻结最小输入、拒绝表与预期样本，再分别迁移共享读者和各宿主的业务适配。
服务读取合同稳定后，会话与链端可独立验证。初始化定义与来源消费者在同一候选上复验。
切换时只启用一个写入口，异常时先恢复旧路由，继续使用已有日志、原件与回执。
涉及执行路径时另测同候选的整轮预算与回放，编译传播按工程契约单独验收。

<a id="cognition-projection-read-contract"></a>
### Cognition 投影的只读解码边界
Trace ID: O7-REQ-b47433b0-57bd-4b7c-8f31-dc61bd93f8b4

这是工程接口要求：同一持久值到服务投影的 schema 解释只有一个 owner，迁移不得改变读取范围、失败行为或已提交投影。产品承诺不变，不新增产品要求。`projection/committed.rs` 调用 projection codec 解码 Runtime raw accessor 的返回值；这是一条具体投影 codec 接缝，不是新增 typed Runtime API。

**最小 owner 选择。** `oasis7_world_projection::codec` 拥有这两条投影读取的具体 decoder，直接复用下层 `AgentContinuation` 和本包现有 `WorldServiceContinuationContext`；Service 消费 typed decoder 结果，只负责认证/筛选和组装响应；这些 raw accessor 不授权消费者另写一套投影解码政策。Runtime 仍拥有活 World 的取值、生命周期与恢复；保留 `cognition_continuations()` / `service_continuation_context(id)` 作为持久 JSON 边界。

选择在现有 projection owner 封装 decoder，而非新增 Runtime 六字段 context 类型：当前 context 没有同形的下层持久类型，复制 DTO 会形成第二份 schema，Runtime 也不得反向依赖 Projection/Service/Game Client。此选择不要求新 crate、全仓 `Value` 清理或将 Runtime 内部逐字段检查改为完整解码。

建议的进程内接口形状如下（名称为实现落点建议，不是新增 wire）：

| Decoder 输入 | Typed 输出 | 唯一解释责任 |
| --- | --- | --- |
| `decode_cognition_continuations(Value)`，值取自现有 Runtime accessor | `Result<Vec<AgentContinuation>, CognitionProjectionDecodeError>` | 完整数组及每项 serde 格式/default；不筛选 terminal/agent，不校验执行资格 |
| `decode_continuation_context(Value)`，仅在单项 accessor 返回 `Some` 时调用 | `Result<WorldServiceContinuationContext, CognitionProjectionDecodeError>` | 现有六字段：五个 String（baseline observation、goal、policy、precondition summary/digest）及 `policy_revision: u64`；缺字段/类型错沿用现有 serde 拒绝，未知字段沿用原忽略行为 |

错误值区分 continuation/context 解码位置并保留原 serde 原因；Service 对外仍输出原 `error.to_string()` 对应的消息，不追加新前缀、不换成 `WorldError` 的 Debug 文本。Runtime 现有内部 `cognition_continuations_typed` 可继续服务生命周期调用，不成为另一套投影 codec；若以后共用底层解析，应保持同一 serde schema 与错误映射。`active_cognition_continuations` 的终态过滤、digest hydration 和 `validate_authoritative` 不属于此读取，不可直接替代。

**调用次序和兼容矩阵。** 先完成既有 reader/audience 认证；只有 `agent=Some` 的原分支读取 cognition。保持 leases → continuations 完整解码 → agent 过滤 → scheduler wakes → 按保留 continuation 的原顺序逐项读/解码 context。不同阶段同时损坏时仍返回原先最早的错误。不得先按 raw `agent_id` 筛掉畸形 continuation，也不得一次解码全部 context registry。

| 持久输入 | 读取结果/失败边界 |
| --- | --- |
| 缺少 `continuations` key | Runtime 原 accessor 给 `[]`，typed 结果为空 |
| `continuations=[]` | 合法空列表 |
| `continuations=null`、非数组、数组内畸形项（包括其他 Agent） | 全量解码失败；不降级为空列表 |
| 合法 active 或 terminal continuation、可被原 serde 接受的 sparse legacy | 保留原顺序、原字段/default 与缺失 digest；仅随后按 agent 筛选，不 hydrate、不 authoritative validation、不修复写入 |
| 缺少 `continuation_contexts`；registry 为 null/数组/标量；object 中缺少所查 ID | 原 `.get(id)` 返回 None，省略该 context；不新增 registry 格式错误 |
| 被引用 ID 的值为 null、非 object、缺任一必需字段或字段类型错误 | 单项解码失败；显式 null 不等同缺项 |
| 被引用 ID 有完整六字段并带未知字段 | 沿用原 serde 行为，输出现有 DTO，不加入未知字段 |
| 未引用或其他 Agent 的 context 畸形，如 `orphan:null` | 不读取、不解码，不导致新失败 |
| 无 agent 的原投影分支 | 不新增 cognition 读取/校验；保持原空值与权限裁剪 |

**迁移与验收。** 先在 projection codec 提供上述两个窄 decoder，再替换 Service 的两个 `serde_json::from_value` 调用；raw accessor 的其他生产调用保持原范围。以旧实现作为对照，使用含已填充 continuation/context 的 fixture 覆盖矩阵、重复引用/原顺序、终态和 sparse legacy，分别运行在线与 snapshot/journal restore 后的读取。对 public/owner/delegate/撤销路径、同时存在多处损坏的错误优先级、新旧外部错误文本、投影 JSON/CBOR/default、formal commitment 与签名输入做等价比较；空 golden 或依赖图检查不能单独证明兼容。不得迁移 ledger/schema 或改写 Snapshot/Journal；回退只恢复消费者调用，不做数据回滚。Runtime 的 scheduler、admission、恢复和权限资格仍由各自原 owner 验证。

`oasis7_runtime` 拥有完整活 World、准入、事务、cognition 执行、持久化与恢复编排；权威状态值由 `oasis7_world_state`（底层封闭记录归 `#10728` `oasis7_world_state_records`，控制/仲裁逻辑归 `oasis7_world_state_control`，零特性效果与动作读取归 `#10939`/`#10964` `oasis7_world_state_effects`，零特性规则读取与自有存储图归 `#11165` `oasis7_world_state_owned_graph`，底层封闭世界规则与组织连续性状态引擎归 `#11922` `oasis7_world_state_rules`，底层封闭领域发布与回放归约器归 `#11923` `oasis7_world_state_publications`，增量原语归 `#10783` `oasis7_world_incremental_core`）拥有并经 Runtime 兼容再导出；`oasis7_world_service` 拥有受权服务用例、已提交投影、结果与发布，依赖 Runtime 与合同层。宿主组装由 `oasis7_runtime_world_host`、`oasis7_runtime_host`、`oasis7_provider_decision` 与 `oasis7_chain_live_services` 承接，分页领域步进与玩法投影分别由 `oasis7_runtime_paged_domain_steps` 与 `oasis7_world_gameplay_projection` 承接（历史 `oasis7` 兼容伞包已退役）。Runtime 与 Simulator 是并列的执行实现，不通过对方拥有共享领域值。资源库存和元素预算、机器人规格和视觉实体、chunk 坐标与纯几何派生分别由 `oasis7_domain_types::{world_resource, world_entity, world_geometry}` 拥有，`oasis7_agent_api` 保留对应的兼容导出；权威 Agent/body 状态归 `oasis7_world_state_records::agent_state`，经 `oasis7_world_state::agent_state` 与 `oasis7_runtime::agent_state` 兼容再导出同一声明。旧 `models` 和 Simulator 类型路径仅作为现有消费者的兼容导出。资源清单 DTO、规范 hash 和纯上下文由 API 拥有；`runtime::chain_resource` 从权威状态派生，`simulator::chain_resource` 从内核状态派生。派生是两侧的 free function，不在共享 DTO 上挂接执行层固有方法。资源 commit 引用仍是既有资源关联合同，不扩大为共识最终性证明。

**已落地的首批 L0 领域原语（#6185，Refs #6025）**：`oasis7_domain_types` 在 [Workspace 五层依赖拓扑](../engineering/rust-governance/rust-engineering-contracts.design.md#workspace-layering-topology) 中拥有 `world_resource`、`world_entity`、`world_geometry` 的共享纯值，以及 `formal_projection` 的纯投影承诺与证明算法。`oasis7_agent_api` / `oasis7_client_api` 保留原公开路径的 `pub use` 兼容导出；玩家安全 intent summary 和客户端终态 V2 投影扩展仍归各自 API。`oasis7_runtime` 与 `oasis7_world_state` 仍可消费 `world_action`、`game`、`world_service`、`h_v1` 等 L0 协议模块。首批落地不是要求一步切断对 `*_api` 的全部依赖。

`runtime::service_admission` 拥有 owner/delegation、task fence、nonce、canonical result 和 hot/cold history 的校验。在线执行、snapshot restore、journal replay、retention staging 使用同一实现；Service 旧路径只重导出并调用 Runtime。`ValidatedStaleCognitionRejection` 由 Runtime 拥有，其构造和拆解限制在 Runtime 内，Service 不能从诊断文本构造凭据。`World::canonical_agent_service_context` 从同一个 World 及其当前 binding 生成只读 provider context；Service 的 committed projection 和 task context 不再借 Viewer 构建。该接口不返回签名密钥、sidecar 缓存或提交凭据，准入后执行时的授权与幂等重检保持原合同。Runtime 的源码编译通过 API 的 `ModuleSourceCompiler` 过程内能力注入。独立 Runtime 的缺省能力拒绝编译；原生宿主在新建和 snapshot/journal/formal generation 恢复验证完成后，经 `runtime_host` 显式安装既有编译器。clone 与同一执行实例的 rollback/attached-history 恢复保留该能力；serde 不编码该能力，宿主接管恢复对象时重新安装。该拆分不改变动作执行阶段、错误分类或 production release 禁止源码编译的 gate，replay 不调用编译器。依赖 NodeSnapshot 的观测、开发节点配置和进程/环境/文件编译适配同样留宿主。

## 1. 设计定位
`world-runtime` 是 world-infrastructure 的上层确定性执行层：它不决定产品规则或网络/共识部署，而是把已排序的世界动作确定性地执行为事件、状态根、receipt、checkpoint 与可验证回放。gameplay、Agent 与 Viewer 经版本化协议提交 intent 或消费已提交状态；它们不拥有世界推进权。链节点进程组合由 `oasis7_chain_runtime` crate 拥有。同 package library 的 `execution_config` 拥有纯 release policy 与 retention profile 解释，binary 组装显式 `ExecutionDriverConfig` 后交给 execution driver，后者不读取进程根级 policy helper。执行桥和进程安全适配继续位于 binary。世界执行归 `oasis7_runtime`（共享积分与规则内核归 `oasis7_runtime_kernel`），授权投影构造归 `oasis7_world_service`，跨实现与进程适配归 `oasis7_runtime_world_host` 与 `oasis7_runtime_host`（原 `oasis7` 伞包已退役）。纯投影承诺、规范编码和包含证明由 `oasis7_domain_types::formal_projection` 提供，并经 `oasis7_client_api::formal_projection` 兼容导出；世界适配函数 `world_service::formal_projection::commitments_for_world` 只枚举当前合法 audience、生成已提交投影并调用共享算法。客户端协议层不得反向依赖世界或节点；编码、hash domain、Merkle 结构和预算保持同一协议。本地 snapshot/journal 分段和组装由 `oasis7_cas` 提供；Runtime 直接消费 CAS 与 `oasis7_formal_protocol`，World Service 直接消费 Formal Protocol，不通过 DistFS 取得存储或协议能力。DistFS 不再重导出 CAS 分段与复制函数，其职责限于分布式存储协调。Stage S1 单权威宿主的端点持久化与崩溃恢复由 oasis7_runtime（CommandWal + DedupSlot64 + SnapshotView / oasis7_cas）闭环负责；Stage S2 多验证者共识复制与 KMS 签名由 L4 共识宿主（见 ../p2p/bft-sequencer-and-kms.design.md）承载，不再耦合旧 oasis7_distfs / oasis7_node，进程入口消费这些接口，不形成第二套存储或恢复实现。Node snapshot 与目录存储观测到奖励运行时输入的宿主适配由实际消费它的 `oasis7_chain_runtime` reward host 拥有；core 不通过该适配依赖 Node。恢复宿主的 `BusinessIndexNodeReader` 直接消费 Formal Protocol 合同，DistFS 只保留 core 测试所需依赖。`oasis7_chain_runtime` 直接转发 `oasis7_node/libp2p`，不经 core 传播网络 feature。`oasis7_runtime_host` 的本机会话使用 `oasis7_distfs_incremental` 存储原件，完整 DistFS 仅用于测试。`oasis7_runtime_host` and `oasis7_simulator` own the shared world execution host and simulator library (the old `oasis7` umbrella crate has been removed). `oasis7_launcher_backend` owns game/Web launcher backends; `oasis7_viewer_runtime` (`src/client.rs`) is now a thin client library depending only on `oasis7_viewer_codec`, `oasis7_client_api`, and (non-wasm) `oasis7_game_client`, while `oasis7_runtime_host` owns the native Viewer session. Both live and playback hosts use the archive codec and display projections in `oasis7_runtime_host::viewer`. `oasis7_client_cli` and `oasis7_ops_tools` own client commands and world operations. The lightweight `oasis7_protocol_tools` owns transfer submission/signing and strict rollback audit evidence creation without normal/build dependencies on Runtime or Wasmtime; real Runtime signature interoperability remains a dev test through direct `oasis7_runtime` (`default-features=false`, `features=[test_tier_required]`) and `oasis7_world_service` (`default-features=false`, `features=[]`) dependencies. `oasis7_simulator` owns `oasis7_init_demo` and its scenario integration tests. Other Ops tools retain their default Wasmtime and test tiers. Bridge service, local provider bridge and provider diagnostics/benchmarks have separate package ownership. Observability and hosted-access policy are shared libraries; libraries and executables must not borrow another binary's source. Client CLI production defaults exclude Wasmtime/libp2p. Entrypoints that execute local worlds, resolve authoritative simulator configuration or serve viewers retain explicit world-library dependencies instead of duplicating protocol, authorization or recovery logic. Executable names, CLI, serialized formats and persistence behavior remain unchanged. Launcher bootstrap address parsing is shared by desktop and backend launchers in `oasis7_launcher_config`; world execution does not own CLI topology parsing. The Launcher supervises `oasis7_session_worker` from `oasis7_runtime_host` for authenticated World Service sessions. The worker exits when its Launcher disconnects. Native TCP and WebSocket clients use the same in-process session handler. The Linux managed HTTPS origin belongs to `oasis7_local_server`. The native `viewer_demo` and `viewer_server` offline archive test-support modules generate and replay archives under `oasis7_runtime_host::viewer` (standalone `oasis7_viewer_demo` / `oasis7_viewer_server` CLI binaries retired under #10570; production `oasis7_chain_runtime` exports retired under #11151). The client crate `oasis7_viewer_runtime` remains a thin client library consuming `oasis7_viewer_codec` and `oasis7_client_api` (existing Cargo closure isolation checks do not substitute for default Viewer cutover under #7863/#7958/#7959). `oasis7_wasm_materializer` owns artifact transport, external build invocation and cache resolution, while the world adapter preserves module identity, hash validation and admission failures. Independent formal read proof verification belongs to the client layer; world-specific projection construction and typed gameplay adapters remain with the world. These ownership boundaries preserve existing wire bytes, signer/trust configuration, recovery behavior and artifact fallback order. Launcher 后端只消费启动配置、共享协议和进程控制接口，其 normal/build 依赖闭包不包含 `oasis7_runtime` 或 `oasis7_simulator`。重大世界事件的可见性枚举由 `oasis7_client_api::viewer_protocol` 唯一声明，Runtime 保留原公开路径的再导出及全部投影授权判断；枚举值本身不授予读取权。内置场景的规范 ID、CLI 别名与调试分类由 `oasis7_agent_api::world_scenario` 提供，Launcher 与 Simulator 共用解析。Simulator 仍拥有 `WorldScenario`、场景文件加载和初始化方法，旧 Rust 路径、枚举序列化与构建调用保持兼容。Launcher 的 `Unknown` 默认值、四种可见性字符串和调试场景拒绝防护不变（离线调试放行开关已于 #10572 下线）；类型下沉不改变启动参数、世界执行或恢复语义。架构检查中的测试范围沿本节专业职责投影：Projection、Runtime、Launcher Backend 的禁令限 normal/build 生产闭包；其测试构建仍含 dev，真实世界集成归 Service 或宿主测试，不由工具扩大为 dev 禁令。World State 下层 codec 单测与 Game Client/cache 单测保持后端 dev 隔离。Protocol Tools 测试图仍检查 dev，只有上文精确的签名互操作首边允许；`oasis7_launcher_backend` 保留原 host/无默认/含 dev 的版本范围（历史独立客户端启动器包已随 #7326/#7419 退役）。

## 2. 阅读顺序
1. `doc/world-runtime/prd.md`
2. `doc/world-runtime/design.md`
3. `doc/world-runtime/prd.index.md`
4. 对应 GitHub task issue（仅在需要当前任务状态、阻断或验收过程时）
5. 下钻 `governance/`、`module/`、`runtime/`、`wasm/`、`testing/` 等专题目录

<a id="runtime-gameplay-authority-designs"></a>
### 玩法权威协议的专题分工
具体数据与协议由[玩法权威专题](prd.index.md#gameplay-authority-protocols)分别拥有。普通治理分类与独立宪制闸门提供合法事项和授权来源；charter 消费该来源并维护区域审查、资格和退化状态；levy 另有用途、预算与收费授权，charter 有效不自动赋予收费权。工业工作图持有 root/revision、资源占用与存量工作；配方生命周期、替代转换和外部性处置消费这些身份，并保留各自独立的状态与效果记录。贡献型恢复项目拥有自身作用域和里程碑，不能由工业完成或普通 Crisis 状态代签。安全 canonical 替代要求独立的玩家确认，不能借普通治理、chat 签名或模型建议扩大授权。合同形成专题另行绑定双方对同版条款的明确接受及当前代表授权，在受限即时交换中将成立与两腿结算同次提交；单方确认、旧 native Open 或普通 action ack 均不代签。

[有限供能服务](runtime/checkpoint-power-service-fulfillment.design.md)在独立 profile 中承接跨时间检查点及有界救济。服务规则仍归 gameplay；Runtime 将价款、抵押和两类执行费用分别占用，以通用资源适配器维护可用余额和同根结算。该适配器及裁决能力均为目标前置，普通 module state 写入不能替代合法托管，也不能把 native Service 的拒绝改写为已支持。

各专题中的逻辑记录是目标执行合同，接入既有 Runtime / governed module 与 typed transaction 边界；本次设计不新增通用 native 制度动作或第二套世界写服务。纯 API、Viewer、Harness 均消费同一权威状态与结果。一次请求登记、决策通过或预览不证明世界效果；已提交结果、授权消费、资源账本与去重记录应能联合恢复。共识排序与正式持久性仍由[提交与恢复合同](#runtime-authority-commit-recovery-target)拥有，专题 receipt 不自行产生 finality。所有生效守卫只消费同一已排序输入及可核验的政策、证据版本和世界时间。外部资料获取属于提交前准备，必须先绑定内容摘要及有权来源；不得以各节点即时 HTTP 结果、客户端时钟或模型重新生成的判定决定同一历史操作的效果。相同 canonical 输入的重放必须一致；不同合法提交顺序可以产生不同结果，仍须满足权限、守恒和单次消费不变量。

<a id="des-runtime-layered-topology-v2"></a>
## 3. 目标设计结构
### 3.1 四大架构第一性公理
1. **极薄客户端零权威（Zero-Authority Thin Client）**：所有玩家与外部 Agent 客户端仅承担“裁剪投影渲染 + 本地委托密钥签名 + 离线待发队列（Outbox）按序重试”，编译期与运行期 100% 物理隔绝 `oasis7_runtime`、`oasis7_world_state`、`oasis7_node`、`oasis7_distfs` 及任何服务端数据库或硬件加密库。
2. **控制面与数据面硬正交（Control Plane ≠ Blob Data Plane）**：实时命令准入通道严禁内联大体积字节数组，单条意图信封硬上限锁定 `MAX_INTENT_BYTES = 4,096 B`；任何大于 `4 KiB` 的资产（WASM 模块、工业蓝图、大段 Agent 归档、世界快照）必须先经带外内容寻址存储（`oasis7_cas`）完成 `256 KiB` 分块流式校验落盘，控制面仅传递定长 `32-byte BLAKE3 CID + byte_len`。
3. **热状态机、温幂等窗与冷归档三分离（Hot State ≠ Warm Dedup ≠ Cold Archive）**：热 Tick 循环仅操作全内存确定性 `WorldState` 与顺序追加写 `CommandWal`（每 Tick 一次 Group Commit `fdatasync`）；温路径以固定容量内存哈希表 `DedupTable` 维护活跃会话最新序号与回执摘要；冷路径由后台独立线程基于零停顿结构共享（Copy-on-Write，`SnapshotView`）异步编码落入 CAS 并推进 WAL 截断水位，使单 Tick 延迟与历史累计规模 `O(1)` 解耦。
4. **确定性执行与共识定序单向窄缝解耦（Execution ≠ Consensus Ordering）**：`oasis7_runtime` 仅消费由 `SequencerBackend` 拍板的有序批次 `OrderedBatch` 并输出确定性 `BatchCommitOutput`；底层定序器在本地单机 `flock`、云端单主 Epoch 租约与远期 M5 BFT 共识集群之间切换时，运行时内核、服务网关与客户端协议保持零代码变更。

### 3.2 L0–L3 单向无环 Crate 拓扑与本地单机进程隔离
| 层级 | Crate 集合（目标物理归属） | 权威职责 | 硬性依赖禁令 |
| :--- | :--- | :--- | :--- |
| **L0 原语与块存储** | `oasis7_primitives`（现行对应 `oasis7_domain_types`）、`oasis7_cas` | `WorldId(16B)`、`ActorId(32B)`、`TickId(u64)`、`ClientSeq(u64)`、`Blake3Cid([u8; 32])`、确定性定点数/几何、规范二进制编解码、固定 `256 KiB` 分块与增量校验存储（现行 O7 chunk-proof v1，远期目标 Bao） | 禁止依赖状态机、异步网络服务、SQL 驱动或 PKCS#11 硬件接口 |
| **L1 纯状态与公开契约** | `oasis7_world_state`、`oasis7_world_state_records`、`oasis7_world_state_control`、`oasis7_world_state_effects`、`oasis7_world_state_owned_graph`、`oasis7_world_state_rules`、`oasis7_world_state_publications`、`oasis7_world_incremental`、`oasis7_world_incremental_core`、`oasis7_world_incremental_domains`、`oasis7_world_incremental_runtime`、`oasis7_world_gameplay_projection`、`oasis7_protocol`（目标名；现行对应 `oasis7_proto` 与独立 `oasis7_formal_protocol`） | 纯内存结构共享/页级 CoW 状态树（`SnapshotView`）、确定性 `state_root` 计算与纯函数 `step_tick()`；客户端与服务端唯一南北向协议类型（`SessionDelegationCert`、`IntentEnvelope`、`CommandReceipt`、`ProjectionDelta`、`BlobUploadTicket`） | 禁止系统时钟、随机数、磁盘 IO 或反向依赖 Runtime / Viewer / Simulator |
| **L2 权威运行时与服务** | `oasis7_runtime`、`oasis7_runtime_paged_domain_steps`、`oasis7_world_projection`、`oasis7_world_service` | Tick 驱动、池化确定性 WASM 沙盒（Fuel + 线性内存硬限额）、内存 `DedupTable`、`CommandWal`、后台 `CheckpointWorker`、可插拔 `SequencerBackend` 窄接口、多线程按受众/视野（AOI）裁剪推送与 CAS 预上传鉴权 | 禁止耦合特定 P2P BFT 投票状态机或前端渲染逻辑 |
| **L3 极薄客户端与宿主** | `oasis7_game_client`、`oasis7_viewer`、`oasis7_launcher`（目标名；现行对应 `oasis7_launcher_backend`）、`oasis7_client_cli` | 会话委托密钥管理、`< 1 MiB` 本地 Outbox 持久化、`50 ms` 断线对账重发与视图交互渲染 | **严禁直接链接 L1 `oasis7_world_state` 或 L2/P2P 任何服务端 crate**；目标本地单机模式由 Launcher 以独立子进程拉起本地世界服务（`oasis7-server --profile=local` 为目标名，现行显式本地隔离入口见 `crates/oasis7_chain_entry/src/bin/oasis7_local_server.rs`）并经 `127.0.0.1` 通信；#8064/#8110 已将 `oasis7_viewer_runtime` 收敛为薄客户端库（Cargo 闭包隔离检查不代表默认切流已完成，#7863/#7958/#7959 仍承接实链路验收） |

> **L4 远期分布式共识与硬件签名旁路层**：`oasis7_bft_sequencer` 与独立守护进程 `oasis7-kms` 位于 M5 专用独立工作区边界，仅通过 L2 `SequencerBackend` 挂载，不进入 L0–L3 编译图与单权威日常门禁（详见 [`doc/p2p/`](../p2p/design.md)）。

## 4. Runtime activation, deployment, and recovery target
- **Governed activation & four release lanes**：普通确定性 runtime 升级继续由治理确认的 content-addressed runtime manifest 在 committed height 激活，节点软件发布本身不激活世界语义；rolling node patches、governed runtime manifests、independent client applications 与 coordinated foundational protocol upgrades/forks 四条发布通道保持独立。
- **Fail-closed availability & world scope**：当权威提交不可用时，极薄客户端只呈现最后已验证状态及明确无世界效果的本地待决项；本地/开发模式使用独立 `world_id`，绝不并入全局世界历史。

<a id="runtime-authority-commit-recovery-target"></a>
<a id="des-runtime-sequencer-seam-v2"></a>
### 4.1 Authority-profile commit and recovery seam（目标契约）
运行时内核通过以下纯确定性窄接口与定序及持久化载体解耦（承接 [`prd.md#runtime-authority-profile-commit`](prd.md#runtime-authority-profile-commit)、[`PRD-WORLD_RUNTIME-014`](prd.md#prd-world-runtime-014) 并对接 [`P2P authority profiles`][r8]）：

```rust
pub struct OrderedBatch {
    pub tick: u64,
    pub deterministic_time_ms: u64, // 定序器唯一拍板的单调逻辑时间；内核严禁读取宿主机墙钟
    pub leader_epoch: u64,          // 单调递增选主任期号（Fencing Token）
    pub intents: Vec<VerifiedIntent>,
}

pub struct BatchCommitOutput {
    pub tick: u64,
    pub state_root: [u8; 32],       // 确定性世界状态树 BLAKE3 根哈希
    pub receipts_root: [u8; 32],    // 当 Tick 回执默克尔根
    pub events: Vec<DomainEvent>,   // 供只读投影层与冷归档异步消费的领域事件切片
}

pub trait SequencerBackend: Send {
    fn poll_next_batch(&mut self, max_intents: usize) -> Option<OrderedBatch>;
    fn commit_batch(&mut self, batch: &OrderedBatch, out: &BatchCommitOutput) -> Result<(), CommitError>;
}

pub trait RuntimeEngine {
    fn apply_ordered_batch(&mut self, batch: &OrderedBatch) -> BatchCommitOutput;
    fn snapshot_view(&self) -> SnapshotView; // O(1) 结构共享只读切面，主线程停顿 < 1 ms
}
```

同一 `OrderedBatch` / `BatchCommitOutput` 窄缝同时服务 Stage S1 受控单权威与 Stage S2 M5 BFT（`H` 提交封板后 `H+1` 起只允许新 BFT profile，不可回退至旧单权威），不维护两套执行状态机。

<a id="des-runtime-wal-cow-recovery-v2"></a>
### 4.2 三层解耦存储物理布局（取代单行巨型事务信封）
物理页保留由实际装配世界与 IncrementalPageStore 的 `oasis7_chain_runtime` native adapter 提供，并把实现了 MerkleNodeReader/ValueNodeReader 的受限 source 传入通用 SnapshotView。`oasis7_runtime` 与 `oasis7_world_state` 只保存抽象视图及会话模型，不为快照读取引入 `oasis7_distfs` normal dependency；RuntimeHost 的正常依赖闭包同样保持无 node/net/distfs。此放置沿用 [Rust 方向矩阵][r1]，不能通过放松依赖检查补齐物理 owner。实际 source 必须保留页 lease、同 pool/Ordinary admission、连续 IO 预算与取消语义；该适配器的页生命周期证明不代替完整 World rootdriver/检查点闭包。Unix IWS的文件安全/namespace操作由无内部依赖的`oasis7_private_fs`叶子实现，物理页/pack/object/reclaim仍沿Distfs原预算、取消、hash和发布顺序实际消费；UID/022、nofollow、路径别名、多链接、目录fsync与错误分类保持。此机械归位不改变PageReclaimReport，不表示Windows IWS已支持；Windows私有权限和真实namespace完成回执由后继完整后端另验。Stage S1 的 `commit_tick` 是 WAL 连续提交序号，与 `WorldTime` 模拟时间分离；注册、撤销、有效动作和过期墓碑均占用该序号。实际 World 适配器必须借用既有唯一写入者，在同一 prepared transaction 中准备业务原事件、授权/额度投影、回执和双根；日志同步成功后只安装已验证候选。不得以第二个 World、仅 counter 的夹具或 `WorldTime` 强转代替该驱动。注册会话要求原主密钥属于当前正式 participant 或 canonical Agent owner，不能仅因证书自签有效就授予世界权限；动作仍按真实受控 Agent 校验当前 owner，首次 Claim 的 claimer 与 target 必须分别解释。注册/撤销原件作为 capability 授权事件参与既有 root 和同源 prepare/replay，过期墓碑保持零业务事件、零费用、业务 state root 不变。恢复入口同时获得明确的 Intent/Register/Revoke kind、原签名字节、原事件与原回执，先校验操作域、原件与事件绑定及 `commit_tick`，再重算双根并安装；不得把签名字节仅作旁存。CAS 恢复引用来自已验证业务事件及 checkpoint root，不能扫描所有原意图的 blob_refs：合法过期原件可引用根本不存在的对象。World 的会话权威视图从当前注册表读取原证书、epoch、key、scope 和累计额度，读水位使用 Host 提交序号。实际 E 在持有唯一写入者时，以即将提交的序号和真实准备结果的费用重查有效期、scope、额度及注册证书摘要；网关上一个读水位的成功不代替提交时校验。即使意图自身已过期并准备零副作用墓碑，证书也必须在本次提交时仍有效，不能以 no-op 延长过期会话。该委托校验不替代原意图验签、当前 Agent owner 校验或业务可执行性判断。

1. **顺序命令日志 `CommandWal`（唯一提交真相源，Commit Truth）**：
   - 区分三层对象：`OrderedBatch<I>`（`crates/oasis7_runtime_paged_plan/src/stage_s1/seam.rs`）是定序与执行输入；`CommandWal`（`crates/oasis7_local_wal/src/stage_s1/command_wal.rs`）帧层只接收有界 payload，每帧采用固定 `32 B` 二进制帧头 `[magic: 4B ("O7W1")][frame_len: u32][payload_crc32c: u32][header_crc32c: u32][leader_epoch: u64][tick: u64]`，单段文件达 `64 MiB` 自动滚动切段（`wal_00000001.seg`）；回放实现（`crates/oasis7_local_wal/src/stage_s1/recovery.rs`）解析 `O7CR`（`crates/oasis7_local_wal/src/stage_s1/commit_record.rs`），按原事件/迁移、原回执与双根核验，不把所有 WAL 帧或当前正式 Host 落盘一概等同于 `OrderedBatch` 或 `O7CR`。头 CRC 覆盖 `[0..12]` 与 `[16..32]`，载荷 CRC 仅覆盖载荷；恢复先验头再解释长度，防止已确认帧的长度损坏伪装可截断半帧。此格式在首次接线前固定为 v1。
   - **提交生效点与发布/解锁守卫**：健康路径下，当某 Tick 的 WAL 帧顺序写入当前段、更新同 inode 定位 guard（见 §4.2.1）并完成 Group Commit `fdatasync` 且通过安全发布守卫后，该批次即不可逆生效，网关随后方可对外推送 `CommandReceipt` 与 `ProjectionDelta`。若同步后发生锁释放异常或发布状态不明（参见 `crates/oasis7_local_wal/src/stage_s1/lock_release_tests.rs`），已同步的 tick 仍保留、不得回滚，亦不得向外部返回成功确认或在同一实例盲重试，必须转入未知/恢复路径。
2. **温数据幂等去重窗 `DedupTable`**：
   - 内存常驻紧凑表（`crates/oasis7_local_wal/src/stage_s1/dedup_table.rs`）：`200,000` 个固定 `64 B` 会话槽与 `262,144` 个 `u32` 索引桶，合计名义容量约 `13.21 MiB`（`16 MiB` 为预算，非进程 RSS 结论，亦非 `262,144` 个会话槽）。当前满表直接拒绝新会话；#7865 下的持久退休机制仍属后续工作，不得写成 Tick 已自动淘汰。
   - 准入与证据边界：`client_seq == last_seq` 命中缓存可协助防重复执行、返回既有摘要（零重复扣费、零重复执行），但表槽水位本身不证明完整原请求与原回执（跨会话恢复须核对逐原件认证证明与摘要）；`client_seq == last_seq + 1` 准入执行并原子推进水位；`client_seq > last_seq + 1` 返回 `SeqGap { expected: last_seq + 1 }` 驱动客户端按序补齐。
3. **异步检查点与冷归档 `CheckpointWorker`（承接 `PRD-WORLD_RUNTIME-013`、`PRD-WORLD_RUNTIME-015`）**：
   - 每隔 `K` 个 Tick（默认 `1,000` Ticks），Tick 主线程调用 `snapshot_view()` 在 `< 1 ms` 内切出只读 `SnapshotView` 与 `DedupTable` 克隆，交由后台低优先级线程拆分为 `256 KiB` 内容寻址块写入 `oasis7_cas`。
   - 全部块刷盘后，生成 `CheckpointManifest { tick, leader_epoch, state_root, dedup_table_cid, world_chunk_cids, module_store_cid, wal_next_offset }`，通过 `write tmp -> fsync -> atomic rename` 原子覆盖 `LATEST_CHECKPOINT`，并异步清理早于保留策略水位的旧 WAL 段。历史完整事件与账单明细按 `10,000` Ticks 区间独立归档为只读分段，绝不驻留热状态树。

#### 现行 Chain Host 文件发布耐久边界（#7865）
现行 `oasis7_chain_runtime::host::runtime_file_io::write_bytes_atomic` 被执行桥状态、检查点 manifest 与 `checkpoints/latest.json` 的生产写入共同消费。此路径不是新的 Stage S1 `CommandWal`/Host，也不将桥状态缓存当作提交权威。Unix 的成功返回要求临时文件完整写入并 `sync_all`，同父目录 rename 后同步实际父目录及其所有祖先；调用者先创建的检查点层级也必须包含在该 namespace 屏障内。文件同步失败不替换原目的；rename 后的任何同步失败是发布状态未知，必须向上传播，不能回滚可见新原件、当成未发生或在该函数内盲重试。检查点调用链只有收到成功后才能继续后续退休动作。Windows 保留原合法可写路径与标准 rename 接受域，增加实际文件 `sync_all`；本路径不因此获得 Unix 目录 fsync 或掉电 namespace 证明，也不假借 `PrivateDirectory` 资格。将来需要这种更强前提的消费者必须持有独立、真实的 namespace 能力，不可仅凭此函数的 `Ok(())` 授予 Stage S1 检查点退休或 GC 权限。未支持目录同步的 Unix 文件系统以实际错误拒绝确认，不伪造成功。进程中断验收通过真实检查点 publisher、原 CAS Snapshot/Journal、Host writer lock 与新 PID 原件重建消费该路径；覆盖临时文件写完、文件同步、rename、namespace 同步及成功返回后五个窗口，并验证第二写者被拒。该验收只证明受测进程故障边界，不把 `SIGKILL` 结果冒充断电实验或物理设备遵守同步的证明。实际 Stage S1 WAL/guard、Host ledger、完整混合 E、ACK 和 CheckpointWorker 的验收仍由 #7865/#7990 承接。

<a id="des-runtime-trusted-ack-anchor-v1"></a>
#### 4.2.1 可信 ACK 边界与分段 guard
仅LATEST检查点tick不能证明最新ACK；旧WAL原语的外部floor参数测试不证明生产来源。生产恢复必须读取同world完整身份、同已发布inventory及当前segment所绑定的持久guard，缺失/撕裂/不匹配不默认0、不枚举目录猜head、不退回较旧guard。此设计依赖已验证的平台文件/目录durability及独占writer合同；不声称抵抗把全部已同步介质一致回滚的设备失约。新segment元数据显式版本化，既有32B O7W1帧不改，旧无guard原语只可在显式可信floor模式使用，不作为新生产profile自动兼容。
guard绑定版本、完整world身份、segment/base anchor、最高可能已ACK的tick/epoch、expected end和最后完整frame摘要/Host ledger承诺；它是保守恢复下界，不把未返回sync的potential tick谎称已ACK事实。guard自校验及frame绑定失配一律failclosed。健康提交顺序固定为完整body write_all → 同一inode的定位guard更新 → 一次该WAL fdatasync → nofail发布 → ACK；不能用O_APPEND句柄做假定位写，也不能在guard与flush间释放epoch fence。失败即poison，不ACK、无后续写，未知durability保守留input pins。
普通批次guard不需要第二inode fsync；首次建段和旋转的prefix/inventory/目录同步是显式namespace成本，不伪称全部路径仅一次物理IO。新段必须先完整prefix sync_all，再inventory.tmp sync_all → rename → parent sync_all，完成后才能对该段写body/ACK。inventory持久绑定active segment、前驱sealed guard及选中checkpoint边界，丢整latest段不能退回旧段当head。首启初始化状态也须持久区分尚未开放与READY；存在world而inventory缺失不当作新建/0水位。
下表是实际写序的待实现/待注入证明，不是已运行崩溃测试。G为旧guard要求的连续恢复tick，N为下一批；任何恢复apply只进入私有候选，最终全root/范围核过并持久化必要修复后才能开放：

| 崩溃/故障点 | 磁盘可观察事实 | 允许恢复动作与禁止项 |
| --- | --- | --- |
| body写入前 | inventory与旧guard有效，EOF正好旧end | 从可信G恢复；不能用checkpoint较小tick替代G |
| body半写、尚未更新guard | 旧guard有效，新尾只到真实EOF半帧，tick>G | 仅当新增字节严格位于旧guard.end之后且actual EOF、anchor证明未获ACK时：<32B短头可截且不伪称验证CRC；完整32B头须先验header CRC再解释length/tick，完整坏头/坏payload CRC一律failclosed |
| body完整、guard尚旧 | 旧guard有效，额外完整有效frame | 写序可证明新批尚未ACK；可在私有候选完整重放原件/双根/Host ledger后adopt，并更新guard+sync后开放；不能跳过真实E或按旧checkpoint猜结果 |
| guard写入中/部分失败 | 任一guard撕裂、校验/身份/end/frame摘要失配 | 保留现场failclosed，不回退旧副本或自截；live writer poison |
| 新guard可见但body短/缺完整后缀 | potential N存在，EOF未达其end或恢复tick<N | 即使外部实际未ACK也属未知commit，failclosed，不将其伪认未提交残尾 |
| sync调用未返回或返回错误 | guard/body可能任一已持久 | 不ACK，不发布候选，不释放未知input pins；重启按guard及完整原件核实，不能凭进程死亡推定未提交 |
| sync成功后、发布/ACK之前 | guard与完整N同fd已持久 | 原事件各一次重放并恢复原receipt/水位/全部根；不重跑旧WASM，不重复派发历史外部效果 |
| ACK之后尾部被截/全帧后缀丢失 | guard仍要求N/end，body缺失或坏CRC | failclosed且文件不改；不能因剩余EOF恰在帧边界返回旧G |
| 新段prefix创建中，inventory仍旧 | 未获发布资格的新段或坏prefix | 不把孤儿段当active；仅完整、可证未开放的空段可另行清理，坏guard/含不明body则保留failclosed |
| inventory已parent-sync，新段尚空 | 预期新段确在，base guard继承G且end为prefix | 合法空最新段；仍验证前驱/检查点anchor，绝不把base当0 |
| 新段已有ACK却整段丢失 | inventory仍明确要求该段/前驱链 | 缺文件直接failclosed；不能仅扫描现有旧段或把新prefix重建为空 |
| checkpoint rename后未parent-sync | 新旧指针可见性未获发布保证 | 旧WAL/epoch/闭包保留；重启只采完整身份/根可验证的baseline并补全guard要求的后缀 |
| checkpoint parent-sync后、部分旧段已删 | 同一manifest绑定World root、Host ledger、cursor及退休前驱anchor | 先持久更新inventory的retired边界再删旧段/parent-sync；仅边界以下允许缺段，边界以上仍连续、可重放、guard一致 |

额外多完整frame再接半帧时，用同一恢复Work在私有候选逐帧校验/adopt；只有全后缀核过才截真正未ACK半帧、更新最后adopt guard并一次sync后开放，任何中途根/原件/预算失败都不发布候选、不改现场。不能每adopt一帧就开放或重置预算。
Genesis-only Reader 使用同一连续metadata/frame/byte预算：目录逐项计费且不收集无界清单，inventory要求的全部段及前驱seal必须存在；未知文件、未来checkpoint字段与损坏metadata均拒绝。旧inventory下只能清理严格匹配其末guard的下一空prefix及完整匹配的INVENTORY.tmp，不能重建有body或坏prefix的orphan；所有原件/根/预算检查先完成，失败不改现场。不足32B的真实EOF后缀不能声称已验证header CRC；若已存在完整epoch字段（24B及以上），恢复须保守拒绝超出已验证前驱epoch至当前fence epoch范围的值，保留现场。更短字段不参与epoch解读，仍仅允许在已验证guard.end之后修复。Fenced恢复的完整frame及已存在的完整epoch字段下界至少为1，跨段仍不得低于前驱epoch；genesis Header/initial Guard的base_epoch=0仅作哨兵，不能授予epoch0写入。Local允许epoch0的既有合同不变，不据此声称检测任意非零epoch物理回滚。即使完整guard无需修复，恢复开放Writer前仍须同fd sync_data与平台namespace发布确认（Unix目录sync），补全前次不确定flush/rename；任何失败均不返回Writer，调用者丢弃私有回放候选。
故障验收须真实读取持久guard/inventory而非手填floor：覆盖body短写、guard逐字节撕裂/合法旧guard、sync前后kill、完整已ACK后缀缺失、整个active段丢失、rotation每个sync/rename窗口、checkpoint两处删除窗口。存储层先证单fd group flush与保护性拒绝；真实World producer/Host接入后再执行40/41/42、原receipt、非空模块换版及World/Host roots组合，原语/codec测试不代签后者。v1为genesis→全量WAL保留profile：create_genesis仅显式新建，existing profile仍拒绝；recover_genesis验证全部metadata/连续后缀与私有候选并完成平台发布确认后才取得可恢复写实例。v1没有PublishedCheckpoint许可，拒不明retired/checkpoint扩展，不提供裸tuple GC/retire API。checkpoint退休、完整RootSet E/Host/worker、Windows/云端storage硬fence与性能仍按完整目标另行验收，不以writer故障测试代签恢复开放。

Windows原生Runtime qualification由主Rust workflow消费既有StageS1 codec、dedup与Unsupported failclosed用例，并核对实际tested SHA、非零逐case执行和strict结果。select与gate各自从受信architecture包表/full重算选择；字段缺失或非法保守选择，selected必须success、未选仅skip。只有核过该独立job后才从旧结果校验输入中精确剥离它，其余job/extras规则不放松。当前qualification不表示Windows WAL后端已支持；后端完整实现后，同一job须执行实际Windows kill/restart、文件身份与恢复fault bank，并确认至少三个真实父故障case全部执行，不借旧codec结果代签。Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4。

Windows客户端库另用独立的Windows2022 qualification：完整发现并执行ClientStorage与GameClient的当前库用例，保ClientStorage十个portable Outbox用例和GameClient三个deadline用例作为非零基线，执行strict检查并记录逐包清单摘要、精确计数及tested SHA。select与required各自按可信architecture包集合独立重算，缺失或未知字段保守选；只在选中job成功、两包清单/计数/SHA均有效后剥离该job，其余结果校验不变。现有NativeOutbox七项与SDK六项仍Unix gated，OperationStore/private_key_file在Windows仍Unsupported；本资格入口不表示Windows持久后端、CLI、Host或Continue已交付，后继实际平台实现必须在同入口验证完整原bank与新增Windows故障。Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c。

#### Windows本地进程故障后端
Windows local沿既有单机进程Crash-Recovery故障域：操作系统与本地卷继续运行，writer进程退出或被终止后由新PID恢复；不把进程kill测试当成断电、OS crash、整卷rollback或Cloud storage硬fence证据。Unix祖先directory fsync与文件同步合同不变。Windows首次支持仅本地磁盘路径，拒UNC/设备/ADS/reparse等不能归入同一受控owner的别名；不吞平台错误或返回假的directory sync成功。平台namespace操作必须显式实现与验证：Windows使用真实create-new与同卷MoveFileExW/ReplaceFile命名发布，不允许copy/delete跨卷模拟；临时文件先真实flush，发布完成后核目标named/held身份与内容，失败不ACK且保现场。恢复确认的是进程故障后当前操作系统已完成的命名状态，并对权威文件执行真实flush；这不是Unix目录fsync的别名，也不扩大为目录项掉电持久化保证。普通body→同handle定位guard→一次File::sync_data（Windows FlushFileBuffers）仍是提交边界；首次/旋转namespace成本另计。Windows锁与事务保持固定LOCK、mode/leaf与32B lease规则；句柄不公开、不继承，活锁deny DELETE sharing并核no-reparse regular类型。live身份比较完整volume serial与128-bit FileId；持久Windows绑定显式版本化O7F2，不截断为Unix8B ino，不把O7F1或无proof旧profile自动迁移。UnixO7F1编码保持。已知LOCK/BINDING/lease丢失、损坏、epoch0或身份改变继续RecoveryRequired，不能创建替代锁域。同一进程/文件故障bank在Unix也实际执行kill、rotation与恢复，使用各平台真实的rename/canonical alias语义；Windows专属F2/noDELETE/reparse拒绝断言必须在原生Windows执行，不以早退或条件忽略代签。

正式Windows CI必须执行非零真实父子进程用例：持锁新进程拒绝、TerminateProcess后新PID获得同owner并恢复已ACK帧、未确认body/guard阶段、rotation/inventory、known metadata与新FileId替换、路径/reparse及CRC/截尾拒绝；仅cross-compile、历史hosted_access锁测试或Unix故障bank不代签。Runtime后端只交付现有sequencer/Writer/Reader闭包，CAS可信manifest与IWS物理页仍需各自Windows后端；完整Host/RootSet/worker与默认切流另验。Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4、O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39。

### 4.3 两档单写者隔离与四步确定性冷启动恢复状态机
- **运行剖面一：`LocalFlockSequencer`（本地单机 / 单主机受控服）**：数据目录 `LOCK` 文件通过内核 `flock(LOCK_EX | LOCK_NB)` 强排他；外部守护进程在重启拉起新实例前须经 `waitpid` 确认旧进程已终止，单机内物理杜绝并发写者。
- **旧宿主迁移边界**：实时宿主实现归属 `oasis7_runtime_host`，原生离线生成和 TCP 回放归属 `oasis7_chain_runtime`，两边共用 `oasis7_runtime_host::viewer` 的编解码与只读投影。`oasis7_viewer_runtime` 只保留客户端 DTO/transport。现行受管 Linux 世界由 `oasis7_local_server --profile=local` 持有 Stage S1 写入权和 HTTPS 入口。外部网关不读取节点目录。以下仅记录切流前的锁边界：旧 generated-world profile 与独立 local profile 对同一世界根统一使用 `root/world` execution 目录的既有 `ExclusiveDirectoryProcessLock`（`<execution-world>.lock.guard` 及 owner 记录），在任何 bootstrap/恢复写入前获取并贯穿宿主生命周期；只读 execution observer 不获取写锁。本片仅统一这两个现有活跃 profile，双向冲突与退出后恢复单独验证。StageS1 库的 `LocalFlockSequencer` 仍使用其真实 `LOCK`、`BINDING`、`LEASE` 协调身份，本片不改该合同，亦未将其与 legacy execution 锁接线。后继 Host 切流必须由唯一 owner 统一或同时持有实际排他边界，证明与旧 profile 不会对同目录双写；不能以两套互不相见的锁宣称组合互斥或完整客户端切流已完成。
- **运行剖面二：`EpochFencedSequencer`（云端共享存储高可用单主）**：选主协调层（轻量单行租约表或 etcd）仅保存 **`32 B` 租约元组 `(world_id, active_epoch: u64, lease_deadline_ms: u64)`**。新主上任先原子递增 `active_epoch`，WAL 存储层硬性拒绝任何 `frame.leader_epoch < active_epoch` 的写入（返回 `StaleEpochRejected`），即使旧进程从长时间 `SIGSTOP` 冻结苏醒也会在首次写盘边界被拦截并立即自毁退出，无需跨进程接管半完成请求。
租约校验、WAL写入与同步必须处于同一实际内核锁窗口。锁证据绑定canonical owner目录和当前名称对应的regular inode；租约或本地LOCK叶为symlink、被替换、WAL属于无关目录、epoch或期限不匹配时，在任何WAL副作用前拒绝。既有CommandWal的目录必须与锁owner精确一致，不能接受父目录锁和子目录锁同时授权同一WAL；后继独立子profile若需父owner，须在自身创建/恢复时固定并核该owner，不能放宽通用permit。数值相同的epoch不能给另一profile写入授权。锁owner不公开可unlock/clone的原始File引用，借用的持锁事务不得脱离原锁生命周期；旧CommandWal提交与后继AnchoredWriter共用该入口，回执必须等待同窗口内sync完成。此约束只证明既有本地file-lease sequencer的实际事务绑定；持有flock的冻结旧主仍可能阻塞新主，不能据此声称云端存储边界external epoch CAS硬拒或HA已完成。真正Cloud32B协调元组与storage fencing、Windows及真实跨主机共享卷语义仍须分别实现验证。Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4、O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39。

- **四步确定性恢复流程（目标冷启动耗时 `< 200 ms`，100% 纯内存字节流单测可穷举验证）**：
  1. **Acquire & Fence**：获取排他 `flock` 或原子递增 `active_epoch` 隔离旧写者；
  2. **Load Baseline**：读取 `LATEST_CHECKPOINT` 装载最近一次完整 `WorldState`、`ModuleStore` 引用与 `DedupTable`（无检查点则初始化创世态）；
  3. **Scan & Self-Heal Torn Tail**：从 `wal_next_offset` 顺序扫描后续 WAL 段并逐帧验证 `frame_len` 与 `crc32c`；仅最新段 EOF 处、头校验通过且 tick 高于可信已确认水位的半帧可截断；完整载荷 CRC 失败、头校验失败及已确认帧残尾均保留现场并拒绝开放服务，不从末尾位置推断尚未签发回执；
  4. **Deterministic Replay & Open Gate**：对所有完整帧依序调用 `apply_ordered_batch()` 追平至最新已提交 Tick，核对状态根无误且当前服务闸门全部通过后开启 `oasis7_world_service` 读写端口。

## 5. Current implementation boundary and target gap
Current code/doc contracts already bind ordered actions, roots, committed execution records, artifact hashes, ordered registry/module-lifecycle events, checkpoints, and canonical replay. Public direct module call/command, trusted capability command, and governed registry/module-lifecycle proposal apply now prepare typed projections against a borrowed immutable base and publish only after state/manifest/registry/artifact/schedule/cache-invalidation/journal/allocator/backpressure/consensus validation succeeds. The governed proposal seam preserves sorted lifecycle-event order followed by `ManifestUpdated` and `Governance::Applied`, then installs the prepared batch once; post-prepare failure injection proves that none of those projections become visible on failure. Native tick migration has also begun at the nested-reducer boundary: factory depreciation, native due-economy completion, and due material-transit completion now derive deterministically sorted event bodies from an immutable world view before canonical publication, with non-mutation regressions. Due-economy preparation preserves the build-before-recipe phase boundary and each phase's priority/ready-time/job-id ordering. Material-transit preparation additionally projects replay-deterministic SLA counters in the same due-job order and installs that projection only after every completion event has been appended. Agent-claim epoch processing uses a narrower prepared-decision seam: it prepares at most one event against the current state, publishes it, then re-reads claim and balance state before any follow-up so same-owner upkeep funding, grace, release, reclaim, and refund provenance retain their required sequential semantics. These are composable precursors, not a root batch commit; public step wrappers still provide their coarse cloned-`World` rollback boundary. Authority-drift and post-prepare failure injection also cover direct module state/output rollback; existing-format `ModuleCallFailed` audit events are recorded separately only after staged business mutations are discarded. The overall execution capability remains `partial`, because step/tick and remaining lifecycle/recovery entrypoints, persisted instance-state alignment, recovery/replay, durable external effects, and receipt/outbox publication are not one proven transaction boundary. The current contracts also do **not** yet prove the broader target end state: signed per-validator re-execution results; a persisted/verifiable >2/3-stake BFT commit certificate; prevote/precommit rounds, locks, timeout/view-change; protocol-versioned in-process/IPC conformance; governed runtime-manifest activation readiness/rollback; light-companion proof verification; or the complete checkpoint/disaster-recovery trust chain. These are implementation and verification gaps, not claims of present network readiness. Restricted starter-grant expiry now follows the same immutable preparation pattern: eligibility, balance-derived expiry amounts, metadata, and BTreeMap account order are frozen before sequential canonical publication. This remains a nested precursor under the existing root rollback boundary. Threat-heatmap preparation follows the same composable boundary: `prepare_threat_heatmap(&self)` derives a fresh `BTreeMap` from the immutable world view, while `refresh_threat_heatmap()` installs that prepared map once. The pure preparation is covered for snapshot, journal, and prior-heatmap nonmutation; this exposes composability only and does not claim new root transaction atomicity or alter War/Crisis semantics.

Direct governance and safety mutators likewise use bounded prepared publication seams (none claiming a whole-World root transaction; post-prepare failures leave sidecar maps, `WorldState`, allocators, journal, backpressure, and tick consensus unchanged, and sidecar maps remain outside the canonical `WorldState` root projection except where noted):
- **Emergency brake & finality epoch snapshots**: Brake activation/release preserves guardian validation and activation-max/release-`None` reducer semantics; finality epoch snapshot set/remove shares predecessor, normalization, and removal-drift checks with replay reduction.
- **Governance proposals (create, shadow, approve/queue, emergency veto)**: Proposal creation previews proposal id/era and shadowing stages `ShadowReport`, preserving caller manifest/patch/status/hash checks and replay rollover; approval/queueing stages the ordered `Approved` + `Queued` pair (or single `Approved` on reject) with bounded-journal eviction; emergency veto stages the rejected proposal sidecar under existing guardian, approved-status, and queued-state checks.
- **Identity penalties (apply, appeal, resolve)**: Application previews the next penalty id without consuming the allocator on invalid stake/duplicate/signer errors and overlays sorted absent-profile insertion in the borrowed `WorldState` root projection; appeals stage immutable replacement records preserving appellant/reason, `Applied` status, deadline, legacy detection-field backfill, and evidence-chain hashes; appeal resolution stages both the penalty replacement and overlaid target identity profile (slash refund/restoration on accept, timestamp-only update on reject).

Standalone public action-, event-, and tick-module routing share the borrowed `TrustedCommandStage` preparation seam without claiming a root `ExecutionTransaction` for `step()` or outer nested paths:
- **Action-module routing** stages module state, effects, emits, runtime charges, cache-miss additions, allocators, journal, and the single tick-consensus candidate across the sorted invocation set, checking the durable grouped base-head (state, journal, authorization, policy, artifacts, scheduling, consensus, governance; stale head returns `DistributedValidationFailed`) before single installation. Module faults discard staged business output before emitting one `ModuleCallFailed` audit; post-prepare infrastructure failures install nothing and emit no audit.
- **Event-module routing** stages input event bytes and post-event context with the same module/journal/consensus fields and grouped base-head check across the sorted subscribed set while preserving process-local cache entries and wall-clock telemetry; tick schedule and routing metrics remain separate.
- **Tick-module routing** stages due schedule removals, wake directives, deterministic routing metrics, module business output, cache-miss additions, allocators, journal, and backpressure without a consensus candidate (`run_modules_for_current_tick()` owns the single final tick record, so only a finalized checkpoint is a replayable starting cut). Scripted-sandbox non-empty C→T schedule wake/clear, tamper rejection, and continuation-call recovery are covered in `crates/oasis7_runtime/src/world/snapshot.rs`, without closing metric reconstruction, real WASM, governance signature rollback, independent-environment, IWS Host, full-matrix acceptance, or the [earlier-checkpoint recovery target](#runtime-journal-suffix-recovery-design); due-record preflight errors retain direct metric recording while leaving the schedule unchanged.

Gameplay-cycle migration is stage-scoped: economic-contract expiry now freezes the due atomic-contract set, contract-id order, status-derived reputation deltas, and event bodies from an immutable view before publication. Governance proposal finalization is prepared only after those economic events apply; it freezes the sorted due proposal keys and the vote-derived winner, quorum, threshold, and final event payloads from that immutable post-economic state before publication. Crisis lifecycle then prepares at most one deterministic auto-spawn event from the post-governance state and publishes it before freezing the crisis-id-sorted timeout vector from the resulting state. War conclusion deliberately uses a narrower one-event decision: it prepares the lexicographically first due active war from the current post-crisis state, publishes that outcome, then re-reads resources and reputation before preparing the next due war. This preserves both contract-expiry effects and earlier war participant outcomes in later scoring and settlement. Active gameplay-module lifecycle directives follow the same one-directive boundary after their envelope is decoded: each directive is translated against the current immutable state into zero or one domain event, published canonically, and only then may the next directive resolve state-derived fields such as the war loser fallback; zero-point meta grants remain no-ops and malformed envelopes retain their existing module-failure path. These stage-local prepared decisions and vectors remain composable precursors under the outer cloned-`World` rollback boundary, not a whole-cycle or root transaction commit.

<a id="61-institution-migration-test"></a>
<a id="62-unified-executiontransaction-architecture-p0"></a>
<a id="621-explicit-transaction-and-typed-delta-model"></a>
<a id="622-disposition-and-idempotency-contract"></a>
<a id="crates-oasis7-retirement-matrix"></a>
<a id="module-instance-command-design"></a>
<a id="module-layering-and-core-contracts"></a>
<a id="rejected-movement-settlement"></a>
<a id="runtime-generation-persistence-design"></a>
<a id="runtime-journal-suffix-compatibility"></a>
<a id="runtime-journal-suffix-recovery-design"></a>
<a id="runtime-journal-suffix-validation"></a>
## 6. Architecture status, migration proof, and execution boundary
本节正文（含架构分层、迁移证明、统一执行事务、模块命令与日志后缀恢复边界）已按 #6507 拆分至同目录分册 [`design-architecture-and-migration.md`](design-architecture-and-migration.md)，此处保留既有稳定锚点以维持上下游引用与本地可追溯映射。

## 7. 集成点
- `doc/p2p/prd.md`
- `doc/world-simulator/prd.md`
- `doc/testing/prd.md`

## 8. 专题导航
- 核心治理进入 `governance/`
- 模块发布与实体进入 `module/`
- 运行时行为进入 `runtime/`
- 执行器与 ABI 进入 `wasm/`

## 9. ModuleStore persistence / restore boundary
- The default world directory owns one module-store closure: registry, manifest metadata, and content-addressed wasm artifacts. `save_to_dir` / `load_from_dir` are the normal route; compatibility `*_with_modules` entrypoints do not establish a parallel format.
- Restore accepts legacy directories without a store; an existing store validates registry/manifest/content identity and reports structured corruption or missing-dependency errors. The [retirement/shared-content design](module/module-lifecycle.md#module-retirement-and-shared-content) adds verifiable retired-state handling and preserves distinct manifests sharing H; these targets are not satisfied by ignoring missing bytes or using one H-keyed metadata slot for every manifest.
- Recoverable action retirement requires the [versioned journal fact](module/module-lifecycle.md#module-artifact-retirement-journal) to commit atomically with its matching destroy event and sidecar transition. Pre-destroy-checkpoint plus successful-action-tail recovery must rebuild the same retired closure as a post-destroy checkpoint, without repeating fees; legacy raw destroy replay remains state-only. This writer/replay-reader extension is a target, not an existing `ModuleArtifactDestroyed` guarantee.
- `load_module_store_from_dir` uses a sparse prepared replacement: it loads and validates every sorted registry record into owned registry/set/byte values, then installs those three values once. No `World` clone is required, validation error priority is unchanged, failed hydration preserves the live cache and all world authority, and successful hydration preserves the existing cache policy.
- Raw logistics topology, direct transfer, and material-transit events use separate prepared transition modules. Start and completion preserve the reducer's validation order while staging only touched ledgers, route reservations, pending/settled identifiers, path authority, receipts, affected agents, and progress. The borrowed state projection includes the one generic actor mailbox route before hashing; installation is infallible and replay invokes the same transition helpers. A settled duplicate therefore remains a business-state no-op while its published root still commits the one routed mailbox event.
- Raw factory and recipe lifecycle events use separate sparse prepared transitions. The recipe transition stages only touched pending/settled jobs, factory state, material and power ledgers, logistics paths, actor activity, progress, and quote sinks. Replay shares the same pure preparation and infallible install path; idempotent completion and terminal validation-block events preserve business state while the prospective root still includes the single generic actor mailbox route.
- Raw core agent/body, observation, gameplay-policy, and material-profile events use a full-event-bound sparse transition over one touched agent, compatibility world materials, optional policy/progress, and one optional profile. Preparation owns all fallible body-item and profile validation; installation is infallible and replay shares the same transition. `ActionRejected` remains a no-state, no-route event, while every routed success is included once in the prospective agent mailbox root.
- The canonical append seam is fail closed: every world-event body must resolve to an explicit prepared classification before any reducer, event allocator, journal, retention, backpressure, or consensus work. Intentional no-state deltas retain and compare the complete body, and the former unbound generic route-only delta has been removed. This is an exhaustive publication-classification boundary, not a claim that every outer multi-event workflow is one transaction.
- Factory lifecycle publication uses a separate prepared transition with optional sparse factory upsert/deletion, build-job replacement/removal, settled and retired identity insertion, touched ledgers, affected actor, and projected progress. Build completion and retired recycle duplicates retain raw idempotency while prospective roots include their one declared mailbox route; maintenance/recycle validation and material preflight finish before any prepared state is installed.
- Raw single-event `ModuleEvent` publication reuses the governed lifecycle projector against owned registry/artifact/schedule values and records targeted subscription-cache invalidations; `ManifestUpdated` prepares the replacement manifest and its state-root projection. Both pass allocator, journal retention, consensus validation, and the post-prepare failure seam before an infallible install. Missing-record activation errors no longer leak an active mapping, while legacy informational fields and overwrite behavior remain unchanged.
- Restricted-admin registry updates and validator admission submit/approve/activate/revoke events use a full-body-bound prepared governance delta. Preparation preserves legacy validation priority and synthetic revocation behavior, and a borrowed state serializer overlays only the four touched registry/admission/identity fields when deriving the prospective consensus root; installation is infallible and does not clone `WorldState`.
- Raw proposal status events use one full-body-bound sidecar delta and shared pure status projectors. Because proposals remain outside canonical `WorldState`, their prospective consensus root is unchanged; the normal Approved-to-Queued pair and the governed module/manifest/Applied batch retain their dedicated multi-event publication paths.
- Raw resource/data/access events use a dedicated sparse projector. Validation reads canonical state, stages only touched agents plus one permission-owner or authenticated-nonce player entry, and projects compatibility material normalization without cloning `WorldState`. Root derivation overlays the routed AgentCells while installation remains unrouted, allowing the existing publication/replay router to deliver each mailbox event exactly once.
- Raw power redemption outcomes use a separate full-event-bound projector. A redeemed outcome stages one node balance, the reserve, one nonce and touched AgentCells; a rejected outcome stages only optional activity. The borrowed root overlays the target-only route and compatibility materials, while replay and publication share the same unrouted infallible install.
- Raw node-points settlement uses a dedicated full-event-bound compound projector. It preserves settlement, mint-policy, epoch-budget, bridge-distribution, treasury, account and supply validation order while staging sparse node/account/treasury/budget/bridge replacements plus the full append-only mint list and supply value. Publication computes the prospective root from borrowed untouched fields, crosses the failure seam, then installs infallibly; replay and action preview share preparation, and the event intentionally has no mailbox route.
- The five raw main-token monetary core events share a full-event-bound sparse projector while retaining separate reducer semantics. Genesis may replace the empty account/bucket maps; vesting and transfer touch only their accounts, bucket and nonce; epoch issuance touches supply, its issuance record and treasury entries, while fee settlement touches supply and its treasury entry without changing issuance records. Root serialization preserves canonical field order and projects only the existing beneficiary/source route, while installation stays unrouted and replay/action previews reuse the same preparation.
- Policy scheduling and treasury distribution use a separate full-event-bound governance-monetary projector. It stages scheduled-policy or treasury/account/supply/distribution-record updates with compatibility materials at their canonical root fields, installs without routing, and is reused by replay and action previews.
- Restricted starter-claim publication uses a dedicated full-event-bound projector for pool top-up and grant issue/expiry/revoke. It stages sparse treasury, beneficiary balance, supply, grant/top-up record and compatibility-material updates, projects the existing controller/issuer route exactly once, installs unrouted, and shares preparation with replay and action previews.
- Raw starter OC claim publication uses a standalone full-event-bound projector. It stages the claim, account, supply, optional treasury entry, target activity, and compatibility materials; the borrowed prospective root includes the existing raw-agent route exactly once, while publication and replay share the same unrouted infallible install.
- Claim release requests, grace entries, and idle warnings share a lightweight full-event-bound projector. It stages one claim plus release-only claimer activity and compatibility materials, projects the existing claimer route once, and leaves target activity, monetary state, and the outer epoch cursor untouched; release action preview reuses pure preparation.
- Agent claim creation and upkeep settlement share a full-event-bound economic projector. It stages the claim and processed-epoch cursor together with the claimer account, supply, sparse treasury, claimer activity, and compatibility materials; the borrowed root projects the existing claimer-only route once, while publication installs the unrouted delta infallibly and replay and claim-action preview reuse the same preparation.
- Claim release and reclaim terminal outcomes use a separate full-event-bound projector. It validates refund provenance and destination before staging claim deletion, sparse account/treasury/supply changes, the processed-epoch cursor, claimer activity, and compatibility materials. The prospective root includes the claimer route exactly once; tick event derivation remains sequential and raw reclaim reasons remain informational.
- Economic-contract open, accept, settle, and expire events share a full-event-bound sparse projector. It preserves raw overwrite and payload authority while staging the contract, overlapping participant AgentCells, world treasury resources, reputation, pair cooldown, reward windows, and compatibility materials. Action preflight and replay reuse preparation; expiry remains contract-id ordered and event-sequential, and the existing raw actor alone receives the routed event.
- The six simple capability-admission events reuse the batch projector through a standard full-body-bound publication delta containing grants, revocation/identity state, invocation contexts, budget accounts, and the derived authorization root. Grant projection shares the replay reducer's body, issuer, revocation, parent-chain, and immutability validation order. Compound command and effect-receipt events are deliberately excluded because their atomic boundaries include world state, journal-head, and effect queues.
- Module instance identity/version/hash, owner, install target, active state, and install time are persisted for replay routing. The [instance-upgrade design](module/module-lifecycle.md#instance-upgrade-version-reuse) separates exact registered-target reuse from instance migration and validates the source against that instance. Existing compatibility/prepared-publication slices do not prove rolling A/B upgrades; [independent recovery cases](module/module-lifecycle.md#module-lifecycle-recovery-validation) remain required.
- Gameplay validation, active-slot planning, readiness and restored projections share the [derived mode key](module/module-lifecycle.md#gameplay-mode-key-design), without rewriting raw manifest bytes or their identity. This closes a target consistency gap, not a claim that current raw-string comparisons are already unified.
- Alliance/war raw publication uses a full-body-bound sparse projector staging touched alliances, wars, participants, reputation, and compatibility materials, deriving the canonical root through borrowed untouched state plus the existing route before the failure seam, and sharing reducer semantics across replay and action preflight.
- Governance proposal, crisis, meta-progress, and product-validation events use four narrow prepared projections behind one publication dispatch type, staging only touched records and AgentCells with borrowed routed canonical serialization before unrouted installation and shared replay semantics.
- Runtime anchors are `crates/oasis7_runtime_kernel/src/module_store.rs`, `runtime/error.rs`, `runtime/tests/persistence.rs`, and `runtime/world/module_store_load_transaction_regressions.rs`.

### 9.1 Chain Observer 本地只读加载
当前外部网关经认证 World Service 读取已提交状态，不接受本地 execution root 或节点状态地址。以下保留历史只读加载合同，仅适用于迁移前的 observer 实现。Observer 只接收带不可变 generation index 的 checkpoint。capability reader 对中间目录逐组件 no-follow、对末文件只读 no-follow，并检查普通文件、输入、解码、累计、单缓冲分配和元素预算。捕获的 generation 固定 manifest、segments、CAS archive 与恢复元数据哈希；writer 发布新代不会使仍然完整有效的旧捕获失效。缺少可验证 checkpoint 时等待 writer，禁止回退到无绑定的多文件加载。候选从一开始不附加 persistence，不写审计、缓存、GC 或索引，不执行 journal 尾部恢复或裁剪队列。cognition 必须修改才能恢复时返回 `RecoveryRequired`；经济配置保持 checkpoint 原值。每个 Viewer 最多一个加载 worker 和一个最新待处理目标；source epoch、逐块取消检查与安装前来源/水位检查阻止旧来源结果安装。加载失败保留已有展示，同一水位不同权威内容被拒绝。部署目录仍由受信 writer 管理；目录能力和 no-follow 不提供对具有本地写权限的恶意进程、hardlink 或原地内容修改的隔离。默认输入单文件为 64 MiB、单 blob/缓冲为 128 MiB、累计读取/解码/组装为 512 MiB；预算不足拒收而不修改世界。

### 9.2 设计风险与维护边界
高复杂度专题须在对应 `*.design.md` 维护细化合同并由 `prd.index.md` 可达，避免模块根 `design.md` 膨胀或将历史兼容锚点误判为当前活跃执行入口。

## 基础设施设计承接与验证视图
本视图补充既有 §§3–6/9，保留其边界、阶段、接口、错误优先级、兼容与原子/非原子区别。owner runtime_engineer；原视图输入审读基线为 nil-studio/oasis7@f9d5a552d9af04c1b1398262808198a58e560230，本次普通 generation 增补与失败语义修订采用[保存合同](#runtime-generation-persistence-design)所列基线。这里只固定目标设计和验证要求；现有实现仍由 §5/§6.2.4 的 partial 和具体入口限定。它不定义 BFT 算法、外部 DTO、工业 schema、成本/容量数值、UX 或 release authority。外部 P2P 的未合并草案不是本设计输入。

<a id="runtime-authoritative-timeline-continuity"></a>
### 单一权威时间线与空队列推进边界
Trace refs: O7-REQ-83d8d112-36ea-4481-9fcc-47ee0c0dcbd4；承接 [持续的单一权威时间线][r9]。formal 执行入口（`formal_execution_tick.rs`、`driver_formal_tick.rs`）将后继 tick 严格绑定到已获资格的父 snapshot/time 与前进高度，旧 tick 不可重写，普通本地 `step` 不得插入或分叉出第二条 formal 时间线；即使当前没有直接玩家动作入队，权威 `step` 仍按同一世界规则顺序结算到期工业任务、物流与 gameplay 周期。当前代码仅覆盖单一逻辑时间线与空批到期推进子范围；无人输入下的正式网络持续出块调度、tick 物理时长/暂停语义及跨主机恢复仍为待验证目标边界。

<a id="runtime-deterministic-design"></a>
### 确定性执行与证书绑定
输入 producer 是已认证的 canonical committed context：world/parent/ordered action、action root、governing manifest 与适用 proof；proposer output 仅候选。runtime 从同 parent 准备执行结果并绑定 execution hash/state root/receipt-journal，P2P 验证同 world、合法历史 authority profile/epoch 与适用提交证明；`bft` 额外验证 validator epoch/threshold/round certificate，每个 active validator 在 attestation 前重执行并比较。缺 proof/artifact、root mismatch、越权、超限或输出 fault 不能 vote/commit 或本地修补越过。§6.2.1 buffer 统一暂存业务状态；§6.2.2 rejected/faulted 不冒充成功或业务可继续。in-process 和未来 IPC 使用相同 conformance/replay 输入，transport 不授予额外权威。已有 bridge/local tests 仅证明各自有界场景，完整所有活动验证者及 BFT 是 target。

<a id="runtime-pending-design"></a>
### 待决持久化与恢复重审
Trace refs: O7-REQ-67149303-7f84-47ad-830f-8d655b6a64c7；承接 [通用 pending 不取得资源或生产顺位][r10]。提交接收与 canonical execution 是两个状态边界。通用目标字段已由 [PendingIntentV1 / IntentDecisionV1](module/module-lifecycle.md#sr2-pending-contract) 唯一定义；[持久准入与恢复](module/module-lifecycle.md#sr2-pending-admission-recovery)进一步绑定 exact signed 原件、admitted hash、原请求/去重索引、owner/stream 内的 admission 位置及后续 canonical decision。Runtime persistence owner 负责成组保存与恢复，P2P 负责适用 profile 的持久和证明条件；现有 effect queue/cognition journal 或 volatile Received 不冒充这组目标实现。

入队/重连/status read 不扣资源、不授予资格、不推进工业/W 或后续依赖。恢复必须先通过服务闸门，再从 fresh canonical snapshot 读取当前权限、资源、原期限、manifest 和前置条件，在 canonical 顺序重审，原子产生生效 receipt 或无效果拒绝/过期/重规划处置。crash 前后不能静默丢失、结算或改变原请求；pending 原件、去重、winner/losers 和 receipt 应落在 §6.2.3 同一完整 generation/历史边界，不能拼接混合 generations。原件/历史缺失时保留恢复阻塞，不能推断没有发生。消费者按 [API 目标处置与关系映射](../world-simulator/llm/external-agent-game-api.design.md#api-intent-results)读取真实状态；无效果决定没有 module success receipt，无完成时间或退款新承诺，withdrawal/replacement 不获单方面取消权。上述“无效果、恢复后当前条件重审”只适用于尚无固定 execution continuation 且已核实无效果
的 pending；没有 finality 回应或原回应丢失不构成该事实。Unknown 先核对原持久记录，
不得释放原 nonce 或据此新开动作。已固定原决定的执行中崩溃，适用下节的原输入恢复。

<a id="runtime-controlled-candidate-recovery-receiver"></a>
### 受控权威原决定恢复的接收边界（目标）
Runtime 接收 [P2P 原 candidate 恢复 v1](../p2p/design.md#des-p2p-original-candidate-recovery-v1)：
精确原 Snapshot/Journal、签名输入、nonce/reservation、已决定 context、时间/随机输入及
native/WASM/规则工件必须在执行前形成双端持久闭包。恢复先处理已决定、qualified 或
published 事实；只有缺原 candidate 且闭包完整时，才在 detached World 以相同原 parent、
版本和决定输入重建。原 admission 及 reservation 不在当前 snapshot 上重算，也不再次扣除。
缺材料、冲突 root 或旧工件不可执行保留原身份并 `recovery_required`。本目标中的 candidate 重建可调用精确原版本的纯执行器/WASM；它和 §6.2.3 的 canonical
history replay 分属不同阶段。后者继续只应用已提交历史，前者只构造未发布的内存候选；
二者都不得新调 LLM、读取外部实时条件或触发 dispatcher。重建的业务状态、结果、nonce、
里程碑和 outbox 沿一个完整 generation 发布，外部派发仍由提交后的既有幂等合同主责。
已经固定的 continuation 必须在后继版本/epoch activation 前收敛，不被 activation 重新选版。正式 authority、控制记录类型及五路 API 的 proof/version 规则由
[P2P 正式受控权威 v1](../p2p/design.md#des-p2p-formal-controlled-authority-v1) 主责。
Runtime 仅从验证后的 ActiveAuthority 和同记录 proof 构造正式 CommitRef/可发布结果；
工程 scope、配置、WorldService 服务签名和本地重执行成功都不能代替正式证明。
现有 guarded-local 在完整 candidate 未落盘时仍停写；本节是尚未实施的接收目标，
不把原工程回归、普通 v1 客户端或部署状态升级为正式能力。

<a id="runtime-lineage-design"></a>
### 互斥胜者与原子处置
专业域负责标记同 lineage 的互斥成员及允许的 withdrawal/replacement；Runtime 按 [领域关系与原子发表](module/module-lifecycle.md#sr2-lineage-publication)验证显式 `exclusive_set_id`、原前驱 identity/hash、checked generation 及当前授权，不从相同 payload、ActionId 或 retry 推断互斥。字段/编码仍由该页及 WASM 原 authority 定义，排序复用 P2P 的 canonical ordered input；admission 位置与关系名称不提供优先级。canonical ordering 后在一个 root transaction 内检查尚无 effect-bearing winner、当前成员有效，暂存业务效果、winner、其 receipt、全部已登记且仍待决互斥成员的终止处置和同集合不能再次生效的 winner 索引，全部 prepare 成功后统一 publish；没有 inner commit 或业务效果先行的 loser repair。迟到/重复先查原终态，已有终态保留原决定不变；首次尚待决原件受同一已提交 winner 约束，只能无效果处理，不能借未建 loser 行再执行。若首个成员仅被 rejected/expired/replan 或无效果终止，只结束它自身，不占 effect winner，不取消其他/独立请求，也不被后来的 winner 改写为 loser。失败/commit uncertainty 服从 §6.2.2；retry/replay 读取原 winner/disposition，不产生新 effect/receipt。持久重启必须恢复一致 winner+effect+loser 状态，否则 fail closed。既有单操作 idempotency/签名验证是必要子能力，不能代替此目标仲裁。上述 pending/lineage 目标的设计核对输入为 `4c80cd131adb1b3a37323a42bad847c2d7836ce2`；2026-11-06 补充跨域桥接，未运行实现。验证沿 [GWSC PL01–09](../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-pending-lineage-combination)及 [API/Agent/Viewer 原结果方法](../testing/manual/external-agent-runtime-contract-validation.manual.md#api-intent-results)，分别核持久接缝、当前重审、双序/同块仲裁、已知/迟到成员、独立正例和当前读权；不以单叶局部回归关闭根 SC-5。

<a id="runtime-version-design"></a>
### Manifest activation 与历史回放
Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；承接 [REQ-DWE-004 / AC-DWE-004](../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。以下是 Runtime、P2P、WASM、存储与消费者的组合目标；字段仍由 [VersionActivationV1](module/module-lifecycle.md#sr2-activation-contract)、[执行 core / wrapper](wasm/wasm-interface.md#sr2-execution-contract) 和 [P2P 合法 profile][r8] 拥有。本节不新增 wire、证明格式或第二套激活账本。

<a id="runtime-activation-closure"></a>
#### 激活依据与可执行工件闭包
| 输入与主责 | Runtime 必须验证的组合关系 | 缺失或冲突时 |
| --- | --- | --- |
| 治理与 P2P 的激活记录及 canonical 历史 | 同一 world/branch 的合法授权、前序 activation、base/new manifest、from/to execution version、inclusive 生效边界；正式证明绑定该 activation core 与其 canonical 位置 | 保留原已确认历史，阻断依赖该激活的新执行或恢复；配置、本地安装和客户端版本不填补证明 |
| WASM/发布 owner 的 manifest、ABI、schema、计量与迁移工件 | 精确 module/version/hash、artifact identity、schedule digest，以及实际适用的 native executable/target/features/config；有迁移时包含其输入 schema、程序和输出限制 | 拒绝以同名模块、当前编译结果或当前 schedule 替换原绑定；原发布合同允许取回原件后逐项复验 |
| 存储 owner 的受保护引用闭包 | 当前执行、未收敛 continuation、保留 checkpoint/journal 和历史 replay 所需的原件均可按原身份读取；读取范围与证明属于同一历史切点 | 停止相关准入/恢复，保留原请求与材料；不得先回收旧版本再宣称可恢复 |
| Agent、API、Viewer 的结果消费者 | 原请求、linked replacement、正式 receipt/无效果处置与各自 manifest 的关联，读取仍满足当前权限 | 返回具体未确认原因及合法下一步，不用较新页面状态改写旧结果 |

选版从独立可信历史锚开始，核对目标 block 之前及该边界适用的连续激活链。必须能证明所选记录是该 block 的唯一适用记录：验证 predecessor/base/version 连接、canonical inclusion 和至目标位置的完整范围；只有“查到一条合法旧记录”不能排除遗漏的较新激活。激活的 `finality_binding.canonical_block_height` 必须小于或等于 `effective_canonical_height`；相等允许同块激活，正式包含晚于生效边界则拒绝，即使该迟到记录的签名有效，也不能追溯改写已确认历史。这约束正式包含位置，不要求节点在 H 前完成本地取件或安装。范围缺页、分支不一致或同一边界存在冲突绑定时保持阻断，不按本地时间或排序取首项。初始激活沿合法 genesis/profile，不能把普通升级当新世界。节点可提前校验并预置新工件，但这不授予激活权。实际 canonical 边界到达后，缺新工件或不支持新 ABI 的节点停止对应执行/attestation，不把边界推迟到本机升级完成，也不继续用旧版本计算新高度。新旧软件只能在都能按同一 governing manifest 产生相同语义时混合运行；否则沿既有协调协议升级/fork 路径。取材和 pin/GC 使用现有存储预算与引用规则；超限或原件不可得是明确 blocker，不能通过无界扫描、换世界或省略依赖恢复服务。

<a id="runtime-activation-first-inclusion"></a>
#### 首次正式区块选版与原决定恢复
设同一合法激活 A 将 M0 切至 M1，生效高度为 H。首次正式包含某 intent 的 block 高度小于 H 时用 M0，在 H 或之后用 M1；同高度中不能让提交时间、action 排序或客户端声明另选版本。执行准备可以根据候选位置与已校验的激活 core 计算预期结果，但此时只有暂存结果。发表前，P2P 的正式证明必须确认实际 block、适用激活和同一 execution core；激活与执行同块时验证共同 inclusion，较早激活则验证其连续历史。core 不嵌入包含自身结果的未来 block hash，继续使用 detached wrapper，避免为取得证明形成递归依赖。

| 原请求的已核实阶段 | 选版与恢复动作 | 不得替代的边界 |
| --- | --- | --- |
| 尚无固定 execution continuation，已确认无效果 pending | 首次进入正式 block 时按其 governing manifest 的当前权限、资源、期限和前置条件重审；跨 H 则使用 M1 | 入队、旧 quote、旧缓存或客户端兼容声明不保留 M0 资格；不兼容只能无效果拒绝/过期或明确重规划，不能静默翻译 payload |
| `controlled_single_authority` 已有固定原决定但尚未完成提交 | 按[原决定接收边界](#runtime-controlled-candidate-recovery-receiver)恢复原 position/parent/version/输入及 nonce；先收敛该 slot，再允许后继激活 | 不在新高度把旧 continuation 重新 admission；该受控 profile 的未收敛 slot 阻断后继，不将这条串行 slot 规则推广为 BFT 候选协议 |
| 提交是否完成未知 | 先查询原 identity 的持久决定与正式证明，再进入查明的阶段 | 缺回应不等于无效果 pending；不能换 nonce、请求或 manifest 重做 |
| 已正式提交 | 原 block、activation、manifest、receipt 和费用绑定不变 | 新版本、新权限或重连不能回溯改写历史；只读授权变化与历史执行是否合法分别判断 |

准备的版本与实际允许提交的位置不一致时，只有尚无 canonical 决定且未固定 continuation 的候选可以整体丢弃，再基于合法上下文准备。一旦已有正式区块或固定原决定，就保留原身份、位置与绑定；冲突进入隔离核对，不能因本地未落盘而重选输入或版本。业务状态、资源/费用、事件、receipt、lineage winner/loser 和版本引用在同一完整事务内发表，不允许先提交旧版本部分效果再补新版本。缺正式证明时可以保留本地待决诊断，不能伪造 finalized rejection 或成功 receipt。

<a id="runtime-activation-history-vectors"></a>
#### 计划激活的历史验证向量（目标）
普通和分页入口须从同一已验证历史取得[治理及激活证明](module/module-lifecycle.md#activation-governance-evidence)、[签名身份](module/module-lifecycle.md#activation-artifact-identity)与[计划正文](wasm/wasm-interface.md#rule-plan-activation-binding)。固定 world、branch、权威 profile、目标高度与块 ID，按该 profile 验证自可信锚至目标的连续前缀，包括无升级的位置。受控位置须能对应原决定与已发表证明，不能用本地 Tick 或缓存高度换算正式高度。下表各例独立，设 M0 有合法初锚，升级 A 在高度 12 生效并选择 M1。

| 输入 | 预期判定 |
| --- | --- |
| 10 已正式包含 A，11 的 checkpoint 只保留 M0 | 11 仍执行 M0，提前包含不能改变生效高度。查 12 时回到 10 之前的可信锚复验原包含证明及后续连续区间，核对应用清单与 A 后选 M1。仅凭 11 的快照不得选版 |
| 12 同块包含 A 与首次执行 | 准备结果仅暂存。共同证明须把 A 和执行 core 绑定到同一正式块，成立后整块采用 M1。首次在 13 包含 A 则拒绝追溯生效 |
| 10 至 12 缺中间页、分页到一半取消、缓存只返回旧计划或以目标自身作无依据的空区间锚 | 阻断选版，释放临时预留，不推断缺页内无升级。命中缓存也需独立核对历史覆盖。原切点补全后重新验证 |
| 同高不同块、同一生效高度有冲突记录、前驱或历史签名者不符 | 保留最后已验证边界，拒绝按返回顺序择一。普通治理变更缺少相应激活证明时不得升级 |
| 11 固定的受控决定中断，或在 12 后读取 11 的旧历史 | 先在原位置恢复原决定。已提交的事件按原字节恢复，隔离重执行使用 M0 的原程序与计量表。历史版本未声明计划时保留其原语义，不补写计划或激活。声明必需计划却缺原件时阻断 |
| 受控 profile 2 冷恢复时只取得已发表的 Rules、Wasm 和提交证明 | 依[原件与版本边界](module/module-lifecycle.md#activation-evidence-retention)核对原包，按[载体兼容检查](module/module-lifecycle.md#activation-carrier-compatibility)区分初始与执行组合。缺激活承诺时仅保留原版本语义。对已声明计划的版本，按[恢复矩阵](module/module-lifecycle.md#activation-evidence-recovery)核对初锚、冻结输入和原决定，缺证时阻断选版 |

<a id="runtime-activation-lineage-history"></a>
#### 跨版本替代、历史与消费者
明确的 linked replacement 保留原 predecessor identity/hash，并进入领域已授权的同一互斥集合；沿[互斥胜者](#runtime-lineage-design)在 canonical order 中由首个有效效果原子胜出。旧成员在 M1 下被拒绝/过期不占 winner，也不取消合法的新成员；任一成员成功时其他互斥成员无效果终止。未关联且领域确认独立的 intent 仍可执行，不能从 payload 相似度推断互斥。重试、重连和跨版本 receipt replay 只返回原处置，不能给失败成员重新分配执行资格或二次效果。恢复分清三条路径：已提交 journal 后缀恢复应用原事件与已记录的迁移；审计性的 committed-input 重执行在隔离执行器使用原 native/WASM/manifest/schedule；未提交的固定 candidate 重建沿原决定合同。三者都不调用新 LLM、外部实时条件或 dispatcher，不重新派发历史外部行为。journal 恢复不以再次调用历史 WASM 代替事件应用；审计重执行不能写回活动世界。跨 H 的历史逐段使用其原绑定，显式迁移按[迁移发表合同](module/module-lifecycle.md#sr2-migration-publication)处理，旧 state/event/receipt bytes 不被当前 schema 或价格重写。旧工件、激活证明、迁移或兼容材料不可得时，受影响恢复保留 last verified boundary 与具体缺项。可验证旧历史仍可在现有授权下只读；不能将部分恢复升级为 serviceable，也不能因恢复阻断撤销原 committed 结果。补回精确原件后从原恢复身份继续，服务开放仍经过[恢复闸门](#runtime-recovery-design)。停用新发布只影响后续准入，历史回滚或再次换版必须有新的合法治理事实，不通过修改 activation 记录达成。消费者从同一权威结果读取原请求与替代请求各自的 pending、unknown、拒绝/过期、重规划或已结算状态，说明当前适用版本和真实原因。`unknown` 是未查明结果，不是新增 world disposition；缺读取权或原件时不猜测失败、不暴露私有 payload。只支持查看/等待的入口不显示可撤回或可替换；明确重规划仍须当前授权和新兼容声明。

组合验证由 [GWSC 激活窗口方法](../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-activation-combination) 接收。现有 release controls、工件身份和读面 manifest 绑定只证明各自局部；完整激活接线、持续工件可用性、跨版本仲裁、所有适用消费者及同候选 full 运行仍需实际实现与证据。

<a id="runtime-recovery-design"></a>
### 同世界恢复与服务闸门
恢复输入链逐环验证固定 world/chain/genesis 身份、各高度合法 profile/epoch/manifest 激活链、同 world 已确认 checkpoint 与 authority transition、hash snapshot、canonical committed log/replay、root；BFT 历史另验证当时的 active registry 与 certificate。snapshot/DistFS/CAS 是材料，不能独立赋 finality。错误 world、缺失或矛盾材料保留原历史供诊断，进入 unavailable/isolation，无新权威效果；不得换 endpoint/缓存/local 世界伪造连续恢复或静默处理未 final 请求。

历史链通过仅足以进入 verified readonly 的候选。开放 serving 必须同窗口证明 append/finality/versioned execution compatibility/monotonic head continuity 全部成立；stale/catching-up 或 unavailable 不开放写入。每个闸门失败时的新 intent 原子拒绝或无效果 pending，committed receipt=0；开放后按当前条件和 canonical 顺序重审既有 pending，不继承停机期限/优先级，每个被接受新 intent receipt≤1 且无第二效果。提交/恢复过程中任一 guard 回退则停止新世界效果、回 readonly/isolation，已 confirmed receipt/root 不撤销/重放/改写。Agent/Viewer/API 投影等级、主要 blocker、下一步；scope/状态 DTO 依赖消费者 authority。

验证采用 [state-sync 执行 lane](../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.prd.md) 与 [现有证据 envelope](../testing/templates/state-sync-closure-evidence-packet-template.md)。同候选/同窗口 ops topology/inventory/health/status/peer-head/state-sync/restore 事实必须与 runtime guard、QA 判定关联；覆盖状态转换、manifest/head 负例、逐 intent receipt0/1、blocker/next step 的结构化 attachment/schema 尚须 owner 批准并提供，缺失阻断完整服务验收，本设计不伪造该 schema。

<a id="runtime-autonomous-tick-design"></a>
### 普通 Tick 的 WASM 规则组合（目标）
[自治规则][r11]由 Runtime 按世界版本选取一份有序计划。计划显式列出数据依赖，宿主负责传值和提交。新增一种算法只需提供受治理的纯计算模块及其输入输出声明。新增世界数据来源或写入语义时，还需领域适配器和对应的状态转移验证。

| 串联需求 | 交接方式 | 可见范围 |
| --- | --- | --- |
| 同一批对象，后一步需要上一步的数值 | 将已校验的输出列接到下游输入。同一列可供多步读取，一步也可合并多个上游。 | 组内只读，允许独立节点并行。中间值不进世界日志。 |
| 后一步要读取前一步实际结算后的世界 | 划分有序组。宿主先在私有候选应用上一组全部原始事件并完成订阅，再为下一组取数。 | 组间串行，仍在同一事务，后组失败整轮回滚。 |
| 依赖后续动作、到期或下一 Tick | 继续通过原任务、事件、回执和调度记录衔接。例如[配方排产与到期产品校验](../../crates/oasis7_runtime/src/domains/industrial/economy.rs)。 | 不能用短期内存中的列替代跨阶段的持久记录。 |

[事件订阅](../../crates/oasis7_runtime/src/world/module_routing_runtime.rs)将已有事件发给匹配实例。[到期唤醒](../../crates/oasis7_runtime/src/world/module_tick_runtime.rs)按原 schedule 选择实例。现有 [Gameplay Tick](../../crates/oasis7_runtime/src/world/gameplay_loop.rs)晚于 FIFO 和到期处理，订阅它还会影响整组原生玩法的选择。例如 [M5 经济模块](../../crates/oasis7_builtin_wasm_modules/m5_gameplay_economic_overlay/src/lib.rs)在 Tick 输出 `MetaGrant`，宿主转为 `MetaProgressGranted` 后才路由给[进度模块](../../crates/oasis7_builtin_wasm_modules/m5_gameplay_meta_progression/src/lib.rs)。后者排队的奖励等下次唤醒，不能递归提前发放。计划首版只在[普通 Tick](../../crates/oasis7_runtime/src/world/step.rs)的前序接入，不增加公开 Action、递归调用或第二个主循环。

#### 从发布到执行
1. **激活前检查。** 按[工件闭包](#runtime-activation-closure)核对完整[计划及依赖][r7]，校验读写权限、类型、冲突和最坏资源上限。预先生成输入投影、引用计数及执行顺序。可按计划摘要和执行版本缓存，命中仍须复核本轮授权和工件。禁止按模块发现顺序拼装。
2. **执行一次。** 校验父状态和位置，在同一 [TickFrame](../../crates/oasis7_runtime/src/world/paged_tick.rs) 固定计划。按[分组与分批算法][r6]执行。只有宿主能分配事件 ID、修改候选、路由订阅和交付队首。普通 Tick 的空 FIFO 也要执行。FIFO 中的安装、升级不能改变本轮前序。
3. **提交与恢复。** 所有组成功并通过末次取消检查后才交给 FIFO，沿用[原事务及唯一提交点](#des-runtime-sequencer-seam-v2)。阶段内没有独立成功回执或额外 WAL。仅有内存结果不能跳过任何组。恢复按原持久决定区分重建、续接与已提交，见[恢复判定][r4]。

#### 迁移顺序
旧世界沿用原生实现。新版本为纳入计划的规则集合显式选择原生路径或整份 WASM 计划。其他阶段不变，同一规则只能执行一次。选原生时保留普通入口不路由、模块入口按原顺序路由的区别。选 WASM 时缺少受限执行器、身份、必要订阅路由或工件均停止准备，空输入同样检查。先以[厂房折旧][r2]校对单节点行为，再用[独立的组合样本][r5]验证串联与并行。影子执行在相同冻结输入上使用独立预算，不发布、收费或影响权威结果。

通过[性能与恢复验收][r3]后，按[首次正式包含位置](#runtime-activation-first-inclusion)整体启用。回滚也需新的生效边界，不能由单个节点临时切回。原生路径退出当前调度前应收敛所有依赖，按[历史恢复合同](#runtime-activation-lineage-history)保留原程序、计划、工件和计量表。事件回放只应用原记录，隔离重执行才调用原版本模型。

<a id="runtime-rule-orchestrator-architecture"></a>
#### 框架分层与独立编排组件
Trace refs: O7-REQ-8531ca96-5e0c-4893-b8ec-5c6ce8cd8a96

本节是框架目标设计，不是现有实现声明。静态审读基线 [main f09d4429](https://github.com/nil-studio/oasis7/commit/f09d4429bb5f20cdbc3bb851487640f6888752b4)。现有 ABI 的 ModuleCallRequest/ModuleOutput、SDK wire、单次 VM 受限调用、订阅路由、分页 Tick 的私有候选及 work/memory 计量均保留。当前没有 RulePlanV1 的通用计划编译、列依赖求值及整计划结算层。框架的验收不得以单个折旧公式可运行替代。

| 组件（依赖方向由上层指向下层） | 职责 | 不拥有 |
| --- | --- | --- |
| Runtime | 从权威执行版本选择计划，解析活动实例及工件，提供有界 source/sink，统一 Tick 预算、领域转移、订阅、事件 ID、提交与恢复 | 不持有通用 DAG 调度及列生命周期算法 |
| 独立 WASM Orchestrator（拟新增 Rust crate，暂名 oasis7_wasm_orchestrator） | 校验与编译有序图、投影、分批、引用计数、计划级逻辑计量、串行执行及可选并行归并；仅依赖 ABI 与必要的无领域基础类型 | 不依赖 Runtime、WorldState、Chain、Host、具体业务模块或 Wasmtime；不能分配世界事件号、写世界、收费、激活计划或持久提交 |
| [WASM ABI](../../crates/oasis7_wasm_abi/src/lib.rs) / [SDK](../../crates/oasis7_wasm_sdk/src/lib.rs) | ABI 拥有规范计划和数据协议；SDK 提供来宾编解码、固定向量与生命周期入口；保持旧外层兼容 | 不依赖编排器或领域业务；SDK 不引入宿主依赖 |
| [WASM Executor](../../crates/oasis7_wasm_executor/src/lib.rs) | 单次调用、可信实际计量、资源隔离、取消；可选受限执行资源复用 | 不选择业务节点、依赖顺序或终端，不控制世界状态 |
| [WASM Router](../../crates/oasis7_wasm_router/Cargo.toml) | 现有事件/动作订阅准备及匹配 | 不充当数据图执行器；不把列转成事件 |
| [WorldState](../../crates/oasis7_world_state/Cargo.toml) / Host / Chain | 复用已有领域 reducer、候选与原子持久化、原记录恢复 | 不接管算法选择，不增加第二个 WAL 或提交点 |

目标依赖图（组件名为逻辑名称，未声明新包已经存在）：

```mermaid
flowchart TD
    R[World Runtime] --> O[WASM Orchestrator]
    R --> E[WASM Executor]
    R --> S[Domain adapters / WorldState]
    R --> Q[WASM Router]
    O --> A[WASM ABI]
    E --> A
    Q --> A
    G[Guest SDK / Business WASM] -. wire contract .-> A
    O -. injected narrow ports .-> E
```

虚线代表接口/协议，不代表 Cargo 依赖：Runtime 注入执行端口，Executor 无须依赖编排器；SDK 不要求依赖宿主 ABI crate。独立 crate 按[工程依赖边界][r1]落实 workspace 注册、依赖图、CI lane、测试归属和禁止反向依赖，新增包属于后续代码切片。若首片暂在 Runtime 内落地私有接口，也须保持上述单向边界，并在框架验收前完成提取；不为迁移另建第二份计划解释器。

<a id="runtime-rule-orchestrator-ports"></a>
#### 核心对象、端口与执行权
下表是实现接口的语义约束，不新增第二套 wire schema；字段编码及绑定以 [RulePlanV1][r7] 为唯一权威。Rust 类型名为设计示意，可按仓库命名规则实现。

| 对象/端口 | 输入 → 输出 | 权限与生命周期 |
| --- | --- | --- |
| PlanCompiler | 规范计划字节 + 已解析的不可变 descriptor/实例/工件/预算声明 → CompiledPlan | 限长解析、版本/权限/覆盖/冲突检查，生成投影、依赖、引用计数与最坏资源上界。缓存键绑定计划摘要、执行版本、descriptor 与生效清单；缓存不授予授权。 |
| SourcePort | 当前组及可信候选读点 + 已准入预算 → FrozenRows | Runtime 适配器按原规则冻结行映射及只读列。只提供授权列、有限有序行，不向编排器或来宾暴露 World、任意查询或可变引用。 |
| BatchPlanner / ColumnArena | 冻结列 + 编译计划 → 有序批次、受控列引用及终端暂存 | 批界仅由规范编码和固定限制确定；共享列只读，实际分配、拷贝、传输及引用释放都计量。终端输入跨批保留，不能借零拷贝免除存活内存。 |
| InvocationPort | 已授权节点调用 + 上限 + 取消上下文 → 原始受限结果和可信实际用量，或具型失败 | Runtime 绑定执行位置、实例、工件、请求摘要并调用现有受限入口；Executor 产生可信用量，不能由 guest 自报。不得把未校验 emit 交给依赖节点。 |
| LogicalBudgetPort | 计划/组/节点/实例的工作、字节、fuel、调用、内存及事件额度 → 一次性预留/结算凭据 | 由现有 Tick budget 提供，编排器管理逻辑消耗，实际 Worker 预留由现有资源池承担。跨组累计，不重复发放额度；FIFO/到期/提交保留预算不可借支。 |
| SinkPort | 整组已校验终端列、行映射、绑定及候选读点 → 私有候选贡献 | 仅 Runtime 领域适配器可生成/准入领域事件、分配 ID、应用状态及路由原始事件区间；不能接受任意 guest effect，不能内部提交或递归运行计划。 |
| ExecutionEvidence | 执行版本/位置、计划/节点/批次绑定、实际用量与结果摘要 → 原事务的有序记录 | 记录格式由权威执行合同版本化，编排器返回待接收证据，不持久化、不占业务事件编号；宿主将记录与原事件、回执、根一同提交。 |

Runtime 持有唯一候选事务和取消/预算上下文，以窄接口串行提供候选视图及终端贡献。编排器不持有跨 Tick 的可变执行状态。单次运行消费已绑定的计划和预算，成功只返回可进入下一阶段的私有候选贡献；失败不产生可继续执行的凭据。已有 [原始输出消费者](../../crates/oasis7_runtime/src/world/paged_command_raw.rs) 和 [受限调用目标](../../crates/oasis7_runtime/src/world/capability_authorization_module_target.rs) 的分层和失败分类应优先复用，不走通用事件收费/发布捷径。现有 [World manifest](../../crates/oasis7_world_state_records/src/manifest.rs) 不是已实现的计划注册表；新增计划声明须按既有治理及首次包含规则校验，不能仅写入任意 JSON 即视为激活。

<a id="runtime-rule-orchestrator-lifecycle"></a>
#### 执行生命周期与扩展边界
| 时点 | 框架行为 | 失败/恢复 |
| --- | --- | --- |
| 发布/激活 | 校验所有节点、终端、版本及上界，编译不可变计划；选择 native 或 plan 的唯一规则来源 | 任一声明无效即拒绝激活，旧版本保持可用 |
| Tick 开始 | 固定父根、执行位置、计划及工件；在共享事务内先保留后续阶段预算 | 缺工件、身份或预算失败即停止；空输入不绕过激活检查 |
| 组/批 | 冻结一次视图，计算批界，按声明拓扑序发出调用；按 [串并行合同][r6] 结算 | 仅经验证的列可供后续节点；并行结果暂存，首错按串行顺序确定；本机暂态资源不足先等待/串行而非改变逻辑预算 |
| 组完成 | 终端先检查完整性与冲突，宿主在私有候选应用全部原始事件、完成订阅后才读下一组 | 后组或订阅失败撤销整份未提交候选，不留下部分成功 |
| Tick 完成 | 交回 FIFO/到期等既有阶段，最终由现有事务唯一提交 | 末次取消/提交前失败丢弃候选；提交状态未知查原决定 |
| 重启/版本切换 | 依据原记录识别前身、受信暂存或已提交；历史事件重放不调用当前 WASM | 仅验证重执行按历史计划/工件重算；原子版本切换，不自动切换失败节点 |

V1 只承载 pre_fifo 的无状态逐行计算，组内行域固定。接口分离 source、invoke、sink、execution position，后续可复用编排内核，但不同阶段的读点、费用、错误处置、持久证据和状态权限必须独立版本化：FIFO 中的 Action/PreAction/PostAction、到期经济任务/产品验证、物流报价/结算、有状态 Gameplay Tick/PostEvent 和跨 Tick 工作均不自动迁入 V1。跨行聚合留给受计量的 source，跨 Tick 交接沿任务、事件、回执；未来新增状态型/多行域契约须另行产品与架构评审，不能增加一个 phase 字符串即启用。原生组织/认领/治理权威与守恒不下放。

<a id="runtime-rule-stage-contract"></a>
#### 跨阶段接入合同（目标）

一个执行位置只允许一个权威来源。现有 V1 的 FIFO 前置限制、折旧专属准入、历史重放与未激活世界的行为继续有效。以下约定用于设计下一种执行版本与离线验证。正式新增阶段仍需独立评审、生效声明和[组合验收](runtime/runtime-integration.md#rule-plan-combined-validation)。

| 接入责任 | 输入与约束 | 可观察结果 |
| --- | --- | --- |
| 领域适配器 | 声明规则身份、适用执行版本、阶段、可读字段、输出约束及历史解释方法。只接收本阶段获准的窄视图 | 给出有序行、稳定业务键、量纲、取整和合法值域。候选模块只能建议计算结果 |
| 宿主绑定 | 按世界、父状态、执行位置、激活记录固定同一版本的计划、工件及计量表。普通入口和分页入口共用准入语义 | 未声明、重复来源、错阶段、缺失或不匹配的绑定先于取数失败。合法的空集不产生求值调用 |
| 调度与计量 | 依既有阶段顺序进入，按本次读点冻结行集和全局行序。复用受限调用与结果计量，先为余下的队列、到期、事件与提交保留上界 | 每次调用及返回都绑定计划、阶段、组、批、节点和行范围。计入本次真实用量，后阶段不得重复使用已扣额度 |
| 输出验收 | 框架校验身份、行数、次序、类型、完整性与证据。适配器验证领域值。宿主重新检查权限、守恒、余额与冲突 | 只有完整验收的结果才能贡献到同一私有事务。事件编号、订阅、提交和恢复仍由原宿主控制 |

**阶段读点。** FIFO 前的规则只能读取该位置允许的候选状态。FIFO 完成后，到期规则在既有调度顺序中的读点重新枚举合格任务。报价只读，准入确定本次承诺，结算使用任务记录及获准的后续变更。一次报价的投影不能代替到期输入。不同阶段通过已有持久任务、事件和回执交接，禁止把先前行号、内存地址或缓存命中当成业务身份。跨版本未完成任务必须有明确的历史解释和升级路径。

**预算与缓存。** 固定工件可复用绑定一致的不可变解析结果。跨批复用前核对来源、内容、编码与限制版本，缓存缺失按相同逻辑计量重新准备。缓存不得提供权限、可用余额、取消结果、内存准入或业务输出。并行与串行遵守同一首错顺序。确定的执行失败使整轮未提交候选失效，已完成的外部决定按原恢复路径处理。

**影子与正式执行。** 离线比对在相同读点的独立副本上运行。候选无提交端口，使用独立限额和取消上下文。只输出差异与测量证据，不写权威队列、账本、回执、日志或检查点。影子失败记为未通过，不改变原生执行决定。正式激活后禁止在失败时静默改用另一来源。回退通过受治理的后继版本生效，保留旧工件和计量表。

<a id="runtime-rule-orchestrator-delivery"></a>
#### 缺口与实施切片（框架优先）
基线按[内置内容目录](../game/gameplay/builtin-wasm-content-delivery.design.md#builtin-content-catalog)有 37 个 canonical 模块（M1 10、M4 22、M5 5），另有本地测试包。首版不要求重写现有 37 个模块的业务代码；改 ABI/SDK/清单仍须按现有[确定性范围规划](../../scripts/plan-wasm-determinism-scope.sh)回归全部正式模块。新增折旧模块是一个业务接入项，四节点独立 guest 属于测试样本。引入新 crate 后，上一轮 4 个现有 crate 的估算仍为基础，新增独立编排 crate 单列；SDK 可在保持 wire 的条件下延后公共源码改动。正式新增 M4 成员还须处理 [固定成员及历史发布](../../crates/oasis7_wasm_materializer/src/builtin_identity_sync/candidate.rs)；执行桥/WorldState 是否改动以计划证据、根及恢复契约验证为准，不默认大改。

| 切片 | 交付/owner | 前置 | 最小独立验收 |
| --- | --- | --- | --- |
| F1 ABI/SDK | 规范计划、请求/响应、固定向量；ABI owner | 无 | 旧 wasm-1 固定向量不变，新协议拒绝非规范/超限/错绑定 |
| F2 计划编译 | 独立编排组件及治理端口；框架 owner、Runtime owner 分边界 | F1 | 链/分支/汇合、不可达节点、环、权限、单位/值域、重复/漏终端和最坏上界 |
| F3 数据执行基础 | 批界、列 arena、引用释放、source/sink 端口；框架 owner | F1 | 与直接公式等价、空批、23/24 与 255/256 编码边界、单行超限、跨批重复行、末读释放 |
| F4 可信用量 | 单次执行器用量证据、逻辑累计与现有预算桥；Executor owner | 可与 F1 并行，接口对齐后集成 | 真实 fuel、实际长度与调用绑定；差一单位拒绝、取消、失败分类；零游戏内费用不等于零计算额度 |
| F5 串行闭环 | 编排器串行参考实现、Runtime 候选/治理/证据接入；双方按端口分别提交 | F2/F3/F4 | 四个真实独立 guest 的 A/B/C/D 组合，多组失败撤销、后续 FIFO 不提前、前身/暂存/已提交恢复 |
| F6 并行闭环 | 受控 ready 队列、实际资源准入、确定性归并；框架/Executor owner | F5 | 反转完成顺序与串行字节级一致，首错、预算预留释放、取消及回收 |
| F7 性能 | 先测单次 Worker，再按瓶颈决定复用；Executor/性能 owner | 基线可与 F1/F4 并行，整轮验收依赖 F5，若启用并行则依赖 F6 | 真实 Linux 受限执行，进程/编译/IPC/数据与整轮 p95/p99、吞吐、峰值和积压，固定生产阈值 |
| F8 业务适配及发行 | 首个领域 source/sink/guest、发布及正式接入；工业、Runtime、发行 owner | F5；生产激活前 F7 达标，F6 按实际启用策略验收 | 折旧单节点原生等价、四轮损耗、同轮维修、历史工件及旧世界兼容；不改变其他玩法 |

F1/F4/F7 的基线测量先并行，F2/F3 依接口并行。先建立独立 crate 的依赖与测试边界，Runtime 只集成窄端口；各切片使用原仓库 Dark/Docs/正式接入流程、路径所有权与逐片 CI，不为测试而切换生产路径。不阻塞 #8598/#8600 或 #8285 已有范围。F5 可以以串行方式交付正确性框架；若串行未达生产指标，必须先完成必要的 F6/F7 优化，不能绕过准入。F8 不是框架完成的唯一证明。

<a id="runtime-rule-orchestrator-verification"></a>
#### 框架验收矩阵
| 验收类别 | 验证层与证据 | 放行判据 |
| --- | --- | --- |
| 组件独立性 | workspace 依赖图、编排组件独立单元测试、注入 fake ports（仅测试） | 无 Runtime/WorldState/领域反向依赖；生产消费者使用同一框架而非测试专用求值器 |
| 协议与计划 | ABI/SDK canonical 向量，图编译/约束负例，旧 37 模块确定性回归 | 非法计划在激活前拒绝，旧调用/工件历史不被改写 |
| 通用性与预算 | [四节点样本][r5]，增加独立 source/sink 的多组测试；真实 Worker 与独立公式/串行对照 | 不使用厂房专用分支实现通用图；行序/结果/逻辑用量/首错/回执一致，短一单位失败无部分提交 |
| 事务与恢复 | [恢复矩阵][r4]，真实 Tick 前序 + FIFO + 后续阶段与历史重放；注入末组/订阅/提交前失败 | 事件、状态根、回执根及队首不发生额外变化；已提交不重算；无第二提交点 |
| 性能 | [整轮性能][r3]，原生、单模块、串行/并行多模块同输入；冷启动独立，稳态每档至少 10,000 Tick | 预先批准的目标负载、p95/p99、增量、吞吐、内存和积压均达标，且原有长稳/恢复约束不降级 |
| 真实业务 | [厂房单节点][r2]，版本切换、部分激活、历史工件及领域读写顺序 | 同义结果和可解释版本差异、无重复折旧，无其他阶段语义变更 |

本矩阵是未来代码验收要求；当前未交付编排组件、真实四模块执行、可信 fuel 记录、生产性能或正式激活证据。

<a id="runtime-industrial-design"></a>
### 工业因果、容量与背压
代表性流水线的 immutable root/revision/parent/child/stage/edge/batch 与目的地身份在每个首个不可逆 sink 前从 fresh authority 校验；错误/缺失不扣 input、不建立非法 hold/child。accepted 是 intent admission，reservation 必须另经 domain capacity/资源条件，在同事务中绑定有界独占 hold；每条中间 edge/destination buffer 满载，只保留未消费 input、接收仍有容量的已结算 output 或原子拒绝/延期新的承诺。runtime 不选择无限缓存、丢弃、瞬移、隐式改道或伪造 terminal。

同一 release/arrival event+hold 的 release 与 fresh-snapshot recheck 各一次；重复 arrival/retry 读原 disposition；后续不同 event 只重审仍有效的 unmet residual。input join、output branch 和 production-versus-delivery settlement 按 M4/domain contract；因果改变才建立 parent-linked revision/child root，checkpoint/retry 不新建 root。hold/consumption/receipt/remaining 必须持久并进入 replay/root 比较，不能只在 UI/log。[工业工作图与配方生命周期设计](runtime/industrial-work-graph-and-recipe-lifecycle.design.md)承接 root/join/window/bundle、存量工作和独立配方状态的目标逻辑模型与验证；当前实现中的 path reservations 和 job replay 仍只是 partial 子能力，设计不代签整个工业矩阵。domain owner 拥有容量、lease/window、W reset；runtime 执行原子处置，消费者显示 earliest blocker、held/consumed/unmet/residual 与 recheck。

#### 首产物提交来源 schema 边界
新 v2、origin-bearing 首产物结算还把已验证 pending 的批次、投入材料、配方用电需求、产出与 requester 复制到既有 milestone 的可选 settlement summary；不从当前余额或可变配方估计首产物成本。该 summary 随 milestone 保留，独立于 bounded receipt pruning。旧 origin=None job 与旧 milestone 不反填，缺省字段不序列化，保留旧重放 state-root；新生产者和执行器仍须同候选升级。Viewer 的既有 starter profile 仅向当前控制的、factory builder/site owner/output ledger 一致的 Agent 发布已结算 outcome；界面分别显示 production_only 首产物、Assembler 候选资格和仍未证明的稳定/交付，不把配方用电需求称为现金扣费。

纯 API 的 chain 提交 ack 中 `runtime_action_id` 是提交侧 consensus action ID，不等于执行世界重新分配的 recipe job ID。新 `ScheduleRecipe` 提交使用 consensus payload envelope v2：来源身份只取已通过既有 gameplay 签名和持久 nonce 校验的玩家、公钥及 nonce；ack 的 `consensus_action_payload_hash` 取实际提交 CBOR 字节的哈希。执行桥从已验证 committed action 取得同一 payload hash、consensus ID、node transport submitter、committed height 与 action root，将其作为 `committed_recipe_origin` 沿 pending action、RecipeStarted、pending recipe、RecipeCompleted、完成 receipt 和首产 milestone 持久保留。browser 玩家和 node transport submitter 是两个事实，来源字段不授予权限。

v1 无来源 envelope 和旧 snapshot 的可选来源默认 `None`，序列化省略该字段，不对历史重放反填来源；v2 必须有严格匹配的来源，缺失、null、畸形或非 ScheduleRecipe 来源拒绝。旧 v1 执行器会明确拒绝 v2，不可混跑后声称相同 state root。启用新提交入口前须将 producer 与执行器升级到同一候选版本；本地验收使用全新独立 world，不向已存在 world 自动启用新 profile。完成事件须与 pending 来源全等；receipt 和 milestone 从 pending 复制来源，receipt history 清理不得抹掉 milestone 的来源。没有原来源的历史结算仍可读取，但不能由严格首产物 gate 认定为新提交的精确关联证据。

该字段证明提交与执行任务的因果关联，不能代签正式网络 finality、完整持久 commit 合同、持续稳定生产、终端交付或真人验证。具体候选、运行、结果与未证明范围由同 source 的执行 evidence 单独记录。

<a id="runtime-industrial-outage-design"></a>
### 四边界成对 outage 处置
每个 cell 固定同 world/root/revision/child/stage/edge/batch，requested/committed/executed/held/consumed/unmet/residual quantities、canonical bucket、window/lease、receipt、W/progression、next action/recheck。以下八格独立判定，不能以一条 outage 测试合并：
| 边界 | 权威 finality/append/execution/industrial service outage | 非权威 Viewer/API/hosting/read outage |
| --- | --- | --- |
| stage_finish | A-SF：pre-finality 零新效果；已 committed root 保留 stage/input/WIP；fresh snapshot 后单处置 | B-SF：世界继续，读取 stale/unknown 后仅对账实际 stage result |
| transit | A-TR：零新 transit credit；已 debit/WIP/in-transit/arrived/receipt 保留，禁止第二 child/到达 | B-TR：不改运输量/root/receipt；重连读取实际 committed 到达 |
| buffer_admission | A-BA：无非法 hold/credit，已 hold/remaining 保留，fresh recheck 服从容量 | B-BA：不改 buffer/reservation，显示 stale 后对账权威 bucket |
| terminal_settlement | A-TS：无新 terminal/reward；已 committed receipt/milestone 保留，恢复至多一次 settlement | B-TS：不 reset W/renew lease/重复 reward；呈现 outage 期间实际完成结果 |

A 每格都测提交前无新 root/hold/sink/WIP/credit/output/qualification/W；已 committed root 至下一 child 前保留 root/window/lease/input/WIP/transit-arrived/receipt，不新 child/credit/隐式续租/优先级刷新/reward。恢复仅一次 fresh-snapshot continuation/hold/defer/reject/expire/compensation；只有 gameplay canonical interruption 允许当前未完成 candidate 的 W reset 一次，历史 milestones/receipts 不变，因果改变才 child revision。

B 每格 injection 自身不改任何 world/root/quantity/window/lease/W/receipt/progression，也不制造 outage disposition；若权威已完成，只 reconcile 真实结果。duplicate arrival/submit、retry/reconnect/restore/replay 不重复 hold release/sink/credit/receipt/W/reward。

每格 Agent/Viewer/pure API 比较 state class/blocker、lineage/quantities、receipt/effect、W/progression/next action/recheck。required 是八格 deterministic protocol matrix + active-LLM/provider-backed pure API parity；full 另需真实本地 stack/provider、external headed S6/Playwright desktop+narrow screenshot/console 与 provider-backed Agent parity，记录 decision source/backend/contract/transport。provider_local_mock 仅 plumbing/fixture；现有历史 parity evidence 不关闭新八格同候选验收。

<a id="runtime-world-scope-design"></a>
### 跨世界提交与 receipt/replay 边界
admission 前验证 target world 身份，receipt 与 parent/history/result 保持该 world，local/development 与 global 使用 distinct identity。缺失或不匹配 fail closed；local receipt reuse、错误世界 restore/replay 不创建 global effect，consumer 也不得呈现为 global。消费者在提交前表明 scope，表达形态由 consumer owner；替代世界/迁移另行产品决策。现有 bridge 错 world restore 是局部入口，未证明全部 consumer scope。

### 状态、事务与持久化的独立边界
语义状态包括 no-effect pending、有效 effect winner/terminal disposition、版本历史 binding 及 readonly/serving/isolation；这是接受语义而非新增 wire enum。事务边界复用 §6.2.1 root buffer/prepare/infallible install/无 inner commit，将业务效果及适用 winner/receipt/loser 一次发布；当前 cloned step、raw event/specialized command、旁路字段及单独失败 audit 的限定保持原文，不从目标推导全部当前 atomic。

持久化边界的目标收敛方向见 §4.2 的 `CommandWal` + `DedupTable` + `SnapshotView` 异步检查点架构（兼容过渡期仍维持 §6.2.3 generation pointer 与 canonical replay 不调 LLM/sandbox/dispatcher、不重发外部效果的不变量）。现有 ingest_receipt DTO 缺完整 receipt-domain descriptor ledger，at-least-once external dispatch 不声称物理 exactly-once。字段、schema/migration 未落地前保留 target gap，不从目标状态图推导当前已实现。

<a id="participant-control-handover"></a>
### 已绑定参与者换机时的控制交接（目标）

承接[同世界原身份恢复](../game/gameplay/gameplay-agent-claim-economy-contract.design.md#des-claim-entry-001)与[世界准入及受托控制](../p2p/blockchain/hosted-public-join-key-based-onboarding.design.md#world-sessions)。Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264, O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270。世界保留原主体和规范 Owner。交接只改变特定世界的当前操作权，不轮换归属，不改现有会话证书或历史签名。

1. **来源与范围。** 原 Owner 对当前目标设备逐次批准，或预先明确指定可信身份签发方、环境、账号、世界及创世摘要、参与者及归属代次、有效区间、允许操作和额度。预授权须限制到本人经正式认证的新设备。授权与撤销使用世界认可的独立操作和原 Owner 证明。限制不得宽于现有权限，禁止转授、变更 Owner、治理或扩大资产权限。
2. **接管。** 预授权情形由可信身份服务为本次确认提供短期证明，绑定同一身份域、账号、预授权引用、目标公钥、原控制版本与请求标识。逐次批准直接绑定目标公钥与本次请求。两条路径都验证新设备持有证明、正式新鲜认证、当前准入、原世界归属和有效授权。账号 Cookie、托管控制租约或客户端投影不能充当 Owner 签名。不支持该授权类型的节点明确拒绝。
3. **唯一提交。** 在同一权威提交边界比较预期控制版本，复核授权有效性，消费单次批准或记录本次预授权使用，推进控制代次并持久化受托设备、限制和原请求回执。操作标识与内容一致的重试查回原结果，不再增加代次。内容冲突拒绝。竞争失败者重新核对当前控制，不自动重试接管。持久提交前不能开放新控制或提前废掉旧控制。
4. **操作与恢复。** 手动提交和读取均核对当前受托设备、控制代次、范围与剩余额度。同一预授权的消耗跨设备累计，接管不能重置额度。原 Owner 直签、已绑定 Executor 和既有会话在交接范围内新增业务操作时都须核对世界当前控制代次，不能凭旧会话或任务仍有效而放行旧控制者。原 Owner 仍可撤销授权，并按当前读取权限查询已受理操作。执行时按真实动作、任务权限、报价和有效期取交集。撤销、到期、主体变更或新交接后不再接纳旧授权的新操作。原先已受理的生产按原件继续结算。超时先查询原操作，不补发生产请求。恢复以世界持久记录重建当前控制版本、撤销及额度，禁止从浏览器缓存或旧快照复活旧控制。

回归按原授权、接管和首笔操作三个持久提交点分别覆盖提交前中断、已提交丢回执与重启查回。核对相同请求恢复同一结果、并发设备至多一个取得当前控制、接管与撤销按实际提交顺序生效、旧设备无法再新增操作。仅通过原会话委托验证不能替代此项。

<a id="des-runtime-orthogonal-wire-v2"></a>
### 南北向正交协议、带外 CAS 预上传与跨会话恢复（目标）
`world_id[16B]` 由唯一L0 `world_wire_id` 映射：BLAKE3 derive-key域 `oasis7.orthogonal.world-id.v1`，按顺序输入现有权威 `(world_id, genesis_digest)` 两字段，每字段为LE64 UTF-8字节长度后接原字节，取摘要前16B。正式签名describe同时绑定原tuple及wire ID，host与客户端重算并核对，拒绝错genesis/错世界，不接受客户端自选映射。16B空间仅提供128bit定向匹配边界（一般碰撞约64bit），不能替代原256bit genesis身份核对。

**与 Action 共享解码的关系**（目标）：公共 Stage S1 `IntentEnvelope`、共识/服务网络 payload envelope 与 WorldState 持久 `ActionEnvelope` 为不同 owner/身份/签名契约，不合并成一个通用信封。[共享 Action seed](design-architecture-and-migration.md#runtime-action-schema-and-execution) 只在各入口适用的受控类型解码中复用。意图原件仍硬限整包≤4096B、最多8 BlobRef，大资产带外 CAS，网关按本节早拒；模块、传输和父 MemoryBudget 及当前授权不变。历史控制页原件的逻辑长度不受公共意图 4KiB 或物理块长截断。

WorldService / Client API 的共识 payload 目标仅接受当前类型 owner 定义的精确 typed canonical CBOR（#8337、#8285 用户裁定：不兼容旧网络编码格式）。复用既有 strict preflight、Proto 受控根及共享 Action seed；不建立宽松 L0 scanner、canonical bypass、整包 `serde_cbor::Value` 或未计费 fallback。合法 V1/V2、Auth、cleanup 和上层具体 DTO 的业务、权限与签名合同不因编码收敛而改变；V2 origin 必须与 ScheduleRecipe 绑定，null/错误绑定及已识别非法信封不得降级。旧 bare Action 等历史协议形态仅在核实真实当前生产者/消费者与 owner 合同后决定是否退役，不为宽松编码保留独立生产 decoder。所有适用网络入口执行精确 canonical 校验，拒绝非最短编码、indefinite、重复键、未知字段、非 schema 形态及尾随数据；预算耗尽、取消、IO 或资格失败为 fatal，不得重试。SnapshotView 的严格存储原件合同不变。

切流前，真实网络 producer（含当前 `encode_consensus_action_payload` 的普通 `serde_cbor::to_vec`）须与 consumer 同步收敛至既有 canonical encoder，并核对 Node 等其他入口；不得静默重编码已签名、已提交或历史存储原件及其 hash/identity。完整 typed DTO 归原 owner，忽略 side payload 的 projection 不可作为完整原件 canonical 比较或执行准入。用现行合法请求、独立 ABI/签名/Guest oracle、旧格式拒绝、同池 raw/typed/compare/IO/取消反例及真实 producer→consumer 验证切流；仅 oracle/单端成功不证明生产路径已切换。Stage S1 原权威与资源边界不变。

正式正交控制请求沿既有 `SignedReadRequest` 与 `world_service::signing_bytes(route, request)` 的 canonical CBOR签名像。Authority/Presign/Resume 的nonce在JSON中必须为规范十进制字符串（拒绝数字、负号、前导零及u64溢出），在非human-readable canonical CBOR中保持原u64整数，不能把response的字符串编码无意替换现有请求签名像。该新请求wire未从旧donor发布；双序列化必须用固定MAX nonce签名像与跨语言BigInt/Ed25519向量验证。request outer与inner均有限、拒绝重复及未知字段，strict Ed25519验签拒绝弱key；master authority查询要求签名key精确等于actor，session控制要求真实注册表的epoch/key/完整证书摘要/scope/quota与Host durable tick。服务响应复用既有7992的完整world/genesis/service/route及exact raw signed HTTP request bytes绑定；presign数据结果由完整HTTP消费者定义并签名，不从DedupSlot制造历史proof或扩充既有response放松校验。

`WorldAuthority` 必须借用唯一 canonical World，由其所有者提供真实 durable Host commit tick。只读查询直接消费 World 的持久注册/撤销状态，不能以请求、simulation tick 或另建内存权限表授予当前资格；成功的 `AuthorizedBlob` 只私有封装预检过的请求、原证书与原签名字节摘要。数据流每次继续及最终发布前必须对当前借入 World 重新核验，不能将该 token 当成 Host 的当前费用/Agent owner/epoch 提交证明。Resume 的 requested epoch不得高于当前已认证会话 epoch；返回的授权请求本身不是历史提交证明，不从 DedupSlot 或 current-authority 水位制造原件 receipt。

1. **双层委托会话密钥与 `4 KiB` 规范意图信封**：
   - **免打扰会话委托（`SessionDelegationCert`）**：玩家主身份密钥仅在登录建联时一次性签发绑定 `(world_id, actor_id, session_pubkey, session_epoch, issued_at_tick, expires_at_tick, allowed_scope_mask, max_quota_spend, master_sig)` 的有界委托证书；会话期内高频交互与本地 Agent 自主动作均由对应的短期**会话私钥**自动签名、服务端以证书中的 `session_pubkey` 验签，支持随时吊销轮换。
   - **共享scope与撤销合同**：bit 0 `SCOPE_GAMEPLAY`、bit 1 `SCOPE_BLOB_UPLOAD`、bit 2 `SCOPE_PROJECTION_READ`，正式注册拒绝未知bit；具体动作与费用由Host从实际动作导出，不从请求自报。`SessionRevocation`固定128B：`O7R1[4] / world[16] / actor_pubkey[32] / revoked_epoch LE32 / revocation_nonce LE64 / master_signature[64]`，签名覆盖域 `oasis7.session_revoke.v1` 加前64B。Host在同WAL/事件/检查点权威内要求nonce严格递增；同nonce同原件在后续nonce成功后仍幂等回原结果，同nonce异原件拒绝。恢复逐条核原件签名、world/actor/nonce、digest、checked epoch结果与历史顺序；兼容旧last-only行时，在覆盖前仅补存可验证的旧last原件，不推断更早未知请求。空历史字段省略以保旧schema编码；canonical历史不代替后继IWS冷索引及热工作集预算。撤销原子checked递增active epoch。协议验签不代替这些持久权威检查。
   - **意图信封硬边界（`IntentEnvelope`）**：整包规范编码字节严格 `≤ 4,096 B`，严禁内联大体积字节数组，最多携带 `8` 个外部内容寻址引用（下为概念示意结构，精确 wire 字段与编码以 `crates/oasis7_proto/src/orthogonal_intent.rs` 为准）：

```rust
// 示意结构（精确 wire 定义见 crates/oasis7_proto/src/orthogonal_intent.rs）
pub struct IntentEnvelope {
    pub world_id: [u8; 16],              // 防跨世界/跨测试网重放
    pub actor_id: [u8; 32],              // 主身份标识
    pub session_epoch: u32,              // 委托会话代次
    pub client_seq: u64,                 // 单 (actor_id, session_epoch) 内严格从 1 连续单调递增
    pub max_tick_expiry: u64,            // 超时失效 Tick，防止陈旧指令无限滞留
    pub action: ActionCommand,           // 纯参数指令（移动/建造/配方/交易/引用 CID）
    pub blob_refs: SmallVec<[BlobRef; 4]>, // 最多 8 个外部 CAS 引用：{ cid: [u8; 32], byte_len: u32, kind: BlobKind }
    pub signature: [u8; 64],             // Ed25519 签名（由会话私钥签署、证书 session_pubkey 验签）
}
```

   - **带外 CAS 预上传闭环（CAS Pre-Staging Flow）**：大于 `4 KiB` 的模块、蓝图或归档对象一律先调用 `POST /v1/blobs/presign` 校验当前 World 作用域、配额与授权；即使底层 `CasStore` 已存同 `cid = blake3::hash(raw_bytes)`，也**不得**凭裸 `contains(cid)` 直接秒传放行或授予 Runtime 准入——必须按 `crates/oasis7_world_service_orthogonal_blob/src/orthogonal_blob.rs`（#8057/#8079）与下文“可信索引续租确认 / 现存对象发布”条款，在核验作用域与精确 CID/长度并完成授权下续租（`renew_existing`）或完整验证导入持久化（`commit_existing`）后方可返回 `AlreadyPresent`。未命中对象按固定 `256 KiB` 分块流式上传并经现行 **O7 chunk-proof v1** 逐块校验（见下条；`bao_tree_root` 仅作历史字段名，不代表标准 Bao 协议已实现），全部落盘转正后再由 `IntentEnvelope` 引用其 `32B CID`。预上传成功、持有有效引用与 Host 提交时的独立业务准入彼此分离，前者不替代后者。
   - **当前 S1 分块证明 profile（O7 chunk-proof v1）**：承接 #7864 的零新增依赖实施约束，逐块证明采用独立二叉 Merkle 树，不是标准 Bao wire 编码，不与外部 Bao 工具互操作。`bao_tree_root` 是本 profile 树根，不能作为 CID。叶哈希用 BLAKE3 derive-key 域 `oasis7.cas.chunk.v1`，输入为 LE64 块索引、LE64 块长及原字节；父哈希用域 `oasis7.cas.parent.v1`，输入为左右各32B哈希。块数向上补齐到2的幂，缺省叶为全零32B；证明自叶向根给出同层兄弟，索引位决定左右，深度必须恰好匹配声明长度。完整对象另按标准 `blake3::hash(raw_bytes)` 校验；标准 Bao 互操作不由本 profile 声称。
   - **鉴权CAS GET服务**（Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c）：显式服务实例借唯一CurrentWorld与实际provider父预算。8个header/等待槽独立预付，总头16KiB、signed原件4KiB；重复载体、已缓冲的额外body/pipeline、非法方法及Origin在业务前拒绝，可信CORS的完整OPTIONS不触World/CAS。初次鉴权与metadata签验完成后才读资产，每次借用输出及末次提交前复核当前授权，不把World借用持过网络IO。绝对deadline约束网络IO并禁止过期后的成功输出，不主动中断同步CurrentWorld锁等待；后者由owner保持短借用。
     真实资产lease及512KiB工作区覆盖物理读取、借用输出直到verified EOF/CID/长度及scope健康；随后末World授权仍须成功，16共享网络槽与已计费尾载体到footer实际写完才释放。任何后段错误只断流、不补JSON或成功终止；CORS仅反映完整头内唯一且配置可信的Origin，无凭据/任意反射。实例不挂默认Host；默认接线、完整上传和Host权威闭环由后继交付。
   - **原生CAS下载消费**（Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c）：显式调用GameClient下载API，以配置的完整World/genesis/service key及session证书签发精确GET；复用现HTTP/TLS正常验证、无代理/重试/重定向/自动解压策略。strict closed metadata绑定原始请求、route、world/wire/key/CID/长度和签名读水位，先验后交付provisional字节；读水位不是客户端预知tick或续租证明。
     应用读buffer至多64KiB，增量BLAKE3与精确长度在真实HTTP body EOF后核验，同一绝对deadline包含网络、每次回调返回及最终完成检查。成功对象仅证明完整已验字节；caller在它返回后才发布临时输出，不把它当Host提交、Outbox确认或安装ACK。Content-Length的body EOF不等于TCP关闭；reqwest可能规范化原始头，客户端只保证可观察的metadata重复及安全framing冲突拒绝。该buffer不代表Hyper/TLS总内存，服务端8槽header/16流同父预算、当前World授权及完整默认Host/上传闭环仍须独立交付。
   - **CAS压缩与兼容准备**：新 `LocalCasStore::put_bytes` producer固定Zstd `window_log=16`（64KiB历史），在线O7流校验decoder同限16并使用显式8KiB输入缓冲。窗口不是总内存：Zstd1.6.0实际window18 DCtx峰值751392B，加默认131075B输入已超单流512KiB；同版本当前构建window16 DCtx实测峰值358176B（各平台同codec预算回归复核），另计8KiB输入、8KiB输出、hash/路径/证明等完整并存开销。HTTP消费者必须先释放入站chunk再finish/AlreadyExists验证，16流统一预留8MiB且计入父预算；仅codec预算证明不代签实际HTTP buffer生命周期。旧对象通过显式逐对象 `normalize_legacy_blob(cid,byte_len)` 在同retention锁内完整核验CID/精确长度后写raw临时对象、sync、原子替换及blob目录sync；错误保留原件，不以裸metadata代替校验。正规化仅在串行准备阶段使用独立16MiB预算，decoder history封顶8MiB，不并行占用16流池、不先把全库列表装入内存；实际Host须提供预算和已验证对象生命周期，迁移及重启不能重复全量资产扫描冒充<200ms恢复。已受pin保护的可信索引按CID/长度O(1)命中，准入/active WAL/checkpoint交接由唯一Host维护；物理payload实际使用仍核CID。新建pin scope在blob发布前按叶目录→pin_scopes→store root逐级sync；Windows沿现有CAS策略，Unix测试不代签Windows掉电恢复。
   - **资产作用域发布与恢复读取**：CAS L0的新建publisher只接受全新world私有scope：owner用`create_new`并持锁；任何既有owner、manifest、pending或私有pin目录均`RecoveryRequired`，不加载、清除或repair旧现场。owner建立后的失败保留marker，恢复reader是唯一重开入口；CAS新目录按leaf到首个既有ancestor持久化，空manifest原子落盘后才返回新scope。长期表最多8192项并预留2MiB Ordinary，publication最多16个且事前预占表容量，owned资产IO lease最多128个并另计父Ordinary费用。receipt必须来自同store/world私有scope，pin已持久后将最长TTL写入manifest并sync，之后才ACK；不完整客户端流在申请发布scope前拒绝，不能poison共享服务。未知发布/外部commit使作用域failclosed并保pins，IO lease存续期间不执行TTL退役，普通drop只结束IO；删除pin目录sync失败同样停止服务。manifest为`O7LEASE2`：88B头（magic8/count LE32/flags LE32/checkpoint tick LE64与root32/checksum32）与48B记录（CID32/length LE32/expiry LE64/存在flag1/reserved3），checksum覆盖头前56B及原记录字节，最多8192条，单pending路径由独占owner治理；新建阶段checkpoint字段为零，表示无checkpoint承诺，reader不得将其当真实Root0/floor0参与同代根比较。上层已知世界存在时，即使整个scope目录缺失也只能走可信recovery或failclosed，不得回退create_new。reader识别flags=0为无checkpoint且tick/root全零，flags=1为显式checkpoint，拒绝其他flags。恢复阶段在真实全局retention事务内验证receipt、正规化并pin，消除verify到pin间GC窗口；最多2×8192+16个私有pin及16个精确CAS临时名，写入前流式核限额并逐新pin计数，未知失败不无界增加。恢复重试须来自同一真实Host固定根，切换恢复目标前先完成既有恢复；活引用expiry必须None，既有暂存TTL只来自已验证manifest；恢复必须读取已发布manifest；任何缺失（即使owner和私有pin目录也已丢失）均RecoveryRequired并保现场，Host业务闭包不含unused预上传，不能据空业务引用重建空staging。只有上层确证首次引入的legacy/noindex才可显式create_new持久空manifest后恢复，已知existing scope丢失不能走此路。库failclosed不会自动阻止独立GC；真实Host/GC root registry须将未知staging作为回收阻断，无法界定共享池时阻整个池，不以裸metadata或空业务refs授予回收权。完整reader消费该已发布格式，在独立startup预算下验证nofollow、nlink、长度/数量/重复/checksum、exact私有pin及必要legacy正规化；必须先由真实Host提供已durable checkpoint/WAL完整闭包，再reconcile、持久新表并退旧pin，不能把缺恢复证据当空集合。新建发布接口不提供dummy prepare/reconcile或永久升级；WAL batch guard由实际原生Host消费者另承接，unknown/drop、consumed子集与cached/expired跳CAS仍须组合验证。
   - **本地scope长期协调身份**：scope的事务retention锁不替代长期owner。新scope先create_new空owner并持其OS锁，真实flush/parent sync，再create_new并持久发布`O7C1 + world[16] + 原owner同文件系统inode LE64`的28B私有绑定，最后才发布现有88B manifest；不持久st_dev，不改变manifest/checkpoint/CID权限。恢复只open-existing owner与绑定，核原inode、单链接regular、完整绑定及named/held身份；缺失、partial、替换或旧无绑定profile均RecoveryRequired并保现场，不猜当前inode或自动迁移。每个公开有权操作经scope中央guard核原owner/绑定，持久完成在返回ACK前再核；失败停止scope、保pins/原件。创建未完成留下的材料同样不能当首次空scope重建。此为受信本地存储上的ProcessCrash与观测到的协调材料损坏合同，不声称阻止同权限恶意者伪造所有绑定、跨卷克隆/物理rollback或Cloud fencing；现持句柄释放前保named/held一致，完整旧profile迁移需独立quiesce证明。
   - **Windows CAS本地进程故障域**：既有LocalCasStore/Bao与VerifiedAssetScope使用同一namespace后端，限本机ProcessCrash，不以目录flush成功、掉电/OS crash或Cloud fencing作承诺。Windows绑定为`O7C2 + world[16] + VolumeSerialNumber LE64 + FileId128`共44B，Unix O7C1保持28B；旧格式不自动迁移。长期owner/绑定和retention锁禁止DELETE共享、非继承，按完整named/held身份、regular/单链接与每级路径无reparse核验；拒ADS、设备、UNC及非规范别名。原子替换先flush临时文件、关闭临时写句柄，再同父MoveFileEx（不允许跨卷copy），重开目标核原完整identity并flush；同进程将replace至identity/flush保为一个发布临界区，避免另一合法写者在确认中替换目标或被临时NoDELETE句柄误拒，跨进程公开CAS变更仍持原retention协调锁；create-only Bao链接必须确认目标与已验证staging是同一文件，失败不发receipt。创建目录、发布文件、删除文件分别确认：目录必须真实存在且无reparse，发布必须目标存在/同卷/identity相同，删除必须目标确实不存在且原父目录仍同一对象，绝不以缺文件统一返回成功。临时文件失败保留已提交目标与旧pins，未知持久结果停止scope；read lease仍按既有verified EOF、续租/回收合同，不扩大跨层权限。原Unix祖先fsync与全部故障保持；Windows实际原生kill/restart、metadata损坏、读lease/GC与全部发布失败必须实跑。
   - **现存对象发布与显式legacy准备**：`Publication::commit_existing(cid,len)`只在原在线window16/8KiB完整验证标准CID与精确长度后，于同retention事务durable pin、构造真实内部receipt并持久有限TTL manifest，成功后才可返回AlreadyPresent；missing返回false，验证前拒绝不写pin且不poison。`MaintenanceRequired`仅代表精确对象的原生Zstd窗口超在线预算，与缺manifest/unknown-GC的scope级`RecoveryRequired`不同；必须在native错误码转成字符串前保留类型，覆盖后续frame，不能解析错误文本或将其他解码/损坏归作维护。显式`prepare_existing_legacy`持scope独占锁、健康检查及0publication/0IO，真实预留父Ordinary2MiB表与Recovery14MiB工作区，逐descriptor正规化、重新验证/pin并持久staging TTL；不扫描全库、不升级Host live、不与16流池并行。在线HTTP只报告MaintenanceRequired，由唯一owner排空后经显式准备入口维护，再在线重试；不能在HTTP偷偷放宽decoder。pin/manifest可能写入后的未知失败停止scope并保pins，纯missing/坏输入/预算不足则不伪造ACK或毒化共享owner；既有corrupt-existing负例和put语义不变，完整Host/WAL/业务闭包仍由实际消费者提供。
   - **可信索引续租确认**：已验证scope内仍存活且CID/精确长度匹配的项可通过`renew_existing(cid,len,tick)`续租：在同state锁下将有限expiry取`max(old,tick+600)`，permanent保持None，真实manifest持久成功后才返回true；missing/expired为false，错误长度/零长度/overflow拒绝，未知写失败停止scope并保pins。O(1)仅指私有可信索引资格命中、不扫描或解压payload，manifest仍承担既有8192项有界表的持久成本。Auth先续租，false再经既有对象完整验证导入，物理missing才上传；不能把contains裸bool当新增600 ticks的ACK，也不由此授Host业务权限，实际使用仍须lease与提交复核。 通用pin清除、替换及guard退役入口拒绝reserved orthogonal-verified-*及ASCII大小写别名，私有owner使用不公开的内部退役路径，以保证GC不能经其他公开CAS pin API释放健康索引所依赖的保留；不声称阻止OS文件所有者直接改写。
   - **有界资产读取与共同流预算**：`stream_verified_asset` 自行取得同CID/精确长度且存活的真实资产lease，贯穿nofollow文件读取、window16/8KiB decoder与最多64KiB借用输出，完整EOF/CID/长度核验且scope仍健康后才返回无公开构造的read receipt。输出始终provisional；socket/callback拒绝只结束本读，超window返回MaintenanceRequired供owner排空后显式准备，真实missing/存储读取/内容损坏则停止scope并保pins。单流512KiB包含已有IO或publication ticket实际费用，workspace只从同父pool预留差额，不用并发budget.used差值猜费用；GET与commit_existing自行预留，上层不得叠加。新upload持同份workspace跨push→释放入站chunk→finish→publish（含existing decoder）→commit，不能在decoder前放掉预算。64KiB输出和完整native workspace并存峰值须实际验证；256KiB上传证明不授GET逐块证明。实际L2 provider/HTTP统一GET/upload的16网络票据和8MiB，128业务IO lease不是网络流池；HTTP同步write_all消费、真实read授权与客户端完整EOF/CID后安装分别验收，本scope库不代签listener或Host闭包。
2. **客户端 Outbox 与 `< 50 ms` 跨会话 `Continue` 四步对账握手**：
   - 客户端本地仅持久化 `< 1 MiB` 轻量状态（Native 为原子文件/SQLite，Web 为 IndexedDB）：`SessionDelegationCert`、`last_acked_seq`、最多 `64` 条 `pending_outbox` 及 `(last_seen_tick, projection_cursor)`。
   - 重连或重启握手按四步收敛：(1) 请求 `GET /v1/sessions/resume`，通过下述唯一签名header携带actor/epoch原件，获取服务端已提交水位与逐原意图摘要证明；(2) 仅在严格验真的逐项回执匹配完整world/actor/epoch/seq及原签名字节摘要时裁除对应`pending_outbox`；裸watermark不证明缺失的41已提交；(3) 对全部剩余在途项按序按原签名原字节重发；服务端对已过期项持久记录零扣费、零状态副作用的 `OUTCOME_EXPIRED_NOOP` 墓碑并推进连续序号，再处理后继有效项（由服务端 `DedupTable` 保证严格一次生效）；(4) 若落后窗口在 `≤ 600` Ticks 内则流式拉取 `ProjectionDelta`，超出窗口则拉取一次按视野裁剪的基准快照，确保工业生产阻塞提示（[`PRD-WORLD_RUNTIME-019`](prd.md#prd-world-runtime-019)）与玩家进度精确接续。

<a id="des-runtime-resource-budget-v2"></a>
### 全链路确定性资源硬预算与背压矩阵（目标）
| 子系统环节 | 硬上限指标 | 常态 / 峰值驻留内存预算 | 超限确定性背压与保护行为 |
| :--- | :--- | :--- | :--- |
| 单条控制面意图（`IntentEnvelope`） | `≤ 4,096 B`（最多 `8` 个 `BlobRef`） | 单请求验签解码 `< 16 KiB` | 网关流式读取超 `4 KiB` 立即返回 HTTP `413` 并关闭请求流 |
| 单 Tick 定序批次（`OrderedBatch`） | 长期目标 `≤ 1,024` 条 **intent** / Tick（与 #7865 首个 Host 计划 `1–128` 个 **operation** 分开；两者均非已上线限制） | 批次缓冲与解码堆 `≤ 8 MiB`（帧大小、跨帧累计预算与独立 M5 提案边界分别保留） | 超出进入有界待定序队列；队列达高水位直接返回 `429 Retry-After`（现有 generic seam/字节上限不证明任一口径已完成真实 Host 验收或吞吐结果） |
| 带外 CAS 预上传 / 拉取流 | `256 KiB` / 块，最多 `16` 路并发流 | 全局流式双缓冲封顶 `≤ 8 MiB` | 现行 O7 chunk-proof v1（远期目标 Bao）单块校验失败或超配额立即中止流，零脏文件残留且不修改世界状态 |
| 温幂等去重表（`DedupTable`） | `200,000` 个 `64 B` 会话槽 + `262,144` 个 `u32` 索引桶（名义约 `13.21 MiB`，非 RSS 结论） | 内存预算 `≤ 16 MiB` | 当前满表拒绝新会话；#7865 下的持久退休归档仍属后续目标（非已实现的 Tick 自动淘汰），且表槽不替代原请求/原回执证明 |
| WASM 确定性沙盒池（`oasis7_runtime`） | 单模块线性内存 `≤ 16 MiB` + 固定 Fuel | 实例池预分配上限 `64 MiB` | 单动作超 Fuel 或越界仅回滚该意图并记结构化失败回执，不中断 Tick |
| 游戏客户端 SDK（`oasis7_game_client`） | Outbox `≤ 64` 条，本地持久状态 `< 1 MiB` | 客户端核心态 `≤ 16 MiB` | 离线队列满向交互层暴露明确背压提示，不无限堆积内存 |
| Chain Observer 本地只读加载 | 单文件 `≤ 64 MiB`、单缓冲 `≤ 128 MiB` | 离线工具累计组装上限 `512 MiB` | 仅限离线观察/审计 CLI 工具使用；预算不足立即拒收且不触碰在线 Runtime |

status/metrics 只投影真实 committed/pending/blocked/partial，read 不推进；高基数/敏感 payload 保持原有限制。上述硬预算与目标接口在对应代码演进单完成前保持为 target 合同，不改变当前兼容路径快照解码。

### 2.1 需求承接与分配表

原承接视图输入身份为 nil-studio/oasis7@f9d5a552d9af04c1b1398262808198a58e560230；本次理想态分层、正交协议与 WAL+CoW 恢复增补审读基线为 `3beaf64db62a95c33937aa960ccb7b1793c54ec7`（2026-12-01）。local anchors 是本文技术接受关系，非机器 schema。每行范围独立，外部未决保留。

| 上游 requirement / acceptance | 具体 obligation 与条件 | 本设计条款 | 外部 owner / dependency | 排除或未覆盖 |
| --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-8531ca96-5e0c-4893-b8ec-5c6ce8cd8a96 [普通 Tick 自治规则][r11] | 整份计划版本唯一，区分组内传值、组间状态与跨阶段事件，全部成功才交付队首。 | [前序求值](#runtime-autonomous-tick-design) | 工业领域提供负载与转移，WASM 平台执行，执行桥核对恢复点。 | 限普通 Tick 前序，未激活。 |
| [持续的单一权威时间线][r9] Trace refs: O7-REQ-83d8d112-36ea-4481-9fcc-47ee0c0dcbd4 | 无直接玩家输入时仍按单一权威逻辑时间线处理到期任务与周期，不产生第二条 formal 时间线。 | [时间线推进边界](#runtime-authoritative-timeline-continuity) | Runtime formal tick / step 执行器；Chain Host 调度驱动；QA 空批与恢复验证。 | 部分实现；无人输入的正式网络持续调度、tick 时长/暂停语义与跨主机恢复仍待验证。 |
| [跨粒度物理真值][r12] Trace refs: O7-REQ-5514d066-856a-49e9-9c34-ad0ea3408c99 | 最终拒绝移动无距离费/位置推进，合法时间/采能/调用计费与审计保留。 | [移动结算](#rejected-movement-settlement) | Runtime outcome/transaction；M1 rule/power module；Viewer/Agent 成本投影。 | 目标未实现；不承诺全 tick 回滚、免除调用费或全量 SC-7。 |
| [通用 pending 不取得资源或生产顺位][r10] Trace refs: O7-REQ-67149303-7f84-47ad-830f-8d655b6a64c7 | 尚未通过所属领域资源/规则提交校验的送达或入队 pending 不产生资源 hold、sink、设施占用或生产顺位。 | [待决持久化与恢复重审](#runtime-pending-design) | Runtime 入队与领域 preflight；M4/各领域提交权威；Viewer/API 状态读面。 | 部分实现；直接 ActionEnvelope 入队无 hold/顺位已落地，全入口 pre-submit 与跨资源域公平顺序仍待闭合。 |
| [普通 generation 持久化][r13] | 普通保存按精确候选区分提交结果，提交前保留旧闭包、完整候选回退与服务资格分开 | [generation 合同](#runtime-generation-persistence-design) | runtime storage/cognition 现有操作 key；QA 本地故障 oracle | 目标合同；不证明全部 root transaction、正式 authority 或真实故障域恢复 |
| [单权威提交][r14] | 固定原决定按精确输入恢复，与当前重审 pending 分开；正式证明先于发布 | [接收设计](#runtime-controlled-candidate-recovery-receiver) | P2P continuation/proof 与存储；WASM/native 工件；QA 故障 oracle | 新接收协议待实施，现有 guarded-local 拒绝边界不变 |
| [事件后缀恢复][r15] | 合法 finalized C<T 的非空事件后缀分别还原 J1/J2，并对同一未来输入正常续跑；旧历史缺记录显式处置 | [控制状态恢复](#runtime-journal-suffix-recovery-design) | runtime allocator/tick producer；WASM 输出；既有 rollback fixture；QA | 不代签 committed-input replay、完整 pending 产品或正式网络可服务 |
| Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-001) | 同 version/ordered inputs/parent，全 active validator re-execute，missing/mismatch/越权零部分效果 | [设计](#runtime-deterministic-design) | P2P finality/集合/round；WASM artifact；QA 同候选 full | 单节点不代签 SC-1/4 |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-002) | 无 finality durable no-effect pending，恢复 fresh 当前权限/资源/期限/canonical order，只有 committed receipt 更新结论 | [设计](#runtime-pending-design) | P2P pending/order；Agent/Viewer/API 可读状态 | effect/cognition queue 不代签通用 signed pending |
| Trace refs: O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-003) | effect-bearing 首 winner+业务+loser termination 原子；reject/expire 自身，independent intent 并发 | [设计](#runtime-lineage-design) | domain 标记互斥/安全替代；P2P order；consumer association | 单操作 retry/签名不等于 lineage 仲裁 |
| Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-004) | 激活链完整性与工件闭包、首次正式包含选版、pending/原决定恢复区分、跨版本互斥和历史原绑定 | [版本组合设计](#runtime-version-design) | P2P 正式证明/历史；WASM 工件与迁移；存储保护根；消费者原结果 | 本节为组合目标；局部 release/signature 不证明真实激活、长期可用性或 full 验收 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[条款](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#ac-dcs-002) | same-world identity/checkpoint/hash/log/root 各环，wrong/missing/conflict isolate、不迁移 pending/receipt | [设计](#runtime-recovery-design) | P2P/ops registry/checkpoint/window；QA/Viewer restore verdict | bridge CAS/root 非 BFT/disaster proof |
| Trace refs: O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b；[条款](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#ac-dcs-005) | readonly/serving/isolated与一次 gate regression，append/finality/version/head全通过，failed gate receipt0、serving≤1 | [设计](#runtime-recovery-design) | P2P/ops 同窗口；consumer blocker/next；QA attachment | 结构化 attachment/schema 未提供仍阻断完整验收 |
| Trace refs: O7-REQ-05c84021-ee48-41ef-b94a-8aa9ceb8048c；[条款][r16] | SC-8 root/revision/parent pre-sink，有界exclusive hold，满buffer背压，release+fresh recheck一次、因果child、retry零第二effect | [设计](#runtime-industrial-design) | M4/gameplay容量/quantities/window；Agent/Viewer/API；QA整链 | 现ActionId/path/job仅partial，root/join/window/bundle字段尚缺 |
| Trace refs: O7-REQ-4792541c-aaa4-4ac1-9a2d-374df44eba6a；[条款][r17] | SC-9 A-SF/A-TR/A-BA/A-TS及B-SF/B-TR/B-BA/B-TS全部独立 baseline/progression/一次处置 | [设计](#runtime-industrial-outage-design) | gameplay W；runtime effect；Agent/Viewer/API parity；QA real provider/S6 | historical/provider_local_mock 不代签八格 |
| Trace refs: O7-REQ-2b7cfef9-d917-46ea-a3a9-e3a4fb96d730；[条款][r18] | SC-10 submit前global/local identity，intent/receipt/result同world，wrong/missing/reuse/replay零global | [设计](#runtime-world-scope-design) | Agent/Viewer/API scope表达；QA required | local restore test未覆盖所有consumer |
| Trace refs: O7-REQ-103d7ad7-33f2-41b8-a741-a9c4b383b4c3；[条款](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#ac-dcs-003) | SC-2非权威role不获finality/write；pruning可重建/hash/root/冗余archive | [设计](#runtime-deterministic-design) | P2P role/store/archive；ops exposure；QA full | runtime只贡献执行绑定/材料，不关闭role/DA |
| Trace refs: O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39, O7-REQ-792f38f5-82d4-47bc-8b1f-e4d4568e1b46；[根 SC-1][r19] | 合法 profile/epoch 与持久提交、BFT/交接组合，非单叶证明 | [接收条款](#runtime-deterministic-design) | 原 SC §5.2 的 P2P/runtime、运维、消费者及 QA 分工共同接收 | 仅本专业子范围；原 SC 全部组合和状态卡剩余不被叶子或本行代签 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[根 SC-3][r20] | bootstrap/snapshot/replay/state-sync/pruning/灾备信任链各环及失败隔离 | [接收条款](#runtime-recovery-design) | 原 SC §5.2 的 P2P/runtime、运维、消费者及 QA 分工共同接收 | 仅本专业子范围；原 SC 全部组合和状态卡剩余不被叶子或本行代签 |
| Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607, O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[根 SC-4][r21] | 两 profile、全部活动验证者、升级/混合版本与原历史重放 | [接收条款](#runtime-version-design) | 原 SC §5.2 的 P2P/runtime、运维、消费者及 QA 分工共同接收 | 仅本专业子范围；原 SC 全部组合和状态卡剩余不被叶子或本行代签 |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405, O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[根 SC-5][r22] | pending/未知结果区分、有效胜者原子处置、拒绝/过期自身与独立并发 | [接收条款](#runtime-lineage-design) | 原 SC §5.2 的 P2P/runtime、运维、消费者及 QA 分工共同接收 | 仅本专业子范围；原 SC 全部组合和状态卡剩余不被叶子或本行代签 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[根 SC-6][r23] | 原世界恢复、缺失/冲突/异世界隔离、历史与未 final 请求连续性 | [接收条款](#runtime-recovery-design) | 原 SC §5.2 的 P2P/runtime、运维、消费者及 QA 分工共同接收 | 仅本专业子范围；原 SC 全部组合和状态卡剩余不被叶子或本行代签 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4, O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b；[根 SC-7][r24] | 同候选同窗口服务三态、回退、receipt 0/1 与独立正向续跑 | [接收条款](#runtime-recovery-design) | 原 SC §5.2 的 P2P/runtime、运维、消费者及 QA 分工共同接收 | 仅本专业子范围；原 SC 全部组合和状态卡剩余不被叶子或本行代签 |
| Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；[入口 SC-9 独立义务][r25] | 会话中断不重开原 admission；未知先核对，固定原决定按原身份续接；不把缺响应当无效果 | [原决定恢复](#runtime-controlled-candidate-recovery-receiver) | 入口/session/读取权限/Agent owner 与 QA；本专业只接收原请求恢复子范围 | 不定义登录、授权字段或 UI；全入口状态/授权组合尚未闭合 |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405, O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[根 SC-5][r22] | 已知无效果 pending 与未知提交/固定原决定分开；不因无响应而重新 admission | [已有接收](#runtime-controlled-candidate-recovery-receiver) | 原 SC 的 P2P/runtime、运维、消费者及 QA 分工 | 本条只承接所列子义务；不替代根全部组合或未批准字段 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4, O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b；[根 SC-7][r24] | 合法非空后缀后的新请求身份与模块行动时点独立续跑，对照结算和合法新配方 | [已有接收](#runtime-journal-suffix-recovery-design) | 原 SC 的 P2P/runtime、运维、消费者及 QA 分工 | 本条只承接所列子义务；不替代根全部组合或未批准字段 |
| Trace refs: O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1；[REQ-ENTRY-LAUNCH-001][r26] | L0–L3 无环依赖边界与客户端零服务端存储耦合（关联 `PRD-WORLD_RUNTIME-026` ~ `028`）；本地单机由 Launcher 以独立子进程拉起本地世界服务 | [分层无环拓扑](#des-runtime-layered-topology-v2) | `oasis7_game_client`、`oasis7_launcher_backend` 及架构依赖门禁 | #8064/#8110 已将 `oasis7_viewer_runtime` 收敛为薄客户端库；现有 Cargo 闭包检查不代签默认切流（#7863/#7958/#7959） |
| Trace refs: O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39；[REQ-DCS-001][r27] | `OrderedBatch` / `SequencerBackend` 纯确定性窄缝同时服务 Stage S1 单权威与 Stage S2 BFT，内核零墙钟/网络依赖 | [定序窄缝契约](#des-runtime-sequencer-seam-v2) | `oasis7_runtime`；M5 共识定序由 `doc/p2p/` 及其分册承接 | 目标态接口；不宣称 M5 BFT 共识集群已落地 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[REQ-DCS-002][r28] | `PRD-WORLD_RUNTIME-014` / `024`：GC 裁剪旧段后从 `LATEST_CHECKPOINT` 与后续 `CommandWal` 四步自愈恢复至最新已提交 Tick，保持 `DedupTable` 幂等与结构化错误 | [WAL+CoW 恢复引擎](#des-runtime-wal-cow-recovery-v2) | `oasis7_cas`（L0 块存储）与 `oasis7_runtime` | 热路径不保存全量历史回执原字节；仅满足 §4.2.1 完整守卫且证明未 ACK 的 EOF 尾部残帧可截断，其余故障拒绝 |
| Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；[入口 SC-9 独立义务][r25] | 双层委托会话密钥、`≤ 4,096 B` `IntentEnvelope` + 带外 `256 KiB` 分块校验（现行 O7 chunk-proof v1，远期目标 Bao）CAS 预上传及 `< 50 ms` `GET /v1/sessions/resume` 对账续玩 | [正交协议与会话续玩](#des-runtime-orthogonal-wire-v2) | `oasis7_proto`、`oasis7_world_service`、`oasis7_game_client` | 控制面严禁内联 `> 4 KiB` 对象；预上传成功不替代 Host 独立准入，全链路仍待实链路验收 |
| Trace refs: O7-REQ-103d7ad7-33f2-41b8-a741-a9c4b383b4c3；[REQ-DCS-003][r29] | `PRD-WORLD_RUNTIME-013` / `015`：控制面、定序批次、带外 CAS 流、`DedupTable` 与 WASM 沙盒受硬内存/磁盘预算与确定性背压保护，异步快照不阻塞 Tick 主循环 | [全链路硬资源预算](#des-runtime-resource-budget-v2) | `oasis7_world_service`、`oasis7_cas`、`oasis7_runtime` | M5 验证人远程签名哨兵 `oasis7-kms` 的 `128 B` 水位预算由 `doc/p2p/` 分册独立承载 |

### 11.1 验证映射表

本次文档编辑未运行下列任何行为验证。定义/计划与当前实现、实际执行、发布分别成立；执行须另固定 source/integration/tested tree、config/world/entry/environment/window、exit/result/artifacts，并写入 PR 与实际验证记录。target 场景尚无完整 runner 时，应明确标为待证明；现有 test/manual 只是有界接收入口，不能据此声称已实现或通过。

| 上游 requirement / acceptance | 本设计条款 | 独立 obligation / 条件 | 验证 source / ID、层级及候选环境 | 证据目标 | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-8531ca96-5e0c-4893-b8ec-5c6ce8cd8a96 [普通 Tick 自治规则][r11] | [前序求值](#runtime-autonomous-tick-design) | 按[执行与恢复用例][r5]核对多模块依赖、空批、晚失败及跨版本恢复。 | Linux 真实 Worker 与同输入原生对照，扩展[折旧测试](../../crates/oasis7_runtime/src/world/paged_tick_factory_depreciation_tests.rs)及[物料测试](../../crates/oasis7_runtime/src/world/paged_tick_materials_tests.rs)。 | 逐轮损耗、事件顺序、物料、费用、回执、根与预算。 | 尚未验证生产容量或恢复。 |
| [持续的单一权威时间线][r9] Trace refs: O7-REQ-83d8d112-36ea-4481-9fcc-47ee0c0dcbd4 | [时间线推进边界](#runtime-authoritative-timeline-continuity) | 空玩家输入下到期工业任务与周期仍在单一权威父链推进，拒绝在已开启 formal retention 时混入非资格普通 step。 | [现有执行事务回归][r30] 与 [验证执行入口][r31]；覆盖 formal 父状态/高度校验及空队列 due cycle 推进，目标扩展无人输入持续出块与恢复回归。 | 父快照绑定、连续 tick 高度、空队列到期事件与拒绝插入第二时间线记录。 | 局部 step/driver 回归不代签正式网络无人输入持续出块或暂停时长语义。 |
| [跨粒度物理真值][r12] Trace refs: O7-REQ-5514d066-856a-49e9-9c34-ad0ea3408c99 | [移动结算](#rejected-movement-settlement) | 拒绝/成功的距离费与位置、独立推进和旧历史互不混淆。 | 待扩展 [power bootstrap](../../crates/oasis7_runtime/src/tests/power_bootstrap.rs) 与 module/step 集成测试，执行该节正负例、后继移动、版本迁移及 restore/replay。 | 同 action/result 的资源与模块前后值、规则/最终 outcome、journal 与 consumer 成本。 | 未运行；不代签通用幂等、全量 SC-7 或线上迁移完成。 |
| [通用 pending 不取得资源或生产顺位][r10] Trace refs: O7-REQ-67149303-7f84-47ad-830f-8d655b6a64c7 | [待决持久化与恢复重审](#runtime-pending-design) | 请求送达或入队 pending 在通过领域提交 preflight 前不产生资源扣减、独占 hold、设施占用或领域生产顺位，transport ack 不冒充领域承诺。 | [现有执行事务回归][r30] 与 [验证执行入口][r31]；核对 pending 入队至 step preflight 前后账本/顺位不变，目标扩展跨入口并发入队与恢复重审。 | 入队前后资源账本、hold/顺位索引、transport received ack 与最终 committed outcome 对账。 | 直接队列无 hold 不代签全部上游 pre-submit 资源域或正式多入口公平排序。 |
| [普通 generation 持久化][r13] | [generation 合同](#runtime-generation-persistence-design) | G1/G2/G3 分项及提交核对与候选回退交叉场景按 [精确矩阵](runtime/runtime-storage-footprint-governance.design.md#storage-generation-validation-matrix) 各自成立 | [现有局部 persistence 测试][r32]；目标为同候选单 writer 临时目录中对比返回值、活 World、重启 World、索引与完整引用闭包；现有测试不能代签目标组合 | PR 中实际运行的故障窗、命令、结果与对账；文档检查不代签 | 本次未实现/运行行为验证；不证明跨主机、真实掉电、provider 或正式 serving |
| [单权威提交][r14] | [接收设计](#runtime-controlled-candidate-recovery-receiver) | 原决定恢复不重算 admission；正式 proof 才允许共同发布 | Planned CA-R1/R2/R3/CA-C1，承接 P2P 的原 candidate/普通消费者验证计划；现有基线 [execution transaction regressions][r30] 不覆盖新协议；同候选比较 parent/版本/nonce/roots 与外部调用计数 | 未来 task evidence 中的原身份、故障 seam、恢复 disposition、proof 和一次发布结果 | 本次未实现/运行；不证明 live、BFT 或任意旧 native 可移植 |
| [事件后缀恢复][r15] | [控制状态恢复](#runtime-journal-suffix-recovery-design) | J1 allocator 与 J2 schedule 独立恢复、同输入续跑和缺证据拒绝 | [现有恢复测试][r33] 扩展本页 J1/J2 planned cases；required 局部确定性恢复，既有 signed C→T 路径按其测试层级；同候选对照 cursor/schedule/下一动作与费用 | PR 中分别记录每项真实命令、fixture、结果与未运行项 | 仅文档/完整 snapshot 往返不证明非空 suffix；不扩大共识或外部服务范围 |
| Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-001) | [设计](#runtime-deterministic-design) | 同 version/ordered inputs/parent，全 active validator re-execute，missing/mismatch/越权零部分效果 | [现有 test/manual][r30]；required 局部 failed_step/committed_context/snapshot-replay 定义；target full 同候选全 validator+transport conformance，compare roots/receipt 与零副作用 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | 单节点不代签 SC-1/4 |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-002) | [设计](#runtime-pending-design) | 无 finality durable no-effect pending，恢复 fresh 当前权限/资源/期限/canonical order，只有 committed receipt 更新结论 | [现有 test/manual][r30]；required 局部 queue/receipt publication 定义；target pending outage+restart+权限/资源/期限变化，观察零资格/效果及执行/拒绝/过期/replan 真实状态 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | effect/cognition queue 不代签通用 signed pending |
| Trace refs: O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-003) | [设计](#runtime-lineage-design) | effect-bearing 首 winner+业务+loser termination 原子；reject/expire 自身，independent intent 并发 | [现有 test/manual](../../crates/oasis7_runtime/tests/suites/pr_fast_runtime/effects.rs)；required 局部 anchor/receipt 定义；target original/withdraw/replacement race、rejected-first、independent、crash/retry/replay，winner effect≤1、loser0 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | 单操作 retry/签名不等于 lineage 仲裁 |
| Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[条款](../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-004) | [版本组合设计](#runtime-version-design) | 激活/工件/首次包含/linked replacement/历史共同成立，固定原决定不因激活重选 | [release controls](../../crates/oasis7_runtime/src/tests/module_action_loop_release_controls.rs) 仅为可扩展的局部测试定义；正文回链的 GWSC 激活窗口方法提供八类目标子场景，完整测试/手册接线仍待实现。required 局部、full 正式激活/持久恢复/真实消费者分别判定 | 未运行；同候选原请求阶段、激活范围与工件、实际版本、state/charge/receipt/winner 及消费者原件 | 当前实现及全组合证据仍未闭合，局部读面绑定不代签执行选版 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[条款](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#ac-dcs-002) | [设计](#runtime-recovery-design) | same-world identity/checkpoint/hash/log/root 各环，wrong/missing/conflict isolate、不迁移 pending/receipt | [现有 test/manual][r34]；full target bootstrap/snapshot/replay/state-sync/prune/disaster 各例；局部 restart_fails_closed_when_authoritative_cas_is_missing/rejects_stale_restore_from_other_world 定义 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | bridge CAS/root 非 BFT/disaster proof |
| Trace refs: O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b；[条款](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#ac-dcs-005) | [设计](#runtime-recovery-design) | readonly/serving/isolated与一次 gate regression，append/finality/version/head全通过，failed gate receipt0、serving≤1 | [现行 manual][r31]；精确局部 source ../testing/templates/state-sync-closure-evidence-packet-template.md（定义/入口，非执行证据）；full target 同 candidate/window 三恢复类+提交/恢复回退，manifest/head negatives、新intent0/1、pending无期限/优先级继承；template仅envelope | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | 结构化 attachment/schema 未提供仍阻断完整验收 |
| Trace refs: O7-REQ-05c84021-ee48-41ef-b94a-8aa9ceb8048c；[条款][r16] | [设计](#runtime-industrial-design) | SC-8 root/revision/parent pre-sink，有界exclusive hold，满buffer背压，release+fresh recheck一次、因果child、retry零第二effect | [现有 test/manual](../../crates/oasis7_runtime/src/tests/economy_priority_logistics_network_tests.rs)；full target代表性整链+fan-in/out、wrong-root、full edge/dest、duplicate/later release事件、remaining、terminal-late/replay；局部whole-path reservation是定义 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | 现ActionId/path/job仅partial，root/join/window/bundle字段尚缺 |
| Trace refs: O7-REQ-4792541c-aaa4-4ac1-9a2d-374df44eba6a；[条款][r17] | [设计](#runtime-industrial-outage-design) | SC-9 A-SF/A-TR/A-BA/A-TS及B-SF/B-TR/B-BA/B-TS全部独立 baseline/progression/一次处置 | [现有 test/manual][r31]；required 八格deterministic+active-provider pure API；full real local/provider external headed desktop+narrow screenshots/console+provider-backed Agent；每格对量/root/receipt/W/next，target/unrun | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | historical/provider_local_mock 不代签八格 |
| Trace refs: O7-REQ-2b7cfef9-d917-46ea-a3a9-e3a4fb96d730；[条款][r18] | [设计](#runtime-world-scope-design) | SC-10 submit前global/local identity，intent/receipt/result同world，wrong/missing/reuse/replay零global | [现有 test/manual][r34]；required target distinct global/local submit/replay/receipt reuse+consumer scope，missing/mismatchfail closed；局部other-world restore test定义 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | local restore test未覆盖所有consumer |
| Trace refs: O7-REQ-103d7ad7-33f2-41b8-a741-a9c4b383b4c3；[条款](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#ac-dcs-003) | [设计](#runtime-deterministic-design) | SC-2非权威role不获finality/write；pruning可重建/hash/root/冗余archive | [现行 manual][r31]；精确局部 source ../testing/templates/state-sync-closure-evidence-packet-template.md（定义/入口，非执行证据）；full target role权限负例及pruning/reconstruction/archive same-window；仅envelope，无运行事实 | 未运行；未来同候选 log/root/receipt/metrics或consumer artifact入task evidence，QA判定 | runtime只贡献执行绑定/材料，不关闭role/DA |
| Trace refs: O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39, O7-REQ-792f38f5-82d4-47bc-8b1f-e4d4568e1b46；[根 SC-1][r19] | [接收条款](#runtime-deterministic-design) | 合法 profile/epoch 与持久提交、BFT/交接组合，非单叶证明 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：QA 场景（../testing/prd.md#qa-infrastructure-scene-families） `V-FINALITY`；根 `test_tier_full` 与叶子局部层级分别保留，同候选/同窗口 | 按原 SC §5.1 记录各独立判据、原始 artifact 和未执行项 | 本轮未运行；不能用单叶局部绿色或历史文档接收关闭根组合 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[根 SC-3][r20] | [接收条款](#runtime-recovery-design) | bootstrap/snapshot/replay/state-sync/pruning/灾备信任链各环及失败隔离 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：QA 场景（../testing/prd.md#qa-infrastructure-scene-families） `V-RECOVERY`；根 `test_tier_full` 与叶子局部层级分别保留，同候选/同窗口 | 按原 SC §5.1 记录各独立判据、原始 artifact 和未执行项 | 本轮未运行；不能用单叶局部绿色或历史文档接收关闭根组合 |
| Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607, O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[根 SC-4][r21] | [接收条款](#runtime-version-design) | 两 profile、全部活动验证者、升级/混合版本与原历史重放 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：QA 场景（../testing/prd.md#qa-infrastructure-scene-families） `V-EXECUTION`；根 `test_tier_full` 与叶子局部层级分别保留，同候选/同窗口 | 按原 SC §5.1 记录各独立判据、原始 artifact 和未执行项 | 本轮未运行；不能用单叶局部绿色或历史文档接收关闭根组合 |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405, O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[根 SC-5][r22] | [接收条款](#runtime-lineage-design) | pending/未知结果区分、有效胜者原子处置、拒绝/过期自身与独立并发 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：QA 场景（../testing/prd.md#qa-infrastructure-scene-families） `V-EXECUTION / V-CONSUMER`；根 `test_tier_required` 与叶子局部层级分别保留，同候选/同窗口 | 按原 SC §5.1 记录各独立判据、原始 artifact 和未执行项 | 本轮未运行；不能用单叶局部绿色或历史文档接收关闭根组合 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[根 SC-6][r23] | [接收条款](#runtime-recovery-design) | 原世界恢复、缺失/冲突/异世界隔离、历史与未 final 请求连续性 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：QA 场景（../testing/prd.md#qa-infrastructure-scene-families） `V-RECOVERY`；根 `test_tier_full` 与叶子局部层级分别保留，同候选/同窗口 | 按原 SC §5.1 记录各独立判据、原始 artifact 和未执行项 | 本轮未运行；不能用单叶局部绿色或历史文档接收关闭根组合 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4, O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b；[根 SC-7][r24] | [接收条款](#runtime-recovery-design) | 同候选同窗口服务三态、回退、receipt 0/1 与独立正向续跑 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：QA 场景（../testing/prd.md#qa-infrastructure-scene-families） `V-RECOVERY / V-CONSUMER`；根 `test_tier_full` 与叶子局部层级分别保留，同候选/同窗口 | 按原 SC §5.1 记录各独立判据、原始 artifact 和未执行项 | 本轮未运行；不能用单叶局部绿色或历史文档接收关闭根组合 |
| Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；[入口 SC-9 独立义务][r25] | [原决定恢复](#runtime-controlled-candidate-recovery-receiver) | 原结果与会话正交，查询/原身份重试不产生第二效果 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：入口 U1～U5（../product/player-entry-distribution/prd.md#player-session-unknown-outcome-acceptance） 中的原请求/回复丢失/错误归属子范围；原 test_tier_full，每个 primary mode 同候选/世界/主体分别成案 | PR 中原请求、持久结果、故障窗口、查询返回及副作用次数 | 本次未运行；不代签 Agent 委托、读取授权或真实 hosted/player surface |
| Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405, O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6；[根 SC-5][r22] | [已有接收](#runtime-controlled-candidate-recovery-receiver) | 已知无效果 pending 与未知提交/固定原决定分开；不因无响应而重新 admission | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：QA 场景（../testing/prd.md#qa-infrastructure-scene-families） `V-EXECUTION / V-CONSUMER`；根 test_tier_required 同候选条件，局部层级不代签组合 | PR 独立记录前置、故障/续跑条件、原始结果和未执行项 | 本次未运行；产品与专业原剩余边界继续有效 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4, O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b；[根 SC-7][r24] | [已有接收](#runtime-journal-suffix-recovery-design) | 合法非空后缀后的新请求身份与模块行动时点独立续跑，对照结算和合法新配方 | [验证执行入口][r31]；仅复用该手册的分层/实际执行记录要求，以下为未运行目标用例：日志后缀独立验收（#runtime-journal-suffix-validation）与GWSC 续跑设计（../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-journal-suffix-recovery）；根 test_tier_full 同候选条件，局部层级不代签组合 | PR 独立记录前置、故障/续跑条件、原始结果和未执行项 | 本次未运行；产品与专业原剩余边界继续有效 |
| Trace refs: O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1；[REQ-ENTRY-LAUNCH-001][r26] | [分层无环拓扑](#des-runtime-layered-topology-v2) | 静态构建图断言客户端与前端视图包对 `oasis7_runtime`、`oasis7_node`、`oasis7_distfs` 零传递依赖；本地单机模式经独立子进程回环通信 | [验证执行入口][r31]；仓库架构依赖边界门禁脚本与 Launcher 本地子进程会话集成回归（普通 PR `test_tier_required` 门禁） | 演进 PR 中的 `cargo metadata` 无环断言与本地子进程对账结果 | #8064/#8110 已剥离 `oasis7_viewer_runtime` 后端依赖；Cargo 闭包检查不替代默认 Viewer 切流与实链路验收（#7863/#7958/#7959） |
| Trace refs: O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39；[REQ-DCS-001][r27] | [定序窄缝契约](#des-runtime-sequencer-seam-v2) | 同一 `OrderedBatch` 输入在不同 `SequencerBackend` 适配下产出字节全等的 `state_root`、`receipts_root` 与 `SnapshotView` | [现有执行事务回归][r30] 与 [验证执行入口][r31]；planned `RuntimeEngine::apply_ordered_batch` 确定性 conformance 单测（`test_tier_required`） | 未来演进 PR 中的批次重放摘要与 `SnapshotView` 停顿观测 | 单机 conformance 不替代 M5 多验证人网络验收 |
| Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4；[REQ-DCS-002][r28] | [WAL+CoW 恢复引擎](#des-runtime-wal-cow-recovery-v2) | 覆盖 `LATEST_CHECKPOINT` 装载、跨段 `CommandWal`（`O7W1`）重放、§4.2.1 完整守卫下的未 ACK EOF 残尾截断及 `StaleEpochRejected` 旧任期写拦截 | [现有恢复测试][r33] 与 `crates/oasis7_runtime/src/stage_s1/` 单测（`test_tier_required`） | 演进 PR 中的恢复状态机单测输出与 `state_root` 对账记录 | 已落地 `O7W1` 原语与 Genesis-v1；已发布检查点/耐久退休、冷恢复 Host 接线与跨主机共享存储演练仍待验收（#7865/#8159） |
| Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；[入口 SC-9 独立义务][r25] | [正交协议与会话续玩](#des-runtime-orthogonal-wire-v2) | 验证 `SessionDelegationCert` 作用域/额度边界、`> 4,096 B` 控制面请求硬拒收、`256 KiB` O7 chunk-proof v1 坏块即刻断流及 `GET /v1/sessions/resume` 同 `client_seq` 重发零双扣费 | [验证执行入口][r31]；`oasis7_proto`、`oasis7_cas` 与 `oasis7_world_service` 契约与恢复对账单测（普通 PR `test_tier_required`） | 演进 PR 中的协议边界负例与 Outbox 四步对账回归结果 | 单测与显式 Native/HTTP 切片不替代真实浏览器/桌面端 E2E 与默认 Host 准入闭环（#7864/#7958/#7959） |
| Trace refs: O7-REQ-103d7ad7-33f2-41b8-a741-a9c4b383b4c3；[REQ-DCS-003][r29] | [全链路硬资源预算](#des-runtime-resource-budget-v2) | 验证 `413` 超长拒收、`429` 待定序队列背压、`DedupTable` `200,000` 会话封顶、WASM 单意图回滚及离线 Observer 预算拒收 | [现有持久化测试][r32] 与 [验证执行入口][r31]；planned 容量水位与确定性背压回归套件（`test_tier_required`） | 未来演进 PR 中的各项硬预算超限拒绝与内存峰值断言 | 未运行真实高并发压测；单机原语上限不证明真实 Host 吞吐 |

### Stage S1 文件协调身份固定
同owner目录的Local与Epoch不得选择不同锁独立授权。所有acquire及Epoch每次实际事务均先获取固定LOCK，Local终身持有；Epoch在同LOCK下核真实32B lease，并持锁到WAL sync结束。首次仅空owner目录（除空LOCK外无数据）可原子持久发布不可变BINDING，精确绑定Local或Epoch、逻辑lease basename与同owner文件系统内原LOCK inode；持久字段不含st_dev，live named/held仍核dev+ino；不同mode/leaf、缺失或损坏绑定均拒绝；已持BINDING句柄的事务拒绝named/held替换，同bytes新句柄重开仍匹配原LOCK协调域，不宣称它必被拒绝；BINDING已存在时LOCK只允许open-existing，原LOCK缺失或被复制同bytes到另一inode均不heal，也不接纳新的锁域。Epoch只有在持LOCK且初始化前BINDING确实不存在的真实首次，才可创建lease并将空文件初始化为epoch1；已知绑定下lease只open-existing且精确32B，缺失/截空拒绝，已持久Epoch0同样非法，不能重置为1。任意有效非零旧epoch被改低的检测仍须真实WAL epoch floor/存储硬fence，本规则不冒称完整物理篡改完整性。绑定与LOCK均保持真实named/held inode一致、NoFollow regular与私有File所有权。

已有WAL、lease或其他profile数据而无BINDING必须RecoveryRequired并保留现场；不能直接补绑定冒充迁移。旧Epoch实例未持新LOCK，安全迁移还需实际停止旧进程并使旧epoch失效，未有该证明前本实现不自动迁移。该规则只强化本地文件后端唯一协调身份，不代签云端storage external epoch CAS硬fencing/HA或Windows持久化。

本地锁由成功获取锁后建立的私有guard拥有，正常退出、错误及Drop均显式unlock再关闭句柄。CLOEXEC只在exec时关闭，fork/pre-exec复制的open-file-description可在父close后继续保留flock，不能靠close代替释放。guard的创建PID只限定cleanup责任：fork子副本只close，不unlock父同一OFD；它不构成持久fence或云授权。Epoch同时持有的lease与固定LOCK按相反获取顺序释放；正常事务只有两者释放确认后返回。若WAL已经sync而unlock失败，结果为未知完成/RecoveryRequired，真实CommandWal与AnchoredWriter均poison且不得原实例重试、回滚或发成功ACK；必须从原件恢复。前置拒绝且未写WAL的既有可重试语义不变。

#### 已认证CAS provider的所有权
BlobProvider（进度与交付见 #7864、#8057、#8079）消费已合入的只读 World 授权与 R0 scope：BlobProvider 从同一完整 WorldIdentity、LocalCasStore 与共享 TransferPool 的父 MemoryBudget 创建或显式恢复 scope，不接收可拼接的外部 scope。所有 provider 的 GET/完整现存对象导入/待上传 token 共用16个网络槽；待上传只持 owned 元数据与槽，实际 PUT 开始才取得 Publication 与同父512KiB完整工作区。同份工作区覆盖 push、释放实际入站块、finish、publish（包括 AlreadyExists decoder）与 manifest commit。已有私有索引命中必须 renew_existing 持久续租后才 AlreadyPresent；缺索引走完整 commit_existing，不以裸 presence 发 ACK。

GET 请求由独立 BlobReadRequest 的 CID 精确路由 `/v1/blobs/{lowerhexCID}` 签名，nonce JSON规范十进制串、canonical CBOR数字与既有控件一致；当前已注册 READ 权限和完整 World tuple 产生私有 token。CurrentWorld owner 每次只在闭包内短借真实 World 与 durable Host tick，返回即释放世界锁，再进行慢磁盘/网络IO。流式输出均 provisional，只有 scope 完整 EOF/CID/长度验证及末次当前权限复核后返回 opaque receipt。HTTP 后继必须在该成功后才发最终 chunk terminator，失败中断连接；本库不生成 Bao 下载证明，不声称实际 listener、Host admission 或 closedEpoch 证明。未ACK publication错误遵循R0仅回滚本次新pin、保留既有pin的合同并停scope；manifest未知失败保留已安装pin。坏上传proof/不完整内容在发布前拒绝，不毒化共享scope。慢上传或导入若已超原publication TTL，alive-only续租false必须返回AdmissionExpired而非成功；按原CID重新presign走真实导入取得新600TTL，不新增隐式上传deadline、不伪造续租。

#### Native SDK、CLI 与 HTTP 载体合同
客户端现Unix私有文件操作独立放在`private_storage_unix`，由原`private_storage`路径直接供IdentityStore、OperationStore、NativeOutbox和SDK消费；精确0600/0700、当前UID、单链接、逐祖先nofollow、目录sync与原锁/发布生命周期保持。共享AEAD、密钥marker、有界记录及错误语义只保留一份，原测试归属不变；该兼容隔离不启用Windows，也不将IWS的UID/022策略替代客户端秘密读取权限。

Trace refs：O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；执行进度与交付记录归 #7864、#8090、#7958 及实际 PR（如 #8095、#8100、#8104 等）。Native SDK、已合入的显式 CLI 适配与真实 HTTP 服务端均须实现同一载体检查；客户端 TCP fixture 不证明 Host/WAL 或服务端已接线。

| 操作 | Method/path与原件 | HTTP载体 |
| --- | --- | --- |
| Authority | `GET /v1/sessions/authority`；主密钥按原canonical CBOR域签署请求；载体为`SignedReadRequest<AuthorityRequest>`原JSON字节 | 唯一`X-Oasis7-Signed-Request`，值为原JSON字节的lower-hex；无证书、无query/body |
| Delegate | `POST /v1/sessions/delegate`；`SessionDelegationCert::encode` 原 binary bytes，沿 L0 主密钥签名域 | `Content-Type: application/octet-stream`，单个精确 `Content-Length`、无 `Transfer-Encoding`，body ≤4096B，不再包装 JSON/hex |
| Revoke | `POST /v1/sessions/revoke`；`SessionRevocation::encode` 原 binary bytes，沿 L0 撤销签名域 | 同 Delegate；不另造 JSON nonce 或第二签名域 |
| Resume | `GET /v1/sessions/resume`；当前session按原canonical CBOR域签署请求；载体为`SignedReadRequest<ResumeRequest>`原JSON字节，requested epoch可为旧epoch | 同上签名header，另唯一`X-Oasis7-Session-Certificate`携带固定L0证书原binary bytes的lower-hex；无query/body |
| Intent | `POST /v1/intents`；L0 `IntentEnvelope::encode`原binary bytes | `Content-Type: application/octet-stream`，body是原字节，不再包JSON/hex/base64；唯一证书header同上 |

控制原件仍硬限4096B，GET签名header编码后限8192 ASCII字节，证书解码后必须恰为固定L0证书长度。HTTP请求头（含请求行/行分隔）总限16384B。生产者只构造单一合法header；服务端必须在归一化/合并前拒绝重复的签名/证书/Content-Length/Transfer-Encoding字段（即使相同值），拒绝奇数/非lower-hex/值内空白/逗号合并/非法UTF-8 JSON和原件重复字段；GET只接受无body、无TE、缺CL或单个CL=0。POST只接受单个精确CL、无TE，超4096原件早拒HTTP413，不读满大body。载体解码不得trim或重编码JSON原件；numeric CBOR nonce签名域沿正式DTO不变，服务端响应`ExpectedResponse`绑定解码后的exact raw请求字节。密钥和可重放签名材料不进URL；endpoint必须为无userinfo/query/fragment/path的受信HTTPS origin，只有数字loopback允许HTTP。Sender不经代理、不跟重定向、不自动重试、不透明解压；真实 HTTP 服务端仍须独立实施总头限额与重复/歧义拒绝，不能拿SDK单一合法输出代签接收负例。

Native SDK/CLI只消费已注册且当前服务端权威核准的证书，不自定epoch或从时间生成revocation nonce。显式创建必须先取得严格`VerifiedResume`基线；open_existing缺文件/坏AEAD/坏分区不能重建。新Intent先读取next_seq准备并签名，再由NativeOutbox完整锁RMW持久；并发失配不发包，只有durable commit/read产生的`DurablePacket`可交真实HTTP。服务端Intent ACK即使严格验真也不裁剪Outbox，只有signed resume逐raw proof才清理；网络/写入unknown保原bytes/seq/epoch，恢复按序发送原件，不重新签成新效果。

同一仍有效session下已过期的pending Intent原件仍送Host决定持久NOOP，客户端不跳过41先造42。旧epoch/已失效证书而缺closed-epoch原件证明时保留并报告，不能从active/current epoch或watermark推断已关闭/可丢弃。上述原 Intent/Resume 接线本身不包含注册/revoke、Blob 上传/安装、renderer/默认切流、投影游标刷新或真实 Continue 性能验收；显式 Native CAS GET 已随 #8142 独立交付（`crates/oasis7_game_client_identity/src/native_blob_download.rs`，其临时回调字节与最终校验成功不是 Outbox ACK 或 Host 提交，Unix 私有文件后端也不构成下载能力的平台清单），默认 Host/CLI/浏览器 Blob 路径、上传与安装仍由各自验收单独承接，不以 CLI/TCP 与持久队列测试替代真实世界结果。

Native CLI消费通过现有`oasis7_pure_api_client orthogonal --request-json`显式入口：closed、有界JSON外层仅含typed SDK request及master/session私钥文件路径，既有private_key_file逐文件验证nofollow/单链接/当前owner/0600/精确32B后借入SDK，不增secret URL/环境变量渠道；重复命令载体拒绝。该入口消费已合入的 #8095 SDK 持久与原件恢复顺序，真实子进程/TCP矩阵仅证明客户端行为，不证明HTTP Host、闭epoch、Windows或世界结果。

#### Web durable sender与typed签名前桥
Trace refs：O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；执行进度归 #7864、#7958 与已合入 PR #8027（IDB provider）、#8103/#8104。该 provider 不证明真实 Host、默认 renderer、Windows Native 或真实 Continue 已接线。

BrowserGameClient负责typed AuthorityRequest/ResumeRequest和L0 Intent的签前准备及完成校验：JSON中的u64保持规范十进制字符串，WASM先按正式DTO解码，再使用nonhuman serializer生成原canonical CBOR数值签名域；禁止以generic serde_json::Value直接签JSON字符串nonce。WebCrypto只签该精确预像，完成桥核预期公钥、签名与同一准备上下文绑定，再产生原始signed envelope。MAX nonce跨语言向量复用`fixtures/orthogonal-control/authority-nonce-v1.json`；JS不经Number重编码u64或已签原件。

生产JS sender只复用现有IDB Outbox/Core：异步签名和crypto在事务外完成，seq准备不授发送权；只有真实IDB CAS/RMW事务`oncomplete`后产生的durable packet可以交fetch。并发revision/seq冲突不发送；重开和未知结果保原seq/epoch/cert/signature字节，绝不自动重新签名为新效果。严格ACK可以展示原件结果但不清队列，只有Rust严格验证的opaque Resume逐raw proof才能reconcile；缺41原件proof、旧epoch未有closed证明时保留并报告，不从当前epoch、水位或证书过期推断可删除。

HTTP沿前述正式载体：Intent原binary body≤4096，GET携SignedReadRequest完整原JSON字节的lowerhex header≤8192，证书独立固定L0原件header，应用构造的请求行与header预算≤16384；浏览器附加的Origin/User-Agent等字段不可由JS完整枚举，真实入站总头限额仍由服务端硬性执行，不把应用预算冒称实际所有头的精确总量。expected response绑定完整World/genesis、预期服务key、route和exact原请求bytes。Browser fetch使用`redirect:error`、`credentials:omit`、显式操作deadline/AbortSignal及有界读取响应（控制JSON≤64KiB，超限立即中止）；浏览器可能受系统代理和自动内容解码控制，不能声称Native noProxy或禁止透明解压。客户端不接收重定向后的替代服务身份。

真实 HTTP 服务端仍须实现浏览器受控的CORS/preflight：明确允许的Origin、方法和两个自定义签名/证书header，执行实际总头限额、重复/非法载体与413检查；fixture的跨源响应不代签该生产能力。真实Chrome验收须涵盖IDB重开/跨Tab冲突、持久成功前不发送、网络unknown、有效签名但错误绑定、ACK无proof不清及旧原件恢复；签名HTTP fixture仍不证明Host WAL/current owner/费用/epoch提交复核、闭epoch原件账本或世界40/41/42结果。

#### Native 带外上传与运输票据（完整consumer，服务端后继）
Native可选上传API复用正式`SignedReadRequest<PresignRequest>`，原签名域`/v1/blobs/presign`及numeric-CBOR nonce不变，JSON使用decimal字符串。presign为POST原JSON body≤4096、固定证书lowerhex header；传输回复是封闭signed Data家族（Upload/AlreadyPresent/Stored），strict绑定完整World/genesis/wire/service、精确route、exact原JSON digest及全部CID/len/kind/proof-root。Upload另含随机generation/token各32B与1..120000ms lifetime；Stored必须匹配原ticket，不能变业务提交/安装/Outbox证明。
Native上传POST `/v1/blobs/upload`，原JSON lowerhex≤8192、证书为唯一L0 encode原件的lowerhex（实际固定宽度由decode核定）、`X-Oasis7-Upload-Token`仅header承载`generation_hex.token_hex`，不入URL/日志。HTTP1.1已知Content-Length是本Native传输选择，不是跨端唯一协议：Web Fetch duplex/HTTP2或代理chunked及实际网关/CORS streaming仍须后继真实验证，不能由Native通过代签。
每帧为index LE32、raw长度LE32、由总长度推导的O7 chunk-proof底向上siblings（每项32B）、raw bytes≤262144；数量ceil(len/262144)、proof深度ceil(log2(chunks))、尾块精确。客户端逐块核原proof/root与完整标准CID，不整包缓存；输入source提供有界且终止的读和proof（depth≤14），不把任意阻塞用户callback称为可被HTTP取消。应用只持一个帧；reqwest/Hyper/TLS内部缓冲不算已证明服务端512KiB。
仅strict presign回复后才读源/send；AlreadyPresent不读源。Native复用无proxy/redirect/retry/自动解压HTTP策略，一个操作绝对deadline，ticket期限从presign开始保守计，不因响应晚到重置；所有回复有界读取且严格EOF/shape/签名，unknown不伪造Stored。票据期限独立于成功发布资产600 Host ticks TTL。
后继唯一HTTP owner将共享header8/IO16/8MiB预算；有效generation内actor/epoch/nonce原digest冲突409，同原件重用，失败/完成记录至票据截止，满429不逐出有效历史，截止或重启旧token无效；重新presign重查当前授权/CAS，不声称跨restart永久nonce ledger。持久业务幂等仍唯一Host WAL。服务端必须实际lease+slot保持到末次World授权与ACK完成，释放实际入站chunk后finish；Native TCP fixture不证明该服务、GC、Host或Web实现。
Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c, O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1；承接上文正交wire与resource预算，完整Web上传/Host/Continue仍后继。

#### 共享HTTP数据服务的运输生命周期
Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c, O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1；#8219消费正式Native上传wire、已合GET及#8212调用方持有lease能力，不提供Host控制或业务安装证明。

新的可选服务以单一owner借用CurrentWorld/BlobProvider，GET、presign与upload共用同一8个header票、16个owned传输槽及父预算；旧GET入口保持原物理读取lease/slot至footer合同。新服务的GET尾、AlreadyPresent和Stored均持真实资产lease与槽至末次当前World授权和成功响应写完；上传必须先释放入站块、writer与完整512KiB工作区再切换小ACK租约，期间取得租约失败就不发成功。

请求头总16KiB，原签名JSON≤4096/hex≤8192，证书使用唯一L0原件；所有已用载体在归一化前拒重复和歧义。presign只读有限原JSON body，upload则必须在header阶段完成当前授权、票据归属与精确Content-Length校验并独占原permit后才读帧/取得workspace。Native HTTP1.1已知CL属于本服务当前能力；Web duplex/HTTP2、代理chunked及真实gateway仍须后继验证，不以CORS预检通过代流式上传已支持。

运输history按固定容量保存generation、actor/epoch/nonce及exact原件digest。活票据期间同nonce异原件409，满429且不逐出有效历史；同原件重用原ticket与原期限，失败或完成也保留至截止；lifetime_ms是首次签发最大窗，重放剩余期可能更短，服务端原absolute截止优先，客户端新调用的本机deadline不构成续票。截止或进程重启后旧token无效，history不是永久nonce权威；Completed不能直接重签旧Stored，重复presign必须当前授权、真实CAS续租/导入或重新上传资格。票据期限与资产600Host-tick TTL分离。

帧逐index/精确raw长/由总长推导的proof深度读取，单块≤256KiB，完整CID/尾和声明CL必须一致；错误、断流或deadline均无Stored。CORS只反射配置的精确Origin，OPTIONS只允许相应路由/方法及实际使用的签名、证书、token、content-type字段。所有响应从正式signed Data家族构造，绑定完整World/genesis/service/route/exact raw及全部目标metadata和ticket；签名存储结果不代Host WAL、closedEpoch、World安装或Continue。

HTTP 成功存储回复的线性化点是实际租约存续下的末次完整 World 授权。末次续租以该授权 tick 建立至少600tick资产窗；续租 IO 后再完整授权且 tick 必须相等，否则本次明确拒绝成功，不无限追逐 tick，也不持 World 锁跨 CAS/网络 IO。上传票据签发同样使用完整 refresh 的 tick，不能以只读时钟代替授权。

#### Windows Native SDK 的私有持久消费者
Trace refs：O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；#8202/#8120消费真实Windows私有文件能力，资格#8122与Unix隔离#8177不构成该后端已交付证明。

ClientStorage只复用PrivateDirectory/PrivateFile能力，不导出raw handle、不复制ACL算法或AEAD状态机。客户端秘密策略要求foreign_allow=0、all_deny=0，并按对象及实际操作核owner的有效rights，正确映射generic权限；不得把IWS允许宽读的策略或原始mask非零当作客户端权限合格。

目录祖先、命名/held的24B身份、当前SID/protected DACL、single-link、no-reparse与ADS边界必须共同成立。Data能力允许同父替换所需delete，Lease能力保持NoDELETE；锁必须覆盖完整读取→Core变更→AEAD原子替换/flush，unknown结果poison该实例，缺失或坏记录不得静默重建。

发布消费同父能力完成替换，保原文件绑定与错误证据；ProcessCrash只承诺受信本地文件系统的进程故障恢复，不冒称目录fsync、突然掉电或网络共享盘持久保证。所有能力必须先drop再清理目录，测试父进程有界等待并回收真实子进程。

完整OperationStore→NativeOutbox→public Native SDK直接借入调用者现有内存密钥和signer，只有原件持久成功后才发送；重开逐raw proof恢复，ACK无proof不裁剪，未知状态保原seq/epoch/cert/bytes。Windows必须恢复原Native7、SDK6、Device4共17项，另加feedback银行；这些仅为历史子集，另须恢复直接借入内存signer与OperationStore的poll9、lifecycle5、stale-rejection5共19项，并全部纳入强制minimum，以真实Windows完整清单、逐case结果和严格lint核销，不能靠过滤或Unix通过代签。

原trusted/dev_test工具中5个Unix IPC方法与corrupt-cache的signer_file夹具继续归对应后继；本片不启用这些入口，若最终Windows发行承诺包含它们，仍须完成真实生产与故障验收，不以public orthogonal SDK支持推定已交付。

本SDK阶段未启用IdentityStore、私钥文件loader与实际CLI；C阶段在完整Windows SDK真实main后另交安全keyloader和子进程消费。Host、renderer、闭epoch、Continue及世界40/41/42仍由原整体验收承接，不以本库或TCP fixture代签。

#### Browser 委托会话生命周期
Trace refs：O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c；当前显式消费者由 #8249/#8251 承接，不替代默认 renderer、投影读取和 Host 的整体验收。

浏览器会话先以主密钥签署 typed Authority 请求，严格核配置 world/genesis、固定服务公钥与 exact raw 请求绑定，再使用服务端给出的 registration epoch、revocation nonce 和 tick。WebCrypto 只签 Rust 按正式 DTO/L0 encoder 生成的预像；u64 仅用规范十进制字符串或 BigInt，不通过 JSON Value 改变 canonical CBOR 数值域。非可提取会话私钥、证书或撤销原件须在 IndexedDB strict 事务完成后才能发网络；每次写入显式请求 strict 并核对 tx.durability，不支持或回退必须拒绝，不将默认 relaxed 的 oncomplete 当作持久证明；事务中不等待密码学或 HTTP。

Register 回执必须匹配原证书 actor 和 epoch。Revoke 回执必须匹配原 actor 与 revoked_epoch.checked_add(1)，MAX 拒绝；重复操作返回原持久结果 epoch，不能拿后来 authority 的当前 epoch 替代。两类服务签名都通过 ExpectedResponse 绑定 kind、完整 world/service 与 exact L0 原件。已过期证书不再授权 action，但主密钥仍可针对匹配的已存行提交撤销，不把 effective inactive 当作不存在。注册回执后仍核新 Authority 的证书 digest、session key、epoch 与 scope/quota，才交既有 durable sender 使用。

会话记录按完整 Outbox partition 隔离，保存有界当前和待确认密钥/原件，并以事务修订号处理多标签竞争。网络或本地提交未知时保留同一原件重试；不替换未确认的注册/撤销，不因 ACK、rekey、watermark 或本地 close 裁剪旧 Intent。执行新 action 前先沿既有 sender 恢复原队列，缺旧 epoch 逐原件证明时保留并报告。close 只关闭本地对象，不能冒充服务端撤销或 closed-epoch 证明。

公开入口保持 opt-in；旧默认 UI、legacy transport 和已有 sender 签名合同不切换。真实 Chrome 的 WebCrypto、IDB、HTTP 故障及原件恢复证明本消费者行为；session 到 master 受众的正式投影路由、真实 Host/closedEpoch、40–42 及默认 Continue/正式游戏 Skill 验收仍由后继实现与实测解除。

#### 浏览器流式数据消费者与网关资格
对象长度沿用正式非零u32域，上限4294967295B，不将服务端8MiB并发workspace误作对象总长。客户端最多16384个256KiB叶和32768个32B树节点；准备末段叶与树短暂并存不超过约1.5MiB，随后释放叶，仅保留约1MiB树与增量hash。这些数值仅计叶/树结构，另有JS↔WASM chunk/frame与浏览器网络内部内存，不代表完整应用峰值；上传/下载始终逐块，不缓存整个对象。

Browser 数据客户端复用 `BrowserOrthogonalSigner` 的唯一已校验分区/证书输入，在 WASM 内按正式 `PresignRequest`、`BlobReadRequest` 生成原 numeric-CBOR 签名前像并核外部 WebCrypto 签名；私钥不进入 WASM。signed Data/metadata 复用 ClientAPI 的 strict、封闭解析与独立完整 World/service/route/exact raw/CID/len/kind/root/ticket 绑定，不把 JS JSON Value 另签一套协议。新的可选 API 不替代 durable Intent/Outbox，也不把存储结果当安装或业务提交。

上传使用真实 `ReadableStream` 请求体和 `duplex:half`，不人为设置浏览器禁止的 Content-Length，也不在失败时退回整对象 Blob/ArrayBuffer。文件准备阶段逐块读取≤256KiB，按上述有界叶/树容量维护增量CID；发送阶段逐块校验原proof/root，末帧须等源EOF及完整CID一致才交网络。请求流完全结束与 strict Stored 两者成立才返回本地不可伪造的成功对象；AlreadyPresent只在其 strict响应通过后返回，不为它读取上传源。GET用 BYOB 有界≤64KiB缓冲、metadata先验与增量CID/精确len，回调是临时借用且结果仍 provisional，只有网络完整EOF后可发布；deadline、取消、坏尾或sink失败均无成功对象。应用内存随单块和有界叶表增长，不随完整对象累计；浏览器实现的网络/TLS内部缓存不由 JS 精确计量，不能借此签服务端512KiB预算。

生产端真实 Fetch 流必须走受信 HTTPS/H2或H3，HTTP1已知CL只是Native路径；测试以外部Chrome实际ALPN h2、跨chunk大对象、跨源CORS和实际BlobDataHttp/LocalCAS闭环。薄测试网关只作H2到已知CL协议适配，按背压转发、精确计数并保留最后一字节至H2 END_STREAM，防断流时下游提前认可EOF；fixture自签TLS信任设置、Node heap/HPACK/window均不构成production资格。生产gateway另须与同一8header/16slot/8MiB owner完成实际TLS/HPACK/codec峰值与Ordinary计费证明；外部proxy、第二池或裸MemoryReservation不能免除配额。完整控制Host/WAL/closedEpoch、默认renderer和Continue验收仍由原父项承接。

Trace refs：O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c、O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1；实际实施与验证归 #8248/#8250，生产gateway归 #8129 后继。

#### Windows正式Native CLI安全密钥消费
正式`orthogonal --request-json`入口在Windows消费同一Native SDK，仍先严格解析16KiB闭JSON，再从调用者指定的既有绝对私有目录读取master/session原密钥；不创建缺失钱包目录，不创建或修复文件ACL。读取复用PrivateDirectory/PrivateFile及ClientStorage严格secret策略：当前owner完整适用权限、无foreign allow/deny、单链接、无reparse/ADS与held/named身份前后核对。真实文件内容直接进入`Zeroizing<[u8;32]>`，精确EOF的额外字节缓冲同样清零；大小、权限或身份变化的错误路径不返回密钥。
Unix既有owner/0600/nofollow/O_NONBLOCK原实现保持；IdentityStore/vault与旧Unix IPC未因此获得Windows支持。只有持久Outbox完成后才发原件，ACK不裁剪，恢复仍须逐raw proof，旧41/未知结果保留。Windows真实CLI子进程银行须保原父30秒限、stdout/stderr持续有界drain及完整TCP/缺失状态/坏响应/安全文件拒绝矩阵；资格与SDK银行不代签CLI。ProcessCrash沿现平台库合同，不声称目录掉电fsync或Host业务效果。
公共loader也被既有`device_client::Client::open`的signer_file路径消费；Windows必须恢复原corrupt-original build/quote银行，以真实安全文件/OperationStore坏原件证明在网络前拒绝并保字节，纳入GameClient完整强制清单（当前至少179）。此为同reader的现存消费，不启原5个Unix IPC或身份vault；Core旧private-goal store及本地participant仍各有原non-Unix前置拒绝，不由loader支持推定其后端或发行已可用。

#### CAS Ordinary phase与owned输出的分步兼容合同
同一verified Ticket只允许一个在线Ordinary phase，完整512KiB包含既有Ticket/refs、新Arc与escrow控制、decoder及输出；scope私有mint的typed phase才证明资格，外来bare/Recovery reservation与scope字符串都不授资格。retained-owner的escrow元数据在构造前从已预付容量扣除；split（含零字节）、retain和同owner合并共同保留owner及全部派生退费，最后衍生值drop前不退整phase容量。异escrow合并原样拒绝，普通无owner预算行为保持。Scope/Ticket core保持真实内核owner和index；未知publication Drop即时poison，合法commit可在phase仍活时完成，基础计数/owner晚至最后phase引用释放，无Arc环。

owned读取复用原decoder，每次最多16KiB且只有一个输出credit；不可变、不可clone/detach的chunk可直接移入Bytes::from_owner。buffer与子charge在reader独占槽和chunk间移动，chunk只持槽的Weak；下次decode前等待真实归还，owned调用方显式提供绝对deadline/cancel，hook不在World/state/credit锁内调用。任意阻塞callback或文件系统调用不可被此接口主动抢占；async网关须用受控blocking worker和有界handoff，不能把正常跨await保留误判为Backpressure。旧borrowed读取真实委托同一路径、即时借slice/drop，不增加原API期限。healthy取消/交付失败回收，真实损坏与unknown发布保持原failclosed分类；输出仍provisional，完整EOF receipt不授更高层授权。

兼容交付按#8283三片：首片Proto+CAS L0适配完整owner/phase/owned读和受控Publication publish，原scope read与commit_existing真实消费；旧generic publish(store,scope字符串)仅保非managed用途，两个public发布/verify-and-pin入口先拒reserved verified前缀（忽略ASCII大小写）；managed发布只由Publication同Ticket/OrdinaryPhase原owner与store检查后进入crate-private kernel，不把字符串或public bool当资格。WorldService L2以真实Publication产生的OrdinaryPhase承接BlobUpload、existing-target decoder及尾ACK；finish在受控publish前核同ticket，commit及renew后释放body phase，ACK失败或unwind仅释放实际lease和slot、不撤销已持久Stored。CAS L0第三片关闭managed/reserved verified旧generic入口并保非managed用途；三片各自实际合入后才可确认本组公开入口关闭，不扩大为整个文件系统沙箱。body phase最后引用释放后可退workspace，物理ACK尾继续由调用方实际lease+slot保留，不以tail lease锁整512KiB或renew/Done替代真实lease。

16路8MiB仅表示完整Ordinary admission账闭合，不将其或正常输入测量冒称TLS/HPACK全输入、C分配/栈/内核/RSS完整上界；生产gateway实际消费者及Host/Control/Continue仍独立验收。Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c、O7-REQ-728f73a0-995a-4995-a2be-ae525a08dab1。

已提交但仍被phase持有的publication仍计入容量预留，故entries与publications之和是保守上界而非精确未安装数；达到或超过MAX_VERIFIED_BLOBS一律拒绝新publication，释放phase不能为已满索引凭空增加条目容量，只有实际过期回收/恢复后才恢复相应准入。

#### Opt-in Actions 与 Effects 的同一 World 控制 owner
有序节点、identity 原件和 payload 各自是同一 Effects namespace 的直属 State 叶：固定 node ID 的 tag 区分 metadata/key/payload，后两叶直接指向 ValueRoot。metadata 不隐藏二级 ValueRoot 边；equal update 复用既有 ID，旋转只更新 metadata，两子删除保留提位 successor 的直属叶并删除原移除 ID 的三叶。普通 State/Value closure 遍历即足以复制和保留新旧不可变 root，不依赖识别 CBOR 内 CID 或外部 pin。

私有 ordered-v1 节点采用精确 17 项 CBOR u64 数组：id/left/right/parent/height/count/eligible_count/eligible_flag/key_UTF8_bytes，再各四项 big-endian u64 绑定 key/payload 直属叶的 expected digest。flag 只接受 0/1，数组长度与所有整数类型严格匹配；域版本由固定 namespace key 前缀绑定。digest 只用于核对直属叶，不产生隐藏闭包边。固定数组避免每次读写重复排序 metadata 字段名，不削连续 work/IO 计费或旧 canonical authorization 字节。

路径编辑使用事务 read-set；完整 flat authorization hash 不将全部 links 节点注册为普通 point-read。root 流使用同 TX 的不可变 frozen-prefix DATA view，先后核 `validate_read_source_guard` 与原 live fence，只借 parent StateRoot 加已准入的 pending writes；有界 delta 的排序查找表与复制键在同 pool 预付，不 capture 全表或逐节点重扫 delta。该 view 不授写入或封板资格，任何写入、fact 或 prefix 改动均使旧 guard 失效；所有 parent/Value 读取、比较、输出和取消仍扣同份连续 work/IO。默认 8192 项大表的小 delta 不因此挤爆 4096 point-read 上限；新测试必须证明这一实际路径，不以小表计数代签。

Runtime 的新 event stage 通过同一 `ControlPageContext::charge_work` 扣实际循环/字节工作，不复制、重置或自报额度；任何不足或取消沿原 context 失败 latch。owned clone 前只复用 `qualify_owned_control_allocations` 的既有 pinned allocator/JSON 资格，仍须分别预付实际新增 children 与峰值；该门面不给数据、来源或执行权，也不将其余 Hot 字段泛称为内存已资格。

#8344 在 #8260 的 opaque `PagedActionWorld` 内接管 pending/inflight Effects 与 receipt links：只有一个 Box<World>，不提供 World 引用、into_inner 或 snapshot→World 重建。一次 fallible bootstrap 先把全部原件、完整 identity 索引和 metadata 写入隔离 RootSet，完整成功才清空三个旧 Hot 容器；失败返还原 owner，Actions v1 schema/key 保持。旧 Hot API 与未迁移字段保原合同；完整旧 DTO 和 commitment 仅由显式 fallible、有输出预算的快照路径重建，不作每 Tick capture。

当前 Cold Effects profile 适用于 Stage S1 普通 World。新 opt-in bootstrap 在任何迁移 IO、owned 分配或 Hot 清空前，拒绝仍附带 legacy formal-history reader、非零归档计数及相应旧正式执行 parent/tick 的 profile，并完整返还原 owner；计数为零也不把 attached reader 视为空来源。旧 Hot formal API 不变。该边界不授旧 BFT 归档 reader 内存资格，也不将其迁移列作 M1 前置；新的 RootSet 检查点、重放和恢复义务仍保留。

同 owner 的 batch frame 独占唯一借用，并使 Action、Effect、link 与索引贡献使用同 parent/root/pool/guard 的 ExecutionTransaction。子贡献不自行 seal；准备返回的全部候选及其 owned children 保费用，最终准确 seal binding 校验与分配均在持久提交前完成，ready install 无 IO、分配或 fallible callback。此结构只是 DATA/control 候选，不授 mixed E、Host/WAL/ACK 或恢复资格。PolicyDenied 保原 audit、allocator 和事件顺序，是可提交业务 outcome；结构错误、费用不足、取消及 panic 使事务不可 seal。

新 opt-in Cold command 的结构错误保留 `WorldError::Serde` 类别、双重 poison 与零安装；诊断文字不是旧 Hot API 的逐字 ABI。visual 借用核与 Hot 共用接受域和最终值，Cold 失败不调用旧 Serde 私有 Content 路径；原 Hot 入口仅在失败时按需调用原诊断生成器，保其既有文字及多错误优先级。grant、policy 与 runtime 的三类业务拒绝继续保原错误码和提交语义，不以这一结构诊断边界变更。

真实 emit、handoff、receipt、可信 capability command/stage 与原事件 replay 必须读取同一 cold prefix。identity 包含 birth era，索引列出全部同 identity pending locator；receipt 比对 pending/inflight 全部匹配原件，存在不同 payload 则拒绝 ambiguous。handoff 只看 FIFO 队首，队首已 inflight 返回 None，不借 eligible 索引跳队；pending 淘汰选择 FIFO 首个未 linked，inflight 淘汰保持原字典序首个 eligible。link 仅由已验证 command、receipt 或 replay 内部贡献，保护全部匹配项，不新增公开任意 setter。links 同时参与旧 capability authorization root，不能清空 Hot map 后继续以空 map 算根。

Effects namespace 内固定 nodeID 的私有 AVL 页承接有序存储，窄复用现 marketplace index 的纯旋转与 summary 不变量，不改其活跃路径或引入通用存储 framework。links 按 UTF8 字节长度再字节比较，inflight 按字节比较并保 eligible subtree count；pending eligibility 按 queue sequence。SMT 只负责固定定位与认证，不把其 digest 顺序当作业务顺序。节点 metadata 只保存固定 ID、height/count、摘要及 ValueDAG locator；任意 legacy identity 和 receipt ID 均按真实 record/output/work 预算读取，不假定64字节或受1024B state key限制。key 比较分块读，cursor 验 parent/child、严格顺序、实际数量与头 count，完整逻辑 inorder 为 O(S)，插删只改路径与旋转；所有实际 IO、比较、临时 metadata 与输出均同池连续收费。

授权 root 的七字段结构需穷尽匹配，除 cold links 外的 Hot 组件仅借用；复用现 canonical encoder，按真实 canonical String-key 顺序流 links，保旧 definite CBOR 字节和 SHA256，不建立全 links/keys map，也不使用 O(S²)多遍选择。root 计算本身扫描 S 条链接，不能因索引小 delta 声称 hash O(delta)；超预算或任何错误不返回 digest。world_service_results 不是权限，按既有权威要求排除，已确认的旧 Hot 根错误由 #8342 独立修复；其余 Hot 组件旧合同不因此成为完整 M1/H/RSS 资格。

唯一 reader/generator 有限扩根到 EffectIntent、EffectOrigin 和 CapabilityEffectReceiptLink，沿真实声明、绑定和 semantic manifest 验证 default/custom/config；所有动态 key/link/原件/返回值均保 paid children 与临时峰值。固定 metadata 解码也必须保费用到值真正 drop，不允许裸 Serde 脱 phase。legacy intent payload digest 继续使用原 serde_cbor serializer 的同一字节像，经 metered Write 流入 BLAKE3；不改用 canonical 页字节或另一哈希域。

纵向样板先证明真实 bootstrap→linked emit→handoff→receipt 的 Hot snapshot/root 字节等价、业务 deny 提交 audit、结构失败/drop 零安装，以及 AVL 顺序/长 key/真实费用，再扩完整银行。原世界执行、唯一 seal、Host、检查点、恢复、gateway、Windows 与 M1 实玩仍由原父项承接。Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c、O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39；适用要求与验收见 #8344 / #8159 / #7990。

### 消费唯一 Cold owner 的原件 replay
沿本页既有 StageS1/World 控制状态合同，恢复入口消费现有 opaque Cold owner，整个 journal tail 仅在该唯一私有候选上贡献；不得暴露 World 引用、构造第二 World 或先用 legacy Snapshot 水合已冷移的控制表。原 persistence 的事件序列、checkpoint prefix 长度/末 ID/commitment 检查抽取为私有 routing-prefix carrier，并立即由恢复消费者使用。carrier 只证明前缀和路由，不证明 tail 业务已获授权，也不授可服务恢复资格。

replay 保留原事件 ID、era、time、cause、body 和签名；沿原事件 dispatcher 校验原授权事件，不重跑 sandbox、live Emit 或重新签名。pending/inflight/identity/link 更新进入同一 owner 的实际 indexed transaction，不能查已清空 Hot 控制表作为回退。每个 tick 的原 TC 及全尾每个 `(grant, nonce)` activity→commit 闭包、最终 history/root 检查均须完成后才返回 owner。错误、资源不足、取消或 panic 销毁整候选，不返回部分 World；内部中间 Root 不对外发布。旧 Hot 恢复入口仍委托同一原件验证规则。

入口借用原 Journal DTO，以同一 ctx 的 canonical DATA 编码和唯一 generated WorldEvent reader 建立逐行 paid owned 原件；这不是生产 WAL 原 wire 解码器。原 retained prefix commitment 与完整 Journal 的旧读取 head 语义保持，原件行、临时消费行与编码峰值同时计费。调用者提供真实 TX，整尾只贡献一次；Prepared 仅提供最终逻辑 simulation tick，外层单次 seal 后，qualify 必须核 after.simulation_tick 与候选实际 WorldTime 相同，外部提交 height 不与 WorldTime 混用。

此组件沿当前 StageS1 profile；旧 attached BFT history profile 保持明确不支持并在迁移/IO 前拒绝。checkpoint/tail 可信来源、durable floor、Host 安装与可服务判定仍由外层承担；DATA Root、prefix carrier 或内部 replay 成功不能替代这些资格。新增冷 owned 输出继续使用同 pool/Ordinary、连续 work/IO/取消和 value-first/fee-last 生命周期；剩余 legacy Hot 状态不因此取得全 H 或 RSS 资格。

### 同一 command owner 的付费 raw Wasm 输出
真实 raw 输出接线承接现有 `ModuleSandboxRawOutputV1` 与 sealed bounded worker；新 opt-in raw command 入口复用原 prepare、唯一 World/transaction 与命令后半核，不修改旧 typed API、默认路由或 guest/SDK wire。Runtime 从实际 control context 的 memory 构造 Ordinary worker allocator，调用者只提供真实 executable lease、worker limits、取消来源及输出准入上限，不能以自报同池布尔值或另一池 provider 获得资格。

同源 AST/Model/Graph 生成独立 ModuleOutput serde-CBOR wire profile，严格区分现 canonical reader 的 grammar。解码仍使用原 serde_cbor_2 grammar，保 named/packed/struct sequence、nonminimal、indefinite、未知/重复字段、default/required、内部 tag 的非 active 字段忽略、JSON 数值及原递归上限；先验证原 required output_bytes 是合法 u64，再覆实际 raw.len。充足预算时以实际 ModuleOutput 的原 from_slice 作成功域和值 oracle。新的 raw malformed 结果是 InvalidOutput VM outcome，可用固定有界诊断；不承诺与原 Serde 动态错误文字逐字一致，旧 typed 调用行为保持。

预付 SliceReadFixed scratch，所有 owned 子值和容器增长在分配前准入；opaque paid 输出只借用 ModuleOutput，不裸移出图，保 value-first/fee-last，允许图活过 decoder/context。raw buffer、scratch、typed 图及实际暂存重叠时分别保费，不借用 provider 输出费支付 typed 图。资源不足、取消和 unsupported qualification 均保原 typed 首因；形状/grammar 拒绝本身不使允许提交业务拒绝的候选误判成功。

原 Formal 零分配 CBOR resource probe 可抽窄 work 回调，直接沿同一 ctx 计 visits/bytes/depth 与取消，不建立第二语法解释器或新 Common。旧 Formal 入口的 shape 计数及错误行为保持；新资源深度按 array/map/tag 的子项加一，indefinite text/bytes 的分片不虚加 codec 递归层，仍收实际分片工作。透明 tag 同样受 ctx 限额，原 codec 的 wire 上限不能代替较低 ctx 限额。probe incomplete、统计溢出和不可表示长度不冒充 ctx 耗尽或语法结论，实际 callback Resource/Cancel 首因单独保留，其余仍由原 paid codec 决定。

预扫描的费用只证明那次真实扫描；原 codec 实际执行期间仍须持续收费/取消。可使用原库 unsealed_read_write 公开的 Read 接缝，薄委托 SliceReadFixed 的借用返回与每实际读取、拼接、UTF8 前扫描；不启用 tags 改变解码语义，不建立 Content 中间图或编码长度到 owned 图的倍率。seed 负责真实子值、容器增长与未知子树，任意长输入不进入未预付的错误格式化。

JSON Value 必须沿原 serde_json 的实际调用语义：map 首 key 使用严格 string classifier，后续 key 才按原 String 解码；不得一刀切接受或拒绝 byte-string key。统一 raw_value 配置下，原私有 RawValue token 仅在首 key 激活；其字符串内容须复用原 JSON grammar 并以同 paid seed 建图，保原嵌套、数值、错误及 trailing 行为。可同步借用仍活着的 provider/外层 scratch 文本，不能令其逃逸，额外 JSON scratch 与 typed 图分别保费。

IoRead 单 scratch 的资格不能由 Map/Number 布局推及 float_roundtrip 的 lexical Bigint 临时图。实际 raw JSON 消费前，使用同 State 内一次且预付固定工作/错误内存的有界公共数值语义见证，按锁定原源码及真实 feature-on/off 实验证明所支持分支；意外结果或未支持的 raw numeric scratch 配置明确拒绝，不自报依赖 feature、不建立全局未付 cache，也不把既定五配置结果冒充任意 Cargo feature 的资格。未进入 raw JSON 解析的原 CBOR Value 路径保持原支持范围。

sink 恰好消费一次。GuestDecode 与原 limits VM outcome 先保存在 sink，consume 返回成功，只有 provider 完整成功且 callback 计数准确才取出；真实资源、取消、Host 或协议失败 fatal。成功无 callback、重复 callback、callback 后 Err/Panic 均不得 finish 或覆盖首因。worker 返回后先恢复原 ctx 的 control/paid World 首因，再处理 typed Host/Vm，不从 code/detail 字符串猜分类。

provider 调用位于 control 的 RefCell 借用外；sink、allocator 与运行期 poll 各自短借同一 control，避免重入借用。typed worker 的新增取消桥委托原 execute_component/run/run_shared 核，原 AtomicBool 开关仍有效，不建立第二执行循环。paid 输出贯穿原 Pure/lifecycle、limits、授权、policy、effect/state/emits 后半；旧错误优先序和业务拒绝语义保持，无第二 prepare、World 或独立 seal。

worker 主机侧的请求编码、response header/diagnostic/raw buffer 初始化与读取按真实 chunk 在执行前扣同 ctx 的 visits/bytes，运行期 poll 收真实访问；取消回调不能用零字节工作冒充这部分复制费用。新 work 桥仍委托唯一共享循环，旧 typed/raw/regex 入口保原签名及默认行为。guest 指令继续受原 fuel、地址空间与墙钟限制，组件工作量不代完整 Host/RSS 资格。

Linux Runtime 真接线银行从受检 artifact 路径获取实际 worker，再建立测试 sealed lease；不假定依赖包提供 CARGO_BIN_EXE。producer 根据实际编译 Runtime lib 的 wasmtime feature 构建并收集对应非 test worker，沿原 executable hash/mode/target/feature 与闭包校验分发；consumer 清除外部同名变量，只导出已验证选中 worker 的 OASIS7_WASM_WORKER_TEST_BIN。缺失、角色错误或损坏均明确失败，不跳过真执行，也不新增生产 executable 授权。

原 codec 差分、预算 N/N-1、部分错误/panic、输出晚释放、五种 JSON 配置、真实 SDK/WAT 与 sealed Linux worker、同一 raw command→handoff→签名 receipt→snapshot/replay均由本片验收。Mac mock、只编译或零测试不代 Linux 真执行；部署 lease、完整 Host/E/WAL/Checkpoint、512MiB/RSS与玩法仍由原父项承担。Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c、O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39；实现与完整验收见 #8360 / #8388，剩余父义务见 #7865 / #7867。

### 同一 World 的有序 trusted-command 与控制贡献 frame
本节规定后继 #8393 / #8394 的 opt-in mixed frame；交付状态以该任务的实际代码、测试和合入为准。输入范围为既有 Actions 队列贡献、Effects Emit/Handoff/Receipt 与 trusted raw command，不执行治理、模块安装或任意业务 Action。Effects 的三种请求共用原同核，Emit 内部按原规则淘汰；不新增独立淘汰操作。队列仍可按原 API 存入所有原先合法的 ActionEnvelope（包括治理类）；原件的 DATA 资格不授 Selected、actor、Rule、Accepted 或 Executed 权限。完整生产 RootDriver、StageS1RuntimeHost 与父项默认切流继续独立验收。

frame 独占既有 opaque owner，并持同一真实 ExecutionTransaction、ControlPageContext 与 pool。入口一次核 parent/root/pool/guard、owned-prefix 和 event counter；贡献按调用顺序执行，子项不自行 seal、qualify 或 install。既有单项公开 prepare 入口保留签名与成功域，委托同一内部贡献核。不得通过循环旧公开 prepare、提前安装子候选、重造 World、完整复制旧授权图或另建持久 schema 拼接本批事务。

本批当前值由具体私有 CommandReadView 表达：借用唯一原 World 的不变域，叠加已预付且属于本 frame 的最新更新。capability_grants_v2、nonce、预算、audit、invocation context、receipt、模块 state、资源、Agent 的资源与 last_active、visual、cache-LRU 与 tick schedule 的所有前置和晚校验均读取该视图；同 key 后写覆盖前写，幂等判断也看本批最新值。前项已接纳并准备持久写入的 grant 必须能成为后项的祖先及查重输入，不能把 grant map 混入不变 authority 域。Agent 身份及其未变 children 仍借原 Cell，不为资源投影复制整个 Cell。manifest、module registry/instances/artifact、policy、authority/revocation、owner 与保留归档在本输入范围不变，只借原 owner；增加会修改这些域的贡献须另核完整消费边界。

Actions/Effects 队列、inflight、identity/link 和 eligible 索引直接读取同 TX 的最新控制页，不创建 Hot 控制表镜像。frame 仅持一份当前 Actions/Effects 元数据和逻辑 journal prefix；current head、最后事件及 event/intent id 与 era 随贡献推进，journal/consensus height 保原同 tick 语义，不逐子项增加外层 RootSet 提交 height。子 stage 不从旧 base 的 journal 长度或序号重新起步；最终唯一 seal binding 才绑定本批外层提交高度。一次付费 seed 的 cache/schedule 与同一 event stage 持续存在，各 command 的局部事件与 audit 范围分别记录。持续 cache 必须保持原单命令字段提交后的可观察语义：原 Indexed 路径只持久化 miss 插入，不持久化命中时的临时 LRU 重排，因此 mixed 的 Indexed 取件使用同一 BTree 的只读精确查找，不能把先前命中的临时 recency 带入后项淘汰。保留原 Hot/general cache.get 行为，不以逐命令复制 seed 或线性扫描替代；验收使用容量已满的 A/B cache，依次命中 A、miss C、再访问 A，与原 Hot 逐字段前缀核对命中、淘汰和最终顺序。

WorldState 的授权 root 继续使用唯一七字段 canonical encoder，扩展为排序的多 key 最新更新与 receipt closure 的合并输入，不复制编码规则。新 command 的 audit 随后收到 receipt，或多个 receipt 命中同 audit 时，first/Set 及链接闭合均读最新贡献；receipt closure 不排斥本批 command 更新。state root 同样使用既有 borrowed WorldStateProjection 与原字段 encoder，包含全部贡献的最终视图，不能只哈希最后 command 的 overlay。

所有 owned patch、key、typed graph、容器增长和暂存扫描在实际操作前沿同 ctx 收费及检查取消。新旧值同时存活时分别保费；替换旧值先析构值再退款，保留图不得借 provider、另一 pool 或早已释放的 fee。最终 map slots、字段候选、audit/receipt 分配槽和新旧费用 ledger 在 prepare 阶段完整构造，不将多个单项 Ready.install 串起来充当本批准备。

finish 仅产生一个 PreparedMixed 候选。外部准确一次 seal_with_binding 后，qualify 核完整候选的最终 root、height、simulation tick 与绑定，所有可能失败的验证和分配仍在持久提交前完成。Ready 安装只做已准备值与 ledger 的纯 move，不进行 hash、IO、clone、insert、分配或 fallible callback；本节不因提供 Ready 就声称生产 WAL durable/ACK 边界已接通。

Effects Emit 返回的 PolicyDenied 保留原可提交事件、allocator 与幂等语义，后项可以继续。原 command 核返回的权限、预算或 sandbox VM Err 则保原 typed 错误分类，并使整个 frame 不可提交；不得清除已失败的 latch 或把 Err 改为可提交 outcome。seal 前的结构错误、资源不足、取消、Host 或 panic 同样保首因，使 TX/ctx 双 latch 不可继续封板，并析构全部 frame 候选。seal 后的 binding/TC/qualify 错误使 ctx 失败并禁止产生 Ready 或安装，已 sealed 的结果不授本 frame 的发布资格；此时不再持有可变 TX，不声称撤销外部 seal。两阶段失败均保持原 owner 的逻辑状态、原件、根及 retained fees 不变。provider 调用仍在短借控制对象之外，raw/typed/运行期取消沿既有唯一 worker 核。这里的回滚仅覆盖本 frame 的 World/事务候选，不承诺撤销 provider 自行产生的外部 IO；正常模块 effects 仍以意图贡献，按原外部派发提交边界处理。

验收至少包含同序的队列贡献→raw command1→handoff→签名 receipt→raw command2：后项必须看见前项 nonce、预算、模块 state、资源及 receipt 的真实变化，核连续 ID/era、全部最终 state/auth root、一次 seal 和实际费用寿命。原 Hot producer 的相同有序输入提供独立结果预期。重复 nonce、晚预算不足、后项坏签名、末 TC/资源错误、取消和 panic 分别核原业务/fatal分类；fatal 不安装任何前项。保原单项、whole-command、原件 replay 与真实 Linux worker 银行。组件预算与晚 drop 不代全进程 RSS、完整 E/Host/Checkpoint、性能或实玩资格。

单 TC 的独立测试 oracle 在 World 内部测试模块使用原 Hot prepare 和字段应用接缝：原 prepare_trusted_module_command_with_staged_context 仍完整验证并生成临时 consensus 候选，只调用其 apply_fields_infallible，不安装任何中间 consensus_record；Effects handoff 使用原 take_next_effect。receipt 在原 effects 模块机械提取原 install 的字段应用部分，供原生产 install 与内部测试共用，保原 prepare/签名验证、closure-before-ACK 和赋值次序，不复制字段或另造验证器。最后仅调用原 record_tick_consensus_for_tick 安装一次实际 TC。不得循环公开 install 后删除中间 TC 冒充等价；此内部测试接缝不授生产 RootDriver 权限。

公开 mixed command 保持真实 Raw worker 输入。Mac 连续业务回归可使用仅 cfg(test)、World 内部的 Legacy mixed driver，直接委托同一内部贡献核并保旧单项兼容；它不新增公开 Legacy mixed API，也不证明 Raw 解码、worker 或分配资格。正式 Linux 必须另跑公开 Raw 两 command 的真实跨 prefix 正控，覆盖 nonce、预算、模块 state 与 receipt，不以单次 smoke 或本地 Legacy 结果代签。

Trace refs: O7-REQ-a15a1b8e-8b7f-4c6a-9cb5-2f949730496c、O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39；本节只细化同 World、mixed-prefix 与唯一封板的当前组件，剩余义务继续见 #8159 / #7865 / #7990 / #8021。

[r1]: ../engineering/rust-governance/rust-engineering-contracts.design.md#boundary-matrix
[r2]: runtime/runtime-integration.md#factory-wear-integration
[r3]: runtime/runtime-integration.md#rule-plan-performance
[r4]: runtime/runtime-integration.md#rule-plan-recovery
[r5]: runtime/runtime-integration.md#rule-plan-example
[r6]: runtime/runtime-integration.md#rule-plan-run
[r7]: wasm/wasm-interface.md#wasm-rule-plan-v1

[r8]: ../p2p/prd.md#p2p-authority-profiles
[r9]: ../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc7-time
[r10]: ../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc16-pending
[r11]: prd.md#runtime-autonomous-tick-rule
[r12]: ../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc7-scale
[r13]: prd.md#runtime-generation-persistence-contract
[r14]: ../p2p/prd.md#p2p-single-authority-durable-commit
[r15]: prd.md#runtime-journal-suffix-recovery
[r16]: ../product/world-infrastructure/prd.md#sc-infra-008
[r17]: ../product/world-infrastructure/prd.md#sc-infra-009
[r18]: ../product/world-infrastructure/prd.md#sc-infra-010
[r19]: ../product/world-infrastructure/prd.md#sc-infra-001
[r20]: ../product/world-infrastructure/prd.md#sc-infra-003
[r21]: ../product/world-infrastructure/prd.md#sc-infra-004
[r22]: ../product/world-infrastructure/prd.md#sc-infra-005
[r23]: ../product/world-infrastructure/prd.md#sc-infra-006
[r24]: ../product/world-infrastructure/prd.md#sc-infra-007
[r25]: ../product/player-entry-distribution/prd.md#sc-entry-009
[r26]: ../product/player-entry-distribution/local-launch-session-continuity-and-recovery.prd.md#req-entry-launch-001
[r27]: ../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-001
[r28]: ../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-002
[r29]: ../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-003
[r30]: ../../crates/oasis7_runtime/src/tests/execution_transaction_regressions.rs
[r31]: ../../testing-manual.md
[r32]: ../../crates/oasis7_runtime/src/tests/persistence.rs
[r33]: ../../crates/oasis7_runtime/src/tests/persistence_recovery_tests.rs
[r34]: ../../crates/oasis7_chain_execution_bridge/src/host/execution_bridge/tests/driver_authoritative_recovery.rs
