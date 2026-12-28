# scripts PRD

审计轮次: 8

## 目标
- 建立 scripts 模块设计主文档，统一需求边界、技术方案与验收标准。
- 确保 scripts 模块后续改动可追溯到 PRD-ID、任务和测试。

## 范围
- 覆盖 scripts 模块当前能力设计、接口边界、测试口径与演进路线。
- 覆盖稳定脚本要求及验证方法；本次需求与执行证据的关联由对应 PR/已有 Task 承接。
- 不覆盖实现代码逐行说明与历史过程记录。

## 接口 / 数据
- PRD 主入口: `doc/scripts/prd.md`
- 配对系统设计: [`doc/scripts/design.md`](design.md)
- 项目管理入口: 对应 PR、实际 CI 与评审记录（Issue 按需）；分工见[开发流程规范](../engineering/workflow/source-of-truth.md#information-record-placement)
- 文件级索引: `doc/scripts/prd.index.md`
- 追踪主键: `PRD-SCRIPTS-xxx`
- 测试与发布参考: `testing-manual.md`

## 里程碑
- M1 (2026-03-03): 完成模块设计 PRD 主体重写与任务改造。
- M2: 补齐模块设计验收清单与关键指标。
- M3: 建立 PRD-ID -> PR -> Test 的长期追踪闭环。

## 风险
- 模块边界演进快，文档同步可能滞后。
- 指标口径不稳定会降低验收一致性。
## 1. Executive Summary
- Problem Statement: 自动化脚本覆盖构建、测试、发布与调试，但职责边界和使用规范分散，导致脚本重叠、入口混乱和维护成本上升。
- Proposed Solution: scripts PRD 统一定义脚本分层（开发、CI、发布、排障）、调用约束、兼容策略与验证标准。
- Success Criteria:
  - SC-1: 核心脚本均有明确 owner、输入输出约定与失败语义。
  - SC-2: 新增脚本在合并前通过语法/参数最小校验。
  - SC-3: 脚本入口重复率下降并保留稳定主入口。
  - SC-4: 脚本变更关联实际适用的稳定要求与测试证据；已有 PRD-SCRIPTS-ID 保留需求追踪用途，不作为普通任务准入身份，也不为简单编辑虚构要求。
  - SC-5: scripts 治理专题标题统一使用 `oasis7` 品牌，不再在脚本治理入口中混用旧品牌标题。
  - SC-6: `doc/scripts/precommit/**` 等活跃脚本手册中的当前 crate 命令、依赖说明与 CI 帮助文案必须统一使用 `oasis7*` 口径；旧品牌包名仅允许保留在历史记录或外部原文引用中。
  - SC-7: Viewer Web 相关脚本文档只允许围绕 canonical `viewer` / `viewer.html` 静态入口、freshness gate 与 browser automation 维护当前真值；`software_safe` 仅作为兼容 alias / legacy regression 命名保留；已移除的 native fallback / 贴图质检 / 视觉基线工具不得继续作为活跃脚本入口保留。
  - SC-8: repo-owned provider real-play helper 文档与脚本（公开 `site/skills/oasis7.md` 以及 `scripts/setup-provider-oasis7-runtime.sh`、`scripts/provider-parity-p0.sh`）中的当前 cargo 运行命令与入口路径必须统一使用 `oasis7` / `crates/oasis7*`；旧品牌包名与源码路径仅允许保留在兼容说明、历史证据或外部原文引用中。
  - SC-9: `run-launcher-stack.sh`、`run-producer-playtest.sh` 与新的 worktree harness 主入口必须支持“每个 git worktree 一套独立端口、独立 bundle、独立日志 / 产物目录、独立浏览器 session”的隔离执行，不再默认复用全局端口与全局 bundle 目录。
  - SC-10: 提供可选的标准 worktree 创建入口，统一命名、路径和失败恢复；开发在独立分支进行，隔离需要按实际任务决定。
  - SC-12C: 提供按需使用的 PR review-thread 工具，查询实际线程，或在显式指定 PR 和线程范围后执行 resolve 并回读结果；合入条件由[开发流程规范](../engineering/workflow/source-of-truth.md#42-评审与合入)统一定义。
  - SC-12D（已退役）: 早期 `.pm` rebase 冲突辅助入口（原 `rebase-conflict-helper.sh` / `sync-views.sh`）已随本地 `.pm` 执行器一起退役，历史实现仅保留于 Git history；当前开发与交付统一遵循[开发流程规范](../engineering/workflow/source-of-truth.md)，`.pm/` 仅作只读历史资料保留。
  - SC-13: 资源清理独立于代码交付，保留 dirty、未合入、使用中与身份不明的资源。
  - SC-13A: 只读 worktree 报告汇总 Git 注册、HEAD、文件状态、main 可达性与体积，不读取 PM/PR 状态决定资格，也不输出删除建议。
  - SC-14: 分支与资源保护遵循开发流程规范，脚本不增加逐请求工作区许可。

### 稳定治理承诺

- 每个常见脚本意图只有一个推荐稳定入口；辅助与 fallback 路径必须声明触发条件，且永远不能替代 canonical 路径。
- 对外发布的脚本契约必须说明最小调用、改变验证范围的选项和失败类别；可变参数、默认值与机器可读字段以当前脚本行为、`--help` 和测试为实现权威。`dry-run`、`skip-*`、语法或 help 成功不能被解释为完整门禁通过。
- Worktree harness 的产品承诺是 machine-readable、worktree-scoped 的启动与证据隔离；teardown 终止运行栈并保留证据。其 `ready` / `smoke` 只证明本地 launcher/Viewer reachability 边界，不证明 headed S6、玩法、持久化、replay/recovery、共识或发布就绪。
- Worktree harness 发布 `state.json` 与 `session.meta` 时必须原子替换完整记录，避免并发读取看到部分状态，并保持既有记录格式可兼容读取；旧记录缺少稳定进程身份且对应进程仍存活时，必须拒绝发送信号，确认进程已退出后才可清理陈旧记录。`ready`、`status`、`url` 与重复 `up` 仅在记录的 PID、PGID 和稳定 leader identity 一致时承认进程仍属于该 harness；`down` 发出 TERM 前须核对进程组归属，再使用有界等待和 KILL 升级。端口分配按同一仓库 worktree 家族串行保留，过期保留仅在核对 owner 存活状态后回收。
- Bootstrap 部分失败保留实际 worktree、branch、HEAD 与文件，并输出准确 `--resume-setup` 恢复命令；不进行强制回滚。
- CI package scope 与 exact-integration 语义以 [workflow source of truth 的 canonical clause](../engineering/workflow/source-of-truth.md) 为准；本 PRD 仅保留此链接，不重复定义该规则。

## 2. User Experience & Functionality
- User Personas:
  - 开发者：需要可预期的脚本入口与错误提示。
  - CI 维护者：需要稳定脚本接口，减少流水线波动。
  - 排障人员：需要区分常规链路与 fallback 工具链路。
- User Scenarios & Frequency:
  - 日常开发执行：开发者每次本地验证时使用主入口脚本。
  - CI 流水线运行：每次合并与 nightly 执行。
  - 故障排查：出现异常时按 fallback 规则执行诊断脚本。
  - 脚本契约更新：每周巡检并同步参数文档。
- User Stories:
  - PRD-SCRIPTS-001: As a 开发者, I want stable script entry points, so that daily workflows are reliable.
  - PRD-SCRIPTS-002: As a CI 维护者, I want deterministic script contracts, so that pipeline changes are controlled.
  - PRD-SCRIPTS-003: As a 排障人员, I want explicit fallback tooling rules, so that issue triage is faster.
  - PRD-SCRIPTS-004: As a `qa_engineer`, I want a worktree-isolated harness for Viewer Web / launcher stack, so that multiple agent tasks can boot, verify, and tear down isolated stacks without port, artifact, or browser-session collisions.
  - PRD-SCRIPTS-007（已退役）：曾设想专用 task-worktree PR closure 脚本；现行合入统一使用 [开发流程规范 §4.2](../engineering/workflow/source-of-truth.md#42-评审与合入) 的 `gh pr create` 与 `gh pr merge --squash --match-head-commit`，不再维护专用收口脚本。
  - PRD-SCRIPTS-007B: As a reviewer, I want optional thread inspection and verified explicit resolution, so that comment maintenance uses native GitHub state and leaves merge checks to the existing workflow.
  - PRD-SCRIPTS-007D: Coding Agent 可以一次调用只读等待器跟踪指定 PR 的 source HEAD，避免进度刷屏，在门禁失败、合并冲突、PR 关闭/合入、新增暂停标签或新增可操作评论/评审反馈时及时退出并取得受限诊断。
  - PRD-SCRIPTS-007C（已退役）：曾要求 `.pm` rebase 冲突辅助入口；原标识只用于历史追溯，不再作为当前用户故事或执行要求。
  - PRD-SCRIPTS-008: As a 开发者, I want explicit identity, merge, material and process checks before cleanup, so that delivered code can be cleaned without losing ongoing work.
  - PRD-SCRIPTS-008A: As a 开发者, I want a read-only Git/filesystem report, so that registered worktrees and disk use are visible without deletion advice.
  - PRD-SCRIPTS-009: As a 开发者, I want a local Cargo profile and sccache wrapper, so that each git worktree can reuse its own Rust build artifacts without cross-worktree contamination or weakening deterministic wasm/release gates.
- Critical User Flows:
  1. Flow-SCR-001: `调用主入口脚本 -> 执行检查/测试 -> 输出结构化结果`
  2. Flow-SCR-002: `CI 触发脚本 -> 失败定位到参数/环境 -> 修复后重跑`
  3. Flow-SCR-003: `常规链路无法复现 -> 触发 fallback 工具 -> 采集诊断证据`
  4. Flow-SCR-004: `new-task-worktree.sh <module> <task> -> 创建默认 task/<module>-<task> 分支和 worktree（旧 codex/* 可显式附加或原位恢复） -> setup；失败保留 -> --resume-setup 补齐缺失步骤`
  6B. Flow-SCR-006B: 按需运行 `python3 scripts/pr-review-threads.py [pr-number] --unresolved-only` 查询线程 → 处理实际反馈 → 显式指定 PR，运行 `python3 scripts/pr-review-threads.py <pr-number> --resolve-thread <id>` 或 `python3 scripts/pr-review-threads.py <pr-number> --resolve-all-unresolved` → 回读线程及本次结果（旧薄包装 `scripts/pr-review-thread-closeout.sh` 已随 `#7446` 移除）。合入前另按开发规范核对当前候选，不以线程数量代替合入判断。
  6C. Flow-SCR-006C（已退役）: 早期 `.pm/**` rebase 冲突辅助流程已随本地 `.pm` 执行器退役；当前仅保留 Git history 参考。
  7. Flow-SCR-007: `确定独立分支与隔离需求 -> 保留已有工作 -> 实施与验证 -> 正常受保护 PR 合入`
  8. Flow-SCR-008: `cargo-dev.sh check/test/run -> 使用 Cargo 原生 target 解析 -> 应用本地开发 profile 与可用 sccache -> 执行 cargo`
  9. Flow-SCR-009: `local smoke / regression / drill script -> source cargo-dev-lib.sh -> 调用 oasis7_cargo_dev build/test/run -> 本地使用当前 worktree 的 target；CI 或显式 raw 环境跳过开发 profile`
  10. Flow-SCR-010: `worktree-gc-report.sh [--json] [--footprint] -> 读取 Git 与文件系统事实 -> 报告状态和不可读原因`
- Functional Specification Matrix:
| 功能点 | 字段定义 | 按钮/动作行为 | 状态转换 | 排序/计算规则 | 权限逻辑 |
| --- | --- | --- | --- | --- | --- |
| 脚本主入口 | 脚本名、参数、返回码、输出路径 | 执行并输出标准化结果 | `idle -> running -> success/failed` | 按命令类型分层执行 | 所有人可执行 |
| 参数契约 | 必填参数、默认值、失败语义 | 参数校验失败即阻断 | `validating -> accepted/rejected` | 必填项优先校验 | 维护者可更新契约 |
| fallback 规则 | 触发条件、替代脚本、产物要求 | 满足条件后才允许 fallback | `normal -> fallback -> diagnosed` | 常规链路优先 | 仅排障场景允许触发 |
| 标题品牌治理 | 标题前缀、适用专题、兼容命名说明 | 将脚本治理专题标题统一切到 `oasis7` | `legacy_title -> oasis7_title -> audited` | 先改治理主入口，再改周边专题 | owner 可改，治理门禁复核 |
| worktree-isolated harness | `worktree_id`、端口组、状态文件、bundle 根目录、artifact 根目录、browser session | 通过单一 harness 入口执行 `up/down/status/url/logs/smoke` | `idle -> booting -> ready -> verifying -> torn_down` | 先按 worktree 生成稳定身份，再为该 worktree 派生 bundle / port / output | `qa_engineer` 维护主入口，runtime/viewer 协同实现 |
| `.pm` rebase conflict helper（已退役） | 历史只读分类接口 | 已随本地 `.pm` 执行器退役，不再维护活跃脚本入口 | `retired` | 历史实现见 Git history；`.pm/` 按 `.pm/README.md` 保留为只读历史资料 | 不适用（已退役） |
| PR review thread 工具 | 目标 PR、线程与统计、本次已核实 resolve 的 ID | 默认只读查询；显式指定 PR 和线程范围后 resolve，并回读验证 | 使用 GitHub 线程的实际 resolved/outdated 状态 | 查询可取当前分支关联 PR；`--resolve-all-unresolved` 只处理本轮查询到的 unresolved threads | 沿用实际 GitHub 读写权限及任务授权，scripts owner 维护入口 |
- Acceptance Criteria:
  - AC-1: scripts PRD 明确脚本分类、入口、约束。
  - AC-2: PR 记录具体问题、改动、验证版本与结果；Issue 按需。
  - AC-3: 与 `doc/scripts/precommit/pre-commit.prd.md`、`testing-manual.md` 口径一致。
  - AC-4: `run-viewer-web.sh`、`viewer-primary-web-entry-regression.sh` 与相关 freshness/browser automation 脚本被明确为当前 Viewer Web 主链路；`viewer-software-safe-*` 脚本只作为兼容/legacy regression 链路保留。
  - AC-5: `doc/scripts/**` 仍可读治理专题标题统一使用 `oasis7` 品牌；旧标题仅允许出现在正文历史上下文中。
  - AC-6: 当前 Viewer UI 与 Web bundle 分别使用 `npm --prefix crates/oasis7_viewer run test:ui`、`test:feedback-contract` 与 `build:viewer`；Bevy bridge 使用实际存在的 `pixel_world_bridge` Rust package，后端协议使用 `oasis7` 的定向测试。各入口的覆盖对象和验证边界以 `testing-manual.md` 为准，不能相互替代；历史 Rust Viewer package 命令只保留在历史证据中。
  - AC-7: scripts 模块不得继续维护已删除的 `capture-viewer-frame`、texture inspector、theme preview 等 Viewer 3D/视觉 QA 工具专题。
  - AC-8: `site/skills/oasis7.md`、`scripts/setup-provider-oasis7-runtime.sh` 与 `scripts/provider-parity-p0.sh` 关联的当前 `cargo run -p` 命令和入口路径必须写为 `oasis7` / `crates/oasis7*`；旧品牌包名与源码路径仅允许保留在兼容说明、历史证据或外部原文引用中。
  - AC-9: 新增 `scripts/worktree-harness.sh` 作为 worktree 级主入口，至少提供 `up/down/status/url/logs/smoke` 六个动作，并把当前 worktree 的运行状态写入稳定 `state.json`。
  - AC-10: `scripts/run-launcher-stack.sh` 必须支持把 `run-id`、`output-dir`、`meta-file` 与 ready payload 交给上层 harness 注入，避免上层通过 grep stdout 猜测 URL/日志路径。
  - AC-11: `scripts/run-producer-playtest.sh` 默认 bundle 根目录必须可按 worktree 隔离，不再强制复用全局 `output/release/game-launcher-producer-local`。
  - AC-12: `scripts/new-task-worktree.sh` 根据 `<module> <task>` 生成稳定分支名与 worktree 路径。新建分支前必须成功从 origin 拉取 main，默认基于刚更新的 `origin/main` 创建，不修改调用方工作区或本地 main；显式 `--base` 保留指定基线。拉取失败不得创建分支或 worktree。附加已有分支及 `--resume-setup` 不拉取、不改变已有 HEAD。
  - AC-13: `scripts/new-task-worktree.sh` 默认在源 worktree 脏时阻断，并给出显式 override；对已存在路径、已被其他 worktree 占用的分支和非法空 slug 提供清晰失败语义。
  - AC-14: `--json` stdout 仅一个对象，包含 `worktree`、`worktree_path`、`branch`、实际 `head`、`worktree_created`、`setup_status`、`failed_step`、`recovery_command`。setup 失败返回 1 并保留现场；身份或参数冲突返回 2。
  - AC-16: `scripts/new-task-worktree.sh --json --init-docs` 必须输出机器可读 `doc_checks`；加 `--with-harness` 时，stdout 仍保持单个 JSON 对象，并附带 `harness` 摘要字段。
  - AC-18C: `python3 scripts/pr-review-threads.py` 默认按当前分支关联的 PR 查询线程；`--unresolved-only` 只筛选返回的线程列表。resolve 必须显式指定 PR，重复的 `--resolve-thread <id>` 与 `--resolve-all-unresolved` 互斥；核对线程属于目标 PR，执行后回读确认结果（旧薄包装 `scripts/pr-review-thread-closeout.sh` 已随 `#7446` 移除）。
  - AC-18D: `python3 scripts/pr-review-threads.py --help` 说明查询和显式 resolve 参数。工具以 JSON 返回 `pr.number`、`pr.url`、`summary.total_threads`、`summary.unresolved_threads`、`threads` 和 `resolved_now` ID 数组；线程使用 `id`、`isResolved`、`isOutdated`、`path`、`line`，统计基于完整查询结果。线程结果不包含合入判断，当前字段和失败行为由 `scripts/pr-review-threads.py` 及 `scripts/tests/pr-review-threads.test.py` 核验。
  - AC-18E: 等待期间无输出，退出时只返回一次受限摘要（含换行 `<= 2048` 字节）。必须同时验证运行归属、有效尝试及完整的门禁集合，缺失或过期证据不得报告通过。必要上游 Job 确认失败，或 PR 处于非 `OPEN` 状态（`MERGED`/`CLOSED`）、确认 `CONFLICTING` 合并冲突、以及等待启动后新增 `Merge-Hold` 标记或新增/编辑可操作评论与评审反馈（过滤无缺陷自动状态摘要与纯触发口令）时，经二次读取确认后提前返回。
  - AC-18I（历史入口已随 #7446 移除）：原轻量免 Runtime tooling 预检 `scripts/viewer-software-safe-step-regression-smoke.sh` 已随 #7446 删除，不再作为当前可运行入口（该轻量夹具覆盖当前缺失；现存 `scripts/viewer-software-safe-step-regression.sh` 依赖真实 Runtime，不作等价替代，但浏览器端回归、状态与产物契约要求仍保留）。
  - AC-20: `resource-cleanup-executor.py` 默认只读；只有身份、expected HEAD、已合入证明、资料与占用检查通过才可执行 worktree remove 和 ref CAS 删除；含子模块时仅按开发规范的显式有条件例外执行单次强制删除。阻挡或部分完成返回 1；参数错误返回 2。
  - AC-22: `--resume-setup` 只恢复同 common-dir、精确 path/branch 的注册独立 worktree；不更改 HEAD 或 dirty 文件，与 `--with-harness` 互斥。config 已有则保留；缺失发布不覆盖；不创建、替换或准备 Cargo target。
  - AC-23: 新增 `scripts/cargo-dev.sh`，为本地开发态 `cargo check/test/run/build` 提供本地 profile 与 sccache 入口，并默认使用 `env -u RUSTC_WRAPPER cargo ...`。
  - AC-23A: 新增 `scripts/cargo-dev-lib.sh`，为本地 smoke / playtest / prewarm / regression / drill / longrun 脚本提供 `oasis7_cargo_dev` 与本地 target 的 debug binary 解析 helper；默认本地复用 `cargo-dev.sh`，但在 `CI=1`、`CI=true` 或 `OASIS7_FORCE_RAW_CARGO=1` 时回退到原始 cargo target 语义。
  - AC-24: Cargo 默认在当前 worktree 的 `target/` 生成产物；wrapper 不设置 target 环境或参数，不建立符号链接。显式 `CARGO_TARGET_DIR`、Cargo 配置及 `--target-dir` 沿用 Cargo 原生行为。
  - AC-25: 正式文档必须明确：`scripts/cargo-dev.sh` / `scripts/cargo-dev-lib.sh` 只服务开发态 profile 与编译加速，不适用于要求 `CARGO_TARGET_DIR` 为空的 deterministic wasm / release 构建链路，也不得替代 CI canonical required/full 验收命令。
  - AC-26: 根 `AGENTS.md` 的 cargo 规则必须与 `scripts/cargo-dev.sh` / `testing-manual.md` 对齐，明确“原始 cargo 命令走 `env -u RUSTC_WRAPPER cargo ...`，开发态 profile 与 sccache 可走 `./scripts/cargo-dev.sh ...`，但 deterministic wasm / release 仍必须保持 `CARGO_TARGET_DIR` 为空”。
- Non-Goals:
  - 不在 scripts PRD 中替代业务功能设计。
  - 不承诺所有历史脚本长期向后兼容。

## 2A. 稳定工程需求与双状态声明

产品适用性：N/A；reason=研发工作区生命周期管理、多 worktree 运行隔离、本地开发态编译加速与 PR 协同工具契约，不改变外部玩家游戏功能；scope=`scripts/` 与 `doc/scripts/`。

<a id="req-scr-001"></a>
### REQ-SCR-001：任务工作区标准创建、失败保留恢复、只读盘点与有条件资源清理契约

Trace ID: O7-REQ-fa1417b8-1bf5-497b-b1cf-8f91b3b823ea

任务工作区工具链（`scripts/new-task-worktree.sh`、`scripts/worktree-gc-report.sh`、`scripts/resource-cleanup-executor.py`）必须统一管理独立分支工作区全生命周期：新建分支前显式从远端拉取最新 `origin/main`（不隐式改写调用方工作区或回退过期缓存），setup 失败时保留已建 worktree/branch 现场并输出单 JSON 对象与精确 `--resume-setup` 恢复指令；GC 盘点报告保持纯只读且不输出删除建议；资源清理执行器默认只读，仅在身份、合入证明、用户资料与有限观察域进程占用检查全部通过后按 CAS 事务执行回收（承接 `SC-10/13/13A/14`、`PRD-SCRIPTS-005/006/008/008A` 与 `AC-12/13/14/16/20/22`）。

- 系统设计状态：已覆盖
- 系统设计依据：[任务工作区引导、只读盘点与有条件清理契约](design.md#worktree-bootstrap-and-gc)
- 关联子模块清理设计：[子模块工作区清理与进程普查](design.md#submodule-worktree-cleanup-design)（承接流程规范子模块工作区有条件清理条款）
- 实现状态：已验证
- 实现与验证依据：[`scripts/new-task-worktree.sh`](../../scripts/new-task-worktree.sh)、[`scripts/worktree-gc-report.sh`](../../scripts/worktree-gc-report.sh)、[`scripts/resource-cleanup-executor.py`](../../scripts/resource-cleanup-executor.py)、[`scripts/tests/new-task-worktree.test.sh`](../../scripts/tests/new-task-worktree.test.sh)、[`scripts/tests/worktree-gc-report.test.sh`](../../scripts/tests/worktree-gc-report.test.sh)、[`scripts/tests/resource-cleanup-executor.test.py`](../../scripts/tests/resource-cleanup-executor.test.py)
- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@1d4ec695883a7d96207d470981c3196302350c27`；环境：Hosted Linux CI（`baseline` / `workflow-governance`）与本地多 worktree 契约测试套件；验收范围：远端 `origin/main` 显式拉取创建、setup 失败现场保留与 `--resume-setup` 幂等恢复、GC 纯只读 JSON 盘点以及含子模块/进程占用普查的 CAS 资源清理事务（承接 `AC-12/13/14/16/20/22`）
- 剩余范围：无（宿主平台与子模块演进由配套契约测试持续守护）

<a id="req-scr-002"></a>
### REQ-SCR-002：Worktree 级端口/产物/会话隔离启动栈与原子状态机契约

Trace ID: O7-REQ-84facb73-fa1f-4af3-9d4a-a044e1e75b47

多工作区运行支撑工具（`scripts/worktree-harness.sh`、`scripts/run-launcher-stack.sh`、`scripts/run-producer-playtest.sh`）必须按当前 git worktree 派生独立端口组、独立 bundle 根目录、独立日志/产物目录、独立 chain node ID 与独立浏览器会话命名空间，原子替换发布 `state.json` 与 `session.meta`；进程探活与 `down` 终止前必须核验 PID、PGID 与稳定 leader identity 一致，`smoke --timeout` 施加共享绝对 watchdog 截止时间，且明确 `ready`/`smoke` 仅证明本地连通性而不代签 headed S6 或发布就绪（承接 `SC-7/9`、`PRD-SCRIPTS-004` 与 `AC-4/9/10/11`）。

- 系统设计状态：已覆盖
- 系统设计依据：[Worktree 隔离 Harness 启动栈与状态流](design.md#worktree-isolated-harness)
- 实现状态：已验证
- 实现与验证依据：[`scripts/worktree-harness.sh`](../../scripts/worktree-harness.sh)、[`scripts/run-launcher-stack.sh`](../../scripts/run-launcher-stack.sh)、[`scripts/run-producer-playtest.sh`](../../scripts/run-producer-playtest.sh)、[`scripts/tests/worktree-harness-contract.test.sh`](../../scripts/tests/worktree-harness-contract.test.sh)、[`scripts/tests/worktree-harness-lifecycle.test.sh`](../../scripts/tests/worktree-harness-lifecycle.test.sh)、[`scripts/tests/worktree-harness-lifecycle-races.test.sh`](../../scripts/tests/worktree-harness-lifecycle-races.test.sh)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11037` 移除 `diagnose` 调试入口，`#11089` 退役独立 Viewer 宿主并调整启动栈和生命周期测试。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#10565` 启动栈切换权威服务结果消费、`#10663` 旧 Viewer 交付入口清退及 PR `#10798` `run-launcher-stack.sh` 退役旧 `builtin_llm` 决策源切流 `provider_backed` 复核）；环境：Hosted Linux CI `baseline` Shell 契约套件与本地 `worktree-harness-{contract,lifecycle,lifecycle-races}.test.sh` 并行隔离回归；验收范围：按 worktree 派生端口组/bundle/日志/node ID/浏览器会话、`state.json` 与 `session.meta` 原子发布、PID+PGID+leader 身份核验终止及共享 watchdog 超时保护（承接 `AC-4/9/10/11`）
- 剩余范围：无（新增 wrapper 按下沉注入契约接入并受生命周期回归约束）

<a id="req-scr-003"></a>
### REQ-SCR-003：本地开发态 Cargo Profile/sccache 包装与确定性发布构建隔离契约

Trace ID: O7-REQ-48e75118-36a3-4cdd-942a-7a6ff9cac485

本地 Rust 编译辅助入口（`scripts/cargo-dev.sh` 与 `scripts/cargo-dev-lib.sh`）必须沿用 Cargo 原生 per-worktree `target/` 解析规则（不覆盖 `CARGO_TARGET_DIR`、不建跨工作区软链接），为开发态命令应用本地开发 profile 与可用 `sccache`；在 `CI=1`/`CI=true`/`OASIS7_FORCE_RAW_CARGO=1` 环境自动回退原始 Cargo 行为，且严禁介入要求 `CARGO_TARGET_DIR` 为空的确定性 WASM 或正式 release 构建链路（承接 `PRD-SCRIPTS-009` 与 `AC-23/23A/24/25/26`）。

- 系统设计状态：已覆盖
- 系统设计依据：[本地开发态 Cargo 包装与确定性构建隔离](design.md#local-cargo-dev-isolation)
- 实现状态：已验证
- 实现与验证依据：[`scripts/cargo-dev.sh`](../../scripts/cargo-dev.sh)、[`scripts/cargo-dev-lib.sh`](../../scripts/cargo-dev-lib.sh)、[`scripts/tests/cargo-dev-lib.test.sh`](../../scripts/tests/cargo-dev-lib.test.sh)、[`scripts/tests/cargo-dev-sccache.test.sh`](../../scripts/tests/cargo-dev-sccache.test.sh)、[`scripts/tests/cargo-dev-worktree-isolation.test.sh`](../../scripts/tests/cargo-dev-worktree-isolation.test.sh)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11207` 将非 CI 构建的 120 秒限制接入 `cargo-dev.sh`，同步更新 sccache 契约测试。原验收基线 `2026-12-21`（`1d4ec69588`）；环境：Hosted Linux CI `baseline` 脚本契约套件与本地多工作区开发编译环境；验收范围：Cargo 原生 per-worktree `target/` 隔离、本地开发 profile 与 `sccache` 自动包装、`CI=1`/`OASIS7_FORCE_RAW_CARGO=1` 原始 Cargo 回退及确定性 WASM/release 构建零污染边界（承接 `AC-23/23A/24/25/26`）
- 剩余范围：无

<a id="req-scr-004"></a>
### REQ-SCR-004：PR 评审线程显式回读工具与单次静默 CI 终态等待器契约

Trace ID: O7-REQ-757286cb-ab27-40fe-92c2-8cc6c522da8b

PR 协同辅助工具（`scripts/pr-review-threads.py` 与 `scripts/governance/wait-pr-ci.py`）必须提供确定性机器可读输出：`pr-review-threads.py` 默认只读完整分页查询，仅在显式指定 PR 与互斥线程范围时核验归属、执行 resolve 并写后回读验证；`wait-pr-ci.py` 在等待期间零输出静默跟踪指定 PR 与 source HEAD 的完整门禁集合（拒绝标签空跑代签），在确认必要上游失败或终态收敛时单次输出不超过 2048 字节的去转义结构化摘要（承接 `SC-12C`、`PRD-SCRIPTS-007B/007D` 与 `AC-18C/18D/18E`；显式本地检查见专题 [`REQ-SCR-005`](precommit/pre-commit.prd.md#req-scr-005)）。

- 系统设计状态：已覆盖
- 系统设计依据：[PR 评审线程工具与单次静默 CI 等待器](design.md#pr-review-and-silent-ci-wait)
- 实现状态：已验证
- 实现与验证依据：[`scripts/pr-review-threads.py`](../../scripts/pr-review-threads.py)、[`scripts/governance/wait-pr-ci.py`](../../scripts/governance/wait-pr-ci.py)、[`scripts/tests/pr-review-threads.test.py`](../../scripts/tests/pr-review-threads.test.py)、[`scripts/governance/tests/wait-pr-ci.test.py`](../../scripts/governance/tests/wait-pr-ci.test.py)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：低信号，仅 `#11207` 在评审线程测试中接入本地命令守卫子套件，等待器和线程工具未变。原验收基线 `2026-12-22` / `487ccfa24f`（含 PR `#10513` 防止已跳过标签空跑工作流遮蔽 `required-gate` 回归复核）；环境：Hosted Linux CI `baseline` / `workflow-governance` 单测（`wait-pr-ci.test.py` 24 项用例与 `pr-review-threads.test.py`）及真实 GitHub PR 协同流水线；验收范围：评审线程只读完整分页查询与显式写后回读校验、`wait-pr-ci.py` 绑定指定 source HEAD 的静默等待、防标签空跑代签及 2048 字节结构化终态摘要预算（承接 `AC-18C/18D/18E`）
- 剩余范围：无

### 资源清理接口

```bash
python3 scripts/resource-cleanup-executor.py \
  --repo-root <repo> --worktree <registered-path> \
  --branch <topic> --expected-head <full-oid> \
  --base-ref refs/remotes/origin/main
# squash/rebase 合入时显式加 --pr <number>；检查当前事实后再用 --execute。
```

`--base-ref` 仅允许 `refs/remotes/origin/main` 或已交付到 origin/main 的 `refs/heads/main`；缺失基线时保留，不自动 fetch。expected 已在 base 祖先链即可证明合入，不要求已 prune 的远端 topic 存在；仅 pushed 不足。显式 PR 证明需同仓库、正确 head/base、真实 merged 且 merge commit 可达。

unknown ignored 文件、真实 target 目录、target 符号链接和改动 config 均保留；与仍存在 canonical config 字节一致的副本，以及能验证与目标 worktree 已跟踪源码对应的普通 Python 字节码缓存可重建。缓存目录名本身不构成可删除证明，未知内容、符号链接和无法验证的字节码仍保留。Linux/macOS 以有界 ps、原生启动身份和 lsof 观察当前操作用户进程，并补充可见的跨用户目标占用者。无关系统进程的身份读取失败不扩大为目标资源未知；当前用户进程或可见目标占用者的身份、覆盖或查询结果不明确时保留，不自动 sudo。该检查证明有限观察域内未发现占用，不声称覆盖不可见的其他用户进程，也不锁住后续新进程。Windows 不执行删除。

执行前重查 Git、base 与材料，remove 成功后才用事务核验 base 并按 expected 删除 branch；另一 worktree 检出、tip/base 改变或 ref 重建均保留并报告部分完成。JSON 的 `eligible`、`blocked_reasons`、`worktree_removed` 和 `branch_removed` 反映实际结果。

含子模块时默认保留；`--allow-submodules` 仅启用[含子模块工作区的有条件清理](../engineering/workflow/source-of-truth.md#submodule-worktree-cleanup)，不放宽身份、交付、材料、锁定或占用保护。该选项可用于预览，只有同时传入 `--execute` 才会先非强制反初始化，再执行一次 `--force`。已初始化和缓存的递归子模块均核对 gitlink、暂存区、未推送/不可达对象和独立 Git 数据；自定义 config/hooks、改动默认模板及未知或进行中的 Git 操作资料均保留；未知 ignored 资料、共享或外置 Git 数据、未覆盖的本地 refs/reflog 提交均阻断。默认模板按相同相对路径逐字节匹配当前 Git 或系统 `/usr/bin/git` 的安装模板，允许 Git 版本切换遗留的原样 sample；不读取用户模板配置，也不使用 `GIT_EXEC_PATH` 覆盖目录。远端证明来自当前本地 remote refs，调用前按需正常 fetch；工具不声称远端引用实时有效。JSON 附带 `submodule_gitdirs` 和 `submodule_force_remove`，后者只在实际成功执行该删除后为 true。

Trace refs: O7-REQ-a805d965-b040-44ba-9af1-68ca3c96b2d8；本接口承接同一清理保护要求。

## 3. AI System Requirements (If Applicable)
- Tool Requirements: Bash 校验、脚本帮助文档、CI 调用链路。
- Evaluation Strategy: 以脚本失败定位时长、重复脚本数量、CI 脚本稳定性趋势评估。

## 4. Technical Specifications
- Architecture Overview: scripts 模块是工程自动化执行层，向开发、测试、发布提供可组合命令入口，强调“单一职责 + 明确输出”。
- Integration Points:
  - `scripts/`
  - `doc/scripts/precommit/`
  - [脚本专题索引](prd.index.md)（现行脚本专题与发布级 WASM 构建入口）
  - `scripts/run-launcher-stack.sh`
  - `scripts/run-producer-playtest.sh`
  - `scripts/worktree-harness.sh`
  - `scripts/cargo-dev.sh`
  - `scripts/new-task-worktree.sh`
  - `scripts/pr-review-threads.py`
  - `scripts/worktree-gc-report.sh`
  - `scripts/resource-cleanup-executor.py`
  - `scripts/build-wasm-module.sh`
  - `testing-manual.md`
  - `.github/workflows/*`
- Edge Cases & Error Handling:
  - 参数缺失：立即失败并打印最小可执行示例。
  - 依赖缺失：输出依赖安装提示与环境检查命令。
  - 超时：长脚本超时后输出中间进度并建议重试策略。
  - 权限不足：不可写目录或权限异常时给出路径修复建议。
  - 并发冲突：同产物目录并发执行时强制隔离输出。
  - fallback 误用：未满足触发条件时拒绝 fallback。
  - worktree 并行：同一分支或同一用户同时开多个 worktree 时，端口、bundle、日志、browser session 与 chain node id 必须按 worktree 隔离，避免互相踩踏。
  - worktree bootstrap：源 worktree 脏、目标路径已存在、目标分支已在其他 worktree 检出或 `<module>/<task>` 为空时，必须阻断并打印修复建议。
  - bootstrap followups：`--json` 模式下即便开启 `--with-harness`，也不得把 harness 子命令的人类输出混入 JSON；模块文档不存在时只报告缺失，不替用户静默创建空文档，人类可读 `Next:` 指引优先指向已存在的模块文档或 `doc/README.md`（不引导直接新建未登记顶层 `doc/<module>/prd.md`），并提示按单分支本地提交、`check-local.py` 验证收敛后成批推送完整 PR。
  - task PR closure（已退役）：早期专用收口脚本及“source 分支落后于 comparison ref 时阻断”规则已退役；现行合入按开发流程规范 §4.2 使用 `gh pr merge --squash --match-head-commit`，`main` 前进或 `BEHIND` 本身不要求 rebase 或重跑 CI。
  - PR review thread：查询、写入或回读确认失败时非零返回，不能把结果不明报为已解决。resolve 只代表线程状态；合入前按开发规范检查当前 PR 和 source HEAD、必要 CI、适用评审、冲突、权限与用户限制。
  - `.pm` rebase conflict helper（已退役）：原辅助入口已随本地 `.pm` 执行器退役，历史实现仅留于 Git history；`.pm/` 既有用户资料按 `.pm/README.md` 保持只读。
  - resource cleanup：从目标外运行，明确 repo/path/branch/expected HEAD；先正常 fetch 更新基线，停止已知使用者。资料或占用不明时保留。
  - worktree report：missing/prunable/locked、dirty/untracked/ignored 与不可读原因按事实报告，不隐式修改资源。
  - local cargo target：默认使用各 worktree 内的 `target/`，固定路径工作区复用自身产物；跨 worktree 只通过 sccache 复用支持的编译结果。不设置外部 namespace、租约、缓存登记或自动回收。deterministic wasm / release 脚本若要求 `CARGO_TARGET_DIR` 为空，必须继续走原始 cargo 入口而不是 `cargo-dev.sh`。
- Non-Functional Requirements:
  - NFR-SCR-1: 核心脚本具备可读帮助信息与失败语义说明。
  - NFR-SCR-2: 主入口脚本在 Linux/macOS 环境可执行一致。
  - NFR-SCR-3: CI 脚本接口稳定，破坏性改动需预告与回归。
  - NFR-SCR-4: 脚本默认输出不得包含敏感信息。
  - NFR-SCR-5: fallback 流程必须可追溯到故障诊断记录。
  - NFR-SCR-6: worktree harness 的状态文件必须机器可读，允许 agent 直接拿到 URL、端口组、输出目录与 PID，而不依赖 stdout 文本解析。
  - NFR-SCR-7: 同一仓库下至少两份 worktree 可在默认配置下并行起栈，不因固定端口或全局 bundle 目录直接冲突。
  - NFR-SCR-10（已退役）：对应已退役的 `PRD-SCRIPTS-007` 专用 PR 收口脚本；现行 PR 创建与受保护合入遵循开发流程规范。
  - NFR-SCR-11: 交付事实以实际 PR merged 为准；清理暂缓只报告具体保留项，不改变代码已交付事实。
  - NFR-SCR-12: 分支、工作区和清理规则遵循开发流程规范，不额外引入任务身份或复用授权。
  - NFR-SCR-12A: GC JSON 稳定且只读，包含事实和不可读原因，不包含清理命令或资格判断。
  - NFR-SCR-13: 开发态 target 默认位于各工作区内并由 Git 忽略；工作区创建无需编译工具链或符号链接权限，普通 Cargo 目录不被入口脚本修改。
- Security & Privacy: 脚本不得在默认输出中泄漏密钥；涉及网络调用时需要显式参数与最小权限。任务 worktree 新建分支的 origin/main 拉取按 AC-12 默认执行，并在帮助中声明；不增加远端写权限。

## 5. Risks & Roadmap
- Phased Rollout:
  - MVP (2026-03-03): 固化脚本分层与主入口规范。
  - v1.1: 增加高频脚本的契约测试与参数回归。
  - v2.0: 建立脚本治理仪表（稳定性、复用率、故障恢复时间）。
- Technical Risks:
  - 风险-1: 历史脚本行为差异导致切换成本。
  - 风险-2: 入口过多导致文档与实际调用脱节。
  - 风险-3: 若 worktree harness 只包壳而不下沉到 `run-launcher-stack.sh` / `run-producer-playtest.sh` 契约层，后续上层脚本仍会靠 grep stdout 和全局目录工作，隔离性会继续失真。
  - 风险-4: 若 worktree 创建仍只有口头规范、没有标准脚本，团队会继续混用手工 branch/path 命名，导致多任务并行难以搜索、回收与审计。
  - 风险-5: 若 `--with-harness` 破坏 JSON/stdout 纯度，agent 侧自动化会从“稳定入口”退回“半结构化抓取”。
  - 风险-6（历史）：早期未统一 `gh pr merge --match-head-commit` 受保护合入路径时的本地合流风险；现已由开发流程规范 §4.2 与分支保护承接。
  - 风险-7: 清理未经合入、资料或使用检查可能丢失用户工作；无法确认时保留资源并报告原因。

## 6. Validation & Decision Record
- Test Plan & Traceability:

旧 TASK-SCRIPTS 编号只定位历史建档/实施范围，不恢复当前排期或必建 Issue 要求；未匹配的原过程保留固定 Git 来源。脚本参数、失败/恢复语义、并行隔离与下列验证方法继续有效。
| PRD-ID | 历史来源或验证入口 | 测试层级 | 验证方法 | 回归影响范围 |
| --- | --- | --- | --- | --- |
| PRD-SCRIPTS-001 | TASK-SCRIPTS-001/002/005/009/011 | `test_tier_required` | 脚本分层与入口清单核验 | 日常开发链路稳定性 |
| PRD-SCRIPTS-002 | TASK-SCRIPTS-002/003/005 | `test_tier_required` + `test_tier_full` | 参数契约与失败语义回归 | CI 稳定性与故障定位效率 |
| PRD-SCRIPTS-002 / AC-18I | 历史入口 `scripts/viewer-software-safe-step-regression-smoke.sh`（已随 `#7446` 移除） | 历史手动工具层预检，当前无活跃等价免 Runtime 夹具 | 历史曾以临时 HTML fixture 验证浏览器工具链与 summary/state 产物；现存 `scripts/viewer-software-safe-step-regression.sh` 依赖真实 Runtime，属不同层正式验证，不代签旧夹具语义 | 浏览器工具链与产物契约 |
| PRD-SCRIPTS-007B / AC-18C/D | `python3 scripts/pr-review-threads.py` / `scripts/tests/pr-review-threads.test.py` | `workflow_governance` | `--help` + Python 线程分页、显式目标校验与回读确认回归 | PR 评审线程查询与显式 resolve 契约 |
| PRD-SCRIPTS-007D / AC-18E | python3 scripts/governance/wait-pr-ci.py --help | workflow_governance | scripts/tests/pr-review-threads.test.py 加载 scripts/governance/tests/wait-pr-ci.test.py，回放分页、竞态、超时与输出预算 | PR 等待与失败诊断 |
| PRD-SCRIPTS-003 | TASK-SCRIPTS-003/004/005/010 | `test_tier_required` | fallback 使用条件抽样检查 | 排障闭环和风险控制 |
| PRD-SCRIPTS-004 | TASK-SCRIPTS-014 | `test_tier_required` | `bash -n` + `--help` + 双实例并行 smoke + `state.json` / ready payload 检查 + 文档治理检查 | 多 worktree 并行执行稳定性与 agent 可驱动性 |
| PRD-SCRIPTS-005 | PR / Issue 按需 | `test_tier_required` | 真实 Git hook 失败保留、resume 幂等与身份冲突回归 | bootstrap 数据保护 |
| PRD-SCRIPTS-006 | PR / Issue 按需 | `test_tier_required` | `--init-docs` / `--with-harness` JSON 与互斥契约 | 可选环境初始化 |
| PRD-SCRIPTS-008 | PR / Issue 按需 | `test_tier_required` | cleanup Git/进程/材料/CAS 回归、Linux/macOS host smoke 与 GC 事实回归 | 用户资料和并发资源保护 |
| PRD-SCRIPTS-009 | TASK-SCRIPTS-021/022 | `test_tier_required` | `bash -n` + `--help` + 原生 target 跨 worktree 隔离与参数透传检查 + `AGENTS.md`/scripts/testing 文档口径一致性检查 + 文档治理检查 | 多 worktree Rust 开发回归速度与 deterministic wasm/release 口径隔离 |
- Decision Log:
| 决策ID | 选定方案 | 备选方案（否决） | 依据 |
| --- | --- | --- | --- |
| DEC-SCR-001 | 主入口 + fallback 分层治理 | 全脚本平级使用 | 分层更利于稳定维护。 |
| DEC-SCR-002 | 参数契约显式化 | 依赖隐式约定 | 可减少 CI 误用与回归。 |
| DEC-SCR-003 | fallback 仅在受控场景启用 | 默认对所有场景开放 | 可避免过度依赖应急链路。 |
| DEC-SCR-004 | 用独立 `cargo-dev.sh` 包装开发态 profile 与 sccache，target 沿用 Cargo 原生解析 | 直接把所有 cargo 流程切到同一个全局 `CARGO_TARGET_DIR` | 集中存放但按 worktree 隔离的 target 不增加跨工作区复用；移除链接、登记与租约，依赖 Cargo 自身的构建锁及 sccache。正式构建围栏不变。 |

开发脚本只提供 Git worktree、本地 Cargo 开发配置、运行隔离和真实验证。普通 PR 使用 Git、gh、实际 CI 与评审，不依赖本地 PM 身份。资源清理保留用户资料、未提交、未推送及使用中资源。
