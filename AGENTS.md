# Oasis7 Agent Entry Point

通用规则见[开发流程规范](doc/engineering/workflow/source-of-truth.md)，按任务从[工程知识导航](doc/engineering/design.md#task-scoped-engineering-context-design)进入模块与检查来源。简单任务由当前会话完成；并行代码开发由多个[独立开发会话](doc/engineering/workflow/source-of-truth.md#independent-development-sessions)承接，各自负责实现、自测、适用评审与 PR/CI 跟进。外部个人工具说明（如 RTK）缺失不阻塞开发，且不覆盖仓库规范或用户授权。

- **分支与工作区：** 在独立分支修改，不在 `main` 或主 worktree 编辑，保留他人工作。先查 `git worktree list --porcelain` 并优先复用干净路径；确需新增用 `./scripts/new-task-worktree.sh <module> <task> --base <ref>`（遵循 `oasis7.task-worktrees-root`，不用 App `create_worktree`/fork/handoff 绕过）。含子模块清理按规范 §5.1 使用 `resource-cleanup-executor.py --allow-submodules`。
- **Rust 与只读目录：** 普通开发不要求本地重型 Rust 构建，由 PR CI 验证，详见[验证分工](doc/engineering/workflow/source-of-truth.md#local-rust-validation)。各 worktree 使用本地 `target/` 并等待 Cargo 锁（不改 `CARGO_TARGET_DIR` 绕过）。`third_party/` 只读；Rust 参考 `third_party/rust-skills/AGENTS.md`。
- **任务拆分与 PR 边界：** 按[小而完整的 PR](doc/engineering/workflow/source-of-truth.md#small-complete-pr)、[项目拆解](doc/engineering/workflow/source-of-truth.md#project-decomposition)、[预计 PR 边界](doc/engineering/workflow/source-of-truth.md#planned-pr-scope)、[PR 实施 checklist](doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)与[30 文件任务规模建议](doc/engineering/workflow/source-of-truth.md#code-task-file-limit)组织交付；并行拆分用 [parallel-development](.agents/skills/parallel-development/SKILL.md)。硬边界、前置契约 Draft 锁边界、三段式切片及熔断协议以[切片与熔断规范](doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)为准：适用锁边界的切片须先以零改动 Draft 锁定 `Slice-Type` 与 `Allowed-Crates`；严禁将新业务/宿主逻辑或跨层切流伪装为 `Chore`；维护者豁免标签 `pr-boundary-override` 严禁 Agent 自贴。
- **质量、追踪与评审：** 遵循[语言与写作要求](doc/engineering/workflow/source-of-truth.md#language-and-writing)、[最小完整改动](doc/engineering/workflow/source-of-truth.md#minimal-complete-change)、[范围变化的处置](doc/engineering/workflow/source-of-truth.md#task-scope-change)、[设计检查与修复](doc/engineering/workflow/source-of-truth.md#root-cause-design-check)和[有依据的评审](doc/engineering/workflow/source-of-truth.md#evidence-based-review)。新增或实质修改跨层要求按[要求追踪规范](doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md)关联同一 Trace ID。强制独立评审与[架构复杂度审查](doc/engineering/workflow/source-of-truth.md#architecture-design-review)按[验证与评审](doc/engineering/workflow/source-of-truth.md#3-验证与评审)执行；角色关注点见 `.agents/roles/`，方法见 `.agents/skills/README.md`。

## 常用命令

- **Rust：** canonical `env -u RUSTC_WRAPPER cargo ...`；日常开发 `./scripts/cargo-dev.sh ...`
- **边界预检：** `./scripts/check-pr-boundaries.sh --slice <Type> --allowed-crates <csv>`
- **测试与自检：** 见 `testing-manual.md`（UI/Web 见 S6；本地入口 `python3 scripts/check-local.py --profile quick|affected` 见 [local-check-entry](testing-manual.md#local-check-entry)）。测试分工与接收按[生命周期](doc/engineering/workflow/source-of-truth.md#issue-lifecycle)与[测试接收规则](doc/engineering/workflow/source-of-truth.md#test-task-acceptance)；Agent 游戏功能验证按[触发范围](doc/engineering/workflow/source-of-truth.md#agent-gameplay-selftest)执行[自测手册](doc/testing/manual/agent-runtime-self-playtest.manual.md)。
- **PR 与合入：** 按[PR 描述要求](doc/engineering/workflow/source-of-truth.md#pr-description)填写正文；`gh pr create`、`gh pr checks <pr> --required`。`ci-priority` 会路由至付费 Larger Runner（见[高优 CI 标签](doc/engineering/workflow/source-of-truth.md#ci-priority-label)），未经用户明确授权严禁添加。满足检查与授权后用 `gh pr merge <pr> --squash --match-head-commit <expected-head>` 合入。

PR 标题和 commit message 使用英文。
