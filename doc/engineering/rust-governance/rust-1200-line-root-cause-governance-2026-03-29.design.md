# Rust 1200 行与结构切片治理系统设计

- 状态：`active`
- 主责：`repository_health_engineer`；拆分后的模块职责与行为正确性归各 crate / 领域 owner
- 专业需求：[Rust 1200 行与结构切片治理需求](rust-1200-line-root-cause-governance-2026-03-29.prd.md)
- 相邻契约：[Rust 工程契约系统设计](rust-engineering-contracts.design.md)、[开发流程规范](../workflow/source-of-truth.md)
- 审读基线：`nil-studio/oasis7@e13e60f05c9b9381abd7275442def4a7e9956d6e`

## 1. 问题、目标与非目标

### 1.1 问题与设计目标

当生产或测试 Rust 单文件持续膨胀超过 1200 行，或通过 `*_part1.rs`、`split_part*`、`impl_part*` 与跨文件 `include!` 做机械切片时，模块职责边界会被大闭包和跨文件私有可见性掩盖，放大编译扇出与并发合并冲突，并削弱 CI 按模块树精确选测的准确性。

本设计将单文件体量上限与反机械切片规则固化为可重现、零历史白名单的静态扫描器（`scripts/check-rust-file-size.sh`），并在本地诊断与 CI `rust_baseline` 门禁中使用完全一致的判定口径。

### 1.2 非目标

- 不以文件行数替代模块内聚性审阅，也不要求将天然内聚的数百行中型文件拆成碎片。
- 不维护冻结违规台账（`rust-oversized-file-baseline.tsv` 与 `rust-structural-slicing-baseline.tsv` 已永久退役）。
- 不扫描第三方依赖、`third_party/`、`vendor/`、构建输出 `target/` 或受管生成代码目录。

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-3069d725-18c3-49e7-8241-5a107cc09cd6`；[REQ-RUST-008](rust-1200-line-root-cause-governance-2026-03-29.prd.md#req-rust-008) | [扫描范围与反序号切片判定](#file-size-and-structural-slice-scanner) | 对 `crates/**/*.rs` 与 `tools/**/*.rs` 已跟踪首方源码执行 1200 行硬上限、`part[0-9]+`/`split_part[0-9]+`/`impl_part[0-9]+` 序号切片命名禁令，以及剥离注释与字符串字面量后的全量首方非豁免 `include!(...)` 词法级扫描（仅豁免 `OUT_DIR` 构建产物与 `oasis7_builtin_wasm_modules` guest 模板），并在 `rust_baseline` 阻断违规 | 门禁脚本与扫描契约单测正反例夹具：[`scripts/check-rust-file-size.sh`](../../../scripts/check-rust-file-size.sh)、[`scripts/tests/check-rust-file-size.test.sh`](../../../scripts/tests/check-rust-file-size.test.sh) | 产品适用性：N/A；reason=纯工程源码结构与文件体量静态门禁，不改变游戏玩法、协议线格式或玩家可见行为；scope=`scripts/check-rust-file-size.sh` 及首方 Rust 源文件树。领域拆分后的运行时正确性仍由对应 crate 测试证明 |

## 3. 当前状态、目标状态与差距

| 维度 | 当前状态（基线 `e13e60f0`） | 目标状态 | 差距与持续维护点 |
| --- | --- | --- | --- |
| 单文件 1200 行扫描 | `scripts/check-rust-file-size.sh` 已在 `rust_baseline` 全量执行，生产与测试超限文件均为 `0`；`#11494` 已新增 `--base`/`--head` 触发的 950 行增量软棘轮（`RUST_FILE_SOFT_LINE_LIMIT=950`）与单行多分号挤压拦截（`RUST_DENSE_SEMICOLON_LIMIT=5`） | 持续保持 `0` 超限、零历史豁免表 | 存量 `951–1200` 行文件在增量触达时只许缩减不得增长，新文件与 `<= 950` 行文件不得跨过 950 行软上限；配套 Phase 1 卫生/成本反回归基线见 `scripts/check-rust-hygiene-antiregression.py` |
| 反机械序号切片与 `include!` | 全仓首方 Workspace 源码与测试 `include!` 已随 `#10598` 清退归零；扫描器通过词法扫描拦截序号切片文件名与一切非白名单 `include!` 宏调用（当前 `slice_file` 与 `include_target` 计数均为 `0`） | 新增拆分一律采用标准 `mod` 与表达业务或技术限界上下文的模块名，保持非豁免首方 `include!` 零增量 | 仅保留两类受控豁免（无 `..` 越界的 `concat!(env!("OUT_DIR"), ...)` 编译期产物与 `crates/oasis7_builtin_wasm_modules/*/src/lib.rs` 复用 `../../_templates/m4_{factory,product,recipe}_module_template.rs`）；`include_str!` / `include_bytes!` 按静态资源嵌入用途保留 |
| 跨平台与增量耗时 | Git tracked 列表 + Python 纯标准库词法扫描与 `awk` 汇总，Linux 与 macOS 秒级完成（远低于 15 秒目标） | 本地单命令与 CI `rust_baseline` 口径完全一致 | `check-local.py --profile quick` 仅跑通用文档/脚本 `baseline`，触碰 Rust 文件时由 `--profile affected` 或直接调用脚本核验 |

<a id="file-size-and-structural-slice-scanner"></a>
## 4. 扫描器边界与结构条款

### 4.1 输入权威与排除规则

1. **受管集合**：通过 `git ls-files -z crates/**/*.rs tools/**/*.rs` 读取当前受版本控制的首方 Rust 源码，确保未跟踪临时文件不污染 CI 判定，且新增入仓文件一旦 `git add` 立即受检。
2. **显式排除边界**：排除 `third_party/**`、`vendor/**`、`**/target/**` 及明确登记的协议/绑定生成输出目录；严禁将手写业务代码移入排除路径绕过扫描。

### 4.2 四类阻断判据

扫描器在一次遍历中独立统计并报告以下四类计数，任一计数大于 `0` 即返回非零退出码：

1. **`oversized_code`**：非测试首方 `.rs` 文件物理行数超过 `1200` 行；
2. **`oversized_test`**：位于 `tests/`、`*_tests.rs` 或测试子模块文件的物理行数超过 `1200` 行；
3. **`structural_slice`（脚本内记为 `slice_file`）**：路径匹配 `(^|[_/])(split_part[0-9]+|part[0-9]+|impl_part[0-9]+)\.rs$` 机械序号切片模式；
4. **`include_target`**：对含 `include` 子串的首方 `.rs` 文件执行纯标准库 Rust 词法分词（先剥离 `//` 行注释、支持嵌套的 `/* ... */` 块注释、普通/原始/字节/C 字符串字面量以及字符字面量，排除 `$include!` 宏元变量与 `include_str!` / `include_bytes!`），识别所有 `include!`（含 `std::include!` / `core::include!` 与 `()` / `[]` / `{}` 定界符）调用；除以下两类显式白名单外，其余一律记入 `include_target` 并阻断：
   - **构建期 `OUT_DIR` 生成产物**：参数匹配 `concat!(env!("OUT_DIR"), "<rel_path>")`（允许可选 `std::` / `core::` 前缀与尾逗号），且 `<rel_path>` 不含 `..` 父目录越界（注：`CARGO_MANIFEST_DIR` 不予豁免）；
   - **内置 WASM 构件 guest 模板复用**：调用方路径匹配 `^crates/oasis7_builtin_wasm_modules/[^/]+/src/lib\.rs$` 且字面量目标精确匹配 `^\.\./\.\./_templates/m4_(?:factory|product|recipe)_module_template\.rs$`。

### 4.3 语义拆分模式

当某个模块临近 1200 行上限时，父模块仅保留稳定公共导出（`pub use`）、顶层状态编排或跨子模块共享不变量；具体协议编解码、存储落盘、状态转移、错误映射和分场景测试分别下沉到以职责命名的独立子模块或集成测试目标中，禁止通过复制辅助函数把体积平摊到平行序号文件。

## 5. 验证与执行链路

- **门禁接线**：`scripts/ci-tests.sh required --group rust_baseline` 固定调用 `./scripts/tests/check-rust-file-size.test.sh` 与 `./scripts/check-rust-file-size.sh`；任何首方 Rust 或门禁脚本改动命中 `rust_baseline` 时均在合并前执行阻断校验。
- **契约自测**：[`scripts/tests/check-rust-file-size.test.sh`](../../../scripts/tests/check-rust-file-size.test.sh) 在隔离临时 Git 仓库中构造 1200 行边界正例、1201 行超限反例、`split_part1` 机械命名反例、序号及非序号语义名 `include!`（含 `crates/` 与 `tools/`、限定路径、替换定界符及 `CARGO_MANIFEST_DIR`）阻断反例、注释/嵌套块注释/普通与原始字符串/字符引号/`include_str!`/`include_bytes!` 零误伤正例，以及 `OUT_DIR`（含 `..` 越界阻断）和 `oasis7_builtin_wasm_modules` guest 模板白名单边界用例，核验退出码与 TSV 诊断输出。

## 6. 设计决策与长期风险

| 决策 | 取舍依据 | 风险与缓解 |
| --- | --- | --- |
| 统一 1200 行硬阈值且彻底废除 baseline 表 | 历史白名单会导致存量巨型文件持续吸纳新逻辑并形成二次重构障碍 | 临界文件追加少量回归测试可能触发超限；缓解方式是在功能扩展前先做一次小范围语义拆模块，或按行为域独立测试文件 |
| 词法级阻断 `part1` 与首方非豁免 `include!` | 无论文件名是否带序号，跨文件 `include!` 都会绕过标准模块树边界、掩盖 `rustfmt` 子模块遍历并弱化按模块精确选测；词法级剥离注释与字符串可彻底消除测试夹具误伤 | 构建期生成代码与非主 Workspace 独立编译的内置 WASM guest 构件确需模板复用时，仅限消费无越界的 `OUT_DIR` 明确产物或 `oasis7_builtin_wasm_modules` 既有三类受管模板，禁止用于首方手写源码切片 |
