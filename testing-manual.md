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
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-1)。

### S0.5：本地提交 commit baseline（L0 + 轻量 support/viewer）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-2)。

### S1：核心 required 套件（L1）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-3)。

### S2：核心 full 套件（L1 + L2）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-4)。

### S3：应用主链定向套件（L1 + L2）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-5)。

<a id="s4b：governance-registry-drill（l4-前置-l4）"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#s4b：governance-registry-drill（l4-前置-l4）)。

<a id="governed-validator-admission-authentication-controlled-profile-v2"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#governed-validator-admission-authentication-controlled-profile-v2)。

<a id="动态集合-noderuntime-bft-v2-工程路径"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#动态集合-noderuntime-bft-v2-工程路径)。

<a id="本地-cas-retention-与-gc-协调"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#本地-cas-retention-与-gc-协调)。

### S4：分布式子系统套件（L3）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-6)。

### S4B：Governance Registry Drill（分册入口）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-7)。

### S5：Pixel World Bridge（Bevy）单测与 wasm 编译套件（L4A 前置）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-8)。

<a id="testing-s6-qa-receiver"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#testing-s6-qa-receiver)。

<a id="testing-web-ui-closed-loop-smoke"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#testing-web-ui-closed-loop-smoke)。

### S6：Web UI 闭环 smoke 套件（L4A）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-9)。

<a id="testing-software-renderer-scope"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#testing-software-renderer-scope)。

<a id="browser-functional-regression-validation"></a>
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#browser-functional-regression-validation)。

#### 受控浏览器功能回归核验（实施阶段）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-10)。

### S7：场景矩阵回归套件（L1 + L4）
详见[核心与 Viewer 测试套件分册](doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#core-viewer-suite-11)。

### S6.5：Chain Runtime Storage Profile / Gate 技术核验
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-1)。

<a id="storage-profile-retention-density-validation"></a>
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#storage-profile-retention-density-validation)。

#### S6.5.1：release_default 保留密度配置断言
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-2)。

### S8：长稳与压力技术套件
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-3)。

<a id="testing-p2p-storage-consensus-long-running"></a>
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#testing-p2p-storage-consensus-long-running)。

### S9：P2P/存储/共识在线长跑技术套件
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-4)。

<a id="s9a-gwsc-qa-receiver"></a>
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#s9a-gwsc-qa-receiver)。

### S9A：链上大世界状态底座自闭环
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-5)。

<a id="testing-p2p-mixed-topology-matrix"></a>
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#testing-p2p-mixed-topology-matrix)。

### S9B：P2P Mixed-Topology Matrix（P2PARCH-6）
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-6)。

### S9C：P2P 用户模式自动选择验证（P2PARCH-8/P2PARCH-9）
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-7)。

### S10：五节点真实游戏数据在线长跑技术套件
详见[长稳与分布式技术验证分册](doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#longrun-distributed-suite-8)。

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
