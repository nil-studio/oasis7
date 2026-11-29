# 可玩性测试与证据

本专题归属 [testing](../README.md)，由 `qa_engineer` 维护，制作人、玩法及 Viewer owner 按证据职责联审。当前测试层级、发布门禁与证据边界仍以 [testing PRD](../prd.md)、[系统测试手册](../../../testing-manual.md)及[产品 claim 边界](../../product/world-rules-core-gameplay/playability-evidence-and-claim-boundaries.prd.md)为准。

## 当前入口

- [可玩性证据 PRD](playability-evidence.prd.md)：需求、字段、评分、缺陷闭环及发布引用。
- [统一专业设计](playability-evidence.design.md)：评分算法、真实试玩启动/会话/结果合同及验证映射。
- [锁定的发布前玩家手册](game-test.prd.md)：实际玩家黑盒流程；不重复评分合同，不变更用户锁定边界。
- [标准体验反馈卡](playability_test_card.md)：唯一评分公式、字段与玩家杠杆证据。
- [工业引导 required-tier 卡组](topics/industrial-onboarding-required-tier-cards-2026-03-15.md)：首产出、停机恢复、首座工厂的复核场景。
- [高优问题闭环模板](templates/high-priority-issue-closure-template.md)、[发布证据包模板](templates/playability-release-evidence-bundle-template.md)与[历史发布证据样例](evidence/playability-release-evidence-bundle-task-game-018-2026-03-10.md)。

## 历史证据边界

2026-03/04 七张单次旧卡已从活跃树移除；原始卡片见[退役前固定版本](https://github.com/nil-studio/oasis7/tree/0008a1da11c154a3ea3abe6c58adb748168f79d6/doc/playability_test_result)。保留原候选、窗口、原始判定和评分；旧版 pass、继续可玩、需观察或阻断标签不得聚合为当前结论，旧卡也不能替代新鲜 L4A/L4B/L5 证据。

实际任务状态和评审记录使用 Git、PR、CI 与按需 Issue；新增单次结果不在专题根目录堆积。需长期留存的证据按候选及窗口归档，长期规则仅维护在所属合同，避免重复权威。变更模板、评分或专题时同步本页与 testing 索引。
