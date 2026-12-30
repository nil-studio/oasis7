# Rust 工程契约验证手册

- 适用需求：[Rust 工程契约需求](rust-engineering-contracts.prd.md)。
- 技术依据：[Rust 工程契约系统设计](rust-engineering-contracts.design.md)。
- 本文维护各实施切片的验收方法；Workspace 首批继承范围见系统设计，架构检查器与 signed-read 生成器的当前入口见对应章节。方法和工具存在不代表一次运行通过，实际结果仍归对应 PR/CI。
- 通用验证范围、开发缓存与正式命令沿用 [testing-manual.md](../../../testing-manual.md) 和[开发流程规范](../workflow/source-of-truth.md)，不新增 gate、审批或强制任务。

## 执行前置与结果归属

执行者先在实施 PR 确认候选工具已就绪，记录基线/候选提交、固定 Rust、锁文件、host、target、root、features 和实际命令。尚无工具或所需环境时记录未执行范围，不填 PASS，也不将其写成不适用。
只选择本次受影响的配置与消费者；不同 target/features 的结果分别记录。生产、测试、fixture、真实服务与部署证据不得互相替代。
本地日常反馈使用 `scripts/cargo-dev.sh`；首次本地编译按现有约定准备 target，保留 worktree 隔离和缓存规则，不另改 `CARGO_TARGET_DIR`。正式验收使用现有 canonical 命令与 CI 选择。
以下 `ROOT`、`TARGET` 是必须替换的占位符；原配置启用的 `--no-default-features`、`--features` 和 target 选择必须一致保留。新工具命令由实施 PR 提供，不在本手册虚构可执行名称。
实际输出、失败、未覆盖组合及恢复结果存于 PR、CI 和适用验证记录；本手册只维护方法。配置迁移不以新架构检查器可用为前置。

<a id="workspace-equivalence"></a>
## RG-W01：Workspace 配置等价

1. 在基线与候选的对应 checkout 读取 `cargo metadata --offline --locked --format-version 1`，核对真实 workspace 成员、package/source/version、依赖别名和声明 kind。独立 workspace 单独处理，保留并记录两侧相同的 Cargo 环境与 wrapper 配置。
2. 按实际支持组合逐个选择 root；metadata 的 workspace 合并结果不能代替单个 root 的发行依赖图。生产图与测试图分别使用下面的 Cargo 命令模板。

```bash
cargo tree --offline --locked --package ROOT --target TARGET --edges normal,build,features
cargo tree --offline --locked --package ROOT --target TARGET --edges normal,build,dev,features
```

3. 生产比较包含 normal/build/features，测试比较包含所选测试根的 normal/build/dev/features；同时核对 host build/proc-macro 与运行 target。不能把其他 workspace 根的 dev features 混入生产结论。
4. 对默认、无默认、显式生产 feature 及受影响 required/full/test-support 组合，比较实际启用 features、source/version、optional 激活和 target 条件。别名及有意多版本按 package identity 归一，不按显示名猜测相等。
5. 使用相同 root/target/features 的真实 check/build 和测试构建交叉核对解析结果；生产选择实际 lib/bin，测试按既有入口构建并执行受影响用例。不可运行的跨 target 测试只报告已完成的构建范围。
6. 核对 Model Provider 的默认 feature、Launcher native/wasm 差异、WASM SDK 的可选 wire，以及本次触及的 formal producer/host feature 别名；不能仅用 lockfile 无 diff 判定等价。
7. 核对受影响的原始 manifest 消费者，包括安全来源检查、CI 规划、构建与打包脚本；显式和继承配置均保留原断言与失败条件。若迁移 libp2p，验证[现有来源检查](../../../scripts/tests/libp2p-security-source.test.py)仍检查有效 git/rev、成员 optional/平台条件。保留 manifest 变化的现有共享控制覆盖，不以纯去重规避 CI 或保证缓存命中。

8. 本批 SDK 还被根 workspace 外的 37 个正式内置模块使用；按 `builtin_module_manifest_map.txt` 与 m1/m4/m5 module id 清单核对独立 lock 和 host/wasm 生产/测试图。先以真实独立 module → workspace SDK 夹具验证：只改变根继承 feature/package 配置、保持成员文件及 lock 不变时，`oasis7_wasm_build` 必须检出 source hash 变化；同一夹具换路径仍应一致，owner 查找失败不能退化为成功。manifest 原始字节变化会改变 [source identity](../../p2p/consensus/builtin-wasm-identity-consensus.design.md)，须在获准本地开发环境以 `OASIS7_WASM_SYNC_WRITE_ALLOW=local-dev scripts/sync-m1-builtin-wasm-artifacts.sh` 及对应 m4/m5 入口生成真实 receipt/identity，再分别运行 `--check`。配置等价切片核对三套 `.sha256` 清单和 build_manifest_hash 保持；仅 source_hash 与派生 identity_hash 更新。不手改摘要、复用旧 receipt 或关闭检查消除漂移；该同步不授予生产发布权限。

通过条件：所选配置没有非预期 package/source/version/kind/feature 变化，真实构建与适用测试一致。离线缓存、工具链或解析失败属于未完成；通过正常环境准备补齐后重跑，不静默去掉 `--offline`/`--locked` 或更新锁文件。
本场景不证明性能提升。若主张编译收益，另复用现有 compile metrics，并固定 profile、jobs、target 与缓存条件。

<a id="workspace-lints"></a>
## RG-W02：Lint 继承与局部例外

1. 核对本次迁移成员显式采用 `[lints] workspace = true`，独立 workspace 保持自身配置；比较基线和候选共性规则，不把新增强规则当配置去重。
2. 在相同 root/target/features 下分别运行本地 clippy 和 [CI 入口](../../../scripts/ci-tests.sh) 的实际 flags；当前 CI 使用 `-D warnings -D clippy::correctness -D clippy::suspicious`。记录诊断集合及级别差异，区分相同规则与 CI 告警升级。
3. 在隔离 checkout 的临时 example 中引入真实代码，使用成员的实际 `[lints] workspace=true`，不要复制一份规则冒充继承。可用 `Add` 实现内做减法触发 `clippy::suspicious_arithmetic_impl`（本地 warning、成功；CI error、失败），用变量自比较触发 `clippy::eq_op`（本地/CI 均 error、失败）。分别固定基线与候选的诊断 code/level/退出码；修正代码后两种入口均须成功，并删除临时 example。不得只用 stub 参数记录证明 lint 生效。
4. 对确需例外的测试或平台范围，验证例外命中该范围，相同问题移入生产代码或例外外仍能检出；不采用关闭继承、全 crate blanket allow 或放宽现有 CI flags 的方式消除失败。

通过条件：已迁移成员获得预期规则；局部例外有技术理由且不扩大范围。未迁移成员和未执行组合不记为完成；普通 clippy 通过不代表全 CI 已执行。

<a id="architecture-regressions"></a>
## RG-A01 / RG-A02：真实依赖正反例

开发期入口为 `oasis7-ci check-graph --architecture-rules scripts/cargo-dev-architecture.json`（按仓库方式先准备 Cargo target）。
规则来自 `scripts/cargo-dev-architecture.json`，根身份固定为 path package 的名称、版本和 `source=null`。
工具先用固定工具链的离线、锁定 metadata 归一声明；metadata 的 all-features **只用于身份解析**，
不作为生产图。随后逐根、逐配置执行显式 kind/target/features 的 `cargo tree`，按可信编译选择执行同配置 `cargo check`；
测试配置用 `--tests`，生产配置使用实际 lib 或 bins。完整 JSON 输出到 stdout，进度到 stderr；
任一 violation、inspection_error 或 coverage_gap 都返回非零。

首批配置在执行 host 上区分默认生产、无默认生产、manifest 实际拥有的 required/full/test-support，
Game Client 另有必需的 `unit-tests` 测试闭包，防止通过 dev helper 传递回拉后端，
Runtime 另列显式 Wasmtime 生产配置。Client Launcher 保留原脚本的 host/无默认 features/含 dev 范围，
不把四项禁令扩大到所有版本或所有平台。Protocol Tools 的测试允许关系只命中其精确的
`dev -> oasis7(default-features=false,features=[test_tier_required])` 首边；生产图仍完整检查。
Harness 与 World State 另列 manifest 已有的 wasm32 默认/无默认 lib 编译配置，只证明其可移植合同层。
Windows/wasm 的条件解析、host build 与 target 分离由真实最小 Cargo workspace 反例验证；
本机 host 的构建结果不代表其他平台构建。平台支持与实际缺口仍按候选执行记录判断。

`--graphs-only` 和 `--profile ID` 仅供排障：未构建或未选中的必需配置会输出 coverage_gap，不能作为门禁通过方式。
`python3 scripts/governance/ci_architecture/test_ci_architecture.py` 运行临时真实 workspace 正反例，结束后删除夹具。
现有可信 scope 的 `scripts/cargo-dev*` 已覆盖这些工具/规则路径；具体匹配追加 `rust_baseline` 执行真实图，
`cargo_tooling_contracts` 执行反例。Cargo/lock/toolchain 继续通过既有共享控制与 Rust baseline 触发，
required/full 使用既有汇总，旧 Launcher 检查保留。
Launcher 的 `declaration_kinds=[]` 明确表示只投影旧脚本的激活图约束；报告保留该字段，
不把外国 target 或未激活的声明当作 host 图违规。其余规则继续检查全部适用的直接声明。
CI 在检查前显式运行 `cargo fetch --locked` 准备依赖；检查器本身始终离线、锁定，
缓存不完整时返回 inspection_error，不自动改为在线解析或更新 lockfile。

1. 检查器就绪后，用真实最小 Cargo workspace 构造夹具，固定依赖和 lock；分别测试直接依赖、中转传递依赖、build 依赖、optional feature、平台限定边、`package=` 别名及 workspace 继承。
2. 先运行合法图，再仅引入一个违规边；以实际 Cargo 解析结果检查 rule key、root、kind、host/target、features、source 和可定位路径。声明违规与激活闭包违规分开核对。
3. 生产图不混入其他成员 dev 图；测试图只含所选测试根。Windows-only/wasm-only 与 host build 反例按已支持矩阵执行，未具备条件的组合报告覆盖缺口。
4. 按[方向矩阵](rust-engineering-contracts.design.md#boundary-matrix)核对真实正例：Projection→Game Client、Service→Client Storage、Provider bridge→Simulator DTO；不得因通用分层猜测而拒绝这些已允许关系。
5. Protocol Tools 的现有 dev 互操作应通过；将同一边改为 normal、扩展例外 root/target/features，或让禁止对象经中间包进入生产闭包时，应命中原规则。
6. 对 Game Client/Harness、State、Runtime、Launcher 等实际禁止边分别保留最小反例；取消错误边后恢复通过。现有 Launcher 检查覆盖和反例尚未被承接时保留原入口。

通过条件：正例通过、反例命中准确规则、例外仅作用于登记范围。模块 owner 按现行评审核对原合同、候选 manifests 与误报/漏报，不新增独立审批身份。
依赖图通过不证明授权、World 执行结果、持久化恢复或产品行为等价；这些继续使用原专业验收。

<a id="source-error-regressions"></a>
## RG-S01 / RG-S02：模块内部边界与错误事实

Trace refs: O7-REQ-ec0b7657-ce01-4a15-9040-bdb350cf1164；依据[Node 试点](rust-engineering-contracts.design.md#module-error-boundary)与[源级接线合同](rust-engineering-contracts.design.md#source-rule-enforcement)。现有 Node 类型化与行为测试可运行，新增源级检查尚待实现；本节不提供假定已经存在的 checker 参数或成功记录。

1. 对照源码列出 `node-network-policy-facts` 的精确函数集合、允许 typed 入口和 legacy/persistence/diagnostic 例外。以真实 `network_error_classification.rs`、`network_bridge_error.rs`、`network_error_legacy.rs` 和 `replication_probe_gate.rs` 核边界，不根据整个文件是否包含 `String`、`format!` 或 HTTP 类型来判违规。
2. 在隔离副本的选定谓词中引入 `err.to_string().contains("timed out")` 或直接读取 `replication_reason`，要求源级检查定位对应规则/符号并按配置级别报告。把相同文本放入注释、原始字符串和测试夹具，应不误报；保留 adapter 的合法解析。新增、删除、改名、重复函数与损坏语法须检查覆盖完整性，不能因找不到函数返回 pass。规则尚不支持的宏/别名或跨函数绕行明确列为缺口，使用定向行为回归保护，不伪造类型解析能力。
3. 复用 `network_bridge_typed_failure_tests.rs`：保持 facts 不变而改诊断措辞，覆盖六类 origin、三条请求协议、原协议/其他协议、拒绝/未知/validation、远端 claim、publish 和坏持久后缀。核对 `cause`、`evidence`、`requested_protocol` 以及实际 `world_head_lookup_can_fallback`、provider-aware fallback、waitable 结果；已有用例未覆盖的真实消费断言才补齐。合法版本后缀恢复仍标记 `LegacyInterpretation`，不改变 snapshot 字段或把新文案当授权。
4. 对上述错误文本变体，先验证正常实现通过，再验证故意恢复文本分类的实现被同一行为用例拒绝；在临时变体撤销后恢复通过。直接复用原 typed/legacy 正反例，不重写一套只校验 enum 相等的镜像测试。未改动的 `FormalReadError` 仅盘点现状，不为本源级试点重复迁移或扩大测试范围。
5. 分别验证 warning 与已启用 error 的退出行为；注册范围的解析失败和必需覆盖缺口不能计为通过。按 RG-A03/A04 检查源文件、配置、词法 helper、规则反例各自的实际选择，以及失败进入既有 required 汇总。候选未接线时只记录局部运行，旧基线/未知路径按现行选择器合同处理，不增加独立同名成功状态。

现有 Node 行为回归入口如下；实施时记录实际 features/target、发现的测试数与结果，必要支持组合由原模块与 CI 选择，不由本命令替代：

```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_node --lib typed_failure_contract_tests
```

通过条件：注册边界的真实正反例与消费者行为保持，合法兼容不误报，级别与实际 CI 接线可核对。语法检查不证明线上网络恢复、完整 Node 架构、UI/Agent 展示或所有宏/feature 组合。

<a id="architecture-scope"></a>
## RG-A03 / RG-A04：不完整检查与 CI 选择

可信局部执行合同见[局部架构核查](rust-engineering-contracts.design.md#trusted-local-architecture)。CI 只消费可信 BASE 产生的 architecture 计划；无计划或旧计划执行 full。全部图始终检查，编译默认按实际图与输入交集选择，输出 not_required 不算已执行。已知且有效的 `ordinary-targets` 能力只在所有直接输入由完整快速目标承接时，将额外 profile 编译记为 `deferred_to_full`；实际快速构建、Clippy 和测试仍是当轮必需检查，完整 profile 的原矩阵由周期 full 执行。对比耗时须固定 toolchain、host/target、features、jobs 与缓存条件，同时记录图/编译项数、延期项及两阶段耗时。

1. 注入缺失 lock/root、损坏元数据、离线依赖不足、工具链不可用与规则解析错误，确认返回非零 `inspection_error`，没有伪造 `pass` 或静默换配置。
2. 对规则要求而尚未注册/未执行的组合验证 `coverage_gap`；只有正式启用的必需检查按设计阻断，未启用范围明确报告，不用扩大 N/A 消除缺口。
3. 分别改变规则、检查器、反例、相关 Cargo/lock/toolchain、profile、受管产物与 TS 消费样例，使用既有 [scope 规划测试](../../../tools/oasis7-ci/tests/cli_contracts.rs) 和实际候选 CI 核对选择及 required 汇总。首次新增独立路径时核对[可信基线登记规则](../../testing/ci/ci-tiered-execution.design.md#ci-unknown-inputs-design)：旧基线须拒绝未知路径，登记合入后的基线须选中实际验证；已被 Cargo owner/可信规则覆盖的路径不强制另拆登记 PR。生成工具首次接入同样适用。
4. 核对普通文档改动仍按原 scope 处理；共享控制变化保留原扩大覆盖策略。选择器 fixture 通过不能替代实际运行的依赖检查。
5. 对快速编译分层验证完整目标与必需组、source/tested、脏工作区、未知/非法版本及混合 ordinary/custody 输入；缺少能力保留原选择，已知非法输入不能延期。延期 profile 内的违规依赖、缺失 profile 和诊断模式仍必须失败；快速目标的编译或 Clippy 失败继续阻断 required gate。
6. 用真实最小 Cargo workspace 在仅 full feature 或上层消费者中注入编译错误，确认普通快速报告如实延期，而完整入口实际编译并失败；完整矩阵不得被目标总数或其他 feature 的成功替代。

通过条件：失败和缺口分类准确、既有选择与汇总正确消费新检查结果；不新增同名成功状态、跳过必要任务或自行改变合入权限。

### Signed-read bootstrap 开发期入口

首版 profile 位于 [profile.json](../../../crates/oasis7_agent_api/protocol_codegen/profile.json)，人工 OpenAPI 仍是唯一 HTTP 输入。使用 Python 3.12 标准库，Node 22；TS/Ajv 依赖由消费样例的 package-lock.json 锁定。根目录执行：

```bash
python3.12 crates/oasis7_agent_api/protocol_codegen/generate.py write
python3.12 crates/oasis7_agent_api/protocol_codegen/generate.py check
python3.12 -m unittest discover -s crates/oasis7_agent_api/protocol_codegen -p 'test_*.py'
npm ci --prefix crates/oasis7_agent_api/protocol_conformance --ignore-scripts
PYTHON=python3.12 npm test --prefix crates/oasis7_agent_api/protocol_conformance
```

`write` 只更新 `protocol_codegen/generated/` 的完整集合；`check` 是提交及打包前置，不更新源、消费者或 handler fixture。多文件 rename 中断后先确认没有 writer 占用，再按[生成器说明](../../../crates/oasis7_agent_api/protocol_codegen/README.md)恢复；不能发布未通过 check 的集合。容量及递归上限由 profile 记录，CLI 超时上限 10 秒；测试故障在临时副本执行。

真实 handler fixtures 由 `oasis7_runtime_host` 的 `signed_read_protocol_handler_fixtures` 测试逐项对照，需显式更新时执行：

```bash
env -u RUSTC_WRAPPER OASIS7_UPDATE_PROTOCOL_FIXTURES=1 cargo test -p oasis7_runtime_host --lib signed_read_protocol_handler_fixtures
```

上述命令按唯一测试名过滤；测试的完整模块名以 `cargo test -- --list` 为准。更新后撤去环境变量重新运行，确认 committed fixture 与实际 handler 一致，再执行 TS 样例。原 `game_wire`、`wire_contracts` 和 parser/handler 拒绝测试分别留结果；生成通过不代替 wire、安全或世界效果验证。首次 TS 没有旧版本，只建立当前基线。

<a id="protocol-generation"></a>
## RG-P01 / RG-P02：确定生成、只读检查与完整集合

1. 生成器就绪后，固定 profile、输入和工具/依赖锁，在两个不同临时路径生成完整集合，比较所有文件字节、清单与摘要；使用已登记容量上限的边界样例。工具准备失败时停止，不改用未锁定版本。
2. 核对产物没有时间戳、绝对路径或无关 HEAD；修改实际输入/生成配置应被识别，无关文档变更不应造成协议输出变化。首切片人工 OpenAPI 始终作为输入保留。
3. 执行候选工具的 `check` 前后比较全部受管文件和人工源，确认检查无工作区写入；分别修改、删除、增加、混合不同 generation 的产物，验证 `stale`、`missing`、`extra` 或 `invalid` 与非零结果。
4. 在隔离副本中注入无法解析的 `$ref`、影响导出语义但未支持的 OpenAPI/JSON Schema 构造、精确整数舍入、超限输入和 symlink/path 越界；拒绝不完整或过度宽泛输出，不影响人工消费者与 golden fixtures。custom serde/泛型负例仅在 profile 引入 Rust component 后执行，首版不虚报 Rust 导出覆盖；首次 CI 接入按 [RG-A03/RG-A04](#architecture-scope)验证真实路径选择。
5. 在生成与写入之间改变输入或输出 preimage，验证写入冲突停止；在多文件替换过程中中断，验证 manifest/摘要能识别混合集，检查与打包均拒绝发布。
6. 恢复固定输入后完整重生成，或用普通 Git 操作恢复已知完整版本，再运行只读检查。不得把逐文件 rename 称为多文件原子事务，临时输出不交给运行消费者。

通过条件：同一输入可重现完整集合；检查只读；冲突、超限和中断不被写成成功。所有故障注入在专用夹具/副本进行，不修改真实服务、凭据或世界目录。

<a id="bootstrap-conformance"></a>
## RG-P03：Bootstrap profile 与真实消费者

1. 对照[人工 OpenAPI](../../../crates/oasis7_agent_api/src/game/read_bootstrap.openapi.json)、[实际 handler](../../../crates/oasis7_runtime_host/src/game_read_api.rs)和[wire 测试](../../../crates/oasis7_agent_api/tests/suites/game_wire.rs)，核对当前五条 GET、API/schema revision、limits 及 `writes_available=false`。源 OpenAPI 须补齐 `DecimalU64` 的标准 schema 上界约束；原 pattern/20 位长度与 description 不足以拒绝上界加一，不从自然语言猜测范围。
2. 复用并按差距扩展 [handler 测试](../../../crates/oasis7_runtime_host/src/game_read_api_tests.rs)，核对 `fixed_commit` 缺省/null 允许与非 null 历史读拒绝、严格未知请求字段和递归整数投影；不能用较宽 World Service DTO 放宽 HTTP profile。
3. 编译独立 TS 协议一致性样例，真实 import 生成类型并运行校验，消费实际 handler 的成功/错误响应 fixtures 及独立负例；覆盖 `0`、`2^53-1`、`2^53`、`u64::MAX`、上界加一、前导零、尾随换行、null/缺省和未知字段。标准 schema 校验与 TS 校验均应拒绝越界，包含已知 task-control 嵌套字段的上界加一反例和字段正整数收窄；请求拒绝未知字段与响应允许扩展分别测正反例。仅 `tsc` 编译生成文件不算消费验证，此场景不要求改造 Viewer 或新增产品网络客户端。
4. 确认 `world_binding`/`data` 的实际字符串投影与顶层数值版本字段没有混淆；动态 `data` 保持有界 JSON/`unknown`，不声称获得完整世界 schema。proof 仍为 opaque hex。

通过条件：生成表达、真实响应和消费者行为一致；TS 编译本身不证明网络输入可信、鉴权完成或完整 `/v1/game` 行动闭环。

<a id="wire-compatibility"></a>
## RG-P04：Wire、golden 与新旧方向

1. 核对共享 DTO、codec 的唯一声明、兼容再导出及实际消费者；若从人工 component 迁到 Rust，确认 typed DTO 被真实 handler 使用，未复制只为生成 schema 的镜像类型，旧人工定义不再成为可编辑真源。
2. 按实际触及 profile 选择现有 [Agent wire tests](../../../crates/oasis7_agent_api/tests/suites/wire_contracts.rs)、[World Service contract tests](../../../crates/oasis7_client_api/tests/world_service_contract.rs) 和[签名兼容测试](../../../crates/oasis7_client_api/tests/signing_compatibility.rs)；记录实际版本、features、测试过滤与结果，不为未触及 profile 宣称覆盖。
3. 保留原始 JSON/CBOR golden 字节和独立预期值，核对 DecimalU64 字符串、裸 u64 数值、字段省略/null、enum/tag/rename、canonicalizer 与 domain；生成工具不得自行重写签名字节。
4. 对实际受影响且已有旧版本的消费者执行旧读新和新读旧，包含新增字段/枚举、严格未知字段及版本拒绝；明确预期兼容或明确拒绝，不自动将新增字段视为兼容。首次 TS 产物没有旧 TS 版本，以现有 Rust wire golden、真实 handler fixtures 和现行 profile 建立首个消费基线，不伪造双向 TS 结果；后续版本再按真实消费版本验证双向兼容。
5. 精确整数通过真实解析/编码往返验证；没有 lossless codec 与跨语言 golden 的 profile 只提供已验证描述或 opaque proof，不发布可调用的 JS 签名/编解码能力。

通过条件：声明范围内 wire 与签名语义保持，兼容方向有实际证据。schema diff 或字节生成一致不替代该验证。

<a id="real-dto-regressions"></a>
## RG-P06：真实错误 DTO 与生成来源迁移

Trace refs: O7-REQ-5f1aded7-fa06-40f7-a3ff-7a42a2cbefcc；依据[真实 DTO 增量](rust-engineering-contracts.design.md#real-dto-increment)。`ReadBootstrapError` 和 Rust component 输入为待实施切片；当前 OpenAPI/TS/schema/handler fixture 的既有入口继续有效。

1. 首片核对唯一 DTO 被 `game_read_api::render_response` 的正常错误和 response-limit 分支实际构造，公共字段仍为 `code` 与 `retryable`，没有生成专用镜像。执行既有 `read_errors_distinguish_transient_limits_from_invalid_requests`、handler fixtures 和适用拒绝用例；保持普通 429/503 的 retryable 与 `response_limit_exceeded` 的 503/false 区别。若现有 fixture 未覆盖后者，补真实 handler 输出作为独立样例，不从生成 schema 反向生成 expected。
2. 对提取前后的固定候选比较 handler JSON 字节、status、headers 与 TS 消费结果；`code` 非空、响应可扩展和既有错误代码保持。原请求严格未知字段、DecimalU64 上界、缺省/null、历史读拒绝及签名负例继续执行适用的现有测试，不能因为错误 DTO 不含整数而移除全 profile 防线。
3. 第二片登记真实 Rust 根、`schema` feature、工具链/lock、实际输入闭包及受管输出，核对生产依赖不增加生成工具。人工 OpenAPI 只保留未迁移结构与 profile 语义；迁移的 component 引用唯一生成结果，不能同时保留可编辑的手写字段清单。复用真实 fixture 的 operation/path/status 关联及 TS/Ajv 消费，不以 derive 或 `tsc` 成功代替。
4. 故意把生成组件的 `retryable` 类型改错、删除必需字段或错误关联一个 status，要求既有只读 drift 和真实 consumer 用例分别检出各自负责的偏差；确认未执行 write 时源/产物均未改变。继续执行 RG-P01/P02 的完整集、缺失/混合 generation、输入冲突和中断恢复，不让 Rust 输入迁移绕过现有检查。
5. 只有该 component 的真实来源、完整生成物和消费者均通过才更新实现状态；未覆盖的 `ReadInfo`/`ReadProjection`、动态世界结构、真实部署与 JS 签名能力继续保留原边界。依赖前片时记录实际合入版本，在最终组合上核对相同 fixtures；不以两片分别绿色替代组合验证。

通过条件：真实 handler、唯一 DTO、生成组件和消费者一致，线格式及原拒绝保持，检查仍只读并识别不完整集合。文档检查通过不表示上述两个实现切片完成。

<a id="security-preservation"></a>
## RG-P05：真实拒绝、授权与恢复语义

1. 复用真实 parser/handler 的重复 key、未知字段、深度/字节上限、历史读拒绝与签名错误负例；确认产物或消费者变更未绕过原拒绝行为，不能只验证 schema 拒绝。
2. 消费者触及请求或重试时，按[安全调用验收](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-013)保留原请求身份，验证未知结果不自动变成新请求、权限拒绝不升级为成功、恢复沿原操作继续。
3. 使用公开测试身份和明确的失效签名/权限夹具，核对原 Runtime/接口 owner 的实际结果；不访问生产密钥或以生成器返回成功代替授权判断。

通过条件：所触及行为的正负例符合原接口合同；未执行的远程恢复、权限或世界最终性范围明确标为未验证，不能由本专题检查代签。

<a id="compile-topology-regressions"></a>
## RG-T01：编译拓扑拆分的边界、接线与收益

适用于[编译拓扑与领域 crate 边界](rust-engineering-contracts.design.md#compile-topology-governance)登记的试点与后续批次。

1. **边界。** 用 `cargo metadata` 和 `cargo tree -e normal,build` / `-e dev` 分别确认新成员没有被禁止的反向边或环。在 `scripts/cargo-dev-architecture.json` 中为禁止边加入真实反例：临时声明反向依赖后，检查器应报 `violation`。
2. **登记。** 核对新成员已出现在 workspace members、`crate_to_ring`、切片规范环清单、`ci-required-scope.json` 及 bin/产物归属测试中；修改新成员源码时，旧基线拒绝未知路径，新基线能选中对应验证。
3. **接线与退役。** 列出迁移前后每个真实消费者的导入与 Cargo 边。facade 退役切片完成后，新路径以外不应残留对迁出模块的导入；原有正式回归（含 golden 字节与 Viewer/BFT 行为测试）在新位置继续执行。
4. **收益。** 在同一 runner 类型、工具链、`Cargo.lock`、flags 与缓存策略下，分别对“只改留下部分”和“只改迁出部分”采集迁移前后的 Unit Profiler 或 `--timings` 样本，记录重编 unit、相关 unit 耗时、产物字节与作业墙钟。冷缓存与暖缓存分开报告；样本数和缺失项如实记录。

通过条件：边界与登记反例生效，真实消费者完成切换，原回归保持通过，收益或其未知范围有可复核记录。结构通过不证明运行时权限、恢复或世界结果。

<a id="rg-f01"></a>
## RG-F01：跨 Invocation 第三方 Feature 指纹分裂诊断与防回退核验

适用于调整 root `[workspace.dependencies]`、L0/L1 crate（`oasis7_proto`、`oasis7_observability` 等）依赖或排查多 invocation 重复编译回退时，对应设计见[跨 Cargo Invocation 第三方依赖 Feature Unification 下界约束](rust-engineering-contracts.design.md#third-party-feature-unification-floor)。

1. **本地指纹分裂定位（勿对全仓直接执行 `cargo tree --no-dedupe`）。**
   - 在独立 worktree 中依次对两个目标根包执行 `CARGO_PROFILE_DEV_DEBUG=0 cargo check --locked --offline -p <A> --lib` 与 `-p <B> --lib`（必要时附 `--no-default-features`），用 `-v` 观察共享 L0–L1 crate 是否命中 `Fresh`。
   - 若某期望 `Fresh` 的 crate 生成了两份 `target/debug/.fingerprint/<crate>-*/lib-<crate>.json`，直接对比两份 JSON 中 `deps` 条目的第四项哈希（`d[3]`），沿哈希不等的依赖逐层下钻，即可在秒级定位到触发分裂的叶子第三方 crate 或 `build_script_build`（如 `cc`/`syn`）。
2. **变更前防回退四步校验。**
   - `bash scripts/check-standalone-tool-lockfiles.sh`：确保根 `Cargo.lock` 与全部独立 workspace 锁文件（含 `tools/action_seed_codegen/tests/fixtures/json_features/Cargo.lock`）处于 locked 一致状态；
   - `oasis7-ci check-graph --architecture-rules scripts/cargo-dev-architecture.json --graphs-only`：确保全部 native 与 `wasm32-unknown-unknown` 架构图零违规，native-only 下界未渗入 `wasm32` 闭包；
   - `python3 scripts/check-ci-scope-paths.py`：确保 `reviewed_member_build_scripts`（如 `crates/oasis7_proto/build.rs`）SHA256 锚点未被意外修改；
   - 顺序 `cargo check` 收敛复核：验证 `oasis7_world_state --lib` 之后依次检查 `oasis7_client_api --no-default-features --lib`、`oasis7_launcher_backend`、`oasis7_world_projection --lib` 时，共享 L0–L1 crate 保持 `Fresh`。
3. **CI 周期回退监控口径。**
   - 解析 `Rust Full` 产物 `ordinary-workspace-cache-report-*` 内的 `ordinary-cache-unit-profile/timings.jsonl` 与 `units.jsonl`，统计所有非 warmup invocation 中本地非 test `lib` 且 `duration_ms > 0` 的实际编译次数。
   - 若 7 大核心 L0–L1 crate（`oasis7_proto`、`oasis7_bft_protocol`、`oasis7_formal_protocol`、`oasis7_cas`、`oasis7_consensus`、`oasis7_client_api`、`oasis7_custody_core`）任一从 `1` 次退化至 `>= 2` 次，即视为跨 invocation 第三方特征下界回退，应按步骤 1 定位触发边并在不违反四条架构原则的前提下修复。

通过条件：全部独立锁文件与 native/`wasm32` 架构图通过，7 大 L0–L1 核心 crate 跨根包保持 `Fresh` / `Rust Full` 单次编译，且无重型/安全隔离特征向 L0/L1 泄漏。

<a id="rg-t02"></a>
## RG-T02：测试与 CI 五项系统性防回归规范与本地快速自检

为从源头阻断集成测试漏登、超大文件回潮、临时目录碰撞/紧超时抖动、`test_tier_full` 误门控以及安全层笼统 `.is_err()` 假阳性（#11489 / #11490 / #11491 / #11492），日常开发与评审统一遵循以下五项工程契约：

1. **集成测试成本表与 `--features` 包级对齐。**
   - `oasis7_required_packages` 新增或重命名 `crates/<pkg>/tests/*.rs`（或 `Cargo.toml` `[[test]]`）时，同步在 `scripts/ci-ordinary-harness-costs.json` 登记对应条目（非 `test_tier_full` 目标须包含 `required` 变体）；`scripts/ci-tests.sh` 中 `-p <pkg> --features ...` 与分片包装函数引用的特性须由目标包显式声明。
2. **Rust 与 Viewer 模块 `950` LOC 增量软棘轮及前端静态绑定干跑。**
   - 新增或修改 Rust 源文件与 `crates/oasis7_viewer/software_safe_src` 模块时，保持单文件 `<= 950` 行（存量 `> 950` 行历史模块只减不增，且禁止以单行 `>= 5` 分号挤压规避行数统计）；Viewer 模块拆分后须确保 ES 模块导出链与顶层词法作用域绑定零缺失。
3. **跨环共享测试原语优先采用 `oasis7_test_support`。**
   - `[dev-dependencies]` 临时目录统一使用纯 `std` 零依赖 L0 包 `oasis7_test_support::TestTempDir::new("<prefix>")`（严禁裸 `std::env::temp_dir()`，特殊探针须标注 `// keep(raw_temp_dir): <reason>`）；跨线程同步与异步收敛优先采用 `oasis7_test_support::{TestLatch, StepGate, poll_until}`，正向超时不低于 `5s`（负向超时探针标注 `// negative_timeout: <reason>`）。
4. **`test_tier_full` 结构化准入标记契约。**
   - 纯内存、无外部进程/Docker 且单目标 `< 1s`（单外部私有测试模块 `< 300` LOC）的快测保持在 `pr-fast`；新增或扩容 `#[cfg(...feature = "test_tier_full"...)]` 须同行或前一行附带 `// tier_full(<io|docker|wasm_fixture|slow|subprocess|network>): <reason>`（`>= 8` 字符非占位理由），并与 `scripts/check-rust-hygiene-tier-full-ledger.json` 水位保持单调不增。
5. **L0/L1 安全与共识核心包精确负向断言。**
   - 在 `oasis7_bft_protocol`、`oasis7_protected_bft`、`oasis7_consensus*`、`oasis7_cas`、`oasis7_custody_core`、`oasis7_local_signer`、`oasis7_secure_envelope`、`oasis7_signer_protocol`、`oasis7_node_types`、`oasis7_formal_bft`、`oasis7_formal_protocol` 及 `oasis7_runtime` 权限鉴权测试中，禁止新增裸 `assert!(res.is_err())`；统一使用 `assert!(matches!(res, Err(ExpectedVariant { .. })))` 或稳定错误码字段断言（确属不透明外部错误时标注 `// keep(any_err): <reason>`）。

提交前可在 `< 30s` 内执行以下本地只读快速自检：

```bash
python3 scripts/check-rust-hygiene.py --base origin/main --head HEAD
bash scripts/check-rust-file-size.sh --base origin/main --head HEAD
npm --prefix crates/oasis7_viewer run test:frontend-structure
python3 scripts/check-governance-hygiene-test-audit.py --base origin/main --head HEAD
```

通过条件：`check-rust-hygiene.py`、`check-rust-file-size.sh` 与 `frontend-structure-audit.mjs` 均零违规返回 `0`，`check-rust-hygiene-tier-full-ledger.json` 水位零回升，L0/L1 新增负向测试全部绑定具体错误语义。
