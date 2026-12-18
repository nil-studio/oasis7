# Viewer Frontend Structure Standard Design

- 对应需求文档: `doc/world-simulator/viewer/viewer-frontend-structure-standard.prd.md`
- 结构债务 task 与验证记录：GitHub task issue evidence。

审计轮次: 1

## 1. 目标与边界

让已有分层、facade、测试和生成资产义务可独立评审；只整理工程合同，不改变 UI、协议、WASM ABI、Hosted auth 或发布准入。

## 2. 上游约束与相关角色

### 2.1 需求承接与分配表

> **本表共用外部依赖与产品适用性边界：** ① **外部 owner / dependency：** `Viewer engineering；涉及行为时由 QA 按影响面选择验证`；② **产品边界：** 各行均为纯前端代码结构或生成资产维护机制，不免除另有产品合同的 UI、模式与体验验收。

| 上游 requirement / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（#anchor） |
| --- | --- | --- |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#结构分层) | 按 app/pages/widgets/features/entities/shared 分工，import 从组合层指向复用层；目录按需渐进引入（产品 N/A; reason: 前端源码分层机制; scope: 目录与依赖方向合同）。 | [分层模型](#分层模型) |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#拆分触发条件) | 生产 1200 / 测试 1600 行软阈值与职责混杂触发拆分或记录 owner/reason/nextTrigger 豁免（产品 N/A; reason: 源码规模治理机制; scope: 拆分触发与豁免合同）。 | [拆分触发](#split-trigger-contract) |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#可接受拆分模式) | facade 只组装导出、compat wrapper、factory 与初始化委托，不接纳新业务职责（产品 N/A; reason: 模块门面维护机制; scope: facade 职责边界合同）。 | [Facade 策略](#facade-策略) |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#html-jsx-js-职责) | HTML shell、Solid JSX 展示和 JS helper/service 分离；props 以 display inputs/callbacks 为界（产品 N/A; reason: 组件代码分层机制; scope: 组件职责边界合同）。 | [组件策略](#组件策略) |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#可接受拆分模式) | transport/auth/storage/runtime/metrics 归 owning service，浏览器 globals 和 storage keys 集中维护（产品 N/A; reason: 服务模块封装机制; scope: 状态与服务边界合同）。 | [State/Service 策略](#state-service-策略) |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#html-jsx-js-职责) | 抽取 helper/component 后保留行为断言；stable selector/DOM anchor 更名同步测试和 manual（产品 N/A; reason: 前端测试维护机制; scope: 抽取测试保持合同）。 | [Test 策略](#test-策略) |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#接口-数据) | 手写 source、canonical generated bundle、dist-only compat alias 与 runtime 分离（产品 N/A; reason: 构建产物分层机制; scope: 源码与生成资产分离合同）。 | [Generated Artifact](#canonical-and-generated-artifacts) |
| [Build Truth 复制合同](viewer-web-build-truth.prd.md#43-script-and-bundle-contract) | 交付使用 canonical HTML/bundle 与 finalize 生成的 dist aliases，不消费 checkout root compat copies（产品 N/A; reason: 交付复制脚本机制; scope: dist 复制输入合同）。 | [Dist Copy](#dist-copy-contract) |

<a id="设计概览"></a>
## 3. 设计结构与概览
- 采用轻量 Feature-Sliced-inspired 分层作为 review 语言，不强制一次性目录迁移。
- 采用 Solid component model 作为 JSX 组件拆分基线：组件接收 display inputs 和 callbacks，避免在组件体内混入 transport、storage 和 generated artifact logic。
- 采用 Google HTML/CSS style-guide 风格作为 raw HTML/CSS 卫生底线：shell 清晰、语义稳定、格式一致。
- 采用 ESLint/Prettier 作为后续可自动化 gate 候选，但本轮只落文档标准，不新增 tooling。
- 继续以 `viewer-web-single-source-build-truth` 为 generated artifact 真值：canonical Viewer HTML/JS/claim fixture -> dist compat `software_safe.*`。

## 分层模型

```text
app
  pages
    widgets
      features
        entities
          shared
```

- `app` 负责 mount、query/bootstrap、top-level orchestration。
- `pages` 负责 Viewer entry composition。
- `widgets` 负责世界、目标、命令、诊断、聊天等屏幕区域。
- `features` 负责用户动作和可独立测试的交互能力。
- `entities` 负责 agent/location/resource/event/session/runtime-health display models。
- `shared` 负责纯 helper、constants、fixtures、storage adapters、browser capability helpers。

## 目录演进
当前 `software_safe_src/` 已包含多个职责模块。新任务无需先创建完整目录树；当同类文件超过 3 个或 import 边界开始泄漏时，再引入目录：

```text
software_safe_src/
  app/
  pages/
  widgets/
  features/
  entities/
  shared/
```

迁移时每次只抽一个 coherent boundary，并保留已有 import path 或提供明确 public API。

## Facade 策略
- `legacy_core.js` 可以继续作为稳定 facade，但不得继续吸收新职责。
- 可接受的 facade 内容：export assembly、compat wrapper、factory wiring、thin initialization delegation。
- 不可接受的 facade 内容：新 DOM rendering tree、新 transport loop、新 gameplay display model、新 generated artifact writer。

## 组件策略
- 组件名使用业务名词，不使用 `CommonThing`、`Panel2`、`WidgetNew` 这类临时名。
- 组件 props 应偏 display model，而不是 raw runtime snapshot 全量透传。
- 组件内可以做轻量 derived view state；复杂 derivation 下沉到 pure helper 或 entity display model。
- 大组件先按用户可见区域拆，再按数据/服务边界拆。

<a name="state-service-策略"></a>

## State / Service 策略
- WebSocket、hosted auth、storage、runtime loader、metrics、crypto、locale preference 属于 service/state module。
- service module 应优先暴露 factory 或小 public API，便于测试注入。
- Browser global 和 localStorage key 只能集中在 owning module 或 shared constants 中。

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
- 抽出的 pure helper 需要 narrow unit test。
- 抽出的 component 需要 Solid UI test 或被现有 entry UI test 覆盖到 stable DOM anchor。
- 从大测试文件抽 fixture/helper 时，行为断言必须留在原测试或迁到同名 test 文件。
- 测试选择器是合同；更名要同步测试、manual 或 automation helper。

<a id="canonical-and-generated-artifacts"></a>
## Generated Artifact 策略
- 手写 source truth 只在 `software_safe_src/**`、canonical HTML shell、build/finalize scripts 和 docs 中维护。
- `viewer.js` 由 Vite/finalize 生成后作为 canonical checked-in bundle。
- `dist/software_safe.js` 是 compat alias，不承载独立实现；compat claim evidence page 由 canonical claim fixture 生成。
- `dist/pixel-world-bridge/**` 由 finalize flow 生成或同步，不作为普通 JS module 手改。

<a id="dist-copy-contract"></a>
- Delivery copy helpers consume generated dist aliases; checkout-root compatibility copies are not inputs.

<a id="split-trigger-contract"></a>
## 拆分触发与现有审计

生产源码 1200 行、测试源码 1600 行是软阈值。对 touched files 依 PRD 选择收敛或豁免；责任混杂、facade 新职责、生成逻辑旁路与 canonical/compat 方向不明也需人工审查。豁免必须有 owner、reason、nextTrigger，不能用机械切片逃避职责治理。

现有 `test:frontend-structure` 先运行 alias fixture，再运行 `crates/oasis7_viewer/scripts/frontend-structure-audit.mjs`；后者已有阈值、债务 cap/失效记录、canonical/compat 与 generated-runtime 检查。dist 不存在时跳过 runtime 分支不代表构建通过。ESLint/Prettier 仍是候选，不新增或声称启用这些 gate。当前债务以配对 PRD 所指 audit registry 为准，静态审读不宣称已清零。

## 外部规范适配
- Feature-Sliced Design: 采纳 layer/slice/public API 思想，不照搬完整目录和术语。
- Solid docs: 采纳组件、props、JSX 的框架语义。
- Google HTML/CSS style guide: 采纳 shell/HTML/CSS 卫生原则。
- ESLint/Prettier: 作为后续 gate 候选，不在本次 docs-only 任务新增依赖。
- Atomic Design: 仅作为视觉系统词汇参考，不作为代码架构主轴。
- Airbnb JS/React: 可参考 JS/JSX 命名和 lint 思路，不作为 Solid 主规范。

<a id="风险控制"></a>
## 10. 风险与权衡
- 不用阈值制造大爆改；阈值只在 touched files 上触发收敛或豁免记录。
- 不把 checked-in generated bundle 当作普通 source file 审查。
- 不用机械切片替代真实职责边界。
- 不让视觉 IA 文档承担代码结构治理职责；本标准只管 source/module/test/artifact 边界。

## 11. 验证与证据

### 11.1 验证映射表

> **本表共用验证选择、evidence target 与未证明范围：** ① `V-S6` 表示按 `[S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)` 对 touched files 开展人工结构审查并选定对应 narrow tests；② **evidence target：** `同候选 diff、所选命令/结果与未执行项分别记录`；③ **未证明范围：** `静态审读及窄 fixture 不证明完整 UI、真实浏览器、Hosted 登录或发布`。

| 上游 requirement / professional acceptance（path#fragment） | 本设计条款（#anchor） | 独立义务与失败边界 | 准确验证方法、test/manual source 或 ID |
| --- | --- | --- | --- |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#结构分层) | [分层模型](#分层模型) | 核对 touched imports 方向、public API 与层级职责（行数审计不证语义分层） | [S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)（同表首 `V-S6`） |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#拆分触发条件) | [拆分触发](#split-trigger-contract) | 核对 1200/1600 行阈值、registry/cap 与非行数混杂触发项 | [S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)（同表首 `V-S6`；运行 `test:frontend-structure`） |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#可接受拆分模式) | [Facade 策略](#facade-策略) | 核对公开导出保持与 facade 无新增业务实现 | [S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)（同表首 `V-S6`；运行对应 `test:ui`/narrow tests） |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#html-jsx-js-职责) | [组件策略](#组件策略) | 核对组件 props、markup 与 domain derivation 分离 | [S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)（同表首 `V-S6`） |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#可接受拆分模式) | [State/Service 策略](#state-service-策略) | 核对 owning service、globals/keys 集中与 factory 注入边界 | [S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)（同表首 `V-S6`） |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#html-jsx-js-职责) | [Test 策略](#test-策略) | 比较抽取前后行为断言与 DOM anchor 消费者同步 | [S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)（同表首 `V-S6`） |
| [配对 PRD](viewer-frontend-structure-standard.prd.md#接口-数据) | [Generated Artifact](#canonical-and-generated-artifacts) | 核对 HTML/JS alias、claim 字段及 root alias 不存在 | [alias fixture](../../../crates/oasis7_viewer/scripts/viewer-compat-aliases.test.mjs) |
| [Build Truth 复制合同](viewer-web-build-truth.prd.md#43-script-and-bundle-contract) | [Dist Copy](#dist-copy-contract) | 核对复制产物保留 canonical/compat/CSS 与 manifest/archive | [copy fixture](../../../scripts/tests/copy-viewer-web-dist.test.sh) |
