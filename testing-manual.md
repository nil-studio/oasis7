# Workflow Reference (Single Source)
- 本手册仅定义测试分层、套件入口和操作细节。
- 流程阶段、责任边界、必需/可选 gate、失败回退路径统一以 `doc/engineering/workflow/source-of-truth.md` 为准。
- 如测试流程规则与 source-of-truth 冲突，以 source-of-truth 为准，并先更新 source-of-truth。

# oasis7: 系统性应用测试手册（Human/AI 通用）

## 目标
- 基于仓库当前实现，提供可直接执行的分层测试手册，让人类开发者与 AI Agent 都能对“整应用”做充分测试。
- 解决“只跑一条命令看总绿灯”但无法定位风险层的问题，把测试明确拆成基础门禁、核心逻辑、协议集成、分布式子系统、UI 闭环、压力回归。
- 把 `test_tier_required` 与 `test_tier_full` 放回整体测试体系中：它们是核心层基线，不等于“整应用全覆盖”。
- 统一证据标准（命令、日志、截图、结论），保证测试可复盘、可审计。

## 对标入口
- 本手册负责 oasis7 自己的执行分层与命令入口；当前 `public_testnet` readiness 以本手册的 Network Tiers 入口和 formal `public_testnet` runbook 为准。
- 主流公链成熟度 benchmark 与 legacy network-rehearsal / release-train 专题只作对标和历史 evidence 追溯，不作为当前 `public_testnet`、`mainnet` 或统一持久大世界上线结论。

## 范围

### In Scope
- 结合当前仓库真实实现给出分层模型与命令清单。
- 给出“改动路径 -> 应跑测试层级”的触发矩阵。
- 给出 Human/AI 共用执行剧本、通过标准、失败分诊与证据规范。
- 明确现有 CI 覆盖能力与手册补充覆盖能力的边界。

### Out of Scope
- 不在本任务修改 CI workflow 或测试脚本行为。
- 不引入新的测试框架或新的业务代码。
- 不做覆盖率百分比硬门槛治理（如行覆盖率 >= N%）。

## TCP conformance 完成条件
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-1)。

<a id="local-check-entry"></a>
## 显式本地检查：统一入口与验收范围
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-check-entry)。

<a id="local-check-entry-validation"></a>
### 本地入口核验（实施阶段）
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-check-entry-validation)。

## 本地 Cargo 开发约定
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-2)。

<a id="local-rust-feedback"></a>
### 本地 Rust 反馈与构建复用
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-rust-feedback)。

### 旧工作区的 target 链接迁移
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-3)。

### ECS 缓存与完整 native 构建测量
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-4)。

## 当前实现分布（2026-02-18 基线）
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-1)。

### 应用主链（world + runtime + simulator + viewer 协议）
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-2)。

### Pixel World Bridge（Bevy + wasm）
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-3)。

### Viewer Web 前端（JS/HTML + wasm bundle）
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-4)。

### 分布式与共识子系统
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-5)。

### 场景系统
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-6)。

## CI 现状与缺口（事实口径）
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-7)。

<a id="ci-fast-pr-periodic-full-validation"></a>
### 快速 PR 与周期完整回归的实施验收
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-fast-pr-periodic-full-validation)。

### 当前计划与执行命令
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-8)。

### 当前 CI/脚本已覆盖
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-9)。

### CI 工具缓存与 local-signer 验证
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-10)。

<a id="ci-formal-process-validation"></a>
### 真实进程分片与产物复用验证
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-formal-process-validation)。

### Workspace 缓存容量和滚动验收
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-11)。

<a id="ci-dependency-installation-validation"></a>
### CI 依赖安装与 Release 工具缓存核验
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-dependency-installation-validation)。

<a id="engineering-telemetry-validation"></a>
### 工程遥测报告核验
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#engineering-telemetry-validation)。

### 当前 CI 未直接覆盖（需手册补齐）
详见[CI 实施与验证分册](doc/testing/ci/ci-execution-validation.manual.md#ci-manual-section-12)。

<a id="testing-default-selection-tree"></a>
## 默认测试选择树（影响面覆盖 + 最小充分测试）
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#testing-default-selection-tree)。

<a id="pr-slice-verification-mapping"></a>
### PR 切片分级验证映射（Slice-Type 对齐）
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#pr-slice-verification-mapping)。

<a id="regression-oracle"></a>
### 回归用例：公共行为与独立预期值
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#regression-oracle)。

<a id="shared-interface-conformance"></a>
### 接口共用契约验证：ModelProvider 首个试点
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#shared-interface-conformance)。

<a id="request-recovery-regression"></a>
### 原请求与恢复路径的定向回归
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#request-recovery-regression)。

### Rust required 范围预览
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-5)。

<a id="testing-layer-model"></a>
## 分层模型（针对当前仓库）
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#testing-layer-model)。

### L0 静态与工件一致性层
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-6)。

### L1 核心逻辑确定性层（oasis7 主体）
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-7)。

### L2 协议与联机集成层
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-8)。

### L3 分布式子系统层（node/net/consensus/distfs）
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-9)。

### L4A synthetic 内部闭环层（Web 为默认）
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-10)。

### L4B 具身 agent 试玩层
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#local-selection-section-11)。

<a id="l4-toolchain-validation"></a>
### L4 工具链合同验收
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#l4-toolchain-validation)。

<a id="playability-l5"></a>
### L5 真实人类 / 受控线上验证层
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#playability-l5)。

<a id="playability-review-persona-and-claim"></a>
### Playability review、persona 与 claim 收口
详见[本地验证与测试选择分册](doc/testing/manual/testing-manual-local-and-selection.manual.md#playability-review-persona-and-claim)。

## 测试套件目录（S0~S10）

### S0：基础门禁套件（L0）
```bash
./scripts/doc-governance-check.sh
./scripts/check-script-executable-bits.sh
./scripts/cargo-dev-lib.test.sh
# 可选真实跨路径缓存验证（需要 sccache 和本地已下载的 itoa）
./scripts/cargo-dev-sccache.test.sh --real
# 真实增量 Clippy：源码 lint 与 clippy.toml 变化都必须重新生效
./scripts/cargo-dev-sccache.test.sh --real-clippy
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

### S0.5：本地提交 commit baseline（L0 + 轻量 support/viewer）
```bash
./scripts/ci-tests.sh commit
```
- 覆盖重点：
  - 文档治理、release 关键脚本执行位等 `baseline` 治理/契约检查；不含 `rust_baseline` 的 Rust 文件体量和 fmt 检查
  - `oasis7_consensus` / `oasis7_distfs` 轻量 support crate
  - `software_safe` feedback contract regression
- 边界：
  - 普通 `pre-commit` 是静默 no-op；这一层仅由操作者显式运行，不是自动提交门禁。
  - 这一层不包含 `cargo test -p oasis7 --tests --features test_tier_required`。
  - 这一层也不包含 `cargo test -p pixel_world_bridge --lib` 与 `cargo check -p pixel_world_bridge --target wasm32-unknown-unknown`；若改动命中 `pixel_world_bridge` 或真实 bridge Rust/wasm 构建链路，显式执行 S5。

### S1：核心 required 套件（L1）
```bash
./scripts/ci-tests.sh required
```

先用适用局部验证获得反馈，再核对 GitHub 当前版本的真实 required-gate 结果；S1 是显式本地诊断命令。
- 覆盖重点：
  - runtime/simulator 大量单元与集成测试
  - `oasis7_viewer_live` 二进制测试
  - viewer offline integration
  - 分布式基础子系统（轻量）：`oasis7_consensus`、`oasis7_distfs`
  - release 关键脚本执行位前置校验，避免只在 `release-gate-web` / `package-native` runner 上才暴露 `Permission denied`
  - full support-crate shard 覆盖 `pixel_world_bridge` lib tests；受影响时，`workspace_support` 还运行 agent API wire-contract 集成测试、agent harness 单元测试及两 crate 的 strict Clippy。目标特定 wasm/build 检查仍按 S5 scoped required 触发。
  - 适用场景：PR/CI required gate，以及本地 landing 前需要显式补跑 `oasis7 --tests` required shard 的改动

### S2：核心 full 套件（L1 + L2）
```bash
./scripts/ci-tests.sh full
```
- 相对 S1 增量：
  - `test_tier_full`
  - `wasmtime` 路径
  - `viewer_live_integration`
  - `oasis7_node --lib`、`oasis7_net --lib`
  - `oasis7_net` 的 `libp2p` 路径
  - `llm-baseline-fixture-smoke`（基线加载与离线治理续跑断言）

### S3：应用主链定向套件（L1 + L2）
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required tests:: -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --lib --features test_tier_required tests:: -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7 --lib --features test_tier_required simulator::tests:: -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_viewer_runtime --features test_tier_required viewer::live::tests:: -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_viewer_runtime --features test_tier_required web_bridge::tests:: -- --nocapture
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
### S4：分布式子系统套件（L3）

S4 分布式子系统套件正文已按 #6507 拆分至分册 [`doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md`](doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md)，不改变既有命令与验收边界。

### S4B：Governance Registry Drill（分册入口）

S4B Governance Registry Drill 正文已按 #6507 拆分至分册 [`doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md`](doc/testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md)，不改变既有命令与验收边界。

### S5：Pixel World Bridge（Bevy）单测与 wasm 编译套件（L4A 前置）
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

### S6：Web UI 闭环 smoke 套件（L4A）
- JS-required（结构/反馈/Vitest/freshness/build）：触达 `crates/oasis7_viewer/**` 的 source、生成物边界或 bundle 时，执行 `npm --prefix crates/oasis7_viewer run test:frontend-structure`、`npm --prefix crates/oasis7_viewer run test:feedback-contract`、`npm --prefix crates/oasis7_viewer run test:ui`、`./scripts/agent-browser-viewer-dist-freshness-test.sh` 与 `./scripts/build-viewer-software-safe.sh`。
- JS-browser（真实浏览器）：WASM bundle ready 后，以真实 browser 验证关键交互、console、desktop 与 narrow viewport；任何 player-visible 改动必须通过此层，不能只以 JS-required 替代。
- JS-full（release/risk-triggered）：跨模式、恢复路径、长运行与性能验证；发布或风险触发时执行，包含适用的 raster/browser/performance 证据。
- 受控浏览器功能回归使用显式 `fixture-functional` profile，用真实组件/状态处理复现响应时序；统一 runner 已覆盖 BFR-P01–P07 并接入 `viewer_js_required` 选测，详见[受控浏览器合同](doc/testing/manual/web-ui-playwright-closure-manual.design.md#browser-functional-fixture-contract)与下方[实施核验](#browser-functional-regression-validation)。其合成依赖结论与真实栈/正式 S6 分开记录。
- S6 详细执行步骤、agent-browser 命令、发布门禁与补充约定已拆分到：
  - `doc/testing/manual/web-ui-agent-browser-closure-manual.manual.md`
  - `doc/testing/manual/web-ui-playwright-closure-manual.manual.md`（Playwright 实跑系列入口，管理真实本地栈 + 真实 UI 操作流程矩阵）
  - `doc/testing/manual/web-ui-agent-browser-closure-manual.prd.md`（需求边界/成功标准）
  - `doc/testing/manual/model-visual-review-sop-2026-05-29.manual.md`（截图加模型视觉评审，用于替代 routine 人工视觉 review）
  - `doc/testing/launcher/launcher-manual-test-checklist-2026-03-10.prd.md`（发布前人工体验与异常恢复检查清单）
- 本手册仅保留分层与触发矩阵，执行时按上述文档操作。
- S6 的跨层结果按 [QA receiver tier boundary](doc/testing/prd.md#qa-infrastructure-tier-boundaries) 记录。截图、console 与 `__AW_TEST__` 只构成 surface observation；提交/receipt/root 与 world effect 仍须用同候选权威 source/journal/API oracle 核对。`test_tier_full` 还需要真实 provider-backed Agent parity 与 external headed desktop+narrow evidence，未执行的 PWT 计划项保持 planned。
- S6 选择器：
  - UI 结构 / 文案 / DOM anchor：优先 `npm --prefix crates/oasis7_viewer run test:ui` 或对应 contract test。
  - 可见视觉 / 布局 / 遮挡 / 响应式：先采 desktop/mobile 截图，再执行模型视觉评审卡。
  - formal player surface 可用性：执行 headed/browser S6，证据必须包含截图、console、关键状态与操作结果。
  - playability claim：S6 只能作为 `L4A` 前置；继续游玩倾向需升级到 `L4A/L4B/L5` 对应证据。
- 模式总口径（`PRD-CORE-009`）：
  - `viewer` 是技术预览唯一玩家主验收面；`pure_api` 保留为协议 L1–L3 回归与实验性扩展，旧兼容入口不代签。
  - `pure_api` 的正式游玩与 headed Web/UI 一样，默认要求 active LLM access；禁用 LLM 后只能做 blocked/observer-debug 诊断，不再计入正式可玩性证据。
  - `player_parity` / `headless_agent` 是 agent provider 的 execution lane；当前 Local Provider provider-backed 主口径必须写成 `agent_decision_source=provider_backed + agent_provider_backend=provider_local_bridge + agent_provider_contract=worldsim_provider_v1 + agent_provider_transport=loopback_http`，远程托管 bridge 则必须显式写成 `agent_provider_transport=remote_https`，`agent_direct_connect/provider_loopback_http` 只保留为兼容 alias，这些字段都不构成额外玩家访问模式。仅做本地 plumbing / UI 闭环时可使用 `provider_local_mock` deterministic loopback bridge；它不调用 LLM、不计费、不限额，但不能替代真实 LLM / parity / release playability evidence。
  - repo-owned `remote_https` 参考装配当前采用 `oasis7_provider_local_bridge` + 显式配置的 Provider CLI + `nginx` HTTPS 反代；操作步骤见 `doc/world-runtime/runtime/provider-remote-https-bridge-operator-runbook.md`。
  - 任何 QA / release / playability 结论都应先标明玩家访问模式，再补充 execution lane；不得把 `headless_agent` 直接当成“第三种入口”。
- `oasis7_viewer_live` / Viewer 页面：默认使用 `agent-browser` 驱动页面与采集证据；当 `renderMode=viewer`且带 viewer auth bootstrap 时，允许继续验证选中 Agent 的最小 `prompt/chat` 闭环。
- 需要验证真实玩家输入流程、真实 provider、真实本地栈的一整条 Playwright 闭环时，进入 `doc/testing/manual/web-ui-playwright-closure-manual.manual.md`。当前首个用例是 `PWT-001 Real Agent Chat`：`./scripts/viewer-real-agent-chat-regression.sh` 使用已启动的真实 Provider 桥启动本地 launcher（或通过 `--url` 复用现有 Viewer）、打开 Viewer、通过可见 UI 聊天输入框和发送按钮发消息、等待真实 Agent 回复，并断言不含 mock 标记；后续所有 Playwright 实跑用例按该手册的 `PWT-###` 矩阵扩展。
- 若只需要回归 canonical Viewer 纯实时最小闭环（加载 -> 连接 -> 选择目标 -> 实时事件/语义摘要可见，且页面不再暴露回放控件），优先执行 `./scripts/viewer-software-safe-step-regression.sh`；该脚本不再主动调用 `__AW_TEST__.sendControl('step')`，而是等待 `logicalTime/eventSeq` 自然增长；若当前 runtime 被 `llm_required` 等 gameplay blocker 卡住，则要求页面显式暴露 blocker，而不是再用手动步进补推进。
- 若只想先确认 Web/UI automation tooling 本身没有漂移，而不想起完整 runtime/build，先执行 `./scripts/viewer-software-safe-step-regression-smoke.sh`；它会用临时 fixture 页面复用真 `agent-browser` 与 `viewer-software-safe-step-regression.sh` 验证最小浏览器链路和 summary/state 产物契约，但不替代正式 S6 证据。
- 若需要把 canonical Viewer 的 prompt/chat/rollback/message-flow 做成独立 QA smoke，优先执行 `./scripts/viewer-software-safe-chat-regression.sh`；当脚本自举 source stack 并自动启用 `OASIS7_RUNTIME_AGENT_CHAT_ECHO=1` 时，若 QA echo 没有在 `chat ack` 后、无额外 `step/play` 的同一轮交互里进入消息流，会直接判为阻断失败；外部 URL 场景仍默认把 `agent_spoke` 缺失记为可追溯 warning，显式加 `--require-agent-spoke` 时再升级为阻断失败。
- Viewer 浏览器测试（`__AW_TEST__`、visual fixture 或性能快照注入）先执行 `npm --prefix crates/oasis7_viewer run build:viewer:visual-test`；本地测试启动器默认使用 `crates/oasis7_viewer/.viewer-test-dist`。Live 测试仍由 launcher 注入可信 WS 配置；外部 URL 必须来自显式测试部署。

- 若用户反馈“Viewer 发卡 / 掉帧”，优先执行 `./scripts/viewer-performance-probe.sh --profile smoke --min-fps 55 --max-frame-p95-ms 20 --max-long-task-count 0`。该链路使用 `crates/oasis7_viewer/scripts/viewer-performance-probe.mjs` + `agent-browser` 直接采集 `requestAnimationFrame` frame timings / FPS、`PerformanceObserver` long tasks（浏览器支持时）、navigation DOM readiness、DOM 规模与截图，并输出 `output/playwright/viewer-performance/<run-id>/summary.json` 与 `summary.md`。
- 若改动只触达 `software_safe` feedback 语义映射而不需要浏览器自举，优先执行 `npm --prefix crates/oasis7_viewer run test:feedback-contract`；该 deterministic contract regression 已纳入 `./scripts/ci-tests.sh required`。
- 若改动触达 `crates/oasis7_viewer/software_safe_src/**` 的结构、Prompt/Chat surface、主入口锚点或移动端分区导航，优先执行 `npm --prefix crates/oasis7_viewer run test:ui`；这套 Vitest + `@solidjs/testing-library` 回归用于验证 repo-owned `World / Targets / Command` 锚点、`Runtime Diagnostics` 降级面、`Agent Chat` 与 `Prompt Overrides` 的 DOM 可达性，不替代 S6 headed browser 证据。
- 只要改动触达可视化相关代码、样式、资源或可见输出，S6 截图采证后默认执行模型视觉评审；典型触发面包括 UI component / DOM / CSS / layout / responsive / canvas / WebGL / pixel-world renderer / visual DTO 映射 / screenshot fixture / 图片资产 / 可见状态文案。`verdict=pass` 且 `confidence=high` 可替代 routine 人工视觉 review；`verdict=watch/block/human_escalation`、`confidence=medium/low` 或对外 claim 影响必须升级人类 owner；首次 `watch` 即升级，不等待第二轮。各组合及证据要求统一按[视觉评审判定表](doc/testing/manual/model-visual-review-sop-2026-05-29.manual.md#visual-review-decision-contract)执行。输出格式使用 `doc/testing/templates/model-visual-review-card-template.md`；只有明确不影响任何可见 surface 的改动才能豁免，并需在任务日志或 PR evidence 写明理由。
- 若需要稳定触发一条标准 `AgentSpoke` 供消息流验收，在 source runtime 启动前显式设置 `OASIS7_RUNTIME_AGENT_CHAT_ECHO=1`；该开关仅用于 Viewer / QA 测试态，默认产品路径必须保持关闭。
- 若 Viewer 页面长期停在 `connecting` 且 `logicalTime=0`，显式测试产物可查看 `window.__AW_TEST__.getState().lastError`；release 使用可见错误和 console 证据，不等待测试 API。命中 `copy_deferred_lighting_id_pipeline` / `CONTEXT_LOST_WEBGL` 等 fatal 时，按图形环境门禁失败处理，不进入玩法结论。
<a id="testing-software-renderer-scope"></a>

- `headed` 不是充分条件：若 `browser_env.json` / WebGL renderer 显示 `SwiftShader` 或其他 software renderer，先核对实际 `renderMode`；仅在显式测试产物中通过 `window.__AW_TEST__.getState().renderMode` 读取，release 使用可见入口与诊断证据。
  - `renderMode=viewer`（或兼容 alias `software_safe`）：允许继续做最小 DOM 闭环验证（连接、选择目标、自然实时推进；若运行态被 blocker 卡住，则要求 blocker 文案显式可见）。同时保留实际 renderer 与目标范围；不据此证明 Bevy/WASM/GPU 场景渲染、完整 S6、producer 试玩或发布可玩性。
  - `renderMode` 不是 canonical `viewer`：仍按图形环境阻断处理；默认先使用 `--use-angle=gl,--ignore-gpu-blocklist` 固定硬件路径。
- **原 lane 有限继续、另开调试、实际切换 lane 分别记账**：允许的软件 DOM 采样只收窄本次观察范围，保持原访问模式、身份与 execution lane。若另开受控调试会话，原尝试及其 blocker 保留，新会话按其实际配置和证据单独记录；若确需改变访问模式或 execution lane，须在既有授权范围内显式操作，记录能力/玩家可见差异、实际配置和新证据归属。`fallback_reason` 只是诊断，不授予切换权限，也不允许自动降到 trusted-local 或把 `headless_agent` 增强样本重标为 `player_parity`。
- `oasis7_web_launcher` / launcher Web 控制面：默认优先使用 GUI Agent 驱动产品动作，再用 Web 页面做状态与字段校验；Canvas 直点仅作补充。若目标是 `L4A synthetic`，优先走 harness / Web UI 闭环；若目标是 `L4B embodied-agent`，按本手册 L4B 的 release 正式 UI、实际 Hosted 会话和当前尝试结果合同执行，验收见 [L4-C01..06](#l4-toolchain-validation)。旧 `run-playability-l4b-agent.sh` 仍有上述实现差距，不能因自动生成 summary 就判定 L4B 完成。内部人类 spot-check 可用 `./scripts/run-producer-playtest.sh --open-headed`，结果写进 `optional-internal-human-corroboration.md` 或等价正式卡片，作为 `L4B` 校准附录；如需手动控制 bundle，再使用 `<bundle>/run-game.sh` 或 `./scripts/run-launcher-stack.sh --bundle-dir <bundle>` 启动。
- agent / QA 若只是想在当前 worktree 内起一套隔离回归栈，优先执行 `./scripts/worktree-harness.sh up`，然后通过 `./scripts/worktree-harness.sh url` / `status --json` / `logs` 获取 URL 与状态；`run-launcher-stack.sh` 继续作为该 harness 的底层启动器，不应再被当作并行 worktree 回归的顶层主入口。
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
  - 该链路属于 `pure_api` 玩家访问模式；若同时牵涉 Local Provider provider-backed 路径，应额外标注 `agent_decision_source + agent_provider_backend/contract/transport` 与实际 execution lane；`agent_direct_connect/provider_loopback_http` 只在兼容迁移说明里保留。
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
  - 该回归验证的是 `pure_api` 玩家访问模式在 active LLM access 下的正式可玩性，不等同于 Local Provider `headless_agent` 回归。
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
- 本地试玩入口：真实 Provider 桥须独立配置并启动，浏览器自带模型另按 [BYOK 产品合同](doc/product/agents-world-simulation/self-supplied-model-connection.prd.md) 操作。
  - 入口语义先分流：

| 意图 | 入口 | 连接的 world state | 不能声明 |
| --- | --- | --- | --- |
| 纯本地试玩 / local-only gameplay | 已配置的 Provider 桥 + `./scripts/run-launcher-stack.sh --agent-provider-lane local --chain-local-standalone-test` | local-standalone-chain（核对实际持久化结果） | formal/public testnet connected |
| 本地接入 public_testnet 测试环境 | [governed bootstrap runbook](doc/p2p/blockchain/public-testnet-governed-bootstrap.runbook.md) 与实际获准的接入配置 | formal `public_testnet` node + submit-capable endpoint | 仅因页面打开就声明 public_testnet ready |

  - 本地真实 Provider bridge + runtime/game（先按 Viewer 手册配置并启动桥）：
```bash
./scripts/run-launcher-stack.sh --agent-provider-lane local --chain-local-standalone-test \
  --viewer-port 48420 --web-bind 127.0.0.1:48421 --live-bind 127.0.0.1:48422 --json-ready
```
    分别确认 GAME_URL、链持久化、正式授权和真实 provider 响应；本地模式不等于 formal/public testnet。手动 Play 追加 `--no-auto-play`，不跳过 provider 预检。真实请求可能产生费用；保持 chat echo 关闭，mock/receipt 不代签真实试玩。启动所需构建及权威输入以实际候选为准，不宣称零配置启动。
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
    `run-launcher-stack.sh` 仍是底层 launcher/runtime bootstrap。它会在启动 launcher 前先跑一次 active LLM provider probe，复用同一套 `config.toml` / `OASIS7_LLM_*` 配置，并同时验证 Responses hello 文本响应与 required tool-call 合约；若 provider/model/auth/base URL 当前不可用，或模型能回文本但不能稳定返回 tool call，会直接 fail-fast，不再等到首个 `step` 才暴露。需要故意保留“stack 可启动但 formal lane 在首步 blocked”的负向验证时，显式加 `--skip-llm-provider-preflight`。
    若本地只验证 provider-backed plumbing，可先启动 `oasis7_provider_local_bridge --mode mock`，再用 `run-launcher-stack.sh --agent-provider-lane local-mock` 指向 deterministic `provider_local_mock`。
    builtin LLM 直连诊断使用 `config.toml` / `OASIS7_LLM_*` 与 `./scripts/check-active-llm-provider.sh --pretty`；通用 Provider 桥使用实际 CLI 配置及 [Provider 合同 smoke](doc/world-runtime/runtime/provider-remote-https-bridge-operator-runbook.md) 检查 Runtime-issued decision/feedback pair。额度不足、不可达等错误如实报告，不自动充值或转为 mock。不得将密钥或敏感配置写入仓库、日志、公开证据。

<a id="browser-functional-regression-validation"></a>
#### 受控浏览器功能回归核验（实施阶段）

Trace refs: O7-REQ-d7eec6c8-06c7-4707-8f50-81b19e910c78；对应 [AC-14C / BROWSER-AC-1–5](doc/testing/prd.md#browser-functional-regression)。现有 `npm --prefix crates/oasis7_viewer run test:ui` 是 Vitest/jsdom；`./scripts/viewer-software-safe-step-regression-smoke.sh` 是 tooling fixture 预检；`node crates/oasis7_viewer/scripts/player-visual-feedback-browser-smoke.mjs` 已使用真实 shell 和固定 bridge/feed 采证。三者各保留原证明范围，均不能单凭入口存在宣称[全部 BFR-P01–P07](doc/testing/manual/web-ui-playwright-closure-manual.design.md#browser-functional-pilot)已覆盖。统一入口为 `crates/oasis7_viewer/scripts/browser-functional-regression.mjs`（CI 组 `viewer_js_required`）；`--cases`/`--viewports` 是同一矩阵的精确选测，空选择、未知 ID、重复项、零执行、缺产物和自检失败均非零退出。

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

### S7：场景矩阵回归套件（L1 + L4）
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --features test_tier_required scenario_specs_match_ids -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --features test_tier_required scenarios_are_stable -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --features test_tier_full oasis7_init_demo_runs_ -- --nocapture
```
- 配套文档：`doc/world-simulator/scenario/scenario-files.prd.md` 的“场景测试覆盖矩阵”。

### S6.5：Chain Runtime Storage Profile / Gate 技术核验
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_chain_runtime --lib node_runtime_execution_driver_uses_storage_profile_checkpoint_interval -- --nocapture
./scripts/oasis7-runtime-storage-gate.sh --status-json <status.json> --expected-profile release_default --min-checkpoint-count 1 --max-orphan-blob-count 0 --require-no-degraded
OASIS7_CHAIN_STORAGE_PROFILE=release_default bash -x <bundle>/run-game.sh --help
OASIS7_CHAIN_STORAGE_PROFILE=soak_forensics bash -x <bundle>/run-web-launcher.sh --help
OASIS7_CHAIN_STORAGE_PROFILE=dev_local bash -x <bundle>/run-chain-runtime.sh --help
```
- 说明：
  - 用于 `TASK-WORLD_RUNTIME-033` 的 storage profile / storage gate / bundle wrapper 一致性核验；
  - 若验证真实 `release_default` cadence，优先对比 `<64` 与 `>=64` 两个采样点，确认 `full_log_only -> checkpoint_plus_log` 切换；
  - 若验证 bundle 入口，只需保留 `bash -x` trace 作为“wrapper 实际注入了正确 profile 参数”的证据；
  - 参考证据：
    - `doc/world-runtime/evidence/runtime-storage-gate-sample-2026-03-10.md`
    - `doc/world-runtime/evidence/runtime-sidecar-orphan-gc-failsafe-2026-03-11.md`
    - `doc/world-runtime/evidence/runtime-launcher-profile-consistency-2026-03-11.md`

<a id="storage-profile-retention-density-validation"></a>
#### S6.5.1：release_default 保留密度配置断言

此步承接存储专题 [SC-7 配置子断言](doc/world-runtime/runtime/runtime-storage-footprint-governance.design.md#storage-case-sc7)，由 storage profile / QA 在实际候选核验。真实测试定义位于 [storage_profile.rs](crates/oasis7_proto/src/storage_profile.rs) 的 `storage_profile::tests::storage_profiles_scale_retention_density`，当前断言 `release_default.execution_hot_head_heights == 64` 且等于 `execution_checkpoint_interval`；64 是当前 source 断言，不把专业合同的 ≤ 条件改为新的固定数值要求。

```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_proto --lib storage_profile::tests::storage_profiles_scale_retention_density -- --exact --nocapture
```

- 执行时固定 source/tested tree、命令及环境，保存完整 test 输出与退出码；必须实际运行恰好 1 个所列测试并通过、命令 exit=0。过滤后 0 tests、跳过、ignored 或仅编译成功均不能记为通过。
- 该步骤只证明当前 profile 配置的局部断言；不证明实际 retention 窗口、exact-height restore、未重复保留同区间 snapshot、2500 heights footprint 或恢复/服务组合。SC-7 原完整目标、R0–R3、required/full 与同候选验证义务继续独立，不由此步骤替代。
- 本次仅补准确验证方法，未运行上述命令，也未运行节点、GC、恢复或预算验收。driver_storage_profile 的 policy/cache/CAS 集成测试不是该配置 equality 的替代证据。

### S8：长稳与压力技术套件
- Viewer 当前 Web 性能 probe（当前活跃入口）：
```bash
npm --prefix crates/oasis7_viewer run build:viewer:visual-test
./scripts/viewer-performance-probe.sh --profile smoke
./scripts/viewer-performance-probe.sh --profile release --duration-ms 8000
```
- Runtime 轻量 deterministic perf harness（当前先覆盖稳定内环 module routing）：
```bash
./scripts/runtime-module-routing-perf-harness.sh
```
- LLM 长稳：
```bash
./scripts/llm-longrun-stress.sh --reuse-local-provider-bridge --scenario llm_bootstrap --ticks 240
```
- LLM 覆盖门禁（发行口径）：
```bash
./scripts/llm-longrun-stress.sh --reuse-local-provider-bridge --scenario llm_bootstrap --ticks 240 --release-gate --release-gate-profile hybrid
```
- LLM gameplay 对照（bridge 开/关）：
```bash
./scripts/llm-longrun-stress.sh --reuse-local-provider-bridge --scenario llm_bootstrap --ticks 240 --prompt-pack story_balanced --runtime-gameplay-bridge --out-dir .tmp/llm_stress/<comparison-id>/bridge-on
./scripts/llm-longrun-stress.sh --reuse-local-provider-bridge --scenario llm_bootstrap --ticks 240 --prompt-pack story_balanced --no-runtime-gameplay-bridge --out-dir .tmp/llm_stress/<comparison-id>/bridge-off
```
  将 `<comparison-id>` 替换为本次唯一标识，分别登记两侧候选版本、完整参数、wrapper 最终退出码/日志和原始工件路径。stress 会清理指定 out-dir；已有对照树后不得再用默认 `.tmp/llm_stress` 根目录命令，`--keep-out-dir` 也不避免同名文件覆盖。wrapper 日志放在其清理目录之外，按[Web/LLM 证据模板](doc/world-simulator/prd/acceptance/web-llm-evidence-template.md)判定；summary 存在不代表 gate 通过。
- git 跟踪基线 fixture smoke（`test_tier_full`）：
```bash
./scripts/llm-baseline-fixture-smoke.sh
```
- Prompt 切换覆盖对比（定向排障）：
```bash
./scripts/llm-switch-coverage-diff.sh --log <run.log> --switch-tick 24
```
- 说明：
  - 详细参数与 profile 组合请以 `./scripts/llm-longrun-stress.sh --help` 为准；
  - `llm-longrun-stress.sh` 是 provider-backed LLM 长跑入口；`--no-llm-io` 只关闭 raw LLM I/O 日志。独立配置并启动真实 Provider 桥，显式传 `--reuse-local-provider-bridge`，不同监听地址传 `--local-provider-bind`；供应商及额度错误如实报告，不自动充值。
  - 多场景评测固定 scenario/fixture、profile、provider/adapter 与协议版本、timeout、tick budget 和 `--jobs`，并保留每场景及聚合工件；单次样本、总量或并行运行本身都不证明 provider parity、成本稳定性或 release readiness。历史多场景/工业调试样本仅供追溯，当前语义以 `doc/world-simulator/llm/decision-provider-contract.prd.md` 和相应 gameplay/runtime authority 为准；
  - `./scripts/runtime-module-routing-perf-harness.sh` 现在走专用 bin `cargo run -p oasis7_ops_tools --bin oasis7_runtime_module_routing_perf`，避免继续依赖 ignored test 的重编译路径；它会把稳定内环 module routing 的 event/action 平均耗时写到 `.tmp/runtime_module_routing_perf/<run>/summary.{json,md}`；当前目的是提供日常可回归的轻量 runtime perf 入口，不替代长窗 `runtime_perf.tick.*` 指标；
  - 当前已记录首个 `release` baseline 数值：`modules=192`、`iterations=80`、`event_avg_ms=5.591`、`action_avg_ms=6.992`；对应一次本地验证 run 的冷 `release` 编译耗时约 `23m 10s`。原始 `summary.json` 属于本地临时产物，应以 task execution log 中登记的验证记录为证据来源；因此当前更适合先作为本地/report-only 基线，而不是立刻升成默认 blocking gate；
  - Viewer 性能 probe 使用当前 `crates/oasis7_viewer` canonical `viewer` Web 入口，通过 `agent-browser` 采集 rAF frame timing、Long Task、ready time、DOM 规模与 gate 结果，并输出 `output/playwright/viewer-performance/<run>/summary.{json,md}`；
  - 旧 `viewer-owr4-stress` 属于历史已删除入口，不再作为当前 Viewer 性能门禁真值；
  - `scripts/ci-tests.sh full` 已接入 `./scripts/llm-baseline-fixture-smoke.sh`；
  - 压测结果需保留 CSV/summary/log 产物。

<a id="testing-p2p-storage-consensus-long-running"></a>

### S9：P2P/存储/共识在线长跑技术套件
- 当前状态（2026-02-28）：`scripts/p2p-longrun-soak.sh` 已恢复为可执行脚本，底座为多进程 `oasis7_chain_runtime`。
- 时间语义说明：PoS 出块/提案节拍由 `--pos-slot-duration-ms` 与 `--pos-ticks-per-slot` 锚定；`--node-tick-ms` 仅表示 worker 轮询/回退间隔。
- 建议命令（smoke）：
```bash
./scripts/p2p-longrun-soak.sh --profile soak_smoke --topologies triad --duration-secs 600 --no-prewarm
```
- 建议命令（endurance + chaos）：
```bash
./scripts/p2p-longrun-soak.sh --profile soak_endurance --topologies triad_distributed --chaos-continuous-enable --chaos-continuous-interval-secs 30 --chaos-continuous-max-events 60
```
- 建议命令（endurance + chaos + feedback）：
```bash
./scripts/p2p-longrun-soak.sh --profile soak_endurance --topologies triad_distributed --duration-secs 900 --chaos-continuous-enable --chaos-continuous-interval-secs 30 --chaos-continuous-max-events 30 --feedback-events-enable --feedback-events-start-sec 30 --feedback-events-interval-secs 60 --feedback-events-max-events 12
```
- 发布门禁基线命令（2026-02-28，300s）：
```bash
./scripts/p2p-longrun-soak.sh --profile soak_release --topologies triad_distributed --duration-secs 300 --no-prewarm --max-stall-secs 240 --max-lag-p95 50 --max-distfs-failure-ratio 0.1 --chaos-continuous-enable --chaos-continuous-interval-secs 30 --chaos-continuous-start-sec 30 --chaos-continuous-max-events 8 --chaos-continuous-actions restart,pause --chaos-continuous-seed 1772284566 --chaos-continuous-restart-down-secs 1 --chaos-continuous-pause-duration-secs 2 --out-dir .tmp/release_gate_p2p
```
- 通过标准：
  - 命令返回 `rc=0`；
  - `summary.json` 中 `overall_status == "ok"` 且 `totals.topology_failed_count == 0`；
  - `soak_release` 档位下 `topologies[].metric_gate.status` 必须为 `pass`（`insufficient_data` 会转失败）；
  - `topologies[].metrics.consensus_hash_consistent` 必须为 `true`，且 `consensus_hash_mismatch_count == 0`（若失败需检查 `topology/.consensus_hash_mismatch.tsv`）；
  - 如启用 chaos，`chaos_events.log` 与 `summary.json.totals.chaos_events_total` 一致。
  - 如启用 feedback events，`summary.json.totals.feedback_events_total == summary.json.totals.feedback_events_success_total + summary.json.totals.feedback_events_failed_total`，且 `feedback_events.log` 中 `phase=completed/failed` 事件数量与 `feedback_events_total` 一致。
- reward-runtime 目标合同（尚未全部由脚本保证）：S9/S10 只消费 `oasis7_chain_runtime` 的
  `/v1/chain/status.reward_runtime` 原生快照，禁止以兼容字段回推。每个可用节点
  先取累计最大值再聚合；缺失节点必须留告警，status 不可达记为 HTTP failure 并
  终止门禁判定。`distfs_total_checks=0` 为 `insufficient_data`，不得与比例超阈值
  混写；仅 `reward_runtime.invariant_ok=false` 可触发
  `reward_asset_invariant_violation`，`running_false/http_failure` 必须保留为独立
  失败分类，即使发生于 chaos 恢复窗口。
- 当前实现差距：两脚本的 mint 非空采样取 balances 的 `reward_mint_record_count` 与原生累计计数的最大值；节点累计聚合使用缺项默认 0，全局 available-sample 计数不能证明每个节点均有数据。S9 在存在 available samples 时把零 DistFS checks 记为 `distfs_checks_zero` warning，其他条件满足可得 `pass`；S10 则将零 checks 记为 data warning / `insufficient_data`。两者 status HTTP 失败后仍以默认字段继续采样，未立即终止；S9 的 HTTP/running 失败在 chaos 下可降为 warning，S10 HTTP 失败通常为 warning（全部 status 缺失或 running=false 等另可失败）。timeline 的 `invariant_ok` 来自 running/last_error，并非原生资产不变量；原生字段读取中的 jq `// true` 会把显式 false 也变成 true。因此脚本绿灯不能代签上述原生来源、逐节点完整性与独立失败分类合同。应核对原始 status、balances、缺失节点及失败样本，未证明项保持未满足；本说明不降低目标、不修改阈值，也不表示本次已执行或修复脚本。
- 漂移定位/回滚演练门禁（TASK-GAME-014）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required tests::persistence::recovery_tests::rollback_with_reconciliation_recovers_from_detected_tick_consensus_drift -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_viewer_runtime --lib --features test_tier_required runtime_authoritative_recovery_rollback -- --nocapture
```
- 演练通过标准：
  - 能定位 `mismatch_tick`；
  - `rollback_to_snapshot_with_reconciliation` 后 `first_tick_consensus_drift() == None`；
  - `verify_tick_consensus_chain()` 通过。
  - Viewer 缺少签名信封返回 `rollback_approval_required`；篡改、过期、目标不匹配或重放信封返回 `rollback_authorization_invalid`，且两类失败均不得改变 world、journal、batch 或 reorg epoch。
- 参考文档：`doc/testing/longrun/p2p-longrun-soak-and-chaos.prd.md`、`doc/testing/longrun/game-world-state-sync-commit-closure-2026-06-26.prd.md`。

<a id="s9a-gwsc-qa-receiver"></a>
### S9A：链上大世界状态底座自闭环
- 目标语义：本节的闭环对象不是单独的 libp2p/P2P transport，而是 `链上大世界状态底座`：P2P transport、分布式存储/blob closure、replication/gap sync/state sync、consensus/finality、execution record/receipt、observer/validator/storage ops，以及 API/viewer 对同一 world state 的投影。
- Claim boundary / 状态提交闭环首读入口：`doc/testing/longrun/game-world-state-sync-commit-closure-2026-06-26.prd.md`。涉及 world state sync、commit closure、state-sync bundle、observer catch-up 或 API/viewer projection 的结论，先按 GWSC 口径定档，再下钻 S9/S10 执行套件。
- GWSC 的 [QA infrastructure receiver](doc/testing/prd.md#qa-infrastructure-receiver) 固定 source/candidate 与 evidence join；完整 17 QA cases、10 runtime groups、8 SC-9 cells 的目标映射见 [GWSC design](doc/testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md)。设计/fixture/schema存在不等于实现或执行，required 与 full 环境差异按 [tier boundary](doc/testing/prd.md#qa-infrastructure-tier-boundaries) 判定。
- 可声明结论：
  - `module_required` 通过：底座本地合同可集成。
  - `module_full` 通过：底座在当前可执行 proxy/triad 拓扑下能持续推进和恢复。
  - `integration_required` 通过：真实大世界状态接到底座后，`action -> consensus -> execution -> receipt -> world state -> API/viewer` 没有明显漂移。
  - `release_full` 通过：真实环境具备公开测试候选所需的同窗口节点、manifest、readiness lane 与 claims-boundary 证据。
- 禁止声明：
  - S4/S9B required 绿，不得声明真实公网可达、physical NAT/CGNAT 已覆盖、`public_testnet ready` 或游戏整机体验成立。
  - S9/S9B proxy 绿，不得冒充 dedicated sentry/NAT lab、真实公网或 public testnet 证据。
  - 手工 copy validator `data/`、checkpoint 或 seed 只能作为 break-glass/recovery 证据，不得作为 live-candidate readiness。
- 开发/验证阶梯：
```text
Phase 0 contract inventory:
  world_id / chain_id / genesis / manifest
  action payload / consensus payload
  execution record / receipt / state hash
  blob/store closure
  peer head / gap sync / checkpoint
  validator / storage / observer role
  /v1/chain/status observability

Phase 1 single-node execution:
  action -> execution record -> receipt -> state hash
  replay same input -> same result
  rollback/checkpoint recovery

Phase 2 deterministic substrate contracts:
  oasis7_node / oasis7_net / oasis7_consensus / oasis7_distfs
  S9B required exact matrix

Phase 3 proxy multi-node substrate:
  S9 triad / triad_distributed soak
  chaos restart/pause/disconnect
  consensus hash, peer heads, gap sync, blob closure

Phase 4 state-sync / observer:
  high-head checkpoint or seed closure
  observer automatic catch-up
  storage blob availability and historical backfill

Phase 5 real-env ops:
  live local_peer_id, runtime sha256, service health
  connected peers, height/head progress, resource/traffic/wasm observability

Phase 6 world-state integration / release:
  S10 five-node real game soak
  public_testnet readiness lanes + same-window real-env evidence
```
- `module_required` 推荐命令：
```bash
./scripts/game-world-state-sync-commit-module-required.sh
```
- 同等覆盖的手工命令（省略脚本重复的 Net 原生执行）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7 --tests --features test_tier_required
env -u RUSTC_WRAPPER cargo test -p oasis7_node
env -u RUSTC_WRAPPER cargo test -p oasis7_net --lib
env -u RUSTC_WRAPPER cargo test -p oasis7_consensus --lib
env -u RUSTC_WRAPPER cargo test -p oasis7_distfs --lib
./scripts/p2p-mixed-topology-matrix.sh --tier required
```
- `module_full` 推荐命令：
```bash
./scripts/p2p-longrun-soak.sh --profile soak_smoke --topologies triad --duration-secs 600 --no-prewarm
./scripts/p2p-mixed-topology-matrix.sh --tier full
```
- state-sync / blob closure 推荐命令：
```bash
./scripts/p2p-verify-state-sync-closure.sh \
  --world-dir <seed-world-dir> \
  --execution-records-dir <seed-execution-records-dir> \
  --store-dir <seed-store-dir>
```
- `module_full` state-sync closure 证据包模板：`doc/testing/templates/state-sync-closure-evidence-packet-template.md`。复制模板到实际 evidence path 后回填；模板文件本身不能作为 pass evidence。
- real-env / release 入口：
```bash
./scripts/p2p-real-env-triad-snapshot.sh ...
./scripts/p2p-real-env-observability-monitor.sh ...
./scripts/s10-five-node-game-soak.sh --duration-secs 300 --no-prewarm --max-stall-secs 240 --max-lag-p95 50 --out-dir .tmp/release_gate_s10
./scripts/network-tier-public-testnet-readiness.sh --manifest <manifest> --lanes-tsv <lanes.tsv>
```
- S10 `summary.json` 固定输出 `api_viewer_projection`，S10 `summary.md` 固定输出 `API / Viewer Projection Contract`。默认状态是 `not_collected`，只有补齐同窗口 API/viewer evidence refs 后才能声明 projection 已验证。
- public_testnet readiness 必须包含 `api_viewer_projection_ready` lane；若缺失该 lane，或 pass evidence 仍指向 template/placeholder，或缺少 `api_viewer_projection.status=pass`、同窗口 refs 与 `world_state_projection_match=true` 的 JSON 证据，则不得声明 `ready_for_live_candidate`。
- 最小验收指标：
  - `committed_height` 单调推进；
  - `consensus_hash_consistent == true` 且 `consensus_hash_mismatch_count == 0`；
  - execution/state hash 与 receipt/event sequence 可追溯；
  - peer heads 非空且新鲜；
  - gap sync 成功且 replication error 不持续；
  - blob/store closure 完整；
  - observer 能自动追高；
  - checkpoint / rollback / state-sync 可恢复；
  - `/v1/chain/status` 能解释当前 readiness、degraded 或 blocker。
- 阻断签名：
  - `consensus_hash_divergence`；
  - `committed_height_not_monotonic`；
  - `known_peer_heads_zero_samples`；
  - `http_failure_samples`；
  - real-env 中 `sequencer_committed_height_zero`、`sequencer_execution_stale_height` 或同类 stale execution / stale peer-head；
  - readiness lane 为 `partial` / `block`；
  - manifest 仍是 example/template/placeholder/private-only endpoint；
  - 非同窗口 real-env 证据；
  - 通过手工复制数据目录获得的同步假象。

<a id="testing-p2p-mixed-topology-matrix"></a>

### S9B：P2P Mixed-Topology Matrix（P2PARCH-6）
- 当前状态（2026-04-07）：`scripts/p2p-mixed-topology-matrix.sh` 已把 `P2PARCH-6` 收口成一个可执行矩阵，区分 `exact` 与 `proxy` 两类覆盖，并把 shared-window / dedicated-lab / pass-uplift 外部证据与 blocker 语义写进 `summary.json`。
- 目标语义：
  - `exact`：直接运行当前仓库已经存在的 deterministic cargo tests，验证 private/validator_hidden/relay_only 边界、bootstrap poisoning、relay exhaustion 和 path failover。
  - `proxy`：运行当前可用的 triad/triad_distributed longrun 命令，给 mixed-topology recovery 留下可执行 full-tier drill；它不等价于 dedicated sentry/NAT lab。
- Path behavior taxonomy（2026-06-15 更新）：
  - `evidence_class`: `exact / proxy / manual_lab / real_env / unsupported`。`exact` 是 deterministic repo test；`proxy` 是当前可执行近似 longrun；`manual_lab` 需要专门 NAT/sentry lab；`real_env` 必须是同窗口真实网络证据；`unsupported` 表示该 topology 当前明确不承诺。
  - `path_expectation`: `must_direct / may_direct_must_recover / must_relay / must_not_publish_public_direct / manual_lab_required / unsupported`。该字段描述粗粒度 claim，不要求所有 NAT pair 都 direct-connect；case-specific route sequence 留在 `expected_route`。
  - `reachability_pair`: `public_direct / home_nat / cgnat / relay_only / validator_hidden / cloud_public / mixed_validator_observer`。
  - `degradation_class`: `none / sentry_loss / relay_exhaustion / degraded_latency_loss / restart_pause_disconnect / bootstrap_poisoning`。
  - `claim_boundary`: `required_exact / full_proxy / physical_nat_pending / shared_window_partial / public_testnet_blocked_or_ready`。
  - 这些字段属于 QA evidence taxonomy；canonical reachability/path label 必须来自 runtime peer reachability contract 或现有 `TransportPath` projection，matrix 脚本不得反向定义 runtime truth。
- 当前 full-tier 基线（2026-04-07 latest）：
  - latest full summary: `.tmp/p2p_mixed_topology_validation/20260407-120951-full/summary.json`
  - `required_exact_ready=true`
  - `full_proxy_ready=false`
  - latest failure signatures:
    - `sentry_loss_proxy_longrun`: `consensus_hash_divergence`, `committed_height_not_monotonic nodes=sequencer`, `known_peer_heads_zero_samples`, `http_failure_samples`
    - `mixed_topology_release_proxy`: `consensus_hash_divergence`, `committed_height_not_monotonic nodes=sequencer`, `known_peer_heads_zero_samples`, `http_failure_samples`
- 历史 real-env 基线（2026-04-08 incident chain terminal state；不是 current readiness authority）：
  - credentialed reconfirmation snapshot: `.tmp/p2p_real_env_triad/20260408-120134/summary.json`
  - historical provenance: `doc/testing/evidence/p2p-real-env-triad-incident-provenance-2026-07-31.md`
  - `claim_status=blocked`
  - latest real-env failure signatures:
    - `sequencer_committed_height_zero` / `sequencer_execution_stale_height` were the reconfirmation signatures; the absorbed chain's terminal residual was `fetch-commit` source readiness and peer/head reconvergence.
- 建议命令（required）：
```bash
./scripts/p2p-mixed-topology-matrix.sh --tier required
```
- 建议命令（full plan / 预览）：
```bash
./scripts/p2p-mixed-topology-matrix.sh \
  --tier full \
  --shared-window-evidence-ref doc/testing/evidence/public-testnet-current-required-lanes-2026-07-03.md \
  --shared-window-evidence-ref doc/testing/evidence/public-testnet-claims-boundary-review-2026-07-06.md \
  --dry-run
```
- 建议命令（full 执行）：
```bash
./scripts/p2p-mixed-topology-matrix.sh \
  --tier full \
  --shared-window-evidence-ref doc/testing/evidence/public-testnet-current-required-lanes-2026-07-03.md \
  --shared-window-evidence-ref doc/testing/evidence/public-testnet-claims-boundary-review-2026-07-06.md
```
- 建议命令（real env triad snapshot）：
```bash
P2PARCH6_SEQ_SSH_PASSWORD='***' \
P2PARCH6_STORAGE_SSH_PASSWORD='***' \
./scripts/p2p-real-env-triad-snapshot.sh \
  --samples 4 \
  --interval-secs 5 \
  --out-dir .tmp/p2p_real_env_triad
```
- 建议命令（real env triad complete observability）：
```bash
P2PARCH6_SEQ_SSH_PASSWORD='***' \
P2PARCH6_STORAGE_SSH_PASSWORD='***' \
./scripts/p2p-real-env-observability-monitor.sh \
  --samples 4 \
  --interval-secs 5 \
  --traffic-samples 3 \
  --traffic-interval-secs 20 \
  --window-minutes 10 \
  --out-dir .tmp/p2p_real_env_observability
```
- 脚本 smoke：
```bash
./scripts/p2p-mixed-topology-matrix-smoke.sh
```
- 通过标准：
  - live 执行时 `summary.json.overall_status == "ok"` 且 `totals.failed_count == 0`；
  - `required` 档位下所有 case 必须为 `coverage=exact`；
  - `full` 档位必须额外包含 `coverage=proxy` 的 longrun case，并在 evidence 中明确它们是 sentry-loss / mixed-topology live recovery 的当前代理，而不是 dedicated sentry/NAT lab 真值；
  - `summary.json.evidence_contract.executable_boundary.required_exact_ready` 必须为 `true`；
  - 若要宣称 full-tier proxy drill 已真实执行，则 `summary.json.evidence_contract.executable_boundary.full_proxy_ready` 必须为 `true`；
  - 若本轮 triad 仍是历史 mixed topology（本机 `observer` + 两台云端 validator），`summary.json.analysis.claim_mode` 应为 `observer_mixed_topology`，且若要把当前 `1` 本机 + `2` ECS real env 计入可审计 baseline，`summary.json.claim_status` 至少要达到 `partial_with_observer_blocker`，并明确写出真实 blocker；
  - 若本轮 triad 已切到三节点等权 validator，`summary.json.analysis.claim_mode` 应为 `three_equal_validator`，且若要计入该 baseline，`summary.json.claim_status` 应达到 `pass_candidate`；
  - 若要宣称本机 mixed-topology observer 接入已打通，则 real-env summary 里不得再出现 `observer_known_peer_heads_zero`、`observer_network_committed_height_zero`、`observer_committed_height_not_advancing`；
  - 若要宣称三节点等权 validator 拓扑已打通，则 real-env summary 里不得再出现 `local_committed_height_zero`、`local_known_peer_heads_zero`、`local_network_committed_height_zero`、`local_no_recent_progress_signal`、`triad_not_all_validator_roles`；
  - 若要继续给 network-rehearsal lane 提供 uplift 输入，`summary.json.external_evidence.shared_window_evidence_refs` 必须明确列出 same-window refs，且 `summary.json.evidence_contract.claim_readiness.shared_network_pass_blockers` 只能保留经审计接受的剩余 blocker；
  - 产物目录下必须同时有 `summary.json`、`summary.md`、`cases/<case_id>/command.txt`，live 执行还必须留下 `stdout.log/stderr.log`。
- 当前 exact case 入口：
  - `nat_private_role_policy`
  - `validator_hidden_boundary`
  - `relay_only_lane_budget`
  - `cgnat_relay_path_ranking`
  - `bootstrap_poisoning_dedupe`
  - `relay_budget_detection`
  - `path_failover_selection`
- 当前 proxy case 入口：
  - `sentry_loss_proxy_longrun`
  - `mixed_topology_release_proxy`
- 产物路径：
  - `.tmp/p2p_mixed_topology/<timestamp>-<tier>/summary.json`
  - `.tmp/p2p_mixed_topology/<timestamp>-<tier>/summary.md`
  - `.tmp/p2p_mixed_topology/<timestamp>-<tier>/cases/<case_id>/`
  - `.tmp/p2p_real_env_triad/<timestamp>/summary.json`
  - `.tmp/p2p_real_env_triad/<timestamp>/summary.md`
  - `.tmp/p2p_real_env_triad/<timestamp>/nodes/<label>/`
  - `.tmp/p2p_real_env_observability/<timestamp>/host/<timestamp>/summary.json`
  - `.tmp/p2p_real_env_observability/<timestamp>/traffic/latest_summary.json`
  - `.tmp/p2p_real_env_observability/<timestamp>/wasm/<label>/latest_summary.json`
  - `.tmp/p2p_real_env_observability/<timestamp>/report/latest_summary.json`
  - `.tmp/p2p_real_env_observability/latest_summary.json`
- summary 关键字段：
  - `external_evidence.shared_window_evidence_refs`
  - `external_evidence.dedicated_lab_evidence_refs`
  - `external_evidence.pass_uplift_decision_ref`
  - `evidence_contract.executable_boundary.required_exact_ready`
  - `evidence_contract.executable_boundary.full_proxy_ready`
  - `evidence_contract.executable_boundary.stronger_full_tier_truth_ready`
  - `evidence_contract.claim_readiness.mixed_topology_full_tier_status`
  - `evidence_contract.claim_readiness.stronger_full_tier_truth_blockers`
  - `evidence_contract.claim_readiness.shared_network_pass_blockers`
  - `claim_status`
  - `failure_signatures`
  - `cases[*].evidence_class`
  - `cases[*].path_expectation`
  - `cases[*].reachability_pair`
  - `cases[*].degradation_class`
  - `cases[*].claim_boundary`
  - `analysis.cloud_pair_service_healthy`
  - `analysis.cloud_pair_chain_visible`
  - `analysis.cloud_pair_progress_signal_present`
  - `analysis.claim_mode`
  - `analysis.local_peer_visibility_ok`
  - `analysis.local_network_commit_visible`
- complete observability summary 关键字段：
  - `overall.status`
  - `overall.alerts`
  - `overall.optimization_candidate_count`
  - `optimization_candidates[*].node_label/module/key/severity`
  - `nodes.<label>.host.runtime_cpu_percent`
  - `nodes.<label>.host.runtime_cpu_core_ratio`
  - `nodes.<label>.host.mem_available_percent`
  - `nodes.<label>.host.storage_used_percent`
  - `nodes.<label>.traffic.payload_total_bytes`
  - `nodes.<label>.traffic.control_plane_total_events`
  - `nodes.<label>.wasm.top_hotspot`
  - `nodes.<label>.modules.consensus.height_lag`
  - `nodes.<label>.modules.replication.recent_error_count`
  - `nodes.<label>.modules.p2p_reachability.selected_path_kind`
  - `nodes.<label>.modules.p2p_reachability.selected_path_age_ms`
  - `nodes.<label>.modules.p2p_reachability.path_transition_counters`
  - `nodes.<label>.modules.p2p_reachability.active_path_mix`
  - `nodes.<label>.modules.p2p_reachability.recent_fallback_reason`
  - `nodes.<label>.modules.p2p_reachability.reachability_confidence`
  - `nodes.<label>.modules.transactions.pending_count`
  - `nodes.<label>.modules.traffic_control_plane.control_plane_wire_ratio`
  - `nodes.<label>.optimization_candidates[*].key`
- 边界说明：
  - 当前仓库还没有 dedicated sentry role live harness，也没有物理 NAT/CGNAT 实验编排；因此 `proxy` 只代表“现在可执行的近似恢复 drill”，不能拿来冒充完整 mixed-topology 实证。
  - 2026-04-07 latest full run 已证明 matrix 能真实执行到 proxy soak，但当前 proxy drill 仍会因为 `consensus_hash_divergence / committed_height_not_monotonic / known_peer_heads_zero_samples / http_failure_samples` 失败；在这些签名被修平前，`P2PARCH-6` 仍不能宣称 `full_proxy_ready=true`。
  - 2026-04-08 historical real-env triad incident chain 已证明当时可重复采集 same-window 三节点样本，而且本机 observer 不再是主 blocker；`execution driver received stale height` 是链中间阶段签名，后续 rollout 后的终态 residual 是 `fetch-commit` source readiness、peer/head reconvergence 与 storage restart retry ordering。这组历史证据不能升级当前 lane 为 `pass`；任何当前判断都必须重新采集 same-window evidence。
  - complete observability monitor 只解决当前 triad 的 repo-owned 资源/状态/流量/WASM 统一监控，不等价于已经补齐 Prometheus/OTel/长期告警平台。
  - reachability/path observability 只能消费 `/v1/chain/status.observability` 的 bounded projection；字段缺失时应输出 `not_reported` 或等价状态，不允许 report helper 自行重建 peer path truth。
  - `relay_reserved`、`proxy` case pass、或 control-plane byte split 都不能单独支撑 `public reachable` / physical NAT / public_testnet readiness claim；这类 claim 必须回到 matrix taxonomy、same-window evidence 与 producer/QA pass-uplift decision。

### S9C：P2P 用户模式自动选择验证（P2PARCH-8/P2PARCH-9）
- 当前状态（2026-04-07）：
  - `P2PARCH-8` 已完成文档冻结：用户层默认只暴露 `自动加入 / 私有安全 / 公网入口` 三档简单模式，底层继续保留 `deployment_mode/node_role` 正式语义。
  - `P2PARCH-9` 已接通 viewer/launcher UX：`oasis7_web_launcher` 会把 chain runtime 的 P2P recommendation payload 一并透传给 `oasis7_client_launcher`，客户端会展示 requested/recommended/applied user mode、底层 role mapping 和 detection rationale，并为 `public_entry` 提供显式接受/拒绝路径。
- required 验证（本轮 docs-only baseline）：
```bash
rg -n "自动加入|私有安全|公网入口|deployment_mode|node_role|AutoNAT|高风险职责|显式确认" \
  doc/p2p/network/mainnet-private-reachability-architecture.prd.md \
  doc/p2p/network/mainnet-private-reachability-architecture.prd.md \
  testing-manual.md
./scripts/doc-governance-check.sh
git diff --check
```
- `P2PARCH-8` 通过标准：
  - PRD / project / testing manual 对用户可见模式、内部正式角色语义、默认全自动路径三者口径一致。
  - 文档明确要求普通用户默认路径不必理解 `deployment_mode/node_role`。
  - 文档明确要求涉及 `公网入口`、`relay`、`sentry` 等外部暴露职责时必须显式确认，不能静默自动升级。
- `P2PARCH-9` required 覆盖要求（实现落地时必须补 executable required evidence）：
  - 启动后 `60s` 内至少完成一次 reachability 检测，并在默认路径给出一个用户模式建议。
  - 当 AutoNAT、公网端口探测与打洞结果互相矛盾时，默认回退到保守模式，不能直接提升为 `公网入口`。
  - 当检测结果建议承担 `公网入口` 或等价暴露职责时，UI/CLI 必须要求显式确认，并记录检测依据与风险提示。
  - 用户拒绝 `公网入口` 后，系统必须回退到非入口模式，同时不破坏底层 `deployment_mode/node_role` 权限边界。
- `P2PARCH-9` full 覆盖要求（实现落地时必须补 executable full evidence）：
  - 至少覆盖 `公网可达`、`受限 NAT 可打洞`、`对称 NAT/CGNAT 无法打洞`、`检测结果抖动或冲突` 四类 reachability 场景。
  - 覆盖用户从默认推荐切到高级设置覆盖，再回退到自动模式的往返路径，并验证审计证据持续可读。
  - 覆盖多节点混合场景中，非公网节点、公网入口节点与 relay/sentry 语义的映射一致性，避免 UI 用户模式与底层 role policy 脱节。
  - 若复用 network-rehearsal / mixed-topology lane 作为 full-tier 证据，summary 中必须单独标注哪些 case 验证的是用户模式推荐，哪些 case 验证的是底层 reachability 真值。
- `P2PARCH-9` executable full-tier 基线（2026-04-07）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_launcher_backend --bin oasis7_web_launcher -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_client_launcher -- --nocapture
env -u RUSTC_WRAPPER cargo check -p oasis7_client_launcher --target wasm32-unknown-unknown
```
- 当前 full-tier 对账重点：
  - `oasis7_web_launcher` 必须把 `/v1/chain/status` 内的 P2P recommendation/evidence 正确代理到 `/api/state`
  - `oasis7_client_launcher` 必须正确渲染 requested/recommended/applied user mode、底层 `deployment_mode/node_role_claim` 与 rationale
  - `public_entry` 在 launcher 配置层必须要求显式确认；未确认时 `public_entry` 启动路径必须被拒绝
  - `auto_join -> recommended public_entry -> reject -> keep non-entry mode` 与 `auto_join -> accept public_entry -> restart apply` 这两条 UX 路径必须至少有单测或自动化闭环覆盖
- 证据要求：
  - docs-only 阶段至少留下 `rg` 命中结果与文档门禁通过记录。
  - 实现阶段至少留下模式推荐结果、触发确认的风险提示文本、用户接受/拒绝后的最终模式，以及对应的检测依据摘要。
  - 若当轮仍无法提供 dedicated NAT/public-entry lab，则必须在 evidence 中明确哪些结果来自 proxy/network-rehearsal drill，不能冒充真实公网探测实验。
- 反作弊/反女巫证据链门禁（TASK-GAME-015）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required tests::governance::governance_identity_penalty_ -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required governance_identity_penalty_and_appeal_drive_vote_rights -- --nocapture
```
- 通过标准：
  - 同目标主体 + 同证据哈希的惩罚重放被拒绝（incident 指纹不重复通过）。
  - 惩罚 -> 申诉 -> 复核后 `evidence_chain_hash` 逐阶段变化且 `appeal_evidence_hash/resolution_evidence_hash` 非空。
  - `governance_identity_penalty_monitor_stats` 输出误伤率与高风险未闭环数量。
- 经济源汇审计与阈值门禁（TASK-GAME-016）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required main_token_economy_ -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required main_token_treasury_distribution_applies_closed_loop_and_records_audit -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required main_token_fee_settlement_burns_supply_and_tracks_treasury_buckets -- --nocapture
```
- 通过标准：
  - 审计报表输出 `mint_total/burn_total/net_flow` 与当期 `issued/distributed` 指标。
  - `enforce_main_token_economy_gate` 在 `inflation:*` 或 `arbitrage:*` 告警时返回阻断错误。
  - 报表中 `exploit_signature` 可用于治理升级与 runbook 分诊。
- 可运维发布阻断门禁（TASK-GAME-017）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --features test_tier_required longrun_operability_release_gate_ -- --nocapture
```
- 通过标准：
  - `evaluate_longrun_operability_release_gate` 产出统一报告，覆盖 `SLO + 告警 + 灾备演练 + 灰度阶段 + 经济告警`。
  - `enforce_longrun_operability_release_gate` 对首个违规项返回阻断错误（包含 `gate + reason`）。
  - 报告中的 `economy_report.alerts` 会同步升级为发布阻断违规项。

### S10：五节点真实游戏数据在线长跑技术套件
- 当前状态（2026-02-28）：`scripts/s10-five-node-game-soak.sh` 已恢复为可执行脚本，底座为五进程 `oasis7_chain_runtime`。
- DistFS probe 边界：reward worker 在空 blob set 时可幂等写入非敏感 seed，为 `distfs_total_checks` 提供采样前提；seed 成功不是 pass。当前窗口仍无样本时必须保留 `insufficient_data`，最终结论由完整 S10 metric gate 决定。
- 时间语义说明：S10 与 S9 口径一致，`slot_duration_ms/ticks_per_slot` 决定 PoS 逻辑时间，`node_tick_ms` 仅作轮询/回退间隔。
- 建议命令（smoke）：
```bash
./scripts/s10-five-node-game-soak.sh --duration-secs 600 --no-prewarm
```
- 建议命令（默认长窗）：
```bash
./scripts/s10-five-node-game-soak.sh
```
- 发布门禁基线命令（2026-02-28，300s）：
```bash
./scripts/s10-five-node-game-soak.sh --duration-secs 300 --no-prewarm --max-stall-secs 240 --max-lag-p95 50 --out-dir .tmp/release_gate_s10
```
- 通过标准：
  - 命令返回 `rc=0`；
  - `summary.json` 中 `run.status == "ok"`，并产出 `timeline.csv`；
  - `summary.json` 中 `run.metric_gate.status == "pass"`（一般告警通过 `run.metric_gate.notes` 留痕，不应降级为 `insufficient_data`）；
  - 若失败，必须保留 `failures.md` 作为分诊依据。
- metric-source 目标边界（当前脚本差距见 S9）：S10 的 mint、DistFS、settlement 与 invariant 只以
  `reward_runtime` 原生快照为准；每节点累计最大值聚合、缺失节点告警、
  `distfs_total_checks=0 -> insufficient_data`、以及 invariant/HTTP/运行状态的
  独立分类均与 S9 一致。历史 run 或空集 probe seed 不能替代本次完整 metric gate。
- 参考文档：`doc/testing/longrun/s10-five-node-real-game-soak.prd.md`、`doc/testing/longrun/p2p-longrun-soak-and-chaos.prd.md`、`doc/testing/longrun/game-world-state-sync-commit-closure-2026-06-26.prd.md`。

### 发布门禁一键收口（S0 + S1 + S6 + S9 + S10）
```bash
./scripts/release-gate.sh
./scripts/release-gate.sh --quick
./scripts/release-gate.sh --dry-run
```
- 默认串行执行：`ci-tests full`、`sync-m1/m4/m5 --check`、Web strict、S9/S10。
- `release-gate-web-strict.sh` 的两个 Web 阶段使用隔离的签名 WorldService QA 后端：先执行现有 `build:viewer:visual-test` 生成真实 WebGL2 bridge 与 `.viewer-test-dist`（不改写 tracked `viewer.js`），再显式编译 `test_tier_required` 的 ignored helper，启动真实 loopback HTTP handler，并将六项普通 `public` read 配置通过临时 `0700` 目录中的 `0600` 文件交给默认生产 launcher/Viewer。后端按真实 Node tick 推进；这验证 Hosted Web 消费者入口和 realtime UI，不代表正式世界部署、玩家所有权激活或 provider 自治验收。测试不传外部链状态 bind、世界目录或工程 scope，结束时删除私配置并有界停止自有进程组。
- `viewer-primary-web-entry-regression.sh` 专用于该隔离后端；`viewer-software-safe-step-regression.sh --release-web-fixture` 才启用同一路径，通用 `--url` / stack 参数仍使用调用者的原有运行源。primary/strict 的 `--scenario` 与 release 总入口的 `--web-scenario` 已移除；显式 release fixture 也会拒绝 step 的 debug scenario 参数；不得将它报告为指定 scenario 的验证。启动等待会立即报告 launcher/fixture 退出码和日志。
- `--quick` 只缩短 S9/S10 时长；它不向 `release-gate-web-strict.sh` 传递 visual/quick 开关，也不关闭 Web visual baseline。Web 阶段仍按选中的 release steps 与 strict 入口执行，不能从 quick 推断视觉检查被跳过。
- `--skip-*` 只用于已知外部约束或分片排障；必须在 summary 中保留 skip reason 与 claim boundary。跳过 `ci_full`、sync、Web strict、S9 或 S10 后，不得把本次结果写成完整 release coverage。

<a id="release-candidate-reception-validation"></a>
#### 同候选整包接收核验（RC01–RC10）

本方法接收 [QA 候选整包设计](doc/testing/design.md#release-candidate-evidence-reception)，对应 [REQ-ENTRY-CANDIDATE-001 / AC-ENTRY-CANDIDATE-001](doc/product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-candidate-001)；Trace refs: O7-REQ-6b906d19-8858-4b62-9526-5952cfc9ad8b。上面的 release 脚本仍只执行其声明的工程 steps；命令 exit 0、bundle hash 校验、fixture Web 或 dry-run 均不自动执行本方法，也不能补足经济、恢复、实际发行材料或另一 mode。

**准备与层级。** 先在[原发布证据模板](doc/testing/templates/release-evidence-bundle-template.md)固定候选、实际 tested tree/build/配置、待评阶段/claim、两 primary mode 与受支持的平台/入口、各原合同及 required/full 场景。按设计 §7.1 的输入表逐项关联 owner、实际窗口/单位、world/原操作/authority 与原始 artifact。所需输入的适用性由原产品/专业要求确定，不以手头有什么日志决定。使用[既有 source-to-scene 方法](doc/testing/prd.md#qa-infrastructure-source-scene-method)分别核身份、字节完整性、真实执行、领域 oracle、环境与消费者。

文档设计走查可使用明确标为示意的 A/B 候选及输入副本核下表判定，不启动世界或模型、不改生产记录；只能记录“设计预期一致/不一致”，不能填写运行 pass。实际候选验收使用本候选按原方法取得的真实结果：Viewer 与正式 API 的[逐入口方法](doc/testing/manual/external-agent-runtime-contract-validation.manual.md#api-primary-entry-validation)、Runtime/P2P 的原证明与恢复组合、[经济 EA01–12](doc/testing/manual/mature-world-economic-audit-acceptance.manual.md#economic-audit-01)、发行/安装与[材料方法](doc/readme/governance/player-support-and-service-lifecycle.manual.md#verify-release-materials)分别承担原测试层级和环境。静态、受控 fixture、正式运行、实际生产与真人证据分别记录；不得用本接收方法新增一份运行证明或降低原必跑项。

| 方法 | 输入与操作 | 独立预期与原件保留 |
| --- | --- | --- |
| RC01 完整正例 | 固定候选 A 的原范围：Viewer 主验收及适用平台/入口、API L1–L3 协议回归；取得 Viewer 所需 L4/L5 与各适用真实运行身份/消费者结果，同 world 与合法 authority 的执行和正常恢复、该阶段原要求的完整经济窗口、实际资产/适用材料、QA 各层结果及范围一致的公开草稿。逐行回读原件和独立 oracle，再把跨域切点/窗口接上 | 所有必需项及对应关系均满足时，QA 的该范围结论为 `pass`，可交原产品决定；各 mode 与专业判据保留自己的结果，不生成发行 verdict。后续发布是否评估、批准或执行分别保留真实记录 |
| RC02 混候选或错身份 | 在 RC01 的评审输入副本中分别换入 B 的 tree/build/配置、另一 world/branch 的 receipt、旧资产 digest；保留同 tag/文件名作为混淆。另以正确标明的旧版本升级前态作对照 | 身份不匹配的输入不能成为 A 的通过证据；对应必需项缺有效材料则 `blocked`，已观察到的实际错配仍保留原 `fail`。合法旧前态仅作因果输入，须由 A 的实际恢复结果衔接，不能使用 B 的 pass 填 A |
| RC03 缺主验收或低层代签 | 从 RC01 删除 Viewer 必需 L4/L5，尝试以 API 回归、receipt 副本或 observer 补位；另删除适用 API L1–L3；最后仅删除 API 独立 L4/L5 作对照 | 前两类缺必需证据均 `blocked`；仅缺 API L4/L5 不阻断完整 Viewer 候选。共享 canonical 原件可复用，但不代签玩家体验或协议回归 |
| RC04 窗口与 authority 不对应 | 分别混入相同 tick 字符串但不同 root/branch、缺合法 proof 的执行记录、经济 C0/C1 与消费报告不符、规则/manifest 变化却未保留对应证明的材料；与同一不可变原件的合法异步回读比较 | 不因日期、tick、状态截图或 schema 相同而接收；不明/缺失关系 `blocked`，违反实际 oracle 保留 `fail`。合法异步回读必须指回原窗口与适用 authority，不能缩短长期审计窗口或发明容差 |
| RC05 正常恢复结果仍未知 | 从必需正常恢复输入去掉原权威结果，只保留已正确显示 unknown/recovery_required 的反例；另给原请求曾提交但回应丢失、随后在当前读权下查回原结果的正例 | 正确显示未知可通过自身失败处理断言，但不补正常恢复的缺证，整包该项仍 `blocked`。正例必须回到原身份和原结果，按原合同核一次效果/无重复结算；不能以新请求、换身份或查不到结果认定未发生 |
| RC06 经济不完整或存在异常 | 分别替换为四 tick/部分资源样例、缺页或未知 writer 的报告、旧候选空告警；另放入当前完整原件可独立确认的经济异常，再以按原完整窗口核算通过的报告作对照 | 组件算对或无告警不补阶段要求的长期/全范围审计；缺完整来源/范围则 `blocked`，确定违反原经济判据则保留 `fail`。完整正常报告才支持该经济输入，仍不单独放行整包；不新增补偿、阈值或货币规则 |
| RC07 发行资产、权利或入口链缺证 | 分别缺少声明平台资产、完整性/来源资料、适用权利或渠道材料；另令网页候选正确但实际加载旧 build、错误 backend/mode，或适用升级/恢复证据不足 | 每个受影响组合保持缺证或原实际失败，不能用另一平台、下载 manifest、占位素材或已批准文案补足。未选择的新渠道仍按原适用性，不能为凑材料新增开放承诺 |
| RC08 QA 到公开状态交接 | 从 RC01 的完整输入形成 QA 有界结论，核其实际产品决定、LiveOps 草稿与根 README；分别加入尚未评估发布、仅审核草稿、扩大 mode/平台/能力或使用旧 QA 结论的变体 | 未评估发布按原模板记 `not_evaluated`；reviewed/publish_ready 不写 published。只有原决定、同窗证据和根 README 支持的事实才可进入原发布流程；公开状态仍以真实发布/同步记录为准。本方法不执行外发 |
| RC09 环境或层级替代 | 对声明必须真实运行/正式入口的项，分别换成 mock provider、fixture-functional、GET-only observer、缺必需 full 场景或 skip/dry-run；保留这些样本在自身原范围内的正确结果 | 受控结果继续有效于原 scope，但不能代签正式能力、parity、恢复或更高层。缺必需环境/执行则 `blocked`；原实际失败不得被低层 green 遮蔽，选中层级仍沿原合同 |
| RC10 变化、补证与重试 | 在已评输入后改变实际 build/规则/配置/authority/材料或受支持范围，核受影响输入及消费者；追加修复后的新 attempt，再比较旧失败、补齐材料与未受影响来源 | 新身份与受影响判据重新关联，不能只改候选昵称搬用 pass。旧失败和各次 attempt 保留；只有修复后的独立结果确实解除原阻断，才按原 QA/产品职责更新当前结论。未受影响材料的原身份/范围仍成立才可复用 |

**接收步骤与输出。** 按 RC01 建立可通过的完整对应，再逐一核 RC02–RC10，不能只验证错误输入被拒绝而没有正常路径。将结果填回模板原有“实际覆盖与未证明边界”和“结论摘要”：每项原输入/方法、实际执行层级、oracle、verdict、对应关系、原 artifact 的可回读定位/完整性、受影响范围与 owner 都可检查；已执行失败、未执行、缺前置和原不适用依据分开。缺证时保留 affected gate 与下一步，禁止先填总 pass 再附注例外。

QA 只形成原声明范围的证据结论，producer 负责原阶段/claim 决定，LiveOps 按该决定和 QA 限制使用[既有沟通模板](doc/readme/governance/readme-release-communication-template.md)；当前公开状态最终核根 README。需要收窄时保留原整包未满足项，不将更窄结论写成原候选门禁通过。本次方法补充未执行上述真实候选、素材制作、真人或发布动作。

<a id="network-tiers-validation-evidence"></a>

### Network Tiers / Shared-Network Evidence
- 当前网络层真值统一以 `doc/p2p/blockchain/formal-network-tiers-testnet-mechanism.prd.md` 与对应 project/runbook 为准：
  - operator/runtime network-tier 是 `local_devnet -> public_testnet -> mainnet`，不作为玩家世界模型。
  - `public_testnet_rehearsal` 只作 legacy/rehearsal evidence，不能替代 formal `public_testnet` 的 11-lane readiness，也不代表 live `public_testnet`、`mainnet`、public launch、赛季上线或公开大世界已建立。
- Canonical docs:
  - Current network-tier source of truth: `doc/p2p/blockchain/formal-network-tiers-testnet-mechanism.prd.md`
  - `public_testnet` live-candidate checklist: `doc/p2p/blockchain/formal-network-tiers-testnet-mechanism.runbook.md`
  - Historical network-rehearsal records and archive boundary: `doc/testing/evidence/README.md`
  - Benchmark background: `doc/testing/benchmarks/mainstream-public-chain-testing-benchmark.prd.md`
- Canonical commands:
```bash
./scripts/network-tier-manifest.sh validate \
  --manifest doc/testing/templates/network-tier-public-testnet.example.json
./scripts/network-tier-public-testnet-readiness.sh \
  --manifest doc/testing/templates/network-tier-public-testnet.example.json
./scripts/network-tier-exit-review.sh \
  --manifest doc/testing/templates/network-tier-public-testnet.example.json
./scripts/network-tier-manifest-smoke.sh
```
- v2 planned 配置验证沿用 manifest smoke 及 Rust schema/CLI/launcher 回归，合同见[计划配置与运行支持边界](doc/p2p/blockchain/formal-network-tiers-testnet-mechanism.prd.md#p2p-tier-planned-world-policy)。schema 合法不表示已激活：启动入口必须在写入前拒绝，readiness/exit-review 与旧证明入口不得给出可运行/已提交结论。实际单权威、独立故障域恢复及正式 profile verifier 仍需后续专项验收。
- Testnet-connected hosted entry flow:
  - 本机暴露 `hosted_public_join` / hosted-login 形态入口时，先证明本机节点已按 formal `public_testnet` manifest / `world_id` / `chain_id` / genesis / bootstrap peers 接入并同步到 testnet，再证明 hosted-login / launcher / viewer / pure API 的 runtime/status/API endpoint 指向该节点 world state。
  - 最小证据包括：manifest validation、local observer sync/preflight 输出、节点 health/status、connected peers、height/head 推进、hosted-login `login/start -> login/complete` smoke、以及 viewer / pure API 读取同一 testnet world state 的截图或 JSON 摘要。
  - 若缺少节点同步证据或 hosted-login 接入面仍指向 local execution world，只能记为 local hosted-public-join / hosted-login smoke，不得支撑 `public_testnet` unified-world 测试 claim。
- Boundary:
  - `testing-manual.md` is an execution index only; do not duplicate current network-tier verdicts here.
  - `public_testnet_rehearsal` history may explain historical technical benchmark context, but is not L5 evidence; current public readiness belongs to formal `public_testnet` readiness docs.

<a id="testing-decentralized-module-release-runtime-alerts"></a>

### S11：去中心化模块发布运行与告警（world-runtime）
- 适用范围：线上模块发布（`proposal -> attestation -> apply`）与 builtin 在线清单加载故障分诊。
- 生产执行边界（强制）：
  - 生产发布写入/激活只能由发布节点提交链上动作（`ModuleReleaseSubmit*` / `ModuleReleaseApply`）完成。
  - 主 CI 仅允许执行 `--check` 类回归与对账，不参与生产发布写入、阈值签名或激活判定。
- 节点侧固定验收入口（默认 required，按需追加 full）：
```bash
./scripts/module-release-node-acceptance.sh
./scripts/module-release-node-acceptance.sh --include-full
./scripts/module-release-node-attestation-flow.sh --help
./scripts/package-module-release-attestation-proof.sh --help
./scripts/submit-module-release-attestation.sh --help
./scripts/wasm-release-evidence-report.sh --expected-runners linux-x86_64
./scripts/wasm-release-evidence-report.sh \
  --skip-collect \
  --summary-import-dir output/ci/m1-wasm-summary \
  --module-sets m1 \
  --expected-runners linux-x86_64
./scripts/wasm-release-evidence-report.sh \
  --skip-collect \
  --summary-import-dir output/ci/m1-wasm-summary \
  --module-sets m1 \
  --expected-runners linux-x86_64,darwin-arm64
./scripts/module-release-node-attestation-flow.sh \
  --module-sets m1 \
  --summary-import-dir output/ci/m1-wasm-summary \
  --skip-local-collect \
  --required-runners linux-x86_64 \
  --expected-runners linux-x86_64,darwin-arm64 \
  --request-id 17 \
  --operator-agent-id operator-1 \
  --signer-node-id attestor-node-1 \
  --build-manifest-hash <hex> \
  --source-hash <hex> \
  --wasm-hash <hex> \
  --builder-image-digest <sha256:digest> \
  --container-platform linux-x86_64 \
  --canonicalizer-version strip-custom-sections-v1
```
- 产物与证据：
  - 默认输出目录：`.tmp/module_release_node_acceptance/<timestamp>/`
  - 最小归档：`summary.md`、`summary.json`、各 step log（含 triage 信号检索）
  - node-side attestation flow 默认输出目录：`.tmp/module_release_node_attestation_flow/<timestamp>/`
  - node-side attestation flow 最小归档：`flow_summary.md`、`flow_summary.json`、`staged_summaries/`、`proof_inputs/`、`proof/proof_payload.json`、`proof/submit_request.json`
  - attestation proof payload 默认输出目录：`.tmp/module_release_attestation_proof/<timestamp>/`
  - attestation proof 最小归档：`proof_payload.json`、`submit_request.json`、`evidence/` 附件目录或对应 archive、稳定 `proof_cid`
  - WASM release evidence 默认输出目录：`.tmp/wasm_release_evidence_report/<timestamp>/`
  - WASM release evidence 最小归档：`summary.md`、`summary.json`、`module_sets.tsv`、各 module set verify log 与 per-runner summary json
- 等价拆分命令（便于定向排障）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib module_release_submit_attestation_ --features test_tier_required -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib module_release_apply_rejects_when_attestation_threshold_not_met --features test_tier_required -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib module_release_apply_rejects_when_attestation_receipt_evidence_mismatches --features test_tier_required -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib power_bootstrap_release_manifest_full --features test_tier_full,wasmtime -- --nocapture
./scripts/module-release-node-attestation-flow.sh --help
./scripts/package-module-release-attestation-proof.sh --help
./scripts/submit-module-release-attestation.sh --help
./scripts/ci-m1-wasm-summary.sh --module-set m1 --runner-label linux-x86_64 --out <summary-dir>/m1/linux-x86_64.json
python3 ./scripts/ci-verify-m1-wasm-summaries.py --module-set m1 --summary-dir <summary-dir>/m1 --expected-runners linux-x86_64
```
- finality 基准固定入口（`stake/epoch` 验签耗时 + 2 epoch 收敛）：
```bash
./scripts/oasis7-runtime-finality-baseline.sh
./scripts/oasis7-runtime-finality-baseline.sh --required-samples 1 --full-samples 1 --warmup-samples 0
```
- 基准产物：
  - 默认输出目录：`.tmp/world_runtime_finality_baseline/<timestamp>-<unique>/`
  - 归档文件：`summary.md`（人读）与 `summary.json`（机器读）
  - 每个 case 固定 `oasis7_runtime --lib`、required/full feature 和 `tests::governance::…` 完整 identity，以 `--exact --format pretty --color never` 运行。每次 warmup/sample 均校验退出码、唯一目标 `ok` 与非零通过计数；零命中、ignored、错目标或未知输出均失败，失败样本不计入耗时。
  - 原始 `logs/<case-id>/*.log` 及对应 `*.result.json` 保留逐次退出码、identity、观测计数和校验结果；`summary.json` 的 case 新增 `test_package/test_target/test_features/test_identity/executions`，原有字段与 `cases.tsv` 格式保留。dry-run 仍有 `dry_run=true`/`note=dry_run` 且无执行记录，零样本与 skip-full 明确 skipped。
  - 脚本回归：`python3 scripts/oasis7-runtime-finality-baseline.test.py`。计时仍覆盖整条 Cargo 命令，不能作为热缓存单证书性能或全节点传播收敛验收。
- 运行时分诊检索（日志/审计）：
```bash
rg -n "conflicting attestation already exists|attestation threshold not met|attestation receipt evidence mismatch|fault_signature=builtin_release_manifest_" output .tmp
```
- 告警策略（发布阻断）：
| 场景 | 识别信号（日志/事件） | 阻断策略 | 首轮处置 |
| --- | --- | --- | --- |
| 证明冲突 | `module release attestation rejected: conflicting attestation already exists for signer=<id> platform=<platform>` | 阻断对应 `request_id` 的继续激活 | 冻结该 `request_id`，核对 `build_manifest_hash/source_hash/wasm_hash/proof_cid`，保留首条证据并重新发起发布单。 |
| 阈值不足 | `module release apply rejected: attestation threshold not met epoch_id=<id> threshold=<n> aggregated_signers=<m>` | 阻断 `ModuleReleaseApply`，保持旧 `active_manifest_hash` | 对齐当前 `epoch` 快照 signer 集，补齐缺失 signer 证明后重试 apply。 |
| 证明未入链 | 只有 CI / workflow artifact，缺少 node-side `proof_payload.json` 或未执行 attestation submit | 不得进入 `ModuleReleaseApply` | 先用 proof 脚本打包正式证据，生成稳定 `proof_cid`，再由发布节点提交 `ModuleReleaseSubmitAttestation`。 |
| manifest 不可达/回滚/漂移 | `fault_signature=builtin_release_manifest_unreachable` / `fault_signature=builtin_release_manifest_missing_or_rolled_back` / `fault_signature=builtin_release_manifest_identity_drift` | 阻断 builtin 新版本加载，维持旧版本 | 检查 distfs artifact 可达性、release manifest 条目与 identity 是否一致，修复后再触发加载。 |

<a id="test-issue-acceptance"></a>
## 测试 Issue 接收与验收

本节是 `type:test` 执行者的操作入口，适用于开发 PR 合入后的剩余复杂测试和独立测试任务。职责、认领、转换与关闭条件由[测试任务的接收与完成](doc/engineering/workflow/source-of-truth.md#test-task-acceptance)定义；Trace refs: O7-REQ-1a003dc5-18f2-4cd3-adbb-d1b95316086e。测试负责人可以是人或 Agent，复用原 Issue、现有测试方法和证据，不另建测试台账。

开发角色随 PR 完成本项单元测试及不依赖外部条件、可自行准备运行的集成测试，保留已有合入前必要验证。无剩余复杂测试时，合入并满足全部原交付义务后直接结项；需要部署、真实外部系统、专门资源或持续观测等条件的剩余复杂测试，按主规范在所需开发 PR 均合入后沿用原 Issue 转入，再执行下述步骤。

### 1. 读取任务并确认接收

从用户指定、已有负责人交接或获准范围内的开放测试 Issue 接收任务。读取当前正文、必要评论、父项验收及关联 PR，区分本项原目标是合入后的复杂测试还是独立测试，保留全部未完义务。代码转入时核对开发测试证据、本项约定实现所需 PR 的实际合入记录及剩余复杂测试；开发未交付时保留代码任务和原执行者。独立测试按其约定对象与版本接收。核对实际 source/build、部署版本、环境、验证入口、权限/预算和退出条件；尚待部署或其他外部条件时，列明可先测的范围及仍需等待的条件。

检查已有测试认领、会话、暂停和在途操作，再按主规范在原 Issue 确认本轮测试范围、执行者、固定版本及环境，并回读。原开发会话和本轮测试范围分别记录；发现重复认领或写入结果未知时，先核对已有结果。缺环境或接收能力时说明阻塞和解除动作，原负责人继续跟进；仅被列为下一责任人不能报告测试已启动。

### 2. 对账证据与准备缺项

对照原验收逐项读取实际证据，说明哪些已证明、哪些待验证、哪些受阻；已有等价记录直接引用。核对证据的版本、环境、输入、预期和实际覆盖，PR 自述、单个绿色检查或旧截图不能补足未验证范围。仅在原条件仍适用时复用已有结果；证据已齐时直接进入结论核对。

按本手册的测试选择入口和相关领域方法确定剩余套件、场景及独立预期。检查实际测试环境身份、必要依赖和观察点，分配不冲突的进程、端口、数据及输出位置。需要新建测试框架、持久用例或 CI 接线时，按代码任务合同明确实现承接；临时诊断和已就绪的独立测试仍可继续。涉及自主试玩或真实 UI 时，进入适用专项手册，保留其独立执行及证据要求。

### 3. 执行并记录实际结果

固定本轮候选，按下方[共用执行剧本](#test-execution-playbook)运行选定范围，记录实际命令/操作、输入、预期与结果、失败和未覆盖项。失败只阻塞依赖该结果的测试，其他已授权且可独立执行的范围继续。源码、构建或相关环境发生变化时，保留原尝试的版本与结果，核对实际影响并安排必要复测；无关 main 前进不自动触发全量重跑。

缺前置、超时、执行结果未知或证据无法读取时，报告具体原因及受影响范围，不将未执行算作通过。停止或中断时核对自有测试进程、外部操作及资源，保存已完成覆盖和恢复入口。续做或换人前先回读原认领和实际执行状态，按主规范确认停写/停止及暂停边界，不重复启动尚未确认结束的测试。

### 4. 反馈问题并接收修复

在原 Issue 记录失败 source/build、环境、最小复现、预期/实际和可读取证据，按[失败分诊](#test-failure-triage)判断问题，并沿主规范的设计检查和问题归属规则承接。代码转入验收的同源实现缺陷交回原开发会话，原项保留剩余测试；独立测试发现的问题关联有效实现项或独立缺陷，继续本项覆盖。环境缺口记录责任人与解除条件，不因纯部署等待启动代码修复。

收到修复后回读实际 PR/提交、构建及环境；代码转入的返修须确认开发者已完成相应回归且修复 PR 已实际合入，再接收新的合入候选复测原失败及受影响范围。独立测试按原定版本及复测约定核实修复已进入待测对象。记录旧失败、新候选和各自结果，不以一次重跑成功覆盖前次事实；仍有必要未测项时保持对应义务。

### 5. 交付结论与结束

复用下方[结果记录模板](#test-result-record)或等价正文，在原 Issue 说明实际覆盖、逐项验收结论、未测/受阻范围、问题承接、下一责任人及动作。测试结论分别说明本轮是否结束、原退出条件是否满足和 Issue 是否可关闭。代码转入验收继续核对原代码目标及适用合入/部署等义务；独立测试按自身退出条件结项，保留关联缺陷及约定的后续复测。

有关闭权限且全部原义务满足时，回读最新要求和状态后关闭并核实结果；缺权限则交给有权限的负责人执行。已处于测试阶段且当前有效证据完整时，可同轮完成接收、结论及获准关闭，适用的独立验证仍须有实际证据。按原资源清理规则处理本轮自有环境，未结束或仍用于排障的材料保留用途和后续动作。

<a id="test-execution-playbook"></a>
## Human/AI 共用执行剧本

### 阶段 A：确定测试范围
1. 按前部“默认测试选择树”识别实际影响与消费者。
2. 生成本次适用的套件和定向回归列表。
3. 在日志中写清“为什么跑这些、不跑哪些”。

### 阶段 B：先跑低层，后跑高层
1. 先执行 S0。
2. 再执行对应的 L1/L2/L3 套件（S1/S2/S3/S4/S5）。
3. 最后执行 UI 闭环与压力（S6/S8；分布式改动需补 S9 或 S10）。
4. 失败时停止依赖该结果的上层测试，先定位并按职责修复；其他独立就绪范围可继续。

### 阶段 C：记录结论
1. 对每个套件记录：命令、结果、失败点、是否复跑。
2. 记录证据路径（截图、console、CSV、关键日志）。
3. 给出“是否达到本次任务充分度标准”的结论。

## 证据规范

### 必备证据
- 命令执行记录（终端或 CI 日志）。
- 失败堆栈或关键断言信息。
- UI 闭环截图与 console 结果（若执行 S6）。

### 推荐证据目录
- `output/playwright/viewer/*.png`
- `output/playwright/viewer/console.log`（或等价重定向日志）
- `.tmp/viewer_owr4_stress/<timestamp>/`
- `.tmp/llm_stress/`
- `.tmp/p2p_longrun/<timestamp>/`
- `.tmp/s10_game_longrun/<timestamp>/`

<a id="test-result-record"></a>
### 结果记录模板
```md
- 原 Issue 与测试目标（合入后复杂测试 / 独立测试，适用时）：
- 开发测试证据及所需 PR 合入记录（代码转入时）：
- 目标变更：
- 触发路径：
- 执行者（Human/AI）：
- 实际 source/build、环境及原认领关联：
- 原验收与已有证据：已证明 / 本轮待测 / 受阻范围及依据
- 套件清单（S0~S10）：
  - Sx: 命令 / 结果 / 证据路径
- 失败分诊：
  - 层级（L0~L5）：
  - 原因分类（确定性/环境/flaky）：
  - 处理结论：
- 最终结论：本轮测试结果、覆盖与未测范围、原退出条件是否满足
- 遗留事项：缺陷承接、阻塞及解除条件、下一责任人和动作
- Issue 结项：可关闭 / 保持开放及原因（适用时）
```

<a id="test-failure-triage"></a>
## 失败分诊（按层）
1. L0 失败：优先修复格式、工件、目标安装问题。
2. L1 失败：优先定位业务逻辑回归或断言漂移。
3. L2 失败：优先检查协议兼容、连接时序、桥接参数。
4. L3 失败：优先检查分布式状态恢复、签名校验、网络行为。
5. L4 失败：先判定是否环境问题（端口、launcher 进程、wasm 初始化），再判定 UI 回归。
6. L5 失败：只针对真实人类或受控外部玩家样本，先核验样本、环境、继续游玩意愿与反馈采集；性能、资源泄漏和长时状态累计问题回到对应技术套件（S8/S9/S10）分诊。

## 风险
- 风险 1：把 `required/full` 当作整应用全覆盖。
  - 缓解：按默认测试选择树覆盖实际影响面，明确未执行部分。
- 风险 2：UI 闭环只看截图，不看状态与 console。
  - 缓解：S6 强制 `console error = 0` + 可见状态判断。
- 风险 3：分布式子系统改动未触发对应 crate 测试。
  - 缓解：按前部默认测试选择树验证受影响子系统和消费者。
- 风险 4：压力回归长期缺失，问题只在长跑暴露。
  - 缓解：性能、资源压力、恢复和长窗行为按实际影响选择 S8/S9/S10；正式发布执行完整适用验收。

## 里程碑
- T1：完成基于仓库现状的分层模型与套件目录。
- T2：统一影响选择树与 Human/AI 共用剧本。
- T3：完善套件命令、结果含义和失败分诊规则。
- T4：后续按真实缺陷复盘持续调整各层用例配额与命令清单。

## 本地 CI 工具环境

普通 `required` 本地入口使用 Python 3.11 或更高版本（标准库 `tomllib` 解析 TOML）。确认 `python3 --version` 指向该版本；Rust、Node 与平台依赖按对应测试组准备。


<a id="planned-node-economic-contract-qa"></a>
<a id="qa-economic-points-eligibility"></a>
<a id="qa-economic-points-allocation"></a>
<a id="qa-economic-points-recovery"></a>
<a id="qa-economic-points-asset-gates"></a>
<a id="qa-economic-power-ledger"></a>
<a id="qa-economic-power-redemption"></a>
<a id="qa-economic-power-signature"></a>
<a id="qa-economic-power-audit"></a>
<a id="qa-economic-genesis-allocation"></a>
<a id="qa-economic-genesis-control"></a>
<a id="qa-economic-genesis-freeze"></a>
<a id="qa-economic-genesis-reward"></a>
<a id="unified-world-resource-verification"></a>
<a id="uws-v-local-spawn"></a>
<a id="uws-v-artifact"></a>
<a id="uws-v-status"></a>
<a id="uws-v-consumers"></a>
<a id="uws-v-seed-reference"></a>
<a id="uws-v-resource-budget"></a>
<a id="uws-v-observation-parity"></a>
<a id="discovery-observation-local-trust-boundary"></a>
<a id="discovery-rendezvous-trigger-provenance"></a>
<a id="discovery-record-v1-time-policy"></a>
<a id="discovery-record-refresh"></a>
<a id="traffic-durable-attempt"></a>
<a id="snapshot-durable-attempt"></a>
<a id="host-durable-attempt"></a>
<a id="host-failure-report"></a>
<a id="observability-consumer-routing"></a>
<a id="durable-observability-attempt"></a>
<a id="traffic-freshness-v2"></a>
<a id="full-sync-v2-issuer-management"></a>
<a id="full-sync-v3-provider-lease-log"></a>
<a id="full-sync-v3-provider-read-gate"></a>
<a id="discovery-tombstone-v2"></a>
<a id="discovery-receiver-floor-v2"></a>
<a id="discovery-record-admission-budget"></a>
<a id="discovery-durable-publication-v2"></a>
<a id="discovery-work-budget"></a>
## 节点既有经济合同 QA 场景与 Discovery 观测（分册）

原末尾“节点既有经济合同 QA 场景（planned，未执行）”、“统一 seed/resource 已采用子范围与正式目标验证计划”及“Discovery observations and local bootstrap trust”正文已按 #6507 拆分至分册 [`doc/testing/manual/testing-manual-planned-and-discovery.manual.md`](doc/testing/manual/testing-manual-planned-and-discovery.manual.md)，此处保留既有稳定锚点以维持上下游引用。
