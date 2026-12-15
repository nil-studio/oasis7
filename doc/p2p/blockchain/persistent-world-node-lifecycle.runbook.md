# 持久世界与节点生命周期实施记录

日期：2026-10-12。对应需求见 [正式网络分层 PRD](formal-network-tiers-testnet-mechanism.prd.md)，部署边界见 [现行 governed bootstrap runbook](public-testnet-governed-bootstrap.runbook.md)。

本轮依据同日《oasis7 正式持久世界与节点生命周期优化方案》实施。交付围绕同一部署优化目的，原子接通正式持久世界运行与恢复、节点接入、成员追踪与部署管理；根据 2026-10-14 用户快速合入要求，不按 crate 数量机械拆分。本文记录已接通的入口及未完成的验收，不把工程 prerequisite 解释为正式开放。

用户选择先完成代码和本机验证。本轮没有真实故障域、生产部署或公开开放的验收结论。

Trace refs：沿用 [AC-DCS-002](../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#ac-dcs-002) 与 [AC-DWE-002](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-002)，设计承接见 [原 candidate 恢复](../design.md#des-p2p-original-candidate-recovery-v1) 与 [受控 epoch 恢复](../design.md#des-p2p-controlled-epoch-takeover-v1)。本 PR 验证其本机基础设施部分；完整产品验收、新配方/模块行动连续性、正式自主试玩及真实部署矩阵仍按后续范围单独验收，不把 Trace ID 当任务身份或通过证明。

## 恢复优化与后续验证边界

当前 native restore 复用已认证 current/parent Result envelope 的既有有界节点材料，仍核对内容摘要、完整根和最终 head；冷恢复新 RPC 从 777 次降至 6 次，协议期限不变。Business Index 的 257 个空树哈希只依赖固定 codec 与深度，进程内只构建一次；不缓存业务根、对象权威或资格，全部根与证明校验仍逐次执行。完整版本、构建和 CI 结果由 [PR #4683](https://github.com/nil-studio/oasis7/pull/4683)承载。

原生历史读取适配器完整代理既有内容缓存读取与回填，维持共享 64 MiB/16384 项及局部 16 MiB/4096 项上限。读取持久 publication 的 proof 时，每次先按原私有路径和 no-follow/64 MiB 限额读取当前完整文件，再用域分离 BLAKE3 与长度绑定解析 memo；冷 miss 保留完整 CBOR 预算与字段解码，hit 仍核对所请求的位置。memo 仅保留未受信任的解析 proof，最多 256 项和 16 MiB 序列化权重（不是精确堆上限）；不保留 material、authority、Qualified 或失败结论。签名、权限、opaque cursor、历史与切面校验每次照常执行，文件篡改、删除或权限变化不能被旧缓存掩盖。

fixture v87 / production v30 / endpoint release v14 的普通提交/重启、完整八阶段崩溃恢复、副本失联恢复、signer handoff、Frozen/Prepared 副本存活实际场景均有通过证据。旧组合长历史有两次失败：一次第 67 次提交的 RPC EOF（published/双端 head 仍为 70，原 pending 71 保留），另一次完成 70 次变更及最终重开后的普通签名查询超时。后者采样确认重复构造空哈希链的 CPU 热点；不能据此断言旧 EOF 根因已经确定。长历史须由优化后构建及最终 source HEAD CI 重新验证，不沿用这些失败组合签过。

- TODO：继续定位偶发传输 EOF 的服务端错误，并为测试 oracle 提供安全可重建的持久现场；必须保留原请求并按既有 unknown/reopen 合同续做，不增加协议期限或替代 candidate。
- TODO：测试 helper 的名义 20 秒轮询预算目前不能中断同步冷读取；为该读取增加可中断的测试预算并证明超时诊断，保持生产协议期限与资格校验不变。

## 冷证明路径读取与部署边界

[代码 PR #4683](https://github.com/nil-studio/oasis7/pull/4683) 已合入 main，本节新路径 RPC 与 runtime 已可在源码中取得；这不表示部署已启用。仅在核实实际已部署的 P/R 端点与节点工件均包含该改动且版本匹配后，下面的运行合同才适用。长历史场景的最新候选、实际验证结果与历史失败处置由该 PR 的验证记录承载，本文旧版“待重测/待验”记录不用于判断当前候选，也不代签其他 TODO、最终 CI、真实部署或整套验收。

冷路径使用有界只读路径 RPC，单条路径最多 257 个节点，沿用原单节点与 64 MiB 总字节限制；每次远端取路径仍验证双端签名上下文、minimum、完整 root/key 路径及合法 absence，缺节点不能充当不存在。验证成功后只回填原有界内容缓存，不缓存资格或负面判定；原 SDK 30 秒及 RPC 期限不变。本机同版本场景验证不能作为生产 SLO。

部署含此能力的新 runtime 前，先部署支持该 RPC 的匹配版本 P/R 端点，并核对两端版本。旧端点不支持新 RPC 时 fail closed；没有 EOF fallback 或 capability 协商，不能据文档更新推断旧端点兼容。TODO：补充真实混版本正向升级与回退验证；本机同版本通过不代表该矩阵已通过，原权限与资格保持。

## 本机正式入口验收边界与历史基线

本机代码与管理基础设施已随 [#4683](https://github.com/nil-studio/oasis7/pull/4683)（`da890a9125a435969b82f5a14ab3c9143cc0690e`）合入，文档出处见 [#4721](https://github.com/nil-studio/oasis7/pull/4721) / [#4736](https://github.com/nil-studio/oasis7/pull/4736)。2026-10-14 期间的逐轮串行测试计数、耗时与临时路径记录已冻结于历史提交 [`1b6cb1a0`](https://github.com/nil-studio/oasis7/blob/1b6cb1a019f0bf2fcd7e47f986f43fb4131db9cb/doc/p2p/blockchain/persistent-world-node-lifecycle.runbook.md)（其中仅记录于该版本的独有本机样本范围与限制，如受保护 provider 为本机协议模拟、C10/70 次长期历史为 debug harness + release 端点组合等，以该固定 Git 版本为准，不再在正文维护无法取回的 `/tmp/...` 路径）。

本手册现行操作边界保留以下核心不变量：
- 同版本 P/R 恢复、单副本失联只读、健康集合转换与失败关闭均以固定 C0、原请求身份及独立双端资格核对为准；外部 effect 派发仅接受 Qualified outbox 中明确的 target 与 receiver contract 摘要，本机账本不授予资格，外部回执独立于 World receipt。
- 上述本机回归仅覆盖单机进程/协议模拟范围，不构成真实物理故障域、跨版本 shipping 升级矩阵、生产部署或正式玩家自主试玩的验收结论。

全量同步仍有整次树/传输和本地历史容量界限，启动仍从 C0 验证完整保存历史；本轮回收不能被解释为任意大小世界或无限历史同步已完成。World CAS 的路径预检不外推为所有存储路径都有 syscall 级 O_NOFOLLOW。Node Package 已采用目录/文件描述符的 no-follow 读取、具名项身份重验和实际加载映像核验；跨重试工件身份仍绑定路径与 SHA，允许字节完全相同的 inode 替换。

单次 Package 已加载映像资格使用已由内核来源核验的持有文件完成首次完整 SHA-256，再完整读取具名对象并要求摘要相等；两个扫描前后的 no-follow named/held 身份及 device/inode/mode/长度/mtime/ctime（含纳秒）必须一致，最后再次核实际加载来源。这里把原额外的首次具名全读合并到实际映像读取，不以 metadata 或跨操作 digest 缓存代替内容校验；Darwin 可写运行中映像及 Linux 特定 pre-content 情形均不能被当成普遍只读保证。原真实 package image、owner、候选 exit42、精确回滚/再次服务与 120 秒 fixture 上限不因此改变；实际耗时仍由相同场景验证。

有限 Tick 热尾上限为 32 条，每次候选最多归档 64 条旧证书；累计数使用 u64，不以扩大累计常量替代归档。恢复先绑定原已确认 Snapshot 和 CAS reader，再校验完整原前缀及冷热边界。缓存只保存内容寻址字节，不能替代 root、授权、签名或双端资格校验。

本轮集成的本机验收脚本为 `scripts/formal-live-local-tests.sh`，覆盖真实端点子进程及串行 Wasmtime 组合，且已纳入 required tier 调用路径。以上结果不代表脚本覆盖的所有流程均已在同一版本完整通过；长期历史与待验场景仍见上表及本节末尾状态。

<a id="persistent-node-lifecycle-acceptance-followups"></a>
## 后续 TODO 与验收边界（2026-10-14）

用户授权小遗留在实施文档跟踪；这些项不表示当前已通过，也不解除切换、回滚与恢复正确性及 required CI 的合入要求。

- TODO：按真实提交大小和状态规模测量写入至 Qualified 发布的延迟，再确定生产 SLO。长期历史夹具的新请求采用绝对 120 秒等待预算，20/40/60/80/100 秒输出原请求及发布/Node pending 阶段诊断；任务等待与 graceful stop 均为绝对 120 秒夹具预算，不是生产 SLO，SDK、RPC 和生产期限不变。stop 仅重试明确 Pending，保留同一 runtime owner 与原停止工作线程，成功后才重开；其他错误立即失败。完整 70 次精确发布与冷历史断言仍须通过，120 秒后仍缺结果或停止未完成不能按性能 TODO 豁免。
- TODO：在明确获准的真实部署环境验证 P/R 物理故障域、受保护 signer/HSM、服务管理器与部署回退。验收为原 C0/身份不变、故障后原请求恰好一次恢复及独立资格读回；本机协议模拟不代签。
- TODO：在具有精确已提交 execution record/CAS 根的 qualified World 上验证真正不同 SHA 的正向 shipping 升级。当前 compatibility_observer 夹具只具备 materialized World 而没有执行资格，探针必须在停止原节点前拒绝；不同 SHA 的计划或拒绝、同映像真实失败启动回滚均不代签成功升级。不得通过放宽未证明 World 的兼容性检查完成该项。
- TODO：补充 macOS 以外平台的 executable-image/no-follow 路径与真实不同版本产物升级矩阵。验收为合法 prior/candidate 通过、错误加载映像及不兼容持久格式在停止前拒绝；shell stub 不代签真实升级。
- TODO：验证首启 bootstrap 已写入 seed World、但尚未提交 execution record/CAS 时的中断恢复。当前兼容性探针明确拒绝该未证明切面；本轮失败启动回滚测试限于 bootstrap 写入前，不代签该后续场景。验收须绑定获批 seed 与冻结原配置，不能放宽未知 World 的兼容性拒绝。
- 独立测试工作区的兼容矩阵边界：根生产 `Cargo.lock` 与 `tests/libp2p-compat/{legacy,candidate}/Cargo.lock` 均已升级到 `rustls 0.23.46`，`scenario_test_runner` 已迁入根 workspace 共用根锁文件；独立 libp2p fixture 仍不在根 workspace 默认 advisory 检查范围内，跨版本兼容矩阵按专项套件单独验证。
- TODO（P2）：补齐 `--formal-live-config` 与 list CLI 参数的互斥检查。当前 scalar 参数冲突会拒绝，但 `--replication-network-peer` / `--node-validator` 等 list 参数不进入 seen，可能被接受后忽略；正式运行仍只消费固定配置，不授予额外权限。验收应明确拒绝这些混用参数，并覆盖 list 回归。
- TODO（P2）：将 inventory + tier manifest 缺 registry 的错误提前到参数校验；目前完整 authority binder 仍拒绝该组合，但拒绝发生在 runtime lock/keypair 准备之后。inventory 单独输入已补齐早期拒绝，不能以该项 TODO 绕过 authority binding。
- TODO：将本机诊断日志整理为可复用的操作故障排查步骤，保留阶段及原 operation 身份，避免仅凭超时判断故障原因。
- TODO（P2）：owner 启动当前分别为首次不可变身份及 runtime 恢复重放同一固定 C0 历史。可在保持 opaque 资格、writer lock 和错误拒绝的条件下复用验证结果，减少重复读取；本轮不以未验证 marker 替代完整重放。
- TODO：补齐 main 新增的 `GameGoalPublish` / `GameExecutorControl` 冷查询索引及保护记录的整体容量规划。当前两类记录保留在热状态，不删除前驱；原 32 条及字节上限保持，超限明确拒绝且保留世界状态。由于 planner 只计算可归档后缀，可能保守拒绝；验收应证明合法长链完整查询、热容量有界与原控制身份不变，不能靠扩大上限或删除控制记录解决。
- TODO（ST-02/ST-04，blocked）：验证正式玩家 Skill 支持的私有 Formal Game API 与 attached executor binding 后，组织独立 Agent 对 retained task/nonce/control 的目标、问答、断连回读和恢复自主试玩。现有普通合同测试不代签；当前 delivered Skill 指向 LocalProvider，不能证明本轮 formal 消费者。本次仍交付最初定义的本机持久化与管理基础设施，不开放完整 formal 玩法。

## 历史独立评审追溯

2026-10-13 至 2026-10-15 针对 [#4683](https://github.com/nil-studio/oasis7/pull/4683) 的逐轮独立源码评审、文件 SHA-256 与临时日志记录已冻结于历史提交 [`1b6cb1a0`](https://github.com/nil-studio/oasis7/blob/1b6cb1a019f0bf2fcd7e47f986f43fb4131db9cb/doc/p2p/blockchain/persistent-world-node-lifecycle.runbook.md) 及原 PR/评审记录（文档出处见 #4721/#4736）。评审不替代实际组合、真实部署或独立故障域验收。

## 端点服务与旧工程配置

`oasis7_durability_endpoint` 同时提供旧 `replicated_durability_prerequisite` 工程协议和本轮 formal native profile 的独立持钥进程。正式 Node 通过经过校验的外部 C0、manifest v2 和完整初始物料运行；恢复必须具有原恢复权限和受保护端点证据。端点不生成世界、密钥或信任材料。正式配置及运行入口见 [本机节点生命周期 runbook](local-node-lifecycle.runbook.md)。下面保留的配置片段仅说明旧工程协议，不能用作正式信任锚或正式开放证据。

构建、运行入口：

```sh
env -u RUSTC_WRAPPER cargo build -p oasis7_distfs --bin oasis7_durability_endpoint
./target/debug/oasis7_durability_endpoint --config ./primary.endpoint.json
```

配置结构如下；所有信任值和 minimum_head 必须来自该工程协议的原始可信材料。示例中的占位符不是可用身份。程序不生成密钥、世界或信任材料。

```json
{
  "schema_version": 1,
  "trust": {
    "world_id": "original-world",
    "chain_id": "original-chain",
    "genesis_digest": "<original 64-character lowercase hex digest>",
    "authority_epoch": 4,
    "writer_key": "<original writer public key>",
    "primary_id": "primary",
    "primary_key": "<original primary public key>",
    "replica_id": "replica",
    "replica_key": "<original replica public key>"
  },
  "role": "Primary",
  "data_dir": "./primary-data",
  "signing_key_file": "./primary.key",
  "minimum_head": {
    "position": 0,
    "decision_hash": "<verified genesis anchor digest>",
    "qualified": false
  },
  "listen": "127.0.0.1:9101",
  "timeout_ms": 2000
}
```

Replica 使用自己的 role、目录、公钥和私钥。每个服务只读取自己的 endpoint key；RPC 客户端只持 writer key。端点拒绝 signer、角色、世界或 epoch 不匹配。相对路径以配置文件目录解析。私钥须为当前用户所有的私有普通文件；已有数据目录须为私有目录。新端点文件与目录分别以 0600/0700 创建。

服务和客户端均只接受 loopback 地址。跨主机使用必须由受认证、加密的隧道终止在本机 loopback；签名 RPC 本身不提供内容保密。不能直接绑定公网地址或把完整私有对象闭包开放为公共节点读取 API。

`transport::RemoteEndpoint` 与 `ReplicatedCoordinator<RemoteEndpoint>` 复用本地端点的 prepare、决定、proof 保存和原请求查询流程。每个 RPC 绑定原始信任、精确 endpoint role/identity、挑战、minimum anchor 和操作内容。响应由该端点签名并绑定原请求摘要。超时或响应校验失败不能成为 qualified 结果。

同一 slot 已准备候选后，另一个候选在端点持久入口被拒绝。原候选可重试。查询 qualified 必须同时验证原 request identity、候选签名和完整双端证据；响应封套签名不能替代内部证据。

guarded runtime 配置 v2 可填写 `remote_endpoints: {primary, replica, timeout_ms}`，并省略本地 primary/replica 的目录与 key 字段；混用远端和本地端点字段被拒绝。实际执行 driver 复用远端协议，协调进程不读端点私钥。它仍是明确的工程 profile，不能据此宣布正式游戏 runtime 已完成跨故障域提交。

v1 保持原完整配置摘要，已持久 continuation 不重新解释。v2 的执行绑定覆盖 node 身份、调度间隔、原激活与 release policy；目录、监听地址和私钥文件位置不参与绑定，实际公钥仍按固定 trust 验证。调度或 signer 变化不能借搬路径绕过。

v2 执行前将原 continuation、动作、pre-state 完整闭包和执行绑定保存到两端。writer 授权、双端冻结回执和闭合 FrozenCertificate 必须都持久保存，之后才运行实际 Wasmtime。候选证明 v2 绑定原冻结摘要，不能替换动作或 predecessor。已保存完整候选优先原样续交；仅冻结完成且无候选时从原输入重放，保留中断目录，不重新调用模型或选择动作。v1 缺候选的旧恢复拒绝仍保留。

冻结执行绑定还包含显式 Wasmtime policy（fuel、内存、输出与存储参数）及当前执行工件摘要。确定性重放不以 wall-clock 超时产生业务结果，仍实施有限 fuel/内存/输出预算。不同工件不能重放未完成冻结；完整候选则无需重新执行即可沿原证明续交。工件摘要按 `current_exe()` 所指文件读取，部署必须保留不可变工件，运行期间不得原地改写或替换该路径；这不是远程证明，也不能单独证明已映射代码与替换后的路径一致。正式升级和恢复仍须完成授权及工件保留合同。

## 存储与恢复边界

端点新增分段、校验链绑定的不可变 delta 帧。落盘顺序为私有临时文件、写入、文件同步、原子 rename、目录同步。写入不确定后保留 unknown/poisoned，须重新打开并查询原请求。

原 snapshot 保持可读，迁移后作为不可变基底。超过旧 64 条/16 MiB 的历史可恢复、查询原请求并继续 prepare；原请求不同内容继续拒绝。归档不裁剪，原请求与对象证据一直保留。

restore 允许相同证据历史的已完成重试和中断续做。目标已有历史必须是输入的完全相同 qualified 前缀；prepared 尾部、冲突、额外历史或更短输入均拒绝，不覆盖已有记录。

新增 v2 存储以端点签名的热 checkpoint 绑定当前 head、候选/frozen 引用、永久请求 radix trie 根和 revision。对象为不可变、按摘要寻址的有界 archive；历史输入按需读取。head 的签名归档节点绑定 binary-lifting 前序引用，minimum 与原请求的历史归属通过有界路径核对。未被 checkpoint 引用的孤儿文件不能成为权威或伪造去重。

旧分段 journal 的 segment seal 仅为边界 checksum；其原始文件保留，迁移为 v2 后不作为日常全历史 replay 路径。请求索引与归档永久保留，本轮不执行裁剪。`export_evidence` 显式物化完整历史，普通热状态仅保留一个候选/当前记录与冻结输入。历史 reader 的单次验证和缓存仍有有界预算；长期历史场景已在表中指定构建组合完成超过 64 条/16 MiB 的实际验证。全量同步仍受公开传输与本地容量预算约束，不能据此宣称无限历史或任意大小世界。

## 正式合同层与准入边界

`controlled_authority::formal` 使用独立签名域与类型。CanonicalRecord 的身份只覆盖逻辑记录体；Normal、CompletePrepared 和 ReplayFrozen 的签名/证明封套不会改写同一记录身份。Decision 只含双端 final receipt，不能提升为 Qualified：双端都保存完整 Decision 并签出 ProofComplete 后，Qualified 证明才成立，随后端点发布该 head。完整证明保存期间的单端状态不得显示 committed。

输入 Frozen 的 governing manifest 必须等于父记录的输出 governing manifest，执行策略也必须沿合法历史保持一致。每次输入闭包的 ExecutionManifest 摘要与 Cognition governing manifest 是两个不同承诺。实际重放 policy 明确启用 NaN canonicalization 与 deterministic relaxed SIMD，并绑定不可变执行工件；已有 WASM 执行器测试 31 项通过、1 项性能探针忽略。本机实际 formal 执行闭包组合仍在验证中，不作为正式准入收据。

普通读取使用外部指定 InitialActivationTrust 与 independently pinned read checkpoint，再验证 Qualified 历史与 audience/reader-key 绑定的投影 Merkle 证明。权限代数在投影叶内绑定，不能用物理 authority epoch 替代 World 的 capability generation。响应提供的服务签名或 issuer key 不能自行建立初始信任。原 engineering scope 的普通客户端拒绝规则保留；正式 Submit/Lookup/Changes 缺少各自证明合同的路径须显式拒绝。

fencing 的生产门槛包括实际持久实例、单调 floor 和受保护的签名表面。仅远程 oracle 声明强 capability，但端点仍持有可导出的本机 SigningKey，无法阻止旧进程离开 guard 使用复制的 key。此路径必须返回 `FENCING_UNPROVEN`；文件私有权限、目录 fingerprint、签名 enum 或本机测试均不能替代 nonexportable key custody。当前原生端点已接入受保护 signer 接口，只有其签名 custody 与单调 checkpoint 验证通过后才能进入正式 ready；本机 oracle 的协议测试不代替真实防回滚部署证据。issuer 的唯一接续同样要求独立、不可回滚且保留原证书的 witness；本机模拟 witness 只验证协议状态机。

## CLI 与成员查询

flat CLI 的 85 项 OptionSpec 目录统一 canonical/alias、类型、冲突规则、默认值与 help；assignment dispatch 与目录做精确覆盖验证。CLI 拒绝字符串缺值吞掉下一开关、重复标量、正反开关冲突和重复身份绑定。peer 等可重复列表继续可用。以 `--` 开头的字面值采用 `--node-id -- --literal`。

fetch requester 正名为 `--replication-fetch-requester-public-key`；wrapper/observer 配置使用 `REPLICATION_FETCH_REQUESTERS_CSV`。旧拼写暂为有警告的薄适配，冲突的新旧 env 被拒绝。权限仍仅为 fetch；该配置不能授予 writer 或 validator 身份。旧名退役边界见现行 bootstrap runbook。

`WorldGovernanceMembershipView::read` 从单一已验证 committed World 读取原候选、既有 resolver 选择、治理 epoch 和有效 registry。调用者先校验证明并将 CommitRef 的 CAS state_root_ref 解析到真实 state root，adapter 校验 root、world/runtime binding、manifest、finality 与 generation。解析错误直接返回，缺 registry 不回退到 node config。

`RuntimeMembershipApplicationView::startup_projection` 只报告配置角色和启动 registry 来源。当前没有安全 runtime install acknowledgement，`supports_safe_runtime_update=false`，`applied_consensus_membership=None`。治理有效不能显示为 BFT 已采用。现已提供 `validator list/status/wait/watch` 诊断入口，使用现有 `OASIS7_WORLD_SERVICE_ENDPOINT`、`PUBLIC_KEY`、`WORLD_ID`、`GENESIS_DIGEST`、`SCOPE`（必须 public）和 `READ_PRIVATE_KEY` 配置，所有字段采用 `OASIS7_WORLD_SERVICE_` 前缀。服务支持已独立证明的正式 public projection；guarded pinned history 只作为显式工程诊断，必须使用 `--allow-controlled-prerequisite`，默认客户端仍拒绝工程 profile。未知 capability/profile 明确拒绝，不读取本地 registry 冒充正式视图。

watch 为有界、只在 commit 变化时输出的 snapshot polling。`--cursor` 是 minimum CommitRef，不保证重放所有中间转换；`first_observed_in_this_run` 与实际首次生效位置区分，后者未证明时为 null。公开 candidate 只包含白名单字段，不返回 operator owner 或自由文本 revocation reason；原 WorldService projection 的私有字段过滤保留。旧 guarded 客户端遇到新的 capability 枚举可能 fail closed，本轮未交付版本协商。独立 node init/start/status/stop 已接通 compatibility observer、formal public observer 和只读 full-state sync；具体身份、grant 与 ready 边界见 [本机节点生命周期 runbook](local-node-lifecycle.runbook.md)。

每次成员读取使用 OS 随机生成的 32-byte observation nonce；调用者与服务签名都绑定包含该 nonce 的原始查询。旧响应不能用于新的查询。没有有效 registry 时，治理有效性保持 unknown/null，不解释为确定的未生效。

保存的正式 cursor 最多包含 32 帧、16 MiB。预算耗尽时，watch 可从当前配置的外部 C0 独立重读，完整验证后证明新历史包含原客户端的确切 head/authority 与已认证 minimum，并以缓存 compare-and-swap 原子安装新的 journal；失败保留旧缓存及文件。输出与写入文件必须对应同一提交。当前重基依赖单次 inline 历史，C0 到 head 超过 128 步或缺历史仍返回 `HistoryUnavailable`；调用方提供历史页的验证 API 不等于自动网络分页，不能宣称任意长度历史的 watch 重启续读已完成。33 个签名提交的库级重基测试及短历史断线重启的实际 CLI 子进程已通过；超过 inline 128 步的自动网络续页仍未交付。

## 剩余整体验收

| 范围 | 验收与后续边界 |
| --- | --- |
| 已合入本机代码（[#4683](https://github.com/nil-studio/oasis7/pull/4683)） | 健康 durable set 的双安装激活、跨 epoch Normal 读取、原 operation 故障续做；Package stage/promote 与真实失败启动回滚；对应 PR 的 required CI。 |
| 未完成整体验收 | C01—C20、O01—O19、U01—U10 在真实部署环境中的剩余故障交错、物理故障域与平台组合，以及已明确 blocked 的正式 Skill/executor 自主试玩。历史本机场景保留原版本范围，不外推为完整部署通过。 |

[#4683](https://github.com/nil-studio/oasis7/pull/4683) 已完成上述本机代码与管理基础设施合入（文档出处见 #4721/#4736；2026-10-14 期间的一次性快速合入许可仅适用于当次提交，不适用于当前变更）。合入不表示整套部署方案、生产故障域或完整 formal 玩法验收已完成；未实现的 BFT signer/成员写动作继续明确拒绝，不能以本地配置冒充生效。历史 2026-10-14 的 `site/skills/oasis7.md` 静态预检（见固定提交 `1b6cb1a0`）仅针对私有本机 LocalProvider 世界，不代签正式网络自主试玩。

## 本机验证命令

```sh
env -u RUSTC_WRAPPER cargo test -p oasis7_distfs --lib --bin oasis7_durability_endpoint
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --no-default-features --features test_tier_required governance_membership
env -u RUSTC_WRAPPER cargo test -p oasis7_chain_runtime --bin oasis7_chain_runtime --features node-libp2p,test_tier_required parse_options
env -u RUSTC_WRAPPER cargo test -p oasis7_chain_runtime --bin oasis7_chain_runtime --features node-libp2p,test_tier_required controlled_live -- --nocapture
env -u RUSTC_WRAPPER cargo test -p oasis7_wasm_executor --features wasmtime
./scripts/tests/p2p-public-testnet-local-observer-sync.test.sh
./scripts/tests/p2p-public-testnet-observer-triad-rollout.test.sh
```

distfs CI 原 library 测试与 clippy 保留，并包含 endpoint binary。协议故障注入覆盖实际文件同步/rename 边界；多进程测试覆盖独立端点、原身份查询、退出/重启和断连。SIGKILL/进程退出不能证明磁盘断电或真实跨故障域隔离。完整正式游戏路径后续仍须按开发规范执行适用的实际自主试玩与环境验收。

2026-10-12 本机记录：最终端点 canonical 命令通过（library 109 passed / 4 ignored，binary 2 passed）；实际 runtime/Wasmtime 组合测试通过（7 passed / 1 ignored，ignored 为由测试启动的 SIGKILL helper）；WASM executor 30 passed / 1 ignored。此前 runtime 组合测试发现旧 schema-v2 拒绝断言失效及两次轮询等待超时；断言已按新增 v2 支持修正，协调器补充最后 reconciliation error 诊断，避免重负载并行运行后完整组合通过。等待超时的根因尚未独立证实，不能把单次通过解释为已消除所有时序风险。
