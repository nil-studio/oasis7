---
name: optimizing-ci
description: Use when analyzing or optimizing oasis7 CI workflows, including reducing job counts, taking paused modules offline, tightening targeted on-demand scope and fail-fast preflight gates, slimming slow jobs via test tiering/fixture optimization/intra-runner parallelism/LPT rebalancing, tuning Cargo build profiles, shrinking cross-job artifacts, pairing host/container caches, migrating jobs to prebuilt CI images, calibrating timeout-minutes ratchets, eliminating two-step trusted-baseline prerequisite micro-PRs, cutting queue/wall-clock or multi-OS billed latency, or narrowing full-scope fallbacks without weakening security or gate invariants. Do not use for routine business test failure debugging.
file_names:
    - references/build-artifact-cache-and-image-acceleration.md
    - references/capacity-budget-and-cancel-waste.md
    - references/job-count-reduction.md
    - references/on-demand-scope-and-preflight.md
    - references/test-slimming-and-intra-job-parallelism.md
    - references/timeout-ratchet-and-headroom.md
    - references/trusted-baseline-and-input-governance.md
---
# optimizing-ci

通用规则见 [开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)。CI 分层与门禁主责合同见 [PR 快速门禁与定期全量设计](../../../doc/testing/ci/ci-pr-fast-and-periodic-full-design.md) 与 [CI 分层执行设计](../../../doc/testing/ci/ci-tiered-execution.design.md)；测试入口与命令语义见 [测试手册](../../../testing-manual.md)。

本 Skill 是仓库通用 CI 优化方法的总入口，详细专题按分册放在 `references/` 下按需读取；本入口只定义共享诊断口径、安全底线、通用验证与分册路由，不另立第二套门禁真值，也不新增任务准入或审批条件。

## 1. 端到端扫描与按优化目标选择分册

### 1.1 端到端 PR 多阶段关键路径扫描与无冲突分批

对 PR 到达可合入状态的端到端耗时做全局提速时，先按五阶段串行 DAG 拆解墙钟关键路径 `E2E ≈ Σ max(Stage_k)`，再定位单点分册：

1. **只打同阶段木桶短板**：依次核查 `Stage 1`（`select` + `fast-preflight`）→ `Stage 2`（`baseline` / `workflow-governance`）→ `Stage 3`（`max(rust-baseline, oasis7-test-build-*)`）→ `Stage 4`（`max(oasis7-required 分片, workspace-support-other, 模块回归)`）→ `Stage 5`（`required-gate`）。单阶段内短于同层最慢并行兄弟的 Job 提速对端到端墙钟收益为 `0`。
2. **按真实拓扑建立分层基线并识别分片盲区**：将近期成功 `pull_request` 运行（剔除 `oasis7-priority-linux`）按实际唤醒拓扑归为 `T1`（轻量治理/JS `~5–11m`）、`T2`（按需 Rust `~16–21m`）、`T3`（宽扇出/`scope=full` `~26–33m`）、`T4`（Formal 进程 `~42–56m`）。排查 `T2` 长尾时须区分三类不同机理：4 分片内单测过重、紧凑预算过宽导致 4 分片塌缩为 2 分片（`COMPACT_ORDINARY_NON_RUNTIME_BUDGET_MS`），以及仅改单个重型包触发 `len(oasis7_required_packages) == 1` 单机 `oasis7-required (all)` 不拆片。
3. **与在途 PR 零文件重叠的正交分批**：仓库在途开放 PR 密集时，优先将跨层优化拆为文件集两两无交集的正交批次并行推进（例如：产物暂存剥离仅改 `scripts/ci-test-artifacts.py`、Viewer JS 回归瘦身仅改 `crates/oasis7_viewer/scripts/*`、重型单测 Mode B 瘦身仅改目标 crate `tests/**`），避开高频争抢的 `.github/workflows/rust.yml` 与 `Cargo.lock` 热点。

### 1.2 分册路由表

先根据瓶颈现象确认优化维度，再只读取对应分册：

| 优化维度 | 典型信号 | 对应分册 |
| --- | --- | --- |
| **减少 Job 数量、下线暂停模块与收敛全量触发** | 单次运行启动过多短耗时 job、暂停推进的子工程仍在持续唤醒高倍率 runner、串行汇总跳数多，或小范围/规则改动频繁退化 `scope=full` | [减少 Job 数量分册](references/job-count-reduction.md) |
| **收紧按需选测边界、多平台切片与前置快速失败** | `scope=targeted` 普通 PR 仍陪跑无关重编译/前端构建、高单价 macOS/Windows 被连带唤醒、格式等低级错误仍空跑多个重编译 job，或同源检查上下游重复执行 | [按需选测与快速失败分册](references/on-demand-scope-and-preflight.md) |
| **单 Job 测试分层瘦身、夹具治理、多核并发与分片重平衡** | 单分片测试执行 `>10m`、`>60s` 重型/双压缩/坏根矩阵在普通 PR 全量陪跑、夹具重复落盘/起子进程或受容器 `/tmp` `overlayfs` 拖慢、4 核 runner 单核串行闲置，或瘦身后 LPT 分片严重偏斜 | [测试瘦身与单机并发分册](references/test-slimming-and-intra-job-parallelism.md) |
| **编译调优、跨 Job 产物瘦身、缓存配对与预制镜像加速** | 单包 release/WASM LTO 编译长尾、误触发无关 Docker WASM 附属构建、`compression-level: 0` 或未剥离 `.symtab` 传输数 GB 测试二进制拖慢下载解压、`ordinary-workspace-v1`/组件缓存频繁 miss 或单侧迁镜像断流、或每分片重复 `apt`/`rustup` 冷启动 | [编译产物缓存与镜像加速分册](references/build-artifact-cache-and-image-acceleration.md) |
| **容量预算、并发配额、缓存池与主干节流** | `cancelled` 占比偏高、低配额 runner 池（如 5 槽位 `macos-15`）排队触顶、20 GB 缓存池膨胀或缓存轮换与 `main-fast` 冷却耦合引发集体冷构建、或需做合入后生产遥测复测 | [容量预算与取消浪费分册](references/capacity-budget-and-cancel-waste.md) |
| **`timeout-minutes` 棘轮收紧、余量校准与多层超时治理** | 漏配默认 `360m` 敞口、合并合约或冷缓存导致 `timeout-minutes` 临界击穿（表现为单 job `cancelled`）、同矩阵轻重分片分化严重，或 Step/脚本/Job 超时倒挂 | [超时棘轮与余量校准分册](references/timeout-ratchet-and-headroom.md) |
| **受信基线不变量、输入路由治理与消除前置微 PR** | 业务拆迁、分片重平衡或工作流迭代频繁被迫先提 1–2 文件的白名单/过渡前置 PR（精确依赖/分片集合拦截、`UnknownInputsError` / CodeQL `unregistered input`、或非演进契约双跑锁死） | [受信基线与输入治理分册](references/trusted-baseline-and-input-governance.md) |

## 2. 所有 CI 优化共享的四条底线

无论优化 job 数量、选测边界、超时上限、编译耗时还是缓存策略，均须同时满足以下约束：

1. **先用真实运行遥测建立可比基线（含跨平台计费倍率与配额槽位）**：通过 `gh run list --workflow Rust` 与 `gh run view <run-id> --json jobs`（剔除 `oasis7-priority-linux` 大规格样本）区分队列等待时间、关键路径单 job 墙钟、冷缓存/重试尾部峰值、原始核时、**GitHub Actions 跨平台折算计费分钟（Linux `1×`、Windows `2×`、macOS `10×`）**与各 OS 并发槽位占用。不为压缩单一指标而明显拉长关键路径墙钟或制造超时假阳性重跑。
2. **严守 `policy_sha` 与 `tested_sha` 权威隔离及 fail-closed**：PR 门禁计划器、结果判定器、缓存写权限和信任锚点必须受控于受信基线（`policy_sha` / `ci-authority`）；候选代码（`tested_sha`）不得在 PR 中自授豁免、覆盖门禁脚本或污染共享缓存。无法静态证明等价覆盖时一律 **fail-closed** 回退保守路径。
3. **混合版本窗口平滑切换（`*_version` 门控与受信红线前置）**：凡改变 job 拓扑、暂停下线状态、产物契约、结果判定或工作流摘要的优化，优先用单调递增的能力版本号（`*_version`）双向门控；受信基线测试与直接门禁结果校验器只写单调边界/集合划分不变量而不锁演进态精确快照，`EVOLVING_POLICY_TESTS`（含 `ci-workflow.test.py`、`plan-rust-required-scope.test.py`、`ci-formal-process.test.py`、缓存/镜像/支持驱动/合约生成等 16 个演进母套件，以及无同名 `.py` 实现脚本的 `<stem>-*.test.py` 纯测试子分片）在 `policy_sha` 侧仅强制执行母套件 `FIXED_TESTS` 红线子集，常规 DAG/镜像拓扑/投影/棘轮断言（含 `ci-workflow-core-part*.test.py` 等拆片）可随实现 **同单 PR 原子更新**，切勿再拆类似 `#7619` 的过渡微 PR；仅当触及 `policy_sha` `FIXED_TESTS` 红线或无全量 `migration` 的独立小脚本契约套件时才拆 `PR-A -> PR-B` 双态前置（且不在 PR-A 提前写入依赖 PR-B 的新断言）。始终保留 `periodic-full` / `candidate-full` 等显式全量证明边界不被快速门禁裁剪侵蚀。
4. **设计先行、同步清理流程惯性、定向快速自检与共享控制面单飞**：调整门禁能力或分层策略前，先同步受影响设计文档（及适用 `O7-REQ-a34ef03b-c8ee-4988-af23-67ad20e65e29` 追踪说明），并同批检索刷新 `.agents/skills/`、`AGENTS.md` 与脚本注释中已过时的多步绕行口诀，防止门禁解除后 Agent 仍惯性空转拆单。工作流与核心控制脚本修改通常触发远端 `scope=full`，本地仅在 `<= 2 min`（`120s`）预算内定向运行直接关联的单个 `TestClass.test_method` 与 PR 边界检查，严禁在本地全量串跑 `ci-workflow*.test.py` 或 `ci-formal-process*.test.py` 全家桶（完整控制套件与跨版本回归统一交由 PR CI `workflow-governance` 验证）；多子项触碰共享控制面文件（`rust.yml`、`ci-required-scope.json`、`plan-rust-required-scope.py`、`ci-workflow.test.py`）时可在本地预备与预审，但远端同时保持至多 **1 个活跃开放 PR**，避免自我变基冲突与双倍全量算力浪费。

## 3. 通用验证与交付要求

- **实施 CI 代码/工作流改动时**：本地仅运行直接触及的轻量检查或单个 `TestClass.test_method`（如 `ci-contract-jobs.py --check` 或 `python3 scripts/tests/ci-workflow-core-partN.test.py <Class.test_case>`，单次 `<= 120s`，禁止本地无过滤全量跑 `ci-workflow.test.py` / 批量串跑 `ci-*.test.py`）、`./scripts/check-pr-boundaries.sh --slice <Slice>` 与收敛时单次 `python3 scripts/check-local.py --profile quick --base-ref origin/main`，完整控制面套件交由 PR CI 验证；涉及门禁判定、权限或信任边界的修改按 [requesting-repo-owned-review](../requesting-repo-owned-review/SKILL.md) 完成独立评审。PR 标题或正文显式声明 `Slice-Type: <Type>`（或 `[Slice: <Type>]`），写清基线 run ID、优化前后指标对比与混合版本生效说明；容量/耗时优化合入后按 [容量预算与取消浪费分册 §3](references/capacity-budget-and-cancel-waste.md#post-merge-telemetry-closure) 复测真实生产遥测。
- **扩展或修改本 Skill 分册时**：
  - 保持主入口 `SKILL.md <= 300` 行，具体套路、脚本接缝与踩坑案例下沉到 `references/<topic>.md`；
  - 新增分册须同时登记到 frontmatter `file_names`、上表路由及下方 `## Supporting Files`；
  - 运行 `./scripts/lint-skills.sh`、`./scripts/doc-governance-check.sh`（需装有 `scripts/doc-governance-requirements.txt` 的 `markdown-it-py==3.0.0` 或显式传 `OASIS7_PYTHON_BIN`）、`./scripts/check-pr-boundaries.sh --slice Docs --allowed-crates none`、`python3 scripts/check-local.py --profile quick --base-ref origin/main` 和 `git diff --check`。

## Supporting Files

- `references/job-count-reduction.md`：减少 CI Job 数量、归并短合约、零检出门禁直验、暂停推进模块平滑下线与收敛 `scope=full` 误触发的实证方法与防坑清单。
- `references/on-demand-scope-and-preflight.md`：清理陈旧包映射与冗余构建准备、解绑连带触发与多平台子契约二维切片、`fast-preflight` 全覆盖与同源检查安全去重的实证方法与防坑清单。
- `references/test-slimming-and-intra-job-parallelism.md`：单机零新增 Runner 的 Rust 双模式测试分层、夹具 I/O 与容器 `overlayfs` 治理、4 核有界并发（含物理时间窗串行红线）及 LPT 分片权重重平衡闭环。
- `references/build-artifact-cache-and-image-acceleration.md`：分包 Cargo LTO/`opt-level` 调优、跨 Job 二进制剥离压缩与按需附属构建、工作区/组件缓存高命中率跨环境配对及预制 CI 基础镜像安全迁移。
- `references/capacity-budget-and-cancel-waste.md`：取消浪费三分法归因、`main-fast-admission` 主干冷却预算、异构 Runner 配额槽位与 20 GB 缓存轮换联动排查、以及合入后生产遥测复测闭环。
- `references/timeout-ratchet-and-headroom.md`：`timeout-minutes` 去偏采样与超时击穿识别、同矩阵异构分片表达式分档、内层脚本/Step/Job 三层超时防倒挂与双层棘轮测试闭环。
- `references/trusted-baseline-and-input-governance.md`：受信基线单调边界不变量设计、受管目录与结构化排他输入路由、`FIXED_TESTS` / `EVOLVING_POLICY_TESTS` 分层演进判据与流程惯性清理。

## Related methods

- [executing-project-tasks](../executing-project-tasks/SKILL.md)
- [verification-before-completion](../verification-before-completion/SKILL.md)
- [requesting-repo-owned-review](../requesting-repo-owned-review/SKILL.md)
- [systematic-debugging](../systematic-debugging/SKILL.md)
- [systems-thinking](../systems-thinking/SKILL.md)
- [evaluating-development-methods](../evaluating-development-methods/SKILL.md)

## Known Failure Modes

- 未拆解五阶段串行关键路径就在短于同层木桶短板的旁路 Job 上耗费工时，或把多个中重型检查塞入同一 job、忽视 macOS `10×`（及 5 槽位低配额上限）/ Windows `2×` 计费倍率，导致单次等待墙钟零改善甚至拉长。
- 在瘦身测试或单机并发化时误触受保护最低用例、缩减 `pr-fast` 规模跌破被测配额/跨块下界、在紧缩 `4 MiB` `Ordinary` 冷恢复内存预算上挂过大 `with_read_memo` 触发 `MemoryLimitExceeded`、篡改物理 I/O 计数契约、漏跑双层 `clippy -D warnings`、在强依赖短挂钟授权窗口（如 5s 新鲜度）的套件内强开跨文件并发、漏保留 `OASIS7_LOCAL_CHECK=1` 串行回退，或在批量瘦身后未刷新 `ordinary_harness_costs` / `FILE_SECONDS` 导致重任务扎堆单分片。
- 在优化编译、产物、缓存或容器化迁移时全局压低 `profile.release.opt-level` 拖垮密码学依赖运行耗时、原地 `strip` `target/` 原件或误触非 `ordinary` 作用域/共享库、未核对 `--user 1001:1001` 独立 `mold` 链接器路径哈希就盲目追加预热目标、单侧迁移唯一缓存 writer 却未保留读端覆盖、构建期在源码树遗留嵌套 `target/` 触发 `source inputs changed during the build` 拒存缓存、忽略 `@actions/cache` 跨宿主/容器路径与 `zstd` 的 archive version 差异、用通用 `ci-rust-build` 替代 `ci-codeql-rust` 专用提取工具链或污染历史编译器 pin、以及向不可信候选 PR 容器挂载 `/var/run/docker.sock` 突破隔离。
- 仅凭近期热缓存成功样本收紧 `timeout-minutes`、把单 job 超时强杀产生的 `cancelled` 误判为普通并发取消，或造成内层脚本/Step/Job 超时倒挂，导致冷缓存/`scope=full`/单次容错重试路径频繁挂单且丢失诊断日志。
- 直接删除旧 job（含暂停推进模块的组/caller job）、向 `required-gate` `needs:` 塞入旧版 `scope=full` 下会 `skipped` 的 fallback job，或单 PR 强改被 `policy_sha` `FIXED_TESTS` / 非演进契约 / 旧精确分片校验器锁死的不变量（以及把本可随 `EVOLVING_POLICY_TESTS` 单 PR 原子演进的普通拓扑改动无必要地拆成微 PR），导致首跑判红或冗余全量重跑。
- 在受信基线测试或直接门禁校验器中把演进中模块的依赖/路径/LPT 分片结果写成精确快照、对同类新增文件反复叠加单路径硬编码补丁，或在松绑门禁后漏刷新 `.agents/skills/` 旧绕行口诀，导致前置微 PR 持续再生。
- 只改一个工作流或只搜 `scripts/`，忽略双处投影列表同步（`workflow-plan` 与 `&validate-complete-selection`）及 `tools/**` / `crates/**` 下的跨目录工作流自检脚本（如 `test_package_context_cli.py`、`baseline` 产品文档范围环境变量禁令、Rust 缓存配对 `if:`、多行 `if: >-` 子串断言、旁路工作流 `paths-ignore` 解析假设），直到远端运行才暴露。
