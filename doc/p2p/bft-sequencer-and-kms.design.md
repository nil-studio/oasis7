# P2P BFT 共识定序窄缝与远程签名哨兵设计（分册）

* **主设计文档**：[`doc/p2p/design.md`](design.md)（对应需求文档：[`doc/p2p/prd.md`](prd.md)；同级分册参考：[`doc/p2p/design-authority-profiles-and-controlled-takeover.md`](design-authority-profiles-and-controlled-takeover.md)）
* **设计身份与归属**：专题分册 `doc/p2p/bft-sequencer-and-kms.design.md`；生命周期：`active`；`Owner role`：`runtime_engineer`；适用范围：[`doc/core/prd.md`](../core/prd.md#当前阶段收口优先级stage-closure-backlog) 第 5 工作包（Stage S2 / M5 多验证人 BFT 阶段）的共识定序适配层 `oasis7_bft_sequencer` 与独立远程签名守护进程 `oasis7-kms`；审读基线：`b3abb1d85e696c15a61b4157818357dfed933806`，`2026-12-01`（对应 `#7777` `PR-2.2`）。
* **需求追踪声明**：`Trace refs: O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39, O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4, O7-REQ-103d7ad7-33f2-41b8-a741-a9c4b383b4c3, O7-REQ-792f38f5-82d4-47bc-8b1f-e4d4568e1b46, O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b, O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405`；完整承接 [`distributed-consensus-and-state-availability.prd.md`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#dcs-staged-acceptance-matrix) 中 Stage S2（M5 BFT 交接态）的 [`REQ-DCS-001`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-001) ~ [`REQ-DCS-005`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-005) 以及 [`REQ-DWE-002`](../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-002)。

## 1. 问题定义、设计目标与职责边界

### 1.1 解决的历史架构痛点
早期复合受保护后端过渡方案（已由本分册替代的 [`des-p2p-bft-composite-protected-backend-v1`](design.md#des-p2p-bft-composite-protected-backend-v1)）试图在底层存储库（`oasis7_distfs`）内部同时耦合 PKCS#11 硬件加密机多段大帧签名、独立 `PostgreSQL SERIALIZABLE` 全命名空间单行事务信封以及单笔近 `66 MiB` 的内联私有候选准入传输，导致客户端与单权威运行时面临机房级硬件资质与重型复合事务包袱锁死（关联 `#4975`、`#5518`、`#5516`、`#5522`）。

### 1.2 可测成功目标与非目标
1. **共识与状态机彻底解耦**：验证人共识网络仅对轻量意图批次（`≤ 2 MiB`）与定长区块头摘要（`32 B`）进行提案与投票，共识消息通道零世界快照、零 WASM 字节码、零大体积私有归档内联。
2. **硬件密钥与业务节点物理隔离**：业务代码仓的核心存储、状态与运行时（`oasis7_cas`、`oasis7_world_state`、`oasis7_runtime`、`oasis7_node`）**零 PKCS#11 库依赖、零 HSM 会话管理代码**；验证人共识私钥与防双签水位完全收敛至独立极简守护进程 `oasis7-kms`（防双签持久化状态固定 `128 B`）。
3. **不阻塞 M2–M4 单权威交付**：`oasis7_bft_sequencer` 与 `oasis7-kms` 位于 L4 独立工作区边界，不进入游戏客户端（`oasis7_game_client` / `oasis7_viewer`）或 Stage S1 单权威世界服的编译图与日常 PR 门禁。本分册定义理想目标态系统架构契约，不宣称 `oasis7_bft_sequencer` 或 `oasis7-kms` 已在当前主干实现或通过机房部署验收。

<a id="des-p2p-abci-sequencer-seam-v2"></a>
## 2. ABCI 式共识定序窄缝设计（`des-p2p-abci-sequencer-seam-v2`）

`Trace refs: O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39, O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4, O7-REQ-103d7ad7-33f2-41b8-a741-a9c4b383b4c3, O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405`（承接 [`REQ-DCS-001`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-001)、[`REQ-DCS-002`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-002)、[`REQ-DCS-003`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-003)、[`REQ-DWE-002`](../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-002)）。

### 2.1 提案、投票与确定性执行流水线
`oasis7_bft_sequencer` 作为 [`doc/world-runtime/design.md`](../world-runtime/design.md#des-runtime-sequencer-seam-v2) 中 `SequencerBackend` 的 Stage S2（M5）实现，严格遵循“共识只管排序与头部证书，Runtime 只管确定性状态转移，CAS 只管带外分块同步”的三分法（轮次锁定与法定人数算术继续遵守 [`des-p2p-bft-round-lock-v1`](design.md#des-p2p-bft-round-lock-v1)）：

```rust
pub const MAX_PROPOSAL_BYTES: usize = 2 * 1024 * 1024; // 单高度提案硬上限 2 MiB

pub struct BftBatchProposal {
    pub chain_id: [u8; 16],
    pub height: u64,
    pub round: u32,
    pub tick: u64,
    pub deterministic_time_ms: u64,     // 法定人数加权中位单调时间（BFT Time）
    pub prev_block_hash: [u8; 32],      // 锚定上一高度区块头哈希（H+1 首块锚定 Tick H 封板摘要）
    pub state_root: [u8; 32],           // 当高度批次确定性执行后的候选状态根（对应 BatchCommitOutput）
    pub receipts_root: [u8; 32],        // 当高度批次确定性执行后的候选回执集合根（对应 BatchCommitOutput）
    pub intents: Vec<IntentEnvelope>,   // 每条 <= 4 KiB，外部大对象仅含已就绪 32B BLAKE3 CID
}

pub struct BftBlockHeader {             // 固定 168 字节规范编码（16+8+8+8+32*4），供 oasis7-kms 哈希签名
    pub chain_id: [u8; 16],
    pub height: u64,
    pub tick: u64,
    pub deterministic_time_ms: u64,
    pub prev_block_hash: [u8; 32],
    pub intents_merkle_root: [u8; 32],
    pub state_root: [u8; 32],
    pub receipts_root: [u8; 32],
}
```

1. **大对象前置可用性校验（Blob Availability Precheck）**：若某条 `IntentEnvelope` 携带 `BlobRef`（见 [`world-runtime` 正交协议](../world-runtime/design.md#des-runtime-orthogonal-wire-v2)），提议节点与验证节点在 `Prevote` 投票前必须确认该 `cid` 已通过公开 Sentry / `CasStore` 分发网络落地本地只读缓存，并在隔离候选状态上独立重执行当高度批次、核验产出的 `(state_root, receipts_root)` 与提案头逐字节一致；未就绪大对象的意图暂留有界待定序池（无世界效果），绝不阻塞当高度区块出块，也绝不把大对象塞入共识提案。
2. **哨兵隔离架构（Sentry Isolation，[`REQ-DCS-003`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-003)）**：受保护验证人节点仅在私有内网与本机构 Sentry 节点建联，不暴露公网 IP、不直接服务玩家 WebSocket 投影或 CAS 上传流量；公开 Sentry / Full / Archive 节点只消费已达成 `floor(2W/3) + 1` `Precommit` 法定人数签名的 `OrderedBatch` 与区块证书。
3. **落后节点状态追赶（CAS State Sync）**：新加入或落后的节点直接验证最新法定人数区块证书中的已提交 `state_root`，按对应高度 `CheckpointManifest` 从公开 CAS 节点并行拉取 `256 KiB` 状态分块完成 Bao 校验装载，再重放少量增量高度即可追平，单流与组装窗口内存恒定受控于 `≤ 16 MiB`。

### 2.2 单权威向 M5 BFT 的无损写权交接（`H -> H+1` Handoff）
承接 [`doc/p2p/prd.md#p2p-authority-handoff`](prd.md#p2p-authority-handoff) 与 [`REQ-DCS-002`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-002)：
1. **高度 `H` 封板（Seal）**：受控单权威服务在预定交接 Tick `H` 执行最后一次 `OrderedBatch`（内含冻结单权威追加权的系统事件 `SealSingleAuthority { final_tick: H }`），完成强制检查点落盘并产出最终 `(state_root_H, dedup_table_cid_H)`；`H` 一旦提交，单权威写通道永久关闭且不可撤回。
2. **创世验证集锚定（Verify & Anchor）**：初始验证人集群各自从 CAS 拉取 `Tick H` 检查点，独立运行 `oasis7_world_state` 验证计算出的根哈希与公开声明的 `state_root_H` 完全相等，并完整继承 `DedupTable` 中全部活跃会话的 `(actor_id, session_epoch, last_seq)` 幂等水位。
3. **写权无缝切换（Cutover at `H+1`）**：当 `floor(2W/3) + 1` 权重验证人对 `prev_block_hash` 锚定 `Tick H` 封板摘要的首个 BFT 高度 `H+1` 独立重执行并签出 `Precommit` 证书（承诺 `state_root_{H+1}`）后，公开 `oasis7_world_service` 网关将上游定序源原子切向 BFT 集群；客户端身份密钥、`session_epoch`、`client_seq` 与南北向协议保持 100% 连续无感。

<a id="des-p2p-kms-remote-signer-v2"></a>
## 3. 独立远程签名哨兵 `oasis7-kms` 设计（`des-p2p-kms-remote-signer-v2`）

`Trace refs: O7-REQ-792f38f5-82d4-47bc-8b1f-e4d4568e1b46, O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b`（承接 [`REQ-DCS-004`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-004)、[`REQ-DCS-005`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-005) 及 [`签名恢复不变量`](design.md#des-p2p-bft-signing-recovery-v1)）。

### 3.1 进程隔离与极简签名协议
`oasis7-kms` 是完全独立于游戏与共识节点的极简守护进程（目标代码规模 `< 1,000` 行，常驻总内存 `≤ 8 MiB`），运行在验证人专用安全宿主机内，通过双向鉴权 mTLS 或受限本地 Unix Domain Socket 接收本机构验证人节点的投票签名请求：

```rust
#[repr(u8)]
pub enum ConsensusVoteStep {
    Prevote = 1,
    Precommit = 2,
}

pub struct KmsSignVoteRequest {         // 定长 69 字节请求帧（16+8+4+1+32+8）
    pub chain_id: [u8; 16],
    pub height: u64,
    pub round: u32,
    pub step: ConsensusVoteStep,
    pub block_header_hash: [u8; 32],    // 非零为 BftBlockHeader 的 32B BLAKE3 摘要；全零 [0u8; 32] 保留表示 Tendermint nil 票
    pub timestamp_ms: u64,              // 仅用于审计日志与异常跨度告警
}

pub enum KmsSignVoteError {
    DoubleSignViolation,                // 同 (height, round, step) 但摘要不同（含 nil 与非零区块互签），立即熔断告警
    WatermarkRegression,                // 请求位点低于已签最高水位，硬拒绝
    ChainIdMismatch,                    // 链身份不匹配
    WatermarkPersistenceFailure,        // 水位文件 fdatasync 失败，Fail-Closed 拒签
    HardwareSignerFailure,              // 底层 HSM / PKCS#11 会话异常，Fail-Closed 拒签
}
```

### 3.2 `128 字节` 防双签单调水位文件与严格全序状态机
`oasis7-kms` 不依赖外部 PostgreSQL 或分布式数据库，仅在受保护本地持久卷上维护一个固定 **`128 字节`** 的原子水位文件（双槽位 A/B 交替 `pwrite + fdatasync` 防止掉电半写撕裂）：

| 字节偏移 | 字段名 | 类型与长度 | 说明 |
| :--- | :--- | :--- | :--- |
| `0..4` | `magic` | `[u8; 4]` | 固定魔数 `"O7KM"` |
| `4..8` | `version_and_slot` | `u32` | 格式版本号与单调递增槽位序号 |
| `8..24` | `chain_id` | `[u8; 16]` | 绑定的唯一世界/链标识 |
| `24..32` | `highest_height` | `u64` | 已签名的最高区块高度 |
| `32..36` | `highest_round` | `u32` | 该高度下已签名的最高共识轮次 |
| `36..37` | `highest_step` | `u8` | 该轮次下已签名的最高阶段（`1 = Prevote`, `2 = Precommit`） |
| `37..40` | `reserved_pad` | `[u8; 3]` | 显式清零对齐字节 |
| `40..72` | `last_header_hash` | `[u8; 32]` | 在 `(highest_height, highest_round, highest_step)` 处签名的区块头摘要（`nil` 票固定记录 `[0u8; 32]`） |
| `72..124` | `last_signed_meta` | `[u8; 52]` | 最近签名宿主机单调审计时间与预留扩展槽（显式清零） |
| `124..128` | `crc32c` | `u32` | 覆盖前 `124` 字节的 `CRC32C` 校验和 |

每次收到 `req: KmsSignVoteRequest` 时（**Tendermint `nil` 票固定编码为 `block_header_hash = [0u8; 32]`，签名前域分隔前缀显式区分 `NilVote` 与 `BlockVote`，且 `nil` 票同样排他占用 `(height, round, step)` 水位槽**），先校验 `req.chain_id == wm.chain_id`，再按字典序元组 `T(req) = (req.height, req.round, req.step as u8)` 与当前已持久最高水位 `T(wm) = (wm.highest_height, wm.highest_round, wm.highest_step)` 执行严格四分支裁决：
1. **正常前进（`T(req) > T(wm)`）**：先在备用槽位构造新水位记录并完成物理 `fdatasync` 落盘，确认落盘成功后再调用底层 `KmsSignerProvider` 对域分隔摘要执行 Ed25519 签名并返回 `64 B` 签名（严格“先记账锁水位、后出签名”）。
2. **网络闪断幂等重签（`T(req) == T(wm)` 且 `req.block_header_hash == wm.last_header_hash`）**：若验证人节点因瞬时连接中断未收到上一包签名响应而重发完全相同的投票请求（含同槽 `nil` 票重试），由于 Ed25519 签名为确定性算法，安全返回对同一摘要的签名，不破坏防双签安全性且消除重连死锁。
3. **双签攻击或脑裂拦截（`T(req) == T(wm)` 且 `req.block_header_hash != wm.last_header_hash`）**：涵盖两个不同区块摘要冲突及同槽 `nil ↔ 非零区块摘要` 互签，立即返回 `DoubleSignViolation`，熔断冻结当前 KMS 实例签名通道并输出最高级别安全告警。
4. **回滚或乱序滞后请求（`T(req) < T(wm)`）**：立即返回 `WatermarkRegression` 硬拒绝，防止验证人业务节点从旧磁盘快照回滚重启后诱发历史高度双签；恢复投票前必须通过服务闸门完成法定人数区块头核验、防双签水位自检与状态根追平（[`REQ-DCS-005`](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-005)）。

### 3.3 软硬可插拔签名后端与验收解耦
`oasis7-kms` 内部通过单一 `trait KmsSignerProvider { fn sign(&mut self, msg: &[u8]) -> Result<[u8; 64], HardwareSignerFailure>; }` 隔离介质差异：
* **研发与自动化 CI（`SoftwareKeyProvider`）**：使用内存或本地加密 Ed25519 密钥文件，在普通 PR `test_tier_required` 门禁中毫秒级跑完上述全部 4 条水位分支、A/B 槽位掉电撕裂自愈及 `H -> H+1` 交接回归。
* **M5 主网验证人机房（`Pkcs11LunaHsmProvider`）**：通过 PKCS#11 `CKM_EDDSA` 对单次定长字节执行不可导出硬件密钥签名（无需多段大流式 PKCS#11 会话），其物理分区灌装、固件兼容与双机房演练归属独立的主网运维准入清单验收，绝不反向绑定日常业务代码 PR。

<a id="des-p2p-retirement-and-slimming-roadmap-v2"></a>
## 4. 架构淘汰决策、残余风险与后续模块瘦身顺序

1. **废弃过渡方案定界**：[`doc/p2p/design.md`](design.md#des-p2p-bft-composite-protected-backend-v1) 中的 `des-p2p-bft-composite-protected-backend-v1`、`des-p2p-bft-protected-signer-v1` 大帧复合事务以及 `des-p2p-private-transport-memory-v1` 的 `66 MiB` 内联私有候选准入链路正式标记为**已替代过渡设计（Superseded Transitional Design）**。新演进严禁继续在 `oasis7_distfs`、`oasis7_node` 或单权威路径中扩写单行 `PostgreSQL SERIALIZABLE` 巨型混合信封、L0 内嵌 PKCS#11 驱动或跨进程 `SIGSTOP` 冻结接管状态机。
2. **分阶段模块瘦身与代码演进顺序**：
   - **Step A — 剥离客户端宿主后端耦合（L3 纯净化）**：将本地单人/预览世界切换为 Launcher 独立后台子进程（`oasis7-server --profile=local` 为目标名，现行显式本地隔离服务入口见 `crates/oasis7_chain_runtime/src/bin/oasis7_local_server.rs`，不宣称默认切流已完成）；#8064/#8110 已将 `oasis7_viewer_runtime`（`src/client.rs`）收敛为薄客户端库，显式 native legacy Viewer Host 迁至 `oasis7_chain_runtime`。
   - **Step B — 落地 Stage S1 单权威 `CommandWal` 闭环（L1/L2 收口）**：在 `oasis7_proto`（目标名 `oasis7_protocol`，与独立 `oasis7_formal_protocol` 分立） / `oasis7_cas` / `oasis7_runtime` / `oasis7_world_service` 落地 `4 KiB` `IntentEnvelope` + 带外 `256 KiB` 分块校验（现行 O7 chunk-proof v1，远期目标 Bao）CAS 预上传、`CommandWal`（现行帧魔数 `O7W1`，#8159 历史标题沿用 `O7WL` 写法）+ 内存 `DedupTable` + `SnapshotView` 异步检查点与四步恢复状态机，服务工作包 2–4 受控单权威生产与 `Continue` 恢复（#7864/#7865/#8159 持续承接验收）。
   - **Step C — 清理 `oasis7_distfs` / `oasis7_node` 超前重型过渡负担**：归档旧 `#4975` 下围绕单行 PG 全命名空间保留信封、66 MiB 内联候选传输及 L0 内嵌 HSM 的超前重型子单，逐步下线未进入正式生产主路径的复合受保护后端胶水。
   - **Step D — 独立工作区推进 Stage S2（M5 L4 并行研发）**：在 M5 准入阶段以独立二进制实现 `oasis7_bft_sequencer`（对接 L2 `SequencerBackend`）与 `oasis7-kms`（`128 B` 水位防双签 + 可插拔软件/PKCS#11 签名器），先以只读观察节点验证增量批次流，验收齐备后执行 `H -> H+1` 写权交接。

## 5. 需求承接与验证映射

| 上游 requirement / acceptance（path#fragment） | 本设计条款（path#anchor） | 具体 obligation 与适用条件 | 验证方法与证据入口 | 未覆盖与排除范围 |
| :--- | :--- | :--- | :--- | :--- |
| `Trace refs: O7-REQ-0bb14512-622e-48fc-879f-bd9f00127b39`；[REQ-DCS-001](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-001) | [ABCI 共识定序窄缝](#des-p2p-abci-sequencer-seam-v2) | Stage S2 下 `BftBatchProposal ≤ 2 MiB` 仅承载 `≤ 4 KiB` `IntentEnvelope` 与定长 `BftBlockHeader(168B)`；经法定人数重执行核对 `(state_root, receipts_root)` 并达成 `Precommit` 后提交 | [testing-manual.md](../../testing-manual.md) S9A；planned `oasis7_bft_sequencer` 提案边界、CAS 可用性预检与 `SequencerBackend` 一致性单测（`test_tier_required`）及多节点集成演练（`test_tier_full`） | 本次仅交付目标态分册设计；`oasis7_bft_sequencer` 尚未创建，不阻塞 Stage S1 单权威交付 |
| `Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4`；[REQ-DCS-002](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-002) | [ABCI 共识定序窄缝](#des-p2p-abci-sequencer-seam-v2) | `H -> H+1` 写权交接封板 `(state_root_H, dedup_table_cid_H)`，新验证集完整继承 `DedupTable` 幂等水位且 `H` 后永久拒绝旧单权威写入；落后节点按 `256 KiB` CAS 分块追平 | [testing-manual.md](../../testing-manual.md) S9A 与 [S4 分布式演练手册](../testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md)；planned `H -> H+1` 封板、宕机重启禁回退与幂等继承回归 | 本次未执行交接演练；Stage S1 单机崩溃恢复由 [`world-runtime` 设计](../world-runtime/design.md#des-runtime-wal-cow-recovery-v2) 承接 |
| `Trace refs: O7-REQ-103d7ad7-33f2-41b8-a741-a9c4b383b4c3`；[REQ-DCS-003](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-003) | [ABCI 共识定序窄缝](#des-p2p-abci-sequencer-seam-v2) | 受保护验证人节点仅内网连接本机构 Sentry，不暴露公网 IP 或直接服务玩家 WS/CAS 上传；公开节点仅消费已签名区块证书与 `OrderedBatch` | [testing-manual.md](../../testing-manual.md) S9A；planned Sentry 拓扑隔离、非验证角色零投票权与 `≤ 16 MiB` 流式状态追赶负例 | 真实跨机房网络隔离归属 M5 运维准入验收 |
| `Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405`；[REQ-DWE-002](../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-002) | [ABCI 共识定序窄缝](#des-p2p-abci-sequencer-seam-v2) | `BlobRef` 对应 CAS 对象尚未就绪或共识未达成最终性前，待定序意图保持无世界效果，不阻塞当高度其他就绪意图出块 | [testing-manual.md](../../testing-manual.md) S9A；planned 未就绪 `BlobRef` 暂留待定序池与超时过期无副作用单测 | 客户端会话恢复与重审语义由 `world-runtime` 与 `player-entry-distribution` 共同承接 |
| `Trace refs: O7-REQ-792f38f5-82d4-47bc-8b1f-e4d4568e1b46`；[REQ-DCS-004](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-004) | [独立远程签名哨兵](#des-p2p-kms-remote-signer-v2) | 独立守护进程 `oasis7-kms` 以 `128 B` 双槽位 `O7KM` 单调水位（`pwrite + fdatasync` 先锁水位后签名，`nil` 票全零摘要同槽互斥）执行四分支防双签裁决，业务节点零 PKCS#11 依赖 | [testing-manual.md](../../testing-manual.md) S9A；planned `SoftwareKeyProvider` 四分支状态机（含 `nil ↔ 非零区块` 双签熔断）、A/B 槽位撕裂恢复与双签熔断单测（`test_tier_required`）；机房 `Pkcs11LunaHsmProvider` 独立运维验收 | 软件 KMS 单测不代替真实 Luna Network HSM 7 硬件不可导出资质验收 |
| `Trace refs: O7-REQ-ee563883-fe1d-4192-b58b-53251d32920b`；[REQ-DCS-005](../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-005) | [独立远程签名哨兵](#des-p2p-kms-remote-signer-v2) | 水位落盘失败、HSM 会话异常或业务节点回滚触发 `WatermarkRegression` 时立即 Fail-Closed 停签；须完成区块头核验、水位自检与状态根追平后才恢复投票 | [testing-manual.md](../../testing-manual.md) S9A 与 [S4 分布式演练手册](../testing/manual/testing-manual-s4-distributed-and-governance-drills.manual.md)；planned 旧快照回滚拒签与恢复闸门回归 | 本次仅落地设计规范，未运行真实硬件故障注入 |
