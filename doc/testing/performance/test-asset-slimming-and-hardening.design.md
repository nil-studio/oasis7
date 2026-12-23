# 测试资产瘦身、分片成本均衡与语义硬化系统设计

- 状态：`active`
- 主责：`repository_health_engineer` 与 `qa_engineer` 联合维护
- 配对需求文档：[测试资产瘦身、分片成本均衡与语义硬化需求](test-asset-slimming-and-hardening.prd.md)（`PRD-TESTING-SLIM-001`）
- 相邻系统设计：[CI 分级执行设计](../ci/ci-tiered-execution.design.md)、[CI 控制面通用引擎与业务策略解耦](../ci/ci-engine-and-policy-decoupling.design.md)、[CI 瘦身、同源熔断与安全退场系统设计](../ci/ci-slimming-and-retirement.design.md)
- 审读基线：`nil-studio/oasis7@1b370a8c0f618f9cc29ccac11c4b8c635548b0fa`

## 1. 问题、目标与非目标

### 1.1 问题与设计目标

测试资产规模扩张后，单纯依靠增加并发 Runner 无法解决两类结构性摩擦：
1. **调度倾斜与裁剪漏测**：在合并重复测试夹具或拆分大型集成包时，硬编码在引擎中的成本常量容易滞后，而测试过滤表达式一旦与重命名后的函数脱节，Cargo 默认可能输出 `0 passed; 0 failed` 并以退出码 `0` 静默放行，造成致命的假绿灯；
2. **语法扫描无法判定测试语义价值**：静态 AST/正则扫描只能发现“缺少显式断言宏”等表象线索，无法理解 `Result` 返回链、属性测试生成器、协议二进制兼容性往返以及隐式状态不变量；若将此类启发式工具接入 CI 阻断，必然诱发为凑断言而写无意义 `assert!(true)` 的反模式，甚至误删关键线协议兼容保护。

本设计将**“强阻断的调度完整性/防空跑契约”**与**“纯只读的启发式线索诊断 + 按需单变异消融试点”**在架构上彻底分离：前者驻留 `oasis7-ci` 与套件契约门禁强制拦截缩水漏跑，后者作为离线工程师重构仪表盘辅助高质量测试瘦身。

### 1.2 非目标

- 不在 CI 同步或周期流水线中强制运行全量 `cargo-mutants`，也不维护数值化的变异得分门禁。
- 不绕过模块主责评审批量自动改写或自动删除业务测试代码。

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-fe3967a7-4340-4d1c-8abb-07e02f86e52b`；[REQ-TST-SLIM-001](test-asset-slimming-and-hardening.prd.md#req-tst-slim-001) | [静态成本画像驱动的 LPT 分片器与最小用例防缩水校验](#lpt-sharding-and-min-case-inventory-guard) | 从独立数据文件读取普通测试与 Harness 耗时权重执行确定性 LPT 分片（保证分片不交不漏），并对正式受管套件强制核验 target/feature 覆盖、非零退出阻断及最小执行用例数防空跑约束 | 分片完备性与测试 bundle 防空跑契约单测：[`scripts/tests/ci-formal-process-ordinary-and-harnesses-sharding.test.py`](../../../scripts/tests/ci-formal-process-ordinary-and-harnesses-sharding.test.py)、[`tools/oasis7-ci/tests/test_bundle_contracts.rs`](../../../tools/oasis7-ci/tests/test_bundle_contracts.rs) | 产品适用性：N/A；reason=CI 测试分片负载均衡与受管测试套件最小覆盖防缩水门禁；scope=`scripts/ci-ordinary-harness-costs.json`、`scripts/ci-formal-process-suites.json`、`tools/oasis7-ci/src/test_bundle.rs`、`tools/oasis7-ci/src/test_bundle_partition.rs` 与 `tools/oasis7-ci/src/test_bundle_planner.rs` |
| Trace refs: `O7-REQ-276baddd-c365-44df-afa4-823165df3475`；[REQ-TST-SLIM-002](test-asset-slimming-and-hardening.prd.md#req-tst-slim-002) | [只读测试线索扫描器、受保护协议回归红线与可选变异消融工作流](#readonly-test-audit-and-protected-regressions) | 将 `check-governance-hygiene-test-audit.py` 严格限定为离线只读线索诊断与可选定向变异消融入口，识别 `Result`/`should_panic`/`proptest`/`insta`/`.unwrap_err()` 合法断言形态，豁免并保护四大线协议往返包及安全/共识/托管/恢复回归 | 测试审计诊断器与协议豁免识别单测：[`scripts/tests/check-governance-hygiene-test-audit.test.py`](../../../scripts/tests/check-governance-hygiene-test-audit.test.py) | 产品适用性：N/A；reason=离线测试资产健康度线索扫描与人工语义硬化辅助工具；scope=`scripts/check-governance-hygiene-test-audit.py` 及测试重构规程。严禁接入 PR CI 阻断门禁 |

## 3. 当前状态、目标状态与差距

| 子系统 | 当前状态（基线 `1b370a8c`） | 目标状态 | 剩余差距与维护边界 |
| --- | --- | --- | --- |
| 成本配置化 LPT 分片与防空跑门禁 | `scripts/ci-ordinary-harness-costs.json` 与 `scripts/ci-formal-process-suites.json` 已独立为纯声明式策略数据；`oasis7-ci` 与分片测试验证不交不漏、feature/target 完整及零空跑 fail-closed | 瘦身合批后仅需刷新 JSON 权重与套件清单即可即时重平衡各分片墙钟耗时，杜绝静默漏跑 | 大规模合并同包集成测试二进制后，需按实测墙钟周期性校准 `ci-ordinary-harness-costs.json` 权重 |
| 只读测试诊断与语义硬化辅助 | `scripts/check-governance-hygiene-test-audit.py` 已上线只读静态线索分类、四大协议包标注与可选局部 `cargo-mutants` 试点驱动，并由单测锁死非阻断定位 | 指导各业务模块有界合并重复重型夹具启动、将脆弱内部状态快照升级为外部不变量与错误路径断言 | 静态扫描仅输出候选复核清单，最终删改决策始终由人工结合领域契约与局部消融结果裁定 |

## 4. 边界、组件结构与设计条款

<a id="lpt-sharding-and-min-case-inventory-guard"></a>
### 4.1 静态成本画像驱动的 LPT 分片器与最小用例防缩水校验

1. **策略数据与分片算法解耦**：
   - `scripts/ci-ordinary-harness-costs.json` 存储各普通测试目标与脚本 Harness 的归一化耗时权重；`scripts/ci-formal-process-suites.json` 存储正式进程级测试套件的包名、测试目标、必需 feature 集及预期最小用例基线。
   - 规划器按权重降序排序后使用确定性贪心最长处理时间优先（LPT，同权重按稳定字典序破平局）将待跑单元分配至 $K$ 个分片桶，满足完备性不变量：
     $$\bigcup_{i=1}^{K} S_i = S_{\text{selected}}, \quad S_i \cap S_j = \emptyset \;\; (\forall i \neq j)$$
2. **执行期防缩水与零空跑守卫**：
   - 测试执行器与产物汇总器（`ci-test-artifacts.py` / `oasis7-ci` bundle 校验）不仅检查命令退出码，还解析每个受管套件实际产出的测试计数：凡出现 `0` 用例运行、实际运行用例数低于清单声明下限、目标二进制未编译或必需 feature 缺失，一律按确定性门禁失败阻断，确保任何测试合并或重命名都必须显式同步清单基线并接受评审。

<a id="readonly-test-audit-and-protected-regressions"></a>
### 4.2 只读测试线索扫描器、受保护协议回归红线与可选变异消融工作流

`scripts/check-governance-hygiene-test-audit.py` 采用“语法降噪过滤 -> 保护域标注 -> 人工复核与可选单变异验证”的三段式只读架构：

1. **合法断言形态识别（抑制假阳性）**：
   - 解析器扫描 `#[test]` / `#[tokio::test]` 函数体时，除标准 `assert*!` 宏外，原生采信以下五类等价契约验证信号：
     - 函数签名为返回 `Result<..., ...>` 并通过 `?` 传播失败；
     - 挂载 `#[should_panic]`（含 `expected = ...` 子串校验）；
     - `proptest!` 属性空间不变量块；
     - `insta::assert_*!` 结构化快照断言；
     - 显式错误分支验证（`.unwrap_err()` / `expect_err(...)` / `matches!(..., Err(...))`）。
2. **受保护协议与高危安全域豁免红线**：
   - 对 `oasis7_proto`、`oasis7_viewer_codec`、`oasis7_formal_protocol`、`oasis7_signer_protocol` 四大跨端/持久化线协议 crate 显式标记 wire-compatibility 保护属性，提示审阅者保留字段默认值、未知枚举变体、黄金字节向量与编解码幂等往返测试。
   - 对共识投票仲裁、签名密钥托管、账本资产守恒与 WAL/快照崩溃恢复路径，重构准则仅允许**合并重复环境初始化夹具（shared setup / table-driven cases）**，严禁削减负面输入与故障注入分支。
3. **可选受控单变异消融试点（On-Demand Ablation Pilot）**：
   - 工具提供显式 `--mutants-pilot`（或等价定向目标参数）按需封装本地 `cargo-mutants --file ...` 调用，仅对本次拟合并瘦身的单个模块文件验证“若把某分支条件取反或删去状态写入，瘦身后的测试集是否必然失败”。
   - 该模式默认关闭、不在任何 CI 工作流中自动运行，亦不输出阻断式合格线，彻底杜绝算力爆炸与机械刷分。

## 5. 验证与回归保护

- **LPT 分片完备性与 bundle 防缩水回归**：[`scripts/tests/ci-formal-process-ordinary-and-harnesses-sharding.test.py`](../../../scripts/tests/ci-formal-process-ordinary-and-harnesses-sharding.test.py) 与 [`tools/oasis7-ci/tests/test_bundle_contracts.rs`](../../../tools/oasis7-ci/tests/test_bundle_contracts.rs) 验证权重表加载、分片无交集全覆盖、空跑阻断与最小用例清单校验。
- **只读测试审计器回归**：[`scripts/tests/check-governance-hygiene-test-audit.test.py`](../../../scripts/tests/check-governance-hygiene-test-audit.test.py) 验证合法断言形态零误报、受保护协议包标注以及 JSON/终端只读报告结构。

## 6. 设计决策与长期风险

| 决策 | 选定方案与依据 | 风险与缓释措施 |
| --- | --- | --- |
| 严禁将静态测试审计器接入 PR CI 阻断门禁 | 静态词法规则无法完备刻画语义断言质量，一旦变成阻断门禁就会迫使开发者添加形式主义无意义断言，反而掩盖真正薄弱的测试 | 由 `min_cases` 与零空跑门禁守住硬底线，由离线线索报告 + Code Review + 局部变异试点驱动高质量瘦身 |
| 普通 Harness 成本画像抽离至独立 JSON 配置 | 将耗时数字留在引擎源码中会触发控制面重编与跨层耦合，独立 JSON 让测试合批后的分片重平衡在单 PR 内清晰可审 | 当某个分片实测墙钟偏离均值超过 30% 时，按最近 CI 工件耗时刷新 `ci-ordinary-harness-costs.json` |
