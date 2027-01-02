# PR Slicing, Scope-Lock & Circuit-Breaker Specification（暗发布切片、契约锁边界与熔断规范）

本分册由[开发流程规范](source-of-truth.md#small-complete-pr)挂接，定义跨层与中大型改动的**前置契约 Draft 锁边界**、**三段式暗发布切片（Dark / Adapter / Cutover）**、**L0–L3 架构环上限**及**自动熔断与只读拆骨协议**，由 `scripts/check-pr-boundaries.sh`（`.github/workflows/pr-boundary-gate.yml`）执行机器校验（对应工程需求与门禁系统设计见[交付治理、代码卫生与三层度量 PRD](delivery-governance-and-hygiene.prd.md#req-gov-slice-001) 与[配对系统设计](delivery-governance-and-hygiene.design.md#pr-boundary-and-ring-gate)）；通用授权、评审与合入规则以 `source-of-truth.md` 为准。

## 1. 前置契约 Draft PR 工作流（Scope-Lock Before Coding）

1. **计划与逐片边界：** 当前及近期拟执行的代码任务按[预计 PR 边界](source-of-truth.md#planned-pr-scope)核对目标基线（默认 `main`），盘点实际修改的 Crate、架构环、消费者与非锁行数，给出预计 PR 数量 `N` 及有序 `PR k/N`（含 `Slice-Type`、`Allowed-Crates`、预计行数/文件数、交付物与验收、前置、`Active-Path-Impact` / `Non-Goals`）；未细化远期范围保留目标、前置与解除动作。符合单片硬边界且拆分无收益时预计 1 PR；已拆定范围写入原 Issue 的 [PR 实施 checklist](source-of-truth.md#planned-pr-checklist)，实际合入且本片验收满足后勾选。
2. **当前切片的契约 Draft：** 适用前置锁边界的切片（跨层、权限变更、重要持久化协议变更，或预计非锁改动 `>800` 行的完整功能/切流），仅为当前动工的 `k/N` 创建空提交（`git commit --allow-empty`）和 Draft PR，编码前锁定 `Slice-Type`、`Allowed-Crates`（`Dark` / `Adapter` / `Cutover` 必须同步声明 `Trace-Refs`，填写至少一个已在 `doc/` 正式声明的产品或专业要求 `O7-REQ-<uuid>`，禁止以 `N/A` 豁免；无产品/专业要求变更的纯机械维护应归入 `Chore`），并用 `Planned-Slice: k/N`（人工核对字段，非门禁）关联计划。复用预建空壳分支前须 fetch 并刷新到声明的目标基线（依赖稳定未合入前置时按[堆叠开发规则](source-of-truth.md#parallel-task-development)注明固定提交与目标分支）。普通 PR 创建时机仍按开发规范第 4.2 节执行。
   - 规模或依赖使原计划不再成立时，先暂停受影响扩展并更新剩余计划及验收承接；计划更新不自动扩大当前 Draft 已锁定的白名单。
3. **零改动契约态免检：** `0` 文件改动的纯契约 Draft 仅核验 `Slice-Type`、`Allowed-Crates`（及 `Trace-Refs` 语法与 `doc/` 正式声明存在性）元数据完整性即短路放行，跳过重型编译 CI。

## 2. 三段式“暗发布”切片模型（Dark-Launch Slicing）

跨层或预计非锁改动 `> 800` 行的完整功能/切流，按真实依赖与活跃路径风险选用必要的 `Dark` → `Adapter` → `Cutover` 串行交付；已有固定前置完成的阶段直接复用，不为凑齐三片增加无用 PR。单层、范围明确、不涉权限或重要持久化协议变更且 `<= 800` 行的独立任务可直接完整实现后创建 PR。默认机器阈值集中在 `scripts/governance/pr-boundary-limits.sh`（回归测试校验其与本规范一致；调整阈值须同步两处）。行数上限是有效增删行总和的硬上限，不是目标规模，不为压行数删减必要测试或机械切碎。

| 切片类型 | PR 标题前缀 / 元数据 | 行数上限（剔除锁文件与静态 Fixture） | 允许范围与活跃路径红线 | 人工审阅策略 |
| :--- | :--- | :--- | :--- | :--- |
| **增量暗代码单** | `[Slice: Dark]` | `<= 4000` 行 | 新增模块、可选协议字段、内部结构、纯逻辑及单测。**零现网行为变更**，严禁挂载活跃入口或删改旧签名；同模块完整暗实现合并单次交付。 | 快速扫视活跃入口零改动 + CI 全绿即合 |
| **兼容适配单** | `[Slice: Adapter]` | `<= 3000` 行 | 投影、服务、客户端或 Harness 的类型转换与双路径读取兼容，保持主干旧链路 100% 可用。 | 核对边界转换与兼容性 Fixture |
| **状态机切换单** | `[Slice: Cutover]` | `<= 600` 行 | 将已合入 `main` 的暗代码接线至 `actions_resolution`、运行时路由或 Viewer 入口并清理旧开关。**严禁夹带新业务逻辑或无关重构。** | 深度审查规则与安全边界 |

*(注：独立小修补与纯文档/维护分别使用 `[Slice: Bugfix]` `<= 2000` 行、`[Slice: Docs]` / `[Slice: Chore]` `<= 4800` 行。除自动依赖更新机器人外，所有 PR 标题须携带合法 `[Slice: <Type>]` 且非空正文须显式声明一致的 `Slice-Type: <Type>`；`[Slice: Bugfix]` 仅限缺陷修复，门禁拒绝 `feat:` / `feat(...):` / `feat!:` 约定式特性标题借道合入（新增特性须走 `Dark` / `Adapter` / `Cutover` 并声明 `Trace-Refs`）。`Docs` 禁止修改 `crates/*`、`tools/*`、`scripts/*`、`.github/workflows/*`、`.github/actions/*`、`docker/*`、`.codex/*`、构建/锁清单及代码/可执行脚本文件，放行说明文档、Issue/PR 模板与文档静态资源；`Chore` 仅用于不改变产品业务语义的机械或工具维护，不得将新业务/宿主实现或跨层切换伪装为 `Chore`。所有类型均须遵守第 3 节 Crate/架构环边界。)*

<a id="transitional-code-and-cutover-retirement"></a>
**过渡实现标记与 `Cutover` 退役收口：** 先行合入的 `[Slice: Dark]` 未接线实现、`[Slice: Adapter]` 过渡分支及非测试源码中的过渡态 `#[allow(dead_code)]`，须在同行或紧邻前一行注释中关联开放的 `#<issue>`（如 `// dark: #7863`）；跨 FFI/JS 桥接契约、`--no-default-features` 桩模块或仅二进制入口消费等永久结构性保留项，须标注 `// keep(dead_code): <结构性原因>`。`[Slice: Cutover]` 生效时须同步清理已替代的旧开关/桥接、过期活跃文档、废弃配置及旧兼容测试；非中间业务切片（`[Slice: Dark]` / `[Slice: Adapter]` / `[Slice: Cutover]`，未声明 `Planned-Slice: k/N` 且 `k < N`）若可见正文携带针对本仓工单的自动关单指令（`Closes / Fixes / Resolves #<issue>`），须同单回写 `Trace-Refs` 指向的权威需求状态卡/契约文档，或显式声明非自指的 `- Docs-Followup-Issue: #<doc-issue>` 移交回填责任；若拆除超出单片上限，在同一计划内紧接按 `L3 -> L2 -> L1 -> L0` 自顶向下（先调用方、后下层定义）安排清理切片。

## 3. L0–L3 架构环隔离与白名单红线（Architecture Ring & Whitelist Limits）

PR 爆炸半径按根 workspace 成员（`crates/*` 及 `Cargo.toml` 声明的 `tools/*`）划分为四个相邻 PR 切片架构环（注意区别于 Rust 工程契约 `§4.3.1` 的 `L0–L4` Cargo 五层单向依赖拓扑；Cargo 单向依赖与禁止边由 [Rust 工程契约方向矩阵](../rust-governance/rust-engineering-contracts.design.md#boundary-matrix)与 `scripts/cargo-dev-architecture.json` 裁定）：

- **L0（协议、底层原语与网络共识，35 包）：** `oasis7_proto`, `oasis7_bft_protocol`, `oasis7_protected_bft`, `oasis7_node`, `oasis7_net`, `oasis7_net_core`, `oasis7_consensus`, `oasis7_distfs`（支撑：`oasis7_domain_types`, `oasis7_formal_bft`, `oasis7_formal_execution`, `oasis7_formal_incremental`, `oasis7_formal_protocol`, `oasis7_formal_fixture_source`（仅测试）, `oasis7_formal_fixture_support`（仅测试）, `oasis7_test_support`（仅测试）, `oasis7_cas`, `oasis7_local_wal`, `oasis7_private_fs`, `oasis7_transport_storage`, `oasis7_distfs_feedback`, `oasis7_distfs_formal_storage`, `oasis7_distfs_incremental`, `oasis7_distfs_replicated`, `oasis7_consensus_membership`, `oasis7_consensus_tendermint`, `oasis7_node_network`, `oasis7_node_replication`, `oasis7_node_types`, `oasis7_context`, `oasis7_custody_core`, `oasis7_local_signer`, `oasis7_secure_envelope`, `oasis7_signer_protocol`, `oasis7_observability`）
- **L1（世界模拟、运行时与 WASM 扩展，22 包）：** `oasis7_simulator`, `oasis7_runtime`, `oasis7_runtime_kernel`, `oasis7_runtime_paged_plan`, `oasis7_runtime_paged_domain_steps`, `oasis7_wasm_build`, `oasis7_wasm_sdk`, `oasis7_wasm_executor`, `oasis7_wasm_router`（支撑：`oasis7_wasm_abi`, `oasis7_wasm_materializer`, `oasis7_wasm_orchestrator`, `oasis7_wasm_rule_sdk`, `oasis7_wasm_store`, `oasis7_executable_image`, `oasis7_provider_decision`, `oasis7_runtime_agent_host`, `oasis7_runtime_host`, `oasis7_runtime_world_host`, `scenario_test_runner`, `wasm_build_suite`, `wasm_module_observe`）
- **L2（世界状态、投影与服务门面，26 包）：** `oasis7_world_state`, `oasis7_world_state_control`, `oasis7_world_state_effects`, `oasis7_world_state_owned_graph`, `oasis7_world_state_publications`, `oasis7_world_state_records`, `oasis7_world_state_rules`, `oasis7_world_incremental`, `oasis7_world_incremental_core`, `oasis7_world_incremental_domains`, `oasis7_world_incremental_runtime`, `oasis7_world_gameplay_projection`, `oasis7_world_projection`, `oasis7_world_service`, `oasis7_world_service_orthogonal_blob`（支撑：`oasis7_chain_runtime`, `oasis7_chain_entry`, `oasis7_chain_execution_bridge`, `oasis7_chain_node_lifecycle`, `oasis7_chain_http_host`, `oasis7_chain_node_ops`, `oasis7_chain_host_services`, `oasis7_chain_live_services`, `oasis7_dev_test_worker`, `oasis7_hosted_access`, `oasis7_provider_local_bridge`）
- **L3（Agent、客户端、启动器与 Viewer，24 包）：** `oasis7_agent_api`, `oasis7_agent_harness`, `oasis7_model_provider`, `oasis7_client_api`, `oasis7_task_read_api`, `oasis7_client_gateway`, `oasis7_game_client`, `oasis7_viewer_runtime`（支撑：`oasis7_viewer_codec`, `oasis7_browser_game_client`, `oasis7_game_client_formal_verifier`, `oasis7_game_client_formal`, `oasis7_game_client_identity`, `oasis7_game_client_sdk`, `oasis7_game_client_dev_test`, `oasis7_client_cli`, `oasis7_client_dev_test_tools`, `oasis7_client_storage`, `oasis7_launcher_backend`, `oasis7_ops_tools`, `oasis7_protocol_tools`, `oasis7_provider_tools`, `pixel_world_bridge`, `action_seed_codegen`；另前端源码目录 `crates/oasis7_viewer` 为非 Cargo 前端工程，按 L3 与前端门禁规则共管）

**硬性跨度与防越界约束：**

1. 实际修改的每个根 workspace 成员必须落在 `Allowed-Crates` 白名单内（纯文档/脚本填 `none`）；`third_party/` 只读，无豁免禁止修改。前置锁边界切片严禁编码途中私自扩权。
2. 单 PR 最多触碰 **6 个** workspace 成员，且最多跨越 **3 个相邻架构环**（`max_ring - min_ring <= 2`，允许 `L0–L2` 或 `L1–L3`，严禁 `L0 + L3` 跨层穿透）。
3. 例外豁免与拆包单调同步免豁免：全仓机械重命名、底层公共依赖升级、受控 `third_party/` 更新或边界/控制面门禁自身演进，须经维护者授权添加 `pr-boundary-override` 标签放行（`dependabot[bot]` / `renovate[bot]` 默认豁免），但 `pr-boundary-override` **不豁免** `Merge-Hold` 暂停令、英文 PR 标题及非空标题/正文 `Slice-Type` 合法性与一致性校验。常规 `[Slice: Chore]` 净室拆包与架构单调收紧（向 `scripts/cargo-dev-architecture.json` 既有规则单调追加 `forbidden` 禁止边、为当次新增 workspace 包追加 `exceptions: []` 零例外隔离规则、在 `scripts/ci-tests.sh` 增补新包列表及在 `scripts/check-pr-boundaries.sh` 的 `crate_to_ring_static()` 纯增量登记新包环号）由确定性双写同步校验器直接放行，无需申请 `pr-boundary-override`。

## 4. 自动熔断阈值与“只读拆骨”止损协议（Salvage Protocol）

编码或 Rebase 期间触发以下任一条件，**立即停止往原分支追加提交（STOP）**：

- 触碰 `Allowed-Crates` 之外的 Crate，或有效行数、Crate 数量、架构环跨度超限导致 `./scripts/check-pr-boundaries.sh` 失败；
- 跨文件语义冲突无法在当前范围安全解决，或实际组合已不满足设计/验证边界。落后 `main` `> 60` commits 仅告警、`> 150` commits 强告警，Commit 数量本身不触发熔断；实际合并冲突阻断合入，存在明确集成风险时按[合入验证规则](source-of-truth.md#42-评审与合入)验证实际组合；
- 连续 **2 次** Rebase 或修补 CI 经实际证据确认由本片实现/集成改动引入新的编译或测试退化。可归因的环境故障（Runner/GHCR/网络/缓存）及无关模块偶发失败不计入次数，按真实日志排查或受控重试，禁止跳测、降断言或盲目重跑放行。

**只读拆骨流程：**

1. 冻结原分支为**只读标本（Read-Only Donor Branch）**，禁止继续 Rebase 或叠加修补。
2. 基于最新 `main` 依次切出新分支提取合入：`Salvage-1 [Slice: Dark]` -> `Salvage-2 [Slice: Adapter]` -> `Salvage-3 [Slice: Cutover]`（`<= 600` 行最小接线），闭环后关闭原 PR 并回收标本分支。
