---
name: systems-thinking
description: Use when a local bug, CI/tooling failure, or design friction shows structural recurrence signals—repeated patches on the same seam, growing blacklist/exemption/special-case stocks, ad-hoc string or positional surgery over structured graphs/schemas, shifting load or risk across fast/delayed feedback loops, or conflicting constraints tempting fragile compromises. Escalates single-loop symptom patching to double-loop structural root-cause mechanisms within minimal-complete-change discipline. Do not use for isolated first-time implementation bugs with clear single-module causes, speculative abstractions without recurrence signals, or as a substitute for independent security/architecture review.
file_names:
    - references/oasis7-system-archetypes.md
---

# systems-thinking

通用规则见 [开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)，切片预算与演进边界见 [切片及熔断规范](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)。

本 Skill 用于在局部排障、工具链维护或架构演进中识别“小修小补正在掩盖系统设计漏洞”的信号，把**单环症状修补**（在既有脆弱结构内加特判、调参数）升级为**双环结构收口**（修正权威事实源、反馈回路与硬性不变量，使整类错误在定义层消失）。本方法不新增通用规范之外的任务准入、审批表单或台账义务。

## 1. 四类结构升级唤醒信号

当局部问题或候选修复方案出现以下任一信号时，暂停直接写特判补丁，先执行第 2 节的四步双环诊断：

1. **同接缝复发触碰（2-Strike Seam Rule）**：同一脚本、模块边界、状态机或工作流接缝近期已修补过 1–2 次，当前方案仍准备在同一位置叠加条件分支、兜底回退，或修补上一次补丁引发的次生故障。
2. **特判与豁免存量累积（Exception Stock Accumulation）**：准备向黑名单、白名单、`skip`/`allow` 豁免表、路径排除列表或过渡 `*_isolation` 开关追加新单例条目，却没有对应的结构派生成员判据或确定性清退条件（有流入无流出的豁免存量会持续侵蚀系统边界）。
3. **跨层表征失配（Representation Mismatch）**：在消费端用裸字符串拼接/剥离、正则匹配、CLI 参数位置切片或手工维护的平行影子列表，去裁剪或改写本由结构化图谱与权威 Schema（如 Cargo 包/目标/特性依赖图、协议状态机、单一配置真源）决定的语义。
4. **快慢反馈环风险转移与两难折中（Shifting the Burden & Constraint Conflict）**：修补方案通过屏蔽错误、盲目拉大超时/重试，或把快速环负载直接甩给延迟反馈环（如从 `pr-fast` 移入低频 `periodic-full` 却未核验下游内存、I/O 与并发槽位上限）来换取表面绿灯；或在两个冲突约束之间写脆弱的硬编码妥协。

## 2. 动手前必答的四步双环追问

1. **分离近因（Proximate Cause）与生成结构（Systemic Generator）**
   - 不停留在“哪一行漏了判断”，追问：**现行职责划分、数据表征或门禁结构为什么允许这一整类错误被合法写出并静默流向下游？**
   - 沿真实数据流逆向追到权威真相源（Source of Truth），定位是否存在双真源漂移、隐式跨层耦合或缺失的规划期/编译期不变量。
2. **核验反馈回路、时间延迟与隐藏假设（Loops, Delays & Evaporating Cloud）**
   - **拦截“转移负担”基模**：凡把校验成本、构建产物或运行负载跨反馈环迁移（快环 ↔ 慢环、前台 ↔ 后台补偿），必须先量化目标环的资源容量上界（RSS 内存、磁盘 I/O、并发槽位与超时余量），并确认快环仍保留低成本的语法/契约显影能力，防止延迟环静默腐化或容量雪崩。
   - **击穿两难冲突的隐藏假设**：遇到“要保 A（如预热速度/低耦合）就必须牺牲 B（如目标完整性/严格校验）”时，显式写出制造冲突的隐藏前提（例如“所有特性与二进制目标必须混在同一扁平命令里传递”），通过拆分构建/职责层级或结构化派生推翻该前提，而非在 A 与 B 之间写特判折中。
3. **沿杠杆点阶梯上移（Escalating Leverage Points）**
   优先用高阶结构机制替代低阶参数修补，能通过定义消解的错误不靠人工记忆与运行时兜底：

   | 杠杆层级 | 典型低阶修补 vs 高阶机制 | 演进稳健性判据 |
   | --- | --- | --- |
   | **低阶：参数与单例特判** | 盲目调大超时/重试、追加单包或单路径黑名单、在字符串层剥离特定参数 | 仅覆盖当前报错样本；新增同类包、目标或并发负载时再次击穿 |
   | **中阶：缓冲预算与前置信息流** | 建立显式并发槽位/内存预算护栏；把慢环才暴露的断裂前移为秒级静态校验或轻量编译检查 | 阻断级联资源雪崩，把数十分钟至跨天的反馈延迟压缩到秒级 |
   | **高阶：结构规则与定义消解** | 从权威图谱/Schema 派生命令与路由；用类型系统、feature 层级锁、单调子集/不相交不变量使非法状态不可表达并 **Fail-Closed** | 整类错误在定义层消失；后续新增模块或拓扑演进自动适配、零特判追加 |

4. **二阶演进扇出推演（Second-Order Evolution Check）**
   - 推演“后续新增一个同类 crate / binary / feature / workflow job 或负载翻倍”时会发生什么：若仍需开发者记得同步第 2 处影子列表，或被迫先提过渡白名单微 PR，说明方案仍停留在症状层，须退回第 3 步收敛单一真源或单调边界不变量。

## 3. 范围收口、三步因果顺序与反模式红线

### 3.1 与最小完整变更对齐

系统性思维的目标是用**更干净的机制消灭重复修补**，而非借机做无边界重构。按 [最小完整变更](../../../doc/engineering/workflow/source-of-truth.md#minimal-complete-change) 与 [设计检查与修复](../../../doc/engineering/workflow/source-of-truth.md#root-cause-design-check) 核对设计契约：设计本身存在漏洞时，先修订受影响的设计文档，再同步落地不变量实现与回归测试；改动范围收敛在支撑该结构不变量所需的最小职责集内。涉及高风险跨模块边界重划时，衔接 [reviewing-architecture-design](../reviewing-architecture-design/SKILL.md)。

### 3.2 结构治理的三步因果顺序与拆单边界

完整结构收口包含三个因果步骤，**默认在同一 PR 内连续完成**（切勿把本可单 PR 原子交付并同步删除旧特判的改动机械拆成多个 PR）：

1. **前置承接与容量止血**：确认或加固目标反馈环的资源上界、并发度与兼容读端，确保切流后不发生 OOM、I/O 争抢或混合版本断裂；
2. **核心不变量与权威派生切流**：落地编译期/规划期/产物层硬锁、从权威 Schema 派生的路由逻辑及快速显影检查；
3. **清退旧特判与过渡存量**：按 [退役收口规则](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md#transitional-code-and-cutover-retirement) 同步删除已替代的单例黑名单、暗态隔离分支与过时口诀，并用反证单测锁定边界（跨模块残留清扫可衔接 [engineering-asset-review](../engineering-asset-review/SKILL.md)）。

是否拆分为多个 PR 严格按 [小而完整的 PR](../../../doc/engineering/workflow/source-of-truth.md#small-complete-pr) 与 [范围变化的处置](../../../doc/engineering/workflow/source-of-truth.md#task-scope-change) 判定：仅当超出单片行数/Crate/架构环硬边界（如 `Cutover <= 600` 行无法同时容纳大规模旧代码拆除）、需先行解除真实下游容量阻塞，或确实触及 `policy_sha` `FIXED_TESTS`/分步生效兼容契约时，才按上述顺序拆为紧邻闭环切片，并在同一任务周期内清退过渡分支。

### 3.3 四条反模式红线

- **空洞整体论（Hollow Holism）**：写长篇抽象系统分析，提交代码却仍是追加一行 `if name == "..."` 或放大 `timeout`；每次结构升级必须指明具体消除了哪一类复发路径，以及由哪条确定性检查守住。
- **无信号的投机抽象（Speculative Over-Engineering）**：对首次出现、成因单一、无演进扇出迹象的普通局部笔误强行引入通用框架或多余间接层。
- **屏蔽报警伪装稳定（Masking Alarms）**：用吞错、放宽有效断言、无依据重试或盲目拉大超时消除红灯，切断系统的真实负反馈信号。
- **只增不减的过渡遗产（Unretired Scaffolding）**：新机制上线后长期保留旧黑名单、双轨暗开关或精确快照锁，形成双真源二次腐化。

## Supporting Files

- `references/oasis7-system-archetypes.md`：仓库真实演进中的四类典型系统基模（转移负担与快慢环失配、结构化图谱上的裸字符串手术、精确快照锁死与微 PR 循环、共享资源池争抢与超时调参陷阱）及提交前 5 问自检表。

## Verification

- **应用本方法交付结构性修复时**：除验证原故障样本恢复外，必须补齐**守住新结构不变量的反证/边界回归**（验证非法配置、越界特判或未授权跨层引用会确定性 Fail-Closed），并运行适用范围的本地门禁（`./scripts/check-pr-boundaries.sh`、`python3 scripts/check-local.py --profile quick --base-ref origin/main` 及受影响模块测试）。
- **修改或扩展本 Skill 时**：保持 `SKILL.md <= 300` 行，运行 `./scripts/lint-skills.sh`、`./scripts/doc-governance-check.sh`、`./scripts/check-pr-boundaries.sh --slice Docs --allowed-crates none`、`python3 scripts/check-local.py --profile quick --base-ref origin/main` 和 `git diff --check`。

## Related methods

- [systematic-debugging](../systematic-debugging/SKILL.md)
- [reviewing-architecture-design](../reviewing-architecture-design/SKILL.md)
- [engineering-asset-review](../engineering-asset-review/SKILL.md)
- [optimizing-ci](../optimizing-ci/SKILL.md)
- [executing-project-tasks](../executing-project-tasks/SKILL.md)
- [verification-before-completion](../verification-before-completion/SKILL.md)

## Known Failure Modes

- 把“最小变更”机械理解为“改动字符数最少”，在同一脆弱接缝连续叠加第 2、第 3 个单例特判或字符串修补，导致变更放大与未知连带断裂。
- 只看见快环耗时下降，未核验被转移负载在慢环或下游共享池的内存/I/O/并发预算，引发延迟环 OOM 或超时雪崩。
- 把“系统性修复”膨胀成无边界大重写，或把本可单 PR 原子交付并同步清理旧开关的改动机械拆成多单。
- 上线新结构机制后遗留旧黑名单、过渡开关或过时文档口诀未清退，造成新旧规则并存干扰后续判断。
