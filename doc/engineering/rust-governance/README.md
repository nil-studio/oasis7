# Rust 工程治理入口

本目录维护 Rust 文件结构、workspace 共性、架构依赖与协议产物的工程契约：

- [Rust 1200 行与结构切片治理需求](rust-1200-line-root-cause-governance-2026-03-29.prd.md)（`REQ-RUST-008`）与[配对系统设计](rust-1200-line-root-cause-governance-2026-03-29.design.md)
- [Rust 工程契约需求](rust-engineering-contracts.prd.md)（`REQ-RUST-001`～`REQ-RUST-007`）：Workspace 治理、架构边界、五层净室拓扑、Feature 图冻结和协议产物的范围与验收。
- [Rust 工程契约系统设计](rust-engineering-contracts.design.md)：配置等价、方向矩阵、五层净室拓扑、编译单元拆包、Feature 事实策略、生成生命周期及验证；目标设计不表示未接线检查已自动启用。
- [Rust 工程契约验证手册](rust-engineering-contracts.manual.md)：工具就绪后的逐项验收方法、真实正反例和证据范围；不记录执行完成态。

文件体量的扫描结果由 `scripts/check-rust-file-size.sh` 产生（除 `1200` 行硬上限与结构切片扫描外，传入 `--base/--head` 时同步执行 `950` 行增量软棘轮 `RUST_FILE_SOFT_LINE_LIMIT=950` 与单行 `< 5` 顶层/块级分号拦截），required gate 在选中 `rust_baseline` 组时通过
`scripts/ci-tests.sh required --group rust_baseline`（或完整 `required`）调用该脚本；本地也可直接运行该脚本（`check-local.py --profile quick` 仅含通用 `baseline`，不含 `rust_baseline`）。文档不复制扫描清单或完成任务
ledger，避免一次性 burn-down 记录重新成为当前规则。

Workspace 与协议治理按设计中的实施范围逐步落地，当前能力与缺口见专题基线。`Cargo.toml` 现含 106 个活跃 workspace 成员（102 `crates/*` + 4 `tools/*`），按 `scripts/check-pr-boundaries.sh` `crate_to_ring_static()` 静态分布为 `L0=35, L1=22, L2=25, L3=24; unmapped=0`；`oasis7_runtime_host` 与 `oasis7_game_client` 五切片拆包（`oasis7_runtime_world_host`、`oasis7_runtime_agent_host` 归 `L1`；`oasis7_game_client_identity`、`oasis7_game_client_sdk`、`oasis7_game_client_dev_test` 归 `L3`）均已完成且在全工作区均为 0 反向依赖。
通用开发和合入条件仍由[开发流程规范](../workflow/source-of-truth.md)主责；
交付事实保留在 PR、实际 CI 与评审记录。

2026-02 round3、2026-03 burn-down 批次及已删除 baseline 的历史证据保留在
GitHub task、Git history 与 git history；它们不是 active task
入口，也不在本目录恢复。
