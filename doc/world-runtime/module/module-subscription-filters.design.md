# oasis7 Runtime：模块订阅过滤器（设计分册）设计

- 产品约束来源：[确定性世界执行 REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)；本专题承接模块过滤的确定性与拒绝边界，不代表整体共识/回放验收完成。
- 对应需求文档: `doc/world-runtime/module/module-subscription-filters.prd.md`
- 当前任务状态与历史变更：GitHub task issue evidence 与 Git history。


Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；上位关联要求：[REQ-DWE-001 同输入确定性事件过滤与提交](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)。

## 1. 设计定位

### 问题与目标

统一模块订阅在事件/动作路由前的过滤表达、匹配语义与拒收边界。

## 2. 设计结构
- 过滤表达层：用 JSON Pointer、等值/非等值、数值比较与正则规则描述订阅条件。
- 路由执行层：在模块调用前执行事件/动作过滤，避免无关模块被触发。
- 校验拒收层：对非法 filters 在 schema/shadow/apply 阶段直接拒绝。
- 回归验证层：覆盖事件过滤、动作过滤、OR 逻辑与数值/正则规则。

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001) | 对相同事件/动作和过滤配置得到相同匹配结果；非法过滤规则在调用模块前拒绝。 | [过滤匹配与拒收边界](#des-filter-001) | `wasm_platform_engineer` / `runtime_engineer`；依赖模块 manifest 校验和版本化输入结构。 | 本专题只承接过滤边界，不覆盖完整共识、finality 与多节点回放验收。 |

## 3. 关键接口 / 入口
- `ModuleSubscription.filters`
- 事件/动作路由过滤入口
- filters schema 校验
- 过滤器回归用例：`crates/oasis7_wasm_router/tests/filter_contract.rs`，覆盖 null/缺失区分、操作符拒收、RFC 6901 转义及普通/预编译事件和动作路由一致性。

<a id="des-filter-001"></a>
## 4. 约束与边界
- 过滤规则必须保持确定性、可回放。
- 过滤失败不得产生额外副作用；直接匹配入口也拒绝任一事件/动作规则集中的非法规则。
- `eq`/`ne` 的显式 `null` 必须保留为操作数；JSON Pointer 转义必须完整校验。
- 不在本专题支持复杂脚本型过滤逻辑。

- Action 订阅的 `action_kinds` 是稳定公开标签：当前全部 92 类现有字符串（含异构子域前缀）须显式固定在类型 owner 的语义 metadata 中；同源派生不得按 Rust 变体名机械转 snake_case 或重编号。
- 动作过滤继续消费公开 `ActionEnvelope` 的原 JSON 结构（含 `id`、`action.type`、`action.data` 及原有 optional 字段语义）。Runtime 内部归一领域命令不成为 filter 输入，不能改变 null/缺失与字段路径。Guest action bytes 与执行阶段由 [SDK wire](../wasm/wasm-sdk.design.md#sdk-wire-owner) 及 [Runtime 执行合同](../design-architecture-and-migration.md#runtime-action-schema-and-execution) 约束。
- 同源标签/序列化切换前锁定原 92 标签、代表合法/非法 filters 与真实旧 .wasm 二进制；候选须实际通过原标签订阅、旧 JSON 路径匹配、Rule Modify 后动作与事件路由。仅生成标签表、编译旧 SDK 或原 fixture roundtrip 不证明真实订阅兼容。

### 受控 Rule 路由的原语义与准入（target）

受控执行复用原 `prepare_subscriptions` / matcher 的唯一语法与实现核；Hot 入口的公开签名、缓存和业务结果保持原合同。动作路由先从完整公开 `ActionEnvelope` 生成一次原 JSON，再选择 invocation；整个 phase 借用该保费 JSON，不逐 manifest 重建，也不从内部领域命令重建字段。可选治理授权和 recipe origin、null/缺失、JSON Pointer 转义及稳定 action kind 均保留。

原 prepare 次序属于可观察拒绝合同：按 subscription 顺序执行 stage 校验、原 filters 解码、event rules、action rules；每条 rule 在 shape 校验后立即编译其 regex。即使 stage/kind 不匹配也先校验非法配置。不得先验证整份 manifest shape 再批编译 regex，使早期坏 regex 被后续坏 shape 覆盖。原固定错误产生点保留完整文本；资源/取消错误保留 typed 首因，不能转成非法规则或普通不匹配。

新增窄 runtime hooks 在真实源扫描、指针操作、等值/数值/组匹配、分配和正则调用前收费；原 derive/parsed filters 语法继续共用，不能手写第二字段表。解析目的图、诊断和临时峰须由同源模型或明确受审闭域在构造前准入，成功后才收口保费 owner。连续 Work/cancel 来自同一 Runtime context，跨 manifest 不重置；provider 调用期间不持 context/RefCell loan。正则的进程边界及原错误文本见[执行器设计](../wasm/wasm-executor.design.md#paid-regex-diagnostics)。现有 bounded matcher 的普通 bool 差分不证明上述错误相位等价。

同源分配模型须覆盖已启用 Serde feature 的实际反序列化分支。`raw_value` 可使 `eq`/`ne` 中的首键 `$serde_json::private::RawValue` 字符串再次解析为 JSON，不能用外层 Value 的节点数与深度代替展开后的工作量、深度和目的图。计量预扫描使用相同版本的解析器，在每层解析前准入临时 scratch，并在读取与递归前扣除连续 Work/depth；它不生成替代路由值，也不提前外显语法错误。原订阅解析仍决定业务错误及其顺序，预扫描只提前传播资源或控制失败。支持的 feature 组合与 scratch 上界须经过现有分配资格检查，不能由布局兼容推断解析分配兼容。

当前锁定 serde_json 1.0.157 的 RawValue 文本验证先于 Value 解析：验证器以独立 Vec<u8> 保存容器帧，不受后续 Value 递归深度上限约束。每层须另付该验证扫描及帧写入工作，并预留 max(8, 3 × 文本字节数) 的帧栈新旧缓冲峰；不能因为 Value 最后在深度 128 拒绝而省略。该费用与字符串解码、数字解析及错误临时峰共同持有至对应解析器销毁；嵌套层沿实际生命周期叠加。依赖升级须重新审读此路径并更新精确版本与生成指纹。

验证须包括早坏 regex/晚坏 shape 及其反向组合、不匹配 stage/kind 的非法配置、null/缺失/pointer/group/UTF-8 regex、完整 JSON 元数据、跨 manifest 连续预算，以及低资源/取消和源 owner 释放后的诊断生命周期。完整 phase 完成全部 invocation 后才解析 Rule 输出和追加决策审计；本专题不授予 actor、执行或提交资格。

## 5. 设计演进计划
- 先固化 filters 结构。
- 再补路由执行与非法配置拒收。
- 最后扩展 OR/数值/正则并固化测试。

## 6. 风险与未证明范围

- 过滤依赖事件/动作的 JSON 结构稳定性；结构变化或配置错误可能导致模块不被调用。配置校验与回归覆盖的风险依据见[对应 PRD 的 Technical Risks](module-subscription-filters.prd.md#technical-risks)。
- [过滤匹配与拒收边界](#des-filter-001)要求非法规则直接拒绝；拒收收紧后仍须重新验证既有模块配置，不能由新增拒收规则推断历史配置兼容。
- [验证映射](#111-验证映射表)只承接过滤合同，不证明完整 sandbox 副作用隔离、共识或跨版本回放。上述未证明范围保留为其他适用设计与验收的边界，不在本专题宣告完成。

## 11. 验证设计与可追溯性

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001) | [过滤匹配与拒收边界](#des-filter-001) | 校验、预编译和直接匹配一致拒绝非法配置；合法 null、缺失路径、转义路径在事件/动作路由中行为一致。 | [filter_contract.rs](../../../crates/oasis7_wasm_router/tests/filter_contract.rs) 的四组回归；对候选版本运行 `env -u RUSTC_WRAPPER cargo test -p oasis7_wasm_router`，覆盖 library 与 integration 层。 | 候选版本的 Cargo 测试结果。 | 不证明完整 sandbox 副作用隔离、共识或跨版本回放；拒收收紧后应重新验证既有模块配置。 |
