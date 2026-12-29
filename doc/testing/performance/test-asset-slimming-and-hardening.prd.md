# 测试资产瘦身、分片成本均衡与语义硬化需求

- 文档 ID：`PRD-TESTING-SLIM-001`
- 状态：`active`
- 主责：`repository_health_engineer` 与 `qa_engineer` 联合维护；涉及协议跨版本兼容或安全/共识/托管恢复回归边界时须经对应领域主责协同审读
- 上游：[testing 主 PRD](../prd.md#testing-sc-2)
- 配对系统设计：[测试资产瘦身、分片成本均衡与语义硬化系统设计](test-asset-slimming-and-hardening.design.md)
- 相邻契约：[CI 分级执行 PRD](../ci/ci-tiered-execution.prd.md)、[CI 测试覆盖边界 PRD](../ci/ci-test-coverage.prd.md)、[CI 瘦身、同源熔断与安全退场需求](../ci/ci-slimming-and-retirement.prd.md)
- 审读基线：`nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`

## 1. 定位、目标与非目标

### 1.1 目标

随着全仓测试套件与集成 Harness 规模增长，测试资产面临两类对称风险：
1. **分片倾斜与静默缩水风险**：若重型进程级套件与普通单测缺乏量化成本画像，最长处理时间优先（LPT）分片器会退化为长尾单分片卡死整条流水线；更危险的是，若裁剪重构时误删过滤标签、漏传 `--features` 或让 `0 tests run` 空跑绿灯蒙混过关，测试加速将演变为真实覆盖率坍塌；
2. **低信噪比冗余测试与脆弱字面量门禁风险**：历史累积的重复夹具启动、纯语法级浅层冒烟或恒真式弱断言消耗大量编译与执行时间，但若试图在日常 PR CI 中引入基于字面量匹配的“无断言拦截器”或硬性变异得分红线，则会误杀返回 `Result`、`#[should_panic]`、`proptest!`、`insta` 快照及跨版本线协议往返（wire roundtrip）等合法高价值回归测试。

本需求确立测试资产治理的刚性工程边界：
- **以静态成本表 + LPT 分片均衡 + 最小用例清单与零空跑硬门禁**保障测试执行既快又绝不静默漏跑；
- **以只读诊断线索扫描 + 关键协议/安全回归保护红线 + 可选受控单变异消融试点**指导人工测试瘦身与断言语义硬化，严禁将启发式线索扫描器接入日常 PR 阻断门禁。

产品适用性：N/A；reason=本专题约束测试套件分片调度均衡、最小用例防缩水校验及测试资产诊断瘦身方法学，不直接修改外部玩家可见功能；scope=`scripts/ci-ordinary-harness-costs.json`、`scripts/ci-formal-process-suites.json`、`tools/oasis7-ci` 测试分片规划器、`scripts/check-governance-hygiene-test-audit.py` 及配套契约测试。

### 1.2 非目标

- **绝不将启发式测试诊断脚本（`check-governance-hygiene-test-audit.py`）接入日常 PR 阻断门禁**，也绝不设定全仓或单包强制变异测试得分（mutation score）准入阈值。
- **绝不以“测试瘦身”为名删除跨版本线协议序列化往返回归、或共识/签名/托管/故障恢复安全边界回归**。
- 不在本专题重复定义 `commit` / `required` / `full` 用例分层命名规范（由 `doc/testing/ci/ci-testcase-tiering.prd.md` 持有）。

## 2. 核心用户与高频场景

| 角色 | 高频使用场景 | 期望平台行为 |
| --- | --- | --- |
| CI 与构建性能维护者 | 新增、拆分或合并普通单测包与进程级 Harness，调整分片耗时平衡 | 静态成本配置（`ci-ordinary-harness-costs.json`）驱动 LPT 均衡分配；任何导致受管套件实际运行用例数跌破 `min_cases`、变成 `0` 用例空跑或丢失必需 feature/target 的改动立即在门禁中 fail-closed |
| 模块开发者与 QA 工程师 | 合并同包重复重型启动夹具、排查疑似弱断言测试或对高风险纯逻辑模块做变异消融复核 | 运行只读 `check-governance-hygiene-test-audit.py` 获取启发式线索报告（自动豁免 `Result`/`should_panic`/`proptest`/`insta`/协议往返包），按需对局部模块执行可选 `cargo-mutants` 单变异消融确认断言有效性后再落盘人工精简 |

## 3. 稳定需求与验收条款

<a id="req-tst-slim-001"></a>
### REQ-TST-SLIM-001：测试分片 LPT 成本均衡、最小用例清单防缩水与零空跑硬门禁契约

Trace ID: O7-REQ-fe3967a7-4340-4d1c-8abb-07e02f86e52b

CI 测试分片规划与执行校验层（`scripts/ci-ordinary-harness-costs.json`、`scripts/ci-formal-process-suites.json`、`scripts/ci-test-artifacts.py` 与 `tools/oasis7-ci` 分片/bundle 规划器）必须同时保障调度均衡与覆盖完整性：
1. **外置成本画像与确定性 LPT 分片**：普通测试与 Harness 耗时权重统一由数据配置 `scripts/ci-ordinary-harness-costs.json` 声明（与引擎代码解耦），LPT 分片器对所有选中测试单元生成**两两无交集且并集完整覆盖全部命中义务**的确定性分片计划；
2. **套件最小用例基线（`min_cases`）与零空跑 Fail-Closed**：正式进程级与关键受管套件清单（`scripts/ci-formal-process-suites.json`）必须维护经核实的最小预期用例基线、目标二进制与必需 Cargo feature 组合；测试归档与门禁校验器对过滤后 `0` 用例空跑、实际执行数低于下限、或子进程非零退出码一律按失败阻断，严禁将“过滤匹配为空”误判为测试通过。

- 系统设计状态：已覆盖
- 系统设计依据：[静态成本画像驱动的 LPT 分片器与最小用例防缩水校验设计](test-asset-slimming-and-hardening.design.md#lpt-sharding-and-min-case-inventory-guard)
- 实现状态：已验证
- 实现与验证依据：[`scripts/ci-ordinary-harness-costs.json`](../../../scripts/ci-ordinary-harness-costs.json)、[`scripts/ci-formal-process-suites.json`](../../../scripts/ci-formal-process-suites.json)、[`scripts/tests/ci-formal-process-ordinary-and-harnesses-sharding.test.py`](../../../scripts/tests/ci-formal-process-ordinary-and-harnesses-sharding.test.py)、[`tools/oasis7-ci/tests/test_bundle_contracts.rs`](../../../tools/oasis7-ci/tests/test_bundle_contracts.rs)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`。增量复核：`#11382`（`#11151` PR 9/10）随 `viewer_live_integration` 迁回 `oasis7_runtime_host` 同步清理 `oasis7_chain_runtime` 旧 Harness 成本条目，`#11385` 登记 `oasis7_game_client_formal_verifier` lib 成本条目，`#11260` 对完整与快速套件的独占用例去重，`#11309` 拆分测试包分区与规划模块。原验收基线 `2026-12-24` / `a7a7dc4ed4`（含 `#10322` 成本配置外置、`#10460` 普通 v2 未拆分 Harness 独占投递、`#10692` 二期测试治理全 18 子项收官、`#10777` 只读审计工具执行/跳过头演进及 `#10897`/`#10923`/`#10929`/`#10930`/`#10937` 不可变产物预算校准与套件成本表同步复核）；环境：Hosted Linux CI（`workflow-governance` 分片契约测试）及本地 `oasis7-ci` `test_bundle_contracts` 契约套件；验收范围：静态成本表驱动的确定性 LPT 无交集全覆盖分片、`min_cases` 最小用例防缩水基线及 `0` 用例空跑 fail-closed 阻断（见 `AC-TST-SLIM-001`）
- 剩余范围：无（新增/拆分测试套件按维护触发同步更新清单与成本表）

<a id="ac-tst-slim-001"></a>
#### AC-TST-SLIM-001：分片不交不漏、成本配置解耦与空跑必阻断验收

Trace refs: O7-REQ-fe3967a7-4340-4d1c-8abb-07e02f86e52b；对应 [REQ-TST-SLIM-001](#req-tst-slim-001)。

1. 修改 `ci-ordinary-harness-costs.json` 或分片数时，分片契约测试验证各分片任务集合互不重叠且并集恒等于完整应跑集合，无未知孤儿条目。
2. 受管套件清单发生漏跑、空过滤（`0` 用例）或低于声明最小用例基线时，bundle 与门禁契约测试验证校验器立即返回非零失败。

<a id="req-tst-slim-002"></a>
### REQ-TST-SLIM-002：测试资产只读语义诊断、协议安全回归保护红线与可选单变异消融试点契约

Trace ID: O7-REQ-276baddd-c365-44df-afa4-823165df3475

针对存量测试资产的合并瘦身与断言语义强化（`scripts/check-governance-hygiene-test-audit.py` 及人工重构规程）必须严守以下契约：
1. **严格只读诊断定位（禁止入 PR 词法门禁）**：`check-governance-hygiene-test-audit.py` 仅作为离线只读线索扫描与可选局部变异试点辅助工具，输出 JSON/终端诊断线索供工程师人工复核；严禁将其作为日常 PR CI 阻断检查，且扫描器必须原生识别 `Result<_, _>` 返回、`#[should_panic]`、`proptest!`、`insta::assert_*!` 与 `.unwrap_err()` 等合法验证形态以抑制误报；
2. **协议往返与高危安全回归保护红线**：线协议与跨端编解码包（`oasis7_proto`、`oasis7_viewer_codec`、`oasis7_formal_protocol`、`oasis7_signer_protocol`）的序列化/反序列化往返兼容回归，以及涉及共识安全、密钥签名托管、经济账本结算与崩溃恢复的边界回归测试属于受保护资产——允许在不削弱断言覆盖面的前提下共享只读重型夹具以降低重复启动开销，但严禁把独立线协议兼容断言当成“浅层样板测试”删减；
3. **可选受控单变异消融复核**：当合并高密度测试或怀疑某组断言仅覆盖表面执行路径时，支持在本地按需调用受控单变异消融试点（如 `cargo-mutants` 定向文件/函数级运行）验证硬化后的断言能否真实杀死目标逻辑变异，但不预设强制变异得分门槛。

- 系统设计状态：已覆盖
- 系统设计依据：[只读测试线索扫描器、受保护协议回归红线与可选变异消融工作流设计](test-asset-slimming-and-hardening.design.md#readonly-test-audit-and-protected-regressions)
- 实现状态：已验证
- 实现与验证依据：[`scripts/check-governance-hygiene-test-audit.py`](../../../scripts/check-governance-hygiene-test-audit.py)、[`scripts/tests/check-governance-hygiene-test-audit.test.py`](../../../scripts/tests/check-governance-hygiene-test-audit.test.py)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@14510170c815465b446b77de605deff4a3f622e2`。增量复核：低信号，仅 `ci-ordinary-harness-costs.json` 随 `#11382`/`#11385` 测试归属迁移同步更新，测试资产只读审计器未改动。原验收基线 `2026-12-24` / `a7a7dc4ed4`（已在 `#10437`、`#10546`、`#10547`、`#10692` 及 `#10896`/`#10897`/`#10898` 测试资产合并瘦身与裸断言硬化中持续实战复核，并对齐 PR `#10777` `check-governance-hygiene-test-audit.py` 可选工具 `executed`/`skipped` 诊断头与 `#10923`/`#10929` 拆包退役扫描对齐）；环境：Hosted Linux CI `baseline` 治理单测与离线全仓只读测试资产扫描；验收范围：纯离线只读线索诊断（零 PR 词法门禁挂载）、`Result`/`#[should_panic]`/`proptest!`/`insta`/`.unwrap_err()` 合法验证形态识别及线协议往返回归保护豁免（见 `AC-TST-SLIM-002`）
- 剩余范围：无

<a id="ac-tst-slim-002"></a>
#### AC-TST-SLIM-002：只读无阻断边界、合法断言识别与保护包豁免验收

Trace refs: O7-REQ-276baddd-c365-44df-afa4-823165df3475；对应 [REQ-TST-SLIM-002](#req-tst-slim-002)。

1. `check-governance-hygiene-test-audit.test.py` 验证扫描器对 `Result` 错误传播、`#[should_panic]`、`proptest!`、`insta` 快照、`.unwrap_err()` 及受保护协议往返包正确识别/标注，不把合法契约测试误判为无断言废测试。
2. 仓库 CI 工作流与 `check-governance-hygiene.py` 默认 PR 阻断链路均不挂载该启发式测试扫描器或任何变异得分硬阈值。

## 4. 相邻权威与维护触发

- 新增或重命名正式进程级测试套件、抽离普通 Harness 时，必须在同一 PR 同步更新 `scripts/ci-formal-process-suites.json` 或 `scripts/ci-ordinary-harness-costs.json`。
- 线协议 crate 列表扩展时，同步更新 `scripts/check-governance-hygiene-test-audit.py` 的协议往返保护提示集合与本需求文档。
