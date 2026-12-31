# engineering/governance 运行治理

本页是工程运行治理的 canonical 入口：定义仓库健康巡检方法，并将需要独立专业语义的环境治理分流到专题文档。

## 从这里开始

- 想确认项目 `local` / `test` / `production` 环境边界、云上服务清单、`public_testnet` 与 `mainnet` 的声明限制：`environment-lanes-and-inventory-2026-05-29.md`
- 想执行仓库健康巡检、判定 findings 归属或进行季度复核：继续阅读本页。
- 想判断文档治理是入口阅读面问题还是库存维护成本问题：先按 `scripts/doc-inventory-report.sh` 复算总量、模块/热点路径密度与近限文件；入口失去首读分流时回到 `../doc-governance/README.md`，其余结果按路径治理、历史压缩、近限拆分或季度复核建立 bounded follow-up。

- 查找旧日记的月份及热点摘要：[历史证据](../evidence/retired-devlog-summary.md)；不再维护顶层日记目录或 backlog 指标。

## 边界

- 文档树结构、README 职责与 redirect 规则由 `../doc-governance/README.md` 分流；本页不复述这些共享规则。
- 新增本目录的运行治理文档时，同批更新本页；只在需要文件级专题文档索引时更新 `../prd.index.md`。

## 仓库健康巡检

### 触发与边界

仓库不维护面向本巡检的 GitHub Actions cron 定时任务；工程治理 owner 可人工按需触发巡检，周度例行工程资产熵审（`weekly-engineering-asset-review`）统一由 `.agents/dot/SCHEDULE.md` 管理（任务说明见 `.agents/dot/tasks/engineering-asset-review.md`）。巡检是受控分类的 health review，不新增 required gate，也不替代 [canonical workflow](../workflow/source-of-truth.md)。

巡检按需在独立分支或只读环境进行，记录问题、验证、建议、实际版本、命令结果和后续处置；通用规则见 [开发流程规范](../workflow/source-of-truth.md)。

### 基线检查

```bash
./scripts/doc-inventory-report.sh
./scripts/doc-governance-check.sh
./scripts/lint-skills.sh
./scripts/worktree-gc-report.sh --footprint

./scripts/ci-rust-governance-report.sh --out-dir "output/rust-governance/repository-health-$(date +%Y%m%d)"
```

代码健康抽样仅在 finding 需要时运行最窄层级，并记录选择理由：

```bash
./scripts/ci-tests.sh required
```

按需只读资产反熵诊断（不作为 PR 阻断硬门禁，输出候选后须按反证核验再归并有界 Issue）：

```bash
python3 ./scripts/check-governance-hygiene-impact.py --base origin/main --head HEAD
python3 ./scripts/check-governance-hygiene-reachability.py --with-cargo-machete --with-viewer-knip
python3 ./scripts/check-governance-hygiene-test-audit.py
python3 ./scripts/check-governance-hygiene-test-audit.py --with-cargo-mutants

# 可选外部审计工具宿主预装核对（缺失时报告头显式计入 executed / skipped）
cargo machete --version
npx --no-install --prefix crates/oasis7_viewer knip --version
cargo mutants --version

# Phase 1 前端 950 行软棘轮与保留机体动作归属防回归检查（机体动作归属单测见 tools/action_seed_codegen/src/body_action_ownership_tests.rs）
node ./crates/oasis7_viewer/scripts/frontend-structure-audit.mjs
```

### 分类规则

| 信号 | 处置 |
| --- | --- |
| `doc-governance-check` / `lint-skills` 失败 | 作为 P0/P1 engineering-governance follow-up candidate，定位到具体文档或 workflow surface。 |
| `doc-inventory-report` 返回 `action_required` | 按 module/hotspot 分类；在聚焦 path-governance follow-up 与季度趋势证据之间做明确选择。 |
| `worktree-gc-report` 的注册、文件或体积异常 | 仅作 Git/文件事实线索，不判定删除资格。清理使用 `resource-cleanup-executor.py`，明确目标、branch 和 expected HEAD，并重新检查合入、资料及占用。 |
| 本地 Cargo target 占用 | 按 [testing-manual.md](../../../testing-manual.md) 盘点所属工作区，停止构建和运行后核对路径并用 Cargo clean 回收；显式外部目录及旧链接产物需单独核对归属、引用和占用。未知资料保留。 |
| Rust governance report finding | 阅读 duplicate counts 和 top-crate list；将 advisory upgrade、routine refresh、dependency prune 和 unsafe-boundary review 分类，不在巡检 task 内直接升级依赖。 |
| 反熵只读诊断（`impact` / `reachability` / `test-audit`）候选 | 先核对条件编译、独立 WASM SDK、线协议兼容往返测试及安全/恢复回归保护边界，仅将反证无法推翻的确凿残留按模块 `MAX_CRATES <= 3` 建立或归并有界清理单（退役清理单爆炸半径收窄的安全特例，严于[切片规范](../workflow/pr-slicing-and-circuit-breaker.md) `#8304` 常规开发切片的 6 个 workspace 成员上限）。 |
| `ci-tests.sh required` 失败 | 区分 formatting、RustSec、file-size/code-health、scoped test 和 workflow-surface 失败。只有当前 task 引入或它已是 active merge/release blocker 时，才将巡检标为 blocked。 |

### 代码与依赖抽样

- 全库覆盖来自自动化报告：format/lint/test、warning 签名、近限或超限 Rust 文件、`unsafe` / `unwrap()` 搜索、dependency 报告和 changed-path planner。
- 人工只深读风险样本：changed diff、report hit、unsafe 边界及 `// SAFETY:` 注释、public API、依赖升级影响面和缺失/过期测试。不得从报告单独推导全库 style conformance。
- 当 finding 无法分类、安全或 dependency closure 影响不确定、workflow drift 呈系统性，或同一模式跨多模块重复时，再升级为 path-level deep reading。
- Rust 抽样把 `third_party/rust-skills/AGENTS.md` 作为只读输入。若缺失，先运行 `git submodule update --init -- third_party/rust-skills`；仍不可用时记录缺口，不得静默跳过。
- 依赖升级、prune 或 style drift 每个聚焦面单独形成 follow-up，包含 owner role、受影响 crate/package、兼容性检查、rollback 和需要参与的专业角色。

<a id="entropy-and-retirement-boundary"></a>
### 确定性快检与工程资产熵审边界

为保持治理规则稳定、零误伤且低维护成本，日常增量门禁与按需工程资产熵审采用严格分层：

- **CI 确定性单树 diff 快检（零误报、纯标准库）**：仅拦截 `base..head` 新增或受影响范围内 100% 无歧义的确定性错误——① 活跃文档反引号中显式仓库路径与 Workspace 包名不存在（跳过占位符与 `devlog/archive/evidence` 归档范围）；② 非测试源码中 `#[allow(dead_code)]` 缺少关联开放 `#<issue>`（如 `// dark: #7863`）或永久结构性保留说明 `// keep(dead_code): <reason>`，或存在未挂载的孤儿 `src/**/*.rs`；③ 新增或修改 `.pm/` 临时回执、`.codex/` 会话缓存、`session.meta` 或未受控 `*.log` 等运行态脏文件。不静态猜测脚本 CLI `--flag` 或 TOML 配置键，不设文档/PR 行数或日期文件名门禁，也不构建双树哈希指纹基线库。
- **只读候选诊断与强制反证**：语义影响传播、生产根与测试根可达性分离、关联 `#<issue>` 已关闭的 `allow(dead_code)` 残留、零引用脚本、空壳测试线索及核心纯逻辑变异/消融抽样，统一作为按需只读输入，不直接判红 PR；`cargo-machete`、`crates/oasis7_viewer` `npx knip`、`cargo-mutants` 等外部工具仅作可选本地增强（未安装时显式记录 `skipped`，不绑死 CI 镜像）。任何死代码、陈旧文档或弱测试候选在建单或删除前，必须先反证合法保留用途（WASM/FFI、过程宏与 `build.rs`、平台/Feature 条件入口、外部 SDK 及跨版本线协议/归档兼容合同、低频但关键的安全/共识/恢复回归，以及区分“文档过期”与“[代码偏离正确设计](../workflow/source-of-truth.md#root-cause-design-check)”），经编译/测试验证确属冗余后再归并入有界 Issue，按[切片边界](../workflow/pr-slicing-and-circuit-breaker.md#transitional-code-and-cutover-retirement) `L3 -> L2 -> L1 -> L0` 分批退役。

### 路由与季度复核

- 文档/代码对齐、语义、workflow drift 和证据债务：`repository_health_engineer`。
- 验证充分性或 release-blocking 判断：`qa_engineer`。
- runtime、Viewer/Web、WASM、agent、blockchain ops、gameplay 或视觉/交互：对应专业角色。
- 对外公告、incident 或玩家承诺：`liveops_community`。

季度复核比较近期巡检中的 doc hotspot、worktree 注册与体积异常、Rust/dependency/unsafe backlog 和重复 governance 失败。趋势基线见 `../evidence/engineering-governance-trend-baseline-2026-03-11.md`。只有策略、阈值或 active owner 改变时，才更新对应 engineering governance 专题文档。

复核记录至少包含 review ID/quarter/date、参与角色、trigger、inputs、`pass|watchlist|fix_required` 结论，以及每个 finding 的 category、scope/evidence、disposition、owner 和 priority。不得沿用 2026-03 baseline 的 audit-round counter；当前巡检结果定义新观察窗口。
