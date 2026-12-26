# testing manual 文档入口

## 从这里开始

- 管理隔离测试账号、核对多环境切换与撤权，见[账号后台操作与验收](agent-runtime-self-playtest.manual.md#account-service-multi-environment-validation)。

- 想先判断测试分层、门禁与通用执行顺序：读仓库级 [`testing-manual.md`](../../../testing-manual.md)。
- 想核对发布、RC01–RC10、Network Tiers、S11 或 QA 执行与证据：读 [发布与测试证据分册](testing-manual-release-and-evidence.manual.md)。
- 想执行 S6.5、S8–S10 存储、长稳及分布式技术验证：读 [长稳与分布式技术验证分册](testing-manual-longrun-and-distributed-suites.manual.md)。
- 想执行 S0–S7 基础、核心、Web Viewer 和场景套件：读 [核心与 Viewer 测试套件分册](testing-manual-core-and-viewer-suites.manual.md)。
- 想核对 TCP conformance、本地检查、选择树与 L0–L5：读 [本地验证与测试选择分册](testing-manual-local-and-selection.manual.md)。
- 想核对 CI 实施、选择器、正式分片、缓存、依赖与遥测证据：读 [CI 实施与验证分册](../ci/ci-execution-validation.manual.md)。
- 想采样 Viewer Web 页面、保存截图 / state / console 证据：读 [`web-ui-agent-browser-closure-manual.manual.md`](web-ui-agent-browser-closure-manual.manual.md)。
- 想跑真实本地栈、真实 UI 输入与玩家流程矩阵：读 [`web-ui-playwright-closure-manual.manual.md`](web-ui-playwright-closure-manual.manual.md)。
- 想验证像素世界的原操作归属、授权分页/时效、探索跟随、图形恢复、可访问性、五秒首读、容量与 Web/native 同义：读 [`pixel-world-visualization-validation.manual.md`](pixel-world-visualization-validation.manual.md)。这是验证方法，不是当前通过报告；它细化而不替代外部 Runtime 的 viewer-* 组合场景。
- 想组织受控首局的真人研究：读[首局真人试玩手册](first-session-human-playtest.manual.md)，按同一候选完成筛选、两次会话、主持与提示、原始记录及分项分析；实际执行仍须满足原候选开放条件。
- 想核对双边即时交换的非绑定提议、授权接受、原子效果与恢复：读[合同形成验收手册](agent-mediated-contract-formation-acceptance.manual.md)；这是目标验证方法，不是当前业务通过记录。
- 想核对有限供能服务的部分履行、抵押、费用、修复、争议与显式继受：读[供能服务验收手册](checkpoint-power-service-acceptance.manual.md)，分别核资源守恒、责任范围、原请求恢复和玩家理解；方法存在不表示服务已可用。
- 想核对同一生产目标受阻后的修复、重建与转向：读[生产恢复比较验收手册](production-recovery-comparison-acceptance.manual.md)，按同一前态独立核候选、实际成本、保留价值、目标适配和原请求恢复，区分已实现动作与目标查询能力。
- 想核对成熟贡献到一次有限物流机会的全过程：读[认可与机会验收手册](recognition-opportunity-acceptance.manual.md)，独立核真实交付来源、双人竞争、共享容量、原费用、实际使用、撤权与未知恢复；目标协议、原生夹具和正式入口分别给结论。
- 想核对同候选/窗口的非 levy 资源与治理影响：读[成熟世界经济审计验收手册](mature-world-economic-audit-acceptance.manual.md)，从原规则独立算期初/期末、生产/转移/发行/分发，核缺证、未知 writer、治理未执行及补证恢复；原生夹具与正式消费者分别取证。
- 想核对有限扩展的期限、范围收缩、替代与退出：读[授权生命周期验收手册](governed-extension-lifecycle.manual.md)，独立核授权来源、真实执行入口、原工作结清、模块/生产分账及恢复；静态算例不代签正式执行。
- 想核对已有库存是否形成真实区域用途：读[有限区域贡献手册](mature-world-regional-contribution.manual.md)，从旧成熟历史和合法库存、原运输、接收方实际消费与完成独立核账；到货、用途与首次成长分层，含混合来源、权限、恢复和三入口最小披露反例。
- 想核对工业模拟、有限试点、治理准入及直接消费者：读[工业创建验收手册](industrial-creation-simulation-and-admission.manual.md)，区分静态输入算例和真实隔离、退出、恢复证据。
- 想核对有限许可、版税托管、通知/争议、开放和整数分配：读[许可结算验收手册](industrial-license-and-royalty-settlement.manual.md)，核真实批次、所有资金来源及旧请求恢复。
- 想核对合作前情境声誉的来源、主体/任期、时效和纠错：读[情境声誉验收手册](contextual-reputation-acceptance.manual.md)，不将 native 分数、自由声明或方法存在当作已交付事实。
- 想核对发布、质疑、裁决、撤销事实及声明关系的提交前后果：读[社会动作预览验收手册](social-action-consequence-preview-acceptance.manual.md)，分别核当前来源、声明含义、逐资源质押、受众、真实消费者、陈旧/未知和读取上限。
- 想核对组织与接替岗位的托管返还履历：读[组织/岗位履历验收手册](organization-custody-role-reputation-acceptance.manual.md)，核真实原件、两条返还权限路径、历史任期、当前受众、派生纠错和三入口同义。
- 想核对研究章程的预工作同意、贡献来源、份额与许可交接：读 [R&D 归因及转让验收手册](rd-charter-attribution-and-share-transfer-acceptance.manual.md)，区分历史贡献、使用权、未付权益和已付历史。
- 想核对冲突、地点建设权、损失恢复与软赛季的完整因果：读[冲突与连续性验收手册](chartered-conflict-recovery-and-soft-season-acceptance.manual.md)，独立核授权、持续占有、真实交割、各类损坏的恢复投入、有限收回救济和历史保留；现有战争实现与目标协议分别取证。
- 想核对外部 Runtime 私有上下文未接续后的告知与重规划：读[私有上下文恢复场景](external-agent-runtime-contract-validation.manual.md#adapter-private-context-recovery)，原模型调用、世界操作、当前任务与私有会话分别取证。
- 想在受治理 deployment truth 下只物化一台已擦除 validator host、保持服务 disabled/inactive 并输出 public receipt：先读 blockchain ops authority [`../../p2p/blockchain/public-testnet-governed-bootstrap.runbook.md`](../../p2p/blockchain/public-testnet-governed-bootstrap.runbook.md)，再按 [`public-testnet-fresh-validator-host-bootstrap-2026-07-28.manual.md`](public-testnet-fresh-validator-host-bootstrap-2026-07-28.manual.md) 执行其 narrow subprocedure。
- 想用截图加模型视觉评审替代 routine 人工 review：读 [`model-visual-review-sop-2026-05-29.manual.md`](model-visual-review-sop-2026-05-29.manual.md)，并使用 [`../templates/model-visual-review-card-template.md`](../templates/model-visual-review-card-template.md)。

- 想在单台 ECS 上通过 CI / OSS 自动更新 Preview、保留现有世界并验证 / 恢复：读 [`single-ecs-preview-auto-update.manual.md`](single-ecs-preview-auto-update.manual.md)。
- 想核对不受支持移动请求的安全 canonical 替代候选比较、独立签名确认、执行与跨刷新原件恢复步骤：读 [`safe-canonical-alternative.manual.md`](safe-canonical-alternative.manual.md)。
- 想了解或按场景文件（YAML/JSON）运行核心世界初始化断言框架：读 [场景文件驱动测试框架说明](../../../tools/scenario_test_runner/doc/scenario-test-runner.md)。

## 文档分工

| 需求 | 权威入口 | 不负责的内容 |
| --- | --- | --- |
| 仓库级测试层级、required/full 与通用操作 | `testing-manual.md` | 专项 Web UI 操作步骤 |
| Viewer Web 页面闭环与留证 | `web-ui-agent-browser-closure-manual.manual.md` | launcher 控制面产品动作、public testnet attach 证明 |
| 真实本地栈的 Playwright 玩家流程 | `web-ui-playwright-closure-manual.manual.md` | 通用 agent-browser 页面采样 |
| 像素世界的数据/体验/恢复/质量与逐端验收 | `pixel-world-visualization-validation.manual.md` | 新增通用 CI gate、模拟运行成绩、付费模型或完整发行放行 |
| 受控首局真人研究的招募准备、双会话主持与原始记录 | `first-session-human-playtest.manual.md` | 招募授权、运行成绩、全游戏好玩性与留存证明 |
| 双边 Electricity/Data 合同形成与即时交换 | `agent-mediated-contract-formation-acceptance.manual.md` | 持续服务、争端/继受、现有 native 兼容面或正式入口完成证明 |
| 有限 Electricity 供能服务的检查点与救济 | `checkpoint-power-service-acceptance.manual.md` | 其他服务、通用法院/声誉、实际运行或完整 CR-002 完成证明 |
| 同一生产目标的修复、重建与转向比较 | `production-recovery-comparison-acceptance.manual.md` | 改目标冒充恢复、假设可用的动作、免费资源、全世界不可行或未运行的正式入口证明 |
| 本地交付认可、一次有限物流机会及实际使用 | `recognition-opportunity-acceptance.manual.md` | 自动奖励、通用声誉/资格、可交易权利、普通容量旁路或未执行的正式业务证明 |
| 同候选/窗口的非 levy 资源流与治理影响 | `mature-world-economic-audit-acceptance.manual.md` | 账户或证据缺失补零、跨资源相加、静默修账、局部 green 代签完整长期健康或发行 |
| 有限 recipe 扩展授权的期限、替代与退出 | `governed-extension-lifecycle.manual.md` | 旧批准续权、双活替代、来源丢失或切换 native/no-modules 绕过、静态方法代签实跑 |
| 有限库存供应、实际区域用途与独立继续 | `mature-world-regional-contribution.manual.md` | 模板需求、库存或世界活动代签成长，普通运输改成奖励/治理资格，来源不全补造首次性 |
| 工业创建四阶段的隔离、预算、准入和恢复 | `industrial-creation-simulation-and-admission.manual.md` | Shadow 即模拟、Apply 即准入或未执行的运行证据 |
| 许可范围、有限版税与开放结算 | `industrial-license-and-royalty-settlement.manual.md` | 任意 receipt 计费、外部价值、真实参数平衡或已启用声明 |
| 合同来源的情境声誉与客观复核 | `contextual-reputation-acceptance.manual.md` | 全局评分、资格授予、组织/岗位或完整 CR-003 完成证明 |
| 五种社会动作的提交前后果预览 | `social-action-consequence-preview-acceptance.manual.md` | 声明自动判真、固定机会增益、独立 panel、原结算改写或未执行的入口证据 |
| 组织与接替岗位的托管返还履历咨询 | `organization-custody-role-reputation-acceptance.manual.md` | 一般组织经营、开放岗位、资格评分、原处分重裁或完整 CR-003 证明 |
| 预工作 R&D 归因、固定分配与整槽转让 | `rd-charter-attribution-and-share-transfer-acceptance.manual.md` | 现实知识产权裁判、自动贡献评分、已实现或完整 CR-003 证明 |
| 受区域规则约束的冲突、tenure、恢复与软赛季 | [冲突与连续性验收](chartered-conflict-recovery-and-soft-season-acceptance.manual.md) | native War 或普通物流代签占领/安全提取、免费复原、全局重置或未经实际执行的放行证明 |
| 外部 Runtime 私有上下文告知与可信重规划 | [adapter-private-context-recovery](external-agent-runtime-contract-validation.manual.md#adapter-private-context-recovery) | 私有记忆无损迁移、模型理解、世界成果或一个 driver 代签另一个 |
| 已擦除 validator host 的 no-start 物化 | `doc/p2p/blockchain/public-testnet-governed-bootstrap.runbook.md`，再进入 `public-testnet-fresh-validator-host-bootstrap-2026-07-28.manual.md` | topology 审批、服务启用、网络 readiness 或 release claim |
| 截图的模型视觉评审 | `model-visual-review-sop-2026-05-29.manual.md` | runtime / security / release 放行结论 |
| 不受支持移动请求的安全替代候选确认与原件恢复 | `safe-canonical-alternative.manual.md` | 承诺原途经点路径/定时到达，或由模型/预览隐式代签确认 |
| 场景文件驱动的世界初始化与基础断言 CLI 执行 | [场景文件驱动测试框架说明](../../../tools/scenario_test_runner/doc/scenario-test-runner.md) | Simulator 独立 `scenario-regression` CI 组或长跑性能压测 |

## 规格与追溯

- 已完成的系统测试手册工程化专题三件套已被 `testing-manual.md`、testing 根 PRD 与证据入口吸收并删除；`PRD-TESTING-MANUAL-001..003`、TMAN/DEC 历史映射保留在 `../prd.md`，实现过程从 Git history 与 PR 与实际验证记录追溯。
- `web-ui-agent-browser-closure-manual.prd.md` 与 PR、实际 CI 与评审记录（Issue 按需）分别保留 Web UI 闭环的需求 / 执行真值；对应 `*.manual.md` 承担实际步骤。
- `web-ui-playwright-closure-manual.design.md` 是该手册系列的 historical/shared design companion；真实操作从 `web-ui-playwright-closure-manual.manual.md` 进入。它仍受索引与审计留痕引用，不能当作无引用腐旧文件删除。

## 维护边界

- 新增或调整 operator 手册时，先更新本页的按问题分流；再在 `doc/testing/README.md`、`doc/testing/prd.index.md` 保持子树入口可达。
- 手册不得把 pure local playtest 与 formal public-testnet attach 证明混为一谈；具体边界以对应 runbook 为准。
- 历史设计 companion、PRD 和 project 只有在已被现行真值替代且 focused 引用审计确认无活跃调用时才能退役删除。

- 组织解散、不活跃保护、授权交接及恢复验收：[组织连续性系统验收计划](organization-continuity-system-acceptance.manual.md)（未执行）。
