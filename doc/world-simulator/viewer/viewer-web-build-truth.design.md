# Viewer Web Build Truth and Legacy Core Split 设计

- 对应需求文档: `doc/world-simulator/viewer/viewer-web-build-truth.prd.md`
- 未完成的 facade 拆分债务见 `viewer-frontend-structure-standard.prd.md#当前已登记的结构债务`；具体 task 状态由 GitHub task issue evidence 维护。

审计轮次: 1


Trace refs: O7-REQ-25030f5c-c246-4b72-b637-de9dc6b520ae, O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；上位关联要求：[REQ-ENTRY-PERFORMANCE-002 Web 构建单一产物真源与同版本资源一致](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-performance-002)、[REQ-ENTRY-MODE-001 主入口与兼容别名构建一致性](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001)。

## 2. 上游约束与相关角色

### 2.1 需求承接与分配表

> 表首默认（`§2.1 col[3]` 外部 owner / dependency）：同表首 `WBT-OWN` = `Viewer engineering；涉及行为时由 QA 按影响面选择验证。`。

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [配对 PRD][r1] | 保留 legacy_core 稳定 import/export 与初始化合同，主要实现按职责下沉；AC-1 保持部分完成。 | [本地条款][r2] | 同表首 `WBT-OWN` | 产品 N/A；reason: 此工程机制本身不新增玩家义务；scope: 本行源码结构或生成资产维护合同，不免除另有产品合同的 UI、模式与体验验收。 |
| [配对 PRD][r3] | 构建输出 `dist/viewer.js` 为唯一 canonical bundle，源码目录不跟踪生成 `viewer.js`；finalize 单写入 canonical 产物并擦除已退役 `software_safe*` 别名。 | [本地条款][r4] | 同表首 `WBT-OWN` | 产品 N/A；reason: 此工程机制本身不新增玩家义务；scope: 本行源码结构或生成资产维护合同，不免除另有产品合同的 UI、模式与体验验收。 |
| [配对 PRD][r5] | copy 仅使用源码 canonical HTML 与构建输出 `dist/viewer.js` 产出 canonical dist 并擦除陈旧 `software_safe*` 别名，不向源码根目录回写 bundle。 | [本地条款][r6] | 同表首 `WBT-OWN` | 产品 N/A；reason: 此工程机制本身不新增玩家义务；scope: 本行源码结构或生成资产维护合同，不免除另有产品合同的 UI、模式与体验验收。 |
| [配对 PRD][r5] | freshness 校验手写源码输入与构建输出 `dist/viewer.js`；stale rebuild 后保留 canonical 与 runtime 路径并拒绝陈旧 `software_safe*` 别名，失败显式报告。 | [本地条款][r7] | 同表首 `WBT-OWN` | 产品 N/A；reason: 此工程机制本身不新增玩家义务；scope: 本行源码结构或生成资产维护合同，不免除另有产品合同的 UI、模式与体验验收。 |

## 1. 目标与边界

收口源码输入→构建输出 canonical→compat 的产物来源并渐进拆分 legacy facade；不变更 UI、运行协议、WASM ABI 或 Hosted auth。此处分配 §4.1–4.3 的源码/产物工程合同（物理将 `crates/oasis7_viewer/viewer.js` 移出 Git 跟踪由 [#7324](https://github.com/nil-studio/oasis7/issues/7324) 执行）；配对 PRD §4.4 的 native/WASM graph、资源 fallback、unsupported action 以及 Chat 输入恢复义务继续有效，本设计的 alias/copy fixture 不声称覆盖这些行为要求，须由各 owning 专题与适用 build/feedback/UI 验收承接。

<a id="设计概览"></a>
## 3. 设计结构与概览
- 保留 `legacy_core.js` 作为稳定 facade import path，但将主要实现拆到 `software_safe_src/` 新子模块。
- `vite` / finalize 流在构建输出目录（`dist/` 或 `OASIS7_VIEWER_LOCAL_OUTPUT_ROOT`）产出 canonical `viewer.js`，并由 finalize 从 canonical inputs 生成 dist compat `software_safe.js` 与 evidence page；源码根目录不再跟踪或双写 `viewer.js`。
- `dist/pixel-world-bridge/` 继续由 finalize flow 统一生成；dist / bundle / freshness helper 全部基于构建输出 canonical 产物复制 compat alias，而不是反向复制。浏览器运行时仍以 served-dist 相对路径 `./pixel-world-bridge/` 加载。

## 模块拆分
- `legacy_core.js`
  - 目标：只负责组装导出面、调用子模块 factory、保留兼容入口。
  - 当前 AC-1 仍为部分完成：源码仍含 control、semantic command、DOM rendering 与 bootstrap；保留已有 facade 债务，不把此目标写成完成态。
- `software_safe_src/*_module.js`
  - 按 state/auth/gameplay/rendering 等职责拆分实现。
  - 允许使用 factory + dependency injection，避免 ESM 循环引用。

## 产物关系
- Canonical:
  - `viewer.html` 手写源码页面文件
  - `dist/viewer.js`（或隔离输出目录 `viewer.js`）构建输出 bundle（不纳入 Git 跟踪）
  - `dist/pixel-world-bridge/*` 生成 runtime
- Compat alias:
<a id="canonical-to-alias-generation"></a>
<a id="viewer-html-dist-compat"></a>
  - dist `software_safe.js`
  - 从 canonical 页面生成到 dist / bundle 的 `software_safe.html`
  - 从 canonical claim fixture 生成到 dist 的 `software_safe_first_agent_claim_evidence.html`

<a id="dist-copy-contract"></a>
## 脚本改造
- `vite.software-safe.config.mjs`
  - 在目标输出目录产出 canonical `viewer.js`
- `finalize-software-safe-build.mjs`
  - 将 canonical `viewer.html` 复制到目标 dist，并在其中生成 compat `software_safe.html`
  - 保留目标 dist 中的 canonical `viewer.js`，不再向源码根目录 `crates/oasis7_viewer/viewer.js` 双写副本
  - 在 dist 中生成 compat `software_safe.js` 与 claim evidence page；不在源码根目录保留 aliases
  - 继续生成 `dist/pixel-world-bridge/*`
- `copy-viewer-web-dist.sh` / `package-viewer-web-delivery.sh`
  - 从源码输入与目标 dist（含 canonical `viewer.js` 及 compat aliases）组装复制与发布产物
- `run-viewer-web.sh` / `build-game-launcher-bundle.sh`
  - 继续从 fresh dist 提供 canonical 页面和 compat URL
<a id="browser-rebuild-fallback"></a>
- `agent-browser-lib.sh`
  - stale-dist fallback 在 build + finalize 后直接消费目标 dist 中的 `viewer.js` 与 compat aliases
- `bundle-freshness-lib.sh`
  - 基于手写源码输入校验目标输出目录中的 canonical `viewer.js` 新鲜度

<a id="风险控制"></a>
## 10. 风险与权衡
- 先保留 facade import path，避免一次性改动 `main.jsx` / `pixel_world_host.jsx` / tests 的所有 import。
- compat alias 改成显式 wrapper，且取消源码根目录对生成 `viewer.js` 的 Git 入库跟踪，彻底消除手工忘记同步或巨型单行 bundle 冲突。
- 不在本轮修改 `viewer` / `software_safe` taxonomy，只收口生成产物和源码边界。

## 11. 验证与证据

### 11.1 验证映射表

> 表首默认（`§11.1 col[4]` evidence target；`col[5]` 未证明范围）：同表首 `WBT-EV` = `同候选 diff、所选命令/结果与未执行项分别记录。`；同表首 `WBT-GAP` = `静态审读及窄 fixture 不证明完整 UI、真实浏览器、Hosted 登录或发布。`。

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source or ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [配对 PRD][r1] | [本地条款][r2] | 保留 legacy_core 稳定 import/export 与初始化合同，主要实现按职责下沉；AC-1 保持部分完成。 | [S6 验证选择](../../../testing-manual.md#testing-s6-qa-receiver)；人工对照导出/调用者与职责边界，按受影响模块选择 test:ui；alias fixture 不证明 facade 已完成。 | 同表首 `WBT-EV` | 同表首 `WBT-GAP` |
| [配对 PRD][r3] | [本地条款][r4] | 构建输出 `dist/viewer.js` 为唯一 canonical bundle，源码目录不跟踪生成 `viewer.js`；finalize 单写入 canonical 产物并擦除已退役 `software_safe*` 别名。 | 运行 [alias fixture](../../../crates/oasis7_viewer/scripts/viewer-compat-aliases.test.mjs)：校验 canonical 产物保留、旧 `software_safe*`（含 `.gz`/`.br`）清理及源码根目录无生成副本。 | 同表首 `WBT-EV` | 同表首 `WBT-GAP` |
| [配对 PRD][r5] | [本地条款][r6] | copy 仅使用源码 canonical HTML 与构建输出 `dist/viewer.js` 产出 canonical dist 并擦除陈旧 `software_safe*` 别名，不向源码根目录回写 bundle。 | 运行 [copy fixture](../../../scripts/tests/copy-viewer-web-dist.test.sh)，核对 canonical 复制产物与旧别名拒绝。 | 同表首 `WBT-EV` | 同表首 `WBT-GAP` |
| [配对 PRD][r5] | [本地条款][r7] | freshness 校验手写源码输入与构建输出 `dist/viewer.js`；stale rebuild 后保留 canonical 与 runtime 路径并拒绝陈旧 `software_safe*` 别名，失败显式报告。 | 运行 [freshness fixture](../../../scripts/agent-browser-viewer-dist-freshness-test.sh)：stub npm rebuild、缺 bridge 重建、旧别名缺席、失败负例及输出 manifest。 | 同表首 `WBT-EV` | 同表首 `WBT-GAP` |

[r1]: viewer-web-build-truth.prd.md#41-legacy-core-split-boundary
[r2]: viewer-web-build-truth.design.md#模块拆分
[r3]: viewer-web-build-truth.prd.md#42-generated-artifact-single-source-of-truth
[r4]: viewer-web-build-truth.design.md#canonical-to-alias-generation
[r5]: viewer-web-build-truth.prd.md#43-script-and-bundle-contract
[r6]: viewer-web-build-truth.design.md#dist-copy-contract
[r7]: viewer-web-build-truth.design.md#browser-rebuild-fallback
