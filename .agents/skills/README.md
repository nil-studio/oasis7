# 开发方法

通用规则见 [开发流程规范](../../doc/engineering/workflow/source-of-truth.md)。以下方法按需要使用，不设固定路由。

先按[任务与变更范围](../../doc/engineering/design.md#task-scoped-engineering-context-design)定位主责规则，再选本页的方法；角色卡提供专业关注点，测试手册和实际检查器拥有命令语义。本页不假定客户端自动加载所有 Skill 或任意规则目录，也不要求为普通修改执行方法对照试验。

- [executing-project-tasks](executing-project-tasks/SKILL.md)
- [parallel-development](parallel-development/SKILL.md)：按独立代码任务组织多个开发会话，管理依赖和整合验收。
- [verification-before-completion](verification-before-completion/SKILL.md)
- [requesting-repo-owned-review](requesting-repo-owned-review/SKILL.md)
- [reviewing-architecture-design](reviewing-architecture-design/SKILL.md)：高风险设计定稿前的职责、事实源、演进扇出与迁移成本审查，及实施异常后的架构复审。
- [engineering-asset-review](engineering-asset-review/SKILL.md)：跨模块或切流后的文档漂移、死代码/过渡残留、测试价值与过程噪音取证、反证及有界归并。
- [systematic-debugging](systematic-debugging/SKILL.md)
- [systems-thinking](systems-thinking/SKILL.md)：出现同接缝反复打补丁、特判/黑名单存量累积、对结构化图谱做裸字符串裁剪或快慢反馈环风险转移信号时，从单环症状修补升级为双环结构不变量收口。
- [evaluating-development-methods](evaluating-development-methods/SKILL.md)：按需比较开发方法与 Skill 改动的效果。
- [optimizing-ci](optimizing-ci/SKILL.md)：通用 CI 诊断与优化入口，按分册管理减少 job 数量与暂停模块下线、收紧按需选测与前置快速失败、单 job 测试分层瘦身与多核并发、编译调优/产物瘦身/缓存配对与预制镜像加速、容量预算与缓存池治理、`timeout-minutes` 棘轮校准及受信基线演进。
