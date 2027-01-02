# Viewer Frontend Structure Standard

- 对应设计文档: `doc/world-simulator/viewer/viewer-frontend-structure-standard.design.md`
- 结构债务 task 与验证记录：GitHub task issue evidence。
- 关联主专题:
  - `doc/world-simulator/viewer/viewer-web-build-truth.prd.md`
  - `doc/world-simulator/viewer/viewer-page-module-design-2026-06-18.design.md`

审计轮次: 1

## 1. 摘要
- Viewer Web 已有局部拆分真值：`viewer-web-build-truth` 要求 `legacy_core.js` 退化为 facade，并把主要实现下沉到 `software_safe_src/` 子模块。
- 本标准将 Viewer 前端 `js/html/jsx/css` 结构收敛为可执行并由 `test:frontend-structure` 机器守护的规则：`L0–L3` 四层单向依赖目录（`runtime_primitives/` → `transport_session/` → `domain_models/` → `surfaces/` 及 `*.jsx`）配合 Feature-Sliced-inspired 评审语义、Solid 组件边界、HTML/CSS 卫生、AST/A11y/i18n/跨语言契约静态门禁，以及 `dist/`-only 生成产物单一真值。

## 目标
- 定义 Viewer Web `js/html/jsx/css` 文件的四层结构边界、双级行数拆分触发条件（`1,200` 硬上限 + `950` 软棘轮）和完成态。
- 让 `software_safe_src/` 的模块拆分可评审、可测试、可继续迭代，而不是一次性爆改。
- 固定手写 canonical source、`dist/`-only 生成产物与已退役历史 compat alias 的边界。
- 给 PR review、role review 和后续 task 创建提供与自动化门禁一致的判断依据。

## 范围
- 范围内：
  - `crates/oasis7_viewer/viewer.html` 与 `crates/oasis7_viewer/viewer_*.css`
  - `crates/oasis7_viewer/software_safe_src/**`（含 `runtime_primitives/`、`transport_session/`、`domain_models/`、`surfaces/`、`test_support/`）
  - `crates/oasis7_viewer/` 下的 `tsconfig.json`（核心 `L0–L2` 层 `allowJs` + `checkJs` 类型检查契约）
  - `crates/oasis7_viewer/dist/viewer.js` 与 `crates/oasis7_viewer/dist/viewer.html`（finalize 管理的 `dist/`-only canonical 生成产物；按 [#7324](https://github.com/nil-studio/oasis7/issues/7324) 不在源码根目录入库跟踪）
  - `crates/oasis7_viewer/viewer_first_agent_claim_evidence.html`
  - `crates/oasis7_viewer/dist/pixel-world-bridge/**` 与 `crates/oasis7_viewer/dist/browser-game-client/**`
  - 历史退役兼容别名禁令：`software_safe.{html,js}` 与 `software_safe_first_agent_claim_evidence.html`（按 [#10569](https://github.com/nil-studio/oasis7/issues/10569) 已退役，严禁重新出现在源码根目录或 `dist/` 中）
  - Viewer Web tests, build/finalize/audit scripts (`crates/oasis7_viewer/scripts/*.mjs`), and browser/manual evidence that consume those files
- 范围外：
  - 不把整个仓库一次性强行迁移到外部目录框架。
  - 不在本标准内重写 UI 视觉方向、信息架构或玩家交互规格；这些仍由 `viewer-visual-design-spec`、`viewer-page-module-design` 和具体 PRD 承担。
  - 不要求一次性拆完所有现有历史大文件；本标准定义触发条件、棘轮边界和验证要求。
  - 不改变 Viewer runtime protocol、WASM ABI、server line protocol、hosted auth semantics 或 public URL taxonomy。

## 问题陈述
- Viewer 前端同时涉及手写源码与构建输出 generated artifacts；生成的 `viewer.js`、复制的 HTML/CSS 与 WASM 桥接产物只在构建输出 `dist/`（或隔离输出目录）生成，绝不作为 Git 跟踪源码出现在 `crates/oasis7_viewer/` 根目录。
- 扁平根目录模块若缺少物理分层与门禁约束，容易出现视图组件直连底层 `indexedDB`/`localStorage`/`sendJson`、L2 门面对 `legacy_core.js` 全量 `export *` 透传、或跨语言显示预算常量人工漂移。
- Rust 侧已有 `1,200` 硬上限与 `950` 软棘轮治理；Viewer JS/JSX/CSS/脚本侧通过 `frontend-structure-audit.mjs` 执行对等的规模与职责治理。

<a name="接口-数据"></a>

## 接口 / 数据

| 类型 | 示例 | 规则 |
| --- | --- | --- |
| Source HTML / CSS | `crates/oasis7_viewer/viewer.html`、`viewer_*.css` | 手写 canonical HTML shell 与分层样式表；`viewer.html` 禁内联 `<style>`，仅承载文档壳、稳定锚点与 `viewer.js` / CSS 引用。 |
| Source JS/JSX | `crates/oasis7_viewer/software_safe_src/**` | 手写 Viewer Web source truth；按 `L0–L3` 单向分层组织原语、会话传输、领域模型与 Solid 视图组件。 |
| Generated bundle | `crates/oasis7_viewer/dist/viewer.js` | canonical generated bundle；由 build/finalize 写入 `dist/` 并携带 canonical banner，不手改且严禁在源码根目录入库跟踪。 |
| Source evidence page | `crates/oasis7_viewer/viewer_first_agent_claim_evidence.html` | 手写 canonical claim 证据页真值；由 finalize 复制至 `dist/`。 |
| Generated WASM runtimes | `crates/oasis7_viewer/dist/{pixel-world-bridge,browser-game-client}/**` | finalize 管理的协议与像素渲染 WASM 运行时产物；不是手写 source module。 |
| Retired compat aliases | `software_safe.{html,js}`、`software_safe_first_agent_claim_evidence.html` | 已随 #10569 退役；`frontend-structure-audit.mjs` 强制拦截源码根目录及 `dist/`（含 `.gz`/`.br`）中的任何残留产出。 |

## 结构分层

Viewer Web 采用**机器强制的 `L0–L3` 四层单向物理边界**（[#11486](https://github.com/nil-studio/oasis7/issues/11486)、[#11980](https://github.com/nil-studio/oasis7/issues/11980)）作为硬约束，并以轻量 Feature-Sliced-inspired 角色作为业务模块评审词汇：

| 物理层级与目录 | 对应评审语义 | 拥有职责 | 不应拥有（由 `viewer-layer-boundary-audit.mjs` 拦截） |
| --- | --- | --- | --- |
| `L0` (`runtime_primitives/`) | `shared` (runtime I/O) | 可重试 IndexedDB 句柄、非阻塞有界流读取、作用域定时器注册表、安全 Web Storage 与有限视口几何原语 | 业务协议拼接、UI 状态或阻塞式 `await reader.cancel()` |
| `L1` (`transport_session/`) | `shared` / `features` (transport) | WebSocket 世代/连接守卫、`sendJson` 有界发送与 ACK 等待、签名报价请求 runner | DOM/JSX 渲染、直接视图草稿修改 |
| `L2` (`domain_models/`) | `entities` / `features` (model) | 复合键动作状态机、异步世代追踪器、窄状态选择器与显式意图派发器（开启 `// @ts-check`） | 对 `legacy_core.js` 的 `export *` 通配透传、裸 DOM/Web Storage I/O |
| `L3` (`surfaces/` 及 `*.jsx`) | `app` / `pages` / `widgets` | SolidJS 声明式视图组装、无障碍语义地标、焦点移交与纯回调绑定 | 直引 `legacy_core.js`、直调 `localStorage`/`sessionStorage`/`sendJson`/`setInterval` 或误引测试模拟桥 `pixel_world_bevy_bridge*.js` |

Import direction 严格从高层组合指向低层原语（`L3 -> L2 -> L1 -> L0`），严禁反向依赖。`L0–L2` 核心目录全部生产 `.js` 模块须保留 `// @ts-check` 头部并满足 `crates/oasis7_viewer/` 下的 `tsconfig.json` 检查契约。

## 拆分触发条件

A touched Viewer frontend file should be split or receive an explicit exemption when any trigger applies:

- Any audited production source, test source (`*.test.{js,jsx,mjs,html}`), Viewer `.css`, audit `.mjs`, or `site/assets/*.{js,css}` file exceeds the **1,200-line hard limit** (`PRODUCTION_SOURCE_LINE_LIMIT = 1200`, `TEST_SOURCE_LINE_LIMIT = 1200`).
- Any git-touched audited file crosses the **950-line soft ceiling** (`baseLines <= 950 -> currLines > 950`) or grows above its legacy `> 950`-line ratchet baseline (`currLines > baseLines`), enforced by `auditViewerSoftLineRatchet`.
- A JS/JSX file violates `L0–L3` layer boundaries or mixes view markup, transport side effects, domain derivation, and local storage/persistence in one place.
- New code expands `legacy_core.js` beyond facade/export assembly or re-introduces wildcard `export *` leakage across `L2`.
- Cross-language budget or contract constants (`display_profile`, readback contracts, `MAX_JSON_BYTES`) drift between Rust bridge crates and Viewer JS modules.
- New generated artifact logic appears outside the existing finalize/build freshness chain.

Existing untouched files between `951` and `1,200` lines are not blockers for unrelated changes, provided touched changes either split along a coherent domain boundary or ratchet line count monotonically downward without compressing multi-rule CSS/JS onto unreadable code-golf single lines.

### 当前已登记的结构债务

- `legacy_core.js` 仍承载历史引导与报价闭包组装；后续切片应继续抽出内聚边界并收缩其导出集，`domain_models/viewer_state_selectors.js` 仅允许维护显式审计的命名重导出白名单。
- 阈值豁免的实时台账以 `crates/oasis7_viewer/scripts/frontend-structure-audit.mjs` 的 `knownLineDebt`（当前为 `0` 项）及 `viewer-layer-boundary-audit.mjs` 的 `KNOWN_LAYER_DEBT`（当前为 `0` 项）为准，由 `test:frontend-structure` 机器守护。
- 历史 `software_safe.{html,js}` 与 `software_safe_first_agent_claim_evidence.html` 兼容别名已随 #10569 退役下线，`frontend-structure-audit.mjs` 强制校验它们不得重新出现在源码根目录或 `dist/` 中。

## 可接受拆分模式

Preferred patterns:
- Component & surface extraction: move a repeated or large visual region into `surfaces/` or a named Solid `.jsx` component with props limited to display inputs and callbacks.
- Primitive / transport / domain extraction: move browser I/O into `L0 runtime_primitives/`, WebSocket/epoch/signing runners into `L1 transport_session/`, and pure selectors/stores into `L2 domain_models/` with `// @ts-check`.
- Display-model extraction: move raw snapshot/event interpretation into pure helpers that can be unit tested without DOM.
- Stylesheet domain splitting: split large `> 950`-line stylesheets by cohesive visual domain (keeping `viewer_base_tokens.css` strictly for design tokens and base resets, free of visual-fixture overrides) rather than compressing rules onto single lines.
- Facade narrowing: keep explicit named exports and delegate to owning modules without wildcard `export *` pass-throughs.

Rejected patterns:
- Mechanical `part1` / `part2` / `misc` files or `> 240`-character single-line CSS/JS compression to bypass the `950`/`1,200` line limits.
- Copying Rust/WASM budget or wire constants into JS without registering parity checks in `viewer-cross-language-contract-audit.mjs`.
- Importing deterministic test-only Canvas2D bridge modules (`pixel_world_bevy_bridge*.js`) from production Viewer runtime code.
- Creating a second source of truth for `dist/viewer.js`, `viewer.html`, the claim fixture, or WASM runtime artifacts.

<a name="html-jsx-js-职责"></a>

## HTML / JSX / JS 职责

- HTML files define document shell, root mount points, preload/meta policy, and canonical bundle/stylesheet references (zero inline `<style>` in `viewer.html`).
- JSX files (`L3`) define Solid components, screen composition, UI state projection, WAI-ARIA landmarks/focus handoff, and event callback wiring.
- JS modules define `L0` runtime primitives, `L1` session/transport runners, `L2` domain stores/selectors (`// @ts-check`), pure display helpers, and WASM runtime loaders.
- Viewer CSS files separate design tokens (`viewer_base_tokens.css`), layout, reusable components, terminal shell panels, and isolated visual-fixture overrides.
- Stable test selectors and DOM anchors are part of the public test surface; removing or renaming them requires test and manual update evidence.

## 文件命名

- Component files use domain nouns and end in `.jsx`: `pixel_world_host.jsx`, `selectable_action_card.jsx`.
- Layered modules live under `runtime_primitives/`, `transport_session/`, `domain_models/`, `surfaces/`, or use precise `*_module.js`, `*_state.js`, `*_loader.js`, `*_display_model.js` names.
- Tests sit next to the source (`foo.test.js`, `foo.test.jsx`) and should converge on domain nouns rather than accumulating chronological slice IDs.
- Generated files live exclusively under `dist/` (or isolated build output directories) and carry generated banners where applicable.

## 评审清单

Every Viewer frontend PR should answer:
- Which `L0–L3` layer owns the change, and does `viewer-layer-boundary-audit.mjs` pass with `0` debt exemptions?
- Does every touched file respect the `1,200` hard ceiling and `950` soft git-diff ratchet without single-line code-golf compression?
- Do touched `L0–L2` modules preserve `// @ts-check` and explicit named exports (zero `export *` from `legacy_core.js`)?
- If cross-language budgets or contracts changed, does `viewer-cross-language-contract-audit.mjs` pass?
- Are generated artifacts emitted exclusively under `dist/` through the canonical build/finalize flow?
- Did tests cover the extracted boundary, A11y focus/live-region contracts, and `zh`/`en` bilingual hygiene?

## 验证矩阵

| 变更类型 | 必需本地验证 |
| --- | --- |
| Pure docs standard update | `./scripts/doc-governance-check.sh` and `git diff --check` |
| JS/JSX/CSS structure, layer boundary, or cross-language contract | `npm --prefix crates/oasis7_viewer run test:frontend-structure`, targeted `test:ui` tests, `git diff --check` |
| Bundle/finalize/generated artifact flow | `npm --prefix crates/oasis7_viewer run build:viewer`, `npm --prefix crates/oasis7_viewer run test:feedback-contract`, freshness helper if touched |
| Visible Viewer UI behavior | `npm --prefix crates/oasis7_viewer run test:frontend-structure`, targeted `test:ui`, S6/browser or documented visual-evidence exemption |
| Runtime/WASM bridge integration | `npm --prefix crates/oasis7_viewer run test:frontend-structure`, relevant `pixel_world_runtime_*` tests plus build/finalize evidence |

## 里程碑

- M1: Treat this standard and `test:frontend-structure` as the mandatory gate baseline for all Viewer and `site/assets` frontend changes.
- M2: Enforce zero `knownLineDebt` and zero `KNOWN_LAYER_DEBT` regressions while ratcheting legacy `> 950`-line files downward when touched.
- M3: Narrow `legacy_core.js` exports behind explicit `L2` domain selectors and keep `L0–L2` core modules under `// @ts-check`.
- M4: Decompress `> 950`-line CSS/JS files along cohesive domain boundaries instead of single-line compression.
- M5: Progressively migrate remaining flat-root `software_safe_src/` subsystems into domain subdirectories in zero-behavior-change chore slices.

## 风险
- Risk-1: If thresholds are satisfied via single-line CSS/JS compression rather than domain splitting, diff readability degrades despite passing line caps.
- Risk-2: If generated bundles are confused with source files, reviewers may miss handwritten truth in `software_safe_src/**`.
- Risk-3: If cross-language display budgets or wire constants are edited on only one side, runtime fail-closed errors can occur unless caught by static contract parity checks.
- Risk-4: Broad directory moves can conflict with active UI bugfix slices unless sequenced in small, zero-overlap chore PRs.

## 验收标准
- AC-1: Viewer frontend source taxonomy distinguishes hand-written source (`software_safe_src/**`, `viewer.html`, `viewer_*.css`), `dist/`-only generated artifacts (`dist/viewer.js`, WASM bridges), and retired compat aliases.
- AC-2: The standard defines `L0–L3` unilateral layer ownership, `1,200` hard / `950` soft ratchet triggers, accepted split patterns, and rejected pseudo-splits.
- AC-3: The standard preserves `viewer-web-single-source-build-truth` and cross-language Rust↔JS contract parity.
- AC-4: The standard maps change types to fast local verification commands (`test:frontend-structure`, targeted `test:ui`, `doc-governance-check.sh`).
- AC-5: Viewer README, world-simulator PRD index, and `viewer_engineer` role card expose this standard as the first-read entry for frontend structure governance.
