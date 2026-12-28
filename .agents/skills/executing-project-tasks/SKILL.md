---
name: executing-project-tasks
description: Use when implementing and finishing an authorized oasis7 change.
---

# executing-project-tasks

通用规则见[开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)与[切片与熔断规范](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)；本方法只保留执行步骤。

## 1. 启动前核对

1. **范围、拆分与计划：** 明确问题、验收与用户限制。简单修改直接用 PR；多结果或跨模块任务先按[项目拆解](../../../doc/engineering/workflow/source-of-truth.md#project-decomposition)与 [parallel-development](../parallel-development/SKILL.md) 拆解，并按[子任务关联](../../../doc/engineering/workflow/source-of-truth.md#code-task-sub-issues)（原生 sub-issue 可选）、[预计 PR 边界](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-scope)及[30 文件规模建议](../../../doc/engineering/workflow/source-of-truth.md#code-task-file-limit)补齐当前批次的 `N`、逐片边界与 checklist。适用[架构复杂度审查](../../../doc/engineering/workflow/source-of-truth.md#architecture-design-review)的变更先运行 [reviewing-architecture-design](../reviewing-architecture-design/SKILL.md)。
2. **认领与并发防撞：** 接手已有 Issue 前按[日常开发](../../../doc/engineering/workflow/source-of-truth.md#2-日常开发)核对认领/暂停并在原 Issue 留言确认（代码队列同步按[领取与状态维护](../../../doc/engineering/workflow/source-of-truth.md#coding-agent-task-claim)更新标签）。触碰高扇出 crate、`Cargo.lock` 或共享工作流入口，以及新开 PR 前先查 `gh pr list`，同子任务默认保持一个在途开放 PR。
3. **工作区与前置锁边界：** 检查 `git worktree list --porcelain` 优先复用干净路径，确需新增用 `./scripts/new-task-worktree.sh`，保留各 worktree 本地 `target/`。适用锁边界的切片仅为当前 `k/N` 创建零改动契约 Draft 锁定 `Slice-Type`、`Allowed-Crates` 与 `Non-Goals` 后再编码；普通 PR 按[§4.2](../../../doc/engineering/workflow/source-of-truth.md#42-评审与合入)创建。按[验收准备](../../../doc/engineering/workflow/source-of-truth.md#code-task-acceptance-readiness)核对输入、入口和观察点。

## 2. 最小完整实现与范围变化

1. **读源码再改动：** 定向检索目标目录、按标题/行号分段读取大文档与源码（不为常规检索、读文档或普通自检派生 subagent；触发强制独评或 §3.1 试玩时仅向 subagent 传精确路径与范围摘要），沿调用和数据流确认消费者，按[最小完整改动](../../../doc/engineering/workflow/source-of-truth.md#minimal-complete-change)完成必要消费者、测试、配置和文档。新增能力前优先复用仓库已有实现与标准库，不为未确认的未来用途预留抽象。
2. **根因修复与追踪：** 缺陷先按[设计检查与修复](../../../doc/engineering/workflow/source-of-truth.md#root-cause-design-check)核对设计（有缺陷先补受影响文档再修实现，同 PR 完成）；跨层要求变更按[要求追踪规范](../../../doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md)复用既有 Trace ID 并更新本次涉及的关系。
3. **连续提交与范围变更：** 独立会话在单分支用清晰本地 commit 连续推进并成批推送，不默认转派 subagent。发现范围/依赖偏离计划时，按[范围变化的处置](../../../doc/engineering/workflow/source-of-truth.md#task-scope-change)先更新原 Issue/PR 计划与剩余承接（不自动扩大已锁定的 `Allowed-Crates`）；触发[熔断条件](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md#4-自动熔断阈值与只读拆骨止损协议salvage-protocol)立即停写并转只读拆骨。

## 3. 自测、PR 与收尾

本地收敛后跑一次 `quick`、边界预检及 `affected --dry-run` 选测核对（非 GitHub CI 环境测试脚本与构建严禁超过 `2 min` / `120s`，触发 `LOCAL-GUARD` 拦截或 `120s` 中断后禁止本地重试，直接交由 PR CI）。批量推送后，强制统一单次调用 `python3 scripts/governance/wait-pr-ci.py --pr NUMBER --head-sha SHA --json`（命令转入后台异步任务后立即结束当前回合等完成通知；**严禁使用 `gh run watch` 与 `gh pr checks --watch`**，禁止轮询任务状态/`gh pr checks`；失败优先用其 `log_excerpt` 或按错误模式截取片段，禁止拉取/转发全量日志）。

1. **验证：** 按[验证与评审](../../../doc/engineering/workflow/source-of-truth.md#3-验证与评审)与[本地 Rust 验证分工](../../../doc/engineering/workflow/source-of-truth.md#local-rust-validation)补齐适用单测及无外部依赖集成测试代码，完成本地轻量预检（`python3 scripts/check-local.py --profile quick`、`python3 scripts/check-local.py --profile affected --dry-run --format json` 与 `./scripts/check-pr-boundaries.sh --slice <Type> --allowed-crates <csv>`；`quick` 已含 `doc-governance-check.sh`）；重型 Rust 构建、全量 `test:ui`、批量 `ci-workflow*.test.py` 及任何 `> 2 min`（`120s`）的测试脚本与构建一律交由 PR CI 验证（仅最小定向复现或用户明确要求时在 `<= 2 min` 的单包/单测过滤器范围内按需运行，未经用户明确授权严禁设置 `OASIS7_ALLOW_HEAVY_LOCAL=1`）。
2. **PR 交付与清单同步：** 按[PR 描述要求](../../../doc/engineering/workflow/source-of-truth.md#pr-description)与[默认模板](../../../.github/pull_request_template.md)先写正文文件再用 `gh pr create --title '<English title>' --body-file <path>` 提交并回读确认。对照[前置事实与剩余承接](../../../doc/engineering/workflow/source-of-truth.md#decomposition-evidence-and-remainder)和[PR 实施 checklist](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)回链实际 PR，仅实际合入且本片验收满足后才勾选 `[x]`。
3. **合入与清理：** 合入前核对 HEAD、required checks、适用评审、冲突、权限与 hold，绑定预期 HEAD 执行合入。按[生命周期](../../../doc/engineering/workflow/source-of-truth.md#issue-lifecycle)完成转测或结项。清理独立进行，保留 dirty、未推送、使用中及身份不明资源。

## Related methods

- [verification-before-completion](../verification-before-completion/SKILL.md)
- [parallel-development](../parallel-development/SKILL.md)
- [requesting-repo-owned-review](../requesting-repo-owned-review/SKILL.md)
- [systematic-debugging](../systematic-debugging/SKILL.md)

## Known Failure Modes

局部失败只阻塞依赖动作，其他已授权工作继续。目标或外部影响扩大时确认新增部分；远程结果不明先查询，不重复创建或伪造完成。不以 Task、Project、模型观测或 receipt 代替真实结果。

PR 标题和 commit message 使用英文。
