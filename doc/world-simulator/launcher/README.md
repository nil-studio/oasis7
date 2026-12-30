# `world-simulator/launcher` 热点子域入口

更新时间: 2026-12-30

> **架构职责边界**：玩家唯一正式图形界面为 SolidJS Web `viewer`（`crates/oasis7_viewer`）。本子域承载**无头本地编排与启动器宿主入口**（`crates/oasis7_launcher_backend`：`oasis7_game_launcher` 与 `scripts/run-launcher-stack.sh`；旧独立 `oasis7_web_launcher` 二进制已随 `#10571` 退役），不维护独立的客户端启动器图形窗口。

## 从这里开始
- 想确认普通用户下载、安装和升级体验边界：先读 `../../product/player-entry-distribution/prd.md`；再读 `../prd.md`、[站点 PRD](../../site/prd.md) 与 [站点设计](../../site/design.md) 确认 Pages、Release 资产、专业实现和 blocker
- 想确认本地无头 launcher/playtest 如何启动、哪些路径是当前 operator 入口：先读 `../README.md`、本页专题和对应操作手册；活跃任务状态读 GitHub PR、实际 CI 与评审记录（Issue 按需）
- 想确认 hosted login、可试玩本地栈、provider preflight 或 trusted-local 启动口径：先读本页相关 PRD/design/manual，再按 PR、实际 CI 与评审记录（Issue 按需）进入最新任务证据
- 想确认反馈控制面代理（`/api/chain/feedback`）与诊断脱敏边界：先读 `game-client-launcher-feedback.prd.md`
- 想确认受控动作（配置、设置、反馈代理与链提交）的结果语义与恢复边界：先读 `game-client-launcher-cross-surface-action-parity.prd.md`；HTTP JSON control plane 与 GUI-agent 机器接口仍读 `game-client-launcher-control-plane-and-machine-interface.prd.md`
- 想确认 blockchain explorer 只读查询代理（`/api/chain/explorer/*`）与状态语义边界：先读 `game-client-launcher-blockchain-explorer.prd.md`；它不构成 mainnet、readiness、公开服务、结算或 validator 承诺
- 想确认配置草稿/已接受/运行态区分与受阻恢复语义：先读 [引导配置 PRD](game-client-launcher-guided-configuration-and-usability.prd.md) 与[配对设计](game-client-launcher-guided-configuration-and-usability.design.md#launcher-uiux-hierarchy)；链 observer 不推导玩家观察模式
- 想确认无头 launcher 与 chain runtime、execution world、stale session/recovery 的边界：先读 `game-client-launcher-runtime-session-continuity.prd.md`；HTTP 控制请求、结果和诊断表现再读 control-plane authority
- 想按准确文件名查找 launcher 专题文档：回到 `../prd.index.md`

## 入口分工
- Viewer 的默认可信 WS 目标来自 `--web-bind`，会话注册与 Runtime 在线探测仍使用独立的 `--live-bind`。
- Viewer 认证连接使用 launcher 注入的固定部署模式与 WS 目标；公开反代须配置 `OASIS7_VIEWER_PUBLIC_WS_URL` 的实际 WSS 地址，URL 的 `ws`/`addr` 参数只能匹配该目标。操作步骤见 [`hosted-player-access-operator-runbook.md`](../../p2p/blockchain/hosted-player-access-operator-runbook.md)。
- 当前页只承担 `launcher/` 子目录 landing page 职责，不复制完整长表。
- `../README.md` 是 world-simulator 模块级 landing page，负责跨 `viewer / launcher / llm / kernel / scenario / m4` 分流。
- Git、[PR](https://github.com/nil-studio/oasis7/pulls)、实际 CI 与评审记录承载 launcher 活跃任务、阻断和验证事实；[Issue](https://github.com/nil-studio/oasis7/issues) 按需跟踪；历史 `.pm/` 归档边界见 `.pm/README.md`。
- Viewer 本地依赖由各仓库自有 build/test wrapper 在实际执行前按需检查；缺失依赖时只执行一次 `npm --prefix crates/oasis7_viewer ci`，随后重新校验。依赖已就绪时不安装；安装失败会立即报错。CI 仍由显式 job 负责依赖准备，不在 CI 命令中隐藏安装。
- `../prd.index.md` 是 world-simulator 模块完整文件级索引，适合已知主题后按文件名查找。
- 本页只维护簇级入口；当某个专题退化为历史执行证据时，继续让它通过 `../prd.index.md` 可检索，而不是回到默认首读路径。

## 密度快照
- 当前 inventory 快照（2026-12-30，由 `./scripts/doc-inventory-report.sh` 复算）:
  - `doc/world-simulator/launcher/`: 13 份 Markdown（`normal`）
  - `doc/world-simulator/`: 113 份 Markdown（`normal`）
- 该子域当前已低于热点阈值（`SUBDIR_ALERT=80`、`MODULE_ALERT=200`）；本页继续保持簇级分流，避免恢复完整长表。

## 首读主题簇

### 1. 发布、分发与整体可用性
- 首读入口: `../../product/player-entry-distribution/prd.md`（玩家体验）；`../prd.md`、[站点 PRD](../../site/prd.md) 与 [站点设计](../../site/design.md)（Pages、Release 资产和专业实现）
- 适合问题:
  - launcher 是否已经能给更广泛用户使用
  - release/distribution 的当前阻断和验收边界是什么
  - broad-user distribution 与本地 playtest 入口如何区分

### 2. Web / native 控制面与设置
- 首读入口:
  - `game-client-launcher-control-plane-and-machine-interface.prd.md`
  - `game-client-launcher-cross-surface-action-parity.prd.md`
- 适合问题:
  - native 与 Web control plane 哪些能力要保持一致
  - Web console / settings / feedback 的当前 canonical 口径是什么
  - UI schema、required config 与 wasm time compat 相关问题从哪里下钻：控制表现读本簇两份 stable authority；runtime/session/WASM mechanics 转至下一簇的 successor

### 3. Blockchain explorer 与链上可见性
- 首读入口:
  - `game-client-launcher-blockchain-explorer.prd.md`
- 适合问题:
  - explorer 当前的概览、Blocks/Txs/Search/Address/Contracts/Assets/Mempool 入口和状态语义
  - native/Web 只读控制面、错误态或数据保留边界在哪里
  - 历史 public-chain / mainnet-grade 命名如何追溯，而不外推成发布或网络结论

### 4. Runtime / execution world 边界
- 首读入口:
  - `game-client-launcher-runtime-session-continuity.prd.md`
- 适合问题:
  - launcher 与 chain runtime 的职责边界在哪里
  - execution world 输出、session continuity、恢复与 stale world 处理如何收口
  - browser/WASM runtime compatibility、轮询或 lifecycle 细节应由哪个专业 authority 复核
  - 这类问题何时需要转给 runtime / QA 角色复核

### 5. 引导配置、feedback、transfer 与自引导体验
- 首读入口:
  - `game-client-launcher-guided-configuration-and-usability.prd.md`
  - `game-client-launcher-feedback.prd.md`
  - `game-client-launcher-cross-surface-action-parity.prd.md`
- 适合问题:
  - feedback entry/window/distributed submit 的职责怎么分
  - transfer 产品级 parity 的当前约束是什么
  - 语言/配置问题、blocked/observer 状态与响应式自引导应该从哪里开始

## 定向检索边界
- 已知准确文件名时，直接回 `../prd.index.md`。
- 如果问题涉及当前本地 launcher/playtest 操作口径，先读本页相关 PRD/design/manual 与 PR、实际 CI 与评审记录（Issue 按需），再决定是否进入某个历史专题。
- 如果问题需要判断 runtime 正确性、hosted auth、chain behavior 或 release readiness，本页只提供文档入口，结论必须回到对应专业角色和当前任务证据。
- 四组 2026-03 跨表面动作源三件套已由 `game-client-launcher-cross-surface-action-parity.prd.md` 收敛并删除；追溯仅使用 Git 与 GitHub PR、实际 CI 与评审记录（Issue 按需）。其余历史完成专题除非仍是当前 operator 入口，不再提升为默认首读路径。

## 维护约定
- 新增 launcher 专题后，若改变默认首读路径，应同步更新本页。
- 改变本地启动、hosted login、provider preflight、chain runtime 或 release/distribution 口径时，必须同步更新对应 PRD/design/manual，并在 GitHub PR、实际 CI 与评审记录（Issue 按需） 记录状态。
- 本页只维护簇级入口，不维护完整文件清单。
