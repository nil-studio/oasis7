# Oasis7 Agent Entry Point

通用规则见 [开发流程规范](doc/engineering/workflow/source-of-truth.md)。简单任务由当前会话完成；并行代码开发默认由多个[独立开发会话](doc/engineering/workflow/source-of-truth.md#independent-development-sessions)承接。每个会话负责实现、自测、适用评审和 PR/CI 跟进，满足必要检查及用户授权后交付。

按任务从[工程知识导航](doc/engineering/design.md#task-scoped-engineering-context-design)进入相应模块与检查来源。环境另行提供的 RTK 等个人工具说明只在明确配置且可读取时参考；缺失不阻塞仓库开发，也不覆盖仓库主责规范或当前用户授权。

- 在独立分支修改；不在 main 或主 worktree 编辑。保留用户和其他执行者的工作。
- 工作区先检查 `git worktree list --porcelain` 并优先复用干净、未占用的固定路径；确需新增使用 `./scripts/new-task-worktree.sh <module> <task> --base <ref>`，遵循 `oasis7.task-worktrees-root` 配置。除用户明确指定外，不用 App `create_worktree`、worktree fork 或 handoff 绕过仓库入口。
- 含子模块的 worktree 清理按开发规范 §5.1，通过 `resource-cleanup-executor.py --allow-submodules` 显式启用有条件例外；不直接用强制删除绕过检查。
- 普通代码开发不要求本地重型 Rust 构建，由当前 PR 的 CI 验证；本地轻量检查及按需构建见[验证分工](doc/engineering/workflow/source-of-truth.md#local-rust-validation)。
- Cargo 默认使用各 worktree 的本地 `target/`，无需预先准备。日常反馈用开发 wrapper，正式验收保留 canonical 命令和参数。
- `third_party/` 只读；Rust 工作参考 `third_party/rust-skills/AGENTS.md`。
- 按完整可验收结果组织[小而完整的 PR](doc/engineering/workflow/source-of-truth.md#small-complete-pr)：符合适用切片的 Crate、相邻环、行数与活跃路径边界时，建议规模内的独立任务默认单 PR 收口，内部步骤用本地 commit 连续完成并成批推送；按真实交付收益及既有硬边界决定拆分，不为无外部等待的同域迁移、边界修复或同类配置拆微 PR。必要原子修改在适用硬边界内保留完整性；未拆分的简单修改可直接用 PR，Project 按需使用。
- 复杂项目先按[项目拆解](doc/engineering/workflow/source-of-truth.md#project-decomposition)组织可用模块增量、关键依赖和整体验收，只细化当前及近期批次；这些拟执行任务在建单/拆单时写明[预计 PR 总数（`N`）与有序切片范围](doc/engineering/workflow/source-of-truth.md#planned-pr-scope)，父项引用子项安排，远期范围保留目标、前置和下一动作。使用 [parallel-development](.agents/skills/parallel-development/SKILL.md) 核对[前置事实与剩余承接](doc/engineering/workflow/source-of-truth.md#decomposition-evidence-and-remainder)、真实消费者、验收准备与领取。N 是可调整的预计值；调整前更新受影响的计划与原因，不扩大当前 PR 已锁定的白名单。每个子任务原则上只保持一个在途开放 PR，确需独立前置解阻时沿既有例外处理，及时集成。
- 已明确范围的执行 Issue 在原正文维护[PR 实施 checklist](doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)，关联每片范围、验收与实际 PR；仅实际合入且本片验收满足才勾选。父项引用子项清单，保留已完成条目和未完义务的去向。
- 每个可独立交付的代码任务[尽量不超过 30 个代码文件](doc/engineering/workflow/source-of-truth.md#code-task-file-limit)，包含测试、脚本和生成代码，同任务跨 PR 累计观察；超过时复核拆分收益，偶发合理的较大原子任务或独立极小 PR 简述原因即可，任务级文件数不作为停工或合入门禁。
- 仓库文档及 Issue、PR、评审和交接文字遵循[语言与写作要求](doc/engineering/workflow/source-of-truth.md#language-and-writing)。
- 问题根因确认后，先按[设计检查与修复](doc/engineering/workflow/source-of-truth.md#root-cause-design-check)核对适用要求与系统设计：有缺陷先补受影响文档再修实现；纯实现 bug 直接修复验证，不强制改正确设计。
- 新增或实质修改的跨层要求按[要求追踪规范](doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md)关联唯一声明、适用设计与当前 PR：复用同一要求的 Trace ID，不把它当任务身份或准入条件，不为简单编辑虚构要求或补齐三层。
- 重要新抽象、协议、跨层设计与批量适配，按[架构方案定稿前与实施中的复杂度审查](doc/engineering/workflow/source-of-truth.md#architecture-design-review)在定稿前独评，并在结构性风险暴露时复审；普通局部修改保持轻量。独立评审的其他强制范围按[验证与评审](doc/engineering/workflow/source-of-truth.md#3-验证与评审)执行。专业关注点见 `.agents/roles/`，方法见 `.agents/skills/README.md`。
- 实施按[最小完整改动](doc/engineering/workflow/source-of-truth.md#minimal-complete-change)核对影响范围与复用边界；新发现或范围扩大按[范围变化的处置](doc/engineering/workflow/source-of-truth.md#task-scope-change)判断归属，评审按[有依据的评审](doc/engineering/workflow/source-of-truth.md#evidence-based-review)区分缺陷与非阻断建议。

### PR Boundaries, Scope-Lock & Slicing Gate (Hard Rules)
- **Authoritative Spec & Upfront Task Plan:** Read [pr-slicing-and-circuit-breaker.md](doc/engineering/workflow/pr-slicing-and-circuit-breaker.md) before decomposing issues or opening PRs. Current and near-term executable tasks record estimated PR count (`N`) and ordered slice scopes (`PR k/N`, type, allowed crates, estimated LOC/files, deliverable/consumer, acceptance, dependencies and non-goals). Parent and unrefined future scope retain goals, prerequisites and next actions; N is an adjustable estimate, not a progress metric.
- **Scope-Lock Contract:** For slices subject to scope-lock (including cross-layer work, permission changes, important persistence protocol changes, or >800 non-lock LOC feature/cutover work; [§2](doc/engineering/workflow/pr-slicing-and-circuit-breaker.md#2-三段式暗发布切片模型dark-launch-slicing) reuse and single-slice provisions still apply), lock `Slice-Type` and `Allowed-Crates` in the current zero-diff Draft PR before coding; refresh an unused empty contract branch to its declared target baseline (latest `origin/main` by default, or the fixed validated prerequisite for stacked development). `Planned-Slice: k/N` is a manual plan association. Ordinary PR creation follows [§4.2](doc/engineering/workflow/source-of-truth.md#42-评审与合入). Update the affected plan before extending its scope; this does not expand the locked crate whitelist or stop unrelated ready work.
- **Mandatory Slicing:** Apply the serial Dark / Adapter / Cutover model and its scope triggers in [§2 of the slicing specification](doc/engineering/workflow/pr-slicing-and-circuit-breaker.md#2-三段式暗发布切片模型dark-launch-slicing), including its separate Bugfix and Docs/Chore provisions. Never disguise new business/host logic or cross-layer cutovers as Chore.
- **Blast Radius Cap:** Per-PR workspace crate and adjacent architecture ring caps follow [§3](doc/engineering/workflow/pr-slicing-and-circuit-breaker.md); maintainer override requires `pr-boundary-override` label (never self-applied by Agents).
- **Circuit Breaker:** Follow the [actual breaker conditions](doc/engineering/workflow/pr-slicing-and-circuit-breaker.md#4-自动熔断阈值与只读拆骨止损协议salvage-protocol). Branch drift alone only warns (>60 commits; stronger warning >150); unresolved integration conflicts or relevant changed inputs require actual combination verification, not automatic salvage by count. Two consecutive evidenced implementation/integration regressions trigger salvage; attributable infrastructure or unrelated failures do not count.
- **Local Preflight:** Run `./scripts/check-pr-boundaries.sh --slice <Type> --allowed-crates <csv>` before pushing.

## 常用命令

- Rust canonical：`env -u RUSTC_WRAPPER cargo ...`
- 本地开发：`./scripts/cargo-dev.sh ...`
- 使用各 worktree 的本地 Cargo target，等待 Cargo 构建锁；不为绕过锁而更换 `CARGO_TARGET_DIR`。
- 测试：`testing-manual.md`；UI/Web 见 S6。
- 按[测试分工](doc/engineering/workflow/source-of-truth.md#issue-lifecycle)，开发者随 PR 完成单元测试及不依赖外部条件的集成测试；合入后仍有复杂测试才转交原 Issue。测试任务按[接收规则](doc/engineering/workflow/source-of-truth.md#test-task-acceptance)及[操作手册](testing-manual.md#test-issue-acceptance)认领、执行和结项。
- Agent 游戏功能验证须按[规范触发范围](doc/engineering/workflow/source-of-truth.md#agent-gameplay-selftest)执行[自测操作手册](doc/testing/manual/agent-runtime-self-playtest.manual.md)：主 Agent 组织独立试玩、读取正式游戏 Skill、核对世界结果并修复复测；缺前置如实报告，普通 CI 不代签实玩。
- 显式本地检查见 [测试手册](testing-manual.md#local-check-entry)：`python3 scripts/check-local.py --profile quick` 执行固定 baseline；`--profile affected` 沿可信 planner 选测，未适配组在执行前 blocked；formal 必须显式 tier，当前 full 只支持规划。入口按实际 Linux 能力与输入范围报告，不替代原 canonical 验收。
- PR：按[PR 描述要求](doc/engineering/workflow/source-of-truth.md#pr-description)填写并更新正文；`gh pr create`、`gh pr checks <pr> --required`。
- `ci-priority` 标签会路由至付费 Larger Runner，见[高优 CI 快车道标签](doc/engineering/workflow/source-of-truth.md#ci-priority-label)；除非获得用户明确授权，不得擅自为 PR 添加或使用。
- 合入：满足适用评审、检查及用户限制后，执行 `gh pr merge <pr> --squash --match-head-commit <expected-head>`。

PR 标题和 commit message 使用英文。
