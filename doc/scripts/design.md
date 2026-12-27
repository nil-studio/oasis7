# scripts 模块系统设计

审计轮次: 8

- 状态：`active`
- 主责：`repository_health_engineer`；运行栈与浏览器隔离 Harness 与 `qa_engineer` / `runtime_engineer` 协同维护
- 配对需求文档：[scripts 模块 PRD](prd.md)、[Pre-commit 与显式本地修复专题 PRD](precommit/pre-commit.prd.md)
- 上游流程与测试契约：[开发流程规范](../engineering/workflow/source-of-truth.md)、[仓库测试手册](../../testing-manual.md)
- 审读基线：`nil-studio/oasis7@8842ad4c`

## 1. 设计定位、问题目标与范围

本设计文档定义 `scripts/` 研发自动化与工具链模块的架构分层、跨工具隔离不变量、进程与状态机契约以及需求追踪承接。

核心工程目标：
1. **多任务/多 Agent 并行零踩踏**：保证同一宿主仓库下的多个 Git worktree 在分支引导、Cargo 开发态构建、本地运行栈端口/产物/浏览器会话以及事后资源回收全生命周期互不干扰；
2. **显式调用与确定性失败语义**：每个研发意图保留唯一 canonical 主入口，严禁在普通 `git commit` 中植入隐式重型 Hook，严禁将本地加速配置泄漏进确定性 WASM 或发布构建，也严禁在身份或资料不明时强制清理工作区；
3. **高信噪比机器可读交互**：面向人类开发者与 Coding Agent 的核心工具（worktree bootstrap、harness、PR 评审线程与静默 CI 终态等待器）均输出有界、结构化且经写后回读确认的真实状态。

范围边界：本设计不另行发明工程任务生命周期或合入授权（统一引用 `doc/engineering/workflow/source-of-truth.md`），也不在设计文档中硬编码频繁变动的临时 CLI 默认参数表（以脚本 `--help` 与契约测试为实现权威）。

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-fa1417b8-1bf5-497b-b1cf-8f91b3b823ea`；[REQ-SCR-001](prd.md#req-scr-001) | [任务工作区引导、只读盘点与有条件清理契约](#worktree-bootstrap-and-gc) | 新建分支前显式拉取 `origin/main` 并在 setup 部分失败时保留现场与 `--resume-setup` 恢复指令；`worktree-gc-report.sh` 保持纯只读事实盘点；`resource-cleanup-executor.py` 默认只读且仅在身份/合入/资料/进程全绿后按 CAS 回收 | 工作区创建、只读盘点与清理保护单测：[`scripts/tests/new-task-worktree.test.sh`](../../scripts/tests/new-task-worktree.test.sh)、[`scripts/tests/worktree-gc-report.test.sh`](../../scripts/tests/worktree-gc-report.test.sh)、[`scripts/tests/resource-cleanup-executor.test.py`](../../scripts/tests/resource-cleanup-executor.test.py) | 产品适用性：N/A；reason=研发 Git 工作区创建、状态盘点与安全清理工具链；scope=`scripts/new-task-worktree.sh`、`scripts/worktree-gc-report.sh` 与 `scripts/resource-cleanup-executor.py` |
| Trace refs: `O7-REQ-a805d965-b040-44ba-9af1-68ca3c96b2d8`；[含子模块工作区有条件清理](../engineering/workflow/source-of-truth.md#submodule-worktree-cleanup) | [子模块工作区清理与进程普查](#submodule-worktree-cleanup-design) | 显式 `--allow-submodules --execute` 下递归校验 gitlink、模块私有 Git 数据、默认模板字节匹配与 30 秒预算内进程/句柄普查，先非强制反初始化再单次移除 | 资源清理执行器子模块与进程普查单测：[`scripts/tests/resource-cleanup-executor.test.py`](../../scripts/tests/resource-cleanup-executor.test.py) | 产品适用性：N/A；reason=含 Git 子模块工作区的有条件安全回收机制；scope=`scripts/resource-cleanup-executor.py`。Windows 主机不执行删除 |
| Trace refs: `O7-REQ-84facb73-fa1f-4af3-9d4a-a044e1e75b47`；[REQ-SCR-002](prd.md#req-scr-002) | [Worktree 隔离 Harness 启动栈与状态流](#worktree-isolated-harness) | 按解析后的 worktree 路径派生独立端口组、bundle/artifact 目录与浏览器会话命名空间，原子写入 `state.json`/`session.meta`，核验 PID/PGID/leader 身份后终止进程，并以共享绝对超时约束 `smoke` | Harness 契约、生命周期与并发竞态测试：[`scripts/tests/worktree-harness-contract.test.sh`](../../scripts/tests/worktree-harness-contract.test.sh)、[`scripts/tests/worktree-harness-lifecycle.test.sh`](../../scripts/tests/worktree-harness-lifecycle.test.sh)、[`scripts/tests/worktree-harness-lifecycle-races.test.sh`](../../scripts/tests/worktree-harness-lifecycle-races.test.sh) | 产品适用性：N/A；reason=本地多 worktree 并行运行栈与 QA 自动化环境隔离；scope=`scripts/worktree-harness.sh`、`scripts/run-launcher-stack.sh` 与 `scripts/run-producer-playtest.sh`。`ready`/`smoke` 不代签 headed S6 或发布就绪 |
| Trace refs: `O7-REQ-48e75118-36a3-4cdd-942a-7a6ff9cac485`；[REQ-SCR-003](prd.md#req-scr-003) | [本地开发态 Cargo 包装与确定性构建隔离](#local-cargo-dev-isolation) | `cargo-dev.sh` 与 `cargo-dev-lib.sh` 沿用 Cargo 原生 per-worktree `target/` 解析并叠加开发 profile 与可用 `sccache`；在 `CI` 或 `OASIS7_FORCE_RAW_CARGO=1` 及确定性 WASM/release 链路强制回退原始 Cargo | 开发态 Cargo 包装、sccache 与跨 worktree 隔离测试：[`scripts/tests/cargo-dev-lib.test.sh`](../../scripts/tests/cargo-dev-lib.test.sh)、[`scripts/tests/cargo-dev-sccache.test.sh`](../../scripts/tests/cargo-dev-sccache.test.sh)、[`scripts/tests/cargo-dev-worktree-isolation.test.sh`](../../scripts/tests/cargo-dev-worktree-isolation.test.sh) | 产品适用性：N/A；reason=本地 Rust 开发编译加速与正式确定性构建围栏隔离；scope=`scripts/cargo-dev.sh` 与 `scripts/cargo-dev-lib.sh` |
| Trace refs: `O7-REQ-757286cb-ab27-40fe-92c2-8cc6c522da8b`；[REQ-SCR-004](prd.md#req-scr-004) | [PR 评审线程工具与单次静默 CI 等待器](#pr-review-and-silent-ci-wait) | `pr-review-threads.py` 默认只读分页查询，显式目标下执行 resolve 并写后回读确认；`wait-pr-ci.py` 静默跟踪指定 PR 与 source HEAD 的完整门禁集合，终态单次输出不超过 2048 字节的结构化摘要 | PR 评审线程与静默等待器分页/竞态/输出预算单测：[`scripts/tests/pr-review-threads.test.py`](../../scripts/tests/pr-review-threads.test.py)、[`scripts/governance/tests/wait-pr-ci.test.py`](../../scripts/governance/tests/wait-pr-ci.test.py) | 产品适用性：N/A；reason=GitHub PR 评审线程维护与 Agent 低噪 CI 终态等待工具；scope=`scripts/pr-review-threads.py` 与 `scripts/governance/wait-pr-ci.py` |
| Trace refs: `O7-REQ-17f0f7bc-caec-4288-ab0e-ee2f9253bb8a`；[REQ-SCR-005](precommit/pre-commit.prd.md#req-scr-005) | [显式本地检查规划与零隐式 Hook 边界](#explicit-local-check-and-no-implicit-hook) | 普通 `git commit` 零仓库内置 Hook、零暂存区隐式改写；推送前由只读 `check-local.py`（`quick`/`affected`）基于同源变更范围规划最小本地验证并输出非阻断切片规模提醒 | 显式本地检查规划与执行契约单测：[`scripts/tests/ci-local-check.test.py`](../../scripts/tests/ci-local-check.test.py)、[`scripts/tests/ci-local-check-plan.test.py`](../../scripts/tests/ci-local-check-plan.test.py) | 产品适用性：N/A；reason=本地提交流程解耦与按需变更范围预检工具；scope=`scripts/check-local.py` 与 `doc/scripts/precommit/pre-commit.prd.md` |

## 3. 文档分层、能力结构与集成边界

### 3.1 文档分层

| 层级 | 文档 | 职责 |
| --- | --- | --- |
| landing | `doc/scripts/README.md` | 按读者意图选择权威入口 |
| requirements | `doc/scripts/prd.md` | 定义模块边界、能力需求和验收标准 |
| architecture | `doc/scripts/design.md` | 定义模块系统结构、隔离状态机与需求承接 |
| inventory | `doc/scripts/prd.index.md` | 提供仍独立维护专题的精确文件索引 |
| topic truth | `precommit/`；WASM 发布进入 `doc/world-runtime/wasm/wasm-deterministic-build-pipeline.prd.md` | 仅在需要独立专业权威时承载当前规范；通用治理语义归入模块稳定文档，旧 nightly/build-std 只从 world-runtime WASM evidence 追溯 |

### 3.2 能力结构与阅读顺序

- **开发与验证入口**：为本地开发、按需检查和测试提供稳定 wrapper（`cargo-dev.sh`、`check-local.py`），并把正式验收边界交给测试规范。
- **任务与仓库治理 helper**：实现 workflow 规范定义的机械操作（`new-task-worktree.sh`、`worktree-gc-report.sh`、`resource-cleanup-executor.py`、`pr-review-threads.py`、`wait-pr-ci.py`），不自行定义生命周期状态或门禁。
- **运行支撑入口**：组合 launcher、runtime、provider 与 Viewer 工具（`worktree-harness.sh`、`run-launcher-stack.sh`、`run-producer-playtest.sh`）；稳定边界由模块 PRD/design 持有，可变 CLI 参数由 `--help` 和测试持有。
- **集成边界**：工程生命周期归 `doc/engineering/workflow/source-of-truth.md`；测试策略与 suite 选择归 `testing-manual.md`；文档结构门禁归 `scripts/doc-governance-check.sh`；跨模块工程需求归 `doc/engineering/prd.md`。

阅读顺序：先从 `doc/scripts/README.md` 选择入口，通用契约读本模块 `prd.md` 与 `design.md`，pre-commit 进入 `doc/scripts/precommit/`，WASM 发布进入 world-runtime canonical pipeline。

## 4. 稳定脚本结构与设计条款

- 每个常见意图只有一个推荐稳定入口；辅助或 fallback 路径必须有明确触发条件，且不能替代 canonical 路径。
- 已发布脚本契约说明最小调用、改变验证范围的选项和失败类别；脚本行为、`--help` 与测试是可变 CLI 细节的实现权威。`dry-run`、`skip-*`、语法或 help 成功都不能证明完整门禁通过。

<a id="worktree-bootstrap-and-gc"></a>
### 4.1 任务工作区引导、只读盘点与有条件清理契约

- **任务 worktree 引导（`new-task-worktree.sh`）**：新建分支前以显式 refspec fetch `origin/main`，再解析默认基线 `origin/main` 并执行 `git worktree add`；不对调用方分支执行 pull/merge，避免带入本地提交或改写正在开发的工作区。显式 `--base` 不被替换；拉取失败归入 `refresh_base` 并直接终止，不回退到缓存基线。附加已有分支及 `--resume-setup` 沿用原 HEAD、不依赖网络且不改写 dirty 文件。setup 步骤部分失败时保留已建 worktree 与分支并返回退出码 `1` 及精确 `recovery_command`；参数或身份冲突返回 `2`。`--json` 模式（含开启 `--init-docs` 或 `--with-harness`）严格保证 stdout 为单一合法 JSON 对象。`--help` 与非 JSON 人类输出提示优先串行复用干净固定工作区，并在单分支经本地提交与显式本地检查收敛后成批推送完整 PR，不引导新建未登记文档目录。
- **只读盘点与有条件清理（`worktree-gc-report.sh` / `resource-cleanup-executor.py`）**：`worktree-gc-report.sh` 仅汇总 Git 注册状态、HEAD、文件脏净、main 可达性与磁盘体积，不输出删除指令；`resource-cleanup-executor.py` 默认预览只读，仅在显式 `--execute` 且目标路径/分支/`expected_head` 精确匹配、提交已在允许基线（`refs/remotes/origin/main` 或已同步 `main`）可达或具备显式同仓已合入 PR 证明、无未知未跟踪/ignored 材料与改动配置、且有限观察域进程普查无占用时，才顺序移除 worktree 并以 CAS 事务删除分支引用。

<a id="submodule-worktree-cleanup-design"></a>
### 4.2 子模块工作区清理与进程普查

Trace refs: O7-REQ-a805d965-b040-44ba-9af1-68ca3c96b2d8；要求声明见[开发流程规范](../engineering/workflow/source-of-truth.md#submodule-worktree-cleanup)。

`resource-cleanup-executor.py` 复用现有 path/branch/HEAD、交付、材料与进程检查，在显式 `--allow-submodules` 下增加递归 gitlink 与模块 Git 数据核对。只有当前 worktree 私有的模块数据（含当前已声明 gitlink 在 `modules/` 下未落盘时遗留的空父级前缀目录；任何未知文件、非声明目录或符号链接仍阻断）可随它删除；已反初始化的数据仍检查本地历史。预览只读取，执行前重新核对后先非强制 deinit，再单次 force remove，最后按原 ref 事务删除 topic 分支。进程 census 在同一 30 秒绝对预算内持续核验新增或 PID 复用的原生身份，覆盖收敛后才允许清理；原生身份暂时不可读最多短暂重试约 1 秒（仍受总预算限制），只有 ESRCH 才认定退出。Linux 对 `lsof` 报告的匿名管道（`FIFO`/`pipe`）和内核匿名 inode（`a_inode`，如 `epoll`/`eventfd`）统一通过 `/proc/<pid>/fd/<fd>` 原生目标（`pipe:[...]`、`anon_inode:...`）核实，若句柄在采样后已关闭则结合 `/proc/<pid>/cwd` 可读性或进程退出核验，不放宽权限拒绝或未知句柄阻断。Darwin 上 libproc 可能无法读取尚未被父进程回收的 zombie；仅在绝对路径 `/bin/ps` 返回单条精确 PID 与明确 `Z` 状态时，允许将这个已释放文件描述符和 cwd 的内核状态排除出资源持有者 census，而不宣称 PID 已消失。不按进程名称、存在时长、空输出或查询失败作此判断；同一绝对预算内的后续 census 仍核对 PID 复用后的新原生身份。其他持续不可读、覆盖不全或超时均保留。子模块数据或进程可见性不明即保留，失败不会回退到 rm 或双重 force。验证用临时真实 Git 仓库覆盖干净成功、未提交/未推送及并发拒绝路径。

<a id="worktree-isolated-harness"></a>
### 4.3 Worktree 隔离 Harness 启动栈与状态流

- **Harness 启动主链路**：`worktree-harness.sh` 从解析后的当前 worktree 路径派生稳定身份，并把 runtime、artifact、browser、bundle、metadata、日志和 browser session 资源隔离到 `output/harness/<worktree_id>/`。它以 loopback endpoint 启动底层 launcher，并把 worktree 专属 run ID、输出目录、metadata 文件和 chain node ID 注入 `run-launcher-stack.sh`（`run-producer-playtest.sh` 同样支持按 worktree 隔离 bundle 根目录）。Harness 的 `ready` 仅表示 launcher 已发布 `STACK_READY=1` 且 Viewer HTTP/Web bridge probe 成功；`smoke` 仅证明 Viewer 可达并能采集非空 `__AW_TEST__` 状态，二者均不代签 headed S6、玩法可用、持久化、replay/recovery、共识或发布就绪。
- **原子状态机与进程归属核验**：`state.json` 与 `session.meta` 统一通过临时文件原子替换发布；`state.json` 持有 `worktree_id`、`viewer_url`、PID、PGID、稳定 leader identity、路径组、`meta_file` 与阶段进度（`booting -> preparing -> building_bundle/starting_launcher -> waiting_metadata -> ready`）。`status`、`url`、重复 `up` 与 `down` 必须核验记录的 PID、PGID 与稳定 leader identity 一致才承认进程归属；旧的缺少稳定身份且进程仍存活的记录必须 fail-closed 拒绝发信号。端口分配由同仓库家族锁与本地 registry 串行化保留，仅在核实原 owner 进程已退出或身份不匹配后才回收过期保留。
- **共享截止时间与 Wrapper 边界**：`smoke --timeout` 是覆盖 open、networkidle wait、state eval 与 screenshot 全序列的共享绝对 watchdog deadline（内部超时 `124`，公开 CLI 归一返回 `1` 并写入 `phase=smoke_failed` 与 `last_smoke_error`，成功才恢复 `phase=ready`）。`run-launcher-stack.sh`、`worktree-harness.sh`、`run-producer-playtest.sh`、`run-game-test-ab.sh` 及各专项 Viewer 回归脚本各司其职；launcher 默认保持 chain-enabled 模式，`--chain-disable` 与 `trusted_local_only` 仅限显式本地调试/试玩用途。

<a id="local-cargo-dev-isolation"></a>
### 4.4 本地开发态 Cargo 包装与确定性构建隔离

- **Per-Worktree 原生 Target、sccache 加速与非 CI 120s 超时熔断（`cargo-dev.sh` / `cargo-dev-lib.sh`）**：`scripts/cargo-dev.sh` 为本地开发态 `check/test/run/build` 注入轻量开发 profile 参数并在检测到可用 `sccache` 时自动启用编译缓存复用，其余情况统一清理外部干扰包装器（`env -u RUSTC_WRAPPER cargo ...`）。在非 GitHub CI 环境（`GITHUB_ACTIONS != true` 且 `CI != 1|true`）且未显式设置 `OASIS7_ALLOW_HEAVY_LOCAL=1` 时，`cargo-dev.sh` 对 `build/check/test/clippy/bench/doc`（不含长驻起服 `run`）默认启用 `OASIS7_CARGO_DEV_TIMEOUT_SECS=120`（2 分钟）硬超时中断（退出码 `124`）并输出交由 PR CI 验证的明确提示。包装器不篡改 `CARGO_TARGET_DIR`、不建立跨工作区软链接或外部租约表，默认使用各 worktree 自身的 `target/` 以依赖 Cargo 原生文件锁保证隔离。
- **CI 与确定性发布围栏隔离**：`scripts/cargo-dev-lib.sh` 为本地 smoke/playtest/regression 脚本提供 `oasis7_cargo_dev` helper，但在检测到 `CI=1`、`CI=true` 或 `OASIS7_FORCE_RAW_CARGO=1` 时自动回退到原始 Cargo 语义；所有要求 `CARGO_TARGET_DIR` 为空的 deterministic WASM 与正式 release 构建链路严禁经过 `cargo-dev.sh`。

<a id="pr-review-and-silent-ci-wait"></a>
### 4.5 PR 评审线程工具与单次静默 CI 等待器

- **PR 评审线程工具（`scripts/pr-review-threads.py`）**：承接 `PRD-SCRIPTS-007B`、`SC-12C` 与 `AC-18C/D`。默认完整分页只读查询 GitHub 原生评审线程并返回 `pr`、`summary`（`total_threads` / `unresolved_threads`）、`threads` 与 `resolved_now`；执行 resolve 必须显式传入目标 PR 与线程范围（`--resolve-thread <id>` 与 `--resolve-all-unresolved` 互斥），先核对线程归属该 PR，写入后强制回读确认状态，任一步失败均非零退出。线程清空不替代合入门禁判定。
- **PR CI 静默终态等待器（`scripts/governance/wait-pr-ci.py`）**：承接 `PRD-SCRIPTS-007D` 与 `AC-18E`。调用 `python3 scripts/governance/wait-pr-ci.py --pr NUMBER --head-sha SHA --json` 后在等待期内保持零标准输出，避免轮询刷屏；完整分页核对来源仓库、分支、source HEAD、最新有效运行尝试及保护分支必需门禁集合（拒绝以标签空跑冒充正常门禁）。除必要上游 Job 确定失败提前返回外，每次轮询通过同一次 `gh pr view` 快照检查 PR 阻断与增量反馈：对非 `OPEN` 状态（`merged` / `closed`）、确认的合并冲突（`merge_conflict`，`mergeable=CONFLICTING`），以及相对本次等待启动快照新增的暂停标记（`merge_hold`，含 `do-not-merge`/`hold`/`implementation:paused` 标签或正文 `Merge-Hold: active`）和新增/编辑的可操作评论与评审（`changes_requested` / `feedback`，自动过滤无未解决问题的 Codex 汇总/无缺陷回执及纯 `@codex review` 触发指令，并对摘要剥离 HTML 注释与终端转义字符），经二次读取确认后立即提前退出。终态单次输出不超过 2048 字节的受限摘要或 JSON（退出码：`0` 通过；`1` 门禁失败并附脱敏去转义 `log_excerpt`；`2` HEAD 被取代；`3` Draft/取消/已合入关闭/合并冲突/新增 Hold 或新增评论评审反馈；`4` 权限或注册异常；`124` 超时并标注 `snapshot_incomplete`）。

    {"code":0,"status":"passed","pr":42,"required_count":2,"pending":[]}
    {"code":1,"status":"failed","pr":42,"job":"fast-preflight","log_excerpt":"error: format","truncated":true}
    {"code":3,"status":"merge_conflict","pr":42,"head_sha":"..."}
    {"code":3,"status":"feedback","pr":42,"feedback":{"kind":"review","review_state":"COMMENTED","author":"reviewer","excerpt":"inline review comment"},"feedback_count":1}

<a id="explicit-local-check-and-no-implicit-hook"></a>
### 4.6 显式本地检查规划、零隐式 Git Hook 与 Agent 本地重型命令守卫

- **零隐式 Commit Hook**：仓库不提供也不安装任何 `.git/hooks/pre-commit` 脚本（历史 `scripts/pre-commit.sh` 与 `scripts/fix-precommit.sh` 已彻底退役），普通 `git commit` 零编译、零格式化、零暂存区隐式修改，保障单分支多步原子提交顺畅演进。
- **同源变更范围本地预检（`scripts/check-local.py`）**：开发者在成批推送或提 PR 前显式运行 `python3 scripts/check-local.py --profile quick` 或 `--profile affected --dry-run`。工具只读比对工作区/分支相对基线的变更路径集合，复用与云端 CI 同源的范围分类规则生成最小必跑本地检查计划，同时附带非阻断 `workflow_advisory` 切片体量提示；显式格式修复独立使用 `env -u RUSTC_WRAPPER cargo fmt --all`。
- **Agent `PreToolUse` 重型命令守卫（`scripts/governance/local-command-guard.py` / `.agents/hooks.json`）**：在非 GitHub CI 环境且未显式设置 `OASIS7_ALLOW_HEAVY_LOCAL=1` 时，对 `gh run watch` / `gh pr checks --watch`、直接调用 `scripts/ci-tests.sh`、不带 `--dry-run` 的 `check-local.py --profile affected|formal`、无文件过滤的全量 `test:ui`、无过滤/批量串跑 `ci-workflow*.test.py` 及 `--workspace`/`--all-targets`/`test_tier_full`/多包 Cargo 构建执行 `0s` 前置拒绝，并对放行的本地构建与测试命令（豁免 `wait-pr-ci.py`、守护态 `IsDaemon` 及运维部署命令；纯静态基线 `quick`/`doc-governance-check.sh` 保留 `600s` 窗口）自动注入进程组级 `120s` 硬超时中断与 PR CI 委派提示。

## 5. 验证与回归保护

- **工作区生命周期与资源保护回归**：[`scripts/tests/new-task-worktree.test.sh`](../../scripts/tests/new-task-worktree.test.sh)、[`scripts/tests/worktree-gc-report.test.sh`](../../scripts/tests/worktree-gc-report.test.sh) 与 [`scripts/tests/resource-cleanup-executor.test.py`](../../scripts/tests/resource-cleanup-executor.test.py)（在隔离临时真实 Git 仓库与子模块夹具中覆盖引导失败保留、幂等恢复、只读盘点、未推送/脏文件/并发进程阻断与 CAS 分支删除）。
- **隔离 Harness 与本地 Cargo 包装回归**：[`scripts/tests/worktree-harness-contract.test.sh`](../../scripts/tests/worktree-harness-contract.test.sh)、[`scripts/tests/worktree-harness-lifecycle.test.sh`](../../scripts/tests/worktree-harness-lifecycle.test.sh)、[`scripts/tests/worktree-harness-lifecycle-races.test.sh`](../../scripts/tests/worktree-harness-lifecycle-races.test.sh)、[`scripts/tests/cargo-dev-lib.test.sh`](../../scripts/tests/cargo-dev-lib.test.sh)、[`scripts/tests/cargo-dev-sccache.test.sh`](../../scripts/tests/cargo-dev-sccache.test.sh) 与 [`scripts/tests/cargo-dev-worktree-isolation.test.sh`](../../scripts/tests/cargo-dev-worktree-isolation.test.sh)。
- **PR 协同与显式本地检查回归**：[`scripts/tests/pr-review-threads.test.py`](../../scripts/tests/pr-review-threads.test.py)、[`scripts/governance/tests/wait-pr-ci.test.py`](../../scripts/governance/tests/wait-pr-ci.test.py)、[`scripts/governance/tests/local-command-guard.test.py`](../../scripts/governance/tests/local-command-guard.test.py)、[`scripts/tests/ci-local-check.test.py`](../../scripts/tests/ci-local-check.test.py) 与 [`scripts/tests/ci-local-check-plan.test.py`](../../scripts/tests/ci-local-check-plan.test.py)。

## 6. 设计决策、未决边界与长期风险

| 决策 | 选定方案与依据 | 未决边界、风险与缓释措施 |
| --- | --- | --- |
| 资源清理坚持“观察不明即保留”与只读默认态 | 宁可延后释放磁盘，也绝不在进程身份不可读、子模块存在本地未达对象或基线未刷新时误删开发者在研工作 | 宿主外部非当前用户不可见进程以及 probe-to-bind 瞬时端口竞争不在用户态锁承诺范围内，已在文档与错误码中显式界定 |
| 开发态 Cargo 包装保留原生 per-worktree `target/` 而非共享单一全局目录 | 共享单一 `CARGO_TARGET_DIR` 会引发多 worktree 文件锁排队与 feature 缓存抖动；原生 `target/` + `sccache` 兼顾并行无锁与编译单元复用 | 单机多 worktree 长期累积磁盘占用偏高时，结合只读 `worktree-gc-report.sh --footprint` 与合入后 `resource-cleanup-executor.py` 有序回收 |
| 彻底取消仓库 `pre-commit` Hook，改由 `check-local.py` 显式驱动 | 隐式 commit hook 拖慢内部小步提交且易与暂存区部分暂存状态冲突；显式只读预检让“内部演进”与“推送前自检”职责清晰分离 | 漏跑本地预检的回归仍由云端 `required-gate` 兜底拦截，不允许以此为由恢复隐式 commit hook |
