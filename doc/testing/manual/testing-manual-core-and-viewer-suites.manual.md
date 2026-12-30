# 核心与 Viewer 测试套件（S0–S7）

本分册承接[仓库级测试手册](../../../testing-manual.md)中的 S0–S7（S6.5 技术核验仍见总手册）；命令与反引号中的仓库路径相对仓库根目录，保留原证据范围。S4/S4B 沿用既有独立分册。

<a id="core-viewer-suite-1"></a>
## S0：基础门禁套件（L0）
```bash
./scripts/doc-governance-check.sh
./scripts/check-script-executable-bits.sh
./scripts/tests/cargo-dev-lib.test.sh
# 可选真实跨路径缓存验证（需要 sccache 和本地已下载的 itoa）
./scripts/tests/cargo-dev-sccache.test.sh --real
# 真实增量 Clippy：源码 lint 与 clippy.toml 变化都必须重新生效
./scripts/tests/cargo-dev-sccache.test.sh --real-clippy
./scripts/check-rust-file-size.sh
env -u RUSTC_WRAPPER cargo fmt --all -- --check
```
- S0 是适用于任何改动的快速静态基线：不运行 Viewer/Bevy、wasm 或任何其他 target-specific 编译；这类验证必须按改动面进入 scoped required（例如 S5）。
- 本地日常迭代若只是为了更快得到开发反馈，默认把同类命令替换为 `./scripts/cargo-dev.sh check/test/run/build ...`；各 worktree 默认使用普通本地 `target/`，wrapper 不改变正式验收入口。但进入正式 required/full 验收、尤其是 deterministic wasm/release 相关链路时，仍以本手册列出的原始 cargo 命令为准。
- 本地脚本内的开发态 build/test/run 应通过 `scripts/cargo-dev-lib.sh` 使用本地 target 与开发 profile；正式验收脚本、release workflow、deterministic wasm、module release acceptance、hash/receipt evidence 仍不得被该 helper 隐式改写。
- `./scripts/check-rust-file-size.sh` 现同时校验超限基线、`touch-and-shrink` 和 `split_part/include!` 结构切片基线，不再只是“有没有新 >1200 文件”。
- 可选（按需执行 builtin wasm hash 校验）：
```bash
./scripts/sync-m1-builtin-wasm-artifacts.sh --check
./scripts/sync-m4-builtin-wasm-artifacts.sh --check
./scripts/sync-m5-builtin-wasm-artifacts.sh --check
```
- 本地策略（2026-03-08 起）：
  - 主 CI 仅允许 `--check`；生产发布清单写入与激活由发布节点链上流水完成。
  - 本地非 `--check` 仅允许显式维护清单（需设置 `OASIS7_WASM_SYNC_WRITE_ALLOW=local-dev`），不属于生产发布路径。
  - `CI=true` 不再作为生产发布写入/激活授权条件；CI 产物仅用于开发回归和可审计对账证据。

<a id="core-viewer-suite-2"></a>
## S0.5：本地提交 commit baseline（L0 + 轻量 support/viewer）
```bash
./scripts/ci-tests.sh commit
```
- 覆盖重点：
  - 文档治理、release 关键脚本执行位等 `baseline` 治理/契约检查；不含 `rust_baseline` 的 Rust 文件体量和 fmt 检查
  - `oasis7_consensus` / `oasis7_distfs` 轻量 support crate
  - Viewer feedback contract regression
- 边界：
  - 普通 `pre-commit` 是静默 no-op；这一层仅由操作者显式运行，不是自动提交门禁。
  - 这一层不包含 `oasis7_required_packages` 核心拆包测试（即 `./scripts/ci-tests.sh required --group oasis7_required`）。
  - 这一层也不包含 `cargo test -p pixel_world_bridge --lib` 与 `cargo check -p pixel_world_bridge --target wasm32-unknown-unknown`；若改动命中 `pixel_world_bridge` 或真实 bridge Rust/wasm 构建链路，显式执行 S5。

<a id="core-viewer-suite-3"></a>
## S1：核心 required 套件（L1）
```bash
./scripts/ci-tests.sh required
```

先用适用局部验证获得反馈，再核对 GitHub 当前版本的真实 required-gate 结果；S1 是显式本地诊断命令。
- 覆盖重点：
  - runtime/simulator 大量单元与集成测试
  - Launcher 会话参数解析与模式测试（`cargo test -p oasis7_runtime_host --lib session_worker::`）
  - viewer offline integration（`oasis7_runtime_host` `viewer_offline_integration`）
  - 分布式基础子系统（轻量）：`oasis7_consensus`、`oasis7_distfs`
  - release 关键脚本执行位前置校验，避免只在 `release-gate-web` / `package-native` runner 上才暴露 `Permission denied`
  - full support-crate shard 覆盖 `pixel_world_bridge` lib tests；受影响时，`workspace_support` 还运行 agent API wire-contract 集成测试、agent harness 单元测试及两 crate 的 strict Clippy。目标特定 wasm/build 检查仍按 S5 scoped required 触发。
  - 适用场景：PR/CI required gate，以及本地 landing 前需要显式补跑 `oasis7_required_packages` `--tests` required shard 的改动

<a id="core-viewer-suite-4"></a>
## S2：核心 full 套件（L1 + L2）
```bash
./scripts/ci-tests.sh full
```
- 相对 S1 增量：
  - `test_tier_full`
  - `wasmtime` 路径
  - `viewer_live_integration`（归属 `oasis7_runtime_host`，含迁入的全部 19 个 `ViewerRuntimeLiveServer` 会话与恢复套件）
  - `oasis7_node --lib`、`oasis7_net --lib`
  - `oasis7_net` 的 `libp2p` 路径
  - `llm-baseline-fixture-smoke`（基线加载与离线治理续跑断言）

<a id="core-viewer-suite-5"></a>
## S3：应用主链定向套件（L1 + L2）
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required tests:: -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --lib --features test_tier_required tests:: -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime_host --lib --features test_tier_required viewer::runtime_live:: -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime_host --lib web_session -- --nocapture
```
- 电价/市场机制定向回归（required/full）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --lib --features test_tier_required tests::power::power_buy_zero_price_ -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --lib --features test_tier_required tests::power::power_order_ -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --lib --features test_tier_full tests::power:: -- --nocapture
```
- 主链 Token / NodePoints 桥接定向回归（required/full）：
```bash
./scripts/main-token-regression.sh required
./scripts/main-token-regression.sh full
```
- 修改定向脚本时，PR 的 `workflow-governance` 选中候选脚本的轻量合同测试，确认选择真实 Runtime 包与筛选路径，并拒绝零用例或 Cargo 失败；普通 Rust 分片的用例通过不代替这个入口测试。自然与手动候选 full 共用 `full-extended`，直接调用 `main-token-regression.sh full`，要求五次实际选择都非空且通过；无关 PR 不额外运行这五次 Cargo 命令。
- 当前运行与审计权威：`doc/p2p/token/mainchain-token-allocation-mechanism.prd.md`。
- 用途：
  - 按实际测试归属快速定位 Runtime、Simulator 或 Viewer 回归；`oasis7` 命令保留应用层 Simulator 适配测试，不能代替 `oasis7_simulator` 的内核用例。不必每次跑全套 full。定向验收应核对选中的用例及实际执行数；零匹配不算通过。

<a id="s4b：governance-registry-drill（l4-前置-l4）"></a>
<a id="governed-validator-admission-authentication-controlled-profile-v2"></a>
<a id="动态集合-noderuntime-bft-v2-工程路径"></a>
<a id="本地-cas-retention-与-gc-协调"></a>
<a id="core-viewer-suite-6"></a>
## S4：分布式子系统套件（L3）

S4 分布式子系统套件正文已按 #6507 拆分至分册 [`doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md`](../../../doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md)，不改变既有命令与验收边界。

<a id="core-viewer-suite-7"></a>
## S4B：Governance Registry Drill（分册入口）

S4B Governance Registry Drill 正文已按 #6507 拆分至分册 [`doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md`](../../../doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md)，不改变既有命令与验收边界。

<a id="core-viewer-suite-8"></a>
## S5：Pixel World Bridge（Bevy）单测与 wasm 编译套件（L4A 前置）
```bash
env -u RUSTC_WRAPPER cargo test -p pixel_world_bridge --lib
env -u RUSTC_WRAPPER cargo check -p pixel_world_bridge --target wasm32-unknown-unknown
```
- 说明：
  - `pixel_world_bridge` 是当前 Bevy/WebGL2 pixel-world 目标；`oasis7_viewer` 是其 JS/HTML bundle 消费方，不是 Rust Viewer/Bevy crate；
  - 这是 Viewer/Bevy 或 pixel-world wasm build 改动的 scoped required 稳定性筛网，并且是 UI 闭环前的稳定性前置；
  - raster、真实浏览器与性能证据不由本套件替代，按 S6 的 JS-browser / JS-full 升级。

<a id="testing-s6-qa-receiver"></a>
<a id="testing-web-ui-closed-loop-smoke"></a>

<a id="core-viewer-suite-9"></a>
## S6：Web UI 闭环 smoke 套件（L4A）
- JS-required（结构/反馈/Vitest/freshness/build）：触达 `crates/oasis7_viewer/**` 的 source、生成物边界或 bundle 时，执行 `npm --prefix crates/oasis7_viewer run test:frontend-structure`（已接入 L0–L3 层边界门禁 `crates/oasis7_viewer/scripts/viewer-layer-boundary-audit.mjs`（`KNOWN_LAYER_DEBT = Object.freeze([])`）与 JSX A11y 审计 `crates/oasis7_viewer/scripts/viewer-a11y-contract-audit.mjs`）、`npm --prefix crates/oasis7_viewer run test:feedback-contract`、`npm --prefix crates/oasis7_viewer run test:ui`、`./scripts/agent-browser-viewer-dist-freshness-test.sh` 与 `./scripts/build-viewer-software-safe.sh`。
- JS-browser（真实浏览器）：WASM bundle ready 后，以真实 browser 验证关键交互、console、desktop 与 narrow viewport；任何 player-visible 改动必须通过此层，不能只以 JS-required 替代。
- JS-full（release/risk-triggered）：跨模式、恢复路径、长运行与性能验证；发布或风险触发时执行，包含适用的 raster/browser/performance 证据。
- 受控浏览器功能回归使用显式 `fixture-functional` profile，用真实组件/状态处理复现响应时序；统一 runner 已覆盖 BFR-P01–P07 并接入 `viewer_js_required` 选测，详见[受控浏览器合同](../../../doc/testing/manual/web-ui-playwright-closure-manual.design.md#browser-functional-fixture-contract)与下方[实施核验](#browser-functional-regression-validation)。其合成依赖结论与真实栈/正式 S6 分开记录。
- S6 详细执行步骤、agent-browser 命令、发布门禁与补充约定已拆分到：
  - `doc/testing/manual/web-ui-agent-browser-closure-manual.manual.md`
  - `doc/testing/manual/web-ui-playwright-closure-manual.manual.md`（Playwright 实跑系列入口，管理真实本地栈 + 真实 UI 操作流程矩阵）
  - `doc/testing/manual/web-ui-agent-browser-closure-manual.prd.md`（需求边界/成功标准）
  - `doc/testing/manual/model-visual-review-sop-2026-05-29.manual.md`（截图加模型视觉评审，用于替代 routine 人工视觉 review）
  - `doc/testing/launcher/launcher-manual-test-checklist-2026-03-10.prd.md`（发布前人工体验与异常恢复检查清单）
- 本手册仅保留分层与触发矩阵，执行时按上述文档操作。
- S6 的跨层结果按 [QA receiver tier boundary](../../../doc/testing/prd.md#qa-infrastructure-tier-boundaries) 记录。截图、console 与 `__AW_TEST__` 只构成 surface observation；提交/receipt/root 与 world effect 仍须用同候选权威 source/journal/API oracle 核对。`test_tier_full` 还需要真实 provider-backed Agent parity 与 external headed desktop+narrow evidence，未执行的 PWT 计划项保持 planned。
- S6 选择器：
  - UI 结构 / 文案 / DOM anchor：优先 `npm --prefix crates/oasis7_viewer run test:ui` 或对应 contract test。
  - 可见视觉 / 布局 / 遮挡 / 响应式：先采 desktop/mobile 截图，再执行模型视觉评审卡。
  - formal player surface 可用性：执行 headed/browser S6，证据必须包含截图、console、关键状态与操作结果。
  - playability claim：S6 只能作为 `L4A` 前置；继续游玩倾向需升级到 `L4A/L4B/L5` 对应证据。
- 模式总口径（`PRD-CORE-009`）：
  - `viewer` 是技术预览唯一玩家主验收面；`pure_api` 保留为协议 L1–L3 回归与实验性扩展，旧兼容入口不代签。
  - `pure_api` 的适用 L1–L3 live 协议回归需要 active LLM access；禁用 LLM 后只能做 blocked/observer-debug 诊断，任何协议 PASS 均不代签 Viewer L4/L5 玩家主验收。
  - `player_parity` / `headless_agent` 是 agent provider 的 execution lane；当前 Local Provider provider-backed 主口径必须写成 `agent_decision_source=provider_backed + agent_provider_backend=provider_local_bridge + agent_provider_contract=worldsim_provider_v1 + agent_provider_transport=loopback_http`，远程托管 bridge 则必须显式写成 `agent_provider_transport=remote_https`。这些字段都不构成额外玩家访问模式。仅做本地 plumbing / UI 闭环时可使用 `provider_local_mock` deterministic loopback bridge；它不调用 LLM、不计费、不限额，但不能替代真实 LLM / parity / release playability evidence。
  - repo-owned `remote_https` 参考装配当前采用 `oasis7_provider_local_bridge` + 显式配置的 Provider CLI + `nginx` HTTPS 反代；操作步骤见 `doc/world-runtime/runtime/provider-remote-https-bridge-operator-runbook.md`。
  - 任何 QA / release / playability 结论都应先标明玩家访问模式，再补充 execution lane；不得把 `headless_agent` 直接当成“第三种入口”。
- Launcher 会话与 Viewer 页面：默认使用 `agent-browser` 驱动页面与采集证据；当 `renderMode=viewer`且带 viewer auth bootstrap 时，允许继续验证选中 Agent 的最小 `prompt/chat` 闭环。
- 需要验证真实玩家输入流程、真实 provider、真实本地栈的一整条 Playwright 闭环时，进入 `doc/testing/manual/web-ui-playwright-closure-manual.manual.md`。当前首个用例是 `PWT-001 Real Agent Chat`：`./scripts/viewer-real-agent-chat-regression.sh --url "$GAME_URL"` 使用已接入已授权 World Service 和真实 Provider 桥的 Viewer、打开 Viewer、通过可见 UI 聊天输入框和发送按钮发消息、等待真实 Agent 回复，并断言不含 mock 标记；后续所有 Playwright 实跑用例按该手册的 `PWT-###` 矩阵扩展。
- 若只需要回归 canonical Viewer 纯实时最小闭环（加载 -> 连接 -> 选择目标 -> 实时事件/语义摘要可见，且页面不再暴露回放控件），优先执行 `./scripts/viewer-software-safe-step-regression.sh`；该脚本不再主动调用 `__AW_TEST__.sendControl('step')`，而是等待 `logicalTime/eventSeq` 自然增长；若当前 runtime 被 `llm_required` 等 gameplay blocker 卡住，则要求页面显式暴露 blocker；只记录诊断结果，不能以手动步进补足真实推进证据。
- 历史轻量 tooling fixture 预检脚本 `viewer-software-safe-step-regression-smoke` 已随 #7446 移除，当前不再作为可运行入口（该免 Runtime 轻量夹具范围当前未覆盖）；现存 `./scripts/viewer-software-safe-step-regression.sh` 依赖真实 Runtime，不得当作等价轻量夹具，浏览器端回归、状态与产物契约要求仍保留。
- 若需要把 canonical Viewer 的 prompt/chat/rollback/message-flow 做成独立 QA smoke，优先执行 `./scripts/viewer-software-safe-chat-regression.sh`；当脚本自举 source stack 并自动启用 `OASIS7_RUNTIME_AGENT_CHAT_ECHO=1` 时，若 QA echo 没有在 `chat ack` 后、无额外 `step/play` 的同一轮交互里进入消息流，会直接判为阻断失败；外部 URL 场景仍默认把 `agent_spoke` 缺失记为可追溯 warning，显式加 `--require-agent-spoke` 时再升级为阻断失败。
- Viewer 浏览器测试（`__AW_TEST__`、visual fixture 或性能快照注入）先执行 `npm --prefix crates/oasis7_viewer run build:viewer:visual-test`；本地测试启动器默认使用其生成的 `.viewer-test-dist` 构建输出目录（不入库）。Live 测试由 Launcher 注入可信 WS 配置；外部 URL 必须来自显式授权的测试部署。

- 若用户反馈“Viewer 发卡 / 掉帧”，优先执行 `./scripts/viewer-performance-probe.sh --profile smoke --min-fps 55 --max-frame-p95-ms 20 --max-long-task-count 0`。该链路使用 `crates/oasis7_viewer/scripts/viewer-performance-probe.mjs` + `agent-browser` 直接采集 `requestAnimationFrame` frame timings / FPS、`PerformanceObserver` long tasks（浏览器支持时）、navigation DOM readiness、DOM 规模与截图，并输出 `output/playwright/viewer-performance/<run-id>/summary.json` 与 `summary.md`。
- 若改动只触达 Viewer feedback 语义映射而不需要浏览器自举，优先执行 `npm --prefix crates/oasis7_viewer run test:feedback-contract`；该 deterministic contract regression 已纳入 `./scripts/ci-tests.sh required`。
- 若改动触达 `crates/oasis7_viewer/software_safe_src/**` 的结构、Prompt/Chat surface、主入口锚点或移动端分区导航，优先执行 `npm --prefix crates/oasis7_viewer run test:ui`；这套 Vitest + `@solidjs/testing-library` 回归用于验证 repo-owned `World / Targets / Command` 锚点、`Runtime Diagnostics` 降级面、`Agent Chat` 与 `Prompt Overrides` 的 DOM 可达性，不替代 S6 headed browser 证据。
- 只要改动触达可视化相关代码、样式、资源或可见输出，S6 截图采证后默认执行模型视觉评审；典型触发面包括 UI component / DOM / CSS / layout / responsive / canvas / WebGL / pixel-world renderer / visual DTO 映射 / screenshot fixture / 图片资产 / 可见状态文案。`verdict=pass` 且 `confidence=high` 可替代 routine 人工视觉 review；`verdict=watch/block/human_escalation`、`confidence=medium/low` 或对外 claim 影响必须升级人类 owner；首次 `watch` 即升级，不等待第二轮。各组合及证据要求统一按[视觉评审判定表](../../../doc/testing/manual/model-visual-review-sop-2026-05-29.manual.md#visual-review-decision-contract)执行。输出格式使用 `doc/testing/templates/model-visual-review-card-template.md`；只有明确不影响任何可见 surface 的改动才能豁免，并需在任务日志或 PR evidence 写明理由。
- 若需要稳定触发一条标准 `AgentSpoke` 供消息流验收，在 source runtime 启动前显式设置 `OASIS7_RUNTIME_AGENT_CHAT_ECHO=1`；该开关仅用于 Viewer / QA 测试态，默认产品路径必须保持关闭。
- 若 Viewer 页面长期停在 `connecting` 且 `logicalTime=0`，显式测试产物可查看 `window.__AW_TEST__.getState().lastError`；release 使用可见错误和 console 证据，不等待测试 API。命中 `copy_deferred_lighting_id_pipeline` / `CONTEXT_LOST_WEBGL` 等 fatal 时，按图形环境门禁失败处理，不进入玩法结论。
<a id="testing-software-renderer-scope"></a>

- `headed` 不是充分条件：若 `browser_env.json` / WebGL renderer 显示 `SwiftShader` 或其他 software renderer，先核对实际 `renderMode`；仅在显式测试产物中通过 `window.__AW_TEST__.getState().renderMode` 读取，release 使用可见入口与诊断证据。
  - 仅当实际 `renderMode=viewer` 时：允许继续做最小 DOM 闭环验证（连接、选择目标、自然实时推进；若运行态被 blocker 卡住，则要求 blocker 文案显式可见）。同时保留实际 renderer 与目标范围；不据此证明 Bevy/WASM/GPU 场景渲染、完整 S6、producer 试玩或发布可玩性。
  - `renderMode` 不是 canonical `viewer`：仍按图形环境阻断处理；默认先使用 `--use-angle=gl,--ignore-gpu-blocklist` 固定硬件路径。
- **原 lane 有限继续、另开调试、实际切换 lane 分别记账**：允许的软件 DOM 采样只收窄本次观察范围，保持原访问模式、身份与 execution lane。若另开受控调试会话，原尝试及其 blocker 保留，新会话按其实际配置和证据单独记录；若确需改变访问模式或 execution lane，须在既有授权范围内显式操作，记录能力/玩家可见差异、实际配置和新证据归属。`fallback_reason` 只是诊断，不授予切换权限，也不允许自动降到 trusted-local 或把 `headless_agent` 增强样本重标为 `player_parity`。
- 启动器栈与 Web 闭环分流（原 `oasis7_web_launcher` 及 `/api/gui-agent/*` 已随 `#10571` 退役）：本地栈通过 `oasis7_game_launcher` / `scripts/run-launcher-stack.sh` 编排，再用 Viewer Web 页面做状态与字段校验；Canvas 直点仅作补充。若目标是 `L4A synthetic`，优先走 harness / Web UI 闭环；若目标是 `L4B embodied-agent`，按本手册 L4B 的 release 正式 UI、实际 Hosted 会话和当前尝试结果合同执行，验收见 [L4-C01..06](testing-manual-local-and-selection.manual.md#l4-toolchain-validation)。旧 `run-playability-l4b-agent.sh` 仍有上述实现差距，不能因自动生成 summary 就判定 L4B 完成。内部人类 spot-check 可用 `./scripts/run-producer-playtest.sh --open-headed`，结果写进 `optional-internal-human-corroboration.md` 或等价正式卡片，作为 `L4B` 校准附录；如需手动控制 bundle，再使用 `<bundle>/run-game.sh` 或 `./scripts/run-launcher-stack.sh --bundle-dir <bundle>` 启动。
- agent / QA 在当前 worktree 启动隔离回归栈前，先配置已授权的 World Service 或预置 managed world，再执行 `./scripts/worktree-harness.sh up`，然后通过 `./scripts/worktree-harness.sh url` / `status --json` / `logs` 获取 URL 与状态；`run-launcher-stack.sh` 继续作为该 harness 的底层启动器，不应再被当作并行 worktree 回归的顶层主入口。
- 不要把 Viewer 页面专用的 `agent-browser` 操作步骤直接套用到 launcher 控制面动作执行上。
- 涉及 `Explorer / Transfer` 的闭环时，先准备可观测数据，再执行查询与字段断言；不得只以“页面打开了/接口返回 200”判定通过。
- 防误用约束：
  - `scripts/run-game-test-ab.sh` 仅用于自动化回归哨兵（TTFC/命中率/无进展窗口）；推荐与 `--bundle-dir <bundle>` 搭配做产物态 smoke，但仍不等价于“真实玩家长玩评测”。
  - `run-game-test-ab.sh --headless` 若命中 `SwiftShader` / software renderer，核对实际目标 surface 与 `renderMode`；确认 canonical `viewer` DOM 路径可用时，只继续该最小闭环。目标若为 Bevy/WASM/WebGL 场景层或真实 GPU 性能，则保留环境阻断与缺失范围，软件 DOM 通过不能填成 GPU/full/release/producer 通过。`connectionStatus=connecting` 本身不能区分图形、构建与 gameplay 失败；Viewer Web 默认继续使用 headed 模式。
  - 发布前若只要求 agent 可执行闭环，至少补齐 `L4B` agent 试玩与卡片填写；若要对“真实人类是否想继续玩”下结论，必须进入 `L5` 的真人 / 受控线上样本，内部真人试玩只能作为 `L4B` 的可选校准。
- 若改动影响前期工业引导（`首个制成品 / 停机恢复 / 首座工厂单元`），必须补跑 `doc/testing/playability/topics/industrial-onboarding-required-tier-cards-2026-03-15.md` 中对应卡片，并把结论回写正式 playability 卡。
  - 对外样张链路需使用 strict 语义门禁，不得以 `off` / `soft` 结果作为发布判定证据。
- 若需要为 `#46 PostOnboarding` 补无 UI / 非浏览器验证，执行 `./scripts/viewer-post-onboarding-headless-smoke.sh`。
  - 该脚本只验证 live TCP 协议、快照推进、控制完成 ack 与 runtime event feed；不替代 headed Web/UI 截图复核。
- 若需要直接以纯 API 客户端操作 live 会话，可使用 `cargo run -q -p oasis7_client_cli --bin oasis7_pure_api_client -- ...`。
  - 该链路属于 `pure_api` 玩家访问模式；若同时牵涉 Local Provider provider-backed 路径，应额外标注 `agent_decision_source + agent_provider_backend/contract/transport` 与实际 execution lane。
  - 推荐最小链路：
```bash
cargo run -q -p oasis7_client_cli --bin oasis7_pure_api_client -- --addr 127.0.0.1:5023 snapshot --player-gameplay-only
cargo run -q -p oasis7_client_cli --bin oasis7_pure_api_client -- --addr 127.0.0.1:5023 step --count 8 --events
cargo run -q -p oasis7_client_cli --bin oasis7_pure_api_client -- keygen
cargo run -q -p oasis7_client_cli --bin oasis7_pure_api_client -- --addr 127.0.0.1:5023 reconnect-sync --player-id player-1 --with-snapshot
```
  - chain-linked Viewer 的 `chat` 会协商 `canonical_agent_chat_v1`，在同一连接用非空 owner public key 恢复**已注册**会话，再本地签名 owner ReadView 并校验原请求、world/branch/generation 和当前替换目标。首次注册仍须合法执行 `register-session`；Hosted identity 仍须有效 registration grant，CLI 不创建 owner claim 或 grant；canonical owner 身份须已经由合法 canonical 注册建立，Viewer register-session 不能代替它。
  - canonical chat 只把匹配原 nonce、agent、player、intent sequence/tick 的 committed ACK 当作完成；pending、unknown、provider 回复和无关后台错误都不是 chain commit。legacy 非 chain chat 继续等待 AgentSpoke 或请求错误。
  - canonical 请求发送前保存在持久用户状态目录下的独立私密目录（0700）中的 pending 文件（0600，文件与目录 fsync，不含私钥）；默认使用绝对路径 `XDG_STATE_HOME/oasis7/canonical-chat`，未设置时使用绝对路径 `HOME/.local/state/oasis7/canonical-chat`，没有可用持久路径时拒绝发送，不回退系统临时目录，不修改共享 HOME/state base 的权限；检查已有祖先路径分量，拒绝符号链接、外国所有者和不安全可写父目录，可信 root 所有的 sticky 临时父目录可容纳隔离测试的 owner 私密目录（此分量检查不声明消除目录替换竞态）；断连、超时或拒绝会输出文件路径。沿用原 `--addr`，使用 `chat-retry --signed-request-file <path>` 恢复同一请求。它校验原签名和保存的 endpoint/full WorldIdentity，并只查询 context 以核对原 genesis，不刷新或重签 authority/nonce；committed ACK 后仍保留 pending 文件，直到请求的 snapshot 后续步骤和 JSON 输出写入/flush 全部成功才删除；后续步骤或输出失败会明确报告已提交并保留路径，可用同一原请求查询/重试，不能据此重新生成 nonce。旧 fence 被撤销或 reorg 后拒绝时，保留文件供核查，由 owner 明确选择新 intent，不能自动重签绕过。
  - pending 文件和 owner read 输出含私密目标文字，请只由 owner 保存/读取。CLI 信任所配置的 Viewer TCP endpoint，由 Viewer 验证 WorldService 服务签名；这不是传输加密保证。私密 pending 文件权限验证目前支持 Unix；其他平台 canonical 路径拒绝发送，legacy 路径保持可用。
  - 若要覆盖 legacy 非 chain runtime 的 `agent_chat` / `prompt_control`，需先 `keygen`，再携带 `--player-id` 与 `--private-key-hex` 走签名请求；在这些非 chain runtime 路径中，只要 LLM 不可用，`gameplay_action / agent_chat / prompt_control` 会直接返回 `llm_mode_required` 或 `llm_init_failed`，而 `step / play` 会返回 `ControlCompletionAck { status: Blocked, error_code, error_message }`。
- 若需要执行 pure API required/full 回归，优先运行 `./scripts/oasis7-pure-api-parity-smoke.sh`。
  - 该回归仅验证 `pure_api` 在 active LLM access 下的适用 L1–L3 协议动作、`snapshot.player_gameplay` 与恢复事实，不等同于 Local Provider `headless_agent` 回归，也不构成技术预览期独立的 L4/L5 玩家可玩性结论；同候选玩家主验收只接受 Viewer 的独立运行证据。
  - required-tier 推荐 bundle 口径：
```bash
./scripts/build-game-launcher-bundle.sh --out-dir output/release/game-launcher-local
./scripts/oasis7-pure-api-parity-smoke.sh --tier required --bundle-dir output/release/game-launcher-local --with-llm
```
  - full-tier 抽样：
```bash
./scripts/oasis7-pure-api-parity-smoke.sh --tier full --bundle-dir output/release/game-launcher-local --with-llm
```
  - 结果说明：
    当前脚本已覆盖 `player_gameplay`、正式 `gameplay_action` 推进、`reconnect-sync --with-snapshot` 恢复，以及 `FirstSessionLoop -> PostOnboarding -> establish_first_capability|stabilize_first_line_after_output|choose_midloop_path` 的 required/full 收口路径。
    `parity_verified` 当前以 `doc/testing/evidence/pure-api-shared-player-gameplay-parity-2026-04-28.md` 为准；旧 `doc/testing/evidence/pure-api-parity-validation-2026-03-19.md` 只保留历史输入，不再作为 no-LLM 正式可玩性的现行依据。
- 本地试玩入口：真实 Provider 桥须独立配置并启动，浏览器自带模型另按 [BYOK 产品合同](../../../doc/product/agents-world-simulation/self-supplied-model-connection.prd.md) 操作。
  - 入口语义先分流：

| 意图 | 入口 | 连接的 world state | 不能声明 |
| --- | --- | --- | --- |
| 纯本地试玩 / local-only gameplay | 已授权的隔离 DevLocal World Service + 实际 Provider 桥，或预置 managed local world + 实际 Provider 桥 | 指定的 DevLocal World（核对实际提交和持久化） | formal/public testnet connected |
| 本地接入 public_testnet 测试环境 | [governed bootstrap runbook](../../../doc/p2p/blockchain/public-testnet-governed-bootstrap.runbook.md) 与实际获准的接入配置 | formal `public_testnet` node + submit-capable endpoint | 仅因页面打开就声明 public_testnet ready |

  - 已授权外部 World Service + 本地真实 Provider 桥。先从私有配置载入
    `OASIS7_WORLD_SERVICE_ENDPOINT`、`OASIS7_WORLD_SERVICE_PUBLIC_KEY`、`OASIS7_WORLD_SERVICE_WORLD_ID`、
    `OASIS7_WORLD_SERVICE_GENESIS_DIGEST`、`OASIS7_WORLD_SERVICE_SCOPE` 和 `OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY`。
    对需要写入的操作，另核对有效 owner/Agent 签名、委托、generation 和 scope。公开读取授权不授予写权限。
    使用同一组固定身份验证真实服务读，再启动 Viewer：
```bash
./scripts/run-launcher-stack.sh --chain-disable \
  --deployment-mode trusted_local_only --allow-trusted-local-playtest --agent-provider-lane local \
  --viewer-port 48420 --web-bind 127.0.0.1:48421 --live-bind 127.0.0.1:48422 --json-ready
```
    从 `session.meta` 检查 `STACK_READY=1` 和 `WORLD_SERVICE_MODE=external`。核对 `GAME_URL`、真实 Provider 响应、操作对应的已提交回执和同一 World 的持久化推进。手动 Play 追加 `--no-auto-play`。真实试玩保留 Provider 预检并关闭 chat echo。需要 W3 预置资金、免邮箱注册和强授权回归时，按 [W3 Viewer 手册](web-ui-agent-browser-closure-manual.manual.md#w3-devlocal-builtin-llm) 核验实际 325 OC 和未过期授权记录，再执行真实浏览器动作。
  - 使用预置 managed world 时，先准备好原有 World 和节点配置，载入 `OASIS7_LOCAL_WORLD_DIR`、`OASIS7_LOCAL_NODE_CONFIG`、`OASIS7_LOCAL_NODE_ID` 及该 World 的私有 Viewer 配置。Launcher 管理 `oasis7_local_server --profile=local`，此模式应报告 `WORLD_SERVICE_MODE=managed`（Linux 上已切流为单源 Stage S1 HTTPS 网关，返回 `https://<host>:<port>/` 并在首次启动时生成 `${OASIS7_LOCAL_WORLD_DIR}/enroll.url` 私有登记链接，不再暴露旧 Viewer WebSocket bridge；非 Linux 显式退出 `64`，本地裸节点使用 `--profile=node`）。外部接入模式的 `--chain-disable` 只禁止 Launcher 启动本地 writer。
  - 制作人 / 发布前人工验收：
```bash
./scripts/run-producer-playtest.sh --open-headed
```
    这是 bundle-first 人工试玩入口。脚本会自动准备或复用 fresh bundle，再打开 headed browser；若只想起栈并手动复制 URL，可省略 `--open-headed`。
  - QA / subagent evidence：
```bash
./scripts/worktree-harness.sh up
./scripts/worktree-harness.sh status --json
GAME_URL="$(./scripts/worktree-harness.sh url)"
./scripts/run-game-test-ab.sh --url "$GAME_URL"
```
    `worktree-harness.sh` 是当前 worktree 的隔离 L4A synthetic 栈入口；`run-game-test-ab.sh` 是 TTFC / 控制命中率 / 无进展窗口哨兵，不替代真人试玩或制作人验收。
  - 高级 / 底层入口（仅用于 wrapper、排障或专项回归，不作为普通试玩菜单）：
```bash
./scripts/build-game-launcher-bundle.sh --out-dir output/release/game-launcher-local
./scripts/check-active-llm-provider.sh --pretty
./scripts/run-launcher-stack.sh --bundle-dir output/release/game-launcher-local --with-llm
./scripts/viewer-post-onboarding-qa.sh --bundle-dir output/release/game-launcher-local --with-llm
./scripts/viewer-post-onboarding-headless-smoke.sh --bundle-dir output/release/game-launcher-local --with-llm
./scripts/viewer-software-safe-chat-regression.sh --bundle-dir output/release/game-launcher-local
cargo run -q -p oasis7_client_cli --bin oasis7_pure_api_client -- --addr 127.0.0.1:5023 snapshot --player-gameplay-only
./scripts/oasis7-pure-api-parity-smoke.sh --tier required --bundle-dir output/release/game-launcher-local --with-llm
```
  - active-LLM / provider 预检：
    `run-launcher-stack.sh` 是底层 Viewer 启动入口。在适用的 Builtin LLM 路径，它会在启动 Launcher 前先跑一次 active LLM provider probe，复用同一套 `config.toml` / `OASIS7_LLM_*` 配置，并同时验证 Responses hello 文本响应与 required tool-call 合约；若 provider/model/auth/base URL 当前不可用，或模型能回文本但不能稳定返回 tool call，会直接 fail-fast，不再等到首个 `step` 才暴露。需要故意保留“stack 可启动但 formal lane 在首步 blocked”的负向验证时，显式加 `--skip-llm-provider-preflight`。
    若本地只验证 provider-backed plumbing，用独立的已授权测试 World Service 和 deterministic `provider_local_mock`。该证据只覆盖 mock 路径。
    builtin LLM 直连诊断使用 `config.toml` / `OASIS7_LLM_*` 与 `./scripts/check-active-llm-provider.sh --pretty`；通用 Provider 桥使用实际 CLI 配置及 [Provider 合同 smoke](../../../doc/world-runtime/runtime/provider-remote-https-bridge-operator-runbook.md) 检查 Runtime-issued decision/feedback pair。额度不足、不可达等错误如实报告，不自动充值或转为 mock。不得将密钥或敏感配置写入仓库、日志、公开证据。

<a id="browser-functional-regression-validation"></a>
<a id="core-viewer-suite-10"></a>
### 受控浏览器功能回归核验（实施阶段）

Trace refs: O7-REQ-d7eec6c8-06c7-4707-8f50-81b19e910c78；对应 [AC-14C / BROWSER-AC-1–5](../../../doc/testing/prd.md#browser-functional-regression)。现有 `npm --prefix crates/oasis7_viewer run test:ui` 是 Vitest/jsdom；原轻量 tooling fixture 预检已随 #7446 移除（当前未覆盖；现存 `scripts/viewer-software-safe-step-regression.sh` 依赖真实 Runtime，不作等价替代）；`node crates/oasis7_viewer/scripts/player-visual-feedback-browser-smoke.mjs` 已使用真实 shell 和固定 bridge/feed 采证。各保留原证明范围，均不能单凭入口存在宣称[全部 BFR-P01–P07](../../../doc/testing/manual/web-ui-playwright-closure-manual.design.md#browser-functional-pilot)已覆盖。统一入口为 `crates/oasis7_viewer/scripts/browser-functional-regression.mjs`（CI 组 `viewer_js_required`）；`--cases`/`--viewports` 是同一矩阵的精确选测，空选择、未知 ID、重复项、零执行、缺产物和自检失败均非零退出（`pr-fast` / `main-fast` 在 `scope=targeted` 且未触及响应式布局与壳层/提示词/传输核心模块时执行覆盖 `BFR-P01..P07` 的 `desktop` 7 例代表子集，触及敏感路径或 `periodic-full` / `candidate-full` / `scope=full` 执行完整 `13 × 2 = 26` 例双视口矩阵）。

```bash
npm --prefix crates/oasis7_viewer run build:viewer:visual-test
npm --prefix crates/oasis7_viewer run build:viewer
node crates/oasis7_viewer/scripts/browser-functional-regression.mjs --skip-build
```


1. 在实施候选记录准确 source/tree、依赖锁定和测试构建身份，先运行适用 JS-required；确认服务的 bundle 来自当前真实 `viewer_app.jsx` 与 PromptControl/feedback 模块。核对 test entry、synthetic auth/bridge/feed/transport 的替换清单，release 加 query 不能开启控制器。只为本 profile 启动本地静态资源和受控依赖，不启动完整 worktree launcher/active LLM 栈。
2. 为每 case 新建独立命名 context、loopback 端口、storage 和产物目录，先用一个非 allowlist HTTP/WebSocket/worker 请求确认网络在发送前被阻断；核对没有继承用户 session 或真实 provider 配置。共享构建先串行冻结，case 并行前检查实际隔离；失败/取消也只回收自己拥有的资源。
3. 按 BFR-P01–P07 的输入/预期执行真实可见控件，先等出站请求和 pending 条件，再按 barrier 释放消息/时钟。至少保存 desktop 与 narrow 的声明视口结果；P04 在 B 的 signingEntered 后交付 A，再 releaseSigning 并确认 B 实际发送，另案覆盖 sent 期；记录 deferred signer 只延迟真实签名结果的替换边界与 P06 连接代次。控制器不得直接写期望 core state，`__AW_TEST__` 仅用于读回；用固定次序重放失败，不能自动重试取绿。
4. 给每个已选 case 核对请求次数、关联字段、当前草稿/授权版本、反馈状态及安全下一步，保存实际截图、trace、console/network、准确未满足断言与清理结果。拒绝场景不提前显示 applied；只清理属于原等待的 pending，不能清新请求 timer。若出现生产缺陷，保留红色结果并路由原领域 Issue，不修改 fixture 使其通过。
5. 分别验证缺浏览器/产物、空选择、未识别请求、超时/取消、日志写失败和跨 case 状态污染；必要 case 不能 skipped 后汇总为 pass。后续 CI 接线用受影响 Viewer/state/transport/测试装配输入的正例与无关文档改动反例核对同一 planner，选择与执行不一致直接失败。首片只运行 P01–P03 时如实报告剩余矩阵。
6. 将产物与结果留在实施 PR/CI。fixture pass 只证明所测真实前端在合成输入下的行为；真实认证、绑定恢复、Runtime 应用、provider/world delta 仍按原 S6/PWT 及领域验收补证，不能换算成 release、跨浏览器或 L4B/L5 通过。本次文档 PR 未执行上述浏览器核验。

<a id="core-viewer-suite-11"></a>
## S7：场景矩阵回归套件（L1 + L4）
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --features test_tier_required scenario_specs_match_ids -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --features test_tier_required scenarios_are_stable -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --features test_tier_full oasis7_init_demo_runs_ -- --nocapture
```
- 配套文档：`doc/world-simulator/scenario/scenario-files.prd.md` 的“场景测试覆盖矩阵”。
