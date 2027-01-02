# CI 瘦身治理原则、分级裁剪方案与安全退场标准流程

- 状态：active
- 专业 owner：`repository_health_engineer`；涉及门禁判定、受信 `policy_sha` 边界或分支保护变更时由独立评审者审读
- 通用流程与切片规范：[开发流程规范](../../engineering/workflow/source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](../../engineering/workflow/pr-slicing-and-circuit-breaker.md)
- 配对工程需求与系统设计：[CI 瘦身、同源熔断与安全退场需求](ci-slimming-and-retirement.prd.md)、[CI 瘦身、同源熔断与安全退场系统设计](ci-slimming-and-retirement.design.md)
- 分层选测与控制面设计：[CI 分级执行 PRD](ci-tiered-execution.prd.md)、[CI 分级执行设计](ci-tiered-execution.design.md)、[PR 快速反馈与周期完整回归设计](ci-pr-fast-and-periodic-full-design.md)、[CI 控制面通用引擎与业务策略解耦](ci-engine-and-policy-decoupling.design.md)、[版本化 CI 独立基础包与五层防回退设计](ci-versioned-foundation-package.design.md)
- 安全扫描与测试操作入口：[CodeQL 设计](codeql-integration.design.md)、[CodeQL 操作与排障](codeql-operations.md)、[testing-manual.md](../../../testing-manual.md)、[CI 实施与验证手册](ci-execution-validation.manual.md)

## 定位与权威边界

本文是仓库 **CI 成本信噪比评估、门禁准入/准出红线、元治理防自锁约束、全仓工作流分级处置基线与跨版本安全退场流程** 的唯一权威规范（Canonical Authority）。

- **职责分工**：`ci-tiered-execution.*` 与 `ci-pr-fast-and-periodic-full-design.md` 定义已生效门禁的分层选测、缓存与汇总合同；`codeql-*` 定义 CodeQL 提取、查询与告警处置合同；本文定义哪些检查允许留在高频路径、哪些必须降频/收窄/止血/退役，以及如何在不破坏受信 `BASE`（`policy_sha`）隔离的前提下安全退场。
- **生效与实施边界**：本文不直接解除当前生效的 GitHub 分支保护/Rulesets 或替代工作流代码变更。下文处置基线中的待降频、待收窄、待止血与待退役项，均须按[第三节五步安全退场 SOP](#five-step-slimming-sop) 另行分批交付代码或 `[Slice: Chore]` PR，并在对应切片合入 `main` 时同步刷新相关运行态文档。

---

<a id="principles"></a>
## 一、CI 瘦身与门禁准入/准出原则（Principles）

### 1. 真实缺陷信噪比优先（Signal-over-Ceremony）

- **准入条件**：进入 `pull_request` 同步必跑路径的门禁，必须具备可验证的真实业务代码、架构边界、格式、构建或确定性缺陷拦截价值，且结果直接参与合并阻断裁决。
- **准出红线**：明确声明无合并拦截权（`no merge authority` / 纯 advisory）、在 PR 同步阶段长期零真实业务阻断，或长期积压未处置告警而工作流失败主要源于包装器/规划脚本异常的任务（如日常 PR 上的 `CodeQL Advisory`），不得继续挂载在 `pull_request` 同步路径高频陪跑。将其降频外迁仅改变高频触发位置，**不否定扫描或验证本身的工程/安全价值**——须按 Step 3 先确认 `main` 定时与受控手动入口有效承接并明确新增/存量告警归属后，再移除日常 PR 陪跑入口。

### 2. 快慢分层与同源熔断止血（Fast-Gate First & Same-SHA Circuit Breaker）

- **秒级前置阻断**：轻量守卫（`pr-boundary-gate.yml`、`rust.yml` 的 `fast-preflight`）固定前置执行，在半分钟级拦截越界切片、元数据缺失与 `rustfmt` 错误，阻断下游重型编译与分片矩阵空跑。
- **同主干 SHA 幂等熔断与健康合同对齐**：重型定时全量任务（`rust-full.yml`）在维持活跃变更期 4 小时目标 cadence 与在途运行去重的基础上，按完整验证身份 `(source_sha, policy_sha, definition_digest, workflow_id)` 执行同源幂等判定：
  1. **同源已成功抑制**：当 `main` 无新提交且同一完整验证身份在 `24h` 日级保鲜窗（`SAME_SHA_FRESHNESS_SECONDS = 86400`）内已存在真实成功 `oasis7.ci-full-result/v1` 回执时，`periodic-admission` 输出显式 `same_sha_verified` 观察回执并跳过重复重回归；`scripts/ci-full-result.py::health()` 同步识别 `24h` 无新提交窗口内的有效 `same_sha_verified` 观察（不因原 `5h` 启动间隔阈值误报 stale），而发布校验 `ci-full-result.py::verify()` 继续严格核验 30 天内真实全量成功回执（绝不将跳过观察产物本身视为发布资格；手动 `workflow_dispatch` 始终允许强制重验）。
  2. **确定性失败熔断与瞬态退避**：同一完整验证身份已确认为代码、配置或缺失脚本导致的确定性失败且 `main` 无新提交时，后续 cron 时隙熔断跳过重复重跑（`deterministic_failure_circuit_break`），**同时 `health()` 与 `verify()` 持续保持失败（red）状态**，直至新提交合入或人工修复重跑成功；平台/网络瞬态故障（`timed_out`/`cancelled`/`startup_failure` 或无失败 step 的 runner 丢失）仅允许有界单次重试后熔断（`transient_failure_circuit_break`），严禁用熔断跳过掩盖主线不健康。
- **连续失败止血**：定时全量或发版前置链路因缺失脚本、镜像漂移、YAML 语法错误或 OOM 连续失败并阻塞下游（如 `ecs-packages.yml`、`release-packages.yml`、`testnet-packages.yml`）时，必须优先止血修复或显式收口故障分支入口，禁止无人值守连续空转烧算力。

### 3. 严防元治理自锁与过度设计（Zero Self-Locking Meta-Tests）

- **禁止自锁模式**：严禁新增锁死候选分支旧测试函数名精确清单、依赖源码或 YAML 绝对行号/词法位置游标、在 `policy_sha` 侧冻结演进态 Job `needs:` 快照与静态分片耗时表，或引入无实测业务缺陷命中收益的高复杂度静态隔离证明链路。
- **受信元测试边界**：`policy_sha` 强制执行的 `FIXED_TESTS` 与门禁结果校验器只守外部契约与单调安全不变量——未知路径 `UnknownInputsError` fail-closed、跨分支缓存写隔离、门禁回执防伪造与失败不吞没、分片集合划分完整性（非空、有序、无交集、并集等于不可变测试清单）及可执行 Job 显式声明 `timeout-minutes`。常规工作流拓扑、容器镜像与归并演进统一由候选侧 `EVOLVING_POLICY_TESTS` 同 PR 验证，不得阻碍对冗余 CI 自身的删减重构。

### 4. 死流与坏流定期清退（Zero Zombie Workflows & Clean Signal）

- **清退调查与准出红线**：满足以下任一特征的工作流或独立过渡 Job 进入清退核查或止血队列（执行删除前须按 Step 1 核查是否存在未结验收义务、拆流前历史运行或仍受技术合同保护的本地 CLI 脚本，仅物理移除已无使命的工作流包装器与死代码）：
  1. **零运行死流**：合入主干后累计 `0` 次运行，且经核查无在途验收单、无在册发布/演练消费方的工作流；
  2. **零命中全跳过过渡流**：滚动窗口内累计触发 `>= 50` 次全部跳过且 `0` 次真实业务缺陷拦截、已完成历史策略迁移对照使命的预览工作流与内嵌预览节点；
  3. **长期高败坏流**：历史失败率 `> 50%` 且根因集中于 YAML 语法损坏、已移除脚本引用或固定环境/OOM 故障的工作流（有真实发布消费者则按止血加固修复并补齐预检，无消费者则退役）。
- **状态语义清洁与转换不变量**：Draft PR 应跳过重型算力并消除常驻节点人为制造的大面积假失败噪音；任何调整 Draft 跳过语义的实现，必须覆盖 **`Draft 新建/推送` → `ready_for_review` → `Ready 后新推送` → `converted_to_draft` → `已选中必要任务意外 skipped`** 五类状态转换回归，确保转为 Ready 后强制针对当前最新 `HEAD` `SHA` 完整执行必要检查（严禁沿用草稿态跳过结果或旧 `HEAD` 绿灯放行），并与分支保护配置保持一致阻断。

---

<a id="classification-and-slimming-scheme"></a>
## 二、量化评估口径与五档分级裁剪方案（Classification & Slimming Scheme）

<a id="evaluation-matrix"></a>
### 1. 四维量化评估矩阵

对存量巡检与新增门禁提案，统一在固定滚动窗口（默认近 30 天或最近 200 次已完成运行；样本不足 `< 20` 次时标注 `sample_insufficient` 并结合全历史记录核查）采集 GitHub Actions 遥测。评估普通 PR 墙钟延迟（P50/P95）时将 `oasis7-priority-linux` 付费快车道样本独立分层以免掩盖免费队列真实排队/执行耗时，但在核算全仓总算力与计费成本时完整计入所有 Runner 池。命中下表预警信号即触发 Step 1 消费者与义务盘点（预警用于启动分级治理，不自动豁免安全或正确性义务）：

| 评估维度 | 统计口径与取证来源 | 瘦身/准出调查预警信号 |
| --- | --- | --- |
| **触发频次** | 日均及每 PR 唤醒次数；区分真实执行与拉起 Runner 后全跳过空跑（`gh run list` / `jobs`） | 无 `paths` 或标签前置过滤，在无关 PR 上高频启动空壳规划器或陪跑 |
| **单次累计 Runner 耗时** | 分别记录单 Job 墙钟耗时（P50/P95）、原始累计 Runner 分钟、跨平台折算计费分钟（Linux `1x`、Windows `2x`、macOS `10x`）及五阶段 `E2E` 关键路径边际增量 | 高倍率平台被普通改动连带唤醒，或单次消耗数小时算力却不在合并关键路径产出有效信号 |
| **历史真实业务缺陷拦截数** | 按根因去重后的真实代码逻辑、协议兼容、WASM 确定性、打包、安全或格式违规拦截次数 | 观测窗口内真实业务拦截数为 `0`，或覆盖义务已被上游轻量门禁完整包含 |
| **自锁/环境/超时假阳性占比** | 元治理快照自锁、包装器脚本异常、容器/APT 工具漂移、`timeout-minutes` 临界强杀占非成功运行的比例 | 假阳性与自锁占比 `>= 30%`，开发排障与重跑成本显著倒挂于真实拦截收益 |

<a id="five-tier-disposition"></a>
### 2. 五档标准化处置方案

依据四维评估与验证义务核查结果，全仓工作流与 Job 统一归入五档处置：

1. **保留守卫（Keep）**：低成本高拦截率前置门禁、按需增量目标单测、精确路径过滤确定性门禁及仍有明确人工运维用途的纯手动入口（如 `pr-boundary-gate.yml`、`rust.yml` 的 `fast-preflight` / 定向 `baseline` / `rust-baseline` / `oasis7-required`、`wasm-determinism-gate.yml`、`ci-base-images.yml`）。保留现有阻断或按需入口，持续维护耗时与超时棘轮。
2. **降频外迁（Demote）**：将无合并否决权或 PR 同步阶段零真实阻断的高频陪跑检查从 `pull_request` 移出，收敛至 `main` 定时或受控 `workflow_dispatch`（典型代表：`codeql.yml` 的日常 PR 同步触发及非核心长尾组合）。
3. **条件收窄（Narrow Scope）**：消除规划器不必要回退 `scope=full` 的触发源，并在工作流或 Job 入口前置 `paths`、事件类型与标签条件，避免拉起无实际执行负载的空壳规划器或重复预热无变更缓存。
4. **止血加固（Fix & Circuit-Break）**：修复定时全量与发布打包链路中的失效工作流/脚本引用、补齐同主干 `SHA` 幂等熔断与 `health()` 合同同步、消除 YAML/环境/OOM 故障，打通上游全量回执到下游包发布的验证闭环。
5. **退役清退（Retire & Delete）**：在核实无未结验收义务并保留仍有效的离线本地 CLI 合同后，按受控 Chore 切片分批物理删除长期 `0` 运行工作流包装器、已完成过渡使命的全跳过预览工作流，以及配套死脚本、孤立夹具与过时元测试。

<a id="workflow-disposition-baseline"></a>
### 3. 全仓现存工作流归属与处置基线表

以下基线对应 `main` 分支提交 `b73d568bfa`（含 `#7734` 系列、`#7870` 静态证明清理及 `#7997` 将 `rust-full.yml` 自原 20 个工作流拆流后的全部 21 个 `.github/workflows/*.yml` 文件；历史运行统计取自 #8025 全仓三万余次 Actions 运行审计）。**Wave 1–3 收口状态**：随着 `#8043` 物理删除 `pr-fast-preview.yml`、`ecs-build-metrics.yml` 与 `codeql-rust-model-diagnostic.yml`（一度收敛至 18 个），叠加后续新增受控主干产物缓存预热（`ordinary-cache.yml` + `_reusable-ordinary-cache-retry.yml`）与标签空跑自动清理（`rust-label-noop-cleanup.yml`），当前基线 `5957881a` 下 `.github/workflows/*.yml` 活跃工作流共 **21 个**（含 16 个独立触发工作流与 5 个 `_reusable-*.yml`），且 `#8041`、`#8042`、`#8043`、`#8044`、`#8066`、`#7554`、`#6170` 等代码切片均已合入 `main`。表中“门禁属性”描述工作流在仓库分层体系中的逻辑角色；实际生效的 GitHub 分支保护 / Rulesets Required Status Checks 名称在改动前须实时读回确认，不以静态表格替代远端设置核验：

| 工作流文件 | 当前触发入口 | 门禁属性与主责角色 | 处置分档 | 收敛目标与执行边界 |
| --- | --- | --- | --- | --- |
| `pr-boundary-gate.yml` | `pull_request` | 秒级切片、Crate 白名单与架构环前置守卫 | **保留守卫（Keep）** | 维持零改动契约 Draft 免检短路与常规 PR 秒级前置阻断 |
| `rust.yml` | `push[main]`, `pull_request[main]` | 核心门禁主工作流（`fast-preflight`、`baseline`、按需 Rust/Web、汇总 `required-gate`） | **保留守卫 + 条件收窄 + 内嵌死节点已退役** | 保留核心增量门禁与 `required-gate`；已按 `#8043` 退役内嵌 `pr-fast-preview-plan` / `pr-fast-preview` / `pr-governance-preview` 过渡节点，收敛误升 `scope=full` 源与 Draft 假失败噪音 |
| `wasm-determinism-gate.yml` | `pull_request[main, paths]`, `workflow_dispatch` | 内建 WASM 候选产物跨环境确定性门禁与外部摘要核验 | **保留守卫（Keep）** | 维持精确路径触发、手动外部证据导入核验与确定性摘要比对 |
| `ci-base-images.yml` | `pull_request[paths]`, `schedule`, `workflow_dispatch` | CI 预构建基础镜像验证、周频维护与发布 | **保留守卫（Keep）** | 维持底座目录/脚本路径过滤触发及主干周频/手动镜像维护 |
| `codeql.yml` | `schedule`, `workflow_dispatch` | `CodeQL Advisory`（无合并否决权，累计逾 1.24 万次运行中 PR 侧零合并阻断且包装器异常频发） | **降频外迁（Demote，已完成）** | 已按 Step 3 核实 `main` 定时（Rust 日频、非 Rust 六小时频、extended 日频）与手动扫描承接有效并移除日常 `pull_request` 陪跑触发，按语言 owner 分流处置新增与存量告警 |
| `rust-full.yml` | `schedule`, `workflow_dispatch` | 主干周期/候选完整回归与 `explicit-full-gate` 发布资格回执生产（`#7997` 拆出） | **止血加固 + 容器化（已完成 `#8041` / `#8066 PR 2/2`）** | 已对齐拆流后 `ci-full-result.py` 工作流身份查询，落地同主干 `SHA` 幂等熔断与 `health()` 保鲜判定（`#8041`）；`candidate-full-regression` 已迁入 `ci-rust-full-regression` 只读容器（`cache-mode: read`、零 Docker socket，`#8066 PR 2/2`） |
| `ecs-packages.yml` | `workflow_dispatch` | ECS 预览包构建、冷启动 smoke 与 OSS 发布（经 `ecs-preview-release.py` 核验全量回执） | **止血加固（Fix & Circuit-Break）** | 维持受控手动触发，联动 `rust-full.yml` 恢复上游全量资格校验稳定闭环 |
| `release-packages.yml` | `push[tags]`, `workflow_dispatch` | 正式版多门禁校验与跨平台安装包组装（调用 `ci-full-result.py verify`） | **止血加固 + 容器化（`#7554` 已完成）** | 已完成 `release_gate_runtime_sync` 容器化并移除裸机回退（`#7554`）；继续对齐 `rust-full.yml` 全量回执验证，保障发版标签一次跑通 |
| `testnet-packages.yml` | `workflow_dispatch` | 测试网多平台打包管线（调用 `ci-full-result.py verify --allow-candidate-source`） | **止血加固（Fix & Circuit-Break）** | 收敛重型 Thin LTO 内存占用与跨平台组装稳定性，保持候选源全量资格校验 |
| `rust-cache.yml` | `schedule`, `workflow_dispatch` | 可信 `main` 原生依赖、组件镜像与浏览器下载归档缓存预热 writer | **条件收窄 + 容器化（已完成 `#8044` PR 1/3–3/3 / `#6170`）** | 维持仅 `main` 可写与 30 GB 预算准入；已完成同 `SHA` 幂等收敛并退役 `worker-build-cache` 与裸机 `shared-native-cache`（`#8044` / `#6170`），剩余缓存作业已 100% 容器化 |
| `ordinary-cache.yml` | `push[main]`, `schedule` | 可信 `main` 普通工作区编译产物缓存预热与容量复核入口 | **保留守卫（Keep，仅主干/定时）** | 仅在 `main` 推送与半小时定时窗口运行，遵守 30 GB 缓存容量预算，零日常 `pull_request` 陪跑 |
| `rust-label-noop-cleanup.yml` | `workflow_run[Rust]`, `workflow_dispatch` | 清理开放 PR 上因标签事件触发而整单跳过的 `Rust` 空跑记录 | **保留守卫（Keep，事件后置清理）** | 仅在 `Rust` 工作流完成后按跳过判定回收无实质作业噪音记录，不阻塞任何门禁关键路径 |
| `hosted-login-linux-build.yml` | `workflow_dispatch` | Hosted Login Linux 包按需构建与发布依赖预热 | **保留守卫（Keep，按需手动）** | 维持纯手动零日常陪跑，随 Hosted 发行需求维护 |
| `storage-acceptance.yml` | `workflow_dispatch` | 存储容量与全节点长场景专项验收 | **保留守卫（Keep，已退役 `#8066 PR 1/2`）** | 维持纯手动专项入口，不挂载日常 PR；已按 `#8066 PR 1/2` 退役 `attempt-release-reference` 对照节点 |
| `daily-github-release.yml` | `workflow_dispatch` | 按需日期标签 GitHub Release 创建 | **保留守卫（Keep，按需手动）** | 维持纯手动发版辅助入口 |
| `pages.yml` | `workflow_dispatch` | 静态站点手动部署 | **保留守卫（Keep，按需手动）** | 维持纯手动部署入口 |
| `pr-fast-preview.yml` | `pull_request[main]`（标签门控） | 历史策略迁移只读性能预览（累计 176 次运行全跳过、`0` 失败） | **已退役删除（Retired & Deleted，#8043）** | 已按 `#8043` 下线并删除 `.github/workflows/pr-fast-preview.yml`、`rust.yml::pr-governance-preview` 预览节点及专属预览脚本与单测（`ci-fast-preview.py`、`ci-governance-preview.py` 及其单测） |
| `ecs-build-metrics.yml` | `workflow_dispatch` | 一次性 ECS 原生编译并发对比度量（历史 `0` 次运行） | **已退役删除（Retired & Deleted，#8043）** | 已下线工作流包装器、已退役 `scripts/ci-ecs-build-metrics.py`、已退役 `scripts/tests/ci-ecs-build-metrics.test.py` 及对应合约引用 |
| `codeql-rust-model-diagnostic.yml` | `workflow_dispatch` | CodeQL Rust 公共模型专项性能探针工作流（历史 `0` 次运行） | **退役清退（Retire & Delete，已完成 / `#8043`）** | 已按 `#8043` 下线并删除 `.github/workflows/codeql-rust-model-diagnostic.yml` 工作流入口；仍受 `codeql-rust-extraction-and-coverage.md` 约束的本地 `scripts/security/codeql-rust-model-diagnostic.py` CLI 诊断脚本按其技术合同独立保留 |
| `_reusable-rust-ordinary-builds.yml`<br>`_reusable-rust-formal-debug-builds.yml`<br>`_reusable-ordinary-cache-retry.yml`<br>`_reusable-package-native.yml`<br>`_reusable-package-web-dist.yml` | `workflow_call` | 由 `rust.yml`、`rust-full.yml`、`ordinary-cache.yml` 及各 `*-packages.yml` 复用的构建、缓存容量复核与打包子工作流 | **保留守卫（随调用方演进）** | 仅响应受控 caller 调用，不独立触发；仅当全部上游 caller 解绑后才允许连带清理 |

---

<a id="five-step-slimming-sop"></a>
## 三、跨版本安全退场标准操作流程（5-Step Slimming SOP）

由于本仓门禁规划器、结果判定器与治理红线测试均从事件受信基线（`origin/main` 的 `policy_sha`）加载执行，且每个维护 PR 受 `[Slice: Chore]` 硬边界约束，所有工作流/Job 降频、收窄与退役必须按以下五步规程推进：

### Step 1 — 遥测取证、义务核查与全链路消费者盘点

1. 拉取目标工作流/Job 的运行历史（含拆流前关联记录），量化记录运行次数、墙钟耗时、累计 Runner 核时/计费分钟、关键路径边际影响与失败根因分类，并核查是否存在未关闭的验收 Issue 或仍有效的本地诊断 CLI 合同。
2. 逐项建立**验证义务去向映射**——明确原检查覆盖的真实用例、target/features、平台与失败阻断语义是**（a）并入常驻宿主保留**、**（b）外迁至 `main` 定时/手动完整层**，还是**（c）因被测对象已删除、上游已等价覆盖或经专业 owner 明确批准而撤销**。
3. 对照下方[全链路消费者核查清单模板](#consumer-audit-checklist-template)，使用 `rg` 在全仓（含 `.github/`、`scripts/`、`tools/**`、`crates/**`、`doc/`）及仓库分支保护配置中逐项排查引用，形成完整待改文件集并确认单切片行数边界。

### Step 2 — 受信验证器兼容先行（必要时独立首片）

1. 区分候选单 PR 可直改项与 `policy_sha` 硬约束项：
   - **单 PR 原子演进**：目标改动仅涉及 `EVOLVING_POLICY_TESTS`（如 `ci-workflow.test.py`、`ci-workflow-core-part*.test.py` 等演进套件；原 `plan-rust-required-scope*.test.py` 已随 `#10028` 物理退役）中的常规拓扑、镜像或投影断言，且未破坏 `FIXED_TESTS` 红线与旧版 `required-gate` 校验时，直接在单个 `[Slice: Chore]` PR 内同步完成实现与测试更新，**禁止机械拆出过渡微 PR**。
   - **跨版本兼容首片（`PR-A -> PR-B`）**：若待删减/迁移的 Job 或逻辑组被当前 `origin/main` 的 `tools/oasis7-ci/src/verify_gate.rs`、`scripts/ci-full-result.py`、`scripts/ci-tests.sh`（`FIXED_TESTS`）或非演进契约硬性要求存在，必须先提交 `PR-A` 在受信验证器中引入**受控激活的兼容能力（如新 `<capability>_version` 分支或显式退役映射读取逻辑）**。
2. **严守激活门控与 fail-closed 边界**：
   - `PR-A` **不得提前放宽现行门禁**：在可信策略尚未启用新版本号或退役标记前，旧节点的执行与成功要求保持 100% 强制；候选分支不得在 PR 中自授退役豁免。
   - `PR-B` 在可信策略配置中正式启用该版本/退役映射并同步下线或跳过目标节点，同时补齐旧/新双态正例与“未激活却跳过/未知缺失/执行失败仍阻断”的负例；混合版本窗口结束后及时清理不再使用的过渡兼容分支。

### Step 3 — 承接路径双态实证（针对降频/迁移项）

从日常 `pull_request` 降频至 `main` 定时/手动，或从独立 Job 归并至常驻宿主 Job 的检查，在切断原高频入口前必须完成两态覆盖核验：
1. **主干定时/维护路径实证**：核实目标载体在 `main` 定时或维护模式下完整覆盖原定用例/平台/features 库存、保持只读/可写缓存权限隔离并正常产出有效回执或扫描关联；
2. **指定候选源全量/手动路径实证**：核实通过 `source_ref` 或受控候选入口触发时，目标检查能针对指定源码真实执行并在检查失败时可靠传播非零终态，严禁将 `disabled`、`not_applicable`、空库存或跳过回执误判为验证通过。

### Step 4 — 受控切片物理清理与棘轮收敛

1. **严守切片与并发红线**：每个清理 PR 严格使用 `[Slice: Chore]`、`Allowed-Crates: none`，剔除锁文件与静态夹具后的增删总行数控制在 `<= 4,800` 行以内（与 `scripts/governance/pr-boundary-limits.sh` 的 `MAX_LOC_CHORE=4800` 一致）；触碰 `rust.yml`、`ci-required-scope.json`、`tools/oasis7-ci` 原生 planner（原 `plan-rust-required-scope.py` 已随 `#10028` 退役）等共享控制面热点时，同一子方向远端同时至多保持 **1 个活跃在途开放 PR**。
2. **原子清理与棘轮下调**：同批删除目标工作流 YAML、已无独立合同的死脚本、孤立测试夹具及已失效的专属元测试；同步清理 `scripts/ci-required-scope.json`（确保退役 `match` 在候选树匹配 `0` 个文件）、`scripts/security/codeql-plan.py` 与 `scripts/check-ci-scope-paths.py` 路由，保持 `git ls-tree -rz HEAD` 零未登记输入，并顺势压降相关硬编码数量或超时棘轮。
3. **文档与保护规则同步**：同批刷新 `doc/testing/ci/`、`testing-manual.md` 及 `.agents/skills/` 中的运行态说明与过期绕行口诀；若涉及 GitHub 分支保护 / Rulesets Required Status Checks 增删改名，须在获得明确授权后按[开发流程规范 §1](../../engineering/workflow/source-of-truth.md#1-适用范围与规则边界)同步更新保护配置并读回确认。

### Step 5 — 瘦身效果复测、异常回退与闭环归档

切片合入 `main` 后，基于真实生产运行核验闭环：
1. **耗时与覆盖复测**：核对日常 PR 五阶段关键路径墙钟耗时（P50/P95）、累计 Runner 计费分钟及队列取消率变化，确认 Step 1 登记的保留/迁移验证义务真实执行无遗漏；
2. **主干健康与发版消费核验**：核对 `rust-full.yml` 主干健康状态（`ci-full-result.py health`）与下游发版资格校验（`ci-full-result.py verify` 及 `ecs-packages.yml`、`release-packages.yml`、`testnet-packages.yml`）正常闭环；
3. **异常止损与回退触发条件**：若合入后发现意外漏测、应阻断场景被跳过放行、全量回执缺失、`health()` 误报/失真或下游发版校验断流，**立即暂停开启后续裁剪切片**，通过标准修复/回退 PR 恢复已知安全门禁合同并补齐回归测试后，方可继续推进并在关联 Issue 归档前后对比证据。

---

<a id="consumer-audit-checklist-template"></a>
### 附：全链路消费者核查清单模板（Consumer Audit Checklist）

在发起任何 CI 降频、条件收窄或退役 PR 前，复制以下清单逐项核查并在 Issue/PR 说明命中情况：

```markdown
### CI 节点变更全链路消费者核查清单
- [ ] **1. 验证义务去向与未结任务核查**：已检索关联开放 Issue 与技术合同，逐项确认原用例/平台/features 覆盖去向（宿主归并 / `main` 定时手动承接 / 经批准随对象退役），保留仍有效的离线本地诊断 CLI。
- [ ] **2. 工作流拓扑与跨文件引用**：已排查 `.github/workflows/*.yml` 中的 `needs:`、Job/Step `if:`、`uses: ./.github/workflows/_reusable-*`、artifact 上传/下载名及并发组引用。
- [ ] **3. 选测与受控路径配置**：已核对 `scripts/ci-required-scope.json`（`groups`、`group_jobs`、`rules`、`scoped_control_paths`、`python_control_contracts`、`workflow_governance_python_tests`）、`tools/oasis7-ci/src/plan_projection.rs` 及 `scripts/ci-contract-jobs.py --check`。
- [ ] **4. 门禁汇总与全量健康/回执校验器**：已核对 `tools/oasis7-ci/src/verify_gate.rs`、`scripts/ci-full-result.py`（含 `verify`、`health`、`admit-*`）中的工作流文件名/ID、`definition_digest` 输入清单与必需状态集合，确认旧 `policy_sha` 首跑不会死锁且未激活状态保持 fail-closed。
- [ ] **5. 受信基线测试分层**：已核对 `scripts/ci-tests.sh` 的 `FIXED_TESTS` 与 `EVOLVING_POLICY_TESTS`（完成本地 `local-governance` 或跨版本 `FIXED_TESTS` 校验）。
- [ ] **6. 安全规划与全树路径门禁**：已运行 `python3 scripts/check-ci-scope-paths.py` 与 `python3 scripts/security/codeql-plan.test.py`，确认全树零未知路径且未残留悬空引用。
- [ ] **7. 下游打包、发布与缓存链路**：已核对 `ecs-packages.yml`（`scripts/ecs-preview-release.py`）、`release-packages.yml`、`testnet-packages.yml`、`hosted-login-linux-build.yml` 与 `rust-cache.yml` 的产物/回执/缓存族依赖。
- [ ] **8. 仓库分支保护与运营变量**：已实时核对目标检查是否属于 GitHub 分支保护 Required Status Checks、Rulesets 或依赖特定 Repository Variables / Environments。
- [ ] **9. 跨目录工作流自检与文档同步**：已用 `rg` 全仓检索 `scripts/`、`tools/**`、`crates/**` 下的工作流自检单测，并同步更新 `doc/testing/`、`testing-manual.md` 及 `.agents/skills/` 运行态说明。
```
