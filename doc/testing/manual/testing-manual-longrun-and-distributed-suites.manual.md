# 长稳与分布式技术验证（S6.5、S8–S10）

本分册承接[仓库级测试手册](../../../testing-manual.md)中的存储配置、长稳、P2P 与分布式技术验证。命令和反引号中的仓库路径相对仓库根目录；原验收与证据范围不变，技术套件不替代 L5。

<a id="longrun-distributed-suite-1"></a>
## S6.5：Chain Runtime Storage Profile / Gate 技术核验
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_chain_runtime --lib node_runtime_execution_driver_uses_storage_profile_checkpoint_interval -- --nocapture
OASIS7_CHAIN_STORAGE_PROFILE=release_default bash -x <bundle>/run-game.sh --help
OASIS7_CHAIN_STORAGE_PROFILE=soak_forensics bash -x <bundle>/run-web-launcher.sh --help
OASIS7_CHAIN_STORAGE_PROFILE=dev_local bash -x <bundle>/run-chain-runtime.sh --help
```
- 说明：
  - 用于 `TASK-WORLD_RUNTIME-033` 的 storage profile / bundle wrapper 一致性核验；原 `scripts/oasis7-runtime-storage-gate.sh` 已由 #7446 移除，不再作为现行可执行命令，当前覆盖仅计入实际可运行且同义的检查，缺失项标为待验证（保留原目录/GC/状态及恢复要求，不新设门禁）；
  - 若验证真实 `release_default` cadence，优先对比 `<64` 与 `>=64` 两个采样点，确认 `full_log_only -> checkpoint_plus_log` 切换；
  - 若验证 bundle 入口，只需保留 `bash -x` trace 作为“wrapper 实际注入了正确 profile 参数”的证据；
  - 历史参考证据（固定版本历史样本，不代签当前候选）：
    - `doc/world-runtime/evidence/runtime-storage-gate-sample-2026-03-10.md`（对应已移除 `oasis7-runtime-storage-gate.sh` 的历史样本）
    - `doc/world-runtime/evidence/runtime-sidecar-orphan-gc-failsafe-2026-03-11.md`
    - `doc/world-runtime/evidence/runtime-launcher-profile-consistency-2026-03-11.md`

<a id="storage-profile-retention-density-validation"></a>
<a id="longrun-distributed-suite-2"></a>
### S6.5.1：release_default 保留密度配置断言

此步承接存储专题 [SC-7 配置子断言](../../../doc/world-runtime/runtime/runtime-storage-footprint-governance.design.md#storage-case-sc7)，由 storage profile / QA 在实际候选核验。真实测试定义位于 [storage_profile.rs](../../../crates/oasis7_proto/src/storage_profile.rs) 的 `storage_profile::tests::storage_profiles_scale_retention_density`，当前断言 `release_default.execution_hot_head_heights == 64` 且等于 `execution_checkpoint_interval`；64 是当前 source 断言，不把专业合同的 ≤ 条件改为新的固定数值要求。

```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_proto --lib storage_profile::tests::storage_profiles_scale_retention_density -- --exact --nocapture
```

- 执行时固定 source/tested tree、命令及环境，保存完整 test 输出与退出码；必须实际运行恰好 1 个所列测试并通过、命令 exit=0。过滤后 0 tests、跳过、ignored 或仅编译成功均不能记为通过。
- 该步骤只证明当前 profile 配置的局部断言；不证明实际 retention 窗口、exact-height restore、未重复保留同区间 snapshot、2500 heights footprint 或恢复/服务组合。SC-7 原完整目标、R0–R3、required/full 与同候选验证义务继续独立，不由此步骤替代。
- 本次仅补准确验证方法，未运行上述命令，也未运行节点、GC、恢复或预算验收。driver_storage_profile 的 policy/cache/CAS 集成测试不是该配置 equality 的替代证据。

<a id="longrun-distributed-suite-3"></a>
## S8：长稳与压力技术套件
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
  将 `<comparison-id>` 替换为本次唯一标识，分别登记两侧候选版本、完整参数、wrapper 最终退出码/日志和原始工件路径。stress 会清理指定 out-dir；已有对照树后不得再用默认 `.tmp/llm_stress` 根目录命令，`--keep-out-dir` 也不避免同名文件覆盖。wrapper 日志放在其清理目录之外，按[Web/LLM 证据模板](../../../doc/world-simulator/prd/acceptance/web-llm-evidence-template.md)判定；summary 存在不代表 gate 通过。
- git 跟踪基线 fixture smoke（`test_tier_full`）：
```bash
./scripts/llm-baseline-fixture-smoke.sh
```
- Prompt 切换覆盖对比（定向排障）：
  - 历史脚本 `scripts/llm-switch-coverage-diff.sh` 已不在仓，定向排障请直接核查 `./scripts/llm-longrun-stress.sh --help` 中的切换参数与运行输出日志。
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

<a id="longrun-distributed-suite-4"></a>
## S9：P2P/存储/共识在线长跑技术套件
- 历史恢复记录（2026-02-28）：`scripts/p2p-longrun-soak.sh` 已恢复为可执行脚本，底座为多进程 `oasis7_chain_runtime`（下文 2026-02-28 的 300s 基线样本仅供历史追溯，不作现行发布证据）。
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
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime_host --lib --features test_tier_required runtime_authoritative_recovery_rollback -- --nocapture
```
- 演练通过标准：
  - 能定位 `mismatch_tick`；
  - `rollback_to_snapshot_with_reconciliation` 后 `first_tick_consensus_drift() == None`；
  - `verify_tick_consensus_chain()` 通过。
  - Viewer 缺少签名信封返回 `rollback_approval_required`；篡改、过期、目标不匹配或重放信封返回 `rollback_authorization_invalid`，且两类失败均不得改变 world、journal、batch 或 reorg epoch。
- 参考文档：`doc/testing/longrun/p2p-longrun-soak-and-chaos.prd.md`、`doc/testing/longrun/game-world-state-sync-commit-closure-2026-06-26.prd.md`。

<a id="s9a-gwsc-qa-receiver"></a>
<a id="longrun-distributed-suite-5"></a>
## S9A：链上大世界状态底座自闭环
- 目标语义：本节的闭环对象不是单独的 libp2p/P2P transport，而是 `链上大世界状态底座`：P2P transport、分布式存储/blob closure、replication/gap sync/state sync、consensus/finality、execution record/receipt、observer/validator/storage ops，以及 API/viewer 对同一 world state 的投影。
- Claim boundary / 状态提交闭环首读入口：`doc/testing/longrun/game-world-state-sync-commit-closure-2026-06-26.prd.md`。涉及 world state sync、commit closure、state-sync bundle、observer catch-up 或 API/viewer projection 的结论，先按 GWSC 口径定档，再下钻 S9/S10 执行套件。
- GWSC 的 [QA infrastructure receiver](../../../doc/testing/prd.md#qa-infrastructure-receiver) 固定 source/candidate 与 evidence join；完整 17 QA cases、10 runtime groups、8 SC-9 cells 的目标映射见 [GWSC design](../../../doc/testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md)。设计/fixture/schema存在不等于实现或执行，required 与 full 环境差异按 [tier boundary](../../../doc/testing/prd.md#qa-infrastructure-tier-boundaries) 判定。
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
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime -p oasis7_world_state -p oasis7_world_projection -p oasis7_chain_runtime --lib --features oasis7_runtime/test_tier_required,oasis7_chain_runtime/test_tier_required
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

<a id="longrun-distributed-suite-6"></a>
## S9B：P2P Mixed-Topology Matrix（P2PARCH-6）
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
- 历史冻结的 full-tier 基线结果（2026-04-07，见 `doc/testing/evidence/p2p-mixed-topology-validation-matrix-2026-04-07.md`；不构成当天之外的现行 readiness，NAT/Sentry 实验欠项与重跑方法见下文）：
  - 当日矩阵摘要（7 项 `exact` 通过、2 项 `proxy` 失败；原始运行目录 `.tmp/p2p_mixed_topology_validation/20260407-120951-full/summary.json`）
  - `required_exact_ready=true`
  - `full_proxy_ready=false`
  - 当日失败签名：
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

<a id="longrun-distributed-suite-7"></a>
## S9C：P2P 用户模式自动选择验证（P2PARCH-8/P2PARCH-9）
- 当前状态（2026-04-07）：
  - `P2PARCH-8` 已完成文档冻结：用户层默认只暴露 `自动加入 / 私有安全 / 公网入口` 三档简单模式，底层继续保留 `deployment_mode/node_role` 正式语义。
  - `P2PARCH-9` 已接通 viewer/launcher UX（2026-04-07 历史记录曾由已退役 `oasis7_web_launcher` 透传给 `oasis7_client_launcher`，两者分别随 #10571 与 #7419 移除）：现行由 `oasis7_game_launcher`（`oasis7_launcher_backend`）向 Web `viewer` 透传 chain runtime 的 P2P recommendation payload，展示 requested/recommended/applied user mode、底层 role mapping 和 detection rationale，并为 `public_entry` 提供显式接受/拒绝路径。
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
- `P2PARCH-9` 现行后端可运行入口（原 2026-04-07 基线中的 egui `oasis7_client_launcher` native/wasm 命令已随 #7419 移除，不再作为现行 S9C 门禁）：
```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_launcher_backend --bin oasis7_game_launcher -- --nocapture
```
- 当前 full-tier 对账重点（链端验签或后端代理夹具不代替当前客户端 UI、公网或重启验收）：
  - 现行 `oasis7_game_launcher` / 后端代理层（原 `oasis7_web_launcher` 及其 `/api/gui-agent/*` 接口已随 `#10571` 退役）必须把 `/v1/chain/status` 内的 P2P recommendation/evidence 正确透传（历史 `/api/state` 代理验证口径待按现行入口补测）
  - 现行前端表面若展示用户模式，必须正确反映 requested/recommended/applied user mode、底层 `deployment_mode/node_role_claim` 与 rationale（原 egui `oasis7_client_launcher` 渲染用例已随 #7419 退役，当前前端 UI 覆盖需单独实测，未覆盖项标为待验证）
  - `public_entry` 在 launcher 配置层必须要求显式确认；未确认时 `public_entry` 启动路径必须被拒绝
  - `auto_join -> recommended public_entry -> reject -> keep non-entry mode` 与 `auto_join -> accept public_entry -> restart apply` 这两条路径的拒绝与恢复要求继续保留，需按现行前端/后端入口取得实际验收证据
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

<a id="longrun-distributed-suite-8"></a>
## S10：五节点真实游戏数据在线长跑技术套件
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
