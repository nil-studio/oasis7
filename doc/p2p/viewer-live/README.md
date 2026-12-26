# viewer-live 文档入口

本目录记录 Launcher 管理的 Viewer 会话如何选择决策模式，以及各模式可以提供的验证证据。

## 从这里开始

- 想确认 LLM 默认、`--no-llm` 的 observer/debug 边界及 launcher 不可回退语义：先读 [`oasis7-viewer-live-decision-mode.prd.md`](oasis7-viewer-live-decision-mode.prd.md)。
- 想确认当前 Launcher 与会话组件的职责、允许参数与 legacy 参数拒绝语义：再读 [`doc/p2p/prd.md`](../prd.md) 的 Viewer 控制面边界。
- 想运行 Viewer、做 Web 回归或区分 formal gameplay 与 observer/debug：先读 [`doc/world-simulator/viewer/viewer-manual.manual.md`](../../world-simulator/viewer/viewer-manual.manual.md) 与 [`testing-manual.md`](../../../testing-manual.md)。
- 想按历史变更追溯：查阅 Git 与 GitHub task evidence；当前语义以 stable authority 为准。

## 阅读边界

- Launcher 和正式玩法要求可用的模型提供方。隔离测试中的 Script 模式仅验证观察和诊断行为。
- 当前行为真值由 `doc/p2p/prd.md`、Viewer 手册和测试手册共同维护。这里不复述 CLI 全量参数表或旧 release/node 控制面内容。

## 维护约定

修改 Launcher 或会话组件行为时，先更新模块 PRD 与现行 Viewer 手册；仅在需要保留可审计的专题变更记录时才新增本目录文档。目录与索引职责遵循 [`doc/engineering/doc-governance/doc-structure-standard.design.md`](../../engineering/doc-governance/doc-structure-standard.design.md)。
