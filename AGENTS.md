# Oasis7 Agent Entry Point

通用规范见[开发流程规范](doc/engineering/workflow/source-of-truth.md)，模块上下文见[工程知识导航](doc/engineering/design.md#task-scoped-engineering-context-design)。简单任务当前会话完成；多任务并行按[独立开发会话](doc/engineering/workflow/parallel-decomposition.md#independent-development-sessions)承接。外部个人工具说明（如 RTK）缺失不阻塞开发，且不覆盖仓库规范或用户授权。

- **分支与工作区：** 独立分支修改，禁改 `main` 或主 worktree，保留他人工作。先查 `git worktree list --porcelain` 复用干净路径；新增用 `./scripts/new-task-worktree.sh <module> <task> --base <ref>`（遵循 `oasis7.task-worktrees-root`，不用 App `create_worktree`/fork/handoff 绕过）。含子模块清理按规范 §5.1 用 `resource-cleanup-executor.py --allow-submodules`。
- **Rust 与目录边界：** 普通开发不在本地跑重型 Rust 构建，交由 PR CI 验证（[验证分工](doc/engineering/workflow/source-of-truth.md#local-rust-validation)）；各 worktree 用本地 `target/` 并等待 Cargo 锁。`third_party/` 只读（门禁拦截）；Rust 参考 `third_party/rust-skills/AGENTS.md`。
- **PR 切片与门禁：** 遵循[切片与熔断规范](doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)（由 `PR Boundary Gate` 必过门禁强制校验 `Slice-Type`、`Allowed-Crates`、PR 切片四环 L0–L3、LOC 上限、英文标题/commit、`third_party/` 与 `Merge-Hold`）。适用锁边界的切片先建零改动 Draft；禁将新业务/跨层切流伪装为 `Chore`；`pr-boundary-override` 严禁 Agent 自贴。复杂拆分见[项目拆解](doc/engineering/workflow/parallel-decomposition.md)与 [parallel-development](.agents/skills/parallel-development/SKILL.md)。
- **质量与评审：** 遵循[最小完整改动](doc/engineering/workflow/source-of-truth.md#minimal-complete-change)、[设计检查与修复](doc/engineering/workflow/source-of-truth.md#root-cause-design-check)和[验证与评审](doc/engineering/workflow/source-of-truth.md#3-验证与评审)（安全/权限/共识/持久化/CI/门禁须独立评审；普通检索、读文档与常规自检在当前会话完成，不默认派生 subagent；跨层新要求关联唯一 Trace ID）。角色见 `.agents/roles/`，方法见 `.agents/skills/README.md`。

## 常用命令

- **Rust / 本地检查：** 默认跑轻量预检 `python3 scripts/check-local.py --profile quick` 与选测规划 `python3 scripts/check-local.py --profile affected --dry-run --format json`（文档改动含 `./scripts/doc-governance-check.sh`）；`./scripts/cargo-dev.sh ...`（canonical：`env -u RUSTC_WRAPPER cargo ...`）与实跑 `--profile affected` 仅按[验证分工](doc/engineering/workflow/source-of-truth.md#local-rust-validation)定向按需使用（冷 `target/` 禁跑大包编译）；详细测试见 `testing-manual.md`；Agent 游戏实玩按[§3.1](doc/engineering/workflow/source-of-truth.md#agent-gameplay-selftest)执行[自测手册](doc/testing/manual/agent-runtime-self-playtest.manual.md)。
- **边界预检与 PR：** `./scripts/check-pr-boundaries.sh --slice <Type> --allowed-crates <csv>`；PR 标题与 commit 用英文；`gh pr create`；`ci-priority`（付费 Larger Runner）与 `ci-hotfix`（CI 止血快车道）**未经明确授权严禁添加**；合入前单次复核 `gh pr checks <pr> --required` 并用 `gh pr merge <pr> --squash --match-head-commit <head>`。
- **等待 CI：** 单次运行 `python3 scripts/governance/wait-pr-ci.py --pr NUMBER --head-sha SHA --json`（转入后台异步任务后立即结束当前回合等完成唤醒，严禁循环轮询 `gh pr checks`/任务状态或拉取全量日志），结束后按[合入规范](doc/engineering/workflow/source-of-truth.md#42-评审与合入)复核。
