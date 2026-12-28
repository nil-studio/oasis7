# Viewer 发行体验总改造设计

- 对应需求文档: `doc/world-simulator/viewer/viewer-gameplay-release-experience-overhaul.prd.md`
- 历史阶段实施与验收记录：GitHub task issue evidence。

## 1. 设计定位
本文是 Viewer-domain 的视觉/交互配对设计；产品语义仍以
[`doc/product/agents-world-simulation/player-readable-world-stage.prd.md`](../../product/agents-world-simulation/player-readable-world-stage.prd.md)
为上游权威，终端 shell 的 Viewer 边界以配对 PRD 的
`Terminal Viewer Authority` 为准。本文不把目标 shell 当作已发货或发行放行事实。

## 2. 设计结构
- **Player shell（当前默认）**：全舞台世界棋盘、紧凑权威 HUD、低存在感 edge dock、按需 contextual console。
- **Director（显式 opt-in，安全边界已实现）**：可保留密集工具，但不改变玩法语义、进度或回执因果；生产成功进入仍依赖可信 issuer。
- **信息层级**：`World / Targets / Command` 为主路径；`Search` 是 Targets 内的
  `#entity-search` 兼容过滤/导航能力，`Diagnostics` 次级；`Quote` 属于 Command/Console 上下文。
- **反馈**：`Action Receipt` 负责玩家因果，已实现的 `world_feed/v1` 仅是环境上下文投影。
- **Fullscreen HUD**：桌面以 `Next Move` 主动作区和 `Objective / Player Leverage` 从属
  上下文区并列；窄屏把主动作放在第一行、上下文放在第二行，保持 DOM 与键盘顺序一致。
  `More / Diagnostics` 仍从次级入口可达。

### 2.1 需求承接与分配表

本表承接首局方案、分支指引、吸引力样例以及 Viewer 性能要求；未触及的 shell、权限及发布条款保持原有适用范围。

| 上游 requirement / acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [REQ-FIRST-BRANCH-001][r1] Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1 | 当前区域专业化的主指引与完整分支承诺同义，保留真实可用工业动作 | [分支投影职责][r20] | gameplay / runtime 发布动作；Viewer 消费 | 不新增治理或冲突机制，不重排 shell |
| [REQ-FIRST-BRANCH-002][r6] Trace refs: O7-REQ-2e82fef6-bbb5-43b6-a7d0-833905e8e8a3 | 回退报价和样例 gate 在截止前、边界及恢复后保持同一窗口判断 | [吸引力样例回退窗口][r21] | gameplay 样例阶段；Viewer / QA 结构回归 | 不新增真实 Runtime 回退，不代签真人可玩性 |
| [REQ-FIRST-INDUSTRIAL-002][r8] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95 | 查看、查询、提交及成果表达同一对象和实际方案。 | [当前方案交互][r16] | gameplay/M4 参数与报价；Runtime 因果；Viewer/QA 入口验证。 | 不重建 Shell/Inspector，不由 UI 补算成本。 |
| [REQ-FIRST-INDUSTRIAL-005][r9] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | 报价失效、迟到响应和未知结果保留原请求语义，不重复提交或误归因。 | [当前方案交互][r16] | M4/Runtime identity 与重验；Viewer/QA 时序验证。 | 不新增恢复权限，不以退出界面取消已提交动作。 |
| [REQ-FIRST-INDUSTRIAL-008][r10] Trace refs: O7-REQ-757636b1-c9e9-4e7a-97d1-460de105daf3 | 首产物成果连接真实后继目标与自然离场，重入保留既有成果和未决义务。 | [当前方案交互][r16] | gameplay 后继条件；Runtime 结算；Viewer/QA 续玩验证。 | 不把候选当建成，不扩张 Agent 授权或生成离线收益。 |
| [REQ-FIRST-INDUSTRIAL-006][r4] Trace refs: O7-REQ-d0041aa9-1dfb-46a0-95e0-67417b39bfa3 | 主体/目标限定的能力与恢复查询保留真实原因、动作、证据和未知。 | [主体能力与恢复查询][r17] | Runtime/gameplay 查询；Viewer 仅呈现。 | 不新增 repair/rebuild/pivot，不覆盖全部工业规则设计。 |
| [REQ-FIRST-INDUSTRIAL-007][r5] Trace refs: O7-REQ-df0617cf-2ab6-40ca-934b-f050d6a66812 | API/Viewer 分开个人能力和世界上下文，恢复状态/动作同义。 | [主体能力与恢复查询][r17] | 实际 API/Viewer 路由 adapter；QA 对账。 | 共享合同不证明端到端 parity 或全部工业 profile 已覆盖。 |
| [REQ-ENTRY-PERFORMANCE-001 / AC][r2]；Trace refs: O7-REQ-7e64b369-3c32-4671-a1af-205bc5a75251 | 世界刷新时可交互，过载可解释且不丢事实 | [显示投影与调度][r19] | Viewer Host / bridge / QA；Runtime 继续提供权威快照 | 不承诺任意世界规模或低端设备，不改变动作执行 |
| [REQ-ENTRY-PERFORMANCE-002 / AC][r3]；Trace refs: O7-REQ-25030f5c-c246-4b72-b637-de9dc6b520ae | 有界等待，同版本复用，损坏/版本切换安全恢复 | [资源交付与恢复][r22] | Web build / loader / HTTP deployment / QA | 不解决账号、provider 或后端故障，不开放离线可玩 |
| [REQ-FIRST-BRANCH-001][r1] Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1 | 在方案面板同源展示三档批次工期/流动性与耐久附加电耗，并在首局 HUD 默认折叠次级金融/配额指标与聚合四态流水线摘要 | [飞轮三档预览与首局认知折叠][r14] | M4/Runtime 权威报价与快照投影；Viewer 与 pure API 对齐 | 代码与双入口投影已合入（三档批次预览与耐久附加电耗随 #9836 `bfca99aa` 合入，首局认知折叠与四态摘要随 #9838 `8e07d083`/`6c44d05c` 合入），S6 图形与真人体验另验；不在前端私算工期或以折叠隐藏高后果风险 |
| [REQ-WR-IA-002][r12] Trace refs: O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63 | 在重连首屏渲染 `Dilemma Inbox` 两难抉择卡，并在 `256 KiB` `RenderInputV1` 预算内优先投影空间危机预警环与站点托管信标标记 | [飞轮三档预览与首局认知折叠][r14] | Runtime `DilemmaInboxView` / 空间危机与信标状态；Viewer Host / Bevy bridge | 代码与舞台叠加层已随 #9838 (`6c44d05c`) 及 #9840 (`1a91e614`/`de8e6832`) 合入，真人 L4/L5 体验另验；不超出 `500` 标记/`100` 标签显示预算 |
| [REQ-PROMPT-002][r23] Trace refs: O7-REQ-a82f1ee8-9d70-442c-9972-5f49f6665293 | 在 Command/方针提交前渲染只读三行出征意图复诵与风险倾向胶囊切换，明确区分未提交校准草稿与权威已应用状态 | [有损指挥复诵与结果态战报印记][r25] | `PreFlightIntentEchoV1` 投影 / `viewer_interaction_panel` | 代码与双入口切流已随 `#10666`（`preflight_intent_echo_card.jsx`）合入，S6 实机与真人试玩另验；复诵切换不自动发送，不抢占中文 IME 组合输入焦点 |
| [REQ-AGENT-STAGE-001][r24] Trace refs: O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616 | 在回执、回访首屏与舞台同源呈现三元组结果电报、捷报拆封头、行动体战功呼号落款及零连续动画开销的结果态定格地貌印记，消除前台裸机器动作串 | [有损指挥复诵与结果态战报印记][r25] | `OutcomeDispatchV1` / `HarvestUnpackHeaderV1` / `RenderInputV1` 定格印记 | 代码与双入口切流已全量合入（定格地貌印记 `#10657`、结果电报/捷报拆封 `#10703`、深层富矿揭晓印记 `#10723`、战功勋章与呼号落款 `#10724`、待开奖悬念栏与救援回响 `#10725`），S6 实机与 L4/L5 真人试玩待验；严守 `PriorOutcomeUnknown` 对账置顶与 `256 KiB / 500 标记 / 100 标签` 预算 |
| [REQ-AGENT-STAGE-001][r24] Trace refs: O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616; O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63 | 战术舞台按活跃 `MountedCapabilitySlot` 渲染真实机体职能轮廓与耗材余量角标；回访面板在 `<= 2` 张 `DilemmaCardV1` 下方展示后台机体折叠困境摘要，并提供结构化信标发单/履约、微仓运维与星区匿名动态流 | [舰队角标、信标交互与三期载荷预算][r26] | `derive_fleet_role_from_slots` / 舰队 `DilemmaInboxView` / 信标与微仓宿主动作 | 代码与组件切流已合入（`#10946`、`#10947`、`#10948`），待 `#11048` S6 与 L4B/L5 体验验收；不以名称正则伪造未挂载硬件能力，不突破 2 张展开困境卡上限 |
| [REQ-ENTRY-PERFORMANCE-001 / AC][r2]；Trace refs: O7-REQ-7e64b369-3c32-4671-a1af-205bc5a75251 | 将 Phase 3 三波次全部新增快照/舞台字段封顶在最坏 `<= +4.8 KiB` 增量内，继续严守 `RenderInputV1 <= 256 KiB / 500 标记 / 100 标签` 与相同 revision 零重算约束 | [舰队角标、信标交互与三期载荷预算][r26] | `oasis7_world_gameplay_projection` / `pixel_world_render_input.js` / QA 载荷门禁 | 代码与投影切流已合入（`#10946`、`#10947`、`#10948`），待 `#11048` S6 与 L4B/L5 体验验收；零新增 60fps 连续动画循环或高频轮询 |

## 3. 当前实现与目标边界
- 当前 `main` 的 Player 是 fullscreen、world-first 单舞台：世界棋盘为首屏主体，
  `Objective / Next Move / Player Leverage` 是叠加 HUD，`World / Targets / Command`
  由按需 drawer 提供。旧“左侧/中间/右侧”三栏只适用于显式、能力门控的 Director
  工具密度，不能作为 Player 的当前 IA；主动作及从属上下文也不是常驻工具栏。
- 当前实现保留 focus/right-panel 兼容 hooks，且 `#entity-search` 仍是 Targets
  过滤入口；这些是实现基线/债务，不是第二产品模式或终端 authority。
- 当前页面仍以 Recent Events/Gameplay Feedback 等现有投影为准；它们不能被重命名为
  World Feed。独立 `world_feed/v1` 由 runtime journal 投影并通过 Viewer transport/panel
  呈现，`#viewer-world-feed` 是稳定实现 anchor，`receipt_ref` 无明确 runtime 身份时为 `null`。
- 目标契约暂不声称存在 `OASIS7_VIEWER_EXPERIENCE_MODE`、`ViewerExperienceMode`
  或 `RightPanel*` 运行时资源；需要这些字段时另开 runtime/viewer slice。
- Director 的 capability verifier、本地 fail-closed adapter 和 Player↔Director state machine
  已实现（Launcher 恒不可用的 `/api/public/director/capability` 占位死路由已下线，未配置可信 issuer 端点时本地直接返回 `director_capability_unavailable`），所以这是
  已实现安全边界而非已放行的 operator 能力。目标实现仍须由 Viewer/QA 以真实桌面、移动、
  键盘和空/不可用状态验证。

<a id="shell-interaction-recovery"></a>
### Shell 交互与恢复实现边界

本节对应配对 PRD 的 Shell 局部合同。2026-10-12 基准 `5e930fa` 已有路由、Prompt 草稿、
列表/舞台投影、Feed state 和 renderer loader 接点；待修的具体时序按 #3425 独立验收，
不因同一文件已有功能就宣称该路径通过。

- 路由切换在一个 transition 内协调受管理浮层、disclosure、aria 与 focus。离开 Diagnostics
  时关闭实际 fixed 面板，而非仅改 hash；只管理注册的 shell surface，保留普通 disclosure。
  Escape 使用实际打开状态和既有 IME 优先级，返回入口仍可获得焦点。
- 选择模型与草稿模型分离：同 Agent 重选只刷新 selected object；dirty 草稿继续引用原编辑
  baseline。显式 reload 或对应 Apply 的权威确认才按原规则刷新草稿；新的授权失效仍优先
  进入安全 blocked，不借“保护草稿”显示无权读取的新值。
- Targets filter 在列表 projection 上执行。host/bridge 输入使用同一快照中受会话可见性约束、
  未被关键词裁剪的实体/地点/设施集合；真实删除和权限变化在源集合生效，不用旧场景缓存补回。
- Feed transport 的 page 状态与合并后的显示状态分开。state reducer 在同 world/epoch 的
  连续 cursor 上保留/去重已有窗口，空增量不清空也不覆盖为 empty；replay 未追平前仍保留
  replay 语义。panel 与 HUD 共用这一结果；gap/reorg/unavailable 按原恢复边界处理。
- renderer loader 区分未初始化、在途、成功和失败。失败 promise 不得永久缓存为后续 Retry
  的结果；只清除该失败 attempt 的引用，避免迟到失败清掉较新的初始化。每次重试重新走
  descriptor、bytes、size/hash 与 init；当前在途请求共享，成功实例复用，持续失败保持
  unavailable。Host Retry 不触发整页刷新、测试模块重置或另一 renderer 的隐式切换。

| 独立场景 | 最小有效验证与现有接点 | 不能证明 |
| --- | --- | --- |
| S3 导航/浮层 | `viewer_terminal_shell` 路由及相关 UI 测试；实际 1440×1000、390×844 下 More→World/Back/Forward、Targets/Command→World，核 geometry/visibility/focus 与 IME | hash 或 DOM attribute 单独正确不证明舞台可操作 |
| S4 同 Agent 草稿 | 实际 selection→state→Prompt panel 路径，覆盖 dirty/clean、成功 Apply、明确 reload、跨对象、control-lost/stale | 草稿存在不证明授权或应用成功 |
| S5 搜索与舞台 | `pixel_world_host` 及列表集成测试：输入关键词、再接收 snapshot，核列表裁剪而世界 entity/fragment/facility 不受裁剪，另核删除/不可见 | mock 列表结果不证明真实渲染 |
| S7 Feed 空增量 | `world_feed_transport`→`world_feed_state`→`world_feed_panel` 与 HUD；非空→同 cursor 空、多页 replay、追平、首次空、gap/unavailable | reducer 单测不代签 transport/panel；空页不证明 LIVE |
| G3 页面内 Retry | `pixel_world_runtime_module_wasm` 和 Host 集成：同模块首次 503、下一次正确 bytes、连续失败、成功复用和并发 single-flight；可见变化再做 S6 | 测试 reset/重载不证明页面内恢复；mock bytes 不证明 GPU readiness |

这些是后续行为验证的选择规则；本次只修改合同，不启动 Runtime/provider 或宣称浏览器验收。

### Expanded visual contract (target handoff)
- Player HUD 的层级固定为条件性 attention、`Objective`、一个主导性的 `Next Move`
  动作、`Player Leverage`/selection context、`Action Receipt`；World Feed 仍是收起的
  ambient chip。`world_read` 的 `tick/agents/routes/fragments/hotspots` 只有在既有
  projection 明确发布时才可作为次级摘要，不能假设 Power/Data/Consensus 等字段存在。
- `Next Move` 使用单一 CTA + 内联 blocker；不要复制 Stage Hero 文案或让 World Feed
  代替 receipt。主动作/从属上下文的结构已实现；剩余视觉和交互验收按当前候选、场景及
  受影响表面记录，不能把结构存在当作整个视觉目标已通过。
- Agent Console 默认先显示 selected context、授权 command/chat、blocker 与 receipt；
  raw snapshot/JSON、auth/capability、prompt override、world-scale 和 Director 工具
  默认收起到 `Diagnostics / More`，不改变控制权或 fail-closed 语义。
- Focus 的用户-facing 名称为 `Cinematic View / Minimal HUD`；保留 `focusMode` 兼容
  hooks。显式进入后只保留世界、选择标记、当前 objective/blocker、存在中的 receipt 和
  退出入口；Escape 按既有 local-surface → Focus 顺序处理，IME composition 优先。
- 这些约束不新增协议/runtime 字段，不改变仿真、replay、renderer、Director capability、
  ownership、经济或玩家权限；真实 headed 证据必须覆盖 `1440x1000` 与 `390x844`。

### Player visual handoff（既有结构与持续验收边界）

The next bounded visual pass uses this reading order:

`connection/renderer/blocker attention → Objective → one dominant Next Move → selected Agent context / Player Leverage → Action Receipt → collapsed World Feed`.

- Objective and Next Move must not repeat the same instruction. Objective and Player Leverage
  share the supporting context; only Next Move has the dominant actionable surface. The current
  `PixelWorldCommercialHud` and terminal-shell CSS implement that structure, with Next Move first
  on narrow screens. Geometry, input and accessibility acceptance remain candidate-specific.
- Action Receipt outranks ambient events and helper copy whenever present. Player and Cinematic
  must not show duplicate causal receipts; first verify the current normal/compact overlay geometry
  in a headed browser, then make presentation ownership explicit rather than masking overlap.
- Player-facing identity uses `name → label → id`. Raw IDs, `boundPlayer`, internal enums, and raw
  confidence values are secondary metadata or Diagnostics. Accessible names follow the same rule,
  selection has semantic state, and visible focus cannot depend on color alone.
- `LIVE` is a factual status, not decoration. The HUD must visually distinguish current, stale,
  reconnecting, offline, and renderer-unavailable states only from authoritative existing state;
  it must not synthesize liveness from an old snapshot or a running animation.
- Renderer Unavailable keeps the world shell usable and offers an honest visible recovery action.
  Retry does not promise that an incapable browser can acquire WebGL2 support.
- On narrow screens, Command keeps the selected readable Agent identity, truthful status,
  Objective, and close/back path visible while details scroll. Cinematic entry, readout, feed,
  fallback, diagnostics, and receipt each need a distinct safe-area slot.

账号与准入、Targets/重入、模型连接和次级安全工具的整体旅程见[页面模块§10.9](viewer-page-module-design-2026-06-18.design.md#uiux-entry-session-world)；本节既有视觉和§8报价/结果职责保持不变。

#### Agent Context presentation boundary

`Agent Context Lite` may present explicit selected identity/location, Objective, published Next
Move, blocker, Player Leverage/execution state, and the latest explicit causal Action Receipt.
Non-causal feedback may remain visible as status only; it is never a Receipt. The formal causal
surface is the existing Viewer `data-viewer-overlay="receipt"` surface, with the existing
`#viewer-action-receipt` Player anchor where applicable, and there must be exactly one per active
Player/Cinematic presentation. Unknown, missing, local-pending, and stale values remain visibly
distinct. World Feed, recent event text, cursor movement, wall-clock time, coordinates, or raw debug
objects cannot create intent, progress, success, ETA, relationship, rationale, or a second Receipt.

`Agent Console V2` is a later contract-gated design surface. ETA, energy, cargo, module health,
relationships, plan/memory/rationale, provider or cost data, multi-Agent graphs, and new control
verbs require producer/runtime/agent definitions for source, freshness, permission, missing-state,
idempotency, and receipt semantics before visual design is treated as implementable.

#### P1-A Agent Context Lite（既有实现与分项验收边界）

P1-A 先实现一个 Agent-only composition，作为后续实体 Inspector 的窄入口；Location、
Facility、Territory、Organization、Depot、Module 的 generalized Inspector 明确是 post-P1-A。
它不把当前 Player shell 扩成常驻三栏，也不声称已实现完整的 Agent Console V2。

- **Composition seam**：设计绑定现有
  `crates/oasis7_viewer/software_safe_src/viewer_app.jsx` `InteractionPanel`。该组件继续负责
  Command/chat 的 route 和 control boundary；Agent Context Lite 作为其中的 selected-Agent
  display region，而不是新的 dock 或独立 runtime surface。
- **Display-model seam**：canonical extraction 固定为
  `crates/oasis7_viewer/software_safe_src/viewer_agent_context_display_model.js`（纯
  source-level projection）与 `crates/oasis7_viewer/software_safe_src/agent_context_lite.jsx`
  （只接收 display inputs/callbacks 的组件）；二者已实现。输入只包括
  当前 selected Agent、`snapshot.model.agents[selectedAgentId]` 的显式 identity/activity、
  显式绑定同一 Agent 的 gameplay projection、connection/freshness 和既有
  semantic feedback/explicit receipt。反馈只能输出 non-causal status；它输出可渲染的
  sections 与 source/freshness/permission 状态，不发送动作、不写 core state、不读取 raw
  debug object 来补字段。Player-global `core.buildGameplaySummary(locale())` 保留在 Player HUD，
  不得注入 Agent Context；`InteractionPanel` 只负责组合，不继续 inline expansion。
- **Existing semantic surfaces**：`crates/oasis7_viewer/software_safe_src/agent_activity_surface.jsx`
  仍只表达 activity，`crates/oasis7_viewer/software_safe_src/agent_intent_surface.jsx` 仍只
  表达权威 Intent；它们可被组合但不能合并语义。世界舞台
  `crates/oasis7_viewer/software_safe_src/pixel_world_host.jsx` 的 `PixelWorldCommercialHud`
  和现有 `Action Receipt` 保持回执所有权，Context Lite 不创建副本。
- **Reading order**：Command/chat → Agent Context Lite → gameplay details → collapsed
  Diagnostics/raw state。Context 内部为 Identity → State/freshness → Objective/Next Move /
  blocker/Leverage → explicitly matched Intent；Next Move 仍只有一个主 CTA。
- **Non-Agent selection**：Location、Facility、Territory、Organization、Depot、Module 选择时显示选中实体 identity
  与 honest unavailable/待同步状态，不保留或借用上一 Agent 的 State、Intent、capability、
  owner、resource 或 relation。只有未来 projection contract 齐备后才可增加对应 section。
- **Causal discipline**：Context 只引用当前 Player/Cinematic 的唯一 Receipt anchor。Feed、
  recent events、chat echo、cursor、coordinates 和 wall-clock 不得产生 Intent、progress、
  success、ETA、relationship 或 rationale。

P1-A 的视觉验收只针对 selected Agent、缺失/陈旧/不可用态和非 Agent honest-unavailable 态；
必须覆盖 `1440x1000`、`1024x768`、`768x1024`、`390x844`、键盘/IME/CJK/长文本、Focus 返回
路径和单一正式 Receipt，并覆盖 current、last-known/stale、reconnecting、unknown、conflict、
replay、gap、reorg、unavailable 与 control/permission lost。Context Lite 源码与聚焦自动化已经
存在。早期外部 Chrome 样本只覆盖 GPU-unavailable fallback（`1440x1000`、`390x844`），
不能据此给 `ready=true` WebGL2/Cinematic、probe 后异步失败或 tablet `641–1240` 放行。
后续 #3624/#3638/#3668 的证据按各自候选、场景与表面范围保留；旧 fallback 样本不再表示
全部后续工作未验收。本节不单独构成完整 headed 验收或发行放行结论。

P1-A 的 canonical acceptance crosswalk 为：`P1A-CTX-01 → ENT-01/CTX-01/EMP-01`、
`P1A-CTX-02 → STA-01/CTX-01/FED-01/FED-02`、`P1A-CTX-03 → INT-01/REC-01/REC-02`、
`P1A-CTX-04 → CAP-01/CON-01`、`P1A-CTX-05 → IA-01/HUD-01/TXT-01/FOC-01/FOC-02`。
这些是分项实现与 QA 的证据映射；发行判断仍需适用的当前候选证据，不恢复已退休的历史回执流程。

<a id="p1-b-world-semantic-presentation"></a>
#### P1-B World semantic presentation（当前切片源码与 headed 验收已完成）

P1-B 将既有权威 world projection 组织成稳定的 stage visual language。可呈现的内容包括
Agent、Location、Facility、Territory、Organization、Depot、Module 的 identity/state/activity，
以及已发布的 route/assignment、power/resource、facility/module cues 和 relation kind/status；
没有 projection 时保持 unknown/unavailable，不由 Viewer 补造。

- **Attention order**：普通 Agent < selected Agent < active Intent < blocker < receipt target。
  Major event 只在 P1-C authority gate 通过后作为后置扩展；persistent selection 与 transient
  attention 必须有不同的视觉/语义状态；
  hit target、keyboard focus、selected state 和 readable identity 在高注意力状态下仍保持。
- **Authority boundary**：relation、Trust、ownership、resource、capability 和事件因果只能
  来自权威 projection；距离、同屏、proximity、文本、坐标或 renderer activity 不能推断
  这些语义。关系线只有在 projection 提供 relation kind/status 时才可绘制。
- **Renderer separation**：Renderer Unavailable、probe 后异步失败、fallback、retry、
  safe-area 和 recovery 属于跨切片安全验收（`REN-01`），不是 P1-B 的语义来源。P1-B 不新增或
  修改 upstream runtime/world/protocol/WASM ABI 字段；Viewer host/bridge 只可从既有 authoritative
snapshot 派生 additive、只读、fail-closed 的 presentation DTO，不得新增事实、权限、生命周期、
控制或因果语义。`active_intent_target` 只能来自 `snapshot.player_gameplay.primary_intent`。
  即使 Intent/Agent position 存在，只要 authoritative world bounds 缺失，也不得用 Agent ID 或
  fallback 坐标生成 stage cue。
  headed evidence 已覆盖 `1440x1000`、`1024x768`、`768x1024`、`390x844`、键盘/CJK/长文本，
  并以语义层级、焦点与无横向溢出为判据，而非把 canvas readiness 当作语义证明。

#### P1-C Major World Events（当前切片已实现 crisis-only 最小合同）

runtime 已用独立 additive projection 冻结 crisis-only authority：三种 canonical Crisis lifecycle、
severity `1..=5`、journal identity、显式 freshness/permission、非 Receipt lineage 与 gap/reorg
清理规则。World Feed wire 保持向后兼容，Viewer 对缺失、未知、冲突或未授权字段 fail closed。
当前 crisis 没有权威空间 anchor，因此只显示 ambient feed/status，不生成 marker/highlight，也不从
event text、距离、同屏、时间、cursor、resolver 或 renderer activity 推断空间与因果。War、
Governance 和其他类别仍明确排除；生产入口只读取独立的 runtime/operator audience policy，
默认 Unknown，不从登录、选择、控制或 Director diagnostics 推导 Public。

### World-native interaction composition (target handoff)

The visual reference contributes a stable frame, not a permanent Player layout. Keep stable slots for
the stage, Objective, selected-agent context, one Next Move, Receipt, and edge navigation; let
Inspector, Command, Feed, and Diagnostics appear on demand and return focus to their invoker. A
Player left/center/right column or an always-on bottom bar is explicitly rejected.

- **World explains semantics**: stage marks should make published identity, state, activity, route,
  relationship kind/status, and major events legible at the entity. UI copy may explain or act on the
  mark, but may not turn the stage into background decoration or infer a relation from distance,
  proximity, co-presence, or event text.
- **Entity-first context (post-P1-A)**: P1-A is selected-Agent-only. A later P1 slice may let
  selecting a Location, Facility, Territory, Organization, Depot, or Module open a consistent
  Inspector/Console composition, but it cannot override or widen the Agent-only P1-A boundary.
  Market, War, Governance, Production, Contracts, and Relations are contextual capabilities,
  filtered by published data and player permission, not peer navigation routes. A missing projection
  is an honest unavailable state.
- **Indirect-control rhythm**: the primary action is a high-level guidance/template (`Ask`, `Suggest`,
  `Prioritize`, `Negotiate`, `Investigate`, `Propose`, `Warn`, or `Delegate`). Render the sequence
  `guidance → Intent → accepted/rejected/blocked → Activity → world action → Receipt`; accepted is
  never executing, executing is never completed, and only a bound receipt can announce world change.
- **Persistent causal anchor**: keep one compact Receipt anchor visible for the active Player or
  Cinematic presentation until a newer authoritative receipt replaces it. Transient toasts may call
  attention but cannot replace or create a receipt. Keep World Feed as a collapsed ambient chip with
  loading/empty/replay/gap/unavailable states, never as causal feedback.
- **Player language**: use Program, Protocol, Module, and Contract in ordinary copy. Keep WASM, ABI,
  hashes, deployment transactions, runtime IDs, provider details, and auth material behind explicit
  Diagnostics/Director disclosure; raw fields do not create an apparent capability.

Visual states must carry source and freshness cues without exposing raw enums: current, Last known,
stale, reconnecting, unknown, conflict, unavailable, and control lost need distinct treatment. Missing
or unauthorized data is hidden/redacted or labeled unavailable; it is never replaced with a guessed
resource, owner, trust, relationship, liveness, or action result. These are target design rules, not
evidence that the current implementation already satisfies them.

#### Headed visual and interaction matrix

- `1440x1000`: GPU-ready Player and Cinematic; one Receipt; default hierarchy and focus return.
- `1440x1000`: Renderer Unavailable, visible recovery, and post-probe asynchronous failure.
- `1024x768` and `768x1024`: tablet/narrow-desktop HUD, feed, drawer, receipt, and safe areas.
- `390x844`: Player, Targets, Command, Cinematic, long entity names, long receipt copy, fallback.
- `390x844`: empty world and missing/stale/permission-lost entity data retain a usable stage,
  explicit recovery copy, and non-overlapping Receipt/Feed/fallback slots.
- Entity-selected desktop/mobile states (post-P1-A): Agent is covered by P1-A; Location, Facility,
  Territory, Organization, Depot, and Module require later slices and their own authority. Stage
  semantics and relation lines remain readable in sparse worlds.
- Program/Protocol states: ordinary copy contains no raw WASM/ABI/hash/transaction/runtime fields
  until the user explicitly opens Diagnostics.
- Every viewport: English/Chinese/CJK, long labels, no horizontal overflow, Tab/Shift+Tab,
  Escape priority, IME composition, visible focus, and semantic selected state.
- Stateful regressions: reconnect continuation, gap/reorg recovery, stale/offline truth, duplicate
  receipt, raw enum/ID leakage, and Advanced disclosure containment.

These rows are target evidence requirements. Historical GPU-ready or GPU-unavailable screenshots,
source tests, and CSS arithmetic do not prove exact-head headed readiness.

## 4. 约束与边界
- 本设计只重排 Viewer 的视觉/交互，不改网络协议、仿真核心逻辑和 `third_party`。
- Search/selection 只导航、居中和打开上下文；执行只能从已授权 Command/Console 路径发生。
- queued/accepted 不等于完成；无适用 receipt 时明确显示结果尚未确认，`No action receipt yet` 不能解释成世界未生效或确定失败。
- 所有实现必须保留键盘焦点、关闭/`Escape`、CJK/长文案和无横向溢出的可读性契约。

<a id="5-设计演进计划"></a>
## 5. 设计演进与未决边界
按以下阶段演进；每一阶段都必须回到配对 PRD 的 source/freshness/permission/receipt 合同，
不能把设计稿或静态截图当作实现完成：

1. **P0 Shell Lite**：冻结稳定 slot、edge navigation、Objective/selected-agent context、
   单一 Next Move、compact persistent Receipt 和 collapsed Feed；在不增加协议字段的前提下
   收敛现有 shell 的默认可见性与响应式布局。
2. **P1 Context + world semantics**：由 `viewer_engineer`/runtime 组合统一 Inspector/Console，
   让已发布的实体状态、Intent/Activity、路线、关系和重大事件可在 World Stage 或 contextual
   surface 中解释，并由 `qa_engineer` 用 headed desktop/mobile、键盘/CJK/空态验证。
3. **Deferred / contract-gated**：全局资源框、完整 capability hotbar、未经来源/权限/时效
   合同的经济/关系/健康字段，以及新的控制 verbs 延后；需 producer/gameplay/runtime/agent
   owner 先冻结语义与权限。GPU-enabled WebGL2 `ready` 与 GPU-disabled `Renderer Unavailable`
   fallback 的已有证据不代表任一阶段的发行结论。

## 6. 终端交互与实施边界
- Fresh load/reload/new tab/session 一律进入 Player。Director 只能由 Player 的
  capability-gated Diagnostics/operator action 显式打开，且仅改变可见性/密度、
  不持久化、不改变 command/auth/ownership/runtime 或 receipt 因果。
- Director entry 无效、过期、撤销或未授权时 fail closed 回 Player，清理 Director
  surfaces，保留 world/selection，并给出恢复文案。
- `World / Targets / Command` 是同一概念路径；Search 留在 Targets，Quote 留在
  contextual Command；选择只导航/高亮，不执行。
- Escape 先关闭局部 surface/drawer，再退出 Focus/presentation；IME composition
  期间由 IME 消费 Escape，关闭后焦点回到 invoker。
- 实施顺序为 anchors/tests → shell layout → console/receipt → focus/a11y →
  World Feed v1 → headed QA。已有源码/协议实现和历史分项证据不作为未做事项重跑；新修改按
  实际命中的表面、renderer 与时序补验证。GPU-unavailable fallback 证据不覆盖 GPU 正常路径，
  后续 GPU/headed 结果也只证明自己的范围。issuer-backed Director allowed path 和仓库级
  runtime/QA release verdict 仍需各自适用证据。

World Feed 现作为 `world_feed/v1` additive ambient projection：identity/dedup 为
`(world_id,reorg_epoch,event_seq)`，source order ascending；nullable receipt link
只能来自显式 runtime causal identity，当前 runtime 明确保持 `receipt_ref=null`。
loading、empty、replay、gap/reorg 和
unavailable 不可合并，当前 Recent Events/Feedback 名称保持不变。Fullscreen Player
默认将其作为右上紧凑折叠 edge overlay/ambient chip，按需展开，不形成常驻列。

### 已知 feed/readout 缺陷的修复状态（#3315）

历史实施、测试与 headed 观察见 [历史实施与验收记录](https://github.com/nil-studio/oasis7/issues/3315#issuecomment-6162410991)。该窗口只复核 GPU-unavailable fallback 的 `1440x1000` / `390x844`；不覆盖 `ready=true` WebGL2/Cinematic、probe 后异步 GPU failure、tablet `641–1240`，不构成发行放行。#3248 的浏览器结果仍是自己的历史窗口。

持续验收分别核对 initial-page cursor continuation、gap/reorg 后清空旧 events 再 reload，以及多资源逐项格式化，不能将 reconnect 连续性外推为已覆盖。测试定位为 `world_feed_transport.test.js`、`world_feed_state.test.js` 和 `render_selected_resource_readout.rs`；当前合同和后续验证要求继续由本文件持有。

<a id="branch-preview-consistency"></a>
## 7. 分支指引与回退预览的一致性

本节承接首局产品合同的 [REQ-FIRST-BRANCH-001][r1] / [AC-FIRST-BRANCH-001](../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#ac-first-branch-001) 和 [REQ-FIRST-BRANCH-002][r6] / [AC-FIRST-BRANCH-002](../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#ac-first-branch-002)。它限定既有 gameplay projection 与吸引力样例的解释，不新增真实世界回退动作、协议字段、结算或持久化语义。

<a id="branch-stage-projection"></a>
### 7.1 分支投影职责

- `crates/oasis7_runtime_host/src/viewer/runtime_live/gameplay_snapshot.rs` 发布当前主目标、阶段和主指引；`runtime_live/branch_commitment.rs` 依据同次投影的 `available_actions` 选择分支，只推荐已发布且未禁用的动作。
- `IndustryStage::Governance` 是现有内部阶段，不单独证明治理、投票、领土、安全或冲突玩法开放。其 `regional_specialist` 路径的 route label、immediate gain、future beats、risk 和 return hook 继续解释本地生产与专业化用途。
- 模块、工厂核心和合金仍是合法工业候选；其对应需求、产出和下一用途沿现有 `first_delivery_preview` 发布。修正文案不改变配方、材料、动作过滤、完成边界或区域需求的地理含义。
- Viewer 消费发布的承诺并保留不可用状态，不从内部 enum、历史说明或客户端推断额外能力。更换目标或刷新后以当前快照重读；旧推荐不能作为执行授权。

验证时，`branch_commitment.rs` 内的 `regional_specialist_recommendations_keep_enabled_industrial_routes` 单元样例同时启用模块、工厂核心与合金，逐条核对承诺，再禁用模块候选检查过滤；下表的真实 Runtime 场景补充主指引与合金路线投影。两者组合，避免仅凭一条已启用路线推断所有分支文案均已覆盖。

<a id="subject-capability-recovery-query"></a>
### 7.1.1 主体能力与恢复查询（查询与适配已实现，双入口真实运行验收待完成）

本节承接 [REQ-FIRST-INDUSTRIAL-006][r4] 的真实阻塞/恢复，以及 [REQ-FIRST-INDUSTRIAL-007][r5] 的双入口同义；Trace refs: O7-REQ-d0041aa9-1dfb-46a0-95e0-67417b39bfa3；O7-REQ-df0617cf-2ab6-40ca-934b-f050d6a66812。首产物与稳定能力仍遵守[首局产品完成边界](../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#first-session-concrete-sample)，恢复比较复用[成熟世界专业合同](../../game/gameplay/gameplay-mature-world-progression-contract.prd.md#291-disruption-recovery-comparison)，不增加玩法规则。

**方向：** 入口先解析有效主体与可见性范围 → 现有 Runtime/world-query 读取 canonical 事实并评估当前能力/恢复 → projection 保留证据和未知 → Viewer presenter 组织文案、布局与推荐。Runtime/gameplay owner 拥有谓词与可行性，Viewer owner 不从展示 DTO 或自然语言重建政策。该接缝是窄只读 query，不新增巨型 GameService、endpoint 或持久化“个人阶段/恢复真值”。

| 查询输入/输出 | 合同 | 不得混同 |
| --- | --- | --- |
| resolved subject | 明确 personal owner 或 spectator，并携带已解析的 world/可见性 scope 与当前身份；personal 必须有合法 owner，缺失则报告主体不可用，不用两个可独立组合的 bool/optional 值默认切换模式 | spectator 只读取允许的世界上下文，不替任意玩家认领能力；选择对象不产生控制权 |
| 个人能力事实 | 在同一有效快照读取 owner-bound 首产物历史、当前产线/配方身份及 canonical stable-line 谓词、授权动作与必要证据；未知明确保留 | `production_only` 首笔匹配结算不等于稳定能力、建成 Assembler、交付或需求满足；暂停/换线/换配方后历史成果不自动证明当前能力 |
| 世界上下文 | 单独返回现有全局 IndustryStage 及其公开事实，保持全局 reducer 语义不变 | 另一玩家的稳定工厂或全局累计成果不能变成当前玩家的阶段完成、个人稳定或执行许可 |
| goal-scoped recovery | 当前 subject、goal、资源/权限及一致快照进入既有可行性规则；每个适用候选返回下表状态、原因码、真实 action 引用（存在时）、证据/快照身份与复查条件（存在时） | 不从 goal_kind、英文关键词、余额、全局计数或 UI fallback 补造事实；查询不扣资源、不预留、不执行修复 |

| recovery 状态 | 最小含义与呈现 | 执行/复查边界 |
| --- | --- | --- |
| `available` | 当前证据支持现有真实动作；带可定位的 action/参数约束与事实依据，成本/风险只展示实际规则或报价提供的内容 | 提交时仍重验当前权限、资源、版本和规则；不是未来成功保证 |
| `blocked` | 已确认当前约束阻止该候选；给出原因码与可见范围内的缺口，保留已得、已损失及待决价值的既有权威含义 | 仅在规则确知时给出解除/复查条件，不捏造代价或自动补足 |
| `unknown` | 缺主体、证据、freshness 或尚无该恢复能力的已实现领域判断；明确未知/未支持原因，不表示可执行 | 保留当前合法的观察、重新进入或安全停止等入口；复查条件不可知时明确缺失，不无限等待或默认 true/false |

每个判断绑定 subject、goal、world/scope 和快照/相关版本。重连、主体切换、撤权、配方/产线变化或证据过期后按当前条件重查；旧推荐不得恢复权限，仍可按当前读取资格保留历史成果。既有 failure disposition 的真实损失/恢复边界优先保全，不能被乐观 fallback 覆盖。`request_snapshot` 是观察刷新，不因此获得 `repair_now` 语义；没有已开放的 repair/rebuild/pivot 动作就不发布可提交选项。

goal、action discovery、branch、lane 与 fallback 消费同一查询事实。Presenter 只把原因码映射为文案/建议；固定 canonical 状态时更换措辞、拼写或语言不得改变能力、赞助依赖及恢复可行性。建议可以按上下文排序，但不改状态、不添 action，不把世界成熟度当个人成果。

兼容迁移先引入内部 query，再迁移上述消费者，沿用现有 wire DTO adapter 与 UI 结构。旧 snapshot 缺 canonical settlement/line/recovery 证据保持未知，不从余额/计数重建首产物，不把缺省 optional 强转 true 或一概 false；必要时用既有缺省/原因展示表达未知，不能以兼容为名发布可执行承诺。保留 owner-bound 首产物投影及 canonical stable predicate，不加第二事实库，不更改全局阶段。API 与 Viewer 应适配同一事实合同，但共享 DTO 不证明真实路由已接线或端到端 parity。

实现边界：`WorldState::gameplay_capability_query` 统一 owner-bound 首产物、当前稳定线与派生进度；`World::gameplay_capability_query` 仅对已有当前配方复用只读 `builtin_recipe_quote`，以 `current_recipe_run` 表达实际配方候选，不将它改名为 repair。未开放的 repair/rebuild/pivot 保留 `unknown`。既有已鉴权 Service projection 在 `world_rule_status.gameplay_capability` 发布结果，`GameClient::industry` 沿既有签名 `/v1/world/view-json` 读取；Viewer 的 `player_gameplay.gameplay_capability` 适配同一查询。

个人事实归属与执行资格分开：Service 仅在当前 caller key 匹配 owner 时评估 native 配方候选，委托读取不继承 owner 执行权；缺对应权限判断保留 unknown。查询的 subject/goal/source tick 与外层签名读取的 world/scope/read version 一起定位依据，旧 snapshot 缺字段不重建建议。现有签名与 formal projection 验证语义不变，条件报价也不是新的 canonical 授权或完整执行证明，提交仍重验。

当前查询尚无赞助依赖判定，呈现为 `unverified`，不恢复旧 snapshot 的 sponsorship 标志。普通 step/play、快照观察和经济提示只描述推进、回读与操作指引；当前恢复路径使用 query 的状态/原因，不将旧 narrative 或 fallback label 当作可行性。已确认的生产 failure disposition 仍独立保留原损失与合法动作边界。公开实体缺失仅依据公开 model 计数；个人归属说明来自 query 的 resolved subject，不从选中目标或个人可见性过滤推断世界为空。合法认领入口与已绑定同步规则保持独立。

验证覆盖：query、当前资源/权限、旧字段缺失、持久化 roundtrip、真实签名 Client→Service projection→World 查询和 Viewer consumer 有自动回归；固定字节兼容样本保留旧版并新增当前格式。独立真实界面/玩法验收不由这些局部证据代签，按本节下述场景执行。

验证计划：在 query 及真实消费者覆盖 A 一次产出/B 稳定世界、A 真正稳定、缺 owner/spectator、换配方/产线、暂停后历史首产物与当前能力分离；同 goal 改资源/权限产生对应 available/blocked，缺证据保持 unknown；同 canonical 状态只改文案/语言时 flags 不变；snapshot-only 不成为 repair、failure disposition 不被覆盖；旧 snapshot 与重连撤权保持边界。随后沿实际 API/Viewer 路由对账 subject、原因、action、证据与复查语义，按既有 S6 检查可见恢复入口；局部 query/DTO 测试不代签双入口运行、真实恢复效果或真人体验。

<a id="fixture-rollback-window"></a>
### 7.2 吸引力样例的回退窗口

`crates/oasis7_viewer/software_safe_src/gameplay_attraction_scenario.js` 的 `TASK-GAME-076` 样例自有 route phase 决定 `rollback_quote`。报价生成与证据 gate 共用同一窗口判断；仅检查非空文案不能证明可回退。规则只作用于该样例版本的 `accelerate` / `stabilize` 路线，不把样例阶段解释为真实 Runtime 的世界状态。

| 样例时点 | 回退含义 | 必须保留的后果与下一步 |
| --- | --- | --- |
| incident recovery 尚未开始 | 窗口内可回退；截止条件、代价、保留和失去价值均可读 | 已兑现的结果与既有约束仍可追踪 |
| incident recovery 开始的边界 | 窗口立即关闭，不等待后续订单或交付 | 明确截止原因；保留当前合法恢复选择 |
| repair / replan 及之后的完成态 | 原回退继续不可用，恢复完成不重开旧窗口 | 保留恢复收益、已形成能力、义务和回访动作 |
| route phase 缺失、未知或与样例状态冲突 | 不承诺可回退，相关样例不能获得窗口一致性通过 | 给出资料缺失或冲突原因，不能用旧 quote 补齐 |

修复不清空已提交结果，不改变 `production_only` 的首产物边界，也不把后续交付变成隐藏前置。样例可同时具有“已完成恢复”和“仍有后续用途”，但不能因此恢复已截止的回退能力。真实入口若将来发布回退动作，仍由其专业合同独立判断当前窗口和实际执行结果。

<a id="starter-plan-interaction"></a>
## 8. 当前首局方案与成果的交互

本节落实[首局具体样本](../../product/world-rules-core-gameplay/first-session-and-continuation.design.md#des-first-concrete-sample)，复用现有 Next Move、Gameplay Details 和唯一 Action Receipt。它不是新控制台、通用实体 Inspector 或新的导航路线；当前 Agent-only context 边界不变，工厂方案只在已有 gameplay 操作上下文表达。

### 8.1 从 Next Move 完成这一次决定

默认阅读顺序是：**当前对象与目标 → 需要玩家决定什么及实际分工 → 本次方案与主要成本/阻塞 → 明确下一动作 → 可展开依据与诊断**。对象、方案、提交范围及返回路径在进入详情后仍可辨认；原始 JSON、内部 ID 和次要诊断默认收起。影响损失、权限或不可逆承诺的信息不能折叠到玩家无法发现的位置。

按[首局学习目标][r11]在同一上下文表达玩家选择目标、约束和主要承诺，Agent 代办当前已有授权与能力覆盖的步骤；尚由玩家直接提交的操作明确区分，不能因采用一段高层文案而声称已支持委托。涉及新增承诺、超出现有授权或实质改道的方案变化重新交回玩家决定。普通账号的建厂前置承接[首局内容 C02](first-session-content-delivery.design.md#content-units)，已有工厂可以复用，未提供取得入口的条件保留真实阻塞。

查看对象只导航，请求预览只读取，提交才进入执行链；动作名称与 pending 反馈必须表达这一区别。固定方案的 factory/recipe/batches 与实际提交同源；可编辑但未接入提交的查询明确标为独立查询，不能让玩家以为编辑了 Next Move。保留现行 direct 动作白名单的合法行为，不把非 direct 入口仅靠文案变成提交；同一动作不保留两份竞争的 submit 控件，也不用 CSS 视觉移位造成与 DOM/键盘不同的顺序。完整成本从 [M4 同方案报价](../m4/industrial-resource-flow-contract.design.md#starter-quote-submit-binding)读取；缺失字段保留未确认，不由前端常量或另一账本补齐。

### 8.2 状态、合法操作与焦点

下表是现有状态的交互映射，不要求新的 runtime enum。查询 attempt、方案适用性和原提交结果分开；具体身份与失效规则遵循 M4/Runtime，而非用一个 loading 布尔值覆盖全部。

| 触发状态 | 保留的信息与合法操作 | 返回、焦点与禁止行为 |
| --- | --- | --- |
| 打开详情 / 返回世界 | 保留当前目标、对象和本次规范方案；查看/查询/提交入口明确 | 返回原 invoker；关闭不提交、不取消、不重置世界 |
| 查询中 | 保留方案和查询归属，明确尚无可用报价；允许退出或受支持的重新选择 | 不把 pending 当成零成本或可执行；异步响应不夺焦点 |
| 参数或对象改变 | 旧报价失去提交资格，保留可解释的变化原因；新查询绑定新方案 | 旧响应不得覆盖新对象；无需因更新世界快照清空全部上下文 |
| 报价失效 / snapshot 更新 | 禁用旧方案提交；保留原查询关联并待复核，或显式废弃该 attempt 并提供重查 | 不无声转 idle 丢弃在途结果，不用旧 allowed 恢复提交按钮 |
| 提交中 / 结果未知 | 保留原请求身份与已知范围，提供真实的核对/安全重试能力或限制说明 | 不显示确定失败/未生效，不以新身份重提；退出不取消旧请求 |
| 权限失效 | 当前权限决定脱敏；保留允许读取的已知结果和恢复说明，执行按当前授权重验 | 不借保留草稿/请求泄露数据，不继承旧授权 |
| 部分或完整成果到达 | 实际所得、已确认范围与尚待决范围分别可读；引用唯一 Receipt，再展示真实后继条件 | 无关旧结果不替换当前方案；不强制弹窗领奖、不夺焦点、不把部分成功合成全目标完成 |
| 离场 / 重新进入 | 恢复成果摘要、当前目标、待决请求与有效委托；核对当前条件后提供第一动作 | 不重复播报旧成功、不产生离线收益；焦点回可用主入口而不是已失效按钮 |

正常更新使用非打断式状态播报；仍可从同一 Receipt 入口主动回看详情。不要为了只保留一个主 CTA 而隐藏合法返回、暂停未来委托或核对原请求的入口；这些是上下文恢复，不是第二条主线。

### 8.3 成果与后继目标的阅读边界

先显示已被领域结果证明的实际投入/所得，再在原意图—action/job—settlement 精确关联成立时解释本次玩家贡献，最后说明当前真实用途与剩余条件。只有同 owner、最近结果或同名材料时可显示归属成果，但不称为当前决定的功劳；预览不是实际结果，Agent 解释不是归因证据。

成果摘要引用同一 Action Receipt，不建立第二份回执或重复浮层。Assembler 候选可被查看、比较并显示已满足条件与缺口，即使当前不能建设；只有实际可执行动作使用提交型 CTA。候选未知时诚实解释，不把不可用候选包装成正式可行推荐。首产物、持续能力、建成 Assembler 和交付保持独立，首产物后可自然离场。

后继信息支持玩家依据结果选择下一目标、恢复、改道或停止；操作提示帮助找到当前入口，不能据点击、事件计数或推荐路径完成推导玩家已独立掌握。独立游玩与界面操作进度、首产物和持续能力按[上游完成边界][r11]分别核验，不增设强制答题或继续建设的门槛。

### 8.4 该操作链的入口验收

针对同一候选，在现有 quote state/response、gameplay action 提交、Gameplay Details 与 Receipt 路径验证正常提交、对象/参数改变、报价在途失效、迟到旧响应、权限失效和未知结果恢复；不能只测 reducer 或静态按钮存在。图形验证按既有矩阵覆盖桌面和窄屏，特别检查中文 IME composition、Tab/Shift+Tab、Escape/返回焦点、长文本和文字放大后的主要成本/动作/关闭入口可达；成果播报不夺焦点。具体验证版本、运行命令与证据留在 Task/PR；本节不声明实际 GUI 或真人体验已通过。

<a id="viewer-flywheel-folding-and-dilemma-projection"></a>
### 8.5 三档批次预览、首局认知折叠、两难收件箱与空间信标投影（代码已合入，待 L4/L5 体验验收）

Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1; O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63；接收 gameplay [`§7.9`](../../game/gameplay/gameplay-top-level-design.design.md#playability-flywheel-target-design)、[`DES-ADOPT-007/008`](../../game/gameplay/gameplay-decision-delegation-return.design.md#des-adopt-007) 与系统设计 [`M4 §6.8–6.11`](../m4/industrial-resource-flow-contract.design.md#m4-colocated-direct-handoff-and-power-loop)、[`Runtime DES-WR-IA-013/014`](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-013)。

1. **三档批量流动性选择器与耐久台阶同源展示**：
   - `Gameplay Details / Quote` 面板直接绑定 `builtin_recipe_quote` 返回的 `Small / Balanced / FullLoad` 三档规范参数，同屏并列每档的 `effective_duration_ticks`、总耗电（含轻度劣化 `durability_power_surcharge` 明细）、执行后剩余 `Electricity` 及对下一目标（如共址 `DirectColocated` 过账建 `Assembler`）的可负担影响；切换档位即切换实际提交的规范 `batches` 参数，严禁前端自行推导工期或单价。
2. **首局渐进认知折叠与四态流水线摘要（Viewer 与 pure API `player_summary` 共用映射）**：
   - 首局阶段 HUD 主读数区仅默认展开当前站点/主体物理 `材料（矿石/铁锭/建材/副产物余量）` 与 `owner Electricity`；`restricted slot-1 claim`、`liquid OC`、`CapabilityGrantV2` 累计执行预算与 `Data` 收纳于次级可展开抽屉，但在当前选中动作实际消耗该项（如部署 `micro_depot` 消耗 `Data`）或触发低余额/撤权/到期告警时，按权威 `attention_elevation` 标志自动提升至主阻塞区。
   - M4 七类内部生命周期桶在首读列表统一映射为四类确定性状态徽标：`排队待开工（Queued）`、`生产/运输执行中（Executing）`、`已产出待调拨或挂载（OutputReady）`、`受阻需决策（BlockedNeedsDecision，含 OutputContainerFull 与 DurabilityExhausted）`；点击展开即呈现原 bucket 枚举、lineage 与领域 receipt ID。
3. **回访 `Dilemma Inbox` 首屏焦点与有界舞台标记预算**：
   - 重连或打开会话存在非空 `dilemma_inbox`（`DES-WR-IA-014`）时，在 `Next Move` 上下文区优先呈现至多 `2` 张 `DilemmaCardV1`（不弹模态阻断层、不夺取正在进行的中文 IME 输入焦点）；当卡片原因为 `PriorOutcomeUnknown` 时，主 CTA 唯一绑定“核对原请求结果”，禁用会创建新请求身份的重复排产入口。
   - 空间危机预警区域（`CrisisInstanceV2` 的 `[forecast_tick, active_from_tick)` 倒计时高亮环）与站点 `EscrowBeaconSlot` 信标图标纳入 `pixel_world_render_input.js` 白名单，严格服从 §11 `RenderInputV1` 单向 `<= 256 KiB`、`<= 500` 标记与 `<= 100` 文字标签上限：裁剪优先级固定为 `当前选择/主目标/Dilemma阻塞 > 生效中与预警期空间危机 > 共址或邻近可读站点挂单信标 > 普通环境装饰`。

<a id="viewer-lossy-command-echo-and-outcome-dispatch"></a>
### 8.6 有损指挥出征复诵、三元组战报拆封与结果态定格地貌印记投影合同（代码已实现，待 S6 与 L4/L5 体验验收）

Trace refs: O7-REQ-a82f1ee8-9d70-442c-9972-5f49f6665293; O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616; O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63；接收 gameplay [`§7.10`](../../game/gameplay/gameplay-top-level-design.design.md#lossy-channel-entertainment-flywheel)、[`DES-ADOPT-009/010`](../../game/gameplay/gameplay-decision-delegation-return.design.md#des-adopt-009) 与系统设计 [`M4 §6.12`](../m4/industrial-resource-flow-contract.design.md#m4-deterministic-subsurface-discovery-and-beacon-echo)、[`Runtime DES-WR-IA-015/016`](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-015)。

1. **Command 与方针面板的出征前三行意图复诵（`PreFlightIntentEchoV1`）**：
   - 在高影响 Prompt/目标调整或 `StandingPolicyV1` 提交确认前，内联展示只读三行复诵摘要（折算后的首要目标、硬护栏代价上限、遇险倾向档位 `保守保底 / 平衡推进 / 激进冲刺`）；点击倾向胶囊仅刷新本地待提交参数与预览复诵，显著标识“待确认提交”草稿态，不影响进行中的中文 IME 输入，亦不冒充 `accepted/applied`。
2. **三元组结果电报、捷报拆封优先与待开奖悬念栏**：
   - `Action Receipt` 与 `StandingPolicyDilemmaSurface` 直接消费同源 `OutcomeDispatchV1` 与 `HarvestUnpackHeaderV1`：常规回访（无 `PriorOutcomeUnknown` 与失权阻断）先高亮呈现离线落袋净产出、反事实方针功劳徽标、深层地质开奖发现及 `AsyncReliefEchoV1` 信标救援致谢，再展开至多 `2` 张 `DilemmaCardV1`；若存在 `PriorOutcomeUnknown`，严格置顶唯一原请求核对 CTA。
   - 在 `Targets` 锁定栏与结果电报落款处展示 `AgentServiceRecordView` 客观战功勋章与当前受权 owner 呼号；在 `Next Move` 静默等待/委托激活态底部展示至多 `1` 条 `NextDispatchCliffhangerView`（`70%–95%` 待开奖里程碑预告）；同时将前台 `Player Leverage` 等卡片残留的裸内部动作标识符（如 `Queue build_factory_smelter_mk1`）统一收敛为本地化可读行动摘要。
3. **零连续动画依赖的结果态定格地貌印记（`SettledLandmarkStamp`）**：
   - 适配上行仅回传离散结果快照的信道特征，Canvas2D 与 Bevy 像素舞台不引入逐帧插值生产动画或高耗时粒子常驻循环，而是在 `RenderInputV1` 既有设施/站点标记上复用紧凑位标志投影已结算定格状态印记（冶炼/发电已激活暖色炉口态、已结算 `BackfillSlagSubgrade` 金属路基贴图态、`durability_ppm < 200_000` 临界磨损警示徽标、已揭晓富矿站点印记）。每种定格印记必须同时具备**可区分几何轮廓/角标符号与选中详情可读文本状态**（绝不仅靠红橙/灰绿颜色或闪烁区分，在 `prefers-reduced-motion` 与 `Renderer Unavailable` 文本降级模式下保持等价语义可读），按当前 `caller_audience` 过滤站点可见性，并在本节 `500/100` 快照 profile 与 [`WorldView` `1000/200` 独立显示 profile](external-agent-world-view.design.md#view-adapter) 保持位标志语义同源，严格封顶在各自字节/标记上限与相同显示 revision 零重算预算之内。

<a id="viewer-phase3-fleet-relay-beacon-and-budget"></a>
### 8.7 舰队槽位职能角标、折叠困境条、结构化信标履约与 Phase 3 渲染载荷预算合同（代码已实现，待 S6 与 L4B/L5 体验验收）

Trace refs: O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616; O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63; O7-REQ-7e64b369-3c32-4671-a1af-205bc5a75251；承接 [REQ-AGENT-STAGE-001][r24]、[REQ-WR-IA-002][r12] 与 [REQ-ENTRY-PERFORMANCE-001][r2]，接收 gameplay [`§7.11`](../../game/gameplay/gameplay-top-level-design.design.md#midgame-material-fleet-and-peacetime-storm-flywheel) 及系统设计 [`M4 §6.13`](../m4/industrial-resource-flow-contract.design.md#m4-midgame-material-triangle-wear-and-storm-upside)、[`Runtime DES-WR-IA-017`](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-017)、[`Runtime §13.7`](../../world-runtime/runtime/mature-world-regional-contribution.design.md#peacetime-beacon-tools-and-sector-milestones)。

1. **硬件槽位权威机体剪影、折叠舰队困境条与接力归因呈现**：
   - `pixel_world_tactical_units.js` 优先消费权威投影 `derived_fleet_role`（`scout / hauler / operator / command`，仅在字段缺省时回退旧名称启发），并在选中态与单位芯片旁以“几何图标 + 文本余量（如 `3/4`）”双通道呈现已挂载 `LogisticsDrone` / `SensorPack` 剩余寿命（满足无障碍非纯色区分与 `Renderer Unavailable` 文本对等）。
   - `StandingPolicyDilemmaSurface` 在至多 `2` 张展开 `DilemmaCardV1` 下方渲染单行紧凑折叠条 `suppressed_fleet_dilemma_digest`（点击可切换聚焦对应后台阻塞机体），并在 `OutcomeDispatchSurface` 内联渲染 `RelayChainCreditV1` 跨机体接力链路标签及真实净电量/路损数值。
2. **结构化托管信标/微仓运维表面与和平期匿名 `World Feed`**：
   - `TargetsBeaconsCrisesSection` 与 `BeaconCrisisInspectorCard` 增加共址站点结构化 `PostSiteBeacon` 发单表单，并将“起草履约指令”升级为优先调用结构化 `FulfillSiteBeacon` 确认（异址时提供委派 Agent 经 `SiteBeaconCommandV1` 工具前往履约的可执行路径，取代无工具绑定的纯聊天框死胡同文本）；`MicroDepotFacilitiesPanel` 按当前 owner 权限开放补给、维修、续费、停用与回收动作按钮。
   - `WorldFeedPanel` 消费脱敏后的 `SectorSupplyIndexV1`、风暴消退后有期限浅层富矿露头提示及 `CorridorDepotMilestonePlaqueV1` 走廊护航铭牌，全程零交易对手方私有身份字段。
3. **Phase 3 `RenderInputV1` 分波次载荷增量账本**：
   - 全部新增投影复用既有站点、机体与动态流有界槽位，最坏情况字节增量严格锁定为：Wave P3-A（探针余量与单区活跃特许契约摘要）`<= +0.9 KiB`；Wave P3-B（槽位职能枚举、折叠困境摘要单行与接力归因短链）`<= +1.8 KiB`；Wave P3-C（风暴后露头位标志、星区紧缺物资 Top-N 聚合与微仓里程碑铭牌）`<= +2.1 KiB`。三波次累计最坏增量 **`<= +4.8 KiB`**，在 `PIXEL_WORLD_RENDER_INPUT_MAX_BYTES = 256 KiB`、`MAX_ITEMS = 500` 标记与 `100` 文字标签总上限内留有充足安全余量，且裁剪优先级继续服从 §8.5 不变量。

<a id="viewer-tier0-to-tier3-progressive-disclosure"></a>
### 8.8 Viewer 四阶里程碑渐进披露矩阵（`Tier 0..3`，当前实现状态：已实现待验证，见 `#11107` / `#11133`）

Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1; O7-REQ-d7081137-94a9-4524-b08a-fc3fbfcb9f64; O7-REQ-7e64b369-3c32-4671-a1af-205bc5a75251；承接 [REQ-FIRST-BRANCH-001][r1]、[REQ-AGENT-SURFACE-002](../../product/agents-world-simulation/player-readable-surface-continuity.prd.md#req-agent-surface-002) 与 [REQ-ENTRY-PERFORMANCE-001][r2]，接收 gameplay [`§7.12`](../../game/gameplay/gameplay-top-level-design.design.md#wave-d0-progressive-disclosure-and-pitstop-contracts)。在 §8.5 折叠首局四项次级资源读数的基础上，将 [`viewer-full-function-coverage-catalog.md`](viewer-full-function-coverage-catalog.md) 登记的 105 项面板与十类报价单（`viewer-quote-forms-uiux §6.0`）按权威已达成玩法里程碑位标志（`<= +0.1 KiB`）划分为四阶渐进披露：

1. **`Tier 0`（0–15m 首锭生存）**：主工作区仅默认呈现世界舞台、当前选中站点/机体核心状态、`Small / Balanced / FullLoad` 三档首产选择器与单一 `Action Receipt`（约 12 项核心控件）；完全收起未开放的 `War=Defer` 宣战预览（`R-QUOTE-07`）、未开放提交的治理投票预览（`R-QUOTE-08`）、旧版 `RefineCompound` 原始克数输入（`R-QUOTE-01`）及多字段手填账本/坐标表单。
2. **`Tier 1`（15–45m 常驻方针与首轮深勘）**：随首笔铁锭已结算或挂载 `SensorPack` 解锁 `PreFlightIntentEchoV1` 三行出征复诵、三元组 `OutcomeDispatchV1` 及以当前选中对象自动预填的排产/续航/区块预览卡（`R-QUOTE-03/04/06`）。
3. **`Tier 2`（45m–3h 舰队接力与区域特许契约）**：随持有 `>= 2` 处站点/机体或激活 `StandingPolicyRelayEdgeV1` / `RegionalCharterDemandSlotV1` 解锁可视化路线转运卡（`R-QUOTE-05`）、售电/市场预估（`R-QUOTE-02/09`）、`T-ECO-01..06` 产能流向卡与托管信标/微仓运维面板。
4. **`Tier 3`（成熟世界宪章大厅与专家全量开关）**：随达成区域里程碑或具备治理提案资格在独立 *Charter Hall* 抽屉展开 `T-ECO-07/08`、`R-QUOTE-10` 与 `T-GOV-*`（`B01–B40`）；同时保留无障碍键盘可达的 `Expert / Full Audit` 显式开关与 §8.5 `attention_elevation` 阻塞自动提权（任何被锁阶层的资源一旦成为当前阻塞原因立即自动浮出，绝不因折叠隐藏真实错误）。

### 11.1 验证映射表

| 上游 requirement / acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法与 test/manual source | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [REQ-FIRST-BRANCH-001][r1] Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1 | [分支投影职责][r20] | 当前区域专业化不发布未开放的阶段承诺，并保留合法合金路线 | [industrial_progression.rs][r13] 的 `runtime_gameplay_action_promotes_to_generic_midloop_after_governance_ready`；当前候选 `test_tier_required` | PR 中的聚焦回归结果；主指引、全部承诺及可执行工业路线 | 普通合同回归，实际入口体验另验 |
| [REQ-FIRST-BRANCH-002][r6] Trace refs: O7-REQ-2e82fef6-bbb5-43b6-a7d0-833905e8e8a3 | [吸引力样例回退窗口][r21] | 同一路线截止前、incident 开始、修复后及完成态；拒绝反向 available、缺失或冲突 phase | [gameplay-attraction-scenario.test.mjs](../../../crates/oasis7_viewer/scripts/gameplay-attraction-scenario.test.mjs)；当前候选 `node` 结构正反例 | PR 中的样例测试结果；报价与 gate 窗口一致 | `fixture_structure_only`，不证明真实回退或 human playability |
| [REQ-FIRST-INDUSTRIAL-002][r8] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95 | [当前方案交互][r16] | 查看/查询/提交分开，同参数与实际成果可读；承接 AC-FIRST-INDUSTRIAL-001。 | 待执行：按 [测试手册][r7] 选择当前 candidate 的适用 S6 场景，沿 §8.1/8.4 的 quote→submit→receipt 真实消费者核对对象、参数、成本和反馈；覆盖桌面/窄屏、IME、键盘、文字放大与非打断播报。 | PR 中的实际参数、权威结果与 headed captures；记录缺失前置。 | 单元/组件测试不代签 GUI；图形正确不证明真人理解、主体感或留存。 |
| [REQ-FIRST-INDUSTRIAL-005][r9] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | [当前方案交互][r16] | 失效/迟到结果不污染当前方案，原请求未知与已结算范围分开；承接 AC-FIRST-INDUSTRIAL-003。 | 待执行：按 [测试手册][r7] 在当前 candidate 的适用 S6 场景执行 §8.2 的参数/对象改变、报价在途失效、旧响应迟到、权限失效及未知结果恢复；核对实际提交、焦点和原请求身份，缺恢复入口记录 blocked。 | PR 中的消息时序、原请求与领域结果、无重复效果证据及 headed captures。 | reducer 或固定脚本不代签真实消费者、GUI 或自主试玩。 |
| [REQ-FIRST-INDUSTRIAL-008][r10] Trace refs: O7-REQ-757636b1-c9e9-4e7a-97d1-460de105daf3 | [当前方案交互][r16] | 单一成果回执、可见后继目标和自然离场分别成立；承接 AC-FIRST-INDUSTRIAL-004。 | 待执行：按 [测试手册][r7] 在当前 candidate 的适用 S6 场景验证 §8.2/8.3 的成果到达、后继不可执行、自然离场和重入；检查旧成果不误归给新意图、不重复播报、不复活失效授权；无提示续玩观察单独记录。 | PR 中的成果/后继条件、离场与重入状态、headed captures 和提示介入记录。 | 图形与恢复正确不证明 Agent 主体感或真人留存，未覆盖窗口保持未验证。 |
| [REQ-FIRST-INDUSTRIAL-006][r4] Trace refs: O7-REQ-d0041aa9-1dfb-46a0-95e0-67417b39bfa3 | [主体能力与恢复查询][r17] | 个人事实、真实恢复和 unknown 不由世界阶段/文案/default 推断。 | 待执行：扩展 [industrial_progression.rs][r13]，按本节 query/consumer 验证计划新增场景覆盖混合 owner、配方/产线变化、缺证据、资源/权限变化、措辞不变性与 failure disposition；S6 检查可见恢复入口。 | 实施 PR 中的固定状态、query/consumer 输出与真实 action/证据对账。 | 不新增未开放玩法；不代签全部工业恢复效果。 |
| [REQ-FIRST-INDUSTRIAL-007][r5] Trace refs: O7-REQ-df0617cf-2ab6-40ca-934b-f050d6a66812 | [主体能力与恢复查询][r17] | 两入口对同 subject/goal/snapshot 表达相同状态、原因、动作和复查条件。 | 待执行：按[测试手册 S6][r7]新增本节双入口对账场景，沿实际 API/Viewer 路由执行，含旧 snapshot、重连、撤权和 spectator；不是只测共享 DTO。 | 实施 PR 中的路由、输入 scope、输出语义与适用 S6 证据。 | 不代签全部工业 profile、未运行路由或真人体验。 |
| [REQ-ENTRY-PERFORMANCE-001][r2]；Trace refs: O7-REQ-7e64b369-3c32-4671-a1af-205bc5a75251 | [显示投影与调度][r19] | 按[预算][r18]验收响应/事实一致性。 | 按[测试手册 S6][r7]执行 Host/DTO/Rust 具体解析的正负回归：代理不外泄、未知字段不遍历、同 revision 不转换、每项有效变化必刷新、输出上限、旧代次丢弃、逐条 receipt 不丢；真实浏览器场景各 3×60 秒，p95 按每次完整操作采样，报告样本数与最差一次，不能平均掩盖失败 | 实施 PR：source/build/scene、基线与优化后 trace、分段耗时/转换次数/输入输出大小/正确性及失败 | mock 不代签 WASM/实际 GPU；本设计交付不执行游戏自主试玩，不改变 Skill 或行动行为 |
| [REQ-ENTRY-PERFORMANCE-002][r3]；Trace refs: O7-REQ-25030f5c-c246-4b72-b637-de9dc6b520ae | [资源交付与恢复][r22] | 按[预算][r18]验收公共资源加载/复用及失败恢复。 | 按[测试手册 S6][r7]执行 loader 故障回归与真实 HTTP：br/gzip/identity 的解码 hash 相同，响应头/encoded bytes 正确；冷启动 10 次/热启动 20 次均逐次满足预算；切版本/回滚/损坏/超时/离线/淘汰/并发 Retry/迟到 init 正确恢复，记录阶段时长和 body transfer | 实施 PR：相同发布的 manifest/hash/headers、network waterfall、缓存来源、阶段状态与实际退出码；实际部署验证以原 runbook 继续 | 本地服务器、curl 压缩、LCP 或 shell 出现单独不能证明 renderer ready；热性能不证明冷性能，资源就绪不证明可玩 |
| [REQ-FIRST-BRANCH-001][r1] Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1 | [飞轮三档预览与首局认知折叠][r14] | 三档批量选择器提交参数与权威报价严格同源，首局折叠不隐藏高风险阻塞且四态聚合可展开核对七桶原件。 | 投影与组件回归见 [starter_cognitive_folding_tests.rs](../../../crates/oasis7_world_gameplay_projection/src/starter_cognitive_folding_tests.rs) 与 [standing_policy_dilemma_surface.test.jsx][r15]；图形体验按 [测试手册 S6][r7] 桌面/窄屏实测核对三档切换、劣化附加电耗展示与高风险自动提升。 | 实施切片 PR 的 Viewer/pure API 对账快照、1440×1000 与 390×844 真实运行截图。 | 三档批次报价选择器（#9836 `bfca99aa`）与首局认知折叠/四态摘要（#9838 `8e07d083`/`6c44d05c`）已合入；UI 结构正确不代签真人留存。 |
| [REQ-WR-IA-002][r12] Trace refs: O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63 | [飞轮三档预览与首局认知折叠][r14] | 回访 `DilemmaCardV1` 非打断呈现、`PriorOutcomeUnknown` 唯一暴露原请求对账，且空间危机预警/挂单信标不突破 `256 KiB / 500 标记 / 100 标签` 预算。 | `DilemmaCardV1` 回归见 [dilemma_inbox_tests.rs](../../../crates/oasis7_world_gameplay_projection/src/dilemma_inbox_tests.rs) 与 [standing_policy_dilemma_surface.test.jsx][r15]；舞台预警/信标预算回归见 #9840 `pixel_world_bridge` 与 `RenderInputV1` 单测。 | 实施切片 PR 的 `RenderInputV1` 字节/标记计数报告、重连恢复序列与浏览器截图。 | 代码与舞台叠加层已合入（#9838 `6c44d05c`、#9840 `1a91e614`/`de8e6832`）；预算达标不代签完整多区域玩法平衡或真人留存。 |
| [REQ-PROMPT-002][r23] Trace refs: O7-REQ-a82f1ee8-9d70-442c-9972-5f49f6665293 | [有损指挥复诵与结果态战报印记][r25] | 出征前三行复诵与倾向胶囊切换保持本地未提交草稿语义、不干扰中文 IME 组合且在基准漂移时提示刷新重验。 | 组件与投影回归见 [preflight_intent_echo_card.test.jsx](../../../crates/oasis7_viewer/software_safe_src/preflight_intent_echo_card.test.jsx)（`#10666`）与 [preflight_intent_echo_tests.rs](../../../crates/oasis7_world_gameplay_projection/src/preflight_intent_echo_tests.rs)（`#10656`）；图形交互继续按 [测试手册 S6][r7] 桌面/窄屏实测核对倾向切换、IME 输入保护及 `draft ≠ applied` 视觉分层。 | 实施切片 PR 的组件回归记录与 1440×1000 / 390×844 实机交互截图。 | 代码与双入口切流已合入（`#10666`），S6 图形与真人试玩另验；UI 分层正确不代签模型语义理解零偏差。 |
| [REQ-AGENT-STAGE-001][r24] Trace refs: O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616 | [有损指挥复诵与结果态战报印记][r25] | 三元组结果电报、回访捷报拆封头（保留 `PriorOutcomeUnknown` 安全置顶）、战功呼号落款与定格地貌印记同源一致、无裸机器动作串泄漏且严守 `256 KiB` 载荷预算。 | 结果电报、捷报拆封头、可读动作标签、定格地貌印记、富矿揭晓、战功呼号落款与离场悬念/救援回响回归见 [pixel_world_settled_landmark_stamps.test.js][r27]（`#10657`）、[outcome_dispatch_surface.test.jsx](../../../crates/oasis7_viewer/software_safe_src/outcome_dispatch_surface.test.jsx)（`#10703`）、[subsurface_discovery_surface.test.jsx](../../../crates/oasis7_viewer/software_safe_src/subsurface_discovery_surface.test.jsx)（`#10723`）、[agent_service_record_badges.test.jsx](../../../crates/oasis7_viewer/software_safe_src/agent_service_record_badges.test.jsx)（`#10724`）及 [cliffhanger_relief_surface.test.jsx](../../../crates/oasis7_viewer/software_safe_src/cliffhanger_relief_surface.test.jsx)（`#10725`）；后续按 [测试手册 S6][r7] 执行实机盲测截图与 L4/L5 试玩比对。 | 实施切片 PR 的双入口输出对账、`RenderInputV1` 大小报告与前后对比高清截图。 | 代码与双入口切流已全量合入（`#10657`、`#10703`、`#10723`、`#10724`、`#10725`），待 S6 实机与 L4/L5 体验验收；定格印记与战报可读不代签 L5 真人留存完成。 |
| [REQ-AGENT-STAGE-001][r24] Trace refs: O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616; O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63 | [舰队角标、信标交互与三期载荷预算][r26] | 机体剪影与耗材角标严格跟随活跃硬件槽位，折叠舰队困境条不掩盖 `PriorOutcomeUnknown` 首卡，信标/微仓按钮直连真实可执行动作且公共动态流零身份外泄。 | 组件单测已随 `#10946`、`#10947`、`#10948` 合入（含 [standing_policy_dilemma_surface.test.jsx][r15] 等）；后续按 [测试手册 S6][r7] 与 `#11048` 核对桌面/窄屏及文本降级无障碍对等。 | `#10946`–`#10948` 的组件单测断言与 `#11048` 双分辨率实机记录。 | 代码已合入，待 `#11048` S6 与 L4B/L5 体验验收；组件交互可达不代签多人回访留存。 |
| [REQ-ENTRY-PERFORMANCE-001][r2]；Trace refs: O7-REQ-7e64b369-3c32-4671-a1af-205bc5a75251 | [舰队角标、信标交互与三期载荷预算][r26] | Phase 3 三波次全开场景下 `RenderInputV1` 增量 `<= +4.8 KiB`、总体积 `<= 256 KiB`、标记 `<= 500`、标签 `<= 100`，同 revision 零重复构建。 | 投影与组件回归已随 `#10946`–`#10948` 合入；后续沿 [测试手册 S6][r7] 与 `#11048` 持续核对满负载会话下的编码字节与裁剪优先级。 | `#10946`–`#10948` 的有界投影回归与 `#11048` 实机性能采样。 | 代码已合入，待 `#11048` S6 与 L4B/L5 体验验收；DTO 字节达标不替代真实浏览器 GPU/帧耗时采样。 |

本节定义实现与验收边界；具体候选、执行过的测试和未覆盖入口记录在对应 PR。代码或样例回归成功不能升级为真实自主试玩、图形交互或发行验收通过。

<a id="viewer-performance-contract"></a>
## Viewer 性能优化合同（目标设计）

Owner：`viewer_engineer`；QA 维护测量与场景，发行/部署 owner 维护真实 HTTP 交付配置。本节只设计浏览器性能，不修改世界协议、权限或游戏规则；已开始分阶段实施，不把上一轮站点诊断或源码存在当作当前候选验收。线上单次 CPU/下载样本只支持定位假设，不定义普适硬件能力。

性能要求在本文 §2.1 分配，§11.1 对应验证；下述条款是完整目标合同；当前实现范围与剩余项见本节末尾。

<a id="viewer-render-projection"></a>
### 显示投影与调度

1. **投影先于跨 WASM 边界**。Host 从同一有效、经会话可见性过滤的 snapshot 构造普通、无 Solid Proxy 的 `RenderInputV1`；仅包含当前显示所需的实体 identity/位置/标签、地形/设施显示字段、选择/相机、目标/阻塞/回执展示字段及 world/scope/revision。明确字段白名单，不直接传 snapshot、modelLists 的原实体、完整 gameplay/history 或 auth 对象。嵌套数组/对象同样投影成普通数据，单独 `unwrap` 或 `JSON.stringify(snapshot)` 不算解决完整树遍历。Rust 改为具体 DTO 解析，不先递归转换完整 `serde_json::Value` 再挑字段；Rust 继续拥有已有渲染派生规则，JS 只裁剪/复制，不补算游戏后果。
本节500/100/256 KiB用于旧snapshot显示profile；已协商授权 `worldView` 使用[独立显示profile](external-agent-world-view.design.md#world-view-render-density-profile)的1000/200及有界字节/结构合同。两者按输入来源选择，不能自由调cap或提升授权。

2. **限制数据成本**。输入与输出均有 schema/version、字段类型、数目、文本长度及总字节上限，未知版本明确 unavailable。目标每个方向序列化等价 UTF-8 大小不超过 256 KiB；按实体稳定排序，场景投影最多 500 个普通可见标记，文字标签最多 100 个、每个最多 128 Unicode 标量。当前选择、主目标和主要 blocker 的语义优先，装饰先裁剪；无法容纳必需语义时明确“显示容量不足”，不得悄悄丢掉关键结果。可见细节裁剪不改变 Targets 完整的有权列表、世界尺度与实际实体计数。Targets 每类别最多挂载 50 行，以分页展示当前范围与完整授权搜索结果计数；搜索仍覆盖完整授权列表，所有页可达、翻页不改变选择。关键词变化回到首页，删除或权限收缩立即移除失效行并夹紧页码，不保留上一授权范围的行。沿用 fragment LOD/空间查询权威；被裁剪数量与原因可诊断，输入输出都检查预算，不发送截断的非法 JSON。
3. **按显示 revision 更新**。memo 依赖只读显示投影的确切输入（相关字段 revision、locale、selection、相机/LOD、权限 scope），网络心跳、diagnostics、无关 feed 和 renderer meta 不使全世界重新派生。世界 tick 可经轻量 readout 更新；同一显示内容不因 tick 变化重新转换几何。旧协议没有 revision 时，在接收边界按有关字段计算 revision，禁止每帧深度比较全 snapshot。实体删除、不可见、目标/阻塞和最新动作结果变化必须使正确子投影失效。
4. **合并展示，保留权威事件**。同一 animation frame 只消费一个最新待显示投影，最多一个派生在途及一个待处理槽；旧待处理投影可覆盖，动作提交、回执、journal/feed 的权威 reducer 仍逐条处理，不能套用 latest-only。显示保留真实 world revision 和 freshness；追赶期间不能显示 LIVE。单次转换超预算时先缩小 DTO 和拆分无关派生；Worker 仅在测量证明仍需隔离纯派生时采用，不把 Bevy/WebGL 或 auth 转移到 Worker 当作本轮前提。
5. **隔离代次与失效**。每份投影绑定 world、branch/epoch、可见性 scope、session generation、schema 和相关显示 revision。切世界、注销、权限收缩、reorg 或 renderer retry 立即失效旧投影、待处理槽和派生缓存，迟到结果在提交前核对 generation。公开 bytes 缓存不能装玩家状态；旧画面可以表示追赶但不能保留已撤销可见内容。重入从当前授权数据重建显示，不恢复旧 authority。
6. **动画与真实更新分开**。维持现有 ambient 约 12 Hz 上限、不可见暂停和减少动效策略；相机交互按帧更新必要投影，hover 仅更新相关命中/提示层，不重送世界。渲染发回 camera/meta 事件仅在值变化时更新 Host，避免 effect→WASM→meta→effect 自激。输入、焦点、命令草稿和失败恢复不等待环境动画完成；降级装饰不切换第二套事实源或伪装 renderer ready。

<a id="viewer-payload-delivery"></a>
### 公共图形资源交付与恢复

- **构建 owner**：沿用 [Web Build Truth](viewer-web-build-truth.design.md) 的 canonical bundle、optional manifest 与 separate artifact；先用 optimized WASM 构建、剔除调试/无用 feature 及经回归验证的体积优化，不用开发构建代表性能。manifest 的 size/hash 始终指解压后的 canonical bytes，压缩变体可另列 encoded size；发布前自动核对三者。未生成资源仍按 optional unavailable，不把空文件或 fallback 标成成功。
- **发布 owner**：每份 WASM 使用含完整内容 SHA-256 的 URL；同一 URL 的解码 bytes 永不覆盖。HTML 与 manifest 通过 revalidation 或 no-store 获取一致的发布指针，manifest 绑定 bridge/schema/build 标识；旧页面固定其 descriptor，不在加载中途跟随新 manifest 混版。先发布资源及压缩变体，再发布同候选 HTML/JS/manifest；保留仍受支持版本引用的资源。回滚切回完整兼容发布集合，不覆盖 hash URL 或回滚世界。
- **HTTP owner**：WASM 提供 `application/wasm`、经协商的 Brotli/gzip（`Content-Encoding`、`Vary: Accept-Encoding`）及 identity fallback；hash URL 返回 `Cache-Control: public, max-age=31536000, immutable`。压缩各变体解码内容相同；identity fallback 保持可用但单独报告加载预算。JS/CSS 仅在同样使用内容寻址后采用 immutable，稳定名字不得长缓存造成混版。既有外部 optional base 保留原允许来源/CORS/CSP 边界，不为性能新增第三方 origin 或放宽权限。
- **Loader owner**：公共 hash URL 使用正常 HTTP 缓存语义，去掉 payload 的无条件 no-store；manifest 仍新鲜核验。冷下载、warm disk/memory cache 和淘汰后重取都对解码 bytes 核对 size/hash，再 init；HTTP 缓存命中和文件名本身不是校验。第一阶段保留完整 bytes 校验后编译，分别测 fetch/read/hash/compile/init，不以未验证流式执行换加载分数。若未来采用流式编译，仍须先证明未验证 module 不实例化、不调用导出，另行评审兼容与完整性边界。
- **资源状态**：入口 shell 先可操作，再表示资源下载/核对/准备图形/就绪或不可用；下载进度只能用同一编码口径的可测值，未知长度显示不确定进度。资源预算超时提供原因、重试与退出，不触发整页刷新或游戏动作重放。图形 ready 仍独立于身份 ready、world synced、action permitted；资源失败时保留实际受支持的安全入口，不自动宣称另一模式可玩。
- **恢复状态**：继续遵守[已有 loader Retry](#shell-interaction-recovery)：同 descriptor 在途 single-flight，成功实例复用，失败只清除本 attempt，迟到 attempt 不覆盖新 generation。损坏缓存只允许一次 `cache: reload` 重取当前 hash URL 并重新核对；再失败保持 unavailable，显式 Retry 开启新 attempt，禁止后台无限下载循环或改用旧 hash 逃避失败。每 attempt 下载/读 body 30 秒预算，hash/compile/init 另计 10 秒预算，AbortController/代次丢弃阻止迟到挂载；无法中断的初始化保持独立实例所有权，废弃实例释放，不与新 attempt 共用可变 singleton。重复失败允许玩家稍后重试，不删除账号/会话；离线且缓存有效只恢复公共资源，不代表在线世界就绪。

<a id="viewer-performance-verification"></a>
### 预算、验证与实施顺序

承接 [REQ-ENTRY-PERFORMANCE-001][r2]（Trace refs: O7-REQ-7e64b369-3c32-4671-a1af-205bc5a75251）与 [REQ-ENTRY-PERFORMANCE-002][r3]（Trace refs: O7-REQ-25030f5c-c246-4b72-b637-de9dc6b520ae），分别验证运行响应和资源准备。

WorldView独立显示profile另沿[专项质量预算](external-agent-world-view.design.md#view-quality)及[本地接受/选择确认分层](external-agent-world-view.design.md#view-local-feedback-measurement)。两处端点和负载分别标明，不把后页/Runtime完成混为本地接受，不用一个profile的门槛替代另一profile。

以下是后续实现验收目标，不是当前已达到的指标。复用 `viewer-performance-probe.mjs`、`performance_metrics`、Host/loader 回归和测试手册 S6，补齐缺失测量，不新增全仓通用门禁或付费模型测试。

| 测量范围 | 目标与明确口径 | 条件 / 不能代签 |
| --- | --- | --- |
| 入口与冷资源 | 导航至可操作 shell ≤2 秒；首个 renderer ready ≤30 秒；Brotli 或 gzip 实际传输 WASM ≤10 MiB，解码大小另报 | 冷 HTTP cache，5 Mbps 下行/1 Mbps 上行/80 ms RTT；服务可达、初始只读 snapshot ≤1 MiB；ready 不含账号交互、后端故障或 GPU 不支持，但这些必须给出失败状态 |
| 同版本重入 | 导航至 renderer ready ≤5 秒；WASM body 网络传输为 0（允许 manifest revalidation） | 同一有效发布、HTTP cache 未淘汰、在线环境；不得将每次重入清缓存或浏览器手动刷新禁缓存与此混测；另测缓存淘汰后的冷路径 |
| 派生与提交 | JS 投影、跨 WASM 解析/派生/回传、bridge update 的端到端耗时 p95 ≤16 ms；单次不超过 50 ms；相同显示 revision 转换次数为 0 | 常规/高负载分别报告，包含复制与校验成本，不只计 Rust 函数体；初次建场景单列初始化预算 |
| 连续交互 | 输入/选择/开命令至下一次绘制的事件延迟 p95 ≤200 ms；60 秒窗口主线程 busy 时间占比 ≤20%，大于 50 ms 的 Long Task 累计占比 ≤1% | 真实 headed Chrome 硬件加速，不用软件 renderer/no-op/隐藏标签证明；空闲观察与持续操作分开报告；不把 ambient 12 Hz 当 60 FPS 承诺 |
| 有界显示与追赶 | DTO 输入输出各 ≤256 KiB、在途 1/待处理 1；有限突发结束后 1 秒内显示最新有效 revision 或明确 unavailable | 以每秒 10 次显示输入突发 5 秒检验，权威动作/回执不丢；持续超载可标明追赶，不伪造固定刷新速率 |

参考设备先固定 Apple M3 级桌面、同一 stable Chrome/硬件加速，记录具体 OS、浏览器、DPR 与 GPU；1440×1000 和 390×844 均测。窄视口只证明布局，不代表移动硬件性能；若发行声明支持真实移动设备，须另固定该设备并满足同一预算，未测不扩大支持范围。网络节流与 CPU 节流分别记录，不能从浏览器 UI 未节流推断外网链路无限带宽。

场景固定为：空/不可用世界；1 Agent、1 location、16 terrain 的稀疏世界；常规 1,000 个可见性允许的源实体/视口 100 标记；高负载 10,000 个源实体/视口至多 500 标记。输入保持既有 schema，另带 5 MiB 非显示历史字段验证不跨 WASM 边界；每秒两次世界输入，穿插相机、hover、命令和目标/阻塞/回执变化。所有场景仍核对权限、删除、尺度、LOD 与事实一致性，不能靠只保留空世界达预算。

验证责任与证明边界见 §11.1 的两条性能要求映射。

### 有界 DTO、显示预算与 WASM 载荷约束

具体实现与候选记录见 [PR #4909](https://github.com/nil-studio/oasis7/pull/4909) 与 [PR #4914](https://github.com/nil-studio/oasis7/pull/4914)（设计基线 `fb15585d8811ef5c7ea010139f25908812289213`）：

- `pixel_world_render_input.js` 在 Host 读取白名单并复制普通数据；输入/输出各 256 KiB，上层 schema/version 严格校验，Rust 从 JSON 字符串解析显示 DTO，避免对 Solid Proxy 逐属性反序列化。授权源实体至多 10,000，按稳定身份排序，优先保留选择、导航、目标/回执及位置依赖，再将普通显示标记裁至 500；节点或字节预算不足时缩减可选标记，必需语义无法容纳才明确 unavailable。Rust 在输出侧再次约束标记和字节数，并记录裁剪原因与源计数；启用已有 worldView/LOD 投影时不再复制未被消费的完整源列表。
- Bevy 按选择/资源读数、主要目标、主要阻塞、其他热点、身份及装饰的稳定优先顺序约束可见标签总数为 100，每个最多 128 个 Unicode 标量；预算隐藏的标签及其背板可在预算恢复时恢复，生产者已隐藏的内容不被重新显示。
- Targets 对完整授权搜索结果按类别分页，每页至多挂载 50 行，避免隐藏面板仍为全部源实体生成 DOM；搜索、完整计数与选择权威保留。
- Host 每帧合并展示请求；adapter 对有界 DTO 的显示内容做签名，相同内容不重新跨 WASM 派生，tick 单独刷新 HUD；有社会关系到期语义时保留时间失效。权限/会话与 renderer 代次继续由既有 scope guard 和 adapter generation 隔离，权威 reducer 不作 latest-only。
- 精简 Bevy feature 和发布 WASM 的调试节，交付 `viewer-optional-payload/<sha256>.wasm` 及确定性 gzip；manifest size/hash 仍针对解码 bytes。后端仅 hash WASM 使用 immutable；JS/CSS 可协商 gzip 但保持 no-cache，HTML 不预压缩以保留既有安全注入。
- Loader 使用正常 hash URL 缓存语义，每次核验解码 bytes；损坏缓存只自动 reload 一次。失败 init promise 可显式重试，同 descriptor 初始化保持 single-flight；资源下载/校验/准备/就绪阶段独立于世界同步。每 attempt 的 manifest、payload 及至多一次 reload 共享累计 30 秒下载/读 body 预算；核验、编译和初始化共享另计的累计 10 秒准备预算。每 attempt 使用独立 bindgen 模块实例，过期实例不能发布或污染新实例；浏览器同步 WASM 初始化不可抢占，超时在返回后检测并丢弃，因此不能保证同步阻塞期间及时绘制超时界面。

**已测范围与未完成生产验证：** 上述 PR 中的稀疏样例只支持局部诊断，不是同世界受控前后对比，也不覆盖常规/高负载预算；初始化与交互仍需独立测量，不能宣称所有转换都在 50 ms 内。完整设备/网络/大世界/突发更新测量、同候选端到端性能验收，以及线上多版本资源保留与缓存策略仍须由对应 owner 在上线前独立验证，不降低阈值掩盖瓶颈。

[r1]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-branch-001
[r2]: ../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-performance-001
[r3]: ../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-performance-002
[r4]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-006
[r5]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-007
[r6]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-branch-002
[r7]: ../../../testing-manual.md
[r8]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-002
[r9]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-005
[r10]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-008
[r11]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#minimum-independent-play
[r12]: ../../product/world-rules-core-gameplay/indirect-control-agency-and-continuation.prd.md#req-wr-ia-002
[r13]: ../../../crates/oasis7_runtime_host/src/viewer/runtime_live/tests/industrial_progression.rs
[r14]: #viewer-flywheel-folding-and-dilemma-projection
[r15]: ../../../crates/oasis7_viewer/software_safe_src/standing_policy_dilemma_surface.test.jsx
[r16]: #starter-plan-interaction
[r17]: #subject-capability-recovery-query
[r18]: #viewer-performance-verification
[r19]: #viewer-render-projection
[r20]: #branch-stage-projection
[r21]: #fixture-rollback-window
[r22]: #viewer-payload-delivery
[r23]: ../../product/agents-world-simulation/agent-conversation-and-prompt-control.prd.md#req-prompt-002
[r24]: ../../product/agents-world-simulation/player-readable-world-stage.prd.md#req-agent-stage-001
[r25]: #viewer-lossy-command-echo-and-outcome-dispatch
[r26]: #viewer-phase3-fleet-relay-beacon-and-budget
[r27]: ../../../crates/oasis7_viewer/software_safe_src/pixel_world_settled_landmark_stamps.test.js
