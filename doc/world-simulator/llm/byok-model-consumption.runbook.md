# 浏览器 BYOK 模型消费与旧执行器退役手册

- 生命周期：`active`
- Owner role：`agent_engineer`
- 适用设计：[网页自带模型连接](self-supplied-model-connection.design.md)。
- 验收方法：[BYOK-01～08](../../testing/manual/self-supplied-model-connection.manual.md)。

## 当前交付边界

Launcher 已移除旧托管模型连接管理器。新进程没有连接表、凭证接收器、租约或托管执行线程。Browser BYOK 采用[网页自带模型连接](self-supplied-model-connection.design.md#des-byok-001)的浏览器直连路径。不要把旧 Key 导出到浏览器。

当前页面只管理本机 BYOK。停止保留本站当前账号的 Key，忘记另行删除该 Key。两者均不撤销供应商 Key、已发送的调用或已受理的世界操作。浏览器已删除旧托管面板、列表和写客户端，不导入旧连接、凭证或租约，也不能控制其他实例的进程。

## 启用前提与非敏感配置

新 Launcher 启动前必须移除环境变量 `OASIS7_AGENT_CLIENT_CONFIG`。即使值为空或配置文件写明禁用，只要设置了这个变量，Launcher 就会在启动世界前退出。浏览器 BYOK 仍有独立开关。

旧实例排空期间继续禁止请求体及 APM 采样、会话重放、凭证备份和 core dump。反向代理保留 HTTPS、精确公开 Origin、可信代理配置和实例亲和。旧实例重启后无法恢复内存凭证。

## 旧执行器退役的部署核验

部署方逐一记录仍可达的 Launcher 实例及其部署版本、实例或进程标识、时间和核验结果。仓库中的默认值只证明版本化配置。仍需核对每个实例实际生效的私有配置与 Browser BYOK 开关。记录布尔值与分类状态即可，凭证、私有路径及请求正文不进入证据。

1. 禁止新的浏览器执行，撤下所有旧客户端的执行流量。部署方逐实例停止接收新任务，核对全部会话和在途工作，排空旧执行器并停用自动重启。对已受理或结果未知的世界操作，保留原身份、授权及原请求索引，沿原件查询权威结果。停止进程不能将未知结果改判为失败。
2. 确认所有旧进程及其 cgroup 已退出，检查全部副本和流量入口，确保没有路由仍指向旧实例。完成排空与停用核验后再启用替换实例。单个响应、空列表或客户端无旧面板都无法证明全局排空。
3. 在每个替换实例及其实际访问入口核对同源、不使用缓存的 `GET /v1/agent-client/capabilities`。应返回 HTTP 200 和 `{"ok":true,"enabled":false,"authenticated":false,"executor_available":false,"reason":"deployment_unavailable","presets":[]}`，字段集合与各值必须完全一致，不得含 `legacy_execution_policy` 或其他额外字段。旧列表和写入口应返回 404，浏览器不再访问它们。
4. 只有取得明确停用证明且部署核验完成后才放行浏览器执行。`management_only`、缺字段、字段矛盾、非空预设、能力接口 404、探测失败或取消均阻断执行和重发。仍可在原授权范围内只读核对未决原件。回滚前停止浏览器活动代，禁止热切回旧进程或重新发送未知操作。

配置测试邮箱和 OTP 读取命令后，运行 `scripts/hosted-account-staging-smoke.sh`。脚本默认在两轮登录、登出及 Launcher 重启后核对禁用能力、列表与写入拒绝，并验证已撤销的会话。该检查只覆盖脚本启动的回环 Launcher，不需要模型 Key。部署方仍须逐实例核对旧进程和未决原件。

## 旧版本的限制和恢复参考

以下仅保留旧版本行为，供核对退役前的预算与原件。不得在现行环境按这些步骤启用旧服务、提交凭证或恢复连接。

先确认接收方和会话隐私，再提交推理 Key；输入随提交立即清空。保存不计模型调用，不自动 probe 或运行。每次显式检查最多执行两次固定、无世界副作用的请求：工具 echo 与原 call ID 结果往返；同一个 operation ID 不重新发送。出错或结果未知时，保留原检查身份，先刷新状态。新的检查需要明确操作，不能把旧失败变成透明重试。

预算在同一应用会话的所有连接间共享，换 Key/新建连接不清零。发送前原子预留调用次数及完整输入/输出上界；输入按编码字节数及固定 envelope 余量作保守 token 准入。未知、部分、溢出或自相矛盾的 usage 不按零返还；该限制不是供应商账户费用硬封顶。认证、余额、限流和兼容失败不自动充值、重试或改用公共 Key。

续期有版本 CAS、滑动期限及绝对期限，不能复活已过期连接。续期改变版本并保守终结旧版 pending 检查；网页在检查进行中不续期。管理版本用于网页 CAS；激活时冻结运行版本，正常续租不改变运行版本。

执行端在发送、接收结果及每个工具之前重新检查会话、运行版本、运行代、租约与绑定；新上下文准备前也检查。Stop 永久撤销当前运行代但保留尚有效凭证；Forget/退出/撤销/到期清除凭证。已经受理的世界作业依 Runtime 原合同，不由模型连接层回滚。

诊断 `input_limit` 时，先核对历史模式与实际编码大小。SessionModelProvider 自持结构化历史，同一 Context 的后续输入不得再次嵌入累计 transcript，工具结果仅沿原 supplier call ID 交付一次；新 Context 首轮仍需完整当前输入。完整候选请求的无副作用预检先于持久物理调用预留，纯本地拒绝不增加物理请求数或 unknown usage。已预留后的竞态/结果不明仍保守计入，不能据此退款。不得记录完整 prompt/Key 来排障。

目标恢复合同：必要输入真实超限时保持明确阻塞，保留 Context、运行身份、工具结果及原 operation；不自动 retry、新 slot、清空必要历史、扩大限额或重置预算。先查未知原件，独立确认 Stop；重启不能作为绕过容量或预算的恢复方式。修复重复编码后仍须重验当前授权与 fence，普通离线多轮通过不代签真实模型续玩。

在旧版本中，`SessionModelProvider` 的结构化 conversation 只保存在该适配器实例内；`NativeTaskRunner::run(self)` 消耗 runner/provider，Launcher 后续重新开始会构造新的 provider（`conversation: None`）。因此同一存活适配器的 input-limit/preflight 测试只证明实例内历史保持，不证明 runner 退出、Stop/重新开始后所需 conversation/工具历史可恢复。

跨此生命周期的必要历史恢复仍有实现与验证缺口，不能把重新开始当成容量恢复办法或宣称上述目标已全量满足。原世界 operation 的持久恢复与稳定 run 预算是独立合同，仍按下段执行；此缺口不意味着预算可绕过，也不允许暴露私有历史。

内置工业循环使用有限成功效果数和持久物理调用预算；同一设备和完整任务 fence 的稳定 run 身份用于恢复，重启不追加预算。未知原件先查原请求，不替换或重签原件。SDK 校验的 canonical `stale_base` 终结反馈可按既有合同进入新 slot；另在完整任务 fence 与当前执行许可仍有效、全部原件已扫描、原 prefix 已 committed 且无竞争 action/outcome、Context 严格过期时，可按[过期 Context 恢复合同](agent-game-client-boundary.design.md#des-agc-004)提交原身份 `context_expired`。只有该终止 outcome committed 后才取得新 Context，继续使用原 run 身份与剩余持久预算，且不计成功业务 turn。其他 aborted、Unknown/Pending、清理 Rejected、Stop、撤权或 fence 变化均不因此允许继续。

设备登记固定账号和 SDK 设备边界，不把启动时的活动任务永久缓存为权限。任务暂时停止、尚无有效目标或该设备只是备用执行器时，Launcher 仍可启动，但当前执行能力关闭。

任务/目标或执行器 fence 更新后，旧运行代继续失效；玩家须重新确认开始，由服务端读取当前签名任务视图并核对账号玩家归属，创建携带完整 fence 摘要的新代绑定，无需重启 Launcher。该摘要只由受控执行端生成，网页仅提交 Agent 引用；不能用新代复活旧输出或跳过仍占用设备的旧 worker。相同完整 fence 继续复用原 run 身份与预算；不同合法 fence 才形成新的 run 身份，历史原件仍保留。

回滚先关闭配置/重启受控进程，清除内存凭证并阻止新请求。不得恢复旧 Key、旧运行代或重放未知世界操作。

## 验证与未覆盖

当前能力路由、浏览器执行保护、本机模型管理与原件恢复的局部验证命令如下。

```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_launcher_backend --bin oasis7_game_launcher launcher_static_http_tests
npm --prefix crates/oasis7_viewer run test:ui -- software_safe_src/browser_legacy_run_guard.test.js software_safe_src/browser_byok_surface.test.jsx software_safe_src/browser_model_connection_panel.test.jsx software_safe_src/browser_game_session.test.js software_safe_src/browser_orthogonal_recovery.test.js
npm --prefix crates/oasis7_viewer run build:viewer
```

上述自动化仅验证所选组件与 HTTP 路由；Chrome 桌面/窄屏使用无价值 canary 和受控 UI fixture，不能代签真实供应商、生产部署、整段 TCP 登录流程或自主游戏。实际 source/CI、独立安全评审及每项结果由实现 PR 记录，未覆盖的 BYOK-04/08 不预填 PASS。

若浏览器提示原执行服务状态未确认，先复核部署与停用响应。未决结果按原世界操作核对，不从连接状态推断模型调用或目标是否成功。

停止后先核对原世界操作；若证实是容量或组合配置问题，由部署方在已确认的有限预算内修订配置并重新验证，不能以自动重试、切协议或默认提高预算恢复。

执行器重启后若尚未发生新的模型决策、原 operation 查询即失败，先检查 World Service 原结果及历史材料，不把它归因于模型能力或通过提高 token 上限解决。`HistoryUnavailable` 保留原身份和预算、阻塞新副作用；记录头存在不等于 snapshot／journal／proof 仍可用。宿主先恢复可验证材料，再按原任务／围栏继续核对，不能重置任务或用新世界代签原世界恢复。
