# 世界规则与核心玩法 — 既有节点经济合同结果接收

## 文档身份

- 结构裁剪：理由：按 #6507 从根 PRD 原第 8 节拆出承载既有节点经济合同逐项接收与状态摘要，不另设独立交互章节；范围：节点贡献积分、受限协议资产兑电与创世分配控制的产品接收边界；风险：多项专业技术承接与运行证据仍处于未核实或部分实现状态；映射：[产品目标与范围 Non-Goals][r22]、[玩家体验与决策边界][r22]、[核心要求接收][r9]、[验收与证据基线][r10]、[未决事项与残余风险][r9]

- 所属产品模块：世界规则与玩法系统
- 上位产品 PRD：[`prd.md`](prd.md)
- 生命周期：`active`
- Owner role：`producer_system_designer`
- Last reviewed：2026-12-19
- 专业域权威：[`doc/world-runtime/prd.md`](../../world-runtime/prd.md)、[`doc/p2p/prd.md`](../../p2p/prd.md)、[`doc/game/prd.md`](../../game/prd.md)、[`doc/world-simulator/prd.md`](../../world-simulator/prd.md)

本文按 #6507 原样承接根 PRD [`prd.md`](prd.md) 原第 8 节（既有节点经济合同的结果接收），保留全部既有 REQ/SC/AC 锚点、Trace ID 与验收边界。

## 设计适用性与生命周期闭合

- 设计判定：`simple-topic-exemption`（`PRD-only-sufficient`）。
- 设计适用性理由：本专题 PRD 按 #6507 从根 PRD [`prd.md`](prd.md) 拆出承载既有根成功标准/节点经济合同的逐项接收与状态摘要，不新增独立交互稿；对应专业系统设计与验证义务仍由各配对专业 `*.design.md` 承接。

## 8. 既有节点经济合同的结果接收

本节只为已经由下列 P2P 专业 SC/AC/DEC 采用的节点贡献、受限资产兑电和创世控制结果登记产品位置与唯一身份，不新增经济功能或面向所有玩家的收益承诺。原适用角色、阶段、前提、成功与拒绝条件、局部 PRD-ID、历史记录和演进计划全部保留。经济参数、公式、预算、额度、recipient/controller、vesting、签名规则、approved ledger、actual-value review、QA 和执行 authority 仍分别由原 P2P/runtime、README reward governance 与 QA 拥有；本根与 game 不取得新的调参、批准、发放或执行权。根只引用参数真值，不复制数值表。

消费/组合说明：[参与与权益分离](../player-entry-distribution/participation-and-recognition-boundaries.prd.md#req-entry-part-001)与[同候选发行门禁](../player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-candidate-001)继续拥有各自结果，本节不重复声明其身份。基础设施只提供[同输入确定性与原子拒绝](../world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)子范围，不能代替以下经济结果；epoch/node幂等不等同互斥intent lineage。PowerCredit路径不改starter支持、liquid starter OC或任何原有资源反补贴限制。下列条款不声称当前兑付、mint、奖励发放或生产可用；未取得完整证据前保持未核实。

<a id="economic-shared-baselines"></a>
> **本节状态卡共同基线、共享证据链与默认原验收约定：**
> - **共同接收与原验收边界**：各 `REQ-WR-ECONOMIC-*` 仅接收所链既有 P2P 专业接受关系列明的原条款（原角色与原验收不变）；除创世四卡外，其余八张积分/兑电状态卡的`剩余范围`均共同包含“完整专业技术承接和适用验收仍待核实”（单卡仅列专项排除边界）。各 `AC-WR-ECONOMIC-*` 均在所链原专业条件与场景适用的固定候选中逐项核验对应 `REQ` 的适用范围与成功标准，原验收成功/拒绝条件及测试层级不变，没有对应完整证据时保持未核实，且本验收均不授权执行经济操作。
> - **默认核对日期与静态审读基线**：未单独标注`核对日期与基线`的卡片默认固定 `2026-10-17` `3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9`；创世分配与控制两卡（`GENESIS-ALLOCATION` / `GENESIS-CONTROL`）固定 `2026-10-17`（`3c0a31a6` 源码及共用[创世设计 `mainchain-token-genesis-and-contributor-reward.design.md:22–107`](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/doc/p2p/token/mainchain-token-genesis-and-contributor-reward.design.md#L22-L107) + `0ec10379419b0aaedb9d16157b81c92f4e6e3495` 冻结清单快照）；创世冻结与奖励两卡（`GENESIS-FREEZE` / `GENESIS-REWARD`）固定 `2026-10-18` `main` `97ceafff06d0a76b79eef8e34fc4c49f470ceb05` 逐 Git blob 与行锚核对。全节均为只读静态审读环境，未运行业务测试、ceremony、QA 审计或链上操作，同候选 skipped CI 与测试定义不代签验收；各卡`系统设计依据`所链专业设计条款仅提供对应定位（除单卡另列补核结论外，存在链接不等于完整覆盖）。
> - **共享源码/测试定位链（`3c0a31a6`）**：
>   - `P-points-base`（`POINTS-*` 四卡共用积分结算与 worker 链）：[node_points.rs:175–300](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/node_points.rs#L175-L300)；[node_points_runtime.rs:325–381](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/node_points_runtime.rs#L325-L381)；[reward_runtime_worker.rs:325–349](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/reward_runtime_worker.rs#L325-L349)；[node_points.rs:557–580](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/node_points.rs#L557-L580)。
>   - `P-power-base`（`POWER-*` 四卡共用受限资产与发布准备链）：[node_points_settlement_publication.rs:27–95](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/node_points_settlement_publication.rs#L27-L95)（其中 `27–60` 亦供 `POINTS-ASSET-GATES` 共用，同文件 [137–160](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/node_points_settlement_publication.rs#L137-L160) 供 `POINTS-RECOVERY`、`POINTS-ASSET-GATES` 与 `POWER-SIGNATURE` 共用）；[reward_asset.rs:129–253](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/reward_asset.rs#L129-L253)；[reward_asset_core.rs:246–315](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/tests/reward_asset_core.rs#L246-L315)。

<a id="req-wr-economic-points-eligibility"></a>
### REQ-WR-ECONOMIC-POINTS-ELIGIBILITY：基础义务与合格额外贡献分离

Trace ID: O7-REQ-118e8c96-669b-4b11-bbec-a32831803e16

适用范围与成功标准：为自身 Agent 模拟是基础义务，不直接获奖励；代跑离线节点、世界维护、有效存储和合格在线仅按原专业规则进入积分计算。接收[既有专业义务][r1]。

- 对应验收：[AC-WR-ECONOMIC-POINTS-ELIGIBILITY][r10]。
- 系统设计状态：部分覆盖
- 系统设计依据：[基础义务与合格额外贡献分离有限设计](../../p2p/node/node-contribution-points.design.md#des-economic-points-eligibility)（配对设计 §2.1/#des-economic-points-eligibility/§11.1 已承接 `self_sim` 基础义务分离与代跑/维护/有效存储/合格在线计分边界；真实网络采样可信性与反女巫审计仍属外部前提）。
- 实现状态：部分实现
- 实现与验证依据：真实build_settlement仅计算代跑/维护，self_sim用于基础义务惩罚；完整采样可信性与所有角色画像运行未核实。源码/测试定位：[`P-points-base`](#economic-shared-baselines)。
- 剩余范围：同[待核基线][r8]；不能推出所有玩家获益、实际采样可信或公开网络安全。

<a id="ac-wr-economic-points-eligibility"></a>
### AC-WR-ECONOMIC-POINTS-ELIGIBILITY：基础义务与合格额外贡献分离的原验收

Trace refs: O7-REQ-118e8c96-669b-4b11-bbec-a32831803e16；覆盖要求：[REQ-WR-ECONOMIC-POINTS-ELIGIBILITY](#req-wr-economic-points-eligibility)。

在[原专业条件与场景][r1]适用的固定候选中按[原验收约定][r8]逐项核验上条基础义务与合格额外贡献分离；实际证据至少保留原贡献画像、输入、资格与得分对账，不能推出所有玩家获益、实际采样可信或公开网络安全。

<a id="req-wr-economic-points-allocation"></a>
### REQ-WR-ECONOMIC-POINTS-ALLOCATION：固定双池的确定性且不重复分配

Trace ID: O7-REQ-1bd30efb-22b7-403e-94f6-fe0a2efde4a2

适用范围与成功标准：两个固定 epoch 池分别按原合格正得分分配，独立存储池启用时主池排除存储权重；允许未分配余额，保持守恒、排序、惩罚效果和累计单调。接收[既有专业义务][r2]。

- 对应验收：[AC-WR-ECONOMIC-POINTS-ALLOCATION][r13]。
- 系统设计状态：部分覆盖
- 系统设计依据：[固定双池的确定性且不重复分配有限设计](../../p2p/node/node-contribution-points.design.md#des-economic-points-allocation)（配对设计 §2.1/#des-economic-points-allocation/§11.1 已承接主池与独立存储池互斥权重、未分配余额守恒与累计单调合同；经济参数调优与多配置运行验收仍属外部前提）。
- 实现状态：部分实现
- 实现与验证依据：settle_epoch分别调用主/存储池分配并checked累计；3节点2epoch、严格阈值与独立存储池全部配置运行未核实。源码/测试定位：[`P-points-base`](#economic-shared-baselines)。
- 剩余范围：同[待核基线][r8]；不调整预算/权重/阈值，不证明实际数值平衡。

<a id="ac-wr-economic-points-allocation"></a>
### AC-WR-ECONOMIC-POINTS-ALLOCATION：固定双池的确定性且不重复分配的原验收

Trace refs: O7-REQ-1bd30efb-22b7-403e-94f6-fe0a2efde4a2；覆盖要求：[REQ-WR-ECONOMIC-POINTS-ALLOCATION](#req-wr-economic-points-allocation)。

在[原专业条件与场景][r2]适用的固定候选中按[原验收约定][r8]逐项核验上条固定双池分配、存储权重排除与守恒单调；实际证据至少保留逐epoch/node得分、两池分配及预算差额，不调整预算/权重/阈值，不证明实际数值平衡。

<a id="req-wr-economic-points-recovery"></a>
### REQ-WR-ECONOMIC-POINTS-RECOVERY：epoch结算与恢复不重复入账

Trace ID: O7-REQ-54617172-fa9b-4efe-a058-b327ce348407

适用范围与成功标准：同一 epoch/node 结算幂等；采样或快照写入不直接增加奖励，恢复、重复tick与replay只能复现结果；不可读collector状态须可观测降级，不是资产对账成功。接收[既有专业义务][r3]。

- 对应验收：[AC-WR-ECONOMIC-POINTS-RECOVERY][r16]。
- 系统设计状态：部分覆盖
- 系统设计依据：[epoch结算与恢复不重复入账有限设计](../../p2p/node/node-contribution-points.design.md#des-economic-points-recovery)（配对设计 §2.1/#des-economic-points-recovery/§11.1 已承接同 `epoch/node` 结算幂等、collector 快照恢复去重与不可读状态可观测降级；多节点崩溃窗口与生产 custody 恢复仍待闭合）。
- 实现状态：部分实现
- 实现与验证依据：worker实际载入/保存collector snapshot，collector恢复ledger/epoch/cursor，mint准备层拒绝相同epoch/node重复记录，直接覆盖恢复与去重子义务；多节点崩溃窗口、降级后重复提交与replay全矩阵仍未核清。源码/测试定位：[`P-points-base` 及 `publication:137–160`](#economic-shared-baselines)；[reward_runtime_worker.rs:216–231](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/reward_runtime_worker.rs#L216-L231)；[reward_runtime_worker.rs:546–573](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/reward_runtime_worker.rs#L546-L573)（宿主服务拆包后现行落点：[`oasis7_chain_host_services/src/host/reward_runtime_worker.rs`](../../../crates/oasis7_chain_host_services/src/host/reward_runtime_worker.rs)）；[node_points_runtime.rs:275–323](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/node_points_runtime.rs#L275-L323)。
- 剩余范围：同[待核基线][r8]；runtime closure草案未完整吸收；不证明已结算资产安全恢复或生产custody。

<a id="ac-wr-economic-points-recovery"></a>
### AC-WR-ECONOMIC-POINTS-RECOVERY：epoch结算与恢复不重复入账的原验收

Trace refs: O7-REQ-54617172-fa9b-4efe-a058-b327ce348407；覆盖要求：[REQ-WR-ECONOMIC-POINTS-RECOVERY](#req-wr-economic-points-recovery)。

在[原专业条件与场景][r3]适用的固定候选中按[原验收约定][r8]逐项核验上条同一 epoch/node 结算幂等、恢复/replay 仅复现结果与不可读状态可观测降级；实际证据至少保留恢复前后ledger、settlement及降级记录，runtime closure草案未完整吸收，不证明已结算资产安全恢复或生产custody。

<a id="req-wr-economic-points-asset-gates"></a>
### REQ-WR-ECONOMIC-POINTS-ASSET-GATES：积分与独立资产路径保持门禁

Trace ID: O7-REQ-45b12bd9-9d07-4bbf-86bc-2a85af07d5f5

适用范围与成功标准：积分进入PowerCredit与主链Token bridge是两条独立受治理路径，不是自动兑换或同一池；多激励并用仍需独立审查重复奖励。接收[既有专业义务][r4]。

- 对应验收：[AC-WR-ECONOMIC-POINTS-ASSET-GATES][r11]。
- 系统设计状态：部分覆盖
- 系统设计依据：[积分与独立资产路径保持门禁有限设计](../../p2p/node/node-contribution-points.design.md#des-economic-points-asset-gates)（配对设计 §2.1/#des-economic-points-asset-gates/§11.1 已承接 `PowerCredit` 与主链 Token bridge 双账本独立预算/去重门禁；跨激励重复奖励治理审批与正式兑付开启仍属外部治理前提）。
- 实现状态：部分实现
- 实现与验证依据：生产settlement准备分别对PowerCredit使用reward_asset_config及签名mint记录，对主Token bridge使用独立epoch issuance的node_service预算、分配总额与重复epoch守卫，直接支持资产路径不同账本/门禁子范围；两路径完整治理授权、非自动兑换策略及多激励重复奖励的独立审批仍未核清。源码/测试定位：[`P-points-base` 及 `publication:27–60/137–160`](#economic-shared-baselines)；[node_points_settlement_publication.rs:227–279](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/node_points_settlement_publication.rs#L227-L279)。
- 剩余范围：同[待核基线][r8]；不启用资产，不调整兑换比例或发行分桶，不证明兑付readiness。

<a id="ac-wr-economic-points-asset-gates"></a>
### AC-WR-ECONOMIC-POINTS-ASSET-GATES：积分与独立资产路径保持门禁的原验收

Trace refs: O7-REQ-45b12bd9-9d07-4bbf-86bc-2a85af07d5f5；覆盖要求：[REQ-WR-ECONOMIC-POINTS-ASSET-GATES](#req-wr-economic-points-asset-gates)。

在[原专业条件与场景][r4]适用的固定候选中按[原验收约定][r8]逐项核验上条 PowerCredit 与主链 Token bridge 独立受治理路径及重复奖励独立审查；实际证据至少保留每条路径预算/授权/拒绝与独立审查记录，不启用资产，不调整兑换比例或发行分桶，不证明兑付readiness。

<a id="req-wr-economic-power-ledger"></a>
### REQ-WR-ECONOMIC-POWER-LEDGER：贡献形成受限协议资产账本

Trace ID: O7-REQ-c0f136a1-3baf-497e-a0ec-622e745024d0

适用范围与成功标准：PowerCredit保持不可直接转账的受限协议资产；按原积分换算和mint记录形成可追溯余额，不扩展通用交易市场。接收[既有专业义务][r5]。

- 对应验收：[AC-WR-ECONOMIC-POWER-LEDGER][r20]。
- 系统设计状态：部分覆盖
- 系统设计依据：[贡献形成受限协议资产账本有限设计](../../p2p/node/node-redeemable-power-asset.design.md#des-economic-power-ledger)（配对设计 §2.1/#des-economic-power-ledger/§11.1 已承接不可直接转账受限资产、`points_per_credit` 换算与可追溯 mint 记录；全入口禁转排除与跨版本 replay 账本审计仍待验证）。
- 实现状态：部分实现
- 实现与验证依据：实际mint准备按source_awarded_points/points_per_credit限制credits，为各node生成power_credit_balance/total_minted及可追溯mint records后安装，直接覆盖积分换算到资产账本子范围；不可直接转账的全部入口排除、快照/replay完整账本核对尚未核清，不扩大市场或兑付承诺。源码/测试定位：[`P-power-base`](#economic-shared-baselines)；[node_points_settlement_publication.rs:121–225](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/node_points_settlement_publication.rs#L121-L225)；[node_points_settlement_publication.rs:371–394](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/node_points_settlement_publication.rs#L371-L394)；[reward_runtime_settlement.rs:9–21](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/reward_runtime_settlement.rs#L9-L21)。
- 剩余范围：同[待核基线][r8]；不更改兑换率，不新增转账/市场或当前可兑现承诺。

<a id="ac-wr-economic-power-ledger"></a>
### AC-WR-ECONOMIC-POWER-LEDGER：贡献形成受限协议资产账本的原验收

Trace refs: O7-REQ-c0f136a1-3baf-497e-a0ec-622e745024d0；覆盖要求：[REQ-WR-ECONOMIC-POWER-LEDGER](#req-wr-economic-power-ledger)。

在[原专业条件与场景][r5]适用的固定候选中按[原验收约定][r8]逐项核验上条受限协议资产不可直接转账与积分换算可追溯账本；实际证据至少保留积分/credits换算与mint/balance/record对账，不更改兑换率，不新增转账/市场或当前可兑现承诺。

<a id="req-wr-economic-power-redemption"></a>
### REQ-WR-ECONOMIC-POWER-REDEMPTION：全部条件成立才燃烧资产并增加目标电力

Trace ID: O7-REQ-a061488d-5b14-489a-af77-ed3f6f75f1bb

适用范围与成功标准：兑换沿原余额、nonce、最小量、epoch储备与上限条件；成功须扣资产、扣储备与增加指定Agent电力一致，失败不得伪装兑付成功。接收[既有专业义务][econ-pow-red]。

- 对应验收：[AC-WR-ECONOMIC-POWER-REDEMPTION][r14]。
- 系统设计状态：部分覆盖
- 系统设计依据：[全部条件成立才燃烧资产并增加目标电力有限设计](../../p2p/node/node-redeemable-power-asset.design.md#des-economic-power-redemption)（配对设计 §2.1/#des-economic-power-redemption/§11.1 已承接余额、nonce、最小量、epoch 储备/上限前置及扣资产、减储备、加指定 Agent 电力的一致投影；跨节点重放与生产治理组合仍待闭合）。
- 实现状态：部分实现
- 实现与验证依据：实际worker签名并提交RedeemPowerSigned；PowerRedeemed准备层校验nonce、credit、reserve、epoch cap、目标存在与溢出后才生成扣credit/减reserve/加目标电力投影，直接覆盖兑换守卫和余额变化子义务；完整授权/治理组合、跨节点恢复与重放矩阵未核清。源码/测试定位：[`P-power-base`](#economic-shared-baselines)；[reward_runtime_settlement.rs:23–109](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/reward_runtime_settlement.rs#L23-L109)；[power_redemption_publication.rs:78–206](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/power_redemption_publication.rs#L78-L206)。
- 剩余范围：同[待核基线][r8]；不改额度、目标、权限或承诺当前服务可用。

<a id="ac-wr-economic-power-redemption"></a>
### AC-WR-ECONOMIC-POWER-REDEMPTION：全部条件成立才燃烧资产并增加目标电力的原验收

Trace refs: O7-REQ-a061488d-5b14-489a-af77-ed3f6f75f1bb；覆盖要求：[REQ-WR-ECONOMIC-POWER-REDEMPTION](#req-wr-economic-power-redemption)。

在[原专业条件与场景][econ-pow-red]适用的固定候选中按[原验收约定][r8]逐项核验上条兑换前置条件、资产/储备扣减与目标电力增加一致性及失败不伪装；实际证据至少保留credits/reserve/electricity与拒绝原因，不改额度、目标、权限或承诺当前服务可用。

<a id="req-wr-economic-power-signature"></a>
### REQ-WR-ECONOMIC-POWER-SIGNATURE：签名治理条件不足必须拒绝

Trace ID: O7-REQ-85c5baeb-e05a-4924-9024-e05f1903bd2a

适用范围与成功标准：v1仅历史可重算摘要；v2与兑换签名依既有治理策略和绑定执行，缺少密钥、绑定或所需策略条件时fail closed。接收[既有专业义务][r6]。

- 对应验收：[AC-WR-ECONOMIC-POWER-SIGNATURE][r15]。
- 系统设计状态：部分覆盖
- 系统设计依据：[签名治理条件不足必须拒绝有限设计](../../p2p/node/node-redeemable-power-asset.design.md#des-economic-power-signature)（配对设计 §2.1/#des-economic-power-signature/§11.1 已承接 v1 历史摘要隔离及 v2/兑换签名缺失密钥、绑定或策略时 fail-closed 合同；HSM/KMS 与跨组织 custody 不在本设计覆盖内）。
- 实现状态：部分实现
- 实现与验证依据：mint生产准备层实际调用基于state的签名校验并拒绝invalid；worker绑定身份后签署并提交RedeemPowerSigned，直接覆盖部分签名守卫，不只是签名工具存在；完整governance/emergency/authority策略和恢复矩阵仍未核清。源码/测试定位：[`P-power-base` 及 `publication:137–160`](#economic-shared-baselines)（`143–160` 签名分支）；[reward_runtime_settlement.rs:23–104](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/reward_runtime_settlement.rs#L23-L104)。
- 剩余范围：同[待核基线][r8]；不接触密钥，不证明HSM/KMS或跨组织custody。

<a id="ac-wr-economic-power-signature"></a>
### AC-WR-ECONOMIC-POWER-SIGNATURE：签名治理条件不足必须拒绝的原验收

Trace refs: O7-REQ-85c5baeb-e05a-4924-9024-e05f1903bd2a；覆盖要求：[REQ-WR-ECONOMIC-POWER-SIGNATURE](#req-wr-economic-power-signature)。

在[原专业条件与场景][r6]适用的固定候选中按[原验收约定][r8]逐项核验上条 v1 摘要边界与 v2/兑换签名缺密钥、绑定或策略时 fail closed；实际证据至少保留版本化载荷、绑定/策略与拒绝结果，不接触密钥，不证明HSM/KMS或跨组织custody。

<a id="req-wr-economic-power-audit"></a>
### REQ-WR-ECONOMIC-POWER-AUDIT：审计与恢复检测异常而不自动修复

Trace ID: O7-REQ-9804d9d7-2c75-475f-b321-5c4ed36276b5

适用范围与成功标准：mint/burn/balance/record与快照/replay保持一致；invariant report用于检测而非自动修复，旧快照可读取不免除签名策略与报告复核。接收[既有专业义务][r7]。

- 对应验收：[AC-WR-ECONOMIC-POWER-AUDIT][r21]。
- 系统设计状态：部分覆盖
- 系统设计依据：[审计与恢复检测异常而不自动修复有限设计](../../p2p/node/node-redeemable-power-asset.design.md#des-economic-power-audit)（配对设计 §2.1/#des-economic-power-audit/§11.1 已承接只读 invariant report 检测 mint/burn/balance/signature 异常且不自动改写状态；旧快照策略人工复核与生产恢复仍属外部前提）。
- 实现状态：部分实现
- 实现与验证依据：公开只读invariant report检查node/global的mint-burn-balance关系及mint签名，仅累积violations而不改state；真实reward worker调用report.is_ok更新metrics，直接覆盖异常检测不自动修复子义务；旧快照签名策略、跨节点/replay恢复一致性与人工报告复核仍未核清。源码/测试定位：[`P-power-base`](#economic-shared-baselines)；[resources.rs:352–436](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/resources.rs#L352-L436)；[reward_runtime_worker.rs:447–461](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/reward_runtime_worker.rs#L447-L461)（现行落点：[`oasis7_chain_host_services/src/host/reward_runtime_worker.rs`](../../../crates/oasis7_chain_host_services/src/host/reward_runtime_worker.rs)）；[reward_asset_core.rs:316–393](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/tests/reward_asset_core.rs#L316-L393)。
- 剩余范围：同[待核基线][r8]；不证明mainnet或生产恢复，不恢复历史viewer flags入口。

<a id="ac-wr-economic-power-audit"></a>
### AC-WR-ECONOMIC-POWER-AUDIT：审计与恢复检测异常而不自动修复的原验收

Trace refs: O7-REQ-9804d9d7-2c75-475f-b321-5c4ed36276b5；覆盖要求：[REQ-WR-ECONOMIC-POWER-AUDIT](#req-wr-economic-power-audit)。

在[原专业条件与场景][r7]适用的固定候选中按[原验收约定][r8]逐项核验上条账本/快照/replay 一致性、invariant report 只检测不自动修复及旧快照策略复核；实际证据至少保留快照前后状态、invariant report与策略复核，不证明mainnet或生产恢复，不恢复历史viewer flags入口。

<a id="req-wr-economic-genesis-allocation"></a>
### REQ-WR-ECONOMIC-GENESIS-ALLOCATION：冻结分配可核算到各bucket与recipient

Trace ID: O7-REQ-585609e7-ee93-4315-b9c7-fe58857164b4

适用范围与成功标准：按既有冻结总量和七桶参数核算分配及recipient vested_balance；采用原runtime rounding，创世custody account不等于treasury bucket。接收[既有专业义务][econ-gen-alloc]。

- 对应验收：[AC-WR-ECONOMIC-GENESIS-ALLOCATION][r12]。
- 系统设计状态：部分覆盖
- 系统设计依据：[冻结分配可核算到各bucket与recipient有限设计](../../p2p/token/mainchain-token-genesis-and-contributor-reward.design.md#des-economic-genesis-allocation)；本轮补核：专业设计§3.1/3.2A/3.4明确七桶、绝对额、custody/treasury区别及runtime rounding；真实地址/最终QA仍为外部前提。
- 实现状态：部分实现
- 实现与验证依据：生产genesis把输入plan按floor+ratio降序/bucket升序余数分配，并聚合recipient vested；circulating/liquid初始为0（InitializeMainTokenGenesis→build allocations→PreparedMainTokenMonetaryEvent→genesis buckets/recipient balances）。真实recipient/controller绑定仍pending；实现校验任意传入plan总bps=10000，不证明冻结七桶内容被强制或正式mint获准，但真实rounding、总额守恒、重复初始化拒绝与custody非treasury路径直接可达。证据（基线见[`3c0a31a6 / 0ec10379` 创世共同基线](#economic-shared-baselines)）：[main_token.rs:144–289](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/main_token.rs#L144-L289)；[main_token_monetary_publication.rs:105–218](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/main_token_monetary_publication.rs#L105-L218)；[mainchain-token-genesis-freeze-sheet.md:17–60](https://github.com/nil-studio/oasis7/blob/0ec10379419b0aaedb9d16157b81c92f4e6e3495/doc/p2p/token/mainchain-token-genesis-freeze-sheet.md#L17-L60)。
- 核对日期与基线：`2026-12-27`；基线 `nil-studio/oasis7@b42b468c01e408f0bb88df5f6e452f4ed32ea5fa`（增量登记 [#10864](https://github.com/nil-studio/oasis7/issues/10864) 全链路闭合 [PR #10869](https://github.com/nil-studio/oasis7/pull/10869) `dc3d4c85f8`、[PR #10962](https://github.com/nil-studio/oasis7/pull/10962) `3e2a55216ee7`、[PR #10983](https://github.com/nil-studio/oasis7/pull/10983) `396abc0`、[PR #11015](https://github.com/nil-studio/oasis7/pull/11015) `e87b186954ba`；[#10865](https://github.com/nil-studio/oasis7/issues/10865) [PR #10872](https://github.com/nil-studio/oasis7/pull/10872) `1459b72` / [PR #10924](https://github.com/nil-studio/oasis7/pull/10924) `018a430`；以及 [#10866](https://github.com/nil-studio/oasis7/issues/10866) 主链 `OC` 账本、供应量、金库、事件与线协议全链路 `u128` 迁移 [PR #10958](https://github.com/nil-studio/oasis7/pull/10958) `37c92a4`、[PR #10959](https://github.com/nil-studio/oasis7/pull/10959) `7297170`、[PR #11021](https://github.com/nil-studio/oasis7/pull/11021)..[PR #11152](https://github.com/nil-studio/oasis7/pull/11152) `e2590a7e`、[PR #11157](https://github.com/nil-studio/oasis7/pull/11157) `dc8eedef` 与 `decimals = 9` `10^19` 冻结初始供应量切流 [PR #11174](https://github.com/nil-studio/oasis7/pull/11174) `b42b468c`；以及 [#11200](https://github.com/nil-studio/oasis7/issues/11200) [PR #11646](https://github.com/nil-studio/oasis7/pull/11646)..[PR #11841](https://github.com/nil-studio/oasis7/pull/11841) 落地 `TransferMainToken`/`FundMainTokenTreasury`/`ClaimMainTokenVesting` 真实 `tx_base_fee + priority_tip <= max_fee` 扣费销毁与 `gas_fee_treasury` 守恒、`min_account_existential_deposit = 10_000_000` 最小存活存款与零余额普通 `oc:pk:` 账户稀疏裁剪；历史基线保留 [`3c0a31a6 / 0ec10379` 创世共同基线](#economic-shared-baselines)）。
- 剩余范围：冻结七桶输入的正式选定/约束、真实账户绑定、同候选QA与实际执行仍缺；不执行交易、不以任意合法plan等同正式分配。

<a id="ac-wr-economic-genesis-allocation"></a>
### AC-WR-ECONOMIC-GENESIS-ALLOCATION：冻结分配可核算到各bucket与recipient的原验收

Trace refs: O7-REQ-585609e7-ee93-4315-b9c7-fe58857164b4；覆盖要求：[REQ-WR-ECONOMIC-GENESIS-ALLOCATION](#req-wr-economic-genesis-allocation)。

在[原专业条件与场景][econ-gen-alloc]适用的固定候选中按[原验收约定][r8]逐项核验上条冻结总量/七桶分配、runtime rounding 与 custody/treasury 分离；实际证据至少保留固定参数版本、七桶金额与rounding对账，不变更总量/比例/账户，不执行InitializeMainTokenGenesis。

<a id="req-wr-economic-genesis-control"></a>
### REQ-WR-ECONOMIC-GENESIS-CONTROL：控制主体与个人受益及释放边界分别可审计

Trace ID: O7-REQ-2ee6964f-7c70-453c-958d-616b07c5d9d9

适用范围与成功标准：项目战略控制、协议储备、个人直接受益与外部流通分别核算；原vesting、claim、genesis_liquid与首年释放门槛继续独立约束。接收[既有专业义务][econ-gen-ctrl]。

- 对应验收：[AC-WR-ECONOMIC-GENESIS-CONTROL][r17]。
- 系统设计状态：部分覆盖
- 系统设计依据：[控制主体与个人受益及释放边界分别可审计有限设计](../../p2p/token/mainchain-token-genesis-and-contributor-reward.design.md#des-economic-genesis-control)；本轮补核：专业设计§3.2/3.2A分开战略控制、协议储备、个人受益及首年释放；有限合同明确，真实控制映射与审计执行未闭合。
- 实现状态：部分实现
- 实现与验证依据：genesis liquid=0；claim实际校验recipient、epoch cliff/linear unlock与releasable，再准备vesting事件（ClaimMainTokenVesting→main_token_bucket_unlocked_amount→PreparedMainTokenMonetaryEvent）。当前bucket recipient与nonce约束独立于真实个人受益/控制主体审计，直接支持原vesting/claim/genesis_liquid子范围而非仅测试fixture。证据（基线见[`3c0a31a6 / 0ec10379` 创世共同基线](#economic-shared-baselines)）：[main_token.rs:314–330](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/main_token.rs#L314-L330)；[event_processing/main_token.rs:325–380](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/main_token.rs#L325-L380)；[main_token_monetary_publication.rs:188–218](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/main_token_monetary_publication.rs#L188-L218)；[mainchain-token-genesis-freeze-sheet.md:49–68](https://github.com/nil-studio/oasis7/blob/0ec10379419b0aaedb9d16157b81c92f4e6e3495/doc/p2p/token/mainchain-token-genesis-freeze-sheet.md#L49-L68)。
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@ad881f3f3d9108f8644742ebf6be9967ce34557e`（增量登记 [#11198](https://github.com/nil-studio/oasis7/issues/11198) [PR #11219](https://github.com/nil-studio/oasis7/pull/11219) `a01ad7e7`、[PR #11238](https://github.com/nil-studio/oasis7/pull/11238) `893d8331`、[PR #11264](https://github.com/nil-studio/oasis7/pull/11264) `2b4e66fe`、[PR #11282](https://github.com/nil-studio/oasis7/pull/11282) `97d62ad5`、[PR #11333](https://github.com/nil-studio/oasis7/pull/11333) `a443659d`、[PR #11383](https://github.com/nil-studio/oasis7/pull/11383) `ad881f3f` 为创世与金库分发等控制器证明强制绑定 `(chain_id, controller_nonce > 0)`（按账户级 `mtctrl:<controller_account_id>` 共享单调防重放水位）、为锁仓领取与金库注资强制绑定 `chain_id` 链域；历史基线保留 [`3c0a31a6 / 0ec10379` 创世共同基线](#economic-shared-baselines)）。
- 剩余范围：真实控制主体、个人受益拆分、非团队首年释放总门槛及正式controller资格未核实；协议储备不作团队库存。

<a id="ac-wr-economic-genesis-control"></a>
### AC-WR-ECONOMIC-GENESIS-CONTROL：控制主体与个人受益及释放边界分别可审计的原验收

Trace refs: O7-REQ-2ee6964f-7c70-453c-958d-616b07c5d9d9；覆盖要求：[REQ-WR-ECONOMIC-GENESIS-CONTROL](#req-wr-economic-genesis-control)。

在[原专业条件与场景][econ-gen-ctrl]适用的固定候选中按[原验收约定][r8]逐项核验上条战略控制、协议储备、个人直接受益、外部流通与首年释放独立约束；实际证据至少保留真实控制映射、受益拆分、释放计划与阻断依据，不改控制人/vesting/释放额度，不把协议储备当团队库存。

<a id="req-wr-economic-genesis-freeze"></a>
### REQ-WR-ECONOMIC-GENESIS-FREEZE：逻辑冻结不等于真实mint-ready

Trace ID: O7-REQ-6ca62d73-1934-4a80-bb18-1c21e35e2a15

适用范围与成功标准：slot逻辑冻结与public signer规则不代替真实recipient/controller绑定、个人受益表和最终QA pass；pending或conditional状态不授予mint许可。接收[既有专业义务][econ-gen-frz]。

- 对应验收：[AC-WR-ECONOMIC-GENESIS-FREEZE][r19]。
- 系统设计状态：部分覆盖
- 系统设计依据：[逻辑冻结不等于真实mint-ready有限设计](../../p2p/token/mainchain-token-genesis-and-contributor-reward.design.md#des-economic-genesis-freeze)；本轮补核：专业设计§3.4和formal sheet gates把逻辑冻结、实际绑定和QA-before-mint分开；不据存在清单宣布执行门禁已验证。
- 实现状态：部分实现
- 实现与验证依据：按[`97ceafff` 基线](#economic-shared-baselines)把三层分开：正式 freeze sheet 已实际产出 slot/controller/signer/runtime_target/rounding/status（原专题第11项验收的文档产物已存在），仍明确为 address_binding_pending；工具层已实现 public manifest → controller registry 持久化，strict audit 检查 threshold/manifest 一致性，chain runtime 再消费 registry 配置 signer policy，其 ready_for_ops_drill 不是 mint-ready 或创世 QA pass，不证明全部 recipient/controller 真实绑定、个人受益表和最终 QA 已闭合。[正式冻结与待绑定清单](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/doc/p2p/token/mainchain-token-genesis-freeze-sheet.md#L49-L118)；[manifest 导入消费者](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_ops_tools/src/bin/oasis7_governance_registry_import.rs#L119-L163)；[strict audit 结论](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_ops_tools/src/bin/oasis7_governance_registry_audit.rs#L292-L347)；[chain runtime 消费 registry](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/governance_registry.rs#L235-L263)；[独立 QA 门槛](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/doc/testing/governance/token-genesis-allocation-audit-checklist.design.md#L12-L26)。登记导入、严格审计与 chain runtime 消费子链已落地（部分实现），但尚未取得同候选完整 pre-mint 证据（不把通用 signer 机制认作业务门槛已验收）。（2026-12-20 拆包后当前代码落点：[`oasis7_chain_runtime/governance_registry.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_chain_http_host/src/host/governance_registry.rs)）。
- 核对日期与基线：2026-12-20 主干 [`453132a1`][r23] 拆包后源码复核（保留原静态核对基线，未执行终态现场验收）。
- 剩余范围：由原治理/runtime/QA owner 对应唯一候选补核真实 recipient/controller 绑定、个人受益拆分、完整 pre-mint 清单及最终 QA verdict/原始证据；逻辑冻结、public signer policy 与 ready_for_ops_drill 均不授予 mint 许可。当前资料不足以判定外部 ceremony 已发生或未发生，不新增政策/参数，不重启已停止的经济域汇总。

<a id="ac-wr-economic-genesis-freeze"></a>
### AC-WR-ECONOMIC-GENESIS-FREEZE：逻辑冻结不等于真实mint-ready的原验收

Trace refs: O7-REQ-6ca62d73-1934-4a80-bb18-1c21e35e2a15；覆盖要求：[REQ-WR-ECONOMIC-GENESIS-FREEZE](#req-wr-economic-genesis-freeze)。

在[原专业条件与场景][econ-gen-frz]适用的固定候选中按[原验收约定][r8]逐项核验上条逻辑冻结/signer 规则与真实绑定、个人受益表和最终 QA pass 的分离；实际证据至少保留绑定证据、完整pre-mint清单与该次QA verdict，本轮不绑定地址/账户、不运行ceremony、不改变signer set或执行交易。

<a id="req-wr-economic-genesis-reward"></a>
### REQ-WR-ECONOMIC-GENESIS-REWARD：独立reserve只消费最终复核的批准记录

Trace ID: O7-REQ-e84d3e5c-af7c-4293-8d02-3b466af6dbfa

适用范围与成功标准：独立reward reserve只按canonical README ledger中approved且完成distribution前actual-value review的最终金额执行；资格/评分仍归pack/ledger，不并ecosystem_pool，不按登录或游玩自动发放。接收[既有专业义务][econ-gen-rwd]。

- 对应验收：[AC-WR-ECONOMIC-GENESIS-REWARD][r18]。
- 系统设计状态：部分覆盖
- 系统设计依据：[独立reserve只消费最终复核的批准记录有限设计](../../p2p/token/mainchain-token-genesis-and-contributor-reward.design.md#des-economic-genesis-reward)；本轮补核：专业设计§3.3明确独立reserve与producer approval，正式round记录体现最终复核义务；reserve执行和closure仍未证明。
- 实现状态：部分实现
- 实现与验证依据：按[`97ceafff` 基线](#economic-shared-baselines)核对：现行 limited preview 路径由独立 reward reserve 多签按 canonical README ledger 最终 actual-value-reviewed approved record 执行（不要求本轮额外建设 fully on-chain proposal-bound 分发器）。固定记录确有 LTRL-PR-60/59 经复核批准的 100/50 OC，但 Execution Owner、Distribution Ref/Date 与 closure 仍空/pending，只证明批准事实而未证明独立 reserve 实际消费；PR intake 工具只生成 draft/deferred 行且审批/金额/distribution 字段留空（候选采集工具而非奖励执行器），通用 treasury/node reward 不能替代本卡。[独立多签适用合同](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/doc/p2p/token/mainchain-token-genesis-and-contributor-reward.design.md#L60-L67)；[批准行与最终金额](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/doc/readme/governance/readme-limited-preview-contributor-reward-ledger-round-2026-04-13.md#L15-L46)；[待执行闭包](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/doc/readme/governance/readme-limited-preview-contributor-reward-distribution-closure-round-2026-04-13.md#L1-L30)；[intake 状态与留空审批字段](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/scripts/readme_reward_pr_intake_lib.py#L198-L299)。候选采集工具与批准账本子链已落地（部分实现），不因外部发放回执待补推断未实现，亦不将批准或采集工具升格为已发放。
- 核对日期与基线：2026-12-20 主干 [`453132a1`][r23] 拆包后源码复核（保留原静态核对基线，未执行终态现场验收）。
- 剩余范围：由已获授权的执行 owner 提供该轮独立 reserve/多签消费 approved record、最终金额、不可变 distribution ref/date 及源 ledger 闭包证据；#56 不在本轮批准集合。资格、评分与 actual-value review 继续归 canonical pack/ledger；不改变金额或全局 band 映射、不并 ecosystem_pool、不执行发放或恢复旧汇总。

<a id="ac-wr-economic-genesis-reward"></a>
### AC-WR-ECONOMIC-GENESIS-REWARD：独立reserve只消费最终复核的批准记录的原验收

Trace refs: O7-REQ-e84d3e5c-af7c-4293-8d02-3b466af6dbfa；覆盖要求：[REQ-WR-ECONOMIC-GENESIS-REWARD](#req-wr-economic-genesis-reward)。

在[原专业条件与场景][econ-gen-rwd]适用的固定候选中按[原验收约定][r8]逐项核验上条独立 reward reserve 仅消费经 actual-value review 批准记录且不并入 ecosystem_pool；实际证据至少保留canonical批准行、最终金额复核、审批及distribution引用，本轮无发放授权，不修改资格/金额/审批，模板不是已批准批次。

## 全量语义追踪

> **表注：** 下表各行统一由 `producer_system_designer` 与 `blockchain_ops_engineer` / `runtime_engineer` / `qa_engineer` 按原 P2P/Runtime/QA 分工联责（`GENESIS-REWARD` 另联合 `liveops_community`，表中简称 `默认联责`）；`验证证据` 列标 `同上卡与原专业验收` 者均沿上文对应 REQ/AC 状态卡静态审读依据及所链原 P2P 专业 PRD `§6` 验收条件核对，不代表生产兑付、mint 或奖励发放已获放行。

| REQ / AC | 专业 owner | 专业权威 | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- |
| [REQ-WR-ECONOMIC-POINTS-ELIGIBILITY][r9] / [AC-WR-ECONOMIC-POINTS-ELIGIBILITY][r10] | 默认联责 | [P2P 节点积分][r1] | 同上卡与原专业验收 | `test_tier_required` |
| [REQ-WR-ECONOMIC-POINTS-ALLOCATION](#req-wr-economic-points-allocation) / [AC-WR-ECONOMIC-POINTS-ALLOCATION][r13] | 默认联责 | [P2P 节点积分][r2] | 同上卡与原专业验收 | `test_tier_required` |
| [REQ-WR-ECONOMIC-POINTS-RECOVERY](#req-wr-economic-points-recovery) / [AC-WR-ECONOMIC-POINTS-RECOVERY][r16] | 默认联责 | [P2P 节点积分][r3] | 同上卡与原专业验收 | `test_tier_required` |
| [REQ-WR-ECONOMIC-POINTS-ASSET-GATES](#req-wr-economic-points-asset-gates) / [AC-WR-ECONOMIC-POINTS-ASSET-GATES][r11] | 默认联责 | [P2P 节点积分][r4] | 同上卡与原专业验收 | `test_tier_required` |
| [REQ-WR-ECONOMIC-POWER-LEDGER](#req-wr-economic-power-ledger) / [AC-WR-ECONOMIC-POWER-LEDGER][r20] | 默认联责 | [P2P 兑电资产][r5] | 同上卡与原专业验收 | `test_tier_required` + `test_tier_full` |
| [REQ-WR-ECONOMIC-POWER-REDEMPTION](#req-wr-economic-power-redemption) / [AC-WR-ECONOMIC-POWER-REDEMPTION][r14] | 默认联责 | [P2P 兑电资产][econ-pow-red] | 同上卡与原专业验收 | `test_tier_required` + `test_tier_full` |
| [REQ-WR-ECONOMIC-POWER-SIGNATURE](#req-wr-economic-power-signature) / [AC-WR-ECONOMIC-POWER-SIGNATURE][r15] | 默认联责 | [P2P 兑电资产][r6] | 同上卡与原专业验收 | `test_tier_required` + `test_tier_full` |
| [REQ-WR-ECONOMIC-POWER-AUDIT](#req-wr-economic-power-audit) / [AC-WR-ECONOMIC-POWER-AUDIT][r21] | 默认联责 | [P2P 兑电资产][r7] | 同上卡与原专业验收 | `test_tier_required` + `test_tier_full` |
| [REQ-WR-ECONOMIC-GENESIS-ALLOCATION](#req-wr-economic-genesis-allocation) / [AC-WR-ECONOMIC-GENESIS-ALLOCATION][r12] | 默认联责 | [主链创世与贡献激励][econ-gen-alloc] | 同上卡与原专业验收 | `test_tier_required` |
| [REQ-WR-ECONOMIC-GENESIS-CONTROL](#req-wr-economic-genesis-control) / [AC-WR-ECONOMIC-GENESIS-CONTROL][r17] | 默认联责 | [主链创世与贡献激励][econ-gen-ctrl] | 同上卡与原专业验收 | `test_tier_required` |
| [REQ-WR-ECONOMIC-GENESIS-FREEZE](#req-wr-economic-genesis-freeze) / [AC-WR-ECONOMIC-GENESIS-FREEZE][r19] | 默认联责 | [主链创世与贡献激励][econ-gen-frz] | 同上卡与原专业验收 | `test_tier_required` |
| [REQ-WR-ECONOMIC-GENESIS-REWARD](#req-wr-economic-genesis-reward) / [AC-WR-ECONOMIC-GENESIS-REWARD][r18] | 默认联责 + `liveops_community` | [主链创世与贡献激励][econ-gen-rwd] | 同上卡与原专业验收 | `test_tier_required` |

[econ-gen-alloc]: ../../p2p/token/mainchain-token-genesis-and-contributor-reward.prd.md#economic-contract-genesis-allocation
[econ-gen-ctrl]: ../../p2p/token/mainchain-token-genesis-and-contributor-reward.prd.md#economic-contract-genesis-control
[econ-gen-frz]: ../../p2p/token/mainchain-token-genesis-and-contributor-reward.prd.md#economic-contract-genesis-freeze
[econ-gen-rwd]: ../../p2p/token/mainchain-token-genesis-and-contributor-reward.prd.md#economic-contract-genesis-reward
[econ-pow-red]: ../../p2p/node/node-redeemable-power-asset.prd.md#economic-contract-power-redemption
[r1]: ../../p2p/node/node-contribution-points.prd.md#economic-contract-points-eligibility
[r2]: ../../p2p/node/node-contribution-points.prd.md#economic-contract-points-allocation
[r3]: ../../p2p/node/node-contribution-points.prd.md#economic-contract-points-recovery
[r4]: ../../p2p/node/node-contribution-points.prd.md#economic-contract-points-asset-gates
[r5]: ../../p2p/node/node-redeemable-power-asset.prd.md#economic-contract-power-ledger
[r6]: ../../p2p/node/node-redeemable-power-asset.prd.md#economic-contract-power-signature
[r7]: ../../p2p/node/node-redeemable-power-asset.prd.md#economic-contract-power-audit
[r8]: #economic-shared-baselines
[r9]: #req-wr-economic-points-eligibility
[r10]: #ac-wr-economic-points-eligibility
[r11]: #ac-wr-economic-points-asset-gates
[r12]: #ac-wr-economic-genesis-allocation
[r13]: #ac-wr-economic-points-allocation
[r14]: #ac-wr-economic-power-redemption
[r15]: #ac-wr-economic-power-signature
[r16]: #ac-wr-economic-points-recovery
[r17]: #ac-wr-economic-genesis-control
[r18]: #ac-wr-economic-genesis-reward
[r19]: #ac-wr-economic-genesis-freeze
[r20]: #ac-wr-economic-power-ledger
[r21]: #ac-wr-economic-power-audit
[r22]: #8-既有节点经济合同的结果接收

[r23]: https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/Cargo.toml
