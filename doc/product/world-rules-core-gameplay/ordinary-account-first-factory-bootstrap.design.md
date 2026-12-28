# 普通账号首厂工业起步专项设计

## 文档身份

- 配对产品 PRD：[`first-session-and-continuation.prd.md`](first-session-and-continuation.prd.md)
- 上位产品 PRD：[`prd.md`](prd.md)
- 生命周期：`active`
- Owner role：`producer_system_designer`
- Last reviewed：2026-11-19
- 专业域权威：[`game 专业 PRD`](../../game/prd.md)、[`首局工业 walkthrough`](../../game/gameplay/gameplay-industrial-representative-execution-walkthrough.prd.md#3-五阶段玩家-walkthrough)、[`受治理的区域能力与扩展`](governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-007)、[`工业原生内容交付设计`][r3]、[`world-runtime 专业 PRD`](../../world-runtime/prd.md)、[`testing 专业 PRD`](../../testing/prd.md)

本文是配对首局 PRD 的专项设计，补齐“普通账号已经进入世界并取得有效 Agent/Context，却没有预置工厂、厂址、建设许可或建材”时，首局怎样继续。它继承配对 PRD 的 `REQ-FIRST-INDUSTRIAL-*`、`REQ-FIRST-BRANCH-*`、AC 与 FS 组合验收，不创建第二套产品要求或完成状态。

专业 authority 继续拥有地点权利、建设许可、资产账本、资金结算、空间冲突、BuildFactory、持久化、receipt、API 与测试实现。本文只定义首局怎样消费这些事实，使首厂成为玩家学会独立推动一次世界目标的体验载体，而不是把全部内部系统变成新手课程。

<a id="first-factory-experience-shell"></a>
## 1. 首局目标在普通账号起步中的应用

### 1.1 首局真正要完成什么

首局目标、知识预算及各项成果的分判统一沿[最小可独立游玩][r1]。本文将它应用到普通账号的地点和建材缺口：玩家理解当前目标、自己与 Agent 的分工、主要承诺和真实结果，并能独立决定补足条件、改道或停止；取得地点、建厂和首产物分别记录，不能代替该能力的观察。

### 1.2 本情境的成果边界

| 结果 | 成功含义 | 不能代签什么 |
| --- | --- | --- |
| 首厂建成 | 建设结果与归属、位置和类型一致的 factory asset 可核对 | 首次生产、稳定能力、交付或需求满足 |
| 首产物完成 | 配对 PRD 选定的 `production_only` completion profile 成立 | 稳定能力、终端交付或需求满足 |

真实 blocker 下，学习能力按主 PRD 的独立观察判定，首厂和首产物仍保持未完成。prepared/bootstrap 环境中的建设成功只证明其实际世界结果；不能由此推断玩家理解、持续能力或继续意愿。

### 1.3 起步时的知识预算

| 本次信息 | 呈现方式 | 原因 |
| --- | --- | --- |
| 地点用途/期限、总费用与占用、主要风险、原请求状态 | 改变当前承诺的部分进入首读 | 玩家必须知道确认和离场的实际后果 |
| 地点授权、材料来源和结算引用 | 按需展开，影响当前决定的缺口提升为主阻塞 | 玩家理解“允许建设、材料可用”，不必先学习全部内部对象 |
| 长期权利转让、复杂物流、组织治理、多阶段补偿 | 后续遇到时解释 | 不作为此次普通账号起步的学习门槛 |

按主 PRD 的信息优先级，默认突出一个主要目标、一个主要 blocker、一个当前决定和一个下一动作。其他真实可用路径可比较，系统目录不变成新玩家任务清单。

## 2. 当前断点与设计取舍

Issue #6042 的试玩输入表明：普通账号已经完成登录、Agent/Task 绑定和有效 Context 读取，但工业观察没有给出该主体可用的材料、厂址或位置授权；现有 starter 样例依赖内部 bootstrap 预置。这个事实证明当前代表性链的普通账号前置尚不能由现有样例代签，但不证明全仓相关能力均不存在。

本设计采用以下取舍：

- **能力先于推荐**：首局工业主推荐沿原整链 Gate；缺条件时先给可执行的准备动作或真实替代目标，不把解释缺口当作整链可达。
- **一个默认路径先于完整目录**：首读提供一条当前安全的 starter 方案；其他路径按阻塞或主动比较展开。
- **一次关键确认先于逐 authority 点选**：地点使用、建设许可、建材和费用可以组合成一个玩家可理解的承诺，系统证据仍分别成立。
- **玩家语言先于专业术语**：默认说“可用地点、允许建设、建材已到位、总承诺、实际结果”；专业对象按需展开。
- **Agent 处理机械步骤**：玩家确认目标和主要承诺；普通校验、同条件刷新、材料转移和建设提交可在有效授权内代办。
- **真实不可达先于假顺滑**：缺地点、资格、许可、供给或实现时返回 blocker 和替代目标，不静默注入资产。
- **首厂与首产物分开**：Build evidence 和 factory asset 只完成工厂节点，不签发生产里程碑。

<a id="ordinary-bootstrap-journey"></a>
## 3. Canonical 玩家旅程

### 3.1 进入：先给目标，不先给系统目录

玩家完成 Agent/Context 入场后，系统在后台读取世界、区域、主体、地点和供给能力。满足原整链 Gate 时可以说明“建立基础冶炼设施并生产第一笔铁锭”；尚缺地点或建材时，先说明当前真实可做的准备目标及其完成边界。玩家不需要先浏览区域治理、市场和资产系统，也不会把“准备地点”误解为已经承诺首产物可达。

首读只显示：

- 设施将带来的真实能力；
- 当前推荐的地点和整体方案；
- 主要成本、期限和风险；
- 当前最主要 blocker；
- 需要玩家确认的一个决定，以及下一步。

### 3.2 比较与确认：一次有意义的承诺

当前专业合同及正式入口支持时，starter 方案可以组合有限期地点使用权、建设许可和 build-kit。玩家确认的是完整承诺：“在这个地点、以这些实际成本和期限建立这座设施”。原确认绑定主体、地点、用途/期限、费用和占用上限、允许代办的动作、有效期及失败/退出边界；一次界面确认不使多个 authority 变成一个已经原子提交的事务。

提交前必须能回答：

- 我将得到什么；
- 我将付出、占用或可能损失什么；
- 哪些条件仍可能变化；
- 失败时哪些价值保留、释放或仍待确认。

若当前只有一条合法路径，不伪造多路线策略。玩家仍可以暂缓、查看证据或选择真实可用的替代目标。

### 3.3 授权内代办：Agent 处理机械步骤

确认目标与承诺后，Agent 或协调器可以在有效授权内代办报价刷新、地点/许可取得、材料采购或预留和建设提交。以下变化必须重新交还玩家：

- 总成本、地点、期限、用途或主要风险实质变化；
- 需要原确认之外的权利、支付、不可逆效果，或原授权已失效/不覆盖当前动作；
- 默认路径失效，必须在真实替代目标间选择；
- 结果未知，且恢复方式会产生新的承诺或风险。

原承诺已明确包含的付款、权利取得和建设提交，可以在范围和额度内代办；每步仍按当前 authority 重验，不因其不可逆就重复索要同一许可。普通字段转换、校验和同条件重查不应成为连续确认按钮。Agent 的模型回复不能代替 authority 接受、世界效果或 receipt。

### 3.4 反馈：先讲结果，再讲证据

反馈顺序固定为：

1. **发生了什么**：已完成、正在处理、被拒绝或结果尚未确认；
2. **为什么**：成功的关键事实或当前主要 blocker；
3. **付出与保留**：实际消费、占用、损失、仍有效的权利和材料；
4. **下一步**：进入生产、修复、改道、等待或安全停止；
5. **证据**：按需展开原 request、receipt、asset 和 authority refs。

首厂建成和首产物完成使用不同反馈与 evidence refs。后续铁锭只归其实际结算账本；开放 Assembler 候选不表示铁锭已经转入 builder 账本或支付了建设，只有真实受支持的转移与消费才能表述该用途。重新连接只恢复既有结果，不把旧成功再次播报成新事件。

### 3.5 离场与回访

首厂建成、遇到可理解 blocker 或主动暂缓，都可以成为自然停点。离场前保留：当前目标、最近决定、已成立事实、未决请求、主要 blocker 和回来后的第一动作。

回访从权威事实重新投影，不复活过期授权，不假定旧报价仍有效，不重新结算旧效果。若原请求结果未知，恢复沿原 identity 查询；刷新世界快照不能代替原请求核对。

<a id="first-factory-profile-gate"></a>
## 4. 普通账号准备动作与原整链 Gate

本文复用配对 PRD 的 [Starter Industrial Feasibility Gate](first-session-and-continuation.prd.md#222-starter-industrial-feasibility-gate)及[同初态前向组合](../../game/gameplay/industrial-native-content-delivery.design.md#starter-fresh-forward-gate)，不另立首厂 Gate 顶层结果：

- `candidate_available`：同一份 fresh authority snapshot 已证明所选 starter chain 可达原 profile 的完成边界。当前 `production_only` 必须包含适用建厂及生产所需的累计材料/电力、授权、实际生产结算与原里程碑条件，不能只证明工厂能建成。
- `no_safe_starter_chain`：整链尚不可证明，保留 `current-evidence-backed` / `target-contract` / `unknown/not_tracked` 分类、主要 blocker、已保留/消费价值、`next_action`、`next_recheck` 和真实替代目标。缺实现或未知来源不能填成安全候选。

缺地点、授权或建材时，原 Gate 仍可给出受支持的准备动作；玩家不必先拥有材料才能查看合法取得材料的方案。这些动作按自身报价、资格、当前可执行入口和独立结果作决定，完成后重新评估整链；准备动作可用不把原 Gate 自动改成 `candidate_available`。若只证明建设可达，明确该建设目标及生产缺口，不承诺首产物可达。无法证明具体准备或替代动作时，保留缺口与安全停止，不把未来市场、租赁或代建名称当成按钮。

Gate 和准备方案预览都只读，不产生 reservation、权利、资金 hold、材料移动或建设效果。原共享评估者仍只模拟当前 profile 规定的有限建厂/生产路径，不因本设计暗加采购、tenure 或外部服务调用。取得前置依真实已结算事实进入后续快照；每次实际提交仍须 fresh revalidation。

一个发布普通账号首厂能力的世界至少声明：适用主体、默认地点/材料来源、目标 factory、权利和许可边界、报价/预留/过期语义、无安全路径时的替代目标，以及运维 bootstrap 与普通玩家动作的隔离。Profile 是能力声明，不是每个账号的资产注入脚本。

<a id="first-factory-authority-model"></a>
## 5. 权威对象与玩家语言

| 专业事实 | 玩家首读表达 | 玩家可以依赖 | 不能由它推导 |
| --- | --- | --- | --- |
| Agent / Context | “你的 Agent 可以在这些范围内代办” | 谁能请求和代办哪些动作 | 地点、许可、材料或免费供给 |
| Site offer | “可申请这个地点，费用和条件为……” | 当前报价及其条件 | 已取得使用权、已预留地点或允许建设 |
| 有效地点使用依据；适用时为 tenure | “你可以在这里按这些用途和期限使用” | 已成立的地点、用途和时间窗口 | 当前建设许可、材料或已建成 |
| Construction authorization | “当前允许建设这类设施” | 当前主体、地点和用途可建 | 长期地点权、材料或完成结果 |
| Supply / material fact | “建材已到账 / 已为本次建设保留” | 来源、数量、成本、在途/到账/预留 | 地点/许可有效或建设必成 |
| Capital / hold | “这些资金可用，其中一部分将暂时占用” | 可支付余额和当前占用 | 地点或材料所有权 |
| Build disposition | “已接受 / 正在处理 / 被拒绝 / 尚未确认” | 原请求当前权威状态 | 首产物或稳定能力 |
| Factory asset | “这座工厂已归属并位于这里” | 工厂身份、归属、位置和状态 | 已完成生产 cycle |

专业实现可以保留 tenure、permit、ledger、reservation、escrow、receipt 等准确名称，但首局默认入口必须先翻译成玩家问题。

组合方案可以由一次玩家确认触发多个 authority，以下不变量仍成立：

- Context 不生成地点、许可或材料；
- 所选世界/profile 要求的地点使用依据和建设许可分别成立；
- 材料必须由本次建设的合法消费账本提供；代保管或绑定原请求的预留仅在专业建设合同明确支持时适用；
- Build request 引用同一主体、地点、许可、材料和当前版本；
- Factory asset 与 build evidence 的 owner、location 和 type 一致；
- 冲突或缺失保持 blocked/unknown，不由客户端猜测补齐。

<a id="first-factory-supply-boundary"></a>
## 6. 地点、建材与 bootstrap 边界

### 6.1 默认 starter 方案

推荐默认路径是受治理、数量和用途有限、具有真实费用/配额的公共 starter 方案。它可以组合有限期地点使用权、建设许可和 build-kit，减少新玩家在多个系统之间切换；系统仍保留各自 authority、有效期和结算证据。

首厂需要所选世界/profile 声明的合法地点使用依据和当前建设许可，不要求永久土地所有权，也不把完整长期 tenure 生命周期自动加成所有已有合法 starter 的前置。现有 site/location authority 只在其原适用范围内使用，不能冒充长期 tenure。公共方案若采用 tenure，取得、用途/期限、维护及退出按 [GR-007](governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-007) 和其专业合同成立，期限应覆盖方案所承诺的建设及使用窗口；当前建设许可不替代该权利，该权利也不替代当前许可。

这条目标路径的接点按下表核对；它们是评审和后台执行节点，不要求玩家逐项操作。未发布的正式能力标为待实现，不能由页面组合补齐。

| 节点 | 入口、资格和权威来源 | 实际成立的证据与失败后动作 |
| --- | --- | --- |
| 读取当前处境 | 当前账号的有效 Agent/Context、原世界与可读的地点/材料报价；沿原 first-claim 来源读取 | 注册、OC 领取、资源观察分开；缺来源或身份时查询/恢复，不借用其他主体库存 |
| 取得可用地点与建设许可 | 当前世界发布的地点 offer 与正式申请/授权入口；核原主体、资格、用途、期限和空间冲突 | 原使用权/许可结果均可核对后才进入建设；拒绝或过期则保留已成立事实，比较其他真实地点或停止 |
| 取得首批建材 | 当前公开供给的正式购买/领取合同及真实库存；材料种类和数量沿[工厂内容与原建造 plan](../../game/gameplay/industrial-native-content-delivery.design.md#native-content-catalog) | 真实转移/领取结果及正确消费账本；在途、缺货、资金不足分别显示，未支持自制的建材不能建议自行生产 |
| 建设并接回生产 | 当前 BuildFactory 入口重验地点、权限、材料、费用与原请求 | build evidence 与 factory asset 一致只完成首厂；重新评估原整链 Gate，缺生产输入/电力时保留生产缺口 |

### 6.2 其他真实来源

默认路径不可达或玩家主动比较时，才展开：玩家/组织市场、迁移到其他区域、自行生产建材、代建合同和租用既有产能。租用既有产能可以进入真实生产链，但不能标为玩家自己的首厂建成。

### 6.3 公共供给与运维 bootstrap

公共 build-kit 必须来自真实库存，其来源可以是世界创生、区域资本采购、实际生产或受治理的运维初始化。普通玩家只消费公开 offer/contract；内部 `/bootstrap`、`/grant` 或等价能力不可见、不可调用，也不能作为玩家步骤或普通账号试玩证据。

入场的 `starter OC` / LLM 帮助、只服务 slot-1 claim/upkeep 的受限余额、世界可采资源、玩家可消费材料分别沿[原资源边界](../../game/gameplay/gameplay-agent-claim-economy-contract.prd.md#22-cold-start-resource-boundary)与[first claim 来源][r2]读取。只有合同允许的真实余额可支付该报价；OC 领取或矿点可见都不直接生成建材。公共库存若来自初始化，仍须有合法世界来源和普通玩家可消费的公开合同，不能用给指定账号追加物料代替该链。

报价中的 available、世界总库存和矿点剩余量都不是玩家已拥有材料。材料须实际到达正确消费账本；受权保管或原建设请求预留只有在当前专业合同允许建设消费时才满足该前置。在途和未结算采购保留其状态，不作为当前可用投入。

### 6.4 Fresh feasibility 与建设

不可逆提交前重新核对：actor/Context、适用地点使用依据、建设许可、空间冲突、建材、资本/费用、profile 的其他前置、世界时钟和原 request identity。专业结果至少区分：

- precondition rejected；
- accepted / unstarted；
- active / pending；
- completed with build evidence + factory asset；
- result unknown；
- failed with effects。

玩家不需要记住全部内部状态名，但必须读懂当前含义、已发生价值和下一步。首厂完成后只把真实 factory identity、控制/权利、位置和 operational state 交给既有生产链，不自动发放生产输入、电力或首产物里程碑。

<a id="first-factory-state-and-recovery"></a>
## 7. 状态、阻塞与原请求恢复

### 7.1 玩家级状态

入口使用少量玩家级状态组织体验：

- **可以决定**：方案和主要承诺可读；
- **正在处理**：原请求已接受或执行中，但未宣称完成；
- **需要处理阻塞**：明确主要原因和当前动作；
- **结果尚未确认**：可能已生效，沿原请求查询/恢复；不能用同一投入或相冲突的新请求绕过未知；
- **建设完成**：build evidence 与 factory asset 一致；
- **改用替代目标**：进入既有产能、代建等真实路径，但自己的首厂未完成。

内部实现可以有更多阶段，不能要求玩家理解完整状态机才能继续。

### 7.2 阻塞与恢复

| blocker | 首读说明 | 当前动作 | 禁止行为 |
| --- | --- | --- | --- |
| 无安全地点 | 当前区域没有可用方案及 next recheck | 等待、迁移、市场或既有产能 | 免费生成坐标 |
| 资格/许可不足 | 缺少哪项条件及已保留事实 | 满足资格、换方案、申诉或停止 | 把 Context/付款当授权 |
| 建材不足 | 已到账、在途、预留和缺口 | 补购、自制、等待、代建或改目标 | 用 OC/世界总量补零 |
| 报价陈旧 | 哪项事实改变、旧承诺如何处理 | requote 或停止 | 静默换地点/价格/期限 |
| Authority unknown | 原请求和最后可信事实 | query/reconcile 或安全等待 | 新 identity 盲重试 |
| 部分效果 | 已消费、占用、可追回、损失分别说明 | 释放、补偿或新计划 | 宣称完全回滚 |
| 实现未接线 | 当前能力不可用 | 转向已实现目标并记录交付缺口 | 调用运维接口掩盖 |

恢复建议不保证成功，但必须来自当前 action contract，并说明会保留什么、承担什么新成本、何时再次核对。没有安全恢复动作时返回重新定目标，不无限等待或重复同一失败调用。

### 7.3 幂等和未知结果

同一 request identity + 同一规范 payload 返回原 disposition；同一 identity 不得换 payload。断连、重放和回访恢复原历史，不把旧成功重播成新事件。取消只作用于合同允许且尚未结算的范围；结果未知时禁止默认生成新 identity 重提。

缺少 factory 投影不足以证明 BuildFactory 未生效；支付被 hold 也不足以证明建设已经接受。只有权威确认无效果，或专业合同明确允许安全重试时，才开放重新提交。

## 8. 入口信息层级与 Agent 能动性

### 8.1 三层信息

| 层级 | 默认内容 | 使用时机 |
| --- | --- | --- |
| 首读层 | 目标、主要方案、总成本/占用、影响本次承诺的用途/期限与损失风险、一个 primary blocker、主动作、结果和下一步 | 每次当前决定 |
| 展开层 | 原政策条款、材料来源与费用计算明细、其他真实方案的比较 | 玩家主动查看；不隐藏改变本次决定的事实 |
| 证据层 | authority、policy/version、ledger/reservation、request identity、receipt/asset refs | 审计、恢复、高级玩家和 QA |

任何会改变权利、不可逆损失、资源占用或恢复可用性的事实都必须从展开/证据层提升到首读；其余内部细节不能挤占首读层。

Viewer、pure API 和适用 Agent 可以采用不同呈现，但必须对目标、承诺、主要 blocker、结果、允许动作、复查条件和 evidence refs 保持同义。没有专业 command 的按钮只能查看/比较，不能伪装成可提交。

### 8.2 Agent 主体感

首厂样本至少能追踪：

`玩家目标/承诺 -> Agent 或协调器代办 -> 权威校验 -> 建设结果/阻塞 -> 玩家下一决定`

验证玩家能动性时，需要指出哪项玩家目标或约束改变了后续行为；Agent 活动量、解释篇幅、确认次数或最终建设成功都不能单独证明控制感。原确认之外的新成本、权利承诺、不可逆效果或越界变化必须回到玩家决定；原范围内的合法代办按 §3.3 执行。

<a id="first-factory-validation"></a>
## 9. 验证与证据边界

### 9.1 最小独立游玩观察

按主 PRD 的[最小独立游玩][r1]及原真人方法，不给按钮路径和专业术语答案，只给真实目标与必要情境。完成当前决定后，观察玩家能否自行说明并继续：

- 当前目标是什么；
- 哪部分由自己决定，哪部分由 Agent 代办；
- 主要承诺或成本是什么；
- 系统实际接受/发生了什么，或为什么被阻塞；
- 下一步为什么是继续、恢复、改道、等待或停止。

术语背诵不计通过；工作人员代操作不计自主完成。真实 blocker 下，仍须取得上述五维观察及一个与当前事实相符的自主决定，才能按主 PRD 判定学习；只会复述“不可用、退出”不足以证明全部能力。首厂未完成和学习各维未观察到的部分分别保留，工厂碰巧建成也不能补齐缺失的理解证据。

### 9.2 分层证据

| 需要证明 | 证据 | 不可替代边界 |
| --- | --- | --- |
| 世界执行正确 | rights/supply/build/asset 的专业测试和真实候选结果 | 玩家自述不代签世界事实 |
| 信息可读 | formal 入口任务完成、错误路径和提示介入记录 | 字段存在、截图或作者走查不代签 |
| 玩家理解 | 无逐步指导的解释与下一决定；单约束变化可迁移 | 完成脚本或术语问答不代签 |
| Agent 主体感 | 玩家目标/约束与实际行为/结果精确关联 | Agent 活动量和长解释不代签 |
| 继续动机 | 无额外催促的下一目标、自然离场和实际回访 | 理解、继续点击或预约第二场不代签 |

### 9.3 代表性场景

| 场景 | 核心判定 | 层级 |
| --- | --- | --- |
| 普通账号正常首厂 | 一个主要方案、原承诺内代办，无特权路径、build/asset 成立；整链推荐另外满足原 Gate | `test_tier_required` + actual play |
| 无模型的首批生产 | 普通玩家从初始状态自行准备、查看报价、明确提交首批，核对生产回执、归属、正量铁锭和持久里程碑；不调用模型，不产生第二份代办提交 | `test_tier_required` + actual play |
| 无安全路径 | blocker、保留价值、next recheck 和替代目标可理解 | `test_tier_required` + actual play |
| 资格/许可不足 | 不产生假成功，玩家知道怎样修复或停止 | `test_tier_required` |
| 建材不足/供应耗尽 | 资本、世界资源、在途和可支配材料不混同 | `required`；争用 `full` |
| Quote/policy drift | requote，无旧条件不可逆提交；只有原承诺实质变化才重新确认 | `test_tier_required` |
| 仅建设可达 | 建材足够但生产输入/电力不足时，整链仍为 `no_safe_starter_chain`，可用准备动作和生产缺口分别表达 | `test_tier_required` |
| 断连/结果未知 | 原 identity 恢复，不盲重试 | `test_tier_full` |
| Build vs production | 建成与首产物反馈/receipt 分开 | `test_tier_required` |
| 多入口 | Viewer/API/Agent 同目标、承诺、blocker、结果和下一步 | `test_tier_full` + entry evidence |
| 首局理解 | 不靠步骤提示完成解释和下一决定 | actual human play |

文档 checker、合成 fixture、运维 bootstrap、局部自动化或 prepared-world 成功只能证明其实际范围，不能证明普通账号首局、玩家理解、继续意愿或发行就绪。

<a id="ordinary-starter-v1-contract"></a>
## 10. 首版默认方案与实际入口

本节将 §6 的公共方案收敛为首版实施合同，承接原 [REQ-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#req-first-industrial-001) 至 [REQ-FIRST-INDUSTRIAL-008](first-session-and-continuation.prd.md#req-first-industrial-008)；它不声明下面的接口已经交付。实现、受测版本和仍未满足的条件由消费 PR 与 #6042 记录。

### 10.1 统一创世的有限边疆储备与滚动扩环

Trace refs: O7-REQ-68214dc7-c00b-4c0d-8c3b-c1c24fb52502；O7-REQ-d4944a59-ccf3-4f96-95ac-45c0ca50cf51；O7-REQ-3013b8cf-e3db-4506-a30a-db34e25ed636；O7-REQ-066843dd-9e40-4148-8933-d369d16b55a2。

多人持续世界不存在单机式的“是否开启新手池”可选项：世界采用创世一次性封印并发布的 `ordinary-industrial-starter-v1` **World Frontier Reserve（世界边疆储备）**。世界须在创世时固定场地清单、有效 location anchor、Ring-0 公共微仓、建设类型和公开供应账户，并向供应账户与 `ecosystem_pool` 一次性投入有来源的有限储备；没有这些事实的合成测试 fixture 仍返回未提供该方案，普通请求只消费已发布库存，不能触发印钞补货或为申请者调用 bootstrap setter。

显式 DevLocal 技术试玩与多人预览世界初始化入口 `initialize-preview-world` **无条件**初始化统一的多人边疆拓扑（移除 `--ordinary-starter` 可选模式分裂；默认 hardened public-read 入口与显式 `--profile devlocal-provider-v1` 均包含同一有限公共边疆储备与 `(SLOT_COUNT + provider) × 100_000_000` 原子单位的有限 `ecosystem_pool` starter OC 预算，公开有限供应账户与预分配演示主体的账本和资格完全隔离）：
1. **Ring-0 公共微仓（`civic-micro-depot-0`）**：锚定于 `(0, 0, 0)`（`is_micro_depot = true`），由系统供应主体持有公共站点标识，供各环玩家与 Agent 同址投递或成交 `SiteBeacon` 区域订单。
2. **四环同心滚动边疆（`4` Rings × `32` Parcels = `128` 编号拓荒地块）**：单份公开方案支持上限 `128` 个编号拓荒地块（按编号顺序每 `32` 槽划分为 `Ring 1..=4`；保留既有 `1..=32` 槽单测样本兼容）。每个地块绑定独立的 `SiteFragmentEnvironment`（权威径向 `chunk_coord` 及派生只读空间坐标，按 `metal` 铁脊、`carbon` 碳盆、`silicate` 硅铜哨站三类互补矿脉生态位分布有限 `fragment_*_vein` 矿脉，且 `Ring 1..=4` 矿脉储量按 `1.00x / 1.25x / 1.50x / 1.75x` 逐环递增以形成外环富矿采掘与内环深加工的自然比较优势贸易）与归属该 slot 的独立五类设施实例档案族（首期 `Smelter MK1` 及受个人首产物里程碑解锁的 `Radiation Power MK1`、`Miner MK1`、`Carbon Thermal Power MK1`、`Assembler MK1` 建造电力与工厂 profile）。
3. **平等独立首厂立足与相邻滚动扩环**：无论第 1 名还是第 33+ 名新入场主体，均享有完全相同的 `1-per-owner` 独立首厂生存配比——每座 Smelter 建设电力为 `10`（`StartOnlySink`），按同一版本真实建设义务与 **5 批** canonical 铁锭配方（产出 `15 iron_ingot`，总计 `10 + 5 × 8 = 50` 电力）核足；玩家炼完 5 批后利用 `Radiation Power MK1` 的 `0` 建设电耗特性（`6 iron_ingot`）先手恢复持续电力（`+12/tick`），再投入 `8 iron_ingot + 4 电力` 建成 `Miner MK1` 达成 `positive_net_self_sustaining` 自循环（保留既有 2 批最小首产单测 fixture 的兼容能力）。创世默认仅开放最靠近中心的 **`Ring 1`**（`slots 1..=32`）以保持早期人口空间聚拢；当当前已解锁环的剩余可用槽位数（计入已按 §10.2 守恒回收的过期未建厂槽位后）**`< 4`** 且仍有未解锁储备环时，权威状态读取与 `Claim` 准入确定性自动解锁下一相邻外环（`Ring 2` → `Ring 3` → `Ring 4`），禁止跳过尚未达到饱和阈值的内环提前挑拣外环富矿地块。供应账户创世总库存恰等于储备总槽位数（`128`）乘以单份完整义务，全生命周期满足 `创世总储备 == 供应账户当前余量 + 活跃已领及在途已转化消耗` 的严格守恒。有限库存与固定初始化方案进入 genesis artifact；genesis identity 确定后，初始化器绑定世界并发布 offer，之后才开放服务。重复启动只验原结果，不能补货。普通主体入场仍须既有正式 participant policy/identity 配置，供给初始化不授予该权限，也不创建玩家账号或预置个人资产；采用范围不扩张到未经声明的其他正式部署。

已发布方案的世界绑定必须在后续真实提交和重启中保持，即使该世界尚未启用 participant 管理。执行器只从已核验的持久世界恢复原 genesis/chain 身份；缺失或与方案不一致时拒绝启动，不重新绑定方案或授予入场权限。

公开供应主体不能通过旧 `ClaimStarterOc` 或经济认领入口变为个人资产；发布时要求它没有个人 owner/claim，已发布后由 Runtime 与权威 reducer 拒绝认领。这个约束保护有限供给来源，不能只靠 Viewer 隐藏旧入口。

供应方使用独立系统主体的材料账本与真实电力余额。方案提供 canonical Smelter 的全部建材、已声明批次（默认紧凑自循环为 5 批，最小首产样本为 2 批）canonical 铁锭配方的原料，以及明确发布的建设和生产电力额度。每个 slot 的实际 factory ID 预先绑定与 kind 相符的有效 factory profile 和 construction power profile，其 revision 纳入方案；建设电力不能由 `base_power_draw` 推算。包内容按该版本的真实建设义务及已声明批次生产的完整 `effective_consume` / 电力义务核足，适用 product profile 的 maintenance sink 计入实际投入。条件或供给不足时不发布正向可达承诺。建材、输入与电力的数量、来源和当前余量是同一版本方案的权威内容；显示、扣账和测试使用这份内容，不由 Viewer 重算另一个礼包。材料先进入领取者的合法消费账本；进入厂址输入账本的转移另有正式动作与回执。首版不发放铁锭、已建成工厂或首产物里程碑。

领取采用一次性活跃配额：同一世界创生身份下，每个稳定 owner binding 至多持有一份活跃（未被过期回收）的拓荒领取。该限制不随 request、Task、执行端或凭据代数改变而重置，也不因更换 Agent 获得第二份。资格来自正式 participant 登记和当前 owner 证明，不能要求旧 starter OC 领取记录，也不能把可制造 Agent 当作新的普通账号资格。方案不自动给予动作代办授权。

首版将限时拓荒开发优先机会（[REQ-WR-FI-002](frontier-expansion-and-world-information-boundaries.prd.md#req-wr-fi-002)）与建成首厂后的独立地点使用权（tenure）清晰切割：领取仅授予绑定具体场地与首厂实例的**限时拓荒建设租约**，首厂建成后才确认为长期有效的站点建设与生产使用权。每个已领取 slot 绑定实际 site 与归属该地块的独立 factory 实例族，工厂类型沿 canonical / progression catalog，实例不能使用全世界共享的固定 ID。

### 10.2 领取、场地建设托管、限时租约回收与结果隔离

公开读取至少包含方案/世界/规则版本、当前已解锁环（`unlocked_ring` / `total_rings`）、拓荒建设租约时长（`pioneer_lease_ticks`）、当前已解锁环内可用 slot、供应主体、领取资格与限制、确切投入与到账目标、当前主要 blocker，以及可执行领取入口。读取没有预留或发放效果。领取携带所确认的方案与 slot 版本、当前普通主体及原请求身份；owner 证明来自正式验签，不能相信客户端填写的 owner 字段。

一次领取在同一权威提交中完成供应扣账、个人到账、slot 占用、地点/建设授权、稳定 owner 的领取记录以及 **`lease_until_tick = committed_at + 300`**（`ORDINARY_STARTER_PIONEER_LEASE_TICKS = 300`）的拓荒建设租约登记；任一条件失败则全部拒绝。请求准备投影、真实安装、增量持久化和 journal replay 必须给出相同状态根。供应不足、请求未解锁外环、竞争失去 slot、资格变化、旧版本或锚点失效不能留下部分到账或部分授权。

为同时防范批量建号套现（Sybil liquidation）与死号永久圈地（zombie squatting），未建成首厂的拓荒租约执行**场地绑定建设托管（Site-Bound Construction Escrow）与确定性守恒回收**：
1. **首厂建成前的建设托管锁**：在领取记录绑定的首厂 `claim.factory_id`（`Smelter MK1`）尚未建成（`!factories.contains_key(&claim.factory_id)`）且无该首厂的在途建造（`pending_factory_builds`）期间，该领取处于未确认 tenure 的建设托管态——Runtime 准入严格拒绝涉及该主体或托管站点账本的 `TransferMaterial`、`SiteBeacon` 挂单/吃单、非 `(claim.site_id, claim.factory_id)` 的其他 `BuildFactory` 以及非系统 `WorldRule` 资源扣减（`MoveAgent` 零电耗零物料不受影响）；若当前 tick 已超过 `lease_until_tick`（`now > lease_until_tick`），逾期的首厂 `BuildFactory` 亦立即拒绝（`pioneer_lease_expired`），确保建设启动窗口与逾期回收窗口严格互斥。一旦首厂 `claim.factory_id` 在租期内启动并建成，建设托管锁立即解除，地点使用权（tenure）独立确立，后续逾期不再追溯收回，主体可自由搬料、排产、扩建与参与信标贸易。
2. **`300` Tick 逾期未建厂确定性守恒回收**：若 `now > lease_until_tick` 且 `claim.factory_id` 既未建成也无在途建造，建设托管不变量保证 `100%` 的 `claim.materials` 仍在 `agent:<claimer>` 账本、`100%` 的 `claim.electricity` 仍在领取者电力余额中。Hot 与 Paged 自治世界规则生命周期（`action_id == 0`）在同一权威事务中将该份 `claim.materials` 与 `claim.electricity` 全额原路退回公开供应主体 `SUPPLIER_ID`、将 `site.owner_agent_id` 与授权列表重置回 `SUPPLIER_ID`（单调递增 `site.authority_revision` 以使旧缓存/租约失效，且不篡改原已发布 `offer_digest`）、停用该主体的过期 location 授权，并在原领取记录写入 `reclaimed_at = Some(now)`。回收完成后，该地块立即回归对应环的可用池供新入场主体申领；同时因原 owner 净留存资源为零，其活跃领取视为空，日后回流时仍可在当前开放环重新申领一份可用拓荒地块（不因曾超时掉线而永久丧失游戏开局资格）。

相同 actor/request 和内容回读同一结果；相同请求改内容返回冲突。换 request 不能绕过活跃已领取记录；重启不能补发。收到提交接受还不等于领取、建厂或生产已完成，原件未知时只查询原身份。领取不锁定后续建厂/生产成功：它们仍分别重验权限、材料、电力、租期和当前条件。

后续首产物沿原 `starter-industrial-smelter-to-assembler-v1` / `production_only` 完成边界，按[工业内容的实例适用分支](../../game/gameplay/industrial-native-content-delivery.design.md#starter-and-initial-state-applicability)由活跃（未回收）普通方案记录显式绑定 owner、真实 factory 实例、配方、profile/revision 和结算原件。旧固定实例的历史样例保留其原有范围；全局里程碑或另一玩家的工厂、产物不能成为本人的完成事实。多人边疆世界中，玩家自身的 `claim.first_production`（或认领首厂 `claim.factory_id` 完成正量 `iron_ingot` 结算）仅解锁**该玩家本人**建造地块预置进阶发电/采矿设施（`ordinary-starter-{rad-power,miner,thermal-power}-<slot>`），绝不跨玩家提前解锁尚未首产的其他主体，且 `owner_energy_loop_projection` 须面向持有活跃领取的玩家精准投影其个人首产状态及地块预置设施/站点候选 ID。Assembler 仅为真实后继候选，首版不需要先建成它。

### 10.3 同一普通主体贯通正式消费者

首版正向路径以正式 participant、Task/Context 和其 World Service 为执行来源。Browser BYOK 与 pure API 使用这一身份及同一世界；Browser 使用相同签名公钥，并不能证明 legacy Viewer 的 `player_id`、绑定 Agent 或结果投影已经相同。不得只复制字符串、选择 Agent 或以邮箱相同代替权威绑定。

普通方案的读取、领取、建厂、搬料和排产须具有同一 canonical 主体的真实消费者。玩家直接操作使用正式签名/Context/原件机制，并标为玩家操作；Agent 代办使用模型决定与相应授权。若首版采用 Viewer 内的 canonical 普通账号面板，该面板须完整显示其实际主体、当前目标、成本、合法动作及原结果；不能跳到另一身份的 legacy 按钮继续主路径。未接通的旧入口保留原范围，不由此面板的成功代签。

业务动作授权与 executor 注册分开：正式 owner-control 能力须支持精确对象的 native action grant 创建、撤销和原件查询，并将 owner 签名、当前身份、nonce、世界与额度/期限带入权威处理。`BuildFactory` 必须从正式授权入口进入白名单及后续报价，不使用 test-only grant 作为普通账号证据。服务器尚未发布该能力时，入口应报告授权前置缺失；切回本地模拟 lane 不能当作接通。

面板读取现有业务 grant，显示具体对象、动作类别、额度及期限，玩家确认后经同一 owner signer 调用正式 owner-control，发送前保存原件。只有原件 committed 且当前权威读取确认匹配，才开放对应动作；unknown 只查询。已耗尽但未撤销或条款不同的旧 grant 不能用更换 ID 隐式覆盖，须按正式撤销/重新授权处理。业务授权可合并进一次明确的业务确认，无需另设独立页面；首次铁锭代办只授予本次 factory 的 ScheduleRecipe 与已确认电力上限，不自动续额度。

首批完成后若继续排产，先核对首批提交原件与现存业务授权。即使额度已耗尽，原授权仍占用该工厂的排产范围。owner 签名提交 `Revoke`，指定原 `grant_id` 及其 `expected_revision`。回查同一撤销原件，确认工厂与授权 ID 一致、版本递增、`revoked=true` 且保留已耗额度，方可另签后续预算。普通首厂回归从版本 1 撤销至版本 2，再授权四批。领取站点产物使用[自有站点同址直取规则](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md)，逐项匹配来源站点、收货 Agent 和物料（允许客户端显式传入规范 `priority`，仍严格维持零距离、无路由、同地自有活跃站点边界），执行前重验当前权属。Ring-0 公共微仓（`civic-micro-depot-0`）不开放无托管裸 `TransferMaterial` 覆盖写账，而是通过 `SiteBeacon` 托管订单簿（`PostSiteBeacon` / `FulfillSiteBeacon` / `CancelSiteBeacon`）进行同地撮合交割。

owner-control 授权写入不依赖模型 Key 或模型运行状态。公开领取沿本节专用 WorldRule 合同，通过明确玩家点击建立的直接操作许可、匹配 offer scope 的业务 grant、当前合法 executor Context 和原件机制提交；建设、搬料和首批排产均可使用同一直接操作机制。直接许可限制对象、参数与一次原件，不要求启动模型，不计作 Agent 代办；它与模型 run 互斥并共享未决原件检查。不得放宽现有模型执行许可，或为完成玩家按钮而后台启动模型。

玩家自行排产与 §10.4 的 Agent 代办共用当前工厂的正式单批报价、业务授权、一次提交限制及原请求核对。启用正式浏览器玩法的部署须允许在关闭模型代办时完成手动首批。手动确认展示实际资源承诺，不要求同意供应商计费。只有明确选择代办后才另行确认模型预算。切换执行方式先核对是否已有请求，保留未决原件，不能将另一种方式当作重试通道。切换前尚未提交时，重新核对当前条件并按所选方式确认。

### 10.4 一次真实代办和下一决定

首版选定的 Agent 代办是：在玩家自己的 Smelter、厂址原料和电力已就绪后，检查当前条件，按已确认的 `recipe.smelter.iron_ingot` 单批方案至多提交一次，并沿原件报告结果或阻塞。基础 canonical plan 当前为铁矿 4、燃料 1、配方电力 8，预计铁锭 3 与炉渣 1；实际确认同时展示 fresh quote 的完整消耗，包括适用维护投入。实际提交必须使用同一 fresh signed quote 的 action，不能由模型或 UI 拼造 plan。

确认绑定世界、owner/Agent、Task、当前目标/fence、executor、工厂、配方、批次、主要投入上限、模型预算与一次提交许可。现有 active goal 不被后台默改；不一致时走正式目标变更或停止。本轮只接必要读取、同条件报价、一次排产和停止；建厂与搬料在该代办之前完成，不把未接通工具写进 Agent 承诺。

服务端 grant 负责其实际支持的对象、动作类别、额度和有效期；受限 Browser 执行器另在代码中约束精确配方、批次与一次提交。现有 grant 没有配方/次数字段，不能宣称它已经提供跨客户端的单批硬限制；需要扩大保证范围时先补正式授权合同。只写 prompt 不构成受限执行。

提交许可与原件持久绑定，在发送前占用；pending/unknown 同样消耗许可。刷新、重入、重新 Start 或迟到模型结果不能产生第二次动作。一次接受后仅允许必要查询，不自动新开下一轮排产。停止只取消尚未提交的未来步骤，不能撤销世界已接受的义务。

本人首轮真实结算后，入口展示实际投入/所得、当前库存、有效权利与主要限制，撤去逐步指定下一答案的推荐。玩家可以在当前条件允许时自行选择再做一批，或明确保留资源、暂缓新动作并查看未决义务；无可执行生产时只提供真实恢复与暂缓选择。保留正常帮助，不把“懂了”、关闭卡片或任意点击写成学会。下一决定及理由、帮助介入、实际动作/原件分别记录，仍由原真人方法判断学习；暂缓本身不补齐未观察到的理解维度。

## 11. 实施拆分与未决边界

后续实施按独立结果拆分：

1. 原整链 Gate 的普通账号缺口、准备动作与玩家级 read model；
2. 地点/许可的正式 offer、issuance、过期与查询；
3. 真实 build-kit 供应、到账/预留和 bootstrap 隔离；
4. fresh feasibility、BuildFactory、build evidence、factory asset 与原请求恢复；
5. Viewer、pure API、Agent 的首读/展开/证据层；
6. 普通账号端到端和真人最小独立游玩验收。

本普通账号组合的实现与玩家验证尚未核实；已有 starter 局部实现与历史样本仍按原专业来源理解。首版方案和事务边界沿 §10，具体支持世界的固定场地清单、电力额度和总库存必须在正式初始化中发布并测试；未发布前不宣称方案可用。补货、长期 tenure、跨客户端精确次数硬授权及其他世界/入口的采用不在首版默认能力中。任何后续扩展都不能削弱首局知识预算、真实权利/材料、无特权路径、幂等和无假成功要求。

相邻 authority：[`first claim / generated context`][r2]拥有入场和 Context；[`REQ-WR-GR-007`](governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-007)及区域治理专业设计拥有地点权利；[`工业原生内容交付设计`][r3]拥有工业内容和 bootstrap 专业边界；配对首局 PRD 与其主设计拥有首产物、持续能力和回访；runtime、账本、空间/建设与持久化 authority 拥有事务、receipt 和 replay；testing/QA 拥有实际方法和 verdict。

## PRD REQ/AC fragment mapping

本文继承配对 PRD 的要求和验收，不建立第二套 requirement authority。下表列出本情境对原 REQ/AC 的承接；完整首局、持续能力及其余情境仍由配对 PRD 与主设计覆盖。

| PRD requirement | Design coverage | PRD acceptance |
| --- | --- | --- |
| [REQ-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#req-first-industrial-001) Trace refs: O7-REQ-68214dc7-c00b-4c0d-8c3b-c1c24fb52502 | [体验壳](#first-factory-experience-shell)、[能力 Gate](#first-factory-profile-gate)、§3 | [AC-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#ac-first-industrial-001) / [AC-FIRST-INDUSTRIAL-002](first-session-and-continuation.prd.md#ac-first-industrial-002) |
| [REQ-FIRST-INDUSTRIAL-002](first-session-and-continuation.prd.md#req-first-industrial-002) Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95 | §3、§8、[验证](#first-factory-validation) | [AC-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#ac-first-industrial-001) |
| [REQ-FIRST-INDUSTRIAL-003](first-session-and-continuation.prd.md#req-first-industrial-003) Trace refs: O7-REQ-d4944a59-ccf3-4f96-95ac-45c0ca50cf51 | [供应边界](#first-factory-supply-boundary)、§6.3 | [AC-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#ac-first-industrial-001) / [AC-FIRST-INDUSTRIAL-002](first-session-and-continuation.prd.md#ac-first-industrial-002) |
| [REQ-FIRST-INDUSTRIAL-004](first-session-and-continuation.prd.md#req-first-industrial-004) Trace refs: O7-REQ-81c0bc21-36ef-400d-9398-31859b9a08b2 | §3.4、§6.4、§9.3 | [AC-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#ac-first-industrial-001) / [AC-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#ac-first-industrial-005) |
| [REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005) Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | [状态与恢复](#first-factory-state-and-recovery)、§7.3 | [AC-FIRST-INDUSTRIAL-003](first-session-and-continuation.prd.md#ac-first-industrial-003) |
| [REQ-FIRST-INDUSTRIAL-006](first-session-and-continuation.prd.md#req-first-industrial-006) Trace refs: O7-REQ-d0041aa9-1dfb-46a0-95e0-67417b39bfa3 | §7.2、§9.1 | [AC-FIRST-INDUSTRIAL-002](first-session-and-continuation.prd.md#ac-first-industrial-002) |
| [REQ-FIRST-INDUSTRIAL-007](first-session-and-continuation.prd.md#req-first-industrial-007) Trace refs: O7-REQ-df0617cf-2ab6-40ca-934b-f050d6a66812 | §3.5、§8、§9.2 | [AC-FIRST-INDUSTRIAL-004](first-session-and-continuation.prd.md#ac-first-industrial-004) |
| [REQ-FIRST-INDUSTRIAL-008](first-session-and-continuation.prd.md#req-first-industrial-008) Trace refs: O7-REQ-757636b1-c9e9-4e7a-97d1-460de105daf3 | §3.5、§8、§9 | [AC-FIRST-INDUSTRIAL-004](first-session-and-continuation.prd.md#ac-first-industrial-004) |
| [REQ-FIRST-BRANCH-001](first-session-and-continuation.prd.md#req-first-branch-001) Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1 | §2、§3.2、§6.2、§7.2 | [AC-FIRST-BRANCH-001](first-session-and-continuation.prd.md#ac-first-branch-001) |
| [REQ-FIRST-BRANCH-002](first-session-and-continuation.prd.md#req-first-branch-002) Trace refs: O7-REQ-2e82fef6-bbb5-43b6-a7d0-833905e8e8a3 | §3.5、§7、§9.1 | [AC-FIRST-BRANCH-002](first-session-and-continuation.prd.md#ac-first-branch-002) |

[r1]: first-session-and-continuation.prd.md#minimum-independent-play
[r2]: ../agents-world-simulation/prd.md#first-claim-generated-context
[r3]: ../../game/gameplay/industrial-native-content-delivery.design.md
