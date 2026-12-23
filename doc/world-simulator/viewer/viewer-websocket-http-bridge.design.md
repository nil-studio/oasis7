# Viewer WebSocket/HTTP Bridge 设计

- 对应需求文档: `doc/world-simulator/viewer/viewer-websocket-http-bridge.prd.md`
- 历史 bridge 实施与验证记录：GitHub task issue evidence。

## 1. 设计定位
定义 Web Viewer 通过 WebSocket 直连网关的协议、会话生命周期与错误恢复策略。

## 2. 设计结构
- 服务端层：`oasis7_service_gateway connect --web-bind 127.0.0.1:5011` 连接已认证的 World Service。Linux 受管本地世界另走 Stage S1 HTTPS。
- 协议层：WebSocket 和原生 TCP 监听分别进入同一进程的 Viewer 会话处理器。
- 客户端层：浏览器接入 WebSocket 客户端与错误状态呈现。

## 3. 关键接口 / 入口
- `--bind` / `--web-bind` 参数
- `ViewerRequest/ViewerResponse` JSON 协议
- WebSocket 地址配置与 UI 状态接口

## 4. 约束与边界
- 浏览器断连后释放该 WebSocket 会话。停止监听不保证已经建立的会话或在途操作全部排空。
- Web 端只承担 Viewer + 网关接入，不承担完整分布式节点职责。
- 协议错误必须显式反馈到 UI 状态。

## 5. 设计演进计划
- 先完成 Design 补齐与互链回写。
- 后续实现与验证以新建 GitHub-backed task、当前代码和本合同为准。


## 6. 目标、上游与当前结构边界

Owner：viewer_engineer；消费者为 Web Viewer、live TCP 服务与本地 launcher。本文维护 WebSocket 消息和原生 TCP 行协议的独立接入与连接回收，不改 Viewer 业务请求语义。原 wasm 客户端描述是历史接入阶段；当前 Web 状态消费者为 `software_safe_src/legacy_core.js`，不据此恢复旧 wasm UI。

### 2.1 需求承接与分配表

| 上游 requirement / product AC | 具体 obligation 与适用条件 | 本设计条款 | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [客户端独立交互与重连](../../product/agents-world-simulation/player-readable-world-stage.prd.md#req-agent-stage-004)；Trace refs: O7-REQ-ecbc5765-ec25-4bfe-9aaa-4bbdd0a3064a | 仅承接Web连接链路的请求/响应处理与刷新后会话释放；技术细则见[配对PRD传输规则](viewer-websocket-http-bridge.prd.md#2-bridge-传输协议) | [传输与会话释放](viewer-websocket-http-bridge.design.md#bridge-session) | runtime 拥有请求接受/世界效果；launcher 提供地址；qa_engineer 提供正式surface证据 | 本设计不能单独满足整个产品要求；原生容器、定位/对象检查、跨surface验收仍由相关设计与QA负责 |

<a id="bridge-session"></a>
## 7. 流程、状态与失败恢复

`oasis7_legacy_viewer_host/src/web_session.rs` 在 HTTP Upgrade 后将 WebSocket 消息直接交给进程内 Viewer 会话。输入按 UTF-8 消息补行界，复用请求分帧与大小检查；输出按完整 JSON 行发送文本消息，沿用本轮写入期限。网关不向 `--bind` 反向建立 TCP 连接。传输成功不能证明业务已接受或世界已执行。

Viewer TCP 入站（shared 服务与 `run_once()` 独占会话）同样按完整换行帧接收：`TimedOut`／`WouldBlock` 保留未完成的字节前缀，完整帧形成后才做 UTF-8／JSON 解码，不因 TCP 分片重建或丢弃命令。每帧 JSON payload 上限为 64 MiB（不含末尾 LF），与网关使用的 tungstenite 默认 WebSocket message 上限一致；追加到缓冲前检查累计长度，超限关闭连接。空缓冲 EOF 正常结束；带未完成帧的 EOF 作为截断错误关闭，不执行缺少 LF 的请求。该传输约束不改变业务授权或 Pause 的世界效果；回归须在观测到真实读取超时后续传半帧，验证 Pause 实际生效与后继帧仍可解析。

浏览器关闭或协议失败时结束对应会话，刷新后独立协商。Web 端口在启动时同步绑定，冲突应直接报错。原生监听退出后 Web 监听也停止接入，但已接受的连接由独立线程处理，停止接入不会等待这些线程全部结束。停机前应核对未决原件，不从断连或进程退出推断业务最终状态。

WebSocket 传输层不持久化世界状态，不创建重试队列，不在重连时自动重发业务动作。前端 error/close 必须可诊断；重新连上只证明传输恢复，世界状态须以重新收到的权威消息为准。

## 8. 部署、安全、容量与兼容

保留 `--bind`/`--web-bind` 区分及原JSON行协议；默认本地开发地址不是公开网关安全承诺。当前代码另有可选 game-read HTTP API，该入口的权限/作用域合同不由本WebSocket专题替代；不因标题含HTTP而将本设计扩展到全部HTTP路由。

并发连接、慢客户端和分片请求须分别验证；这里不承诺无限客户端数、跨断线exactly-once或高可用。错误分类与断连清理是兼容边界，会话退出后不得用“假在线”掩盖失败。

Live Runtime 的单次响应帧数默认预算须容纳完整的有界历史回放：最多 256 条 batch、512 条 challenge，加初始 snapshot、恢复元数据、metrics 三帧。该预算随历史保留上限统一推导，不能因正常世界运行累积到保留上限而关闭新浏览器连接。

单帧 16 MiB、单次 64 MiB 和写入 deadline 仍独立生效；显式配置的更小预算仍须拒绝超限输出，不静默截断历史或关闭资源限制。

## 11. 验证设计

### 11.1 验证映射表

| 上游 requirement | 本设计条款 | 独立 obligation 与适用条件 | 验证方法 / source / scenario / candidate | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [客户端独立交互与重连](../../product/agents-world-simulation/player-readable-world-stage.prd.md#req-agent-stage-004) | [传输与会话释放](viewer-websocket-http-bridge.design.md#bridge-session) | Web 请求不依赖原生 TCP 监听，断连后允许刷新重连 | [测试手册](../../../testing-manual.md#testing-web-ui-closed-loop-smoke)；执行 `cargo test -p oasis7_legacy_viewer_host --lib web_session`，再真实刷新Web页面；L2 无原生监听接入/分帧/并发/刷新，L4A真实Web重连；记录 source、TCP/WS绑定、runtime场景、客户端构建与浏览器；测试使用本地可用端口 | 实际PR/验证记录：会话测试输出和退出码；独立接入/分帧/并发/刷新样例；真实Web重连的state、console、截图与服务端会话日志 | Rust会话测试不代签真实Web错误显示或原生客户端；未覆盖公网安全、无限并发与跨断线exactly-once |

## 12. 决策、风险与未决范围

沿用行协议减少业务协议分叉，代价是不能把传输成功当作事务完成；背压/资源上限与公网安全仍需专项设计。当前仅静态核对源码与测试位置，没有运行socket或浏览器测试；历史bridge闭环证据仍按其原candidate解释，产品整体验收不由本表升级。
