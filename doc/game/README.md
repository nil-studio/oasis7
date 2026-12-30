# game 文档索引

产品层归属：`game` 是“世界规则与玩法系统”的专业域权威；区域设施的产品组合关系由该模块的 [`受治理的区域能力与扩展`](../product/world-rules-core-gameplay/governed-regional-capabilities-and-extensions.prd.md) 专题承载，不形成并列产品入口。产品总导航见 `doc/product/README.md`。

审计轮次: 12

## 从这里开始
- 想先确认当前产品目标、阶段口径与完成定义：先读 `doc/game/prd.md`。
- 想看当前正在推进什么、谁在阻断、下一步做什么：查看对应 GitHub task issue 的 Project 状态与 evidence comments。
- 想直接按文件名定位某个 gameplay 专题：先读 `doc/game/prd.index.md`。
- 想按问题浏览 gameplay 热点子域：先读 `doc/game/gameplay/README.md`。
- 想快速理解核心玩法骨架：先在 `doc/game/prd.md` 确认活跃基线与路由，再读 `doc/game/gameplay/gameplay-top-level-design.prd.md` 的 bounded 专业合同。
- 想确认工业流水线服务窗口、lease/expiry、hard/soft 迟到与电力连续性：读 `doc/game/gameplay/gameplay-industrial-pipeline-service-window-contract.prd.md`。
- 想确认首局、前 10/30 分钟吸引力与持续游玩合同：先读产品承诺 `doc/product/world-rules-core-gameplay/first-session-and-continuation.prd.md`，再读 `doc/game/gameplay/gameplay-top-level-design.prd.md` 的 early-retention 专业合同；当前 verdict 与复跑边界由对应 PR、实际验证记录和 `doc/testing/evidence/` 的同候选样本确认。
- 想确认“间接控制为什么仍然应该感觉像我在控制，而不是旁观 AI”：先读 `doc/game/gameplay/gameplay-indirect-control-agency-contract.prd.md`。
- 想确认“成熟世界里小玩家/新玩家靠什么继续有独立价值，而不是只能投靠大组织”：先读 `doc/product/world-rules-core-gameplay/mature-world-progression.prd.md`，再下钻 `doc/game/gameplay/gameplay-mature-world-progression-contract.prd.md`；生产受阻时的候选、目标适配与取舍见[同目标恢复比较](gameplay/gameplay-mature-world-progression-contract.prd.md#production-recovery-comparison)，贡献打开有限物流机会的来源、竞争和独立路线见[有界认可与机会政策](gameplay/gameplay-mature-world-progression-contract.prd.md#prd-game-015-recognition-opportunity)。 已有库存怎样通过真实接收方使用形成区域用途，见[有限供应用途政策](gameplay/gameplay-mature-world-progression-contract.prd.md#regional-supply-use-policy-v1)；原交付完成与新增成长分别证明。
- 想确认长期经济审计如何核对非 levy 资源流、关键变化与治理实际影响：读[成熟世界经济审计政策](gameplay/gameplay-mature-world-progression-contract.prd.md#prd-game-015-mature-world-economic-audit)，按同一候选和完整窗口区分已解释、缺证与异常；只读审计不改变世界或代签发行。
- 想确认当前试玩放行与发行口径：先读 `doc/product/player-entry-distribution/access-modes-and-release-readiness.prd.md`；当前执行状态由 Git、PR、实际 CI 记录与同候选 evidence 确认，公开状态只看根 `README.md`。
- 想跟进最近最活跃的经济/运营规则变化：先读 `doc/game/gameplay/gameplay-agent-claim-economy-contract.prd.md`，再按需进入对应 `design`、GitHub Issue / Project 或 `runbook`。
- 想确认工业扩展何时到期、怎样收缩范围及替换授权：读[有限 recipe 授权政策](gameplay/gameplay-industrial-creation-and-cross-region-market-contract.prd.md#governed-recipe-lifecycle-policy-v1)；先结清受影响工作再交接，技术发布、工业准入与创作者许可继续分别核对。
- 想确认制造、紧急保供和组织连续性的首版政策：从 [gameplay 入口](gameplay/README.md)进入各专题的唯一规则版本；配方、配给和处置参数不由 Runtime 或 Viewer 各自定义。
- 想确认受区域规则约束的冲突、战损恢复和软赛季：读[冲突与连续性玩法政策](gameplay/gameplay-chartered-conflict-recovery-and-soft-season-contract.prd.md)，地点建设权沿[原区域制度政策](gameplay/gameplay-regional-charter-tenure-funding-contract.prd.md)取得及处置；战争重启仍受当前主线的独立准入条件约束。

## 入口
- PRD: `doc/game/prd.md`
- 设计总览: `doc/game/design.md`
- 文件级索引: `doc/game/prd.index.md`

## 入口分工
- `README.md` 只作导航，帮助读者选择模块 PRD、文件级索引或少量仍承担专业合同的高频专题。
- `prd.md` 是 game 的活跃玩法基线与路由根入口：它拥有 PRD-ID、专题范围、默认首读路径和当前状态指针；专题详细合同只在各自声明范围内优先。
- GitHub Project task status 与 issue evidence comments 是执行状态、阻断与历史 trace 的唯一可变真值；文档只保留稳定规则、验收和可复跑证据。
- `prd.index.md` 是精确检索索引，适合已经知道专题名或需要完整文件清单时使用，不适合作为第一次进入模块时的首读入口。
- `gameplay/README.md` 是 `gameplay/` 热点子域 landing page，负责把玩法骨架、留存、agency、preview/beta gate 与 economy/claim 按问题分流。
- 高频专题文档继续承担声明范围内的专业合同：`gameplay-top-level-design` 管核心玩法骨架与 `PRD-GAME-012` early-retention 合同，`gameplay-indirect-control-agency-contract` 管间接控制下的 agency 合同，`gameplay-agent-claim-economy-contract` 管近期高频经济规则。首局与持续游玩的产品承诺统一由产品分册承载，当前执行由 Git、PR、实际 CI 记录与对应 evidence 承载。
- `doc/product/world-rules-core-gameplay/mature-world-progression.prd.md` 管 mature-world 小玩家的产品承诺；`gameplay-mature-world-progression-contract.prd.md` 管对应专业玩法合同。

## 活跃阅读面边界
- 当前页只保留 `what / where / next / risk` 所需入口，不再把 `gameplay/` 下近期专题长名单直接平铺在首屏。
- 默认活跃入口保留在 `doc/game/prd.md`、`doc/game/prd.index.md` 与少量仍承担专业合同职责的正式专题。
- runbook、证据、checklist、handoff 与历史执行补充材料继续保留可检索性，但默认从 `prd.index.md` 或具体专题路径按需进入。

## 模块职责
- 维护玩法目标态、核心循环与发布前可玩性口径。
- 汇总 gameplay 主题下的规则、经济、治理、协作与生产闭环专题。
- 承接体验优化、长期在线硬化与发布阻断相关设计追踪。
- 维护稳定的玩法验收、经济/agency/depot 合同和可玩性边界；当前阶段、准入、执行和对外口径由 Git、PR 与实际 CI 记录、产品 PRD、QA evidence 与根 `README.md` 的 claim envelope 共同约束。

## 热点子域导航
- `gameplay/`：先看 `gameplay/README.md`，再按簇进入玩法骨架、留存修复、preview/beta gate、claim economy、长稳治理、agency 合同、mature-world 小玩家承接与可编程区域设施。
- `gameplay/` 正式专题（`PRD` / `design`）：用于已知专题后的精确下钻。
- `gameplay/` 补充材料：runbook、evidence、checklist 与跨角色执行留痕。
- 模块根入口：`README.md`、`prd.md`、`design.md`、`prd.index.md`。

## 高密度提示
- 本页不维护容易漂移的文件数量快照；当前模块库存与热点子目录统一以 `./scripts/doc-inventory-report.sh` 为准。默认入口指向 `gameplay/README.md`，不在模块首页展开 gameplay 长表。
- 需要完整活跃专题清单时，进入 `doc/game/prd.index.md`；需要 runbook、evidence、checklist 或跨角色执行留痕时，再按 `gameplay/` 中的补充文件精确进入。

## 共享约定
- 模块根入口、专题落位与 README/legacy redirect 的共享规则统一以 `doc/engineering/doc-governance/doc-structure-standard.design.md` 为准。
- 玩法行为或体验验收变化时，优先更新 `doc/game/prd.md` 与对应 topic PRD/design/evidence；新增 gameplay 专题或默认首读入口变化时，再同步回写 `doc/game/gameplay/README.md`、`doc/game/prd.index.md` 与本页“从这里开始”。
