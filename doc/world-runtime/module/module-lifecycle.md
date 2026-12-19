# oasis7 Runtime：模块治理与生命周期（设计分册）

审计轮次: 4

本分册为 `doc/world-runtime/prd.md` 的详细展开。

<a id="module-governance-and-compatibility"></a>
## 模块治理与兼容性（草案）
- **版本与兼容**：`interface_version` 由内核维护；模块声明兼容范围，若不兼容则拒绝加载。
- **治理闭环**：模块变更走 `propose → shadow → approve → apply`，升级/回滚均形成审计事件。
- **沙箱限制**：内存上限、指令燃料（gas）、调用频率、输出/事件大小上限。
- **能力/政策**：模块不能直接 I/O，只能产出 `EffectIntent`，由 capability/policy 决定是否执行。
- **确定性约束**：禁止读取真实时间/随机数；非确定性来源必须通过 receipt 写回事件流。

## 模块注册表与存储（草案）

> 目标：用**内容寻址**与**审计元数据**管理 WASM 模块，支持可回放、可治理的动态装载。

**现有存储布局（兼容示意）**
- `module_registry.json`：模块索引（`module_id/version` → 完整 manifest 与注册记录）；内容哈希不是 manifest 主键。
- `modules/<wasm_hash>.wasm`：WASM 工件（只读、内容地址）
- `modules/<wasm_hash>.meta.json`：旧版单 manifest 元信息；不能表示共享 H 的多个不同 manifest。新保存/Observer 合同见[共享内容与退休闭包](#module-retirement-and-shared-content)，此旧布局不再是新实现应复制的完整方案。

**module_registry.json（示意结构）**
```
{
  "version": 1,
  "updated_at": 123,
  "records": [
    {
      "wasm_hash": "...",
      "module_id": "m.weather",
      "name": "Weather",
      "version": "0.1.0",
      "interface_version": "wasm-1",
      "kind": "Reducer",
      "registered_at": 120,
      "registered_by": "agent:alpha",
      "audit_ref": "event:1234"
    }
  ]
}
```

**modules/<wasm_hash>.meta.json（示意结构）**
```
{
  "module_id": "m.weather",
  "name": "Weather",
  "version": "0.1.0",
  "interface_version": "wasm-1",
  "kind": "Reducer",
  "wasm_hash": "...",
  "exports": ["reduce"],
  "subscriptions": ["WorldEvent/WeatherTick"],
  "required_caps": ["cap.weather.query"],
  "limits": { "max_mem_bytes": 1048576, "max_gas": 100000, "max_call_rate": 1 }
}
```

**ModuleRecord（索引条目）**
```rust
struct ModuleRecord {
    wasm_hash: String,
    module_id: String,
    name: String,
    version: String,
    interface_version: String,
    kind: ModuleKind,
    registered_at: i64,
    registered_by: String,   // agent_id / system
    audit_ref: String,       // 对应 RegisterModule 事件 id
}
```

**加载/缓存策略**
- **按哈希装载**：模块加载必须提供 `wasm_hash`，不允许同名替换。
- **LRU 缓存**：内存中缓存已编译模块（带 `max_cached_modules` 上限）。
- **冷启动**：按需从 `modules/` 读取工件；找不到则拒绝加载并记录事件。

## 模块注册 Happy Path（草案）

```
ArtifactWrite(wasm_hash) 
  -> ProposeModuleChangeSet(register+activate)
    -> ShadowReport(pass)
      -> Approve
        -> Apply
          -> RegisterModule event
          -> ActivateModule event
          -> module_registry.json 更新
```

## 模块注册 Failure Path（草案）

```
ArtifactWrite(wasm_hash)
  -> ProposeModuleChangeSet(register+activate)
    -> ShadowReport(failed)
      -> Reject
        -> 无 Apply（不写入模块事件/注册表）
```

```
ArtifactWrite(wasm_hash)
  -> ProposeModuleChangeSet(register+activate)
    -> ShadowReport(pass)
      -> Approve
        -> Apply
          -> ModuleCallFailed(reject_reason)
          -> 无 Register/Activate（不更新注册表）
```

## 模块治理流程接入（草案）

**流程（概要）**
1. Agent 编译模块 → 计算 `wasm_hash` → 将工件写入 `modules/<wasm_hash>.wasm`。
2. 生成 `ModuleManifest` 与变更计划（Register/Activate/Upgrade）。
3. `propose → shadow → approve → apply`：治理闭环审查模块变更。
4. `apply` 成功后写入 `RegisterModule/ActivateModule/UpgradeModule` 事件，并更新模块注册表。

**Shadow 校验（示意）**
- 工件存在性与哈希一致性校验（`wasm_hash`）。
- 接口版本与 ABI 兼容性校验（`interface_version`）。
- `required_caps` 与 `Policy` 规则校验。
- `limits` 合法性校验（不超过系统上限）。

**Apply 行为（示意）**
- 生成模块生命周期事件并追加到事件流。
- 更新 `module_registry.json` 与内存缓存索引。
- 若任何校验失败，拒绝 apply 并记录 `ModuleCallFailed`（带拒绝原因）。

**ModuleChangeSet（示意）**
```rust
struct ModuleChangeSet {
    register: Vec<ModuleManifest>,
    activate: Vec<ModuleActivation>,
    deactivate: Vec<ModuleDeactivation>,
    upgrade: Vec<ModuleUpgrade>,
}

struct ModuleActivation { module_id: String, version: String }
struct ModuleDeactivation { module_id: String, reason: String }
struct ModuleUpgrade { module_id: String, from_version: String, to_version: String, wasm_hash: String }
```

**Apply 事件序列（示意）**
1. `RegisterModule`（若有 register）
2. `UpgradeModule`（若有 upgrade）
3. `ActivateModule`（若有 activate）
4. `DeactivateModule`（若有 deactivate）
> 顺序固定以保证回放确定性；同类事件按 `module_id` 字典序处理。

**ModuleChangeSet 应用算法（当前 governed proposal 路径）**
```
fn apply_governed_proposal(changes: ModuleChangeSet) -> Result<()> {
  let mut prepared = PreparedGovernanceProposalApply::against(&world);
  prepared.validate_changes(changes)?;
  prepared.shadow_check(changes)?;

  // 1) register
  for m in sort_by_module_id(changes.register) {
    prepared.write_event(RegisterModule { ..m });
    prepared.registry.insert(m);
  }

  // 2) upgrade
  for u in sort_by_module_id(changes.upgrade) {
    prepared.write_event(UpgradeModule { ..u });
    prepared.registry.update(u);
  }

  // 3) activate
  for a in sort_by_module_id(changes.activate) {
    prepared.write_event(ActivateModule { ..a });
    prepared.registry.activate(a);
  }

  // 4) deactivate
  for d in sort_by_module_id(changes.deactivate) {
    prepared.write_event(DeactivateModule { ..d });
    prepared.registry.deactivate(d);
  }

  prepared.prepare_manifest_governance_journal_and_consensus()?;
  prepared.install_infallible(&mut world); // one publication seam
  Ok(())
}
```

当前 typed prepared publication 覆盖 governed proposal apply：在 immutable base 上预演 registry、artifact、tick schedule、prepared-subscription cache invalidation、manifest、proposal status、event id/era、bounded journal/backpressure 与最终 tick consensus；排序后的 lifecycle events 之后固定追加 `ManifestUpdated`、`Governance::Applied`，全部成功后才通过单一不可失败 seam 安装。

任一预演或 post-prepare failure 都不发布中间态，register/upgrade/activate/deactivate 的 authority-drift 回归与混合成功批次的连续 event、registry/active、Tick schedule、manifest/governance 顺序及最终 consensus 回归共同约束该合同。

它不等同于完整 lifecycle transaction；非 proposal 入口、persisted instance state 对齐、恢复/回放、durable external effect 与 receipt/outbox 仍是 `partial` / `target`。

**ModuleChangeSet 校验规则（示意）**
- `module_id` 在 `register/activate/deactivate/upgrade` 内不得重复冲突。
- `register` 与 `upgrade` 不能同时针对同一 `module_id`。
- `activate` 与 `deactivate` 若同时出现，按顺序执行，但必须显式声明（避免隐式切换）。
- 此处 `ModuleChangeSet.upgrade` 是全局版本注册/激活操作，`from_version` 校验当前全局激活版本；`to_version` 必须单调递增。对持久实例执行正常 upgrade 时，仅将“目标必须首次注册”和“源版本取全局 active”分别替换为注册复用与实例源版本判断；其余既有版本合法性约束保留，见[实例迁移](#instance-upgrade-version-reuse)。
- `register` 后默认不自动激活，需显式 `activate`（保证可审计变更意图）。
- 所有变更均需通过 shadow 校验（hash/ABI/limits/caps）。

## ModuleChangeSet 在 Manifest/Patch 中的编码（草案）

**Manifest 扩展**
```rust
struct Manifest {
    reducers: Vec<ReducerSpec>,
    modules: Vec<ModuleManifest>,
    module_changes: Option<ModuleChangeSet>,
    effects: Vec<EffectSpec>,
    caps: Vec<CapabilityGrant>,
    policies: Vec<PolicyRule>,
    routing: RoutingSpec,
    defaults: Defaults,
}
```

**Patch 路径约定（示意）**
- `/modules`：替换模块清单（`set`）
- `/module_changes`：提交模块变更计划（`set`）

**Patch 示例（注册 + 激活）**
```
{
  "base_manifest_hash": "...",
  "ops": [
    { "op": "set", "path": "/modules", "value": [ ... ] },
    { "op": "set", "path": "/module_changes", "value": {
        "register": [ { "module_id": "m.weather", "version": "0.1.0", ... } ],
        "activate": [ { "module_id": "m.weather", "version": "0.1.0" } ],
        "deactivate": [],
        "upgrade": []
    } }
  ]
}
```

**Patch 示例（升级）**
```
{
  "ops": [
    { "op": "set", "path": "/modules", "value": [ ... ] },
    { "op": "set", "path": "/module_changes", "value": {
        "register": [],
        "activate": [],
        "deactivate": [],
        "upgrade": [
          { "module_id": "m.weather", "from_version": "0.1.0", "to_version": "0.2.0", "wasm_hash": "..." }
        ]
    } }
  ]
}
```

## ModuleChangeSet 生命周期（草案）

**提案阶段**
- `module_changes` 仅存在于提案的 manifest 中，用于描述预期模块变更。
- Shadow 阶段完成校验后生成 `ShadowReport`（包含错误/警告/通过项）。

**Apply 阶段**
- apply 时按事件序列写入生命周期事件，并更新注册表索引。
- apply 完成后，活动 manifest 中的 `module_changes` 应清空为 `null`（避免重复应用）。

**回放阶段**
- 注册表由事件流重建；`module_changes` 仅用于审计历史，不作为运行时指令。

## 多补丁冲突处理（草案）

> 目标：在 merge/patch 叠加时，确保模块变更的确定性与可审计性。

**冲突判定**
- 同一 `module_id` 在不同 patch 中出现 `register/upgrade/activate/deactivate` 任一重叠，即视为冲突。
- `register` 与 `upgrade` 对同一 `module_id` 视为硬冲突，必须人工选择。
- `activate` 与 `deactivate` 对同一 `module_id` 视为软冲突，允许选择保留其一。
- `upgrade` 的 `from_version` 不一致视为冲突。

**合并策略**
- 默认 **拒绝自动合并**，返回 `PatchMergeResult.conflicts` 供治理人工裁决。
- 若治理提供显式决策（保留 patch A 或 B），则按决策应用并记录审计事件。
- 合并后的 `ModuleChangeSet` 需重新通过 shadow 校验。

> V1 约定：治理“补丁”采用**完整 manifest 替换**语义（shadow 仅计算候选 manifest 哈希）。

## Manifest 版本与迁移策略（草案）

- `manifest_version`：每份 manifest 显式携带版本号（如 `v1` / `v2`）。
- **向后兼容**：新字段默认值由加载器填充（如 `module_changes = None`）。
- **向前拒绝**：内核遇到高于自身支持的版本时拒绝加载并记录审计事件。
- **迁移路径**：提供 `migrate_manifest(from, to)` 辅助函数；迁移需可确定性重放。
- **Patch 约束**：`ManifestPatch` 必须基于同一 `base_manifest_hash`，跨版本 patch 直接拒绝。

**加载/恢复流程（示意）**
```
load_manifest()
  -> if version == supported: use
  -> else if version < supported: migrate_manifest(version, supported) -> new_manifest
  -> else: reject + audit
```

**base_manifest_hash 行为**
- 迁移后生成新的 `manifest_hash`，用于后续 patch 基线。
- 迁移前后的哈希需记录在审计事件中，保证可追溯。

**迁移审计事件（草案）**
```
ManifestMigrated {
  from_version,
  to_version,
  from_hash,
  to_hash,
  reason,
}
```

<a id="module-instance-transaction-and-upgrade-contract"></a>
## 稳定实例、交易与升级合同

- 活动模块以持久 `instance_id` 区分，同一 module artifact 可在不同 owner/target 下形成独立实例；确定性执行使用稳定实例顺序。
- `ModuleInstallTarget` 只允许 `SelfAgent` 与
  `LocationInfrastructure { location_id }`。target-aware install 及其
  finality 变体携带该字段；legacy install 归一化为 `SelfAgent`。location
  目标必须非空、存在且与 installer 当前 location 一致，失败路径不写状态。
- action、`ModuleInstalled` domain event、pending/release 状态与 installed
  instance 都持久化 `install_target`；历史缺失字段以 `SelfAgent` 为 serde
  默认值。snapshot/replay 不重新选择目标，基础设施实例继续使用已记录的
  infrastructure tick origin。
- deploy/register、install、activate、deactivate、upgrade、list/bid/purchase/delist/destroy 均通过 validated action -> domain event -> state apply 进入权威状态并可重放，不允许直接改 registry 或 instance cache。
- upgrade 保持 module identity，校验 owner、interface version、required exports、subscriptions、capability slots 与 limits；不兼容升级被拒绝且不产生部分事件。
- artifact 市场只允许当前 owner 上架、下架或销毁；结算时校验正价格、价格资源类型与余额，成交后转移 ownership 并清理相关 offer/bid。active instance 仍引用 artifact 时拒绝销毁。
- 费用事件只在成功动作路径产生；旧事件新增字段使用明确兼容默认值，replay 不重新撮合、不重新报价，也不把历史订单视为保证成交。

<a id="module-retirement-and-shared-content"></a>
## 退休、共享内容与持久消费者的一致设计

本节承接 [runtime 保存与恢复合同](../prd.md#module-store-persistence-and-recovery-contract)，补齐 #4417 的退休、升级与共享内容分项。基准 `5e930face77dd284bbba6186fd997e7e63fa9164` 仍在退休时移除 bytes、在保存/恢复时遍历全部 registry；`ModuleStore` 仍只按 H 写 metadata，Observer 逐条比较完整 manifest。这些是待修的不同路径，不从本文推导为已经可用，也不重做已有 direct/trusted command 隔离设计。

### 退休事实与恢复所需材料

1. 退休准入保持 owner、费用、reason、active instance 和 legacy active 引用检查。销毁后的运行状态移除当前 artifact membership/执行 bytes，并按现行合同清理 cache；registry 历史、实例身份和 schedules 保留。恢复不得因历史 registry 尚在就重新启用该模块。
2. 目标持久表示必须保留可验证、绑定该 artifact 和已接受销毁事件的退休事实。writer 与 snapshot/CAS 使用同一判定，将“已退休的历史引用”与“仍需执行的引用”区分。只有前者可以缺当前执行 bytes；仅凭 owner 不存在、bytes map 为空、文件缺失或可变缓存不能推断退休。旧的单条 raw destroyed event 保持 state-only 兼容行为；合法动作退休必须另有下文定义的 journaled fact，不能只增加 snapshot 字段而遗漏 journal writer/replay reader。
3. 在发布可确认的生命周期结果前，候选的 registry、退休事实、可执行 bytes、实例引用和持久闭包必须能由受支持 reader 一致重建；失败则不发布这一成功转换。canonical CAS 不能只序列化成功就接受不可重建的候选。已经持久提交或提交结果未知时，沿既有 generation/commit 核对恢复，不能倒写未提交或删掉旧事实。
4. 保留窗口内的旧 snapshot、历史版本执行及受支持 replay 仍需的工件属于历史闭包，不能与当前执行 bytes 一同 GC；具体存储保留仍由[存储治理](../runtime/runtime-storage-footprint-governance.prd.md)拥有。当前不存在受支持的退休持久表示时，实施必须先补其 reader/writer 与明确兼容策略，不能通过全局忽略 missing bytes 放行。

<a id="module-artifact-retirement-journal"></a>
#### 可重放的动作退休记录（目标）

目标新增版本化 journal 记录 `ModuleArtifactRetirementCommitted`，用于重建成功动作的 sidecar 退休；名称及以下格式义务均为待实现设计，当前 `ModuleArtifactDestroyed` 不能单独承担这一含义。

- 记录至少携带格式版本、`wasm_hash`、该 artifact 本轮合法发布的事件引用和本次 `ModuleArtifactDestroyed` 的事件引用。事件引用使用所属 journal/提交内的既有稳定身份，完整记录受同一持久提交绑定；H 不能单独区分退休后再次发布的生命周期。
- 通过既有 owner、active 引用、费用及 reason 准入后，动作路径在同一 prepared publication 中按固定顺序准备 destroyed event 和退休记录，并将两者、原有业务状态、artifact membership/bytes 的移除与 cache 失效作为一个提交单元。journal/consensus/持久闭包任一步准备失败，均不发布半个单元；不得先宣告销毁成功，再异步补退休记录。退休记录不额外扣费，也不产生第二次玩家业务回执。
- `replay_from` 从已验证 checkpoint 按已提交 journal 顺序读取整个单元：核对发布引用、本次销毁事件及 H 一致后，重建退休事实并移除该生命周期的当前 membership/执行 bytes，执行既有 cache 失效，保留 registry 历史和实例。它不重新运行动作、当前 owner/报价准入或收费；同一记录重复恢复保持幂等，较旧生命周期的记录不能删除后来显式重新发布的 H。
- 销毁后 checkpoint 必须包含已验证的退休事实及其绑定，供 `World::from_snapshot`、目录 reader 与 canonical CAS 在不依赖较新缓存的情况下恢复。销毁前 checkpoint 则保留当时的工件闭包，由成功动作的完整 journal tail 重建同一退休结果；两个入口必须与直接捕获销毁后状态等价，不能互相替代验收。
- 新格式的 reader 只接受完整、相互匹配的已提交单元。未提交或截断 tail、错事件引用/生命周期、冲突重复和未知格式不能产生已退休状态；对声称完整的新格式恢复应明确拒绝。旧格式中的单条 raw destroyed event 仍按原 state-only 合同解释，不凭其存在升级为新格式的动作退休事实，也不以“兼容”忽略未退休 missing bytes。

退休判定属于所捕获版本的生命周期状态，不是对 H 的永久全局黑名单。后续显式、合法的同 hash 重新发布仍遵守现有准入与收费，只有新的已提交生命周期转换才能改变当前可用性；不能借缓存或旧 registry 自动复活，也不能重写退休前后已经固定的历史 snapshot。

### 两种身份与共享 bytes

`wasm_hash=H` 标识一份内容；registry 的 `module_id/version` 及完整 manifest 标识一条不可覆盖的注册记录。两个 manifest 可以指向 H，不能把两个 manifest 当成同一对象。一次捕获的 immutable generation 固定完整 registry/manifest 集及 H 的内容引用，读取顺序不影响恢复结果。

新 writer 以 generation 内受哈希绑定的完整 registry manifest 为元数据真值，WASM bytes 继续按 H 去重；若需要独立 metadata 文件，则按完整 manifest 的内容摘要引用并绑定到同一 generation，不能继续用单个 H 槽覆盖多个 manifest。不能从 module/version 裸字符串拼出未校验路径。新格式必须有明确识别方式；旧格式仍走其既有精确校验，不将不兼容目录静默当新格式读取。

Observer 和普通 reader 先核对所选 generation、全部 manifest 身份与其内容引用，再按同一退休判定取得必需 bytes。inline bytes 只改变取材位置，不绕过元数据/内容校验；all-inactive 也不能省略历史 registry。合法退休只放宽对应历史工件的当前 bytes 要求，不放宽活跃或未退休工件的 hash、identity、权限/兼容检查。Observer 保持只读、no-follow 与现有预算，不能现场补 meta、覆盖源目录或借较新 cache 修补旧 checkpoint。

<a id="instance-upgrade-version-reuse"></a>
### 实例升级与注册复用

正常实例 upgrade 分开准备“确保目标版本已合法注册”和“迁移该实例”。前者在目标不存在时复用现有注册准入；已存在时比较完整 manifest，一致才复用、不重复注册，不一致拒绝。后者从目标实例 ID 读取其当前 module/version/hash、owner、target、state 及兼容要求，`from_version` 与该实例匹配；A 改变全局 active 不能让仍在 v1 的 B 变成错误源版本。

既有目标版本合法性及 owner/artifact/冻结/interface/export/subscription/capability/limits/finality 校验不因复用省略，目标等于本实例当前版本仍拒绝；正常 upgrade 的版本约束以实例源版本判断，rollback 保持独立入口，不新增版本排序算法。`activate` 对全局视图的作用仍受既有规则约束，不能偷偷迁移其他实例。目标注册（若需要）、该实例升级、费用、既有调度变更和业务事件通过现有 prepared publication 一起提交。任何失败不留下半注册、半迁移或升级扣费；已有 proposal/shadow/approval 与 failure audit 的边界保留。

成功结果保留原实例 ID、owner、target 和独立 state，以真实 upgrade 事件记录新版本绑定。不得改用 rollback 审计、额外冻结正常 v1，或通过 install 新实例冒充迁移。snapshot/replay 保留 A/B 各自绑定；恢复后 B 仍可升级到同一 v2。通用 schema 迁移与完整 SR2 交易目标保持下文的独立范围。

<a id="gameplay-mode-key-design"></a>
### Gameplay mode key 的单一派生

承接 [mode 判等合同](../prd.md#gameplay-mode-identity-contract)：在 Gameplay layer 共用 `mode.trim()` 派生逻辑，给 manifest 去重、变更后 `(mode, kind)` 槽检查及 readiness 两边的 mode 比较使用。保留原始 manifest 和其哈希，不在 register/load 时原地修剪字段；查询返回的规范 mode 与原 manifest 展示内容应区分。snapshot/replay 重建同一派生视图；冲突不得以排序后取首项来隐藏。此接线修正不增加新的 wire identity、字符归一化或原始 manifest 迁移。

<a id="module-lifecycle-recovery-validation"></a>
### 独立验证与兼容边界

以下为待执行回归，优先扩展现有 `runtime/tests/persistence.rs`、`runtime/tests/module_action_loop_release_controls_tests.rs`、Observer load 与 chain runtime recovery tests；存在这些测试文件不表示本矩阵已通过。

| 场景 | 输入与检查 | 必须保留的负例/边界 |
| --- | --- | --- |
| 退休后 snapshot | 正常安装 inactive A，并保留 B 的 bytes；合法销毁 A 后直接 snapshot/from_snapshot，历史 A 可查、不可执行、B 正常。 | active 引用销毁拒绝；未退休缺 bytes 拒绝；空 registry fixture 不代签。 |
| 退休后目录与 CAS | 对同一销毁后状态分别 save/load、提交 canonical CAS 后 restart；核对 registry、退休事实、身份/状态及可继续操作的 B。 | 不用销毁前 baseline+tail 或较新 cache 代替；失败准备零部分发布。 |
| 退休前 checkpoint + 成功动作 tail | 安装 inactive A/B 后捕获 checkpoint；合法销毁 A，保存包含 destroyed event 与绑定退休记录的完整提交 tail；新 World 从 checkpoint 经 `replay_from` 恢复，再做 snapshot/from_snapshot、目录与 CAS restart，与直接销毁后状态比较。 | A 历史可查且不可执行，B 正常；费用只出现一次。缺失/截断单元、错发布或销毁引用、冲突重复、未知格式拒绝；同一记录重复恢复及同 H 后续发布不得误删新生命周期。 |
| 原始销毁兼容 | 通过原 raw destroy event 路径重放并比较 sidecar。 | 保留该入口既有 state-only 行为，不擅自删除持久 bytes 或把事件存在等同合法退休事实。 |
| 同 H 后续重新发布 | 捕获退休后的旧 snapshot，再显式合法重新发布同 H 并捕获新 snapshot；分别独立恢复并继续运行。 | 旧 snapshot 的退休状态不被新 cache/registry 改写；只有新已提交生命周期允许当前工件重新可用。 |
| 多实例正常升级 | A/B 在 v1，A 升 v2，snapshot/replay 后 B 再升同 v2，保留各自 ID/owner/target/state 及一次升级费。 | 同实例相同版本、不同 manifest、错 owner/from、冻结、不兼容、无效 finality 拒绝；无 rollback 事件或额外冻结。 |
| 共享 H 的 Observer | 同模块两版本、不同模块分别共享 H；经标准 writer 保存再走真实 Observer，单 active/全 inactive，支持的 inline/non-inline 分别覆盖。 | 错 manifest/hash、坏 bytes、损坏或不支持旧格式拒绝；源目录无新增或改写。 |
| mode 一致性 | 单条 ` sandbox ` 可被 canonical 查询发现；同 manifest 重复与同 kind 跨 manifest 冲突拒绝；不同 kind 覆盖合法，恢复后结果相同。 | 所有生命周期入口一致；raw manifest/hash 不变；不增加大小写归一化。 |

<a id="revoked-grant-discovery"></a>
### 撤销历史与当前能力目录

目录遵守 [WASM capability 合同](../wasm/wasm-open-institution-extension-contract.md#wasm-capability-permission-kernel-boundary)，保留持久 grant 历史，由已验证的当前 authority/revocation 状态排除明确 revoked/superseded 的条目，再投影其余有效声明与授权。合法撤销 A 不应阻断独立有效 B；损坏签名、错误 authority/proof 或不可解释冲突仍拒绝，不能改成吞掉所有验证错误。执行时仍重验 live revocation，旧目录不能重新授权 A。

针对 #4502，待执行回归必须先成功注册 A/B，再合法撤销 A，然后真实调用目录派生及 B 的调用上下文生成：A 不可发现/执行，B 仍可发现；受支持 snapshot round-trip 和 journal replay 后同义。先撤销 A 再尝试注册 A 的 fixture 不覆盖此场景。该投影修复不等于生产 Agent E2E、command 实例隔离或全体能力迁移验收。

文档 PR 只证明这些设计边界已写明；退休 P1 先行，其余分项可独立实现验收。旧格式有缺失或不可证明退休事实时，应明确拒绝或采用另有验证的迁移，不把“缺 bytes”当成默认兼容值。

## SR2 目标合同：运行时生命周期的十二视图

本节 owner 为 runtime_engineer；审读基线为 `9c41d57b4436f71f0cf9b481043d882cfdc551ed`，2026-09-26 文档作者审读；独立 review 尚未完成。原文的当前义务和草案资格保持有效。以下为实际目标设计，未实现，不修改当前 wasm-1、市场规则、费率或上述 governed proposal prepared seam 的 partial 边界。本次文档变更采纳的是目标文档合同，不是运行能力或 proof 状态。

## 1. 问题、目标与非目标
跨版本 pending、迁移与外部效果必须共享 canonical authority，避免本地 accepted、加载成功或 provider ACK 被误算成世界效果。目标是可验证的一次成功执行与确定恢复；不承诺 provider 本身 exactly-once，也不把 manifest FORMAT migration 当作状态迁移。

## 2. 上游约束与相关角色
产品拥有 pending/服务等级语义；P2P 拥有 canonical branch、证书算法和 finality；WASM 拥有字段编码、迁移 ABI；QA 拥有组合验收；runtime 拥有决策、事务与 replay。

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [保存/实例合同](../prd.md#module-store-persistence-and-recovery-contract) | 退休可恢复、多实例升级、共享内容各自成立 | [生命周期闭包](#module-retirement-and-shared-content) | Runtime/WASM store/Observer 与 chain recovery | 文档不证明格式迁移或实现完成 |
| [mode 判等合同](../prd.md#gameplay-mode-identity-contract) | 校验、active slots、readiness 与恢复同义 | [mode key](#gameplay-mode-key-design) | Gameplay layer/runtime | 不改原 manifest/hash 或新增 wire |
| [REQ-DWE-002](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-002) / [AC-DWE-002](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-002)；Trace refs: O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405 | 原签名请求持久接收、已知无效果与未知分开、恢复按当前条件重审 | [持久准入与恢复](#sr2-pending-admission-recovery) | Runtime 持久 owner；P2P profile/历史证明；API 原结果读取 | 现有 volatile Received、effect/cognition pending 与固定 continuation 不代签通用持久 pending |
| [REQ-DWE-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003) / [AC-DWE-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-003)；Trace refs: O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6 | 领域明确关系、有效 winner 与已登记 losers 原子发表、迟到成员不能绕过胜者 | [互斥与结果发表](#sr2-lineage-publication) | WASM 唯一字段/编码；P2P canonical order；API/Viewer 授权关系读取 | current Agent chat superseded 不证明 general lineage；本合同不为未支持领域增加撤回能力 |
| [sr2-migration-contract](../wasm/wasm-interface.md#sr2-migration-contract) | all objects atomic, old bytes replay retained | [sr2-migration-publication](module-lifecycle.md#sr2-migration-publication) | WASM/runtime/P2P/QA exact receiver 与 candidate readback | 完整 migration 未执行 |
| [sr2-release-acceptance](online-module-release-legality-closure-2026-03-08.prd.md#sr2-release-acceptance) | canonical inclusive version boundary and historical schedule | [sr2-activation-contract](module-lifecycle.md#sr2-activation-contract) | WASM/runtime/P2P/QA exact receiver 与 candidate readback | prototype finality 非 BFT |
| [4-technical-specifications](online-module-release-legality-closure-2026-03-08.prd.md#4-technical-specifications) | provider proof versus world finality and idempotency | [sr2-external-contract](module-lifecycle.md#sr2-external-contract) | WASM/runtime/P2P/QA exact receiver 与 candidate readback | 无 provider exactly-once / production full proof |

## 3. 当前状态、目标状态与差距
当前上述 typed prepared proposal 仅保证其限定入口的不可失败安装和固定事件序列；稳定 instance/install_target/市场状态与历史 serde defaults 保持原合同。目标 PendingIntentV1、IntentDecisionV1、VersionActivationV1、ExternalEffectReceiptV1、ExternalReceiptVerificationV1、SchemaMigrationV1、ModuleStateMigratedV1 尚无完整实现证明；本节不能把尚不存在的 Rust types 表述为 current。

## 4. 边界与结构
WASM 输出仅是 intent。Runtime 从不可变世界基线选择 activation、验证资源和权利、准备 registry/state/resources/journal/receipt；P2P 验证包含证明；持久层发布 committed transaction；consumer 读取权威 decision。所有原始请求、历史 artifact、schema、schedule、activation 与 receipt 字节是 replay owner 的不可变输入，缓存不是 authority。

## 5. 关键运行流程
<a id="sr2-pending-contract"></a>
### PendingIntentV1 与 IntentDecisionV1：目标单一字段 authority
共享类型与 canonical profile 引用 [interface types](../wasm/wasm-interface.md#sr2-types)。字段均 required，只有带 `?` 的字段可省略；禁止 null、unknown property/version/enum。

`PendingIntentV1={schema_version:"PendingIntentV1",scope:WorldScopeV1,intent_id:Id,request_hash:Hash32,payload_hash:Hash32,subject_id:Id,target_hash:Hash32,lineage_id:Id,member_generation:U64,relation:original|linked_replacement|withdrawal|independent,exclusive_set_id?:Id,predecessor_intent_id?:Id,predecessor_request_hash?:Hash32,compatibility_declaration_hash:Hash32,accepted_position:JournalPositionV1,expiry_boundary?:U64,disposition:pending}`。

`IntentDecisionV1={schema_version:"IntentDecisionV1",scope:WorldScopeV1,intent_id:Id,request_hash:Hash32,lineage_id:Id,member_generation:U64,disposition:committed_effect|rejected|expired|replan_required|terminated_without_effect,reason_code?:Id,decision_position:JournalPositionV1,execution_receipt_ref?:ContentRefV1,winner_intent_id?:Id,winner_receipt_ref?:ContentRefV1}`。

Pending authenticated body 从不附加选定 version、winner 或 receipt；终态在 durable decision index 中另存。Admission 校验 world/subject/target、显式授权 exclusive set、exact predecessor ID/hash 与 checked successor member_generation；dangling/cycle/gap/overflow/conflicting bytes 拒绝。相同 world/subject/intent/request_hash 重试返回原状态；相同 key 改字节冲突。Generation 不是 priority、capability generation 或 key epoch。

PendingRequestCoreV1 是 PendingIntentV1 删除 request_hash/accepted_position/disposition 后全部其余 present fields 的精确投影，schema_version 保留 PendingIntentV1；不是新增 current wire。member_generation 必须先由 runtime assignment/validation，再计算 accepted request_hash=H("oasis7/intent-request/v1",PendingRequestCoreV1)，intent_id 保留；这个 admitted commitment 不替代 caller authentication，不让 caller 自授 generation/authority。accepted_position 是 admission journal provenance，不进入 request hash。

IntentDecisionCoreV1 是 IntentDecisionV1 全部 present fields 的 canonical 投影，schema_version 保留；没有 selfdigest/signature 字段。execution_receipt_ref/winner_receipt_ref 的 ContentRef 只引用 block-independent ModuleExecutionReceiptCoreV1 canonical bytes，digest=SHA256(CanonicalCBOR(receipt_core))、byte_length=这些 exact bytes 长度，locator 排除；不能引用同一 containing block 的 finalized wrapper bytes。Receiver fetch/verify core bytes 后单独计算 domain-separated receipt_id，读取 detached finalized wrapper 并验证 inclusion/receipt_id/execution_id/activation 匹配。decision commitment=H("oasis7/intent-decision/v1",IntentDecisionCoreV1)，因此同 block winner/loser decision 不通过 finality wrapper 形成递归哈希。Raw content digest 与 receipt_id 是不同值，不得互换。

canonical order 的第一个成功有效 receipt 事务同时发布 winner 与 explicit exclusive losers；独立 intents 不受影响。committed_effect 必须有 execution_receipt_ref；其他 dispositions 禁止该 ref 且必须 reason_code；exclusive loser 必须 winner ID/ref。reject/expire/replan 只结束自身。无效果 withdrawal 为 terminated_without_effect，不是 winner；其 predecessor linkage 保留在原 pending 请求。Finality outage 只能保留 pending/local audit，不能伪造 finalized rejection。恢复重新检查 expiry、权限、资源、target 与新 governing manifest；不延期、不继承旧 quote，不改 payload。

<a id="sr2-pending-admission-recovery"></a>
#### 持久准入、原件与恢复重审

本桥接只细化上述已采纳目标，字段、canonical 编码与 hash authority 不变；当前 Rust types、World Service wire 和持久实现不因本文存在而升级。Runtime persistence owner 拥有原件、准入索引和决策索引，P2P 拥有适用 profile 的持久条件、排序和证明，API 只读取受权投影。原件需要跨受控权威交接时沿 [P2P 原 pending 交接](../../p2p/design.md#des-p2p-controlled-epoch-takeover-v1)，不能从单机可读推导跨故障域已保存。

| 持久对象与绑定 | 写入和恢复必须保持的关系 | 失败或不确定时 |
| --- | --- | --- |
| 原 ingress 签名请求 | 保留完整原 payload/authentication bytes、签名 domain、原请求/nonce/correlation 与调用主体；验证 `payload_hash` 对应的原正文。调用方签名 digest 与 runtime-admitted `request_hash` 分别按原合同计算，不相互冒充 | 不补签、不重写旧正文，不用摘要、UI 文本或 cognition journal 重建签名原件 |
| `PendingIntentV1` 与准入索引 | 原件、当前受信 domain 关系依据、admitted commitment、原 client key 到 intent 的关联、去重索引在一个持久接收边界成立。`accepted_position` 只定位该 admission owner 的原日志；owner/stream 身份随存储引用保留，不把不同日志同数值的位置相等视为同一记录 | 全部持久确认前不回报 durable pending；明确未接收与写入结果未知分开，未知保留原键查询。既有 Received/Volatile 仍只表达原临时受理 |
| canonical 决定与执行原件 | 原 `PendingIntentV1` 不可变；`IntentDecisionV1`、其 decision commitment/原 canonical 包含依据、成功 receipt core 及 detached proof 按各自身份持久关联 | 无可验证决定时不补造拒绝、到期或无效果终止；`decision_position` 才是该决定的 canonical 日志定位，admission 位置不能代替它 |
| 保存与历史依赖 | 保存/恢复把原件、准入/去重、已决定 continuation、winner/losers 和已提交结果连接到同一完整 generation 及其受保护历史；保留当前未决和既有 replay 所需依赖 | 缺原件、混代、损坏索引或缺历史保持恢复受阻；不能把查不到当作未发生，不能仅按当前执行资格回收未决原件。沿原存储容量与 GC authority，不新增保留期限 |

收到相同原签名请求时先核原身份和去重关系，重用已保存的 admitted generation、hash 和状态。入队持久化不预占世界资源、不改变控制权或业务阶段，也不产生 module receipt；原来由其他已确认操作建立的费用/占用仍由其原合同解释，不能因本次 pending 或停止等待自动释放。容量不足只可在能够证明未接收时明确拒绝；已经持久接收的原件不能为腾空间静默丢弃。客户端仍在可能发送前保留原 outbox；本地 outbox 不代签服务端持久接收。

恢复先查同原件是否已有 canonical decision、固定 execution continuation 或提交未知。已提交只回读原结果；固定 continuation 沿 [原决定恢复](../design.md#runtime-controlled-candidate-recovery-receiver) 使用原输入，不以当前条件重执行；未知先对账，不能推断零效果或释放原 nonce。只有确认尚无效果、无固定 continuation 的 pending 才在服务闸门恢复后进入 fresh canonical 重审。

重审对原 subject/target/payload 逐项检查当前权限、资源、前置条件、原期限与新 governing manifest，使用实际执行位置的 canonical 顺序。期限判断沿原 domain 已声明的边界，断连、重连、重投和新本地时间不续期；未声明期限不凭本桥接自造超时。缺证明或缺工件保持未确认；已证不合条件才提交对应无效果决定与具体原因。需要不同正文、报价、Context 或兼容声明时，由仍有权主体明确形成新请求；恢复器不暗改原件。各阶段 disposition 由 [API 目标映射](../../world-simulator/llm/external-agent-game-api.design.md#api-intent-results) 接收，不能把请求受理、最终处置和业务后续完成合成一个成功标记。

<a id="sr2-lineage-publication"></a>
#### 领域关系、原子胜者与迟到成员

关系只来自该 operation domain 当前明确支持且获权的合同：`original/independent` 不携带 predecessor；`linked_replacement/withdrawal` 必须同时具有 exact predecessor ID/hash 与领域授权的 `exclusive_set_id`，world、subject、target 及该域允许的替代范围逐项验证。linked 成员的 `lineage_id` 必须与原前驱一致，`exclusive_set_id` 必须精确匹配前驱在其原 domain authority 下获准的同一集合；前驱未声明该集合、换 lineage/set 或借其他 domain 的合法前驱均拒绝，不能改写原前驱来补关系。调用者提交关系不等于自行建立互斥权限；不同正文相似、同 Agent、同 action、相同 client key 或新目标都不是互斥依据。不支持安全撤回/替代的 domain 拒绝该关系，不降为普通新请求继续执行。

`member_generation` 由 Runtime 根据原关系确定：根 original/independent 为 0，linked 成员为其已核前驱 generation 的 checked successor。兄弟成员可引用同一前驱并具有相同代次，仍以各自 intent/hash 区分；代次不提供全局排序或取消优先权。不同接收节点重用同一原关系，不以本机计数器分配不同代次；已 admitted 的字节/hash 不再重算。缺前驱、越界、循环、换 subject/world 或未经允许换 target 在准入及最终执行处均拒绝，拒绝只影响自身。

canonical 顺序仍由 P2P 适用 profile 的 ordered input 决定，包含同块次序；本地接收时间、admission 位置和 replacement/withdrawal 名称不能另排优先级。每个成员执行前，Runtime 在同一不可变父状态查 exact exclusive set 是否已有有效 winner，再检查当前条件。已拒绝、过期、须重规划或无效果 withdrawal 不占 winner；只有该域允许且实际取得有效执行 receipt 的成员才能占用它。

成功事务同时准备业务状态/资源/事件、winner 的 decision 与 receipt、该权威输入中所有已登记且仍待决互斥成员的无效果 decision，以及禁止该 exclusive set 再产生效果的 winner 索引；全部准备完成后沿原完整 generation 一次持久发表。已经 rejected/expired/replan_required/terminated_without_effect 的成员保留原终态、原因与原决定位置，不被后来的 winner 重写为 loser 或追加另一份终态。该索引从同一 canonical winner 派生，不是第二份裁决 authority。失败在发表前零部分效果，发表不确定先查原事务，发表后重启只恢复同一个 winner，不重跑已提交 WASM。

尚未到达该权威的签名副本不可能被预先枚举；winner 同事务建立的集合约束也覆盖它们。迟到或重复请求先查原终态：已有终态只回读原处置；仅首次处理且尚待决的合法成员才在验证原关系后回读同一 winner 并取得无效果处置。它不能在“尚未补齐 loser 行”的窗口执行，也不能改写先前 winner。已登记且仍待决的成员必须在 winner 事务内有 explicit loser，不能以此迟到规则推迟其原子终止。reject/expire/replan 只终止自身，未标记互斥的独立 intent 仍可通过自己的合法执行；无效果 withdrawal 也不取消前驱。

原/替代/撤回分别保留原件与自身处置；exclusive loser 的 winner ID/ref 必须指向同 scope/set 中实际获胜的原 receipt，禁止借另一个成功操作填值。读取先验证 decision commitment、canonical 包含和实际 winner receipt/proof，再按当前读权投影关系；无权限或历史不可得不能伪装为“没有关联”。组合方法见 [GWSC pending/lineage](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-pending-lineage-combination)。

## 6. 接口与数据合同
<a id="sr2-activation-contract"></a>
### VersionActivationV1：目标单一字段 authority
`VersionActivationV1={schema_version:"VersionActivationV1",scope:WorldScopeV1,activation_id:Hash32,proposal_id:Id,prior_activation_id?:Hash32,base_manifest_hash:Hash32,new_manifest_hash:Hash32,from_execution_version:Id,to_execution_version:Id,effective_canonical_height:U64,metering_schedule_version:Id,metering_schedule_hash:Hash32,artifact_identities:[{module_id:Id,module_version:Id,wasm_hash:Hash32,artifact_identity_hash:Hash32}],compatibility_declaration_hash:Hash32,migrations:[SchemaMigrationV1],governance_receipt_ref:ContentRefV1,finality_binding:{canonical_block_hash:Hash32,canonical_block_height:U64,certificate:ContentRefV1}}`。

Core 是上述对象删除 activation_id/finality_binding 后的精确字段集；`activation_id=H("oasis7/version-activation/v1",core)`，证书 detached 验证 exact core 和边界，不能递归 hash containing block。artifacts 按完整 module/version/hash tuple 排序去重；migrations 按 object_kind/namespace/name/instance_id/entity_id 排序去重。first finality-verified canonical inclusion 的 height 在 inclusive boundary 上选择新版本；submission time、candidate block、安装和 compatibility 声明不能选择版本。Missing/conflicting boundary、未知版本、不可达旧 artifact 或证书不符均 fail closed。

<a id="activation-artifact-identity"></a>
#### 激活所承诺的工件身份（目标）

本版为 `artifact_identity_hash` 新增以下摘要定义，沿用[共用类型与 H](../wasm/wasm-interface.md#sr2-types)和已签名的 [ModuleArtifactIdentity](../../../crates/oasis7_wasm_abi/src/lib.rs)。对每个已授权的 `(module_id, module_version, wasm_hash)`，从同一历史切点取得唯一对应的完整身份，按下式计算。

```text
artifact_identity_hash = H("oasis7/module-artifact-identity/v1",
    [source_hash, build_manifest_hash, signer_node_id, signature_scheme, artifact_signature])
```

定长数组的前两项为 Hash32，各编码为 32 字节 CBOR 字节串。后三项按 Id 原文编码为文本，保留 `modsig:ed25519:v1:` 前缀。这里的签名属于已发布的工件原件，激活自身的签名与最终性证明仍在 core 之外。读取者还须逐项匹配模块清单、工件实际字节及激活记录，核对历史签名者公钥与[发布授权](online-module-release-legality-closure-2026-03-08.design.md#sr2-release-trust)。验证 Ed25519 签名沿用[原签名前像](../../../crates/oasis7_wasm_abi/src/module_artifact_identity_payload.rs)，其中散列仍用原文本，禁止改签上述数组。

[内置清单的 identity_hash](../../../crates/oasis7_wasm_materializer/src/builtin_identity_sync/candidate_partial.rs) 仅对 `module_id:source_hash:build_manifest_hash` 的 UTF-8 字节计算 SHA-256。[读取器](../../../crates/oasis7_runtime/src/builtin_wasm_identity_manifest.rs)另按 wasm_hash 取签名。该三项摘要及 `identity_hash_v1` 兼容分支均不能满足新计划的签名身份要求，旧记录沿用其原版本策略。

编码向量取 source_hash 为 32 个 `00` 字节、build_manifest_hash 为 32 个 `01` 字节、signature_scheme 为 `ed25519`、artifact_signature 为 `modsig:ed25519:v1:` 后接 128 个 ASCII `0`。此占位签名只检验编码，不授予信任。

| signer_node_id | 数组 CBOR 字节数 | artifact_identity_hash 的十六进制表示 |
| --- | ---: | --- |
| `node-a` | 232 | `d2ac879455edd85e838d75ac80f7ce1eac6bfe46115515bf1a6ee40ff74b2ea1` |
| `node-b` | 232 | `0c5c1b9ace53ca878b74ea1c180d93ae54ac58c4623e64dc796541b86f87ed53` |

固定同一 module_id，仅把 node-a 换成 node-b 时，内置三项摘要不变。若激活仍承诺第一行，必须拒绝第二行。

<a id="activation-governance-evidence"></a>
#### 从治理提案到正式激活

1. 对照[现行治理发布](../../../crates/oasis7_runtime/src/world/governance_publication.rs)，按同一 proposal_id 和历史治理上下文复验原始提案、获批完整清单摘要及其治理证书。原提案中的 `module_changes` 参与批准摘要。
2. 按原版本校验并投影模块变更。若解析出变更，按 [without_module_changes](../../../crates/oasis7_world_state/src/manifest.rs) 取应用清单，否则沿用原清单。沿用原清单哈希算法，核对同一发表事务的模块事件、`ManifestUpdated` 及 `Governance::Applied`。只有证明该转换对应本次升级，才以切换前及实际应用后的清单摘要核对 `base_manifest_hash` 和 `new_manifest_hash`。获批摘要与应用摘要可不同，即使相同也要复验治理授权。
3. 按 `governance_receipt_ref` 的长度和摘要复核治理原件，确认其绑定同一提案及批准决定，排除依赖本次 activation_id 或包含块哈希的循环引用，并以适用 profile 的独立正式证明核对激活 core、包含位置和[生效边界](../design.md#runtime-activation-first-inclusion)。应用事件摘要、签名者列表与治理证书均不能补出缺失的激活证书。缺原件或不能证明三者关联时阻断新版本选取。上述目标不增设现行事件字段。

<a id="activation-evidence-retention"></a>
#### 受控历史中的激活原件与版本兼容（目标）

本节限定 `controlled_single_authority` profile 2，沿用上述激活字段。仅复用 [P2P profile 1](../../p2p/design-authority-profiles-and-controlled-takeover.md#des-p2p-formal-controlled-authority-v1) 中相同的角色承诺和双端持久证明原则。profile 1 的版本授权不适用于 profile 2。后者以现有[正式包](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_package.rs)和[提交证明验签路径](../../../crates/oasis7_formal_protocol/src/controlled_authority/formal/proof_completion.rs)为准。当前没有获准承载这组证据的持久版本。下列条件用于评审写入、读取和恢复能否一起支持某个版本，不授予执行权。

**现有材料能证明什么**

| 已有写入点 | 可按原版本核对的事实 | 仍需独立证明 |
| --- | --- | --- |
| [初始包](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_initial.rs)和[冻结输入](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_package.rs) | `Rules` 分别绑定初态或执行前的 Manifest、策略和发布安全策略。`Wasm` 绑定该侧注册表及工件引用 | 外部信任锚认可的初始执行版本、清单与激活依据。初始权威证书或 `activation_ref` 单独不能证明规则激活 |
| 同一打包器生成的执行后继 | `Rules` 保留前后清单和策略及发布安全策略。`Wasm` 保留前后注册表和两侧工件引用并集。须按各侧快照分别复核注册、声明及实际字节 | 本位置包含的全部激活、原治理证书、计划及发布授权。工件出现在并集内不能证明某一侧已获准使用 |
| [正式记录](../../../crates/oasis7_formal_protocol/src/controlled_authority/formal/record.rs)和[本地已发表文件](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_writer_published.rs) | 记录承诺角色根。`governing_manifest_digest` 属于 Cognition。文件按位置提供候选与分离的提交证明 | 读者须验签并核对记录、前驱、权威和闭包。即使提交证明有效，仍须证明激活 core 属于该记录及该正式块 |

**可支持的写入顺序**

1. 提案时，治理方按获准的执行版本在完整 Manifest 中唯一承诺[计划正文或受保护引用](../wasm/wasm-interface.md#rule-plan-activation-binding)。保留原提案、提交基线、批准决定和原清单。检查投影后仍能独立取回相同承诺，不能从执行结果反推计划。
2. 固定升级输入前，保留[治理证书](../../../crates/oasis7_agent_api/src/world_action/support.rs)原签名及其历史验签上下文。沿[现有候选校验](../../../crates/oasis7_runtime/src/world/activation_governance.rs)，`governance_receipt_ref` 对应完整证书的规范 CBOR，按长度和 SHA-256 验原件。原签名前像不变。仅有 Applied 中的高度、门槛和签名者不能重建证书。
3. 准备包含升级的记录时，Runtime 依批准清单投影出预期应用摘要，连同前驱、适用高度、工件及治理引用固定 core。正式包必须能按原协议证明该位置包含哪些激活，或确实没有激活。无此约定的旧包不能以缺字段证明无升级。
4. 执行前，受控写入者将该次执行依赖的原件或可验证引用随原决定冻结，按原协议满足双端持久条件。实际应用时对照紧邻切换的前态、批准上下文、事件和后态复验投影。多次切换须能逐次核对，不能用区间首尾代替中间前态。
5. 提交后按适用协议取得独立包含证明，核对正式块、高度和同一 core 后才能接受 `finality_binding`。记录自身不承诺未来证明。相同位置的原证明与原材料须能共同恢复，不能事后改写记录根、补签治理证书或追加未受保护的旁证。

正式协议须先明确认可的记录与角色版本组合、规范编码、每项原件的承诺路径，以及正式位置与块 ID、高度的可验证对应关系。不能靠尝试解码、文件名或 Tick 选择版本。读取前先限制对象数、长度及累计预算，分别核对正式包内容寻址和激活引用的摘要，不能混用两者。

旧记录的角色布局和哈希不变。变更前须逐项确定生产者、读取者、恢复入口、受保护引用与兼容测试范围。本节不分配版本号、角色、字段或新的证明格式，也不推定 BFT 支持。

<a id="activation-carrier-compatibility"></a>
#### 受控 profile 2 的载体兼容检查

Trace refs: O7-REQ-8531ca96-5e0c-4893-b8ec-5c6ce8cd8a96

**已有版本。** 下表限定[初始包生成器](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_initial.rs)和[执行原件读取器](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_original_input.rs)。签名正文与正式记录各有独立的 schema_version。初态核对初始签名正文，执行位置核对 Frozen 签名正文。清单列给出 ExecutionManifest 角色的域后缀，初态域以 `oasis7.formal.initial_execution_manifest.` 开头，执行域以 `oasis7.formal.execution_input.` 开头。执行清单的 schema_version 须与后缀数字一致。最后两列按有无持久端集合转换摘要区分正式记录版本。

| 位置 | 原生环境角色 | 签名正文 | 执行清单 | 无转换 | 有转换 |
| --- | --- | --- | --- | --- | --- |
| 初态 | 无 | 1 | v1 | 1 | 不允许 |
| 初态 | 有 | 2 | v2 | 5 | 不允许 |
| 执行 | 无 | 2 | v1 | 3 | 4 |
| 执行 | 有 | 3 | v2 | 5 | 6 |

初态 v2 清单同时引用原 v1 清单和原生环境对象。执行位置的[原生附件](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_native_environment.rs)同时更新清单域、角色根和 Frozen 承诺。执行读者须重算转换摘要，核对同一原生环境引用及清单内的角色根。版本 5 可能指初态或执行，必须先辨别记录种类。[前驱验证](../../../crates/oasis7_formal_protocol/src/controlled_authority/formal/proof.rs)还要求原生环境根与父记录完全相同，双方须同时缺失或同时存在且值相同。不能据表新增、替换或删除该根。

表中组合只是必要条件，仍须验证原决定、双端证明、连续前驱及对象闭包。[记录校验器](../../../crates/oasis7_formal_protocol/src/controlled_authority/formal/record.rs)还识别其他布局。表外记录沿原协议处理，不能由此表推断其无效或用相近版本替读。

**激活能力。** 上表没有一行能凭这些版本取得计划。新增组合须先由协议逐项确定下列承诺路径、编码、数量与累计字节上限。任何一项未定义，读者均不得交付可执行计划。

| 切点 | 生产者需要固定的事实 | 读取或恢复时的反例 |
| --- | --- | --- |
| 初始或获准接续的切点 | 信任锚认可的世界、分支、链与创世对应关系、原执行版本、有效激活与尚未生效的完整历史 | 只验本地最新清单，或切换版本时遗失已包含但尚未生效的升级 |
| 冻结前 | 写入者按同一前驱、位置和任期固定升级输入及原件引用，包含获批清单、治理证书、计划正文、发布授权和工件身份。分别核对每个引用的用途、长度、摘要和可恢复性 | 同一对象字节仍在，但改了引用边。[角色读取器](../../../crates/oasis7_chain_runtime/src/host/formal_live_rule_roles.rs)须另核对引用，不能只比对象内容摘要 |
| 构造候选 | 写入者按本次决定承诺该位置完整、有序的激活 core 集合，含显式空集。按原件复验每次变更的紧邻前后态及执行所用版本，保留与原 Frozen 的关联 | 删除唯一一项后声称空集，或交换两个中间变更而保持首尾一致。均须在核对原承诺和转换顺序时拒绝 |
| 发表前 | 证明提供方绑定正式记录身份、同一分支的规范块 ID 与高度、激活集合及执行结果。验证者核对共同包含或此前的连续包含历史 | 用正式位置、输入中的高度或另一条链的同高证明代替规范高度。不得将未来块哈希或分离证明放入其所证明的 core |
| 冷恢复 | 从同一受保护决定取回原件与分离证明，按首次包含顺序恢复有效版本和待生效集合，与无故障执行逐位置比对 | 只恢复当前有效版本会漏掉延迟生效的升级。若决定已固定而证明缺失，保留原决定并阻断相关发表，禁止另选位置重做 |

<a id="activation-evidence-recovery"></a>
#### 写入和恢复的配对验收（目标）

按[原决定恢复](../design.md#runtime-controlled-candidate-recovery-receiver)和[历史向量](../design.md#runtime-activation-history-vectors)，以无故障提交作为对照。分别从本地已发表材料和受保护原件冷恢复，验证同一切点的记录 ID、角色根、激活链、计划摘要、nonce 和效果次数。以下是待实施的验收场景。

| 变体或中断点 | 应验结果 |
| --- | --- |
| 以外部认可的初始记录为目标，区间无后继 | 仍验证初始证书、提交证明、世界、链、创世、角色根及初始规则依据。仅替换本地证明签名或缺初始规则依据时，不能取得计划 |
| 新读者读旧包，或旧读者遇新版本 | 旧包沿原版本恢复原语义，不回填激活。跨版本接续必须另证授权边界和待生效历史。不能识别新版本的读者停止相关处理，禁止按旧布局降级解释 |
| 将新旧角色混装、替换冻结包或只更新本地索引 | 即使单个对象的内容摘要正确，也须拒绝未获准的版本组合、与原决定不符的输入和缺失正式承诺的索引 |
| 已声明需要计划，替换正文、删除治理签名、错配应用前态或移用其他块的证书 | 逐项拒绝。保留原身份与最后已验证切点，补齐原件后重新验证。不能改用当前工件或前版计划 |
| 10 包含 A，12 生效，11 仅留旧清单 | 从独立初锚逐位置重放至目标，含无升级位置。保留 A 的包含依据，11 仍选旧版。12 须核对真实应用及连续前驱，不能将 11 的快照或缓存视为无待生效升级的证明 |
| 12 同块包含并生效 | 冻结输入可用于暂存计算。共同证明须同时覆盖激活和执行，缺任一绑定不得发表结果。已提交事实不得回滚或重做 |
| [写入者](../../../crates/oasis7_chain_runtime/src/host/execution_bridge/formal_writer.rs)冻结后中断 | 先查询原决定。仅在缺完整候选、无已决定冲突且冻结闭包完备时按原身份隔离重建。已保存候选从 `candidate_saved` 续办，已有主端决定只补该决定的持久证明 |
| `dual_qualified` 后未发表，或 `publication_saved` 后未确认 | 前者复验双端证明并安装原结果。后者回读原证明和结果。均不得再次执行、扣费或派发 |
| 历史缺页、取消、累计预算耗尽或原件已被回收 | 停止依赖该区间的恢复，释放临时预留。原决定、待生效升级及保留历史所需材料按存储合同保护，不能因尚未生效而提前回收 |

<a id="sr2-external-contract"></a>
### ExternalEffectReceiptV1 与 ExternalReceiptVerificationV1：目标单一字段 authority
`ExternalEffectReceiptV1={schema_version:"ExternalEffectReceiptV1",scope:WorldScopeV1,receipt_id:Hash32,effect_intent_id:Id,request_hash:Hash32,parent_execution_receipt_id:Hash32,provider_id:Id,provider_key_epoch:U64,status:succeeded|failed,result_payload_hash:Hash32,request_payload_hash:Hash32,response_payload_hash:Hash32,provider_proof:ContentRefV1,canonical_inclusion?:{canonical_block_hash:Hash32,canonical_block_height:U64,journal_position:JournalPositionV1,receipts_root:Hash32,authority_snapshot_hash:Hash32,finality_proof:ContentRefV1}}`。

`ExternalReceiptVerificationV1={receipt_id:Hash32,verdict:unverified|verified_canonical|reorged|suspended,reason_code?:Id}` 是有界验证投影，继承 exact receipt scope，不重写 immutable provider result。

receipt core 删除 receipt_id/canonical_inclusion；`receipt_id=H("oasis7/external-effect-receipt/v1",core)`。Raw provider receipt 无 inclusion，不算 committed。Provider succeeded/failed 和验证状态是两条轴；failed 不制造 module committed_success。验证次序见 [release trust](online-module-release-legality-closure-2026-03-08.design.md#sr2-release-trust)。重复 exact bytes 返回原 decision；同 ID 不同 bytes、unknown intent、错 world/request/provider/key、proof/hash/root/branch 不符拒绝；outbox 重试保持 effect_intent_id，provider 不幂等时不能保证现实世界 exactly-once。当前 local EffectReceipt 和 receipt_leaf_hash 不证明此新 trust wire。

## 7. 状态、事务与持久化
<a id="sr2-migration-publication"></a>
### SchemaMigrationV1 / ModuleStateMigratedV1 的原子发布
字段 authority 为 [interface migration](../wasm/wasm-interface.md#sr2-migration-contract)，本节拥有 publication/replay 语义。每个 object/namespace/name/instance/entity 匹配 exact from/to version+schema hash，PositiveU64 不同且精确声明，numeric ordering 不授予迁移权。Preflight immutable base 的旧 artifact/state、权限、manifest 与 bound；无 I/O sandbox 生成 bounded canonical output，只可写目标 namespace。Event adapter 不修改原 caller/time/cause/kernel identity。

所有对象先 staged，包括 registry、instance bytes、active manifest、schedule、cache invalidation、state/resources、journal/event era、migration event 与 receipt；任一步失败保留全部原 bytes/root/fees/artifacts/events。成功单一不可失败安装；durable commit 后才公开 world effect，crash after reservation/before commit 回到 no effect 或完整 transaction，after durable commit 返回原 receipt，禁止重跑 committed WASM。

ModuleStateMigratedCoreV1 是 ModuleStateMigratedV1 exact field projection，只删除 canonical_block_hash/canonical_block_height，schema_version 仍为 ModuleStateMigratedV1；没有新 event wire 或 own ID 字段；`H("oasis7/module-state-migrated/v1",core)` commits exact schema migration、scope、from/to state hash、base/governing manifest、activation、caused_by、journal position；detached canonical wrapper 不递归输入 containing block。Intent request/decision 分别使用 `oasis7/intent-request/v1`、`oasis7/intent-decision/v1` domain，删除 own digest 与签名/locators；Hash32/ContentRef 的 canonical 编码按 interface 唯一 profile。

## 8. 部署、安全与运行约束
Production 不能从本地 unsigned/self-signed receipt、CI artifact 或 health green 推断 finality。Unknown proof scheme、旧 key 超 grace window、无法读取 proof 均阻断；P2P 验证 snapshot/branch/certificate，runtime 不自造 BFT。旧 bytes、artifact/schedule retention 的 GC authority 是 runtime persistence；未定义完整 retention budget 之前不得清除 replay 所需对象。

## 9. 质量与容量
环境为同一候选/world/window 的 required deterministic fault fixtures；输入为两对象 migration 和每个 prepare 步注入失败；指标是 before/after bytes、roots、journal、资源、receipt 完全相等或一个完整 commit，不能是部分。预算继承原内存/fuel/output/call-rate 上限，不增费率；full 增加实际多节点恢复和 consumer/proof readback，未运行。

## 10. 兼容、迁移与回滚
原 wasm-1 optional/default fixtures、SelfAgent 默认与 infrastructure tick origin 保持。Replay 在已记录 activation boundary 以前使用原 artifact/schema/schedule；边界后读取 exact migration event，不重写旧事件或按当前价格重算历史 charges。缺失历史依赖停止恢复；治理 rollback 是新 activation，不撤销已经 committed 的现实效果。ManifestMigrated 格式迁移仍与 component/event migration 分离。

## 11. 验证设计与可追溯性
所有场景要求 candidate source/integration commit readback + tested tree readback，scope/window 精确相等；located tests 未在本次运行。完整输入、断言、tier 分配由 [GWSC runtime matrix](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-runtime-scenarios) 接收，不能用 future Issue 替代。

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [保存/实例合同](../prd.md#module-store-persistence-and-recovery-contract) | [生命周期闭包](#module-retirement-and-shared-content) | 退休、升级、共享 H 分别验证 | [本页独立矩阵](#module-lifecycle-recovery-validation)；使用真实安装、两实例及标准 writer/Observer/CAS，不以空 registry 或普通 inline round-trip 替代 | 实施 PR 的实际命令、候选、状态/费用/目录对照 | 本文未运行；不代签完整 SR2、跨主机或新 wire |
| [mode 判等合同](../prd.md#gameplay-mode-identity-contract) | [mode key](#gameplay-mode-key-design) | lifecycle/readiness/restore 使用相同派生 key | [mode 一致性矩阵](#module-lifecycle-recovery-validation)；分别覆盖 trim、重复、同槽冲突、不同 kind 与恢复 | 实施 PR 的原 manifest/hash 与查询/拒绝结果 | 当前仅目标设计，无业务回归结果 |
| [REQ-DWE-002](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-002) / [AC-DWE-002](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-002) | [持久准入与恢复](#sr2-pending-admission-recovery) | 接收原件、未知分界、当前重审与逐项终态读回 | [GWSC PL01–03/07–09](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-pending-lineage-combination)；SR2-RT-01/03、DC5-04/05；required 持久接缝与独立预期，full 实际消费者 | 原 signed bytes/admitted hash/存储边界、恢复前后依据、原 API/Agent/Viewer 结果 | 方法未运行；既有固定 continuation、volatile queue 不证明通用持久 pending |
| [REQ-DWE-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003) / [AC-DWE-003](../../product/world-infrastructure/deterministic-world-execution.prd.md#ac-dwe-003) | [互斥与结果发表](#sr2-lineage-publication) | 域关系、双序胜者、已知与迟到 loser、拒绝仅自身及独立并发 | [GWSC PL04–09](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-pending-lineage-combination)；SR2-RT-02/03、LIN-01..04；required 顺序/故障与 full canonical/consumer | 同候选原关系、winner/loser 事务、独立请求正向效果及授权读回 | current Agent chat superseded 不证明 general lineage；本轮未运行 |
| [sr2-migration-contract](../wasm/wasm-interface.md#sr2-migration-contract) | [sr2-migration-publication](module-lifecycle.md#sr2-migration-publication) | all objects atomic, old bytes replay retained | SR2-RT-07/08; MIG-01..03; required bad second object/output/context/post-prepare injections; module_lifecycle.rs shadow_failure_blocks_apply/replay_preserves_module_events 是 partial locator；[located partial source](../../../crates/oasis7_runtime/tests/suites/module_lifecycle.rs) | Task evidence state/journal/charge/receipt equality | 完整 migration 未执行 |
| [sr2-release-acceptance](online-module-release-legality-closure-2026-03-08.prd.md#sr2-release-acceptance) | [sr2-activation-contract](module-lifecycle.md#sr2-activation-contract) | canonical inclusive version boundary and historical schedule | SR2-RT-04/05; ACT-01/MET-01; before/at/after boundary, old-submit/new-finalize, missing activation/artifact; full canonical proof replay；[located partial source](../../../testing-manual.md) | candidate-bound activation and replay artifact | prototype finality 非 BFT |
| [4-technical-specifications](online-module-release-legality-closure-2026-03-08.prd.md#4-technical-specifications) | [sr2-external-contract](module-lifecycle.md#sr2-external-contract) | provider proof versus world finality and idempotency | SR2-RT-06; RCP-01/02; required forged/conflicting/orphan/unavailable proof + restart duplicate; effect_publication_transaction_regressions.rs 是 partial locator；[located partial source](../../../crates/oasis7_runtime/tests/suites/module_lifecycle.rs) | Task proof bytes/trust readback | 无 provider exactly-once / production full proof |

## 12. 决策、长期风险与未决问题
选择 immutable pending + durable decisions，避免修改 authenticated request；选择 core/detached proof 防 hash recursion。旧分析 ManifestActivationV1/generation/committed_rejection 等候选名称在当前作者报告中保留为历史替代，被 R0-R5 exact contract 取代。解除 production proof 缺口需 runtime/WASM/P2P 实现与 QA 同候选 full evidence，触发条件是具体实现合同或 proof receiver 改变；本次不激活能力。
