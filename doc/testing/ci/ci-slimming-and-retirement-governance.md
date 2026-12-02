# CI 瘦身治理原则、分级裁剪方案与安全退场标准流程

- 状态：active
- 专业 owner：`repository_health_engineer`；涉及门禁判定、受信 `policy_sha` 边界或分支保护变更时由独立评审者审读
- 通用流程与切片规范：[开发流程规范](../../engineering/workflow/source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](../../engineering/workflow/pr-slicing-and-circuit-breaker.md)
- 分层选测与控制面设计：[CI 分级执行 PRD](ci-tiered-execution.prd.md)、[CI 分级执行设计](ci-tiered-execution.design.md)、[PR 快速反馈与周期完整回归设计](ci-pr-fast-and-periodic-full-design.md)、[CI 控制面通用引擎与业务策略解耦](ci-engine-and-policy-decoupling.design.md)
- 安全扫描与测试操作入口：[CodeQL 设计](codeql-integration.design.md)、[CodeQL 操作与排障](codeql-operations.md)、[testing-manual.md](../../../testing-manual.md)、[CI 实施与验证手册](ci-execution-validation.manual.md)

## 定位与权威边界

本文是仓库 **CI 成本信噪比评估、门禁准入/准出红线、元治理防自锁约束、全仓工作流分级处置基线与跨版本安全退场流程** 的唯一权威规范（Canonical Authority）。

- **职责分工**：`ci-tiered-execution.*` 与 `ci-pr-fast-and-periodic-full-design.md` 定义已生效门禁的分层选测、缓存与汇总合同；`codeql-*` 定义 CodeQL 提取、查询与告警处置合同；本文定义哪些检查允许留在高频路径、哪些必须降频/收窄/止血/退役，以及如何在不破坏受信 `BASE`（`policy_sha`）隔离的前提下安全退场。
- **生效与实施边界**：本文不直接解除当前生效的 GitHub 分支保护或替代工作流代码变更。下文处置基线中的待降频、待收窄、待止血与待退役项，均须按[第三节五步安全退场 SOP](#five-step-slimming-sop) 另行分批交付代码或 `[Slice: Chore]` PR，并在对应切片合入 `main` 时同步刷新相关运行态文档。

---

<a id="principles"></a>
## 一、CI 瘦身与门禁准入/准出原则（Principles）

### 1. 真实缺陷信噪比优先（Signal-over-Ceremony）

- **准入条件**：进入 `pull_request` 同步必跑路径的门禁，必须具备可验证的真实业务代码、架构边界、格式、构建或确定性缺陷拦截价值，且结果直接参与合并阻断裁决。
- **准出红线**：明确声明无合并拦截权（`no merge authority` / 纯 advisory）、在 PR 阶段长期零真实业务缺陷命中，或长期产成无人清零告警积压而工作流失败仅源于包装器/规划脚本异常的任务（如日常 PR 上的 `CodeQL Advisory`），不得挂载在 `pull_request` 同步路径高频陪跑，必须外迁至 `main` 低频定时或按需手动入口。

### 2. 快慢分层与同源熔断止血（Fast-Gate First & Same-SHA Circuit Breaker）

- **秒级前置阻断**：轻量守卫（`pr-boundary-gate.yml`、`rust.yml` 的 `fast-preflight`）固定前置执行，在半分钟级拦截越界切片、元数据缺失与 `rustfmt` 错误，阻断下游重型编译与分片矩阵空跑。
- **同主干 SHA 幂等熔断**：重型定时全量任务（如 `rust-full.yml`）及周期缓存预热任务必须绑定目标 `main` `SHA` 做幂等判定——同一主干 `SHA` 已存在真实成功全量回执，或已确认属于代码/配置确定性失败且主干无新提交推进时，后续 cron 时隙直接熔断跳过，禁止对同一 `SHA` 重复拉起整套重回归消耗数小时 Runner 算力。
- **连续失败止血**：定时全量或发版前置链路因缺失脚本、镜像漂移、YAML 语法错误或 OOM 连续失败并阻塞下游（如 `ecs-packages.yml`、`release-packages.yml`、`testnet-packages.yml`）时，必须优先止血修复或显式收口故障分支入口，禁止无人值守连续空转刷屏。

### 3. 严防元治理自锁与过度设计（Zero Self-Locking Meta-Tests）

- **禁止自锁模式**：严禁新增锁死候选分支旧测试函数名精确清单、依赖源码或 YAML 绝对行号/词法位置游标、在 `policy_sha` 侧冻结演进态 Job `needs:` 快照与静态分片耗时表，或引入无实测业务缺陷命中收益的高复杂度静态隔离证明链路。
- **受信元测试边界**：`policy_sha` 强制执行的 `FIXED_TESTS` 与门禁结果校验器只守外部契约与单调安全不变量——未知路径 `UnknownInputsError` fail-closed、跨分支缓存写隔离、门禁回执防伪造与失败不吞没、分片集合划分完整性（非空、有序、无交集、并集等于不可变测试清单）及可执行 Job 显式声明 `timeout-minutes`。常规工作流拓扑、容器镜像与归并演进统一由候选侧 `EVOLVING_POLICY_TESTS` 同 PR 验证，不得阻碍对冗余 CI 自身的删减重构。

### 4. 死流与坏流定期清退（Zero Zombie Workflows & Clean Signal）

- **清退触发红线**：满足以下任一条件的工作流或独立过渡 Job 纳入清退或止血队列：
  1. **零运行死流**：合入主干后长期累计 `0` 次运行，且无明确在册发布/演练消费方的诊断或一次性度量工作流；
  2. **零命中全跳过过渡流**：滚动窗口内累计触发 `>= 50` 次全部跳过且 `0` 次真实业务缺陷拦截、已完成历史策略迁移对照使命的预览工作流与内嵌预览节点；
  3. **长期高败坏流**：历史失败率 `> 50%` 且根因集中于 YAML 语法损坏、已移除脚本引用或固定环境/OOM 故障的工作流（有真实发布消费者则按止血加固修复并补齐预检，无消费者则直接退役）。
- **状态语义清洁**：跳过类场景必须保持干净信号。Draft PR 应跳过重型算力且避免通过常驻汇总节点人为制造大面积假失败红叉稀释真实故障告警；在变更具体跳过语义时，必须同步核验分支保护 `strict` 设置与 Required Checks 阻断行为，确保未跑完真实门禁的草稿绝不会获得可合入绿灯。

---

<a id="classification-and-slimming-scheme"></a>
## 二、量化评估口径与五档分级裁剪方案（Classification & Slimming Scheme）

<a id="evaluation-matrix"></a>
### 1. 四维量化评估矩阵

对存量巡检与新增门禁提案，统一在可比滚动窗口（默认近 30 天或最近 200 次运行，剔除 `oasis7-priority-linux` 大规格快车道样本）采集 GitHub Actions 真实运行遥测并按四维核算：

| 评估维度 | 统计口径与取证来源 | 瘦身/准出预警信号 |
| --- | --- | --- |
| **触发频次** | 日均及每 PR 唤醒次数；区分真实执行与拉起 Runner 后全跳过空跑（`gh run list` / `jobs`） | 无 `paths` 或标签前置过滤，在无关 PR 上高频启动空壳规划器或陪跑 |
| **单次累计 Runner 耗时** | 单次运行原始核时、跨平台计费折算分钟（Linux `1x`、Windows `2x`、macOS `10x`）及五阶段 `E2E` 关键路径边际增量 | 高倍率平台被普通改动连带唤醒，或单次消耗数小时算力却不在合并关键路径产出有效信号 |
| **历史真实业务缺陷拦截数** | 去重后的真实代码逻辑、协议兼容、WASM 确定性、打包或格式违规拦截次数 | 观测窗口内真实业务拦截数为 `0`，或职责已被上游轻量门禁 100% 覆盖 |
| **自锁/环境/超时假阳性占比** | 元治理快照自锁、包装器脚本异常、容器/APT 工具漂移、`timeout-minutes` 临界强杀占非成功运行的比例 | 假阳性与自锁占比 `>= 30%`，开发排障成本倒挂于真实缺陷拦截收益 |

<a id="five-tier-disposition"></a>
### 2. 五档标准化处置方案

依据四维评估结果，全仓工作流与 Job 统一归入五档处置，禁止跳过评估直接硬删或保留低信噪比陪跑：

1. **保留守卫（Keep）**：低成本高拦截率前置门禁、按需增量目标单测、精确路径过滤确定性门禁及仍有明确人工运维用途的纯手动入口（如 `pr-boundary-gate.yml`、`rust.yml` 的 `fast-preflight` / 定向 `baseline` / `rust-baseline` / `oasis7-required`、`wasm-determinism-gate.yml`、`ci-base-images.yml`）。保留现有合并阻断或按需入口，持续维护耗时与超时棘轮。
2. **降频外迁（Demote）**：将无合并否决权或 PR 阶段零真实命中的重型/高频陪跑检查从 `pull_request` 移除，收敛至 `main` 低频定时或显式 `workflow_dispatch`（典型代表：`codeql.yml` 的日常 PR 同步触发及非核心长尾组合）。
3. **条件收窄（Narrow Scope）**：消除规划器不必要回退 `scope=full` 的触发源，并在工作流或 Job 入口前置 `paths`、事件类型与标签条件，避免拉起无实际执行负载的空壳规划器或重复预热无变更缓存。
4. **止血加固（Fix & Circuit-Break）**：修复定时全量与发布打包链路中的失效工作流/脚本引用、补齐同主干 `SHA` 幂等熔断与连续失败止血机制、消除 YAML/环境/OOM 故障，打通上游全量回执到下游包发布的验证闭环。
5. **退役清退（Retire & Delete）**：按受控 Chore 切片分批物理删除长期 `0` 运行诊断工作流、已完成过渡使命的全跳过预览工作流，以及配套死脚本、孤立夹具与过时元测试。

<a id="workflow-disposition-baseline"></a>
### 3. 全仓现存工作流归属与处置基线表

基于当前 `main` 分支（含 `#7734` 系列、`#7870` 静态证明清理及 `#7997` 将 `rust-full.yml` 自原 20 个工作流基线独立拆流后的全部 21 个 `.github/workflows/*.yml` 文件），确立以下权威处置基线：

| 工作流文件 | 当前触发入口 | 门禁属性与主责角色 | 处置分档 | 收敛目标与执行边界 |
| --- | --- | --- | --- | --- |
| `pr-boundary-gate.yml` | `pull_request` | Required 秒级切片、Crate 白名单与架构环守卫 | **保留守卫（Keep）** | 维持零改动契约 Draft 免检短路与常规 PR 秒级前置阻断 |
| `rust.yml` | `push[main]`, `pull_request` | Required 主门禁（`fast-preflight`、`baseline`、按需 Rust/Web、`required-gate`） | **保留守卫 + 条件收窄 + 内嵌死节点退役** | 保留核心增量门禁；按 SOP 退役内嵌 `pr-fast-preview-plan` / `pr-governance-preview` 过渡节点，收敛误升 `scope=full` 源与 Draft 假失败噪音 |
| `wasm-determinism-gate.yml` | `pull_request`（精确 `paths`） | 内建 WASM 候选产物跨环境确定性门禁 | **保留守卫（Keep）** | 维持精确路径触发与确定性摘要比对 |
| `ci-base-images.yml` | `pull_request`（精确 `paths`） | CI 预构建基础镜像验证与发布 | **保留守卫（Keep）** | 维持底座目录与脚本路径过滤触发 |
| `codeql.yml` | `pull_request`, `schedule`, `workflow_dispatch` | `CodeQL Advisory`（无合并否决权，历史 1.24 万次运行中 PR 侧零漏洞阻断且包装器故障频发） | **降频外迁（Demote）** | 移除日常 `pull_request` 陪跑触发，收敛至 `main` 定时与手动基线扫描，独立推进安全面板存量告警分流清零 |
| `rust-full.yml` | `schedule`, `workflow_dispatch` | 主干周期/候选完整回归与 `explicit-full-gate` 发布资格回执生产（`#7997` 拆出） | **止血加固（Fix & Circuit-Break）** | 对齐拆流后 `ci-full-result.py` 工作流身份查询，固化同主干 `SHA` 已成功/已确认失败幂等熔断，消除无效重复重跑与下游断流 |
| `ecs-packages.yml` | `workflow_dispatch` | ECS 预览包构建、冷启动 smoke 与 OSS 发布（经 `ecs-preview-release.py` 核验全量回执） | **止血加固（Fix & Circuit-Break）** | 维持受控手动触发，联动 `rust-full.yml` 恢复上游全量资格校验稳定闭环 |
| `release-packages.yml` | `push[tags]`, `workflow_dispatch` | 正式版多门禁校验与跨平台安装包组装（调用 `ci-full-result.py verify`） | **止血加固（Fix & Circuit-Break）** | 清理历史环境/OOM 脆弱点并对齐 `rust-full.yml` 全量回执验证，保障发版标签一次跑通 |
| `testnet-packages.yml` | `workflow_dispatch` | 测试网多平台打包管线（调用 `ci-full-result.py verify --allow-candidate-source`） | **止血加固（Fix & Circuit-Break）** | 收敛重型 Thin LTO 内存占用与跨平台组装稳定性，保持候选源全量资格校验 |
| `rust-cache.yml` | `schedule`, `workflow_dispatch` | 可信 `main` 原生依赖、组件镜像与浏览器下载归档缓存预热 writer | **条件收窄（Narrow Scope）** | 维持仅 `main` 可写与 20 GB 预算准入；按需收敛同 `SHA` 无变更重复预热并随退役消费者清理死缓存族 |
| `hosted-login-linux-build.yml` | `workflow_dispatch` | Hosted Login Linux 包按需构建与发布依赖预热 | **保留守卫（Keep，按需手动）** | 维持纯手动零日常陪跑，随 Hosted 发行需求维护 |
| `storage-acceptance.yml` | `workflow_dispatch` | 存储容量与全节点长场景专项验收 | **保留守卫（Keep，按需手动）** | 维持纯手动专项入口，不挂载日常 PR |
| `daily-github-release.yml` | `workflow_dispatch` | 按需日期标签 GitHub Release 创建 | **保留守卫（Keep，按需手动）** | 维持纯手动发版辅助入口 |
| `pages.yml` | `workflow_dispatch` | 静态站点手动部署 | **保留守卫（Keep，按需手动）** | 维持纯手动部署入口 |
| `pr-fast-preview.yml` | `pull_request`（标签门控） | 历史策略迁移只读性能预览（累计 176 次运行全跳过、`0` 失败） | **退役清退（Retire & Delete）** | 过渡对照使命已结束；连同 `rust.yml` 内预览节点及配套预览脚本/单测分批物理下线 |
| `ecs-build-metrics.yml` | `workflow_dispatch` | 一次性 ECS 原生编译并发对比度量（历史 `0` 次运行） | **退役清退（Retire & Delete）** | 无活跃消费方；连同专属度量胶水与过时合约引用物理下线 |
| `codeql-rust-model-diagnostic.yml` | `workflow_dispatch` | CodeQL Rust 公共模型专项性能探针（历史 `0` 次运行） | **退役清退（Retire & Delete）** | 阶段性探针使命已结束；核查 `scripts/security/` 关联引用后物理下线 |
| `_reusable-rust-ordinary-builds.yml`<br>`_reusable-rust-formal-debug-builds.yml`<br>`_reusable-package-native.yml`<br>`_reusable-package-web-dist.yml` | `workflow_call` | 由 `rust.yml`、`rust-full.yml` 及各 `*-packages.yml` 复用的构建与打包子工作流 | **保留守卫（随调用方演进）** | 仅响应受控 caller 调用，不独立触发；仅当全部上游 caller 解绑后才允许连带清理 |

---

<a id="five-step-slimming-sop"></a>
## 三、跨版本安全退场标准操作流程（5-Step Slimming SOP）

由于本仓门禁规划器、结果判定器与治理红线测试均从事件受信基线（`origin/main` 的 `policy_sha`）加载执行，且每个维护 PR 受 `[Slice: Chore]` 硬边界约束，所有工作流/Job 降频、收窄与退役必须按以下五步规程推进：

### Step 1 — 遥测取证与全链路消费者盘点

1. 拉取目标工作流/Job 的近期运行记录，量化记录运行次数、累计 Runner 核时/计费分钟、关键路径墙钟影响与失败根因分类。
2. 对照下方[全链路消费者核查清单模板](#consumer-audit-checklist-template)，使用 `rg` 在全仓（含 `.github/`、`scripts/`、`tools/**`、`crates/**`、`doc/`）及仓库分支保护配置中逐项排查引用，形成完整待改文件集并确认是否满足单切片行数上限。

### Step 2 — 受信验证器兼容先行（必要时独立首片）

1. 区分候选单 PR 可直改项与 `policy_sha` 硬约束项：
   - **单 PR 原子演进**：目标改动仅涉及 `EVOLVING_POLICY_TESTS`（如 `ci-workflow.test.py`、`ci-workflow-core-part*.test.py`、`plan-rust-required-scope.test.py` 等演进套件）中的常规拓扑、镜像或投影断言，且未破坏 `FIXED_TESTS` 红线与旧版 `required-gate` 校验时，直接在单个 `[Slice: Chore]` PR 内同步完成实现与测试更新，**禁止机械拆出过渡微 PR**。
   - **跨版本兼容首片（`PR-A -> PR-B`）**：若待删减/迁移的 Job 或逻辑组被当前 `origin/main` 的 `scripts/ci-required-result.py`、`scripts/ci-full-result.py`、`scripts/ci-python-control-contracts.py`（`FIXED_TESTS`）或非演进契约硬性要求存在，必须先提交 `PR-A` 在受信验证器中落地**显式“已声明退役/离线节点兼容映射”或递增 `*_version` 能力开关**。
2. **严守 fail-closed 边界**：兼容映射仅对配置中显式登记为退役/合并/离线的精确节点放行 `skipped` 或缺席；任何未声明的节点缺失、取消、超时或执行失败必须继续阻断门禁，且不在 `PR-A` 提前写入依赖 `PR-B` 才成立的新断言。

### Step 3 — 承接路径双态实证（针对降频/迁移项）

从日常 `pull_request` 降频至 `main` 定时/手动，或从独立 Job 归并至常驻宿主 Job 的检查，在切断原高频入口前必须完成两态核验：
1. **主干定时/维护路径实证**：确认目标载体在 `main` 定时或维护模式下具备真实非空检查库存、只读/可写缓存权限隔离及完整结果上传能力；
2. **指定候选源全量/手动路径实证**：确认通过 `source_ref` 或等效候选验证入口触发时，目标检查能针对指定源码真实执行并在失败时可靠返回非零终态，不将 `disabled`、`not_applicable` 或空库存误判为验证通过。

### Step 4 — 受控切片物理清理与棘轮收敛

1. **严守切片与并发红线**：每个清理 PR 严格使用 `[Slice: Chore]`、`Allowed-Crates: none`，剔除锁文件与静态夹具后的增删总行数控制在 `<= 1,200` 行以内；触碰 `rust.yml`、`ci-required-scope.json`、`plan-rust-required-scope.py` 等共享控制面热点时，同一子方向远端同时至多保持 **1 个活跃在途开放 PR**。
2. **原子清理与棘轮下调**：同批删除目标工作流 YAML、专属死脚本、孤立测试夹具及已失效的专属元测试；同步清理 `scripts/ci-required-scope.json`（确保退役 `match` 在候选树匹配 `0` 个文件）、`scripts/security/codeql-plan.py` 与 `scripts/check-ci-scope-paths.py` 路由，保持 `git ls-tree -rz HEAD` 零未登记输入，并顺势压降相关硬编码数量或超时棘轮。
3. **文档与保护规则同步**：同批刷新 `doc/testing/ci/`、`testing-manual.md` 及 `.agents/skills/` 中的运行态说明与过期绕行口诀；若涉及 GitHub 分支保护 Required Status Checks 增删改名，须在获得明确授权后按[开发流程规范 §1](../../engineering/workflow/source-of-truth.md#1-适用范围与规则边界)同步更新保护配置并读回确认。

### Step 5 — 瘦身效果复测与闭环归档

切片合入 `main` 后，基于真实生产运行核验闭环：
1. 核对日常 PR 五阶段关键路径墙钟耗时、累计 Runner 计费分钟及队列取消率变化；
2. 核对 `rust-full.yml` 主干健康状态（`ci-full-result.py health`）与下游发版资格校验（`ci-full-result.py verify` 及 `ecs-packages.yml`、`release-packages.yml`、`testnet-packages.yml`）无断流、无未知路径阻断；
3. 在关联 Issue 记录基线 Run ID 与合入后观测结论完成归档，再开启下一批瘦身切片。

---

<a id="consumer-audit-checklist-template"></a>
### 附：全链路消费者核查清单模板（Consumer Audit Checklist）

在发起任何 CI 降频、条件收窄或退役 PR 前，复制以下清单逐项核查并在 Issue/PR 说明命中情况：

```markdown
### CI 节点变更全链路消费者核查清单
- [ ] **1. 工作流拓扑与跨文件引用**：已排查 `.github/workflows/*.yml` 中的 `needs:`、Job/Step `if:`、`uses: ./.github/workflows/_reusable-*`、artifact 上传/下载名及并发组引用。
- [ ] **2. 选测与受控路径配置**：已核对 `scripts/ci-required-scope.json`（`groups`、`group_jobs`、`rules`、`scoped_control_paths`、`python_control_contracts`、`workflow_governance_python_tests`）、`scripts/plan-rust-required-scope.py` 及 `scripts/ci-contract-jobs.py --check`。
- [ ] **3. 门禁汇总与全量回执校验器**：已核对 `scripts/ci-required-result.py`、`scripts/ci-full-result.py` 中的工作流文件名/ID、`definition_digest` 输入清单与必需状态集合，确认旧 `policy_sha` 首跑不会死锁。
- [ ] **4. 受信基线测试分层**：已核对 `scripts/ci-python-control-contracts.py` 的 `FIXED_TESTS` 与 `EVOLVING_POLICY_TESTS`（完成本地 `local-governance` 或跨版本 `FIXED_TESTS` 校验）。
- [ ] **5. 安全规划与全树路径门禁**：已运行 `python3 scripts/check-ci-scope-paths.py` 与 `python3 scripts/security/codeql-plan.test.py`，确认全树零未知路径且未残留悬空引用。
- [ ] **6. 下游打包、发布与缓存链路**：已核对 `ecs-packages.yml`（`scripts/ecs-preview-release.py`）、`release-packages.yml`、`testnet-packages.yml`、`hosted-login-linux-build.yml` 与 `rust-cache.yml` 的产物/回执/缓存族依赖。
- [ ] **7. 仓库分支保护与运营变量**：已核对目标检查是否属于 GitHub 分支保护 Required Status Checks、Rulesets 或依赖特定 Repository Variables / Environments。
- [ ] **8. 跨目录工作流自检单测**：已用 `rg` 全仓检索 `scripts/`、`tools/**`、`crates/**` 下直接解析 `.github/workflows/` 或 `ci-required-scope.json` 的 Python / Shell / Rust 测试。
- [ ] **9. 真值文档与 Agent 技能同步**：已同步更新 `doc/testing/ci/`、`testing-manual.md` 及 `.agents/skills/` 中的运行态描述，清理已失效的历史过渡绕行指令。
```
