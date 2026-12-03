# 托管 Control 调用（历史参考，已由 #7317 退役）

> **历史状态**：原 `custody-control-call` 与 `custody-host-*` CLI 子命令已随 #7317 从 `oasis7_game_client` 移除，不再作为现行可操作入口。现行仍在用的独立 Dev/Test 账号工具（`dev-test-accounts-v1`）与 `broker-call` 等入口（见 `crates/oasis7_game_client/src/commands.rs`）保持各自独立的安全边界，不构成已退役托管控制 socket 的等价替代。以下仅保留原历史合同与隔离边界供追溯。

## 历史模型调用边界

原 `native-broker-custody-v1` / `custody-native-v1` 模式曾通过私有 stdin 向已移除的 `custody-control-call --socket <approved-socket>` 提交闭合 JSON（仅支持 V1 TestSession，`api_version:1`、固定 `resource_id`、稳定 `request_id` 与闭合 `method`：`initialize` / `tools_list` / `heartbeat` / `request_finish` / `request_abort`）。模型不得选择服务 origin、文件路径、账户、密钥或凭据；unknown 后保留原 ID 与完整原输入，不得换 ID 规避未知状态。

历史语义区分 `accepted`（控制请求受理）、`historical`（已记录响应）与 `unknown`（需原请求恢复或操作者处理）；`close_requested` 不等同于 World Closed 或 TestSession Closed，自然超时或 ACK 不替代世界权威结果，且不得切换普通持钥客户端绕过缺失能力。

## 历史操作者与隔离边界

Host 与模型须使用不同受限 OS 主体或已批准的远程隔离；Host 私有 vault、wrapping key、客户端签名 seed 与 capability 不提供给模型，Native SID/CSRF 和 Owner/Executor seed 不迁入 Host，mode0600 / descriptor / Passkey 本身不证明隔离。

原操作者命令 `custody-host-init`、`custody-host-enroll`、`custody-host-bind`、`custody-host-claim`、`custody-host-profile` 与 `custody-host-serve` 均已随 #7317 退役。Enrollment、bind、fresh-MFA 批准、credential claim 与冷恢复（保留原 nonce/body/scope，未知不退款、不重签替代原件）等历史安全边界继续保留作审计参考，不作为当前可执行命令或部署验收证据。
