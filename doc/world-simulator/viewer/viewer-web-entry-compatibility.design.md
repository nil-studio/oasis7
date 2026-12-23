# Viewer Web Entry Compatibility 设计

- 对应需求文档: `doc/world-simulator/viewer/viewer-web-entry-compatibility.prd.md`
- 已完成的实施追溯见 GitHub task issue evidence comments 与 [固定版本归档](https://github.com/nil-studio/oasis7/blob/4d8c742a9f5eca75c02a4156678d71ccc7e87d53/.pm/github-project-sync/task-archive.jsonl)。

审计轮次: 3


Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264, O7-REQ-ecbc5765-ec25-4bfe-9aaa-4bbdd0a3064a；上位关联要求：[REQ-ENTRY-MODE-001 唯一正式 Web 入口与兼容 alias 边界](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001)、[REQ-AGENT-STAGE-004 网页客户端稳定探索入口](../../product/agents-world-simulation/player-readable-world-stage.prd.md#req-agent-stage-004)。

<a id="1-设计定位"></a>
## 1. 设计目标与边界
`viewer` 是唯一正式 Web Viewer / UI 入口；历史 `software_safe.*` 静态兼容别名已正式退役下线。设计目标是围绕单一 canonical 静态入口维护稳定浏览器玩法与观测闭环。

### 1.1 核心设计决策
- 保留 `viewer.html` + `software_safe_src/**` 和 canonical claim evidence fixture 作为源码输入，generated bundle 以 `dist/viewer.js` 为唯一 canonical；finalize 与 copy 仅产出 canonical 文件并主动清理陈旧 `software_safe*` 别名（含 `.gz`/`.br`）。
- 删除第二 Viewer 跳转、退役模式入口与相关 UI 文案。
- `__AW_TEST__` 仅作为显式测试产物在 opt-in 下的统一自动化契约；release 不安装测试 API，默认通过正式 UI 驱动。
- 保留 freshness gate，防止 stale dist。

## 2. 上游约束与相关角色

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [Entry Contract][r1] | Emit only canonical `viewer.html` / `viewer.js` and `viewer_first_agent_claim_evidence.html` while scrubbing retired `software_safe*` aliases. | [Compatibility static entry output][r2] | Viewer build/finalize scrubs retired aliases. | Does not change canonical URL query semantics, bundle behavior, or player-facing flow. |
| [Entry Contract][r1] | Deliver only canonical assets and scrub/reject retired `software_safe*` routes in delivery copies. | [Compatibility dist copy][r3] | Viewer dist copy and delivery scripts. | Does not alter canonical contents or URL semantics. |
| [Freshness][r4] | Rebuild stale dist into canonical-only assets without republishing retired `software_safe*` routes. | [Stale-dist browser fallback][r5] | Agent-browser rebuild helper and generated dist. | Does not prove production hosting/CDN delivery or headed browser rendering. |
| [L4 入口兼容][r6] | canonical 入口在 release/test 中保持编译期隔离且旧 `software_safe*` 别名缺席；测试 API 仅在显式测试产物及 opt-in 下可用。 | [构建类型与 API 安装][r7] | Viewer 编译/finalize/copy/freshness；testing 拥有 L4 driver 与会话编排。 | 不新增 release 测试 API，不证明 runner 修复、Hosted 登录或自主试玩。 |

## 3. 设计结构
<a id="compat-static-entry-output"></a>
### 3.1 Entry

产品 N/A；reason: 此工程机制本身不新增玩家义务；scope: 本节源码结构或生成资产维护合同，不免除另有产品合同的 UI、模式与体验验收。

- `run-viewer-web.sh` 负责构建并仅服务 `viewer` canonical dist（旧 `software_safe*` 静态别名已下线）
- `oasis7_game_launcher` 负责生成 `render_mode=viewer` 的 URL

### 3.2 UI
- 继续提供世界摘要、目标列表、详情、事件流、blocked/handoff、prompt/chat/rollback
- `Language and Viewer Entry` 菜单只保留语言切换

### 3.3 Automation
- `viewer-primary-web-entry-regression.sh` 验证默认入口
- `viewer-software-safe-step-regression*.sh` 验证 gameplay/blocked 契约
- 上述脚本或其他消费者依赖 `__AW_TEST__` 时，必须明确选择显式测试构建；脚本名中的 primary/release 或 URL 参数都不能代替产物身份。其测试结果保持所执行场景的证明范围。

<a id="compat-dist-copy-contract"></a>
### 3.4 Compatibility dist copy

产品 N/A；reason: 此工程机制本身不新增玩家义务；scope: 本节生成资产复制合同，不免除另有产品合同的 UI、模式与体验验收。

- Dist copy and delivery packaging emit only canonical Viewer assets, scrubbing any stale `software_safe*` files (including `.gz`/`.br`) and failing closed if retired aliases remain.

<a id="compat-browser-fallback"></a>
### 3.5 Stale-dist browser fallback

产品 N/A；reason: 此工程机制本身不新增玩家义务；scope: 本节陈旧产物回退重建合同，不免除另有产品合同的 UI、模式与体验验收。

- When agent-browser rebuilds stale Viewer output, the fallback produces and copies canonical-only Viewer assets without retired `software_safe*` aliases.

<a id="compat-build-profile-boundary"></a>
### 3.6 构建类型与 API 安装

承接 [L4 入口兼容][r6] 中 primary-mode 证据独立性与同候选/适用环境的比较边界；alias 不增加模式，opt-in 不证明玩家体验。此处不是产品 N/A；不覆盖 pure_api 独立验收，也不升级产品卡现有设计/实现状态。

| 条件 | 构建与安装行为 | canonical/compat 一致性 |
| --- | --- | --- |
| release | 普通 Vite 构建令 `__OASIS7_VISUAL_TEST__` 为 false；`installTestApi` 直接返回。 | 两入口均不安装 API，追加任一受支持的 `test_api` 真值仍不安装。 |
| 显式 visual-test，未 opt-in | `build:viewer:visual-test` 使用测试 entry 并输出 `.viewer-test-dist/`；API 安装仍需运行时 opt-in。 | 两入口均保持 API 未安装，普通兼容路径继续保留。 |
| 显式 visual-test，已 opt-in | 编译期开关为 true 且 `isTestApiEnabled()` 为 true 时，安装约定 API。 | 两入口暴露同一接口集合与调用合同；状态比较需固定同候选与同配置/场景。 |

`isTestApiEnabled()` 在基线 `27db6f894bd106e9a4fee9ee3062cd8fd86e1056` 同时检查编译期开关和 `test_api`：值先去空白、转小写，只有 `1/true/yes/on` 为真。标准测试 URL 使用 `test_api=1`。Rust `packaging/dev`、兼容 alias、`render_mode` 或单独增加 query 参数均不能改变 Viewer 编译类型。

finalize、dist copy 与 stale-dist fallback 应从调用方已选类型的源产物生成/复制对应 alias，不把 test 产物覆盖到 release 输出，也不为恢复测试 API 静默切换类型。保留原有三个 alias 设计 anchors 与其独立回归；本条只补充每条路径必须维持构建身份。

L4 的默认 release/UI、实际 session 登录和结果判定由 [testing 设计](../../testing/design.md#l4-toolchain-design) 承接。该固定基线已有编译期 API 隔离，但 L4B runner 的默认构建/观测及 Hosted 前置尚未闭合；本次修正文档不代表其实现或真实浏览器验收已完成。

当前静态源码可确认 Vite/finalize 分离 release 与 visual-test 输出，`legacy_core.js` 的 `installTestApi` / `isTestApiEnabled` 同时守护编译开关和 opt-in。已有 copy helper 以 canonical root 与 dist aliases 为输入，agent-browser stale fallback 优先调用 `build-viewer-software-safe.sh`，无该 wrapper 时调用 `build:software-safe`；它们不是已完成四格 profile-aware 管道的证据。跨类型不污染是验收目标，仍需 L4-C05 实物矩阵；同一会话真实 Hosted 登录、L4B runner 驱动、兼容路径与测试 API 隔离仍属未闭合验收项（原跟踪单 #4438 已按 `not_planned` 关闭，#4641 仅承接文档，未宣告实现或测试完成）。

<a id="compat-retirement-transition"></a>
### 3.7 条件性退役切流与跨消费者锁定（#7611 2g）

关联 [退役门禁](viewer-web-entry-compatibility.prd.md#entry-alias-retirement-gate)。现行 §3.1/3.4/3.5 已按下列四项门禁切流至 canonical-only（#10569），旧 `software_safe*` 静态别名已退役缺席。

1. Viewer generator/finalize 仅从 canonical 手写 HTML、bundle 与 claim fixture 产生目标输出；release 与 visual-test 分离，默认 release 永不安装测试 API，旧 generated alias 不再进入新构建目录。
2. Dist contract、copy、delivery、agent-browser stale rebuild 与 launcher bundle 同候选切换，旧输出目录先去除过期 alias，校验完整 canonical CSS、WASM、bridge、favicon 与 manifest；不得只删 required-file 清单使丢失资产不再报错。
3. 平台 release/preview 及 CN/EN site 文案/链接在正式切流时同步升级。对旧入口采取新候选缺席（静态站默认 404）与明确 canonical 迁移文案，保留旧候选/历史 evidence 的内容身份。
4. 受信验证至少执行 alias 缺席负例、canonical 正例、copy/freshness/manifest/bundle 实物检查、release/test 编译隔离矩阵，以及当前真实浏览器；环境缺失必须 blocked。原 §11.1 兼容路径正向用例在切流前继续执行，切流 PR 必须把它们改成新合同的正反例，禁止直接删除用例。

<a id="4-关键约束"></a>
## 4. 风险与关键约束
- 把 alias 当第二模式、把测试 fixture 当 release 证据或用 query 升级构建类型都会扩大错误 claim；逐次固定产物、实际 URL/session 与证明范围。
- copy/fallback 未完成类型保持验收时，不以已有 alias 回归代签四格或 Hosted 前置。
- 不再暴露第二 Viewer 跳转
- 不再维护 `render_mode=standard` 的当前产品语义
- 不再维护 texture/theme/capture 工具链

## 11. 验证与证据

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source or ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [Entry Contract][r1] | [Compatibility static entry output][r2] | Prove finalize preserves canonical inputs while scrubbing retired `software_safe*` raw and compressed aliases. | Run [`viewer-compat-aliases.test.mjs`](../../../crates/oasis7_viewer/scripts/viewer-compat-aliases.test.mjs); its isolated fixture checks canonical preservation and retired-alias absence across release and visual-test outputs. | Current task evidence and canonical finalizer fixture output. | Does not prove delivery copy or production hosting. |
| [Entry Contract][r1] | [Compatibility dist copy][r3] | Prove copy and delivery packaging retain canonical assets while scrubbing/rejecting retired `software_safe*` aliases. | Run [`copy-viewer-web-dist.test.sh`](../../../scripts/tests/copy-viewer-web-dist.test.sh); its fixture checks canonical outputs, delivery archives, and retired-alias rejection. | Current task evidence and copied dist fixture output. | Does not prove production hosting/CDN delivery or headed browser rendering. |
| [Freshness][r4] | [Stale-dist browser fallback][r5] | Prove the stale-dist rebuild fallback serves canonical assets and scrubs retired `software_safe*` routes. | Run [`agent-browser-viewer-dist-freshness-test.sh`](../../../scripts/agent-browser-viewer-dist-freshness-test.sh); its isolated rebuild fixture uses stub npm to check canonical HTML/JS/runtime rebuild, retired-alias absence, and failure reporting. | Current task evidence and rebuilt dist fixture output. | Does not prove production hosting/CDN delivery or headed browser rendering. |
| [L4 入口兼容][r6] | [构建类型与 API 安装][r7] | 证明 canonical/compat × release/test 四格中 alias、构建身份与 opt-in 行为一致，复制和 rebuild 不跨类型。 | [主手册 L4-C05](../../../testing-manual.md#l4-toolchain-validation)：固定同候选四格产物，分别核验 test opt-in 开/关、release 加参数负例及现有 copy/freshness 回归；实际构建/浏览器结果单列。 | 四格构建/入口结果、API 存在性和接口合同检查，以及本次 alias/copy/freshness 证据。 | 文档一致性不证明 runner 已修复、线上部署、Hosted 登录或 release 试玩。 |

[r1]: viewer-web-entry-compatibility.prd.md#41-entry-contract
[r2]: #compat-static-entry-output
[r3]: #compat-dist-copy-contract
[r4]: viewer-web-entry-compatibility.prd.md#43-freshness
[r5]: #compat-browser-fallback
[r6]: ../../testing/prd.md#l4-entry-compatibility
[r7]: #compat-build-profile-boundary
