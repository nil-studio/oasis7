# CI 实施与验证手册

本分册承接[仓库级测试手册](../../../testing-manual.md)的实现分布、CI 实施与验收章节；以下命令及反引号中的仓库路径均相对仓库根目录。仅迁移操作方法与原有证据边界，不新增运行结论。

<a id="ci-manual-section-1"></a>
## 实现分布（2026-02-18 历史基线与现行拆包映射）

<a id="ci-manual-section-2"></a>
### 应用主链（world + runtime + simulator + viewer 协议）
- 历史聚合 crate：`crates/oasis7`（2026-02-18 基线已拆解为各独立分包，现行本地命令统一按拆包或 `./scripts/ci-tests.sh required --group oasis7_required` 执行）
- 主要测试分布：
  - 运行时：`crates/oasis7_runtime/src/tests/*.rs`；状态/快照纯值与稀疏投影归 `crates/oasis7_world_state`，服务 DTO/具体 codec/证明适配归 `crates/oasis7_world_projection`。required Rust 测试必须实际执行两个新包的 lib harness，Runtime 的恢复、rollback、retention 与 Service 的 public/owner/delegate/撤权回归继续保留。
  - 模拟器：`crates/oasis7_simulator`（原历史聚合包 `simulator/tests/*` 基线已拆出）
  - LLM 行为与决策契约：`crates/oasis7_runtime_agent_host/src/agent_execution/llm_agent/tests_followups_actions.rs` 与 `crates/oasis7_provider_decision`（`#11230` 拆出零特性决策契约、prompt/budget 与回环 HTTP 单测；原历史聚合包 `simulator/llm_agent/*` 路径已迁出）
  - Viewer live 服务：`crates/oasis7_runtime_host/src/session_worker/application.rs`（内置 `#[cfg(test)]`）
  - 端到端集成：按实际拆包（`oasis7_runtime`、`oasis7_runtime_host`、`oasis7_chain_runtime`、`oasis7_simulator` 等）由 `scripts/ci-tests.sh` 与原生规划器 `oasis7-ci plan`（`tools/oasis7-ci` / `third_party/oasis7-ci`）选择执行（原历史聚合包 `tests/*` 仅为历史基线说明）。

<a id="ci-manual-section-3"></a>
### Pixel World Bridge（Bevy + wasm）
- crate：`crates/pixel_world_bridge`
- 覆盖：
  - Bevy world projection、相机/选中态与渲染逻辑测试散布在 `src/*_tests.rs`
  - 确定性 raster 基线由 `scripts/viewer-pixel-world-bevy-pixel-regression.sh` 采集
  - `wasm32-unknown-unknown` 编译检查覆盖 WebGL2 bridge 的目标特定构建入口

<a id="ci-manual-section-4"></a>
### Viewer Web 前端（JS/HTML + wasm bundle）
- package：`crates/oasis7_viewer`
- 覆盖：
  - source 结构、feedback contract 与 SolidJS 组件测试由 package scripts 提供
  - Web 启动入口：`oasis7_game_launcher`（内置静态服务，`run-viewer-web.sh` 仅保留为兼容/排障工具）
  - Web 闭环采样：agent-browser CLI（详见 `doc/testing/manual/web-ui-agent-browser-closure-manual.manual.md`）

<a id="ci-manual-section-5"></a>
### 分布式与共识子系统
- Node：`crates/oasis7_node`
- Net：`crates/oasis7_net`
- Consensus：`crates/oasis7_consensus`
- DistFS：`crates/oasis7_distfs`
- 这些子系统有独立测试集，但当前 `scripts/ci-tests.sh` 只覆盖了其中一部分（见下文“CI 现状与缺口”）。

<a id="ci-manual-section-6"></a>
### 场景系统
- 场景定义：`crates/oasis7_simulator/src/scenario.rs`
- 场景矩阵设计：`doc/world-simulator/scenario/scenario-files.prd.md`
- 场景是 UI 闭环、协议闭环、压力回归的统一输入源。

<a id="ci-manual-section-7"></a>
## CI 现状与缺口（事实口径）

要求见 [PR 快速反馈与四小时完整回归](../../../doc/testing/ci/ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)。源码已接入快速 profile、完整库存、周期准入和发布结果消费；Rust workflow 每小时第 17/37/57 分钟检查是否到期，四小时是完整回归的启动目标；生效范围由实际合入版本、可信 BASE 与保护设置决定。hosted 完整覆盖、普通成功十分钟/P95 和四小时容量仍待实测，以下命令或本地 fixture 通过不代签这些结论。诊断与优化 CI 工作流、按需选测切片、慢测试分层/并发、编译缓存、预制基础镜像、`timeout-minutes` 棘轮及受信基线演进的操作方法见 [optimizing-ci](../../../.agents/skills/optimizing-ci/SKILL.md)。

<a id="ci-fast-pr-periodic-full-validation"></a>
### 快速 PR 与周期完整回归的实施验收

承接[分层设计](../../../doc/testing/ci/ci-tiered-execution.design.md#ci-fast-pr-periodic-full-design)。先固定 source、实际 tested commit 与可信 policy，使用当前选择器、driver 和 workflow 核对下表。新 profile 仅在可信 BASE 支持时启用，旧 BASE 继续旧完整必要范围。

| 验收对象 | 方法与通过边界 |
| --- | --- |
| 普通文档/配置 PR | 只运行适用基础与增量关系检查，无关子检查及时结束；改动删除/重命名/索引时仍能发现失效关系；全库历史报告在周期层出现 |
| 普通 Rust/Web PR | 计划选择实际 crate/target/features 与必要消费者，保留适用正常/拒绝/边界/缺陷回归；日志证明编译闭包和行为用例均收窄，不能只用测试名过滤或零匹配证明提速 |
| 准入与默认归属 | 按[准入规则](../../../doc/testing/ci/ci-tiered-execution.prd.md#ci-pr-fast-selection)对照纯文档、普通逻辑、接口拒绝及恢复变更，分别得到可解释的基线/影响/风险集合；新增、改名、漏标或无耗时历史的回归不会消失 |
| 候选变更测试分级 | required 改 full 必须在实际 owner/driver 上扩测；嵌套 cfg、跨 module 同名、缺 feature 声明、无扩展 driver 和新 ignore 均有负例。普通 case 删除/改名核对语义替代；Formal 的可信最低库存缺项必须失败 |
| 新增测试与辅助模块 | 沿实际 Cargo target 和静态父模块链证明普通组合可执行；`any(test, feature = "test-support")` 不因另一分支未启用而误拒绝。新增 native item 保留受影响包与风险范围；full 门控、未知宏、不可达父模块、禁用 harness、删除/改名混合与既有门控替换仍有保守或失败负例 |
| support 的扩展 target | 用普通 profile 只执行 library、且没有扩展 feature 的真实小包验证新增 integration：PR 选择扩展后及周期 full 都实际执行该用例；故意失败必须传播，不能因 feature 集合为空或只观察 library 通过而放行 |
| 重型 Formal 分层 | 普通 pr-fast/main-fast 在历史裁剪、crash/retry、共享控制或保守 scope=full 时也不启动重型 Formal；两条可信精确登记的 membership 长例不被 ordinary 批次重复执行，近邻及普通合同仍实际运行。periodic-full/candidate-full 保留五 suite、原场景长度及失败传播，旧 BASE 保留原选择 |
| 超预算与不稳定 | 构造 case 很短但编译很重、整体预计超预算及已有 flaky 的情形；必要集合不被静默裁剪，普通样本不在运行后改类，首次失败不被重试覆盖 |
| 关键边界与共享输入 | 身份/持久化/共识等命中必要定向加测；依赖/工具链或影响不确定时保守扩大并显示原因；未知路径仍失败 |
| 完整覆盖 | 对同源适用清单核对快速集合与迁出项均在 full 执行；保留原断言、场景长度和平台，包含 Clippy、独立浏览器安全 smoke、Command Center 及真实平台矩阵；故意漏项被识别 |
| 失败与产物 | 选中检查失败、取消、超时、缺产物、错 features/target、零匹配、意外 skipped 均使最终汇总失败；未选中与未执行严格区分 |
| 周期与并发 | 核对 schedule 的实际触发、准入判定、相邻完整回归的实际启动间隔、固定 SHA、完整回归独立并发、旧 PR 取消、漏跑/超时可见；main push 不重复触发全部重型回归 |
| 发布与恢复 | 同源 receipt 对应实际当前 run/attempt、成功完整 gate 和相同检查定义；错误 SHA、bootstrap、过期/歧义产物、失败重跑和 API 缺页阻止发布。Testnet 固定候选只可从可信 main 入口验证，原包 smoke 与授权回滚保留 |
| 反馈与容量 | 按 PRD 口径报告窗口与样本数、普通成功 P95、失败/超时/取消和例外、排队/编译/执行及冷暖缓存；完整回归能在周期内完成并保留 PR 容量 |

构造负例时复用现有 selector/result/driver 回归，不以 fake 构建代替真实消费者。实际 hosted 验收至少覆盖上述输入类别和冷缓存；有意注入失败只在隔离候选执行，不修改生产门禁。定时回归持续失败时先定位并验证修复，不能以换频率代替恢复。

<a id="ci-manual-section-8"></a>
### 当前计划与执行命令

workflow 从可信 BASE（`policy_sha`）提取 `third_party/oasis7-ci`、`ci/policy.toml`、`scripts/governance`、`scripts/ci-required-scope.json` 与 `scripts/ci-formal-process-suites.json` 至隔离 `CI_AUTHORITY` 目录（经 `scripts/governance/ci_launcher/oasis7_ci_launcher.py` 解析预置或离线引导的 `OASIS7_CI_BIN`，并由 `scripts/governance/ci_replay/live_shadow_plan.py` 组装绑定 `pr-fast`、`BASE_SHA`、`SOURCE_SHA`、`TESTED_SHA` 的 `PLAN_REQUEST_TOML`）；`CI_AUTHORITY` 不能指向候选自行修改的策略目录。

```bash
"$OASIS7_CI_BIN" plan \
  --input "$PLAN_REQUEST_TOML" \
  --output-selection "$PLAN_PATH"
./scripts/ci-tests.sh required --group oasis7_required --plan "$PLAN_PATH"
```


可信 `fast_test_inventory_version=1` 启用时，native 构建与 strict Clippy 共同消费 `ordinary_fast_targets`。最低 case 必须存在且非 ignored，但目标内所有非 ignored 用例都执行；便携 WASM 范围保持。`required-args --phase native-commands` 输出实际命令列表。完整 profile 保留原库存，并以 `ordinary_full_fast_targets` 追加快速目标的精确无默认 feature 组合；不同 feature 的同名 harness 独立打包和执行。

受信 `ci-required-scope.json` 中的 `independent_bin_runtime_callers` 规则覆盖从 Cargo 包之外直接调用运行时的脚本。该规则在 Rust 规划请求中携带受信的 ordinary native 和 WASM 包清单，由既有包能力配置保留 Host Docker 测试与夹具。仅改脚本和同时改 Rust 的情况都保留这份覆盖，无关路径仍按原定向规则选择。

本地入口（增量物理 fixture 适用于 native Unix，canonical PR runner 为 Linux）：

```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --test pr_fast_runtime \
  --no-default-features --features test_tier_required --locked
env -u RUSTC_WRAPPER cargo test -p oasis7_world_state --test pr_fast_reducers \
  --no-default-features --locked
env -u RUSTC_WRAPPER cargo test -p oasis7_runtime --lib --test pr_fast_incremental \
  --no-default-features --features test_tier_required --locked
```

验收包括旧 BASE/控制自改、未映射与混合风险、测试 gate 正文变化、声明删除替换、共享新增 case 的实际 target 可达性，以及真实 Cargo fixture 对未选重目标的编译失败注入。artifact 缺目标/最低 case/feature 变体、零执行和 Clippy 失败均须传播；完整模式仍保留旧 ordinary、五个 Formal suites 与平台集合。上述本地命令和 fixture 不代签 hosted 十分钟或跨平台 full 成功。

仅在计划选中 `oasis7_required` 时运行该组；选中的 package 为空会失败。未启用独立 target 时，该组按计划收窄 native `--tests`、Clippy 和便携 WASM 包，实际执行全部适用非 ignored 测试。support 以 `--support-plan-file "$PLAN_PATH"` 读取完整计划，Formal 的 `ci-test-artifacts.py build/pack/run` 使用同一 `--plan` 和 `--formal-config`；producer/consumer 计划、source 或 authority 不符会失败。完整计划及逐路径原因保存在 selection artifact，workflow 输出仅用于调度；执行和最终门禁都读取完整文件，避免大批量改动触发环境变量或进程参数长度限制。

`main-fast` 使用 push 的完整差异；`periodic-full`/`candidate-full` 无须 diff，直接从可信库存展开全部组。完整 hosted 图并行执行普通组、Formal、平台和 `./scripts/ci-tests.sh full-extended`，最后由 `explicit-full-gate` 核齐。`full-extended` 单独成功不代表完整回归，本地 `full`/`full-standard` 也不能代签其他 OS 的结果。

发布候选通过 main 上的可信 `rust-full.yml` 入口固定版本（`rust.yml` 仅处理 push / PR，不再接受 full dispatch）：

```bash
gh workflow run rust-full.yml --ref main -f run_mode=full -f source_ref="$SOURCE_SHA"
```

不传 `source_ref` 时验证所选 main 事件的固定 SHA。非 main 的 `--ref <candidate-branch-or-tag>` 仍可只读验证接线；可信 main 尚无新 profile 时，该首次运行使用旧完整库存并标记 `bootstrap_full`，不能取得发布资格。所有 manual full 都不能替代 PR 必需事件的检查。

发布消费者使用 `ci-full-result.py verify --source <sha>`，默认完整查询最近 30 天相关 main full runs，并消费保留 30 天的准确 attempt receipt。`--run-id` 可限定准确运行，仍核对其当前 attempt、固定 source/tested/policy、检查定义及真实完整 gate；较新同源运行缺当前成功结果（含 pending/running）或失败重跑不会自动退回旧绿色。Testnet 的 `--allow-candidate-source` 只允许 main 上的 `testnet-packages.yml` 使用，保留固定候选来源，不免除完整验证；Release/Mainnet/ECS 继续要求原 main 来源合同。

主线健康只读检查使用已获准的 `GH_TOKEN`/`GITHUB_TOKEN`，不在命令中打印凭据：

```bash
GITHUB_REPOSITORY=nil-studio/oasis7 python3 scripts/ci-full-result.py health
```

它观察最近两天 schedule 的实际 attempt，并回看旧 run metadata 与全部活动轮，通过实际 jobs 和 admission 产物排除合法轻量空跑，报告最近实际 full、最近成功 SHA 与提交区间。空跑不会清除先前 full 失败或更新成功 SHA；缺失/错身份/冲突的 admission 保留未知。每二十分钟观察只增加补偿机会，实际 full 启动间隔仍须从 Actions 验收。五小时未启动、未完成轮超四小时、无最近成功或失败均返回非零；新 pending/running 不清除上一终态失败。该命令不是发布 qualification，也不代表外部定时巡检已启用，既有 CI 回顾任务按实际授权调用。

<a id="ci-manual-section-9"></a>
### 当前 CI/脚本已覆盖
- 入口 A：`scripts/ci-tests.sh`（主流程）
- `commit`：
  - `./scripts/doc-governance-check.sh`
  - `./scripts/check-script-executable-bits.sh`
  - `cargo test -p oasis7_consensus --lib`
  - `cargo test -p oasis7_distfs --lib --bin oasis7_durability_endpoint -- --test-threads=1`
  - `npm --prefix crates/oasis7_viewer run test:feedback-contract`
  - `npm --prefix crates/oasis7_viewer run test:ui`
  - 用途：显式本地诊断 baseline，不由普通 `pre-commit` 自动执行；不包含 `oasis7_required_packages` 核心拆包测试组（`./scripts/ci-tests.sh required --group oasis7_required`），但包含 repo-owned Viewer Web contract + Solid 组件锚点回归。
  - 范围：该入口不调用 `rust_baseline`，因此不运行 Rust 文件体量检查或 fmt；需要这些检查时另行显式运行 `./scripts/ci-tests.sh required --group rust_baseline`（也会执行该组的其他检查）。
- `required`：
  - `./scripts/doc-governance-check.sh`
  - `./scripts/check-script-executable-bits.sh`
  - `./scripts/check-rust-file-size.sh`
  - `cargo fmt --check`
  - `./scripts/ci-tests.sh required --group oasis7_required`（对 `scripts/ci-required-scope.json` 中的 `oasis7_required_packages` 执行 `--tests --features test_tier_required`）
    - 这是核心拆包集合的必要 feature 入口；hosted ordinary 实际按计划选择受影响 package，并保留全部适用非 ignored 测试。runtime builtin wasm 扩展用例保留在 full，命中必要风险或分级迁移时仍在 PR 加测；标签本身不证明轻量。
  - `cargo test -p oasis7_consensus --lib`
  - `cargo test -p oasis7_distfs --lib --bin oasis7_durability_endpoint -- --test-threads=1`
    - 具名 `tests/incremental_industry_jobs.rs` 迁入后，driver 追加默认 features 的 `cargo test -p oasis7_distfs --test incremental_industry_jobs -- --test-threads=1` 及该目标的严格 Clippy；同一可信计划的精确快速库存未选择行业目标时，两者都不追加，以保持既有快速路径覆盖。无精确库存、策略变化、full 或独立本地组仍执行；行业目标及 support 的直接或混合变化必须保留行业覆盖。行业选测不由 library Clippy 的转交 owner 决定，执行时仍归 DistFS，非法计划和 helper 失败必须传播。Formal 独立产物继续只构建 library。新目标必须先由可信 BASE 的 planner 证明真实执行根与完整模块门控。
  - `npm --prefix crates/oasis7_viewer run test:feedback-contract`
  - `npm --prefix crates/oasis7_viewer run test:ui`
  - `npm --prefix crates/oasis7_viewer run build:software-safe`
  - 变更 `oasis7_game_client` 时，`workspace_support` 运行独立包的全部 targets strict Clippy 和库测试，并沿 Cargo 依赖图保留主应用消费者。CLI 可用 `cargo run -p oasis7_game_client --bin oasis7_game_client -- --help` 单独验证。
  - 变更 `oasis7_agent_api` 或 `oasis7_agent_harness` 时，planner 选择 `workspace_support` 内实际受影响的 package profiles：API wire-contract 集成测试、Harness 单元测试及对应 strict Clippy；Cargo 依赖图仍保留 `oasis7` 消费者组。Launcher 代码变更保留 native profile 与 `launcher_web`。支持包清单位于 `scripts/ci-required-scope.json` 的 `package_capabilities`（由原生 `oasis7-ci` 规划器在 `tools/oasis7-ci/src/plan_projection.rs` 物化 `workspace_support_execution_contract`）；驱动以 `--support-plan-file` 读取 trusted selector 的完整 JSON 文件，旧 `--support-plan` JSON 参数继续兼容。文件路径一直传到解析器，不将完整 JSON 插入 shell 源码、环境或后续进程参数。
  - support profile 计划版本为 1；空、未知、重复 profile 或未知版本拒绝，保守 full scope 展开完整库存。旧 trusted planner 没有 profile 版本字段时仍执行完整支持包库存，不提前缩测；控制/manifest/lockfile/影响不确定及非包规则保守扩大，已确认的未登记路径明确失败。每个 profile 的命令成功后才输出完成标记，失败仍由 `required-gate` 聚合。直接本地 `required --group workspace_support` 不传计划时保留原完整入口。
  - planner 始终声明 `baseline`：这是 required-gate 的普适治理/契约入口，不等同于每个 Rust、Node、provider 或 P2P 套件都对所有路径执行。baseline 保留受影响文档、反向引用及必要全局不变量；`--full-corpus` 历史报告按需显式运行。规则、范围选择或解析器改变时运行全部适用治理回归，并核对完整适用文档集合。
  - 触达场景定义、场景 integration test 或场景 PRD 时，planner 追加 `scenario_regression`，运行窄命令：`env -u RUSTC_WRAPPER cargo test -p oasis7_simulator --test oasis7_init_demo --features test_tier_full oasis7_init_demo_runs_`；不追加 test-harness 参数，保证 `CI_VERBOSE=1` 的 Cargo verbosity 仍由 wrapper 正确处理。
  - provider remote-HTTPS、P2P/testnet、state-sync、S10 与 release-preflight contract 只在 planner 选择 `operational_contracts` 时运行；对应跨平台 workflow jobs 未命中时直接 skip，保留 stable context 的同时避免 docs-only 或不相关 PR 分配 runner 执行跨域 operational work。
- `full`：
  - 调用 `run_full_required_superset`、`rust_baseline` 及 full 扩展，另加 `formal_process`；`full-standard` 保留普通与扩展部分。
  - 已补齐 `oasis7_required_packages` / consensus / distfs / node / net 的组级 Clippy（net 默认启用 libp2p）、默认 snapshot 回归，以及依赖本轮实际构建的 `viewer-auth-browser-security-smoke.mjs`；workspace-support 的原检查保留（历史聚合单包已由 #7440 移出 workspace 并由 #7459 删除，不再以单包命令作为现行入口）。
  - hosted 完整覆盖由全部配置组、平台矩阵和 full 扩展共同提供，不能仅凭本地函数名或单个 `full` 命令通过推断跨平台完整结果。
  - 主包拆解后现行全量执行由 `./scripts/ci-tests.sh full` 按 `oasis7_required_packages` 实际拆包库存（`oasis7_runtime`、`oasis7_runtime_kernel`、`oasis7_world_state`、`oasis7_world_state_control`、`oasis7_world_state_records`、`oasis7_world_incremental_core`、`oasis7_runtime_host`、`oasis7_chain_runtime`、`oasis7_chain_node_ops`、`oasis7_simulator` 等）附加 `--tests --features test_tier_full,wasmtime,viewer_live_integration` 调度执行（不改变既有 CI 路由）。
  - `cargo test -p oasis7_node --lib`
  - `cargo test -p oasis7_net --lib`（默认启用 `libp2p` 和 `self_tests`）；vendor 和 WASM 检查保留各自入口。
  - `./scripts/llm-baseline-fixture-smoke.sh`
  - `run_workspace_support_full_feature_tests` 按实际 manifest 对适用 support 包执行 required/full/wasmtime/viewer 等完整 feature 并集和 `--all-targets`，与原 profile 共同保留首次 PR 之后的周期覆盖。
  - 构建真实生产 `oasis7_chain_runtime` / `oasis7_game_launcher`：Chain 所属包启用 `wasmtime`，Launcher 使用 `oasis7_launcher_backend` 的默认 features，两者均不含 test-tier feature。`scripts/hosted-local-mock-production-guard.py` 按所属包核对 Cargo artifact 清单中的 manifest、bin target、非 test harness 与各自的 feature 要求，再分别启动并核对 Hosted local-mock funding 参数被生产 guard 精确拒绝；不以其他启动错误代替拒绝结果。
  - 对 `oasis7_required_packages` 执行 `--features test_tier_required,wasmtime --lib --bins`：启用跨 crate 测试夹具，保持未启用 `test_tier_full` 时的严格 Wasmtime 默认预算。驱动按相同 features 构建 Viewer，并通过 `PRE2_VIEWER_BINARY` 传入 Cargo 返回的真实路径；不依赖预先存在的 executable。
  - `run_full_required_superset` 显式调用当前 scoped-required capability；重叠 support shard 只保留一次。仍以实际命令为准，不能据函数名推断每个 required 子检查都覆盖。
  - 独立分片 `full-core` 运行 `run_required_gate_checks`、能力契约测试及 `oasis7_required_packages` 的 `--tests --features test_tier_full,wasmtime,viewer_live_integration` 重型分片；独立 `full-support` tier 运行其余共识/存储/网络/支持包/Viewer 分片并对 `oasis7_required_packages` 运行 `--features wasmtime --lib --bins`（不启用 `test_tier_full`，保留严格 Wasmtime 默认预算与由 `oasis7_session_worker` 构建产物注入的 `PRE2_VIEWER_BINARY`）；`full` 和 `full-standard` 使用上述 `test_tier_required,wasmtime` 参数及对应 Viewer artifact。

`./scripts/ci-tests.sh` 不设默认 tier；省略参数会打印 usage 并失败，避免误把升级专用的 `full` 当成本地默认。

- 入口 B1：`.github/workflows/rust.yml`（普通 `pull_request` / `push` 快速门禁：`pr-fast` / `main-fast`）
  - select 从 Git diff、base/head Cargo 依赖关系和小型目录映射选择真实验证组；不再承载定时 `schedule` 或手动 Full `workflow_dispatch`。
  - 轻量 baseline 始终执行；Rust、Web、平台、打包和 operational 组按适用范围并行。
  - `required-gate` 是最后汇总，明确依赖 select 和所有测试组；选中组必须真实成功，失败、取消、缺失及意外跳过均失败。
  - 控制逻辑或共享输入变化、未知影响及依赖解析失败扩大普通 required；迁移 PR 使用完整保留组，不由候选选择器缩小覆盖。
  - CI 和评审结果使用真实 HEAD、测试对象、Actions 运行和 review 记录，不依赖 Task、Project 或通用 receipt。
  - `pr-fast` 只读消费缓存，`main-fast` 默认只读。只有可信计划明确启用写入能力、workflow/source/tested 均绑定当前 main push 且普通产物 producer 采用完整 ordinary 范围时，才可按预算保存 ordinary workspace library 缓存；旧 BASE 回退保留原权限分支。
- 入口 B2：`.github/workflows/rust-full.yml`（周期 `periodic-full` 与手动候选 `candidate-full` 完整回归，区别于普通 `rust.yml` 及显式本地 `./scripts/ci-tests.sh full*` tier）
  - 周期 `schedule`（UTC `17,37,57 * * * *`）与手动 `workflow_dispatch`（`run_mode=full`）均由 `.github/workflows/rust-full.yml` 声明；每 20 分钟观察一次与满四小时（且无活动 full）准入仅为观察窗口与目标，不是实际触发间隔或执行频率承诺。完整 profile 从可信库存展开全部配置组和适用平台，专项环境仅在普通 CI 存在具体不足时使用；可信 main 的完整 producer 保留原预算内缓存写入，候选完整回归缓存只读、不写 trusted sentinel。
  - select summary 记录 source/tested/policy 三个 SHA，candidate-full 另记录实际 tree；artifact 绑定 tested commit 与真实构建输入。main manual full 可固定不同于 workflow 事件的 candidate source；它验证所选源版本，不自动代表最新 main 合并组合，必须核对 `explicit-full-gate` 的所有实际依赖，而非单个扩展 job 或旧运行。
- 入口 C：`.github/workflows/wasm-determinism-gate.yml`（构建 hash / receipt evidence 独立 gate）
  - GitHub-hosted runner 矩阵：`(m1|m4|m5) x (ubuntu-24.04/linux-x86_64)`
  - planner 先执行：`./scripts/plan-wasm-determinism-scope.sh --event-name <push|pull_request|workflow_dispatch> --base-ref <base> --head-ref <head>`
  - 仅命中的 module set 会实际执行：`./scripts/ci-m1-wasm-summary.sh --module-set <m1|m4|m5> --runner-label ... --out ...`
  - planner 校验后输出同源 `selected_module_sets_json`；collect/verify 在 job 层过滤 skip，并只展开选中模块。无关改动只运行 planner，单模块共三个 runner jobs，全部模块共七个。planner、collect 或 verify 失败均不能算通过。
  - Wasm workflow 按 workflow 和 PR 编号取消过期运行；非 PR 使用独立 run_id。只有后继匹配事件触发运行时才取消旧运行。
  - verify job 会按命中的 `module_set` 下载 summaries，并执行：`./scripts/wasm-release-evidence-report.sh --module-sets <m1|m4|m5> --skip-collect --summary-import-dir <downloaded-summary-dir> --expected-runners linux-x86_64`
  - verify job 同时上传 `summary.md/json + logs + module_sets.tsv` 的 release evidence report artifact
  - collect 失败时另保留 `wasm-candidate-raw-<module_set>-<runner>-<run_id>-<attempt>` artifact，保存 7 天，只包含实际生成的 `.wasm`、`.metadata.json` 和 `.build-receipt.json`；构建早期失败时可能不完整，上传成功不改变原 gate 的失败结果。成功运行不重复上传这些诊断原件。
  - `docker/wasm-builder/Cargo.lock` 等 producer 输入改变后，即使 WASM hash 未变，candidate identity 仍需刷新。从同一实际源码与 recipe 的三组运行取得全部 37 组原件，保留原 bytes，拒绝路径穿越、重复文件和覆盖；在匹配源码的本地工作区按[候选基线生成约定](../../../doc/world-runtime/wasm/wasm-deterministic-build-pipeline.design.md)运行 `OASIS7_WASM_SYNC_WRITE_ALLOW=local-dev env -u RUSTC_WRAPPER cargo run --locked -p oasis7_wasm_materializer --bin oasis7_wasm_identity_sync -- --candidate-baseline-prepare "$PWD" <raw-dir> <new-staging-dir>`，审核 staging 后提升 candidate 文件，再对 m1/m4/m5 执行 `--candidate-baseline-check "$PWD" <raw-dir> <module-set>`。CI 不生成或提交基线；缺原件不得用日志哈希补造 receipt，也不修改冻结的 release 清单。
  - 若要补独立跨宿主产物证据，可把外部 Docker-capable macOS runner 产出的 summary 作为额外 import 输入，再以 `--expected-runners linux-x86_64,darwin-arm64` 做离线对账；该结果不属于 `test_tier_full`，也不替代 `./scripts/ci-tests.sh full`

<a id="ci-manual-section-10"></a>
### CI 工具缓存与 local-signer 验证

- Viewer 的 `viewer-js-required`、`viewer-performance-report` 只恢复当前 Cargo.lock 版本的 wasm-bindgen CLI 目录；key 包含 OS、架构、Rust 版本和两个安装 helper 的 hash，不使用宽松恢复。精确命中必须验证目录内 binary，损坏命中直接失败；冷目录以 `--ensure-cache --print-bin` 安装并验证。普通 PR 不保存该工具缓存。
- 现有 main schedule/manual-full `full-regression` 是唯一工具 writer，准备成功后立即保存，再运行 full tests。`rust-cache.yml` 的 `shared-native-cache` 裸机作业与 `scripts/ci-shared-native-cache.py` 已退役，剩余镜像与浏览器缓存（`browser-archive-cache`、`rust-image-native-cache`、`rust-image-component-cache`、`web-wasm-cache`）全部在容器内生产；`ci-shared-native-trusted-v4` 仅保留为只读（`save-if: false`）冷未命中回退。首次写入与后续自然 Viewer PR 的热命中需分别从日志核实；热路径应无 CLI 源码安装，缓存成功不代表 full 回归通过。
- 共享依赖预热与退役保护的验证：运行 `python3 scripts/tests/ci-rust-cache-build.test.py`、`python3 scripts/tests/ci-rust-cache-admission.test.py`、`python3 scripts/tests/ci-cache-maintenance.test.py` 和 `bash scripts/tests/package-workflow-cache-reuse-contract.test.sh`，核对 `shared-native-cache` 退役合同、剩余容器缓存准入与 v3 退役保护。精确命中只省去重复预热，前缀 hit 或 miss 必须完整编译。
- hosted 分别核对 Rust full 的全部选中结果与独立缓存 run 的准备、编译、实际保存；缓存 run 不产 full receipt。完整回归保持原成功/失败/取消判定及发布消费者的整条 run 成功要求，不能把缓存成功算成测试通过。补齐 fast 依赖后的普通 PR 收益须包含首次 v4 冷恢复、后续实际命中和测试执行成本。
- Linux packaging 与 full 通过 discovery 运行 local-signer 完整 suite：`python3 scripts/ci-local-signer-tests.py`。只允许已知 Darwin descriptor 项 skip；零测试、缺 native 项、导入错误、其他 skip 或失败均返回非零。
- fleet-health 的 Linux/Windows/macOS 原生分片执行 `env -u RUSTC_WRAPPER cargo test --locked -p oasis7_hosted_access`，覆盖永久 OS 锁、双 stale 回收者、崩溃释放与 nonce 原件并发消费；仅适用于受信本地文件系统，不证明网络共享盘或多机互斥。该包的修改选中 fleet-health。
- fleet-health 的 macOS 分片执行 `TMPDIR=/private/tmp python3 scripts/ci-local-signer-tests.py --require-darwin`，native descriptor 必须真实成功且整个 suite 不得 skip。 Docker/Linux packaging 仍只跑 Python。macOS 还须在已准备固定 Rust 工具链后，由安装器构建器生成私有临时夹具，并真正执行唯一的 Rust installer boundary importer；零执行不算通过。测试目录与 local-file-signing runbook 选择 packaging/fleet；四个 Python 生产入口另选 workspace_support；未知生产模块继续 full。
- CI 控制改动的 PR 仍由可信 base selector 选择全部适用组。候选 selector 的精确路由仅在合入后成为可信规则，required-gate 的组集合与失败判定保留。
- 本地合同验证：`bash scripts/tests/plan-wasm-determinism-scope.test.sh`、`bash scripts/tests/ensure-wasm-bindgen-cli.test.sh`、`python3 scripts/tests/ci-local-signer-tests.test.py`、`cargo test --manifest-path tools/oasis7-ci/Cargo.toml --locked`、`python3 scripts/governance/ci_gate/test_ci_gate.py`、`python3 scripts/tests/ci-workflow.test.py`；前三项接入 workflow_governance。
- net 的 libp2p/Python/WASM 检查、Viewer auth smoke 与 performance visual build 均通过 `ci-tests.sh --group` 执行一次；YAML 负责工具、浏览器和依赖准备。stable 安装使用 minimal 并显式安装 rustfmt/clippy，nightly、rust-src 与 WASM targets 保留。

<a id="ci-formal-process-validation"></a>
### 真实进程分片与产物复用验证

要求与机制见[真实进程验收要求](../../../doc/testing/ci/ci-tiered-execution.prd.md#ci-formal-process)和[调度设计](../../../doc/testing/ci/ci-tiered-execution.design.md#ci-formal-process-design)。

- 可信 BASE 启用 `formal_full_profiles_only_version=1` 后，普通 `pr-fast/main-fast` 不运行重型 Formal producer 或分片，即使 `scope=full`、命中关键风险或追加 `formal_process`。`periodic-full` 与显式 `candidate-full` 必须执行全部五个逻辑 suite；CAS/Formal Protocol 普通库、单元及 CI 合同测试继续按影响选择。旧 BASE 缺能力时仍按旧规则，策略 PR 自身可能仍运行 Formal。
- 核对 ordinary 日志中的 `ordinary_formal_deferred`：只后移可信计划精确列出的两条 membership 长例，不按 `formal` 名称批量过滤。真实 libtest 回归验证近邻仍执行、普通失败仍阻断，full/旧 BASE 仍执行延期 case 并传播其失败；完整库存回归核对两 case 仍各归属一个实际 Formal 分片。
- `./scripts/ci-tests.sh required`：普通检查，不隐式启动独立重型链路。
- `./scripts/ci-tests.sh required --group formal_process`：准备产物后顺序执行全部真实进程分片；兼容入口 `./scripts/formal-live-local-tests.sh "$PWD"` 调用相同清单和运行器。
- `./scripts/ci-tests.sh full`：full-standard 加重型验收。本地 `full-standard` 执行普通与扩展检查；hosted periodic/manual full 分别启动全部普通组、`full-extended` 与共享 Formal 产物矩阵，不重复调用整套普通入口。
- 合同回归：`python3 scripts/tests/ci-formal-process.test.py`、`cargo test --manifest-path tools/oasis7-ci/Cargo.toml --locked`、`python3 scripts/governance/ci_gate/test_ci_gate.py`、`python3 scripts/tests/ci-workflow.test.py`。使用 Rust 工具链与 Python 3.11+；覆盖精确零匹配、清单遗漏/重复、旧基线扩大、选中后失败/取消/跳过、绝对期限和真实小型 libtest。
- hosted 验证检查构建与各消费 job 位于不同 Linux runner：下载同 tested SHA 的消费者 tar.gz、核对 manifest 与所选执行闭包、无本地 target 前置时运行全部真实用例。不得在分片调用 Cargo。普通组与正式矩阵分别依赖各自 producer，正式矩阵不等待普通构建；互斥正式 producer 恰有一个成功且另一个跳过，任一必选分片失败则固定汇总失败。
- Formal build/pack/run 使用同一可信 `--formal-config`、计划与 source；失败任务重跑可复用实际成功 select/producer 的先前 attempt，产物按真实 producer attempt 核验，不要求三步都发生在当前 attempt。BASE 最低 case/ignored filter/batch/script 与候选新增项取并集，manifest 绑定 authority 摘要。删除候选条目不能消除旧预期 case，缺 case、身份变化、计划外物理 shard 或 authority 不符必须失败；普通测试的语义退役仍按既有评审处理。
- 分路构建回归用真实微型 Cargo workspace 完成 `formal-debug`、`formal-endpoint`、`merge-formal`、完整分包和下载后执行，核对 debug opt0 保留断言/溢出检查，旧 opt2 Formal 组件与完整 bundle 在删除或改变执行版本标记后仍被拒绝，storage 专项独立保持 opt2、endpoint release opt3。缺目标、重复身份、角色互换、跨 run/source/计划/authority、未来 attempt、篡改文件和部分 bundle 直接 pack/run 必须失败；同 run 较早成功 attempt 可复用。工作流枚举两个组件与两合并入口的成功/失败/取消/跳过组合，合并失败不能继续分包。
- 构建诊断回归执行 `python3 scripts/tests/package-ecs-resource-monitor.test.py` 和 Formal 真实微型 Cargo fixture：按 variant 检查 `--timings`、开始/结束摘要及每 20 秒的观察心跳，保留 CPU/RSS、内存和 swap 的实际测量边界。失败退出仍阻断后续构建和产物消费，观察器失败不能改变 Cargo 结果；已存在的旧 timing 不进入本轮诊断，两个组件均在失败后上传已产生的安全报告。hosted 读取 `formal-debug-build-diagnostics-*` / `formal-endpoint-build-diagnostics-*`，缺失数据记为未知，不将心跳当作编译进度或性能验收。
- 执行池回归使用真实子进程屏障核验 CPU 槽、worker 上限、独占项与旧产物串行；候选配置不得增加 BASE 并发许可。并发 case 的非零退出、错误计数、超时、取消与遗留子进程均保留失败，排队项取消后不启动；已完成成功结果保持原身份。hosted 分别比较构建两路、最长完整 case 与分片总体耗时，不能把并发宽度当成已实现收益。
- 优化回归核对全部完整用例在逻辑 suite 与物理 shard 中恰好一次，保留长历史 70 次及健康集合 40 次连续操作。比较 producer、分包原始/压缩 bytes、下载、实际测试、重开/冷查/stop 各阶段；记录缓存来源、是否命中及 8 GiB 保存预算结果。fixture 和本地计数器只能证明对应机制，整体耗时改善须用实际 runner 结果另证。
- workspace 缓存回归使用真实小型 Cargo workspace：分开保存依赖与本地编译单位，在相同绝对路径重建 checkout 后恢复，核对 Cargo JSON 的 fresh 和实际程序输出。修改源码、build.rs 观察的未跟踪输入、权限或刻意保留旧 mtime 的输入须正常重编；新增/删除输入、损坏、symlink、路径穿越和不完整缓存须安全回到冷路径。核对 build-script 编译与执行两类目录均完整，原始 fingerprint 不被修改。真实 producer 另记录完整 target 与所选 workspace 的逻辑/硬链接去重 bytes、目录归因、8 GiB 保存结果及两类缓存的恢复耗时；本地 fixture 不代签 main writer 已保存或后续 hosted reader 已复用。
- `output/formal-process/results.jsonl` 记录每个命令的开始时间、耗时、退出码、超时、测试数和清理状态。只上传此安全摘要；详细输出查看 job 日志，失败世界目录不自动上传。缺摘要、缺产物和构建失败须从 Actions 失败步骤诊断，不能计为通过。

<a id="ci-manual-section-11"></a>
### Bazel 原生构建切换验收

适用于已接入[原生构建图](ci-tiered-execution.design.md#bazel-native-graph)的入口。未接入时记录缺口，不能用设计或未运行的目标代签。

1. 固定源码、平台、镜像和组件计划。在无历史 target、独立输出目录且关闭远端的 Linux Runner 上执行原生入口。用 Bazel cquery 和 aquery 检查实际配置、输入与输出，核对构建事件中没有隐藏的整包 Cargo 编译。分别构建单项和组合，核对能力一致、无原生组件时跳过。
2. 覆盖标准与托管、速度与体积配置。篡改组件摘要、权限、来源或运行模式应拒绝组装。对最终包执行冷入场，托管程序离线启动应拒绝且无落盘副作用。按原字节验证旧恢复凭证，替换成新编码或不同构建器的证据须拒绝恢复。核对 4 核、16 GB 运行资源峰值、重包并发和进程退出。
3. 用隔离命名空间核验可信写、干净 Runner 复用、只读拒写和无凭据重建。构造索引存在但内容缺失、摘要不符及超时，核对重建结果和失败原因。注入真实编译或测试失败，确认门禁失败。检查日志和工件无密钥。
4. 对 ordinary 核对选测清单、实际执行数、跨任务文件清单及 run 身份。删除一项必做任务或调换来源均须失败。记录未迁移的归档消费者，核实回退后原发布合同仍成立。
5. 归档运行链接、输入版本、目标清单、验证结论、缓存操作和费用依据。交付回归先停止发布，缓存故障单独停读写。按实际故障范围重新验证。

### Workspace 缓存容量和滚动验收

- 本地合同：`python3 scripts/tests/ci-formal-process.test.py`、`python3 scripts/tests/ci-cache-policy.test.py`、`python3 scripts/tests/ci-workspace-cache.test.py`、`python3 scripts/tests/ci-ecs-cache.test.py`、`python3 scripts/tests/ci-cache-maintenance.test.py`、`python3 scripts/tests/ci-workflow.test.py`。实际 Cargo fixture 需要 Rust；缺少工具链时明确记录跳过，不能用 synthetic JSON 计数代签真实 fresh。
- 普通构建 library-only fixture 须证明库和完整构建脚本可复用、普通 binary/test harness 不入缓存且正常重建；四个 feature variants 与测试产物不变。新增/删除输入、损坏或路径不安全继续 miss；源码内容变化仍由 Cargo 重编。检查本地与第三方 fresh/rebuilt 分组，含恢复、验证和打包成本。
- 各 workspace writer 均核对完整库存、实际额度/配置预算来源、压缩归档及外包装上传上界。单份上传、两代常驻和第三代临时容量分别校验；普通原始 staging 须覆盖 4,428,645,549 字节实测选集。两代加足够容量允许临时第三代；保存准入本身始终零删除，通常维护在库存不全、未确认 current 或族归属不符时零删除。启动维护仅回收明确退役格式的冗余代，每个兼容前缀/cache version 组保留完整恢复锚点，并覆盖锚点歧义、两次清点间变化和活跃保护。回收保护 current、前代、活跃读写和零字节条目；两次清点只缩小计划。Rust 维护直接等待普通与两路 Formal 的可信 writer，不再等待完整测试；ECS 维护等待 native，精确命中也可执行；维护结果不能改变 required/full 结论。
- Formal debug/endpoint 分别核验 6/2 GiB staging 与 768/256 MiB 单份上传上界、独立 writer 身份和兼容 key。新两族合计两代目标 2 GiB、临时第三代 3 GiB；旧 Formal v3 仍独立受控，迁移期间必须计入完整仓库占用，不以一半成功跨族删除另一半或历史恢复锚点。
- 两路依赖缓存另核对 debug opt0 与 endpoint release 的精确 namespace/profile。真实组件的 main schedule/manual-full 成功 job 才能保存，候选、错 job/key/平台、非 full dispatch、旧源码和归档容量不足均拒绝。首次 seed 后分别观察对应 hosted reader 的第三方 fresh/rebuilt；旧 shared-native 命中不能代签新 profile 的预热。维护回归保留三者各自完整恢复锚点，上传准入与维护均不改变测试结论。
- compact archive 回归覆盖 zstd 与旧 gzip 往返、真实同 inode 去重、完整逻辑字节预算、损坏/截断/附加帧、非法别名和路径拒绝。使用实测 9,381,351,049 字节库存与有来源的大小样本回放 bootstrap、首次准入、后续恢复和第三代轮换；全族达到上限但仓库空间不足时必须拒绝，不能把单份上限当预留额度。
- hosted 分别核对首次 main 保存、后续兼容 reader 的实际 fresh 和第三代回收后的库存；新格式首次冷构建、超限跳过与保护集超额均如实报告，不承诺尚未测量的耗时收益。

<a id="ci-dependency-installation-validation"></a>
### CI 依赖安装与 Release 工具缓存核验

要求与设计见 [CI 分级执行 PRD](../../../doc/testing/ci/ci-tiered-execution.prd.md#ci-install-trunk)和[依赖准备设计](../../../doc/testing/ci/ci-tiered-execution.design.md#ci-install-trunk-design)。本节给出验证方法；具体执行版本、结果和未覆盖范围记录在对应 PR 与 Actions 运行中。

- 本地接线回归：`bash scripts/tests/release-packages-trunk-cache-contract.test.sh`。检查 Release 使用计划源中的共享安装器、与 Rust CI/main writer 一致的归档身份、只恢复 action 和冷热均执行验证，必要失败不能变成成功。历史 tag 缺安装器时应在恢复前明确失败。
- 安装器行为：`bash scripts/tests/install-ci-trunk.test.sh` 覆盖冷下载、合法缓存、损坏缓存/下载、错误版本、错误 pin 及受支持宿主的真实 binary。此测试首次需要下载固定官方归档并核验摘要；缺网络时如实记录未执行，不能以离线接线测试代替。损坏归档不得先解压或执行。
- hosted 功能：读取后续自然发生且已授权的 Release `build-web-dist`，确认工具验证后原有 Web 构建、source/BUILDINFO 与发布检查正常。不要为本节人为触发发布；未发生的发布保持待观察。
- 真实跨 tag 缓存：关联 main `full-regression` 的实际归档保存记录和两个不同 tag 的 reader，记录 run/job URL、event/ref、请求/匹配 key、工具/安装器身份、路径及 cache version 兼容条件、恢复和摘要验证结果。同 tag rerun、仅配置相同或只有 cache-hit 输出均不足以确认 main seed 复用。
- 冷暖量测：区分实际下载、跨 run 恢复、本地已有和恢复异常后下载；分别记录恢复、下载、验证安装、总准备及 writer 保存成本。日志只有 step 级时间时保持该粒度。附 runner image/OS/arch、source、Trunk 版本/摘要、helper 指纹、样本窗口与数量；失败和取消单列，排队和整个 Release 耗时另报。样本不足时报告原始观察，不预写提速百分比。
- apt 本地合同：`python3 scripts/tests/ci-apt-install.test.py`、`python3 scripts/tests/ci-workflow.test.py`、`cargo test --manifest-path tools/oasis7-ci/Cargo.toml --locked`。假命令与临时进程 fixture 验证正常、瞬态/永久/未知错误、重试耗尽、总预算、挂起或忽略终止信号、父进程先退出、取消与受控进程清理；不得在真实 apt/dpkg 上故障注入。接线测试核对全部原包列表、lsof 已有时短路、600 秒 helper 参数、11 分钟步骤兜底，以及失败后不运行依赖测试。
- apt hosted 验收：在新提交实际运行中分别检查 update/install 阶段耗时、尝试次数、退出/清理结果与原测试结果；记录 source SHA 和 run/job 链接。600 秒仅为 Rust/native cache 本次参数，可据后续样本调整，不代表全局 SLO 或已经 hosted 验收。强制终止后的包状态不明确时应失败并使用新 runner；helper 失败保持沿原 job/required 汇总传播。

Trunk 的本地合同测试只证明其实际范围；main 合入、hosted 构建、跨 tag 恢复与性能收益分别核实，不为 Trunk 新增通用 required check、预热工作流或验收回执。

<a id="engineering-telemetry-validation"></a>
### 工程遥测报告核验

Trace refs: O7-REQ-7a766dd0-5264-4caf-9dfb-60643ca5faf6；要求与模型见 [工程遥测](../../../doc/testing/ci/ci-tiered-execution.prd.md#engineering-telemetry)及[共享事件设计](../../../doc/testing/ci/ci-tiered-execution.design.md#engineering-telemetry-design)。当前提供离线 v1 投影、v2 来源/身份合同与 DAG 报告，以及有界 Actions/既有指标适配；以下分别验证离线合同和真实接入，不以合成样例代签真实运行。

从仓库根目录运行：

```sh
python3 scripts/engineering_telemetry.py collect scripts/tests/fixtures/engineering-telemetry/input.json /tmp/telemetry-snapshot.json
python3 scripts/engineering_telemetry.py report /tmp/telemetry-snapshot.json /tmp/telemetry-report.json /tmp/telemetry-report.md
python3 -m unittest discover -s scripts/tests -p 'test_engineering_telemetry*.py'
```

v2 完整合成输入的 collect 应返回 0；缺失/冲突或 v1 输入保留 partial 并返回 1。report 成功渲染返回 0 不等于测试执行成功；核对原 execution_result、退出码与 cleanup_result 未变。输入与输出格式见 [fixture 说明](../../../scripts/tests/fixtures/engineering-telemetry/README.md)。

1. 固定 source/tested/policy、schema、输入文件摘要及运行命令，先用合成快照执行离线报告。对设计中的并行例断言反馈墙钟 21 秒、资源合计 25 秒、纯执行最长链 19 秒、长分片未归因等待 2 秒、含等待观测链 21 秒与首次启动延迟 0 秒；核对 `analysis.formula_version`、各指标的 status/value/unit/formula/input_ids 及 job_timings；改变依赖或错误地把并行时间相加时，同一断言应失败。
2. 分别删去一页、一条必要终态或依赖，注入时间逆序、未知 schema 和同身份冲突；断言 coverage、missing_reasons 及受影响指标 unavailable，不能输出完整成功。相同记录重复合并 alias 与来源列表。加入 step/phase/test 不重复增加 job 资源；条件为 false 且 skipped 可零执行，但不能成为 pass。核对 known 指针的类型和值、unknown/not_applicable 的 null 与 reason、输出无 raw payload，未知来源不能凭名称补齐。
3. 保留失败、取消与重跑的每次 attempt，核对首败不会被后续成功覆盖；错 source/tested/policy 的记录不得混合。本地输入缺测量时刻的 dirty/untracked 身份时报告不完整，事后读取当前工作区不能补成测量证据。
4. 离线核验字节上限、允许字段、截断输入与采集器失败。继续核验请求/时长/响应与解码字节额度、重复/截断分页、坏压缩流、越界/重复/链接归档、非有限 JSON、未知大字段和信号取消。截止停止新读取与记录归一化；有界保存收尾和实际 elapsed_seconds 单列，不把尾部当作预算内。只处理自有临时资源；collector 的失败单独呈现，原测试成功/失败与清理结论保持。
5. 真实接入：在一条真实 periodic-full 或 candidate-full 的 Formal 链核对 API、完整分页、实际互斥 build 分支、所有矩阵分片及 gate 其他必要上游；与原 manifest/JSONL/日志逐字段比较。旧 BASE 的 PR Formal 链仍可作为对应历史版本证据。仅得到子图时明确标 partial，不外推完整 gate 关键路径。
6. 真实接入：读取一次既有本地 compile metrics 输出，核对原 package/features、命令、commit 与环境；适配器不另启 Cargo。采集时长、文件字节和输出保留期也要记录。实际输入、报告、退出码和独立核对结论归实施 PR，不把合成例、本地结果或单次运行当作 hosted P95、缓存净收益或合入卡点证明。

有界采集命令（输出目录须已存在，partial 返回 1 是预期结果，不代表原测试失败）：

```sh
python3 scripts/engineering_telemetry.py collect-github nil-studio/oasis7 RUN_ID ATTEMPT /tmp/snapshot.json /tmp/collection.json --build-artifact ARTIFACT_ID
python3 scripts/engineering_telemetry.py collect-metrics /path/to/existing/current.metrics.json /tmp/local-snapshot.json /tmp/local-collection.json
python3 scripts/engineering_telemetry.py report /tmp/snapshot.json /tmp/report.json /tmp/report.md
```

只使用已有权限；API 请求不自动登录。可用 `--max-requests`、`--max-seconds`、`--max-bytes` 调低额度，以已知成功/失败结果检查耗尽后的局部证据。`--recorded-responses DIRECTORY` 用固定 API 原件及 ZIP 回放同一路径，文件名和摘要合同见[设计](../../../doc/testing/ci/ci-tiered-execution.design.md#engineering-telemetry-design)。receipt.transport 区分 live/recorded/local；检查 raw_sha256、投影 content_sha256、snapshot_sha256，记录回放和真实网络成本的区别。collector 不解包执行脚本，不读取当前 Git/dirty 环境补签历史测量。

本轮真实来源样本为 [PR #5582 的 run 42371045878 attempt 1](https://github.com/nil-studio/oasis7/actions/runs/42371045878)：51/51 jobs、20/20 artifacts，实际 Formal 五分片成功，source `4dab41ef854cd521387b9980d0789ebef56d0367`、tested `2d56f4e270e0753e566ee4bb0b8d187e5cf59c91`、policy `8bb642d22d641fc9beccee78f0a032b2e3c9eeb7`。selection 与 endpoint manifest.execution_plan 一致；artifact 13574395298 的 SHA-256 为 `19daaf7cd8148c754e85a9d6461eccea319ce91726ef1da10140fbcbe4061469`，经 ZIP→gzip/tar 只读 manifest。回放按 5 次逻辑读取、7,212,629 响应字节、28,892,776 解码字节核对，不能作为 live 请求成本。job 的 tested/policy/config、数字 needs/条件、producer/consumer job 尚无正式绑定，因此真实整图指标 unavailable。原件按原服务保留期可能过期，摘要不能代替原件。已有真实本地 warm 原件尚未取得，本地真实验收未完成，不新跑 Cargo 补证；#5391 保持开放。

前向 live 入口为 `python3 scripts/engineering_telemetry.py bindings collect-live nil-studio/oasis7 RUN_ID ATTEMPT REPORT.json`，复用有界只读 GET、取消与请求/字节/时间上限，仅读取含专用观察步骤的 job 日志与实际 workflow SHA 的固定文件，不登录或触发构建。

前向 job 观察的固定导出包含 `run.json`、完整的 `jobs-N.json`、`job-ID.log` 及从实际 `workflow_sha` 取得的 `workflow-SHA.yml`。运行 `python3 scripts/engineering_telemetry.py bindings EXPORT_DIRECTORY REPORT.json --workflow-sha SHA`；输出必须在输入目录外。新 bindings/v1 报告绑定数字 job 与运行时 job key/matrix，保留观察时 checkout 与 run 目标不同的事实；Formal gate 没有 checkout，不补造 SHA。它仅证明实际取得的内容绑定，当前未核实矩阵总数、artifact ID/传输与消费者验证时返回 partial，不输出完整 DAG 或替代 v2 报告。用 `--scope required-gate` 时其他必要上游没有观察，同样必须列缺口。

回归应覆盖错 attempt、重复实例/标记、专用步骤以外的标记、来源 workflow 不符、文件符号链接、无 checkout 控制节点、两端 manifest 摘要相同但 producer attempt 不同；保留原 job 结论。观察步骤仅在非取消终态尝试，`continue-on-error` 仅适用该精确诊断步骤，不能吞掉构建、测试、上传 required 工件或 gate 的失败。新运行验收与缺口写入对应 PR，不把旧历史 run 补签为完整。

<a id="ci-manual-section-12"></a>
### 当前 CI 未直接覆盖（需手册补齐）
- Web UI agent-browser 闭环（现为手动/agent 流程，不在 CI 默认路径中）。
- `m4/m5` builtin wasm hash 校验（`scripts/ci-tests.sh` 已移除 `sync-m4/m5 --check`）。
- runtime builtin wasm bootstrap / default-module / body-action 闭环（已从 required 下放到 `test_tier_full`）。
- Viewer headed / GPU 真环境性能在被选择时必须采集，但在稳定可复现的环境特定采样阈值、原始复现与有时限 waiver 生命周期建立前仍是 report/watch，不是 blocking required gate。

结论：
- `commit` 是显式本地诊断，覆盖当前治理/support/viewer 清单，不由普通提交触发；它不包含 Rust fmt，也不承担 `oasis7 --tests` required shard；
- ordinary PR 的 `required-gate` 是 impact-scoped premerge 最小 blocking set：先拦截改动影响面的缺陷，再在不降低充分度的前提下优化速度；基础 required 含 `oasis7 + consensus + distfs + viewer`，GitHub 可按 planner 追加 `node + net/libp2p` support shard；
- `full` 不是 ordinary PR 默认，只用于 release、高风险、历史缺陷升级、信号触发或 schedule 回归；planner 的 `scope=full` 仅表示 required tier 内 fail-closed 覆盖扩张，不等于选择 full tier；
- `required-gate` 已补充 changed-path scope planner；
- 测试选择及结果规则见 [开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)。
- `wasm-determinism-gate` 负责 `m1/m4/m5` hash / receipt evidence 独立 gate；
- 若目标是“整应用充分测试”，仍需在此基础上叠加 UI 闭环层（S6）与压力层（S8）。
