# 跨层要求追踪产品需求

- 文档 ID：`PRD-ENGINEERING-038`
- 状态：`active`
- 主责：`repository_health_engineer`；产品与各专业域维护者负责本域要求的语义准确性
- 上游：[engineering 主 PRD](../prd.md#PRD-ENGINEERING-037)
- 配对规范与设计：[跨层要求与验证映射](cross-layer-requirements-traceability.design.md)、[交付治理、代码卫生与三层度量系统设计](../workflow/delivery-governance-and-hygiene.design.md)
- 审读基线：`nil-studio/oasis7@1d4ec695883a7d96207d470981c3196302350c27`

## 1. 定位、目标与非目标

### 1.1 目标

在多模块并行演进与高频切片交付下，项目负责人、开发者与 Coding Agent 需要通过**单一、不可变的全局标识符（`O7-REQ-<uuid-v4>`）**，在第一层需求声明（玩家产品 PRD 或工程/专业域 PRD）、第二层系统设计（`*.design.md`）与第三层交付实现（代码、测试、Issue 与 PR）之间双向定位，消除“需求有卡片但无设计落点”“业务切片合入但无上游依据”或“重复发号导致语义分裂”的断链问题。

产品适用性：N/A；reason=本专题定义全仓跨层需求追踪与标识生命周期的工程平台能力，不直接定义游戏玩法规则或外部玩家可见功能；scope=`doc/` 需求声明与引用语法、`scripts/requirement-trace.py` 校验/查询 CLI 及 PR 门禁联动。

### 1.2 非目标

- 不建立独立于 Markdown 与 GitHub Issue/PR 之外的外部需求数据库或手工同步台账。
- 不将 `O7-REQ-*` 存在性等同于功能已实现或体验已验收（设计覆盖与实现完成度仍由双状态卡及真实运行证据独立表达）。
- 不强制纯机械重命名、拼写修正或代码格式化等无需求语义变化的维护动作虚构新的 `O7-REQ-*`。

## 2. 核心用户与使用场景

| 角色 | 典型场景 | 期望可观察结果 |
| --- | --- | --- |
| 产品 / 工程模块负责人 | 新增或实质修改一项跨层要求，或审阅模块覆盖缺口 | 声明唯一 UUIDv4 `Trace ID`，通过只读工具即可反查二层设计承接条款与三层关联 Issue/PR，零孤儿需求 |
| 功能开发者 / Coding Agent | 提交 `Dark` / `Adapter` / `Cutover` 业务切片 PR | 在 PR 可见正文填写 `Trace-Refs`，门禁秒级核验 UUID 格式合法且已在 `doc/` 正式声明，杜绝悬空伪造 ID |
| 仓库治理维护者 | 迁移文档路径、拆分或合并历史要求条款 | 路径或锚点移动保持原 `Trace ID` 不变；重复声明、非法格式或误用示例 ID 在 `doc-governance-check` 阶段即被确定性拦截 |

## 3. 稳定要求与验收条款

<a id="req-gov-trace-001"></a>
### REQ-GOV-TRACE-001：全局唯一要求标识、多层引用解析与确定性门禁契约

Trace refs: O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6；本条款作为[跨层要求与验证映射唯一声明](cross-layer-requirements-traceability.design.md#global-requirement-trace)的第一层工程产品需求视图与状态卡载体（为保持既有全仓引用与测试锚点稳定，全局 ID 唯一声明保留在配对规范 `#global-requirement-trace` 处，本文不重复声明）。

1. **唯一声明与多次引用分离**：每项可独立追踪的稳定要求仅在其主责语义原文处以 `Trace ID: O7-REQ-<uuid-v4>` 声明一次；下游系统设计、验收子条款、Issue 与 PR 统一通过标准引用标签（如 `Trace refs` 或兼容连字符形式 `Trace-Refs`）关联同一 ID；代码与测试文件优先通过二层系统设计链接零侵入派生反查（`reverse --code`），不要求在源码中重复手写追溯注释。
2. **离线确定性树扫描校验**：文档门禁必须对受管 Git 树执行确定性扫描（不读取未跟踪临时文件），硬阻断非法 UUIDv4 格式（`invalid_id`）、同一行多 ID 歧义声明（`ambiguous_declaration`）、跨文件或同文件重复声明（`duplicate_declaration`）以及保留示例 ID 误用（`example_id_used`）。
3. **业务切片 PR 强关联校验**：`Dark`、`Adapter`、`Cutover` 三类业务切片 PR 必须在可见正文中声明至少一个已在 `doc/` 正式声明的 `O7-REQ-*`，禁止使用 `N/A` 或 HTML 注释内占位文本绕过。
4. **有界查询与代码派生反查能力**：仓库须提供本地只读查询、二层设计链接派生的 `reverse --code <path-or-crate>` 代码反查与按需 GitHub Issue/PR 聚合反查 CLI，明确标注分页、权限或网络未覆盖边界。

- 系统设计状态：已覆盖
- 系统设计依据：[跨层追踪与三层度量引擎设计](../workflow/delivery-governance-and-hygiene.design.md#trace-gate-and-three-tier-report)
- 关联追踪规范：[跨层要求与验证映射](cross-layer-requirements-traceability.design.md#global-requirement-trace)
- 实现状态：已验证
- 实现与验证依据：[`scripts/requirement-trace.py`](../../../scripts/requirement-trace.py)、[`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)、[`scripts/tests/requirement-trace.test.py`](../../../scripts/tests/requirement-trace.test.py)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11363` 将非中间业务切片自动关单时的追踪回写检查扩展至 Dark 和 Adapter。全仓现有 389 项唯一声明。原验收基线 `2026-12-24` / `a7a7dc4ed4`（含 PR `#10235` 阻断门禁、PR `#10252` 变体对齐、PR `#10456` 零侵入 `reverse --code` 派生反查、PR `#10549`/`#10587` 二层孤儿 `--strict` 门禁、PR `#10856` 全语料严格门禁常驻 `baseline`、PR `#10882` 标题 `[Slice]` 前缀一致性硬阻断，以及 PR `#10949` 拦截 `[Slice: Bugfix]` `feat` 特性标题借道并收紧 `pr-boundary-override` 元数据校验复核）；环境：Hosted Linux CI（`baseline` 全语料文档治理门禁与 `pr-boundary-gate`）及本地 `requirement-trace.test.py`、`test_check_pr_boundaries_title_slice.py` 与 `check-governance-hygiene-three-tier-report.test.py` 契约单测；验收范围：全仓 387 项 `O7-REQ-*` 唯一声明确定性校验、变体引用解析、业务切片 PR 缺失/伪造 ID 与借道 `Bugfix` 阻断及 `reverse --document|--code` 反查（见 `AC-GOV-TRACE-001`）
- 剩余范围：无（新增跨层需求按常规开发流程声明唯一 `Trace ID`）

<a id="ac-gov-trace-001"></a>
#### AC-GOV-TRACE-001：声明唯一性、变体解析与业务 PR 阻断验收

Trace refs: O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6；对应 [REQ-GOV-TRACE-001](#req-gov-trace-001)。

1. 在任一受管 Markdown 文档注入重复 `Trace ID`、非 v4 UUID 或规范保留的演示示例 UUID 时，`python3 scripts/requirement-trace.py --root . check` 必须返回非零并定位具体文件与行号。
2. PR 模板中常见的引用字段变体（带空格或连字符的 `Trace-Refs` 键值行）及 GitHub Issue/PR 正文中的 `O7-REQ-*` 均被解析为 `reference` 而非重复 `declaration`。
3. `Slice-Type: Dark|Adapter|Cutover` 的 PR 若缺失可见 `Trace-Refs`、填写 `N/A` 或填写未在 `doc/` 声明的 UUID，`scripts/check-pr-boundaries.sh` 必须阻断失败。

## 4. 相邻权威与维护触发

- 语法细节、拆分合并迁移规则：[跨层要求与验证映射](cross-layer-requirements-traceability.design.md)。
- 全仓三层汇总统计报表与门禁策略：[交付治理、代码卫生与三层度量需求](../workflow/delivery-governance-and-hygiene.prd.md#req-gov-trace-002)。
- 产品双状态字段与证据语义：[产品文档内容规范](product-documentation-standard.design.md#feature-design-implementation-status)。
