# Pre-commit 与显式本地修复

- 执行记录: Git、PR、实际 CI 和评审记录；Issue 与 Project 按需使用
- 上游模块 PRD: [scripts 模块 PRD](../prd.md)
- 配对系统设计: [scripts 模块系统设计：显式本地检查与零隐式 Hook](../design.md#explicit-local-check-and-no-implicit-hook)

审计轮次: 5


## 目标
- 普通本地提交不执行格式化、编译、测试、lint 或治理检查；验证按[开发流程规范](../../engineering/workflow/source-of-truth.md)先取得最小有效本地反馈，再由 CI 执行必要检查；适用评审与实际保护设置继续约束合入。
- 将普通提交的兼容入口与操作者显式触发的修复/诊断分开，避免把本地便利脚本误报为 lifecycle proof。

## 范围
- **范围内**：维持“普通本地提交不隐式执行检查”的合同，为已安装旧版仓库 `pre-commit` hook 的工作区提供安全清理指引，并指明现行显式本地检查与格式化入口。
- **范围内（历史说明）**：旧兼容壳 `scripts/pre-commit.sh`、其旧测试 `scripts/pre-commit.test.sh` 及显式修复包装 `scripts/fix-precommit.sh` 已随 `#7446` 移除，不再复活 no-op 壳。
- **范围外**：在本专题重复定义 `commit` / `required` / `full` 覆盖矩阵或 CI 分层。

## 稳定工程需求声明

<a id="req-scr-005"></a>
### REQ-SCR-005：普通本地提交零隐式 Hook 与显式按需本地检查入口契约

Trace ID: O7-REQ-17f0f7bc-caec-4288-ab0e-ee2f9253bb8a

仓库不得在普通本地 `git commit` 路径上安装或隐式触发格式化、编译、测试或治理拦截器（不读取也不修改暂存区），支持开发者在同一任务分支内通过低成本内部提交分步演进；推送或发起 PR 前的显式只读验证统一收敛至 `python3 scripts/check-local.py --profile quick` / `--profile affected`（含非阻断 `workflow_advisory` 切片规模提示），显式格式修复走 `env -u RUSTC_WRAPPER cargo fmt --all` 并在审查 `git diff` 后显式暂存。

产品适用性：N/A；reason=本地提交体验与按需预检工具契约，不改变外部玩家功能；scope=`scripts/check-local.py` 与 `doc/scripts/precommit/`。

- 系统设计状态：已覆盖
- 系统设计依据：[显式本地检查规划与零隐式 Hook 边界设计](../design.md#explicit-local-check-and-no-implicit-hook)
- 实现状态：已验证
- 实现与验证依据：[`scripts/check-local.py`](../../../scripts/check-local.py)、[`scripts/tests/ci-local-check.test.py`](../../../scripts/tests/ci-local-check.test.py)、[`scripts/tests/ci-local-check-plan.test.py`](../../../scripts/tests/ci-local-check-plan.test.py)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11207` 对显式本地构建和测试设置 120 秒上限，普通提交未新增隐式检查。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#10712` 在 `check-local.py` 中退役 `--canonical-only` 旧标志及 PR `#10839` 物化 `ordinary_execution_contract.packages` 供 `oasis7-ci check-graph` 精确消费复核）；环境：Hosted Linux CI（`baseline` / `workflow-governance`）与本地 `ci-local-check.test.py` / `ci-local-check-plan.test.py` 契约回归；验收范围：普通 `git commit` 零内置隐式 Hook 拦截、`check-local.py --profile quick|affected` 只读规划与 `workflow_advisory` 合批提示、以及显式 `cargo fmt` 修复隔离边界
- 剩余范围：无

## 接口 / 数据
- 普通本地提交不运行仓库内置 hook，不读取或修改暂存区，不调用 `rustfmt`、`cargo`、`npm`、`ci-tests.sh` 或治理脚本；开发者可在同一任务分支内用多个本地 commit 低成本记录内部步骤，待显式本地检查收敛后再成批推送到单个完整 PR，避免逐小步高频 push 反复启动并取消远程 CI。
- 日常按包开发反馈使用 `./scripts/cargo-dev.sh ...`，推送或提 PR 前的只读显式检查使用 `python3 scripts/check-local.py --profile quick` 或 `--profile affected`（含非阻断 `workflow_advisory` 任务文件规模与合批提醒，见 [testing-manual.md](../../../testing-manual.md#local-check-entry)）。`./scripts/ci-tests.sh commit` 保留为显式诊断/开发命令，不由普通 commit 调用，也不是 lifecycle proof。
- 显式 Rust 格式修复使用 `env -u RUSTC_WRAPPER cargo fmt --all`（检查使用 `env -u RUSTC_WRAPPER cargo fmt --all -- --check`），执行前后审查 `git diff` 并显式暂存，不自动修改暂存区，也不替代只读 `check-local.py`。
- 需要显式本地 required 检查时优先按[测试手册本地检查入口](../../../testing-manual.md#local-check-entry)选择 `check-local.py`（或按原合同运行 `./scripts/ci-tests.sh required`）；不应通过任何 Git hook 隐式触发。
- 不另设 frozen-head Pre-PR Ready 或 `claim-ready` 通用准入；实际 required CI 与适用评审要求以开发流程规范和当前保护设置为准，本文不解除任何现行必需检查。
- 规则归属：
  - 普通 commit 不隐式执行检查定义：canonical workflow 与本文件
  - 显式本地只读检查入口：`testing-manual.md#local-check-entry` 与 `scripts/check-local.py`
  - required/full 覆盖命令矩阵：`doc/testing/ci/ci-test-coverage.prd.md` 与 `scripts/ci-tests.sh`
  - required/full 分层定义：`doc/testing/ci/ci-tiered-execution.prd.md`
  - case 标签定义（`test_tier_required`/`test_tier_full`）：`doc/testing/ci/ci-testcase-tiering.prd.md`

## 最小验收命令
- `python3 scripts/check-local.py --profile quick`
- `env -u RUSTC_WRAPPER cargo fmt --all -- --check`
- `./scripts/ci-tests.sh commit`（仅在需要显式 commit tier 诊断时运行）

## Git Hook（旧工作区清理说明）
- **新工作区无需安装任何仓库 `pre-commit` hook**；旧的 `scripts/pre-commit.sh` 已随 `#7446` 删除，按旧指引安装会导致 `git commit` 调用不存在的文件而失败。
- 若旧工作区此前手动安装过 `.git/hooks/pre-commit`（或在 worktree 中共享 `git rev-parse --git-path hooks/pre-commit`），请先查看内容确认后再清理：
  - 若 hook 仅包含仓库旧调用（`./scripts/pre-commit.sh`），直接移除该 hook 文件即可；
  - 若 hook 同时包含个人自定义逻辑，请**仅删除对 `./scripts/pre-commit.sh` 的旧调用行**，完整保留其他自定义逻辑。

## 失败修复
- 若 `git commit` 报 `scripts/pre-commit.sh: No such file or directory`，按上一节先检查 `git rev-parse --git-path hooks/pre-commit` 对应文件内容，仅移除对已退役 `./scripts/pre-commit.sh` 的调用并保留个人自定义逻辑。
- Rust 格式漂移时运行 `env -u RUSTC_WRAPPER cargo fmt --all`，审查 `git diff` 后再显式暂存；显式只读检查失败时按 `python3 scripts/check-local.py --profile quick` / `--profile affected` 或 `./scripts/ci-tests.sh commit` 的失败签名逐项修复。
- `required` 或 CI 失败不是“pre-commit 失败”；其分层、覆盖和修复路由由 `doc/testing/ci/ci-tiered-execution.prd.md`、`doc/testing/ci/ci-test-coverage.prd.md` 与对应失败签名管理。

## 里程碑
- **当前态**：普通本地提交不安装也不触发仓库 hook（旧 `scripts/pre-commit.sh` / `scripts/fix-precommit.sh` 已随 `#7446` 退役）；显式本地检查由 `scripts/check-local.py` 与 `scripts/cargo-dev.sh` 承载，格式修复直接使用 `env -u RUSTC_WRAPPER cargo fmt --all`，CI tier 定义留在 `doc/testing/ci/`。

## 风险
- **覆盖时延**：未做最小有效本地验证时，回归可能延后到 CI required gate 才暴露；不得据此重新把检查塞回普通 commit。
- **环境差异**：本地与 CI 依赖不同可能造成结果不一致。
