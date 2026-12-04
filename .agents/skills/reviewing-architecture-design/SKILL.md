---
name: reviewing-architecture-design
description: Use before finalizing high-risk oasis7 architecture designs, when implementation reveals structural complexity, or during bounded architecture audits. Not for routine local changes.
---

# reviewing-architecture-design

规则与适用范围见[架构方案定稿前与实施中的复杂度审查](../../../doc/engineering/workflow/source-of-truth.md#architecture-design-review)。本方法补充结构性评审，不代替 [requesting-repo-owned-review](../requesting-repo-owned-review/SKILL.md)、安全专项、真实验证或用户决策；不授予调度、写入、付费执行或合入权限。

## 1. 固定真实问题与基线

读取候选设计/Issue/PR、固定 main 与相关源码、实际生产者/消费者、调用与状态流、已采用方案及在途迁移。区分现行行为、设计目标、原估算、实际验证、历史退役路径；不以 Issue 中的数字或生成文件数量证明缺陷。没有独立评审能力时如实标明，不模拟独立角色或批准自身设计。

## 2. 从变更场景推演架构

选择与方案相关的最小代表性变化：新增普通业务操作/事件/实体、修改嵌套字段、增加协议版本或消费者、改变权限/预算、恢复旧原件。逐个沿真实代码路径列出人工维护点、生成点、职责和依赖；估算与实测分开。

| 关注点 | 核查问题 |
| --- | --- |
| 职责与抽象 | 通用存储/传输/事务是否被迫逐一了解业务类型？ |
| 单一事实源 | 同一类型、状态或配置是否有多份人工映射？能否安全派生？ |
| 演进扇出 | 一个普通变化会穿透几个 owner、模块与独立消费者？是业务差异还是机械重复？ |
| 正交维度 | 授权、执行、业务或生命周期是否互相乘积？能否在保留强类型及独立验证下归一？ |
| 正确性与非功能 | 权威、兼容、预算、性能、错误/取消/恢复是否在实际链路成立？ |
| 迁移与退役 | 临时适配器如何切换退出？是否存在重复权威、无限期双写或无消费者抽象？ |

反证必要重复：不同权威、安全验证、历史 ABI oracle、不同业务语义、平台特化可能必须独立；不能凭相似代码、匹配数或 LOC 建单。比较最小现状改动与候选方案的代价、可维护性和风险；优先已有能力，避免新增没有真实需求的通用框架。

## 3. 结论、样板及复审

在原设计或 Issue/PR 写出：候选设计版本、源码 SHA、具体路径/消费者、发现及影响、未证假设、替代方案、责任和退出条件。区分确认阻断、非阻断建议、待补证；阻断问题按通用规范处理，CI 通过不代替设计判定。不为机械流程另造报告。

关键未证假设使用最小真实 producer→consumer 纵向样板，核对正常、拒绝及适用失败/恢复；记录人工/生成改动量、跨层触点和验证成本。样板不足时不能批量扩展相关未证路线。实施中出现同构适配膨胀、反复拆片或设计职责变化时回到受影响决策复审；不阻断无关工作，不强制因无关 main 漂移重审。

## 4. 持续巡检与方法验证

周期抽样只在现有工程资产巡检的预算和权限内执行，按 [engineering-asset-review](../engineering-asset-review/SKILL.md) 取证、反证、去重和有界流转。新发现应有真实受影响路径；已有承接且无新证据保持静默。方法效果回测按 [evaluating-development-methods](../evaluating-development-methods/SKILL.md) 使用当时可得固定输入、非同类样本及低风险负例；已知答案不算独立留出验证。

## Verification

改动本方法运行 `./scripts/lint-skills.sh` 与适用文档检查；方法存在、静态校验或回测通过不等于真实独立设计评审、外部巡检激活或治理收益已验收。
