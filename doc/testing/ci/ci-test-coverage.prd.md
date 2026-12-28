# oasis7: 测试覆盖与 CI 扩展

- 对应设计文档: [CI 分级执行共享设计](ci-tiered-execution.design.md#ci-coverage-design)；原同名 design 仅保留兼容入口。
- 可变任务状态与历史: PR、实际 CI 与评审记录（Issue 按需）

审计轮次: 4


## ROUND-002 口径归属（2026-03-05）
- `testing-manual.md` 是当前 `required` / `full` 命令和测试层级矩阵的执行入口；本 PRD 记录覆盖目标与设计决策，不替代手册的权威命令。
- 其它文档（含本 PRD 与 `pre-commit.prd.md`）引用 [`testing-manual.md`](../../../testing-manual.md)，不维护第二份当前命令清单。

## 1. Executive Summary
- Problem Statement: 关键链路（viewer 离线回放、wasmtime、在线联测）若未在 CI 中显式覆盖，容易在特性分支阶段漏检回归。
- Proposed Solution: 由 [`testing-manual.md`](../../../testing-manual.md) 维护当前 required/full 执行矩阵，覆盖 viewer 离线回放与 wasmtime 路径。`egui_kittest` 无 `wgpu` snapshot 降级保留为历史/目标要求；在可运行实现和对应 gate 证据链接前，不计入当前自动化覆盖。
- Success Criteria:
  - SC-1: CI 明确执行 viewer 离线回放联测与 wasmtime 特性测试。
  - SC-2: required/full 清单在 `scripts/ci-tests.sh` 保持统一管理。
  - SC-3: `egui_kittest` 无 `wgpu` snapshot 降级目前是历史/目标口径；只有找到可运行的 snapshot 实现并链接对应 CI/gate 证据后，才可把它列为当前覆盖。
  - SC-4: 文档、任务、验证结果可追溯到同一专题闭环。

<a id="coverage-requirements"></a>
## 2. User Experience & Functionality
- User Personas:
  - CI 维护者：需要可控且可复现的覆盖清单。
  - 开发者：需要稳定的门禁反馈，不被环境抖动误伤。
  - 发布负责人：需要确认发布前已充分验证关键链路。
- User Scenarios & Frequency:
  - PR 门禁：默认执行 required，验证核心路径。
  - 每日全量：执行 full，覆盖重型特性与联测。
  - 历史/目标场景：若未来将 `egui_kittest` snapshot 接入无 `wgpu` runner，降级路径应输出可诊断 skip 原因；当前不作为已接线 CI 的事实描述。
- User Stories:
  - PRD-TESTING-CI-COVER-001: As a CI 维护者, I want key integration paths explicitly covered, so that regressions are visible earlier.
  - PRD-TESTING-CI-COVER-002: As a 开发者, I want viewer offline integration to run headless and stable, so that tests do not depend on external UI resources.
  - PRD-TESTING-CI-COVER-003: As a 发布负责人, I want full-tier feature tests retained, so that release risk is bounded.
- Critical User Flows:
  1. Flow-COVER-001: `生成 snapshot/journal -> 运行 viewer_offline_integration -> 校验协议消息链路`
  2. Flow-COVER-002: `执行 full -> 运行 wasmtime/libp2p/viewer 联测 -> 汇总回归结果`
  3. Flow-COVER-003（历史/目标，未计入当前 CI 覆盖）: `snapshot 测试初始化 wgpu 失败 -> 输出 skip 原因 -> 继续执行其他用例`
- Functional Specification Matrix:
| 功能点 | 字段定义 | 按钮/动作行为 | 状态转换 | 排序/计算规则 | 权限逻辑 |
| --- | --- | --- | --- | --- | --- |
| 离线回放联测 | snapshot/journal 输入、协议输出断言 | 运行 `viewer_offline_integration` | `prepared -> replaying -> passed/failed` | 优先验证 `HelloAck/Snapshot/Event` | CI 自动执行 |
| full 扩展覆盖 | wasmtime/libp2p/viewer_live 特性组合 | 运行当前 full tier；命令见 [`testing-manual.md`](../../../testing-manual.md) | `queued -> running -> passed/failed` | full 在 required 之上追加 | 发布前必须通过 |
| snapshot 降级保护（历史/目标） | 未来 runnable `egui_kittest` 实现的 wgpu 初始化结果、skip 原因 | 仅在实现与 gate 已链接后，初始化失败时记录并跳过快照测试 | `init -> skip/report` 或 `init -> run` | 当前不构成 required/full 的已验证覆盖 | 待对应测试/gate 接线并留存证据后确认 |
- Acceptance Criteria:
  - AC-1: required/full 覆盖清单在文档和脚本一致。
  - AC-2: 离线回放联测可稳定完成并验证关键消息。
  - AC-3: `wasmtime` 路径纳入 CI 覆盖。
  - AC-4（目标；未满足前不得宣称当前已覆盖）: 可运行的 `egui_kittest` snapshot 在无 `wgpu` runner 下可降级并留痕，且文档关联对应实现与 gate 证据。
- Non-Goals:
  - 不做 CI 缓存优化与并行矩阵调优。
  - 不引入 UI 真实渲染端到端依赖。

<a id="local-check-entry-requirement"></a>
### 显式本地检查入口

Trace ID: O7-REQ-83ee480f-007c-446d-a05d-827c51b403e3

产品适用性：N/A；reason=统一开发者本地验证入口与结果含义，不改变玩家功能；scope=本地检查选择、只读执行与结果报告。

开发者需要先获得低成本、范围明确的反馈，再按改动选择受影响检查或正式验收。三种 profile 按用途独立调用，不要求每次依次运行。普通提交的兼容 hook 保持 no-op；本地结果只证明实际执行范围，不代替 PR CI、full 或真实环境验收。

- LOCAL-AC-1：当前入口说明与真实行为一致。文档检查、按包开发反馈、显式 `commit` 诊断、PR required 和 full/真实验收分别说明职责；自动格式化并暂存的修复入口不得成为默认检查。
- LOCAL-AC-2：薄入口显式选择 quick、affected 或 formal，列出实际检查、未执行范围及成功条件。quick 复用固定 baseline，不以完整影响分析为前置；affected 复用现有可信 planner 与 driver，不建立第二套路径规则、case 清单或选测权威；formal 保留 canonical 验收。
- LOCAL-AC-3：输入范围与 profile 相符。quick 如实记录 baseline 读取的工作树与比较基线，不声称完成 dirty 精确选测；affected 最终覆盖 base→HEAD、暂存、未暂存及未跟踪变更，处理重命名、删除和清单/依赖变化；formal 要求干净源码与明确 tier。未支持的输入、缺少必要基线、解析不确定或工具缺失必须诊断，不能静默忽略后报通过；运行中输入变化使相关结果失效。
- LOCAL-AC-4：人读摘要与机器报告来自同一结果，包含适用的 source/base/policy、工作树状态、选择原因、实际命令、pass/fail/skipped、退出/取消、执行数量、日志及未覆盖项。未调用 planner 时明确标记，不伪造计划或 policy。计划存在、命令零退出和测试零匹配分别报告，不合并为有效测试通过。
- LOCAL-AC-5：检查默认不格式化、暂存、checkout、安装工具或改写用户文件；允许的构建/报告输出明确列出。每个交付阶段验证自身完整接线、只读性和失败/零执行边界，保留开发 wrapper 和 canonical 验收的不同证明范围。

先交付能真实执行的 quick 及共同结果/只读底线；再交付可信 affected，先支持干净提交、后补 dirty 精确输入；formal 可在自身前置具备后独立接入。复杂输入适配不阻塞 quick，但缺失能力必须显式拒绝，不能以计划代替执行。最终 LOCAL-AC-1–5 全部适用义务保留在原任务；阶段完成不等于整项验收。

- 系统设计状态：已覆盖
- 系统设计依据：[本地检查设计](ci-tiered-execution.design.md#local-check-entry-design)
- 实现状态：部分实现
- 实现与验证依据：[`scripts/check-local.py`](../../../scripts/check-local.py) 已提供 quick、affected 与 formal 三个 profile 和同源文本/JSON 结果（quick 执行当前 baseline；affected 在可信基线支持快照且所选组全部适配时支持 dirty 输入；formal required 在干净源码上执行已适配的组）；具体操作、已具备能力及限制见[测试手册](../../../testing-manual.md#local-check-entry)
- 剩余范围：formal full 仍仅可 dry-run（dry-run 只能证明规划范围，不计为检查执行），未适配组、平台和缺少证据或环境前提的选择保持阻断；剩余义务与实际验收沿 [#5386](https://github.com/nil-studio/oasis7/issues/5386) 追踪，hosted 十分钟/P95 与周期完整回归仍由 [CI 分级要求](ci-tiered-execution.prd.md#ci-fast-pr-periodic-full)拥有

## 3. AI System Requirements (If Applicable)
- Tool Requirements: 不适用（本任务为测试覆盖治理）。
- Evaluation Strategy: 不适用。

## 4. Technical Specifications
- Architecture Overview: 通过统一测试脚本接入 required/full 覆盖项，把联测输入输出和环境降级策略集中到同一门禁链路。
- Integration Points:
  - `scripts/ci-tests.sh`
  - `.github/workflows/rust.yml`
  - `oasis7_runtime_host::viewer::viewer_demo` / `oasis7_runtime_host::viewer::viewer_server`（`snapshot.json` / `journal.json` 离线归档测试夹具模块；独立 CLI 二进制已于 #10570 退役，`oasis7_chain_runtime` 生产导出已于 #11151 退役）
  - `viewer_offline_integration`
  - `oasis7_viewer` `egui_kittest` snapshot（历史/目标；在关联可运行实现和 gate 证据前不视为当前 CI 覆盖）
- Edge Cases & Error Handling:
  - wasmtime 依赖体积增长：执行耗时上升，需要保留分级策略平衡成本。
  - socket 端口竞争：联测必须使用随机端口与超时保护。
  - 无 `wgpu` 环境：作为目标，未来的可运行 snapshot 测试应输出 skip 原因；当前未证明该路径已接入 gate。
  - skip 覆盖盲区：在有图形能力环境保留一次完整视觉快照校验，须在对应实现与 gate 接线后安排。
- Non-Functional Requirements:
  - NFR-COVER-1: required 门禁持续稳定并保持较低执行开销。
  - NFR-COVER-2: full 门禁覆盖 wasmtime/libp2p/viewer 核心路径。
  - NFR-COVER-3: 降级行为可审计（有明确日志）。
- Security & Privacy: 测试数据来自本地回放产物，不涉及新增敏感信息采集。

## 5. Risks & Roadmap
- Phased Rollout:
  - MVP (T1): 新增离线回放联测并保证稳定退出。
  - v1.1 (T2): CI 增加 wasmtime 特性测试步骤。
  - v2.0 (T3/T4): 文档回写、任务日志收口、snapshot 无 `wgpu` 降级。
- Technical Risks:
  - 风险-1: wasmtime 路径增加执行时长与依赖负担。
  - 风险-2: 联测端口冲突影响稳定性。
  - 风险-3: 若未来接入 snapshot 且无 `wgpu` 环境触发 skip，该环境的视觉覆盖会下降；这是目标接线后的残余风险，不是当前 CI 行为结论。

## 6. Validation & Decision Record
- Test Plan & Traceability:
| PRD-ID | 对应任务 | 测试层级 | 验证方法 | 回归影响范围 |
| --- | --- | --- | --- | --- |
| PRD-TESTING-CI-COVER-001 | T1/T2/T5/T6 | 按 [`testing-manual.md`](../../../testing-manual.md) 当前矩阵 | 对照 required/full 命令与 `scripts/ci-tests.sh` 实际接线 | CI 基础覆盖能力 |
| PRD-TESTING-CI-COVER-002 | T1/T3 | `test_tier_required` | `viewer_offline_integration` 中 required-feature 用例及 required-tier 结果 | viewer 协议链路稳定性 |
| PRD-TESTING-CI-COVER-003 | T2/T4/T8/T9 | `test_tier_full` + `wasmtime` | full-tier wasmtime 用例；`egui_kittest` snapshot 降级仅在 runnable implementation 与 gate 证据链接后验证 | 发布前深度回归保障 |
- Decision Log:
| 决策ID | 选定方案 | 备选方案（否决） | 依据 |
| --- | --- | --- | --- |
| DEC-COVER-001 | 统一脚本维护 required/full 覆盖 | 分散到多脚本维护 | 集中维护可减少漂移。 |
| DEC-COVER-002 | 离线回放使用 headless 协议联测 | 依赖真实 UI 渲染联测 | headless 更稳定且更适合 CI。 |
| DEC-COVER-003 | runnable snapshot 接线后的目标是无 `wgpu` 环境可诊断 skip；当前标注为历史/目标 | 未经实现和 gate 证据便声称已自动 skip | 在可复现实现与当前 CI 证据出现前，保留覆盖边界。 |

## 原文约束点映射（内容保真）
- 原“目标（覆盖补齐 + CI 显式执行 + snapshot 降级）” -> 第 1 章与第 2 章 AC。
- 原“In/Out of Scope” -> 第 2 章 AC 与 Non-Goals。
- 原“接口/数据（输入/输出/CI 清单）” -> 第 4 章 Integration Points 与功能矩阵。
- 原“里程碑 T1~T4” -> 第 5 章 Phased Rollout。
- 原“风险（耗时、端口竞争、skip 覆盖）” -> 第 4 章 Edge Cases + 第 5 章 Risks。
