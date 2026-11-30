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
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-1)。

<a id="release-candidate-reception-validation"></a>
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-candidate-reception-validation)。

#### 同候选整包接收核验（RC01–RC10）
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-2)。

<a id="network-tiers-validation-evidence"></a>
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#network-tiers-validation-evidence)。

### Network Tiers / Shared-Network Evidence
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-3)。

<a id="testing-decentralized-module-release-runtime-alerts"></a>
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#testing-decentralized-module-release-runtime-alerts)。

### S11：去中心化模块发布运行与告警（world-runtime）
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-4)。

<a id="test-issue-acceptance"></a>
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#test-issue-acceptance)。

## 测试 Issue 接收与验收
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-5)。

### 1. 读取任务并确认接收
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-6)。

### 2. 对账证据与准备缺项
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-7)。

### 3. 执行并记录实际结果
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-8)。

### 4. 反馈问题并接收修复
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-9)。

### 5. 交付结论与结束
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-10)。

<a id="test-execution-playbook"></a>
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#test-execution-playbook)。

## Human/AI 共用执行剧本
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-11)。

### 阶段 A：确定测试范围
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-12)。

### 阶段 B：先跑低层，后跑高层
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-13)。

### 阶段 C：记录结论
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-14)。

## 证据规范
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-15)。

### 必备证据
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-16)。

### 推荐证据目录
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-17)。

<a id="test-result-record"></a>
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#test-result-record)。

### 结果记录模板
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-18)。

<a id="test-failure-triage"></a>
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#test-failure-triage)。

## 失败分诊（按层）
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-19)。

## 风险
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-20)。

## 里程碑
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-21)。

## 本地 CI 工具环境
详见[发布与测试证据分册](doc/testing/manual/testing-manual-release-and-evidence.manual.md#release-evidence-section-22)。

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
