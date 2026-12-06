# PR Slicing, Scope-Lock & Circuit-Breaker Specification（暗发布切片、契约锁边界与熔断规范）

本分册由[开发流程规范](source-of-truth.md#small-complete-pr)挂接，定义跨层与中大型改动的**前置契约 Draft PR 锁边界**、**三段式暗发布切片（Dark / Adapter / Cutover）**、**L0–L3 架构环爆炸半径上限**及**自动熔断与只读拆骨协议**，由本地与 GitHub Actions 共用的 `scripts/check-pr-boundaries.sh`（`.github/workflows/pr-boundary-gate.yml`）执行机器校验。通用授权、评审与合入规则仍以 `source-of-truth.md` 为准。

## 1. 前置契约 Draft PR 工作流（Scope-Lock Before Coding）

为防止代码 Issue 在拆解后因未核算硬门禁而在实现期跑偏、临场拆微 PR 或跨层越界，同时避免多切片基线过期：

1. **计划覆盖范围与逐片边界：** 当前及近期拟执行的代码任务按[预计 PR 边界](source-of-truth.md#planned-pr-scope)核对目标分支（通常为当前 `main`）及固定输入，盘点实际需修改的 Crate、架构环、消费者和非锁行数，给出该范围的预计 PR 数量 `N` 与有序切片。逐片说明 `Slice-Type`、`Allowed-Crates`、预计行数/文件数、交付物与对应验收、前置及顺序、`Active-Path-Impact` / `Non-Goals`；后续未细化范围保留目标、前置和解除动作。
   - 符合单片硬边界且拆分没有实际收益时预计 1 PR；30 个代码文件仍是建议，必要原子联动可说明原因后完整交付。需修改的消费者跨越单片 Crate/环上限时，预排符合硬边界的分批适配或切流；按第 2 节选用必要阶段及单片例外。
   - 多个可独立交付结果按实际收益复核是否拆为原生子任务，不设固定 PR 数量拆单阈值。已拆定范围写入原 Issue 的 [PR 实施 checklist](source-of-truth.md#planned-pr-checklist)，创建 PR 后补链接，实际合入且本片验收满足后才勾选。存量任务接手或开启下一批前，按[前置事实与剩余承接](source-of-truth.md#decomposition-evidence-and-remainder)补齐当前及近期计划，保留有效认领、已交付结果和远期义务。
2. **当前切片的契约 Draft：** 适用前置锁边界的切片（跨层任务、权限变更、重要持久化协议变更，或预计非锁改动 `>800` 行的完整功能/切流任务；阶段复用及单片例外仍按第 2 节），仅针对当前动工的 `k/N` 创建空提交（`git commit --allow-empty`）和 Draft，在编码前锁定该片的 `Slice-Type`、`Allowed-Crates`，并用 `Planned-Slice: k/N` 关联计划。基于最新 `main` 准备切片；依赖稳定未合入前置时按[堆叠开发规则](source-of-truth.md#parallel-task-development)注明固定提交和实际目标分支。复用预建空壳分支时，先 fetch 并更新到本轮声明的目标基线。普通 PR 创建时机仍按开发规范第 4.2 节执行。
   - 真实依赖或规模使原计划不再成立时，暂停受影响扩展，先说明原因、更新剩余计划及验收承接。计划更新不自动改变当前 Draft 已锁定的白名单或授权；达到第 4 节条件时执行熔断，其他独立就绪工作可继续。
   - `Planned-Slice` 供人工核对，不由现有边界脚本校验；它不构成新状态或门禁。保留已交付批次当时的计划与证据，新计划注明覆盖范围。
3. **零改动契约态免检：** 当分支处于 `0` 文件改动的纯契约占位态时，`PR Boundary Gate` 仅核验 `Slice-Type` 与 `Allowed-Crates` 元数据完整性即短路放行，重型编译 CI 自动跳过。

## 2. 三段式“暗发布”切片模型（Dark-Launch Slicing）

跨层或预计非锁文件改动 `> 800` 行的完整功能/切流任务，按真实依赖与活跃路径风险选择必要的 `Dark` → `Adapter` → `Cutover` 阶段串行交付。单层且范围明确、不涉及权限或重要持久化协议变更、预计不超过 800 行的独立任务，可在完整实现及自测后直接创建 PR；必须满足所选类型硬上限、白名单及必要验收。前置契约 Draft 的触发不等于必须拆成三片。已由固定前置完成的阶段直接复用；独立且符合下表活跃路径约束的准备性切片，以及本节说明的 `Bugfix`、`Docs`、`Chore`，按各自单片上限执行，不为凑齐三片增加无用 PR。所有类型仍遵守第 3 节 Crate/架构环硬边界及既有豁免规则。默认机器阈值集中在 `scripts/governance/pr-boundary-limits.sh`；本节行数表与第 3 节边界是权威说明，回归测试检查两者一致性。调整阈值时同步配置与权威说明，其他入口仅引用本规范。行数上限是有效增删行总和的硬上限，不是目标改动规模；在白名单、活跃路径及验收边界内，优先完整交付可独立审阅的模块，不为压行数删减必要故障测试或机械切碎。前置契约触发阈值与切片语义保持不变。

| 切片类型 | PR 标题前缀 / 元数据 | 行数上限（剔除锁文件与静态 Fixture） | 允许范围与活跃路径红线 | 人工审阅策略 |
| :--- | :--- | :--- | :--- | :--- |
| **增量暗代码单** | `[Slice: Dark]` | `<= 4000` 行 | 新增模块、可选协议字段、内部结构、纯逻辑及单测。**零现网行为变更**，严禁挂载活跃入口或删改旧签名；同模块完整暗实现应合并单次交付，禁止切碎。 | 快速扫视活跃入口零改动 + CI 全绿即合 |
| **兼容适配单** | `[Slice: Adapter]` | `<= 3000` 行 | 在投影、服务、客户端或 Harness 补齐类型转换与双路径读取兼容，保持主干旧链路 100% 可用。 | 核对边界转换与兼容性 Fixture |
| **状态机切换单** | `[Slice: Cutover]` | `<= 600` 行 | 将已合入 `main` 的暗代码接线至 `actions_resolution`、运行时路由或 Viewer 入口并清理旧开关。**严禁顺手夹带新业务逻辑或无关重构。** | 集中精力深度审查规则与安全边界 |

*(注：独立小修补与纯文档/维护可分别使用 `[Slice: Bugfix]` `<= 2000` 行、`[Slice: Docs]` / `[Slice: Chore]` `<= 4800` 行。`Docs` 禁止修改 `crates/*`、`tools/*`、`scripts/*`、`.github/workflows/*`、`.github/actions/*`、`docker/*`、`.codex/*`、构建/锁清单及代码/可执行脚本文件，放行说明文档、Issue/PR 模板与文档静态资源；`Chore` 适用于不改变产品业务语义的机械或工具维护，如测试/样式文件切分、工具配置和格式化。不得将新业务/宿主实现或跨层入口切换伪装为 `Chore` 规避串行切片。)*

<a id="transitional-code-and-cutover-retirement"></a>
**过渡实现标记与 `Cutover` 退役收口：** 先行合入的 `[Slice: Dark]` 未接线实现、`[Slice: Adapter]` 过渡兼容分支，以及非测试源码中新增的 `#[allow(dead_code)]`，须在同行或紧邻前一行注释中关联承接后续接线/拆除的 `#<issue>`（例如 `// dark: #7863`），以便在关联 Issue 关闭后识别滞留代码；不另设多字段注释语法、固定日历到期挂红或第四种切片类型。`[Slice: Cutover]` 切换生效时，收口义务同步涵盖已替代的旧代码开关/桥接、过期的活跃文档口径、废弃配置项以及仅验证旧兼容路径的临时测试；若完整拆除超出单片 Cutover 行数或 Crate 数量上限，须在同一父/子任务计划内紧接安排按 `L3 -> L2 -> L1 -> L0` 自顶向下（先拆调用方、后拆下层定义）的清理切片闭环，不让过渡层长期滞留。

## 3. L0–L3 架构环隔离与白名单红线（Architecture Ring & Whitelist Limits）

PR 爆炸半径按根 workspace 成员（`crates/*` 及 `Cargo.toml` 声明的 `tools/*` 成员）划分为四个相邻架构环（Cargo 细粒度单向依赖与禁止边仍由 [Rust 工程契约方向矩阵](../rust-governance/rust-engineering-contracts.design.md#boundary-matrix)与 `scripts/cargo-dev-architecture.json` 裁定）：

- **L0（协议、底层原语与网络共识）：** `oasis7_proto`, `oasis7_node`, `oasis7_net`, `oasis7_consensus`, `oasis7_distfs`（及底层原语/存储密码学支撑：`oasis7_domain_types`, `oasis7_formal_protocol`, `oasis7_cas`, `oasis7_context`, `oasis7_custody_core`, `oasis7_local_signer`, `oasis7_secure_envelope`, `oasis7_signer_protocol`, `oasis7_observability`）
- **L1（世界模拟、运行时与 WASM 扩展）：** `oasis7`, `oasis7_simulator`, `oasis7_runtime`, `oasis7_wasm_build`, `oasis7_wasm_sdk`, `oasis7_wasm_executor`, `oasis7_wasm_router`（及同环 WASM/宿主与工具支撑：`oasis7_wasm_abi`, `oasis7_wasm_materializer`, `oasis7_wasm_store`, `oasis7_builtin_wasm_modules`, `oasis7_executable_image`, `oasis7_runtime_host`, `scenario_test_runner`, `wasm_build_suite`, `wasm_module_observe`）
- **L2（世界状态、投影与服务门面）：** `oasis7_world_state`, `oasis7_world_projection`, `oasis7_world_service`（及服务/桥接/Worker：`oasis7_chain_runtime`, `oasis7_legacy_viewer_host`, `oasis7_dev_test_worker`, `oasis7_hosted_access`, `oasis7_provider_local_bridge`）
- **L3（Agent、客户端、启动器与 Viewer）：** `oasis7_agent_api`, `oasis7_agent_harness`, `oasis7_model_provider`, `oasis7_client_api`, `oasis7_game_client`, `oasis7_viewer_runtime`, `oasis7_viewer`（及客户端/工具/渲染桥接：`oasis7_viewer_codec`, `oasis7_browser_game_client`, `oasis7_client_cli`, `oasis7_client_storage`, `oasis7_launcher_backend`, `oasis7_ops_tools`, `oasis7_protocol_tools`, `oasis7_provider_tools`, `pixel_world_bridge`, `action_seed_codegen`）

**硬性跨度与防越界约束：**

1. 实际修改的每个根 workspace 成员（`crates/*` 与已声明 `tools/*`）必须落在 PR 声明的 `Allowed-Crates` 白名单内（纯文档/脚本填写 `none`）；`third_party/` 只读，无豁免标签禁止修改。适用前置锁边界的切片，以编码前契约 Draft 锁定的白名单为准，严禁编码途中私自扩权修改白名单外的 Crate。
2. 单个 PR 最多触碰 **6 个** `crates/*` 及已声明 `tools/*` workspace 成员，且最多跨越 **3 个相邻架构环**（`max_ring - min_ring <= 2`，允许覆盖 `L0–L2` 或 `L1–L3`，严禁 `L0 + L3` 跨层穿透）。
3. 例外豁免：全仓机械性重命名、底层公共依赖升级或受控 `third_party/` 更新，须由人类维护者在 PR 添加 `pr-boundary-override` 标签显式放行（`dependabot[bot]` 自动依赖 PR 默认豁免），Agent 严禁自行添加该标签或绕过门禁。

## 4. 自动熔断阈值与“只读拆骨”止损协议（Salvage Protocol）

编码或 Rebase 期间触发以下任一条件，必须**立即停止往原分支追加提交（STOP）**：

- 触碰了 `Allowed-Crates` 之外的 Crate，或有效行数、Crate 数量、架构环跨度超出上限导致 `./scripts/check-pr-boundaries.sh` 失败；
- 实际跨文件语义冲突无法在当前范围安全解决，或实际组合已不满足设计/验证边界；普通可解决冲突先按第 4.2 节更新分支并验证。门禁脚本仅在落后 `main` `> 60` 个 Commit 时告警、`> 150` 个 Commit 时强告警并提示核对受影响输入；Commit 数量本身不触发硬熔断，不要求仅为追赶 main 而变基或重验。实际合并冲突仍阻断合入；相关依赖或验证输入发生变化且存在明确集成风险时，按[合入验证规则](source-of-truth.md#42-评审与合入)验证实际组合；
- 连续 **2 次** Rebase 或修补 CI 经实际证据确认由本片实现或集成改动引入新的编译/测试退化，仍触发熔断。Runner 初始化、GHCR/网络、缓存下载等可归因的环境故障，以及无关模块偶发失败、无关 main 变化引起的重验，不计入本片功能退化次数。先核对真实日志及受影响输入，环境故障可在既有重试约束内受控重试，无关代码问题按实际归属修复；根因未明时先诊断，不以猜测归为环境故障。必要检查最终仍须真实成功，禁止通过跳测、降低断言、忽略失败或重复盲目重跑放行。

**存量巨型 PR / 熔断分支拆骨流程：**

1. 将原分支冻结为 **只读标本（Read-Only Donor Branch）**，禁止继续 Rebase 整个分支或在原分支叠加修补提交。
2. 基于最新 `main` 依次切出新分支提取合入：`Salvage-1 [Slice: Dark]`（纯类型/独立逻辑+单测） -> `Salvage-2 [Slice: Adapter]`（兼容层） -> `Salvage-3 [Slice: Cutover]`（`<= 600` 行最小接线），闭环后关闭原巨型 PR 并按清理规范回收标本分支。
