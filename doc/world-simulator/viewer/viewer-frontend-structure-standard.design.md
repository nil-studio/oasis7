# Viewer Frontend Structure Standard Design

- 对应需求文档: `doc/world-simulator/viewer/viewer-frontend-structure-standard.prd.md`
- 结构债务 task 与验证记录：GitHub task issue evidence（[#11486](https://github.com/nil-studio/oasis7/issues/11486)、[#11980](https://github.com/nil-studio/oasis7/issues/11980)）。

审计轮次: 1


Trace refs: O7-REQ-ecbc5765-ec25-4bfe-9aaa-4bbdd0a3064a, O7-REQ-d7eec6c8-06c7-4707-8f50-81b19e910c78；上位关联要求：[REQ-AGENT-STAGE-004 Web Viewer 前端承载与探索结构](../../product/agents-world-simulation/player-readable-world-stage.prd.md#req-agent-stage-004)、[AC-14C 前端组件分层与确定性浏览器回归](../../testing/prd.md#browser-functional-regression)。

## 1. 目标与边界

让 Viewer 前端的 `L0–L3` 四层单向依赖、显式 facade 导出、核心层静态类型检查（`tsconfig.json` + `// @ts-check`）、跨语言契约同步、测试与 `dist/`-only 生成资产义务可独立评审并由机器门禁守护；只整理工程结构与静态审计合同，不改变 UI 交互语义、协议、WASM ABI、Hosted auth 或发布准入。

## 2. 上游约束与相关角色

### 2.1 需求承接与分配表

> **本表共用外部依赖与产品适用性边界：** ① **外部 owner / dependency：** `Viewer engineering；涉及行为时由 QA 按影响面选择验证`；② **产品边界：** 各行均为纯前端代码结构或生成资产维护机制，不免除另有产品合同的 UI、模式与体验验收。

| 上游 requirement / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（#anchor） |
| --- | --- | --- |
| [配对 PRD][r1] | 按 `L0 runtime_primitives` → `L1 transport_session` → `L2 domain_models` → `L3 surfaces/*.jsx` 单向分层（对齐 FSD 组合层指向复用层语义），目录按内聚边界渐进归层（产品 N/A; reason: 前端源码分层机制; scope: 目录与依赖方向合同）。 | [分层模型](#分层模型) |
| [配对 PRD][r2] | 全类源码/测试/CSS/脚本 `1,200` 行硬上限、`950` 行 git-diff 软棘轮与职责混杂触发拆分，禁止以单行压缩逃避拆分（产品 N/A; reason: 源码规模治理机制; scope: 拆分触发与棘轮合同）。 | [拆分触发][r3] |
| [配对 PRD][r4] | facade 只维护显式命名重导出、compat wrapper 与初始化委托，严禁 `L2` 对 `legacy_core.js` 执行 `export *` 通配透传或接纳新业务职责（产品 N/A; reason: 模块门面维护机制; scope: facade 职责边界合同）。 | [Facade 策略][r5] |
| [配对 PRD][r6] | HTML shell（禁内联 `<style>`）、分层 CSS、Solid JSX 展示和 JS helper/service 分离；props 以 display inputs/callbacks 为界（产品 N/A; reason: 组件代码分层机制; scope: 组件职责边界合同）。 | [组件策略](#组件策略) |
| [配对 PRD][r4] | transport/auth/storage/runtime/metrics 归 owning service，底层原语下沉 `L0/L1`，`L0–L2` 开启 `@ts-check` 且跨语言预算常量保持 1:1 校验（产品 N/A; reason: 服务模块封装机制; scope: 状态与服务边界合同）。 | [State/Service 策略][r7] |
| [配对 PRD][r6] | 抽取 helper/component 后保留行为断言，禁止生产模块误引测试专用 Canvas2D 模拟桥；stable selector/DOM anchor 更名同步测试和 manual（产品 N/A; reason: 前端测试维护机制; scope: 抽取测试保持合同）。 | [Test 策略](#test-策略) |
| [配对 PRD][r8] | 手写 source、`dist/`-only canonical generated bundle、WASM 运行时与已退役旧 compat alias 严格分离（产品 N/A; reason: 构建产物分层机制; scope: 源码与生成资产分离合同）。 | [Generated Artifact][r9] |
| [Build Truth 复制合同][r10] | 交付使用 canonical HTML/CSS/bundle 与 finalize 生成的 `dist/` 资产，拒绝源码根残留 bundle 或已退役旧别名（产品 N/A; reason: 交付复制脚本机制; scope: dist 复制输入合同）。 | [Dist Copy][r11] |

<a id="设计概览"></a>
## 3. 设计结构与概览
- 采用 **`L0–L3` 四层单向物理架构** 配合轻量 Feature-Sliced-inspired 评审语义，既用自动化门禁阻断跨层高危原语泄漏，又允许存量扁平模块按内聚子域分批归层。
- 采用 Solid component model 作为 `L3` JSX 组件拆分基线：组件仅接收 display inputs 和 callbacks，严禁直引 `legacy_core.js`、裸调 Web Storage / `sendJson` 或混入构建产物逻辑。
- 采用 `crates/oasis7_viewer/` 下的 `tsconfig.json`（`allowJs: true`, `checkJs: true`, `noEmit: true`）在 `L0–L2` 核心层强制启用 `// @ts-check` 与 JSDoc 契约注释。
- 采用自建零重型依赖的 Node AST/词法静态门禁链（`frontend-structure-audit.mjs` 聚合模块绑定、行数/软棘轮、四层边界、WAI-ARIA 无障碍、双语 i18n 与 Rust↔JS 跨语言常量同步校验）。
- 继续以 `viewer-web-single-source-build-truth` 为生成资产真值：源码真值仅存在于 `software_safe_src/**`、`viewer.html` 与 `viewer_*.css`，构建产物仅允许存在于 `dist/`。

## 分层模型

```text
L3  surfaces/ + *.jsx          (app / pages / widgets: Solid 声明式视图、A11y 焦点与地标)
  ↓
L2  domain_models/             (entities / features: 复合键动作状态机、世代追踪器、窄选择器与显式意图)
  ↓
L1  transport_session/         (shared transport: WebSocket 世代/连接守卫、有界发送与签名报价 runner)
  ↓
L0  runtime_primitives/        (shared runtime I/O: 可重试 IndexedDB、非阻塞有界流、作用域定时器、安全存储、视口几何)
```

- **`L0` (`runtime_primitives/`)**：集中封装浏览器底层高风险原语（杜绝阻塞式 `await reader.cancel()`、裸 `indexedDB.open`、裸 `setInterval`）；仅授权 `browser_game_identity.js` 与 `browser_game_protocol.js` 作为与裸 HTTP/2 网关共享的受控委托宿主。
- **`L1` (`transport_session/`)**：统一管理跨 `await` 的连接/签名身份世代核验与 `sendJson` 发送回滚守卫。
- **`L2` (`domain_models/`)**：提供 `createKeyedActionStore`、`createScopedEpochTracker` 与 `viewer_state_selectors.js` 显式意图入口，隔离全局可变状态树。
- **`L3` (`surfaces/` 及 `*.jsx`)**：纯声明式视图与可复用无障碍交互表面（如 `BoundedProgress`、`SelectableActionCard`）。

## 目录演进
当前 `software_safe_src/` 已建立四层核心目录与测试支撑目录：

```text
software_safe_src/
  runtime_primitives/   # L0 运行时原语（全量 // @ts-check）
  transport_session/    # L1 传输与会话守卫（全量 // @ts-check）
  domain_models/        # L2 领域状态与窄选择器（全量 // @ts-check）
  surfaces/             # L3 共享声明式视图表面
  test_support/         # 仅测试辅助与混沌夹具（排除在生产层审计之外）
```

扁平根目录下的存量专题模块（如 `pixel_world_*`、`browser_*`、`*_quote_*`）在后续净室切片中每次按单一内聚边界归层，并保持零现网行为变更。

## Facade 策略
- `legacy_core.js` 仅作为历史兼容组装层维持并单调瘦身，严禁继续吸收新业务职责、新 DOM 渲染逻辑或新传输循环。
- `domain_models/viewer_state_selectors.js` 作为 `L2 -> L3` 唯一桥接门面，**必须使用显式命名重导出白名单**，严禁使用 `export * from "../legacy_core.js"` 通配重导出（由 `l2-wildcard-legacy-core-reexport` 零容忍门禁强制拦截），确保 `*ForTest` 故障注入器与内部控制句柄绝不泄漏至 `L3` 视图层。

## 组件策略
- 组件名使用业务名词，不使用 `CommonThing`、`Panel2`、`WidgetNew` 这类临时名。
- 组件 props 应偏 display model 与显式意图回调，避免全量透传可变运行时快照。
- CSS 按职责分层：设计令牌与全局重置归 `viewer_base_tokens.css`（保持纯洁，不混入视觉回归测试夹具选择器），布局、通用组件、终端壳层与视觉夹具覆盖按独立子样式表维护，禁止通过压缩千字单行绕过行数棘轮。

<a name="state-service-策略"></a>

## State / Service 策略
- WebSocket、hosted auth、storage、runtime loader、metrics、crypto、locale preference 属于 owning service/state module，优先暴露工厂函数以便单测注入。
- **跨语言契约单一真相校验**：`pixel_world_display_profile.js` 的显示容量预算（`legacy_snapshot_v1` / `world_view_v1`）、`pixel_world_runtime_module_wasm.js` 的测试读回契约字符串以及 `browser_game_protocol.js` 的 `BROWSER_GAME_PROTOCOL_MAX_JSON_BYTES` 必须与 `crates/pixel_world_bridge` 和 `crates/oasis7_browser_game_client` Rust 源码保持 1:1 精确一致，由 `viewer-cross-language-contract-audit.mjs` 自动静态校验。

### 应用组合与状态发布

`viewer_application.js` 负责组合状态协调、展示订阅和应用启动的窄 API，
`legacy_core.js` 保留兼容 facade。transport/auth/quote/recovery 的状态、凭据与规则
仍由各 owning module 管理，不集中成通用 session/store。

- `publish` 自身只同步通知 registry，不写报价、回执或授权状态。订阅者仍可执行
  scope 变化后的安全清屏、锁定和既有受权只读恢复，不要求回调具有传递纯性。
- `coordinateAndPublish` 先调用领域协调再发布；旧 `render` / `requestRender`
  委托此路径。报价依赖协调仍在 snapshot 绑定更新之后及非 snapshot 的 auth/owner
  更新之后执行；snapshot 早期失效不能替代该路径。重复通知保持 fingerprint 幂等。
- registry 同步调用 primary，随后复制 subscribers 并按 Set 次序迭代；解绑影响后续
  调用，当前副本不变；允许同步重入，回调抛错直接传播并中止当前通知，不吞错或队列化。
- 应用保持 singleton。pending、成功或失败后重复 start 均返回原 Promise；失败被缓存，
  不重新 bootstrap。auth owner 既有 hello ACK 重试独立保留。
- 展示解绑只移除订阅/展示资源，保留应用 session、pending/unknown 原件与恢复路径；
  当前不提供 dispose、多 session 或由 presentation cleanup 发起的远程注销/release。

## Test 策略
- 抽出的 pure helper 需要 narrow unit test；抽出的 component 需要 Solid UI test 或由既有 entry UI test 覆盖到稳定 DOM anchor。
- **测试渲染模拟桥隔离**：`software_safe_src/pixel_world_bevy_bridge*.js` 为纯 JS Canvas2D 确定性测试/回归夹具桥，生产运行时统一走 `pixel_world_runtime_module_wasm.js` → Rust `pixel_world_bridge`（`webgl2` 与同源 `canvas2d_backend.rs`）；`prod-test-fixture-js-bridge-import` 零容忍门禁严禁任何非测试生产模块导入该模拟桥。
- 回归测试应向业务面板/领域名词收敛，避免无限按工单切片号堆叠孤立测试文件。

<a id="canonical-and-generated-artifacts"></a>
## Generated Artifact 策略
- 手写 source truth 只在 `software_safe_src/**`、canonical `viewer.html`、`viewer_*.css`、`viewer_first_agent_claim_evidence.html`、build/finalize scripts 和 docs 中维护。
- `dist/viewer.js` 由 Vite + `finalize-software-safe-build.mjs` 生成于 `dist/` 目录并携带 canonical bundle banner；源码根目录 `crates/oasis7_viewer/` 根目录下的 `viewer.js` 严禁存在（由 `frontend-structure-audit.mjs` 直接阻断）。
- 历史 `software_safe.{html,js}` 与 `software_safe_first_agent_claim_evidence.html` 兼容别名已全面退役，finalize 与 `frontend-structure-audit.mjs` 确保源码根与 `dist/`（含 `.gz`/`.br`）均不再产出旧别名。
- `dist/pixel-world-bridge/**` 与 `dist/browser-game-client/**` 由 finalize 流程生成或同步，不作为手写 JS 模块维护。

<a id="dist-copy-contract"></a>
- Delivery copy helpers consume canonical HTML/CSS/bundle inputs only, verify stylesheet manifest completeness, and scrub any stale retired `software_safe*` aliases.

<a id="split-trigger-contract"></a>
## 拆分触发与现有审计

生产源码、测试源码（`*.test.*`）、Viewer `.css`、审计脚本（`scripts/*.mjs`）与官网 `site/assets/*.{js,css}` 统一执行 **`1,200` 行硬上限**（`knownLineDebt` 当前为 `0` 项）以及 **`950` 行 git-diff 软棘轮**（`VIEWER_SOFT_LINE_LIMIT = 950`：未超 `950` 行的文件禁止越线；历史 `> 950` 行的文件触碰时禁止净增长，须拆分或单调减行）。

现有 `npm --prefix crates/oasis7_viewer run test:frontend-structure` 串联 `40+` 项 `node --test` 快检与 `frontend-structure-audit.mjs`，自动执行以下七重静态校验：
1. **AST 模块图与绑定校验**（`viewer-module-binding-audit.mjs`）：ECMAScript `ResolveExport` 固定点与未绑定 JSX 标识符检查 + `950` 行软棘轮。
2. **硬行数与零债务台账校验**（`validateLineThresholds`）：全类受审文件 `<= 1,200` 行。
3. **`L0–L3` 四层单向边界审计**（`viewer-layer-boundary-audit.mjs`）：`KNOWN_LAYER_DEBT = []` 零豁免守护原语下沉、禁 `L2` `export *` 透传 `legacy_core`、禁生产引入测试模拟桥。
4. **跨语言契约与核心层类型门禁**（`viewer-cross-language-contract-audit.mjs`）：校验 Rust `pixel_world_bridge` / `oasis7_browser_game_client` 与 Viewer JS 预算/常量 1:1 一致，并守护 `tsconfig.json` 及 `L0–L2` 全量 `// @ts-check` 声明。
5. **无障碍（A11y）契约审计**（`viewer-a11y-contract-audit.mjs`）与 **双语（i18n）黑话/复数审计**（`viewer-i18n-audit.mjs`）。
6. **Canonical HTML/CSS 与 `dist/` 运行时产物完整性校验**（`validateCanonicalCompatContracts` / `validateGeneratedRuntimeContracts`）。

## 外部规范适配
- Feature-Sliced Design: 采纳组合层向低层原语单向依赖与显式 public API 思想，映射至 `L0–L3` 四层目录。
- Solid docs: 采纳细粒度信号/store、props 与 JSX 声明式视图语义。
- TypeScript JSDoc (`checkJs`): 在零构建链侵入前提下为 `L0–L2` 核心模块提供静态类型契约。
- Google HTML/CSS style guide: 采纳 shell/HTML/CSS 职责分离与可读多行排版底线。

<a id="风险控制"></a>
## 10. 风险与权衡
- 不用阈值制造无序大爆改；软棘轮只在 touched files 上触发单调收敛或内聚拆解。
- 严禁用单行代码高尔夫压缩替代真实职责拆分。
- 不把 `dist/` 生成产物当作手写源码维护，亦不让测试专用模拟桥混入生产导入图。
- 不让视觉 IA 文档承担代码结构治理职责；本标准聚焦 source/layer/contract/test/artifact 边界。

## 11. 验证与证据

### 11.1 验证映射表

> **本表共用验证选择、evidence target 与未证明范围：** ① `V-S6` 表示按 `[S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)` 对 touched files 开展结构核查并运行对应 narrow tests；② **evidence target：** `同候选 diff、所选命令/结果与未执行项分别记录`；③ **未证明范围：** `静态结构门禁及窄单测不替代真实浏览器端到端、Hosted 登录或发布环境验收`。

| 上游 requirement / professional acceptance（path#fragment） | 本设计条款（#anchor） | 独立义务与失败边界 | 准确验证方法、test/manual source 或 ID |
| --- | --- | --- | --- |
| [配对 PRD][r1] | [分层模型](#分层模型) | 核对 `L0–L3` 单向边界、`surfaces/` 归层及零 `KNOWN_LAYER_DEBT` | [layer boundary audit](../../../crates/oasis7_viewer/scripts/viewer-layer-boundary-audit.test.mjs)（配合 `V-S6`） |
| [配对 PRD][r2] | [拆分触发][r3] | 核对 `1,200` 硬上限、`950` 软棘轮及 `0` `knownLineDebt` | [S6 验证选择][r12]（运行 `test:frontend-structure`） |
| [配对 PRD][r4] | [Facade 策略][r5] | 核对 `L2` 显式命名重导出白名单、禁 `export *` 透传 `legacy_core` | [layer boundary audit](../../../crates/oasis7_viewer/scripts/viewer-layer-boundary-audit.test.mjs)（配合 `domain_models.test.js`） |
| [配对 PRD][r6] | [组件策略](#组件策略) | 核对 `viewer.html` 禁内联 `<style>`、组件 props 与领域派生分离 | [S6 验证选择][r12]（运行 `test:frontend-structure` 与受影响 `test:ui`） |
| [配对 PRD][r4] | [State/Service 策略][r7] | 核对 `L0–L2` `@ts-check` 契约与 Rust↔JS 预算/读回常量 1:1 一致 | [layer boundary audit](../../../crates/oasis7_viewer/scripts/viewer-layer-boundary-audit.test.mjs)（运行 `test:frontend-structure`） |
| [配对 PRD][r6] | [Test 策略](#test-策略) | 核对生产禁引测试模拟桥、抽取前后行为断言与 DOM anchor 同步 | [S6 验证选择][r12]（同表首 `V-S6`） |
| [配对 PRD][r8] | [Generated Artifact][r9] | 核对 `dist/`-only canonical 产物、禁根 `viewer.js` 及旧 `software_safe*` 退役 | [alias fixture](../../../crates/oasis7_viewer/scripts/viewer-compat-aliases.test.mjs) |
| [Build Truth 复制合同][r10] | [Dist Copy][r11] | 核对复制产物保留 canonical HTML/CSS/WASM 并拒绝旧 `software_safe*` 别名 | [copy fixture](../../../scripts/tests/copy-viewer-web-dist.test.sh) |

[r1]: viewer-frontend-structure-standard.prd.md#结构分层
[r2]: viewer-frontend-structure-standard.prd.md#拆分触发条件
[r3]: #split-trigger-contract
[r4]: viewer-frontend-structure-standard.prd.md#可接受拆分模式
[r5]: #facade-策略
[r6]: viewer-frontend-structure-standard.prd.md#html-jsx-js-职责
[r7]: #state-service-策略
[r8]: viewer-frontend-structure-standard.prd.md#接口-数据
[r9]: #canonical-and-generated-artifacts
[r10]: viewer-web-build-truth.prd.md#43-script-and-bundle-contract
[r11]: #dist-copy-contract
[r12]: ../../../testing-manual.md#testing-s6-qa-receiver
