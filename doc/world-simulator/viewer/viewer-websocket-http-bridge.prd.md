# Viewer WebSocket/HTTP Bridge 设计文档

- 对应设计文档: `doc/world-simulator/viewer/viewer-websocket-http-bridge.design.md`
- 历史 bridge 实施与验证记录：GitHub task issue evidence。

审计轮次: 5

## 1. Executive Summary
- 为 `oasis7_viewer` 的 Web 端补齐在线连接能力，使浏览器可以通过 `oasis7_service_gateway connect` 观察认证世界的实时演化。`llm_bootstrap` 仅用于隔离的离线诊断。
- 在不破坏现有 TCP viewer 协议的前提下，增加一条浏览器可用的直连通道（WebSocket over HTTP Upgrade）。
- 建立最小在线闭环：`oasis7_service_gateway connect --web-bind 127.0.0.1:5011` 启动后，Web Viewer 能收到 `snapshot/event/metrics` 并可发送 `control/prompt_control`。
- 明确角色边界：Web 端是 Viewer + 网关接入客户端，不承担完整分布式节点职责。

## 2. User Experience & Functionality
- 范围内：
  - 独立网关在进程内处理 WebSocket 和原生 TCP 请求，不再为浏览器反向连接 TCP 服务。
  - `--no-web-bind` 关闭 Web 监听，保留原生 TCP。
  - `oasis7_viewer` 浏览器客户端通过 WebSocket 接收已授权数据，连接失败时显示原因。
  - 更新使用手册与闭环策略文档，补充 `llm_bootstrap + web` 命令。
- 范围外：
  - 不在本阶段新增浏览器端重型 E2E 套件（保持 agent-browser CLI 最小闭环）。
  - 不改造 Viewer 业务协议字段（沿用现有 `ViewerRequest/ViewerResponse` JSON 协议）。
  - 连接沿用既有会话和 World Service 鉴权，绑定本地地址本身不授予权限。
  - 不在浏览器端实现 `oasis7_node` 的完整分布式能力（gossip/replication/共识）。

## 3. AI System Requirements (If Applicable)
- N/A: 本专题不新增 AI 专属要求。

## 4. Technical Specifications

### 1) 服务端参数（`oasis7_service_gateway connect`）
- 新增：`--web-bind <addr>`
  - 例：`--web-bind 127.0.0.1:5011`
  - 含义：在同进程直接接受 WebSocket 会话。`--bind` 单独指定原生 TCP 监听地址。
- 现有：`--bind <addr>`
  - 例：`--bind 127.0.0.1:5023`

### 2) Bridge 传输协议
- 浏览器侧：WebSocket text frame，payload 为单条 `ViewerRequest`/`ViewerResponse` JSON。
- 原生客户端独立使用 TCP 行协议（每行一条 JSON）。
- 规则：
  - WebSocket 输入在进程内补行界后复用请求解析器。
  - 响应按完整 JSON 行去掉换行后作为文本消息发送。
  - 浏览器断开后回收该会话，刷新可重新接入。停止监听不保证所有会话和在途操作均已排空。

### 3) Web Viewer 连接约定
- Web 调试连接地址：`ws://127.0.0.1:5011`（可被 URL 参数覆盖）。
- URL 参数建议：`?ws=ws://127.0.0.1:5011`。
- 失败回退：连接错误时在 UI 状态区显示错误信息，可选择手动 offline。

## 5. Risks & Roadmap
- `WLB1`：文档建模（设计 + 项目管理 + 总项目入口）。
- `WLB2`：后端会话与 `oasis7_service_gateway connect --web-bind 127.0.0.1:5011` 落地。
- `WLB3`：web viewer wasm WebSocket 接入并通过 wasm 编译回归。
- `WLB4`：文档口径迁移 + Web 端闭环验证（agent-browser）+ 状态收口。

### Technical Risks
- 协议阻塞风险：慢客户端可能导致输出堆积。
  - 缓解：按会话限制输出预算和写入期限，连接断开时结束会话。
- 浏览器兼容风险：wasm 侧 WebSocket 错误处理不足会导致“假在线”。
  - 缓解：显式上报 `onerror/onclose` 到 `ViewerState.status`。
- 配置误用风险：`--bind` 与 `--web-bind` 混淆导致连错端口。
  - 缓解：手册给出固定推荐端口组合与一键命令。

## 6. Validation & Decision Record
- 当前 WebSocket 传输、断连清理和可见错误合同由本文及配对设计维护；历史实施与 Web 闭环证据由 GitHub task issue evidence 追溯。
