# world-runtime 文档索引

产品层归属：`world-runtime` 是“权威世界基础设施”的世界执行专业域权威，不形成并列产品入口。产品总导航见 `doc/product/README.md`，组合承诺见 `doc/product/world-infrastructure/prd.md`。

审计轮次: 11

- 想确认跨区到达、存储接收、所有权与 escrow 单次结算：[跨区物流与 escrow 结算设计](runtime/cross-region-delivery-and-escrow-settlement.design.md)。

## 从这里开始
- 想先理解 runtime 的可信边界、目标态与验收范围：`doc/world-runtime/prd.md`
- 想看当前活跃任务、阻断、测试层级与最新完成项：对应 GitHub task issue / Project。
- 想直接定位某个 runtime / wasm / module / governance 专题文件：`doc/world-runtime/prd.index.md`
- 想先看当前最关键的发布/构建专题：`doc/world-runtime/wasm/wasm-deterministic-build-pipeline.prd.md`
- 想看 WASM 全局 timing/status/window，或给单个模块补标准化 contract/perf 观测：`doc/world-runtime/wasm/wasm-observability-timing-metrics.prd.md`
- 想看模块 SDK 的 no_std、共享 wire 与 codec 兼容契约：`doc/world-runtime/wasm/wasm-sdk.prd.md`
- 想先看运行态体积、恢复与 retention 治理：`doc/world-runtime/runtime/runtime-storage-footprint-governance.prd.md`
- 想在完整历史前提下减少正式世界存储：[产品要求](../product/world-infrastructure/lossless-world-history-storage.prd.md)与[无损存储系统设计](runtime/formal-world-storage-efficiency.design.md)，覆盖物理共享/压缩、快照与索引演进、临时材料回收、迁移回滚及容量验收。
- 想以新格式建立状态与历史分离、增量写入及结构化 checkpoint：[增量世界状态存储设计](runtime/incremental-world-state-storage.design.md#iws-scope)。目标为新建世界，不要求旧数据兼容；当前为待实现合同，完整历史与恢复承诺继续适用。
- 想确认链 PoS 的时间锚、slot/tick 相位、控制面参数、missed accounting 与恢复边界：`doc/world-runtime/runtime/chain-pos-control-plane.prd.md`
- 想先看线上模块发布合法性与 binary-only 边界：`doc/world-runtime/module/online-module-release-legality-closure-2026-03-08.prd.md`
- 想进入治理事件、审计导出或收据安全专题：`doc/world-runtime/governance/README.md`
- 想确认治理、charter、工业工作、替代、levy、外部性、恢复项目或安全确认的权威协议：从[玩法权威协议设计](prd.index.md#gameplay-authority-protocols)按问题进入；各专题定义目标合同，实现与实际验收仍单独核对。
- 想确认同目标生产恢复比较、有界认可与有限物流机会、工业创建的模拟/试点/准入、有限许可与版税、合作前情境声誉、组织/岗位托管返还履历或 R&D 归因/份额转让：同样从[玩法权威协议设计](prd.index.md#gameplay-authority-protocols)进入各自专题；复用原工业工作、治理与合同来源，读取或发布不产生使用权和收益。
- 想核对有限扩展授权的当前有效范围、退出和原子替代：读[授权生命周期设计](runtime/governed-extension-lifecycle.design.md#des-wr-gr-lifecycle-001)，沿发布/激活、排程、后继完成与恢复消费者检查；原 PPE freeze、recipe 六态和许可保留独立职责。
- 想核对同候选/窗口的非 levy 资源流、经济变化及治理因果：读[成熟世界经济审计设计](runtime/mature-world-economic-audit.design.md)，使用完整且有界的权威来源，按原资源/账本独立核算；正式查询与 evidence 接线仍为目标能力。
- 想核对既有库存供给如何形成可归因的区域用途：读[有限区域贡献设计](runtime/mature-world-regional-contribution.design.md#contribution-need)，沿原 SC-31 输入需求、材料运输、独立下游用途与完整来源读面核对；原交付完成、用途已证和首次成长分别判断。
- 想核对参战与防御授权、真实损失、占领与安全提取、恢复和软赛季：读[冲突与连续性设计](runtime/chartered-conflict-assets-and-soft-season-continuity.design.md)及[地点权利与处置设计](runtime/location-tenure-and-disposition.design.md)；实际资产、地点建设权、历史和当前授权分别保持原权威，现有 native War 不代签目标能力。

- 想确认额外 Agent 的制造报价、资源与产能预留、生产、身份和控制权原子交付及恢复：[Agent 工业制造设计](runtime/agent-industrial-manufacturing.design.md)。
- 想确认紧急保供的授权包、冻结批次、跨授权需求记录、结算与退出：[紧急保供系统设计](runtime/emergency-supply-authorization-and-settlement.design.md)。
- 想确认组织解散、不活跃保护、reclaim/申诉与授权交接的技术边界：[组织连续性与处置设计](runtime/organization-continuity-and-disposition.design.md)。

## 入口
- PRD: `doc/world-runtime/prd.md`
- 设计总览: `doc/world-runtime/design.md`
- 当前任务入口: 对应 GitHub task issue / Project
- 文件级索引: `doc/world-runtime/prd.index.md`

## 入口分工
- `README.md` 只承担 landing page 职责：帮助读者决定先去 PRD、Git、PR 与实际 CI 记录、长表索引还是具体高频专题。
- `prd.md` 是模块权威规格入口，适合先理解 runtime 的确定性、WASM、治理、存储与发布边界。
- GitHub task issue / Project 是执行台账，适合确认当前仍在推进的 runtime / wasm 发布 / binary-only / traceability 任务；Git history 保留历史变更过程。
- `prd.index.md` 是精确检索索引，适合已经知道专题名后按文件名直达，不适合作为第一次进入模块时的首读入口。
- 高频专题文档承担专题真值：`wasm-deterministic-build-pipeline` 负责 Docker canonical build / receipt / release evidence；`wasm-observability-timing-metrics` 同时负责全局 timing/status/window 与 module-local spec/runner/template；`wasm-sdk` 负责 no_std、共享 wire 与 codec 兼容；`runtime-storage-footprint-governance` 负责 retention / GC / replay contract；`online-module-release-legality-closure` 负责线上模块发布合法性与默认安全边界。
- `chain-pos-control-plane` 是链 PoS 时间与控制面的唯一 runtime 专业 authority：它承接 slot/tick/time-anchor 当前合同，不替代节点运维、经济规则或发布判断。
- `formal-world-storage-efficiency` 承接正式持久世界完整历史的无损减存储目标与既有离线兼容工具；Stage S1 单权威 `CommandWal`（`O7W1`）/CoW 检查点/`DedupTable` 与冷归档路线以 `design.md#runtime-authority-commit-recovery-target` 和 `runtime/incremental-world-state-storage.design.md` 为准；既有 `runtime-storage-footprint-governance` 的本地窗口和历史样本不代替 Stage S1 或完整历史/独立故障域验收。

## 活跃阅读面边界
- 当前页只保留 `what / where / next / risk` 所需入口，不再直接平铺 runtime 高频专题长名单。
- 高频 active 入口保留在 `prd.md`、`prd.index.md` 与少量仍承担当前跨阶段判断职责的正式专题。
- `evidence/`、`templates/` 与 `checklists/` 继续保留可检索性，但默认从 `prd.index.md` 或具体专题路径按需进入；旧 2026-03 runtime handoff root 文档已退役删除，当前追溯改从正式 evidence、PR、实际验证记录与 Git history 进入。

## 模块职责
- 维护运行时主链路、存储治理、WASM 执行与模块发布口径。
- 维护 WASM Docker 确定性构建、工件 hash/identity/DistFS 分发与 runtime binary-first 消费口径。
- 汇总 runtime / wasm / module / governance / integration / testing 六类专题。
- 承接候选级证据、发布门禁指标与跨模块 runtime 收口事项。

## 按子域进入
- 运行时主链路、数值正确性、存储治理、retention 与 replay contract：`runtime/`。
- Docker canonical build、执行器、观测、SDK、sandbox 与 ABI 治理：`wasm/`。
- 模块生命周期、线上发布合法性、存储与订阅过滤：`module/`。
- 治理事件、审计导出与收据安全：`governance/README.md`。
- 候选级指标、soak、storage gate 与 profile consistency 采证：`evidence/`。

## 日期型文档的 claim boundary

- `evidence/` 下带日期的 `pass`、`ready`、`go`、`candidate` 与 soak 结论只绑定原始输入、代码和采样窗口；不得聚合为当前 runtime、storage、launcher、module legality 或 release readiness。
- Image2/截图只随其 parent evidence 作为 supporting artifact 保留，不单独证明当前可用性、兼容性、玩法或发布状态。
- `governance/zero-trust-governance-receipt-hardening-2026-02-26.*` 保留已完成治理决策的历史追溯，不是当前 finality、receipt trust 或 release hardening 证据。
- `module/online-module-release-legality-closure-2026-03-08.*` 是当前目标与验收合同，不是已实现能力声明；生产发布仍须由当轮 manifest、signature、epoch/finality、proof 与 release-node 证据重签。

本页不维护容易漂移的文件数量快照或子域长表。需要完整活跃专题清单时，进入 `doc/world-runtime/prd.index.md`；需要当前模块库存与热点二级目录概览时，运行 `./scripts/doc-inventory-report.sh`。

## 历史根入口
- root world-runtime legacy redirect shells 已删除。
- 旧 2026-03 runtime P0 candidate / T7.2 / T7.3 / T7.4 role handoff root 文档已退役删除；当前 runtime candidate、storage cadence、GC fail-safe 与 profile consistency 证据以 `evidence/`、PR、实际 CI 与评审记录（Issue 按需） 与 Git history 为准。
- 当前技术入口以本目录 `prd.md` 与 `prd.index.md` 为准；当前任务状态以 GitHub 为准。

## 共享约定
- 模块根入口、专题落位与 README/legacy redirect 的共享规则统一以 `doc/engineering/doc-governance/doc-structure-standard.design.md` 为准。
- runtime 行为、发布门禁或高频专题入口变化时，优先更新 `doc/world-runtime/prd.md` 与对应专题 PRD/design；新增专题后，再按需回写 `doc/world-runtime/prd.index.md` 与本目录“从这里开始”。任务状态和验收过程记录到 GitHub task issue。
