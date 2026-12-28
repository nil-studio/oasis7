# Rust 1200 行与结构切片治理

- 状态：`active`
- 主责：`repository_health_engineer`；拆分后的模块边界与业务行为归各 crate owner
- 配对系统设计：[Rust 1200 行与结构切片治理系统设计](rust-1200-line-root-cause-governance-2026-03-29.design.md)
- 相邻契约：[Rust 工程契约需求](rust-engineering-contracts.prd.md)、[开发流程规范](../workflow/source-of-truth.md)
- 审读基线：`nil-studio/oasis7@1b370a8c0f618f9cc29ccac11c4b8c635548b0fa`

## 权威边界

本文定义长期规则与完成态；`scripts/check-rust-file-size.sh` 是当前扫描结果的单一运行时真值，扫描器技术设计与验证映射见配对的[系统设计](rust-1200-line-root-cause-governance-2026-03-29.design.md)。历史峰值、迁移批次、逐文件行数和一次性验证记录不属于当前规则，改从 GitHub task、Git history 或 git history 追溯。

产品适用性：N/A；reason=本专题约束首方 Rust 源文件物理体量与模块化拆分形式，不直接定义玩家功能或对外服务协议；scope=`crates/**/*.rs`、`tools/**/*.rs` 与 `scripts/check-rust-file-size.sh` 门禁。

<a id="req-rust-008"></a>
## REQ-RUST-008：首方 Rust 单文件 1200 行上限与零机械序号切片契约

Trace ID: O7-REQ-3069d725-18c3-49e7-8241-5a107cc09cd6

- 扫描 tracked 的首方 Rust 源文件，覆盖 `crates/**/*.rs` 与 `tools/**/*.rs`，排除 `third_party/`、vendored、生成和构建产物目录。
- 任一生产或测试 Rust 文件超过 1200 行即失败，不维护 frozen baseline、allowlist 或“未触碰可保留”例外。
- `split_part*`、`impl_part*`、`part1`、`part2` 和首方源码 `include!(...)` 不能作为结构治理完成态；剥离注释与字符串字面量后，除构建期 `concat!(env!("OUT_DIR"), ...)` 生成产物（禁止 `..` 越界）及 `crates/oasis7_builtin_wasm_modules/*/src/lib.rs` 复用 `../../_templates/m4_{factory,product,recipe}_module_template.rs` guest 模板外，结构切片扫描或 `include_target` 非零即失败。
- `doc/.governance/rust-oversized-file-baseline.tsv` 与 `doc/.governance/rust-structural-slicing-baseline.tsv` 已退役，不得恢复为放行机制。
- `scripts/ci-tests.sh required`（在 `rust_baseline` 组中）必须执行 `scripts/check-rust-file-size.sh`；本地可直接运行 `./scripts/check-rust-file-size.sh` 取得快速、可复现的门禁结果（`check-local.py --profile quick` 仅跑通用文档/脚本 `baseline`）。该扫描必须可在 Linux 与 macOS 执行，required tier 中的增量耗时目标不超过 15 秒。

- 系统设计状态：已覆盖
- 系统设计依据：[扫描范围与反序号切片判定](rust-1200-line-root-cause-governance-2026-03-29.design.md#file-size-and-structural-slice-scanner)
- 实现状态：已验证
- 实现与验证依据：[`scripts/check-rust-file-size.sh`](../../../scripts/check-rust-file-size.sh)、[`scripts/tests/check-rust-file-size.test.sh`](../../../scripts/tests/check-rust-file-size.test.sh)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11293`、`#11307` 等新增 SC-32 模板与拆包清单仍受首方文件上限约束。`#11346` 登记原生任务 SDK 隔离的待处理项。原验收基线 `2026-12-24` / `a7a7dc4ed4`（`#10598` 切片 `#10600`、`#10627`、`#10647`、`#10680`、`#10688`、`#10709` 已将全仓首方 Workspace 非豁免 `include!` 清退归零，PR `#10730` 已升级词法级首方 `include!` 零容忍阻断门禁，并对齐 `#10897`/`#10923`/`#10929`/`#10934`/`#10949` `ci-tests.sh` 拆包退役列表同步与近上限模块解耦复核）；环境：Hosted Linux CI（`rust_baseline` 门禁）与本地 `check-rust-file-size.test.sh` 契约单测套件；验收范围：`crates/**/*.rs` 与 `tools/**/*.rs` 生产/测试单文件 1200 行硬上限、机械序号切片文件名禁令及首方非豁免 `include!` 词法级阻断四零门禁校验（见 `AC-RUST-008`）
- 剩余范围：无（随日常功能演进对接近 1200 行上限的热点文件按常规开发流程做前瞻性语义拆分）

<a id="ac-rust-008"></a>
### AC-RUST-008：可接受的拆分完成态与四零门禁验收

Trace refs: O7-REQ-3069d725-18c3-49e7-8241-5a107cc09cd6；对应 [REQ-RUST-008](#req-rust-008)。

1. 按业务或技术职责抽出有语义的模块，父模块只保留编排、稳定导出或共同不变量。
2. 拆分后的每个文件均不超过 1200 行，且没有复制类型、helper 或测试来把债务转移到平行文件。
3. 测试文件按行为域拆分；生产代码按职责边界拆分。文件名表达职责，不表达临时序号。
4. 变更绑定受影响 crate 的定向 check/test；涉及 runtime、network、viewer 或 launcher 的稳定入口时，按该模块现行验证规范补充集成或 UI/Web 验证。

## 变更流程

1. 运行 `./scripts/check-rust-file-size.sh`，记录失败路径和计数。
2. 在当前工作说明或按需 Issue 中声明目标职责、写范围和回归命令；不要在本文维护并行任务 ledger。
3. 完成语义拆分并执行定向回归。
4. 再次运行 `./scripts/check-rust-file-size.sh`；只有 oversized code、test、structural slice 与 include target 四项均为零才满足本治理门禁。

紧急修复也不得静默绕过门禁。若修复暴露更大的领域边界问题，由当前负责人按实际问题组织对应 runtime、viewer、WASM、agent、blockchain ops 或其他专业能力的复核；复杂协调按需由 TPM 协助。领域复核负责拆分后的语义边界，QA 关注验证充分性与适用放行风险；这些是专业职责，不要求额外人员、固定角色组合或独立审批流程。必要验证、按风险独立评审和合入条件遵循[开发流程规范](../workflow/source-of-truth.md#3-验证与评审)。repository health 只判断仓库结构与治理契约，不替代领域正确性和必要验证。

## 维护规则

- 阈值、扫描范围或 required-gate 接线变化时，同一任务同步修改脚本、本文、配对系统设计和对应测试。
- 当前扫描数字只出现在命令证据中，不硬编码进本文。
- 已完成任务的逐文件结果留在任务证据与 git history；只有仍然有效的规则、风险和操作入口留在 live 文档树。
