# oasis7 hosted_public_join 托管身份、托管密钥与受限执行（设计文档）

- 对应需求文档: `doc/p2p/blockchain/hosted-public-join-managed-identity-custody.prd.md`
- 对应GitHub Issue/Project task truth: GitHub Issue / GitHub Project

审计轮次: 1

本文 §1～11 承接 hosted player 的生产身份与资产托管；[§12](#dev-test-accounts-design)定义供外部 Agent 使用的开发测试账号工具。开发工具复用游戏客户端与世界权威，按当前能力与验收实施；历史扩张要求已退役，部署和实际接入仍待验证。

账号认证现由[多凭证系统设计](hosted-public-join-key-based-onboarding.design.md)承接：标准 Passkey、可选邮箱、HttpOnly 账号会话与独立世界控制授权；本设计仍拥有资产 custody、强认证与权限分层，不把登录成功视为资产出签。

## 1. 设计目标
- 把 `hosted_public_join` 从“preview player-session + browser local key”推进到“普通玩家可登录、服务端可托管、后续可自托管升级”的正式产品架构。
- 让 runtime、viewer、custody backend、LiveOps 和后续 bridge/asset 系统围绕同一组身份主键工作，而不是继续把 `player_id`、浏览器密钥和 signer 语义混在一起。
- 保持现有 hosted access 平面边界不回退：public player plane 继续公开，private control plane 继续私有，托管密钥进入新的 custody plane，而不是回流到浏览器。

## 2. 当前代码真值
| 维度 | 当前状态 | 设计结论 |
| --- | --- | --- |
| Hosted session issue | `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_player_session.rs` 已管理 `player_id/device_session_id/release_token`、slot lease、refresh/release，并支持稳定 `player_id` 的复用发放 | public player session 与 device-session recovery 基线已落地，但 `signer_ref`/custody sign lane 仍未进入正式 contract |
| Hosted strong auth | `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_strong_auth.rs` 通过 `OASIS7_HOSTED_STRONG_AUTH_*` + `approval_code` 给特定 `action_id` 出 preview grant | 已有 backend reauth 前置，但不是正式 custody sign lane |
| Hosted account persistence backend | `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/store.rs` 中的 IdentityStore 持久化 Identity v2 身份。`OASIS7_HOSTED_ACCOUNT_STORE_BACKEND=file\|tablestore` 选择 SQLite 或 Tablestore | 本机开发使用隔离的 SQLite，托管部署可配置 Tablestore。已退役的单机 JSON 账号库不再提供登录或导入 |
| Legacy bootstrap off for hosted | `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/launcher_viewer_auth_bootstrap_tests.rs` 与 `oasis7_game_launcher_tests.rs` 已断言 `hosted_public_join` 不得获得本地 viewer auth bootstrap 通道 | hosted 模式已停止从 `config.toml` 或 env 直注 host key 到浏览器，托管环境不得获得该本地通道 |
| Browser local persistence | `crates/oasis7_viewer/software_safe_src/viewer_hosted_auth_state_module.js` 现仅持久化 `hostedAccountId/playerId/deviceSessionId/releaseToken/sessionEpoch/issuedAtUnixMs`，旧版 `privateKey` 残留会在读取时清洗掉 | hosted 浏览器已不再把长期私钥写入 `localStorage`；当前剩余缺口是邮件投递与 custody sign，而不是浏览器长期材料 debt |
| Viewer auth bootstrap implementation | 原 `oasis7_web_launcher/viewer_auth_bootstrap.rs` 已随 #7357 移除；现行 trusted-local bootstrap 位于 `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/static_http.rs`（验证见同目录 `launcher_viewer_auth_bootstrap_tests.rs`） | 该本地通道仅属于 trusted-local preview，托管环境不得获得或回流该路径 |

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | 保持 `hosted_account_id`、`player_id`、`device_session_id` 与 `signer_ref` 的身份职责分离；账号登录保留稳定玩家入口，邮箱仅为可选登录凭证。 | [目标身份模型](#4-目标身份模型) | identity broker 与 runtime/account registry | 不代表 managed signer、production 邮件投递或真实跨设备恢复已经实现。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | hosted 浏览器仅持久化设备会话恢复材料，不持久化长期托管 signer。 | [浏览器存储策略](#6-浏览器存储策略) | viewer auth-state module | 当前验证范围不含历史 `privateKey` 缓存清洗。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | 保留旧 `localStorage privateKey` 残留须在读取时清洗的现有要求，并把本设计中的已实现状态与其验证缺口分开。 | [当前代码真值](#2-当前代码真值) | viewer auth-state module；回归测试仍待补齐 | 本文不声称该清洗行为已有精确回归覆盖。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | hosted player 的 public、identity、custody 与 private control planes 保持边界；不得据此扩展 node、validator 或 governance signer 的托管范围。 | [目标平面拆分](#3-目标平面拆分) | runtime 与既有 custody/governance authority | 不定义 node、validator 或 governance signer 的生产 custody。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | `prompt_control_apply`、`prompt_control_rollback` 与 `main_token_transfer` 等高风险动作目标态需经过 step-up、风险判定和 custody sign。 | [风险分级与出签策略](#7-风险分级与出签策略) | runtime 与未来 custody-service delivery | managed custody sign lane 当前未实现；本表不把目标态写成现有能力。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 邮箱 challenge 应拒绝无效凭据并施加 resend/burst 限流；有效账户可恢复既有 player identity。 | [推荐组件](#5-推荐组件) | hosted account identity broker | 当前单测不覆盖 production 邮件送达、重复账户合并或完整风控冻结流程。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 已签发的 device session 可刷新、撤销或在恢复后重新签发；runtime 仍是 player/entity 绑定真值。 | [Runtime / Viewer 对接原则](#hosted-runtime-viewer-boundary) | runtime session authority 与 viewer | 本地 issuer 单测不证明 hosted 部署或完整设备丢失/账户恢复 runbook。 |
| 产品 N/A：reason=external-wallet bind、cooldown 与 transfer-out 是尚未交付的专业资产 custody 路径，当前产品要求不承诺该升级功能；scope=self-custody migration、cooldown 与 transfer-out；[托管身份专业要求](hosted-public-join-managed-identity-custody.prd.md#hosted-custody-user-experience) | 自托管升级必须通过显式 external-wallet bind 或 transfer-out 路径，并避免把托管私钥回传浏览器。 | [实现顺序](#10-实现顺序) | runtime/account 与资产转移 owners，具体交付 owner 待任务绑定 | self-custody bind、cooldown 与 transfer-out 仍属后续阶段。 |
| Trace refs: O7-REQ-6b906d19-8858-4b62-9526-5952cfc9ad8b；[REQ-ENTRY-CANDIDATE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-candidate-001) | 对外阶段必须继续表述为 `limited playable technical preview`，不能将设计目标当作已投产 hosted wallet。 | [当前阶段口径](#11-当前阶段口径) | producer/system review 与 claims review | 本设计不授权 production launch 或更改当前阶段。 |
| 产品 N/A：reason=分层 SMTP/store/signer/approval secret 隔离是部署与运维证据，不构成单独玩家体验承诺；scope=dev、staging、production 环境间的 hosted identity/custody 配置与数据隔离；[Hosted custody 技术要求](hosted-public-join-managed-identity-custody.prd.md#3-technical-requirements) | dev、staging、production 仍须隔离 SMTP、account store、signer/approval secrets、风控阈值和对外 claims；当前阶段记录不能替代分层部署证据。 | [当前阶段口径](#11-当前阶段口径) | hosted identity/custody deployment owner，须由分层交付任务绑定 | 本文没有 staging/production 隔离的 live evidence，也不据此声称环境边界已验证。 |
| Trace refs: O7-REQ-56c3a553-8216-4e44-86dc-bd368f3b53cb；[REQ-DEV-TEST-ACCOUNTS-001](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-001) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | 单个可信服务保管测试凭据，明确客户端、世界与测试编排职责。 | [开发工具条款](#dev-test-accounts-boundaries) | runtime_engineer／blockchain_ops_engineer／qa_engineer | 账号工具待实现；部署与实际调用仍待验证。 |
| Trace refs: O7-REQ-8b95aab7-037d-45cc-8d02-e320d1ea4570；[REQ-DEV-TEST-ACCOUNTS-002](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-002) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | 账号目录和不可变会话支持多账号选择及并行隔离，配置变化不重置旧用量。 | [开发工具条款](#dev-test-accounts-sessions) | runtime_engineer／blockchain_ops_engineer／qa_engineer | 账号工具待实现；部署与实际调用仍待验证。 |
| Trace refs: O7-REQ-9dfc3e3f-250d-4e90-a246-42a7fcdc2ef5；[REQ-DEV-TEST-ACCOUNTS-003](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-003) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | 复用正式工具及原操作；停用与恢复不复活旧写权，准确报告世界结果。 | [开发工具条款](#dev-test-accounts-operations) | runtime_engineer／blockchain_ops_engineer／qa_engineer | 账号工具待实现；部署与实际调用仍待验证。 |
| Trace refs: O7-REQ-7405a6cf-1d2a-4518-8521-013b64ae33c7；[REQ-DEV-TEST-ACCOUNTS-004](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-004) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | 先验证实际接入，本地与远程外部 Agent 分别完成真实双账号验收。 | [开发工具条款](#dev-test-accounts-adapters) | runtime_engineer／blockchain_ops_engineer／qa_engineer | 账号工具待实现；部署与实际调用仍待验证。 |
| Trace refs: O7-REQ-eceb5bd0-3ef8-4fee-b21d-1e191fc5ae8b；[REQ-DEV-TEST-ACCOUNTS-005](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-005) 产品 N/A：reason=开发测试账号后台的专业管理要求，不改变玩家或发行承诺；scope=账号服务多环境管理； | 登录后按权切换，环境隔离，日常启停额度连续。旧站一次性退役，新站另批预算并从空目录启用。 | [统一管理入口](#account-service-multi-environment) | runtime_engineer／blockchain_ops_engineer／qa_engineer | #11149 部分实现，待线上验收。 |

## 3. 目标平面拆分
- `public player plane`
  - 对外可见: 静态网页、世界只读快照、guest/player session 入口、低风险 gameplay 输入
  - 不可见: operator control API、长期 signer、custody backend
- `identity plane`
  - 负责邮箱登录、OTP、device session、account recovery、rate limit
  - 输出: `hosted_account_id`, `device_session_id`, `player_session`
- `custody plane`
  - 负责 `signer_ref`、托管签名、step-up 授权、风险策略、审计日志
  - 对 public browser 永远只输出签名结果或 challenge state，不输出托管私钥
- `private control plane`
  - 继续承载世界启停、事故处理、运营控制、operator-only GUI actions

## 4. 目标身份模型
| 身份层 | 主键 | 生命周期 | 存储位置 | 用途 |
| --- | --- | --- | --- | --- |
| Hosted account | `hosted_account_id` | 长期 | identity store | 登录与恢复 |
| Player identity | `player_id` | 世界范围长期 | runtime/account registry | 玩家实体和世界内归属 |
| Device session | `device_session_id` | 短期 | browser + identity plane | 当前设备登录态 |
| Managed signer | `signer_ref` | 长期 | custody plane | 托管签名能力 |
| External wallet binding | `external_account_id` | 长期 | account registry | 自托管升级 |

设计规则:
- `hosted_account_id` 不直接等于 `player_id`，以便后续支持跨世界、跨设备与运营账户合并。
- `player_id` 不直接承载托管密钥引用，统一通过账户或 signer binding 间接关联。
- `device_session_id` 可以失效、轮换、冻结；它只服务当前设备，不等于账户长期身份。
- `signer_ref` 是 runtime/asset/custody 的唯一长期签名引用，底层后端可替换，但 API 语义不能漂移。

## 5. 推荐组件
- `hosted-account-service`
  - `start_login(channel, handle)`
  - `complete_login(challenge_id, code_or_link, device_info)`
  - `recover_account(handle, recovery_proof)`
- `player-session-broker`
  - `issue_guest_session(world_id)`
  - `exchange_account_for_player_session(hosted_account_id, device_pubkey)`
  - `refresh_device_session(device_session_id)`
  - `revoke_device_session(device_session_id)`
- `managed-custody-service`
  - `provision_signer(account_id, policy_profile)`
  - `prepare_sign(signer_ref, action_id, payload_digest)`
  - `approve_sign(authz_id, step_up_proof)`
  - `finalize_sign(authz_id)`
- `wallet-transition-service`
  - `bind_external_wallet(account_id, external_account_id, proof)`
  - `request_transfer_out(account_id, target_account_id, scope)`
  - `complete_transfer_out(request_id)`

## 6. 浏览器存储策略
- 允许:
  - `device_session_id`
  - 非导出的 device key handle 或等价短期浏览器材料
  - UI locale、非敏感 feature flags
- 禁止:
  - 托管 signer 明文私钥
  - node signer / governance signer / host key
  - 原始 OTP、长期 step-up token
- 兼容过渡:
  - hosted 浏览器当前只保留设备会话材料与页内临时 key；旧版 `localStorage privateKey` 残留会在读取时被清洗。
  - 后续切到真实邮件 provider / custody sign lane 时，仍应保留旧缓存迁移与提示逻辑，避免历史浏览器状态漂移回长期密钥路径。

## 7. 风险分级与出签策略
| 动作类 | 示例 | 浏览器本地可完成 | 需要 step-up | 需要 custody sign |
| --- | --- | --- | --- | --- |
| `guest_read` | 观战、读状态 | 是 | 否 | 否 |
| `player_gameplay` | 移动、普通玩法输入、低风险 chat | 是 | 否 | 否 |
| `creator_control_preview` | `prompt_control_preview` | 否 | 可选 | 视策略而定 |
| `creator_control_high_risk` | `prompt_control_apply` / `rollback` | 否 | 是 | 是 |
| `asset_transfer` | `main_token_transfer` | 否 | 是 | 是 |
| `governance_admin` | 治理或 treasury 相关动作 | 否 | 是 | 是，但不建议复用 player custody |

规则:
- gameplay 输入继续尽量留在 player session / device session 层，避免每个动作都经过 custody service。
- `main_token_transfer` 的 hosted 目标态不再是永久 `blocked`，而是进入 `step-up + managed custody sign` lane。
- governance/admin 如需浏览器入口，优先走独立更高等级 plane，不与普通 player custody 混用。

## 8. KMS / custody backend 边界

本节约束生产 player custody 目标；[开发测试账号工具](#dev-test-accounts-design)只服务隔离测试环境，不构成本节生产托管能力的证明。
- 上层契约固定为 `signer_ref + sign API + audit trail`。
- 后端可以有两类实现:
  - `KMS/HSM direct key`
    - 适用于算法、吞吐与成本满足时
    - 优点: 私钥不可导出、托管语义清晰
  - `KMS-wrapped sealed key backend`
    - 适用于运行时算法或吞吐不适合直接落到 KMS key API 时
    - 优点: 可以保留上层 trust boundary，同时降低厂商耦合
- 不允许的实现:
  - 浏览器直接拿托管私钥
  - HTML/bootstrap 注入长期 signer
  - 只靠 `approval_code` + env signer 的长期生产运行

<a id="hosted-runtime-viewer-boundary"></a>
## 9. Runtime / Viewer 对接原则
- Runtime
  - 只校验 session、capability、签名证明和 `signer_ref` 绑定
  - 不直接关心邮箱明文
  - `player_id -> entity` 绑定继续由 runtime 真值维护
- Viewer
  - UI 上显示 `Oasis ID`、登录状态、custody mode、设备状态
  - 默认不显示公钥输入框；“外部钱包绑定”单独作为高级入口
  - 对旧 preview 路径要明确提示“这是 trusted-local preview，不是 hosted public join 正式模式”

## 10. 实现顺序
1. `hosted-managed-identity-doc-freeze`
   - 冻结产品和 trust boundary
2. `hosted-account-identity-broker`
   - 增加 hosted account 与登录因子
3. `device-session-and-runtime-binding`
   - 替换浏览器 `privateKey` 持久化，改成设备会话模型
4. `managed-custody-sign-api`
   - 新增 `signer_ref` 和 sign API
5. `step-up-auth-and-risk-policy`
   - 让高风险动作进入可审计的 step-up 体系
6. `external-wallet-bind-and-transfer-out`
   - 提供托管退出与自托管升级
7. `qa-abuse-and-liveops-runbook`
   - 形成运营和风控收口

## 11. 当前阶段口径
- 当前已成立:
  - `hosted_public_join` 已禁止 legacy host key bootstrap 直接进入 hosted mode
  - public player session / preview strong-auth contract 已存在
  - hosted account 邮箱登录 broker 已落地，viewer 正式入口已切到 hosted account login
  - hosted account registry 已支持 `file/tablestore` 双 backend；默认 `auto` 模式下无 OTS 配置走本地文件，有 `OASIS7_HOSTED_ACCOUNT_TABLESTORE_*` 或 `ALIYUN_OTS_*` 时自动切到 Aliyun Tablestore，并支持自动建表
  - hosted 浏览器已切到 `device_session + in-memory ephemeral Ed25519` 恢复模型，不再持久化 hosted player 私钥
- 当前未成立:
  - managed custody sign lane
  - self-custody bind / transfer-out 正式能力
  - 风控冻结与恢复 runbook
- 结论:
  - 当前仍是 `limited playable technical preview`
  - 本文描述的托管身份方向已有第一版实现，但距离生产级 hosted login / managed custody 仍有明显缺口

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [目标身份模型](#4-目标身份模型) | hosted viewer entry 保留稳定 hosted account/player identity/session 关联；凭证方式不改变 primary mode。 | [测试分层手册](../../../testing-manual.md)规定 required-tier 选择；旧 Launcher email broker 测试已在 `#10021` 退役；现行 Identity v2 单元与烟测：`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/store/tests.rs::legacy_account_file_is_rejected_without_touching_it`、`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/email.rs::tests::email_login_preserves_account_when_registration_closed_and_does_not_allocate_world`、`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/world_tests.rs::world_adapter_roundtrip_keeps_parent_and_fences_late_release`、`::email_account_cannot_refresh_or_release_another_worlds_control` 与 `scripts/hosted-account-staging-smoke.sh`；本地 Rust 单元层，`test_tier_required`。 | 对应实现任务的 Issue evidence 与冻结候选单测结果。 | 不证明 production 邮件送达、跨世界账户映射或 managed signer 绑定。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [浏览器存储策略](#6-浏览器存储策略) | viewer 持久化 hosted browser session 时只保留身份和设备/session 恢复字段。 | [viewer hosted auth-state tests](../../../crates/oasis7_viewer/software_safe_src/viewer_hosted_auth_state_module.test.js)：`recovers snake_case hosted player session storage and migrates it to the canonical key shape`；本地 Vitest 层，`test_tier_required`。 | 对应实现任务的 Issue evidence 与冻结候选 Vitest 结果。 | 该测试检查 canonical payload；它不直接断言旧 `privateKey` 缓存清洗。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [当前代码真值](#2-当前代码真值) | 旧 `privateKey` 缓存读取时清洗是设计记录的现状声明；需有专门负例才能独立验证。 | N/A; reason=仓内没有直接覆盖历史 privateKey 残留清洗的精确回归测试; scope=旧 viewer localStorage cache migration; owner_role=viewer_engineer; evidence_ref=hosted-public-join-managed-identity-custody.design.md#2-当前代码真值; re-evaluate=补充并运行对应旧缓存回归测试时 | 当前设计状态声明；未来对应实现任务 Issue evidence 与负例结果。 | 不能从 canonical session payload 测试推导旧缓存清洗已验证。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [目标平面拆分](#3-目标平面拆分) | hosted public join 不应解析 trusted-local viewer auth bootstrap。 | [测试分层手册](../../../testing-manual.md)规定 required-tier 选择；现有 ID：`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/launcher_viewer_auth_bootstrap_tests.rs::hosted_public_join_disables_viewer_auth_bootstrap_resolution`；本地 Rust 单元层，`test_tier_required`。 | 对应实现任务的 Issue evidence 与冻结候选单测结果。 | 不验证 KMS/HSM custody、node/governance signer 隔离或 hosted production planes。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [风险分级与出签策略](#7-风险分级与出签策略) | 高风险资产/控制动作目标态应经过 step-up、policy 与 custody sign；当前设计应继续区分 preview strong-auth 与正式 sign lane。 | N/A; reason=正式 managed custody sign lane 尚未实现且仓内没有该行为的匹配测试; scope=prompt control 高风险出签、main_token_transfer 与生产 custody backend; owner_role=runtime_engineer; evidence_ref=hosted-public-join-managed-identity-custody.design.md#11-当前阶段口径; re-evaluate=managed custody sign lane 首次实现时 | 当前阶段声明；未来实现任务 Issue evidence、单测及集成验证结果。 | 现有 preview strong-auth 不能证明正式 signer_ref 出签或生产风险策略。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [推荐组件](#5-推荐组件) | email challenge 应拒绝错误 OTP 并执行 resend/burst 限流；有效凭据应复用稳定账户/player identity。 | [测试分层手册](../../../testing-manual.md)规定 required-tier 选择；旧 email broker 测试已在 `#10021` 退役；现行 Identity v2 错误 OTP 拒绝/失败次数耗尽与稳定账户/player 复用验证：`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/email.rs::tests::otp_context_purpose_expiry_and_failure_limit_are_persistent`、`::email_login_preserves_account_when_registration_closed_and_does_not_allocate_world`、`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/world_tests.rs::email_account_cannot_refresh_or_release_another_worlds_control` 与 `scripts/hosted-account-staging-smoke.sh`（本地 Rust 单元层，`test_tier_required`）；`hosted_identity/email.rs::issue_email_otp` 的 `email-address`/`email-source` resend/burst `rate_limited` 负例在旧测试退役后暂无现行自动单测覆盖。 | 对应实现任务的 Issue evidence 与冻结候选单测结果。 | 不证明 `issue_email_otp` resend/burst 限流负例（待补 Identity v2 quota 专项单测）、重复账户合并、冻结复核或运营恢复 runbook。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [Runtime / Viewer 对接原则](#hosted-runtime-viewer-boundary) | device session refresh/release 与撤销状态必须维持 player-session authority；runtime 继续维护 player/entity binding。 | [测试分层手册](../../../testing-manual.md)规定 required-tier 选择；现有 ID：`crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_player_session_tests.rs::hosted_player_session_refresh_rotates_registration_grant_for_new_browser_key`、`::hosted_player_session_ledger_recovers_lease_rate_and_revocation_after_restart`；本地 Rust 单元层，`test_tier_required`。 | 对应实现任务的 Issue evidence 与冻结候选单测结果。 | 不证明真实 hosted runtime 的账户恢复流程或 LiveOps device-loss 演练。 |
| 产品 N/A：reason=external-wallet bind、cooldown 与 transfer-out 是尚未交付的专业资产 custody 路径，当前产品要求不承诺该升级功能；scope=self-custody migration、cooldown 与 transfer-out；[托管身份专业要求](hosted-public-join-managed-identity-custody.prd.md#hosted-custody-user-experience) | [实现顺序](#10-实现顺序) | transfer-out/self-custody 仅在有 external wallet bind、冷却与审计回归后可视为验证。 | N/A; reason=external wallet bind 与 transfer-out 当前未实现且没有匹配测试或操作手册; scope=self-custody migration、cooldown 与 transfer audit; owner_role=runtime_engineer; evidence_ref=hosted-public-join-managed-identity-custody.design.md#11-当前阶段口径; re-evaluate=external wallet bind 或 transfer-out 首次实现时 | 当前阶段声明；未来对应实现任务 Issue evidence 与测试/审计工件。 | 不证明外部账户绑定、资产迁移或托管退出已可用。 |
| Trace refs: O7-REQ-6b906d19-8858-4b62-9526-5952cfc9ad8b；[REQ-ENTRY-CANDIDATE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-candidate-001) | [当前阶段口径](#11-当前阶段口径) | 文档与对外 claims 应保留当前 preview 阶段语义，不将目标架构描述成已发布能力。 | N/A; reason=阶段与 claims 是本设计的专业文档判定且没有匹配的自动测试或操作手册; scope=仓内及对外 hosted wallet/custody claims; owner_role=producer_system_designer; evidence_ref=hosted-public-join-managed-identity-custody.design.md#11-当前阶段口径; re-evaluate=阶段或 claims 发生变化并进入独立 review 时 | 本设计阶段记录与对应任务的专业 review evidence。 | 文档结构检查不证明真实服务部署或 release readiness。 |
| 产品 N/A：reason=分层 SMTP/store/signer/approval secret 隔离是部署与运维证据，不构成单独玩家体验承诺；scope=dev、staging、production 环境间的 hosted identity/custody 配置与数据隔离；[Hosted custody 技术要求](hosted-public-join-managed-identity-custody.prd.md#3-technical-requirements) | [当前阶段口径](#11-当前阶段口径) | dev、staging、production 之间的 SMTP、account store、signer/approval secret、风控阈值和 claims 隔离必须由分层环境证据证明。 | N/A; reason=仓内没有覆盖三层 hosted identity/custody 服务隔离的精确测试或手册; scope=staging/production data plane 与独立环境配置; owner_role=blockchain_ops_engineer; evidence_ref=hosted-public-join-managed-identity-custody.design.md#11-当前阶段口径; re-evaluate=分层部署任务提供独立环境验证证据时 | 未来分层部署任务 Issue evidence 与 staging/prod smoke artifact。 | 当前本地单测和文档检查不证明真实环境隔离。 |
| Trace refs: O7-REQ-56c3a553-8216-4e44-86dc-bd368f3b53cb；[REQ-DEV-TEST-ACCOUNTS-001](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-001) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | [开发工具条款](#dev-test-accounts-boundaries) | 单个可信服务保管测试凭据，明确客户端、世界与测试编排职责。 | [开发账号工具验收](../../testing/manual/agent-runtime-self-playtest.manual.md#dev-test-accounts-validation) | 后续实现 PR 的合同／故障回归和实际 Agent 双账号运行结果。 | 当前仅设计，未执行新 profile 或真实环境验收。 |
| Trace refs: O7-REQ-8b95aab7-037d-45cc-8d02-e320d1ea4570；[REQ-DEV-TEST-ACCOUNTS-002](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-002) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | [开发工具条款](#dev-test-accounts-sessions) | 账号目录和不可变会话支持多账号选择及并行隔离，配置变化不重置旧用量。 | [开发账号工具验收](../../testing/manual/agent-runtime-self-playtest.manual.md#dev-test-accounts-validation) | 后续实现 PR 的合同／故障回归和实际 Agent 双账号运行结果。 | 当前仅设计，未执行新 profile 或真实环境验收。 |
| Trace refs: O7-REQ-9dfc3e3f-250d-4e90-a246-42a7fcdc2ef5；[REQ-DEV-TEST-ACCOUNTS-003](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-003) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | [开发工具条款](#dev-test-accounts-operations) | 复用正式工具及原操作；停用与恢复不复活旧写权，准确报告世界结果。 | [开发账号工具验收](../../testing/manual/agent-runtime-self-playtest.manual.md#dev-test-accounts-validation) | 后续实现 PR 的合同／故障回归和实际 Agent 双账号运行结果。 | 当前仅设计，未执行新 profile 或真实环境验收。 |
| Trace refs: O7-REQ-7405a6cf-1d2a-4518-8521-013b64ae33c7；[REQ-DEV-TEST-ACCOUNTS-004](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-004) 产品 N/A：reason=开发测试账号工具的专业要求，不新增玩家或发行承诺；scope=dev-test-accounts-v1； | [开发工具条款](#dev-test-accounts-adapters) | 先验证实际接入，本地与远程外部 Agent 分别完成真实双账号验收。 | [开发账号工具验收](../../testing/manual/agent-runtime-self-playtest.manual.md#dev-test-accounts-validation) | 后续实现 PR 的合同／故障回归和实际 Agent 双账号运行结果。 | 当前仅设计，未执行新 profile 或真实环境验收。 |
| Trace refs: O7-REQ-eceb5bd0-3ef8-4fee-b21d-1e191fc5ae8b；[REQ-DEV-TEST-ACCOUNTS-005](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-005) 产品 N/A：reason=开发测试账号后台的专业管理要求，不改变玩家或发行承诺；scope=账号服务多环境管理； | [统一管理入口](#account-service-multi-environment) | 登录后按权切换，环境隔离，日常启停额度连续。旧站一次性退役，新站另批预算并从空目录启用。 | [多环境验收](../../testing/manual/agent-runtime-self-playtest.manual.md#account-service-multi-environment-validation) | 受控部署、真实会话、拒绝和故障恢复证据。 | 部分实现，独立站点实测不证明统一入口可用。 |

<a id="dev-test-accounts-design"></a>
## 12. 外部 Agent 开发测试账号工具职责与接口

本节承接 [PRD §6](hosted-public-join-managed-identity-custody.prd.md#dev-test-accounts)，定义独立 `dev-test-accounts-v1`。当前为设计目标；旧扩张要求已从有效设计移除，历史定位见 [PRD 退役记录](hosted-public-join-managed-identity-custody.prd.md#retired-cloud-custody-requirements)。专业主责为 runtime_engineer，凭据与部署边界由 blockchain_ops_engineer 审读，真实接入及双账号验证由 qa_engineer 承接。执行安排只维护在 [#5076](https://github.com/nil-studio/oasis7/issues/5076)。

<a id="dev-test-accounts-positioning"></a>
### 12.0 适用边界与三类测试账号／入口定位拆分

为避免把高隔离评测网关误用作日常高频回归前置，也将测试用三类账号与入口拆清职责，互不替代：

| 类别 | 适用场景 | 入口与凭证模式 | 明确边界（不做什么） |
| --- | --- | --- | --- |
| `dev-test-accounts-v1`（含 `account-service-v1` / Workers 适配） | 面向**不可信外部模型**的受控评测沙箱（凭据隔离、有限调用账本、多账号防串号） | 宿主机预置受限服务/连接器与私有策略，模型仅通过闭合工具 `dev_test_accounts_call` / `account_service_call` 调用 | 仅开放 9 个受限方法（`accounts / open / close / describe / task / capabilities / context / move / lookup`）或只读账号选择；**不支持**自助注册、领 Starter、建厂、排产、交易或浏览器 UI；**不作为日常开发/预览回归试玩的默认前置** |
| 日常开发／预览回归测试账号 | 内部高频部署（如预览环境）后的**完整玩法与 Viewer/CLI 闭环回归** | 直接复用正式玩家入口（`oasis7_game_client self-entry` 与 Viewer 账号面板），测试侧维护少量固定 Ed25519 测试账号复用；非生产环境可启用下方 `/accounts/tester/*` 由测试者持独立 Token 自助管理并取回完整凭据 | 仅在明确验证「首次注册／冷入场」时新开账号，避免单点回归反复开临时号耗尽测试世界 `max_participants`；容量由测试环境配额调整或环境重置控制；**不得**用日常回归结果代签 `AC-DEV-01～06` |
| 人工运维管理面（如 Cloudflare Access 保护的 `oasis7-admin`） | 可信运维者对测试环境账号/配置进行人工查看与运维管理 | 面向人类运维的交互式网页认证（SSO / OTP / 2FA） | 交互式登录墙不等于远程自动化 Agent 可用的机器入口；人类管理表单（`account_gateway.mjs`）继续保持独立，**不以管理面替代正式玩家入口** |

<a id="tester-token-account-api"></a>
#### 非生产测试者自助账号 API（`/accounts/tester/*`，#11834）

面向**可信内部测试者／测试 Agent** 在非生产环境（如 `test` / `technical-preview-b1`）下持单个受限 Token 自助管理测试账号并查询完整凭据，直接复用既有 `AccountDirectory` DO 动态目录（`dynamic.rs`）与审计回执，不改变 `account_gateway.mjs` 人类运维后台及 `/accounts/mcp` 不可信模型只读隔离面：

- **非生产强门禁（fail-closed）**：仅当部署配置独立 64 位小写 hex Secret `ACCOUNT_TESTER_API_TOKEN`（不得与消费者 token、KEK、CSRF key 或站点密钥复用）**且** `ACCOUNT_SERVICE_ENVIRONMENT` 明确非空且 `!= "production"` 时开放；`production` 环境或目标账号 `environment == "production"` 一律硬拒绝。
- **独立认证与响应头**：仅接受 `Authorization: Bearer <ACCOUNT_TESTER_API_TOKEN>`（恒定时间比对），拒绝混带 `Cf-Access-Jwt-Assertion`；校验 `config.origin` 与请求 `Origin`；全部响应带 `Cache-Control: no-store`、`Referrer-Policy: no-referrer`、`X-Content-Type-Options: nosniff`、`Content-Security-Policy: default-src 'none'; frame-ancestors 'none'`。
- **接口集合**（同时支持未绑定 `State` 与已绑定 `Managed` 站点，写操作经既有原子 CAS 提交并写入 `actor = "tester-api"` 审计回执）：
  - `GET /accounts/tester/accounts`：列出目录账号的非秘密元数据、有效授权与 `policy_generation`（列表接口不回显原始凭据）。
  - `GET /accounts/tester/accounts/:account_ref/credential`：按 `account_ref` 返回完整凭据（对 `SealedVault` 用 `ACCOUNT_SERVICE_CREDENTIAL_KEK` + AAD 解封，或读取非生产 `WorkerSecret`），供可信测试者直接登录预览世界（Viewer / CLI）跑完整玩法闭环。
  - `POST /accounts/tester/accounts`（登记账号并加密落库）、`POST /accounts/tester/accounts/:account_ref/alias`（改别名）、`POST /accounts/tester/accounts/:account_ref/credential`（轮换凭据）、`POST /accounts/tester/accounts/:account_ref/status`（启停账号）、`POST /accounts/tester/grants`（新增/缩短授权）、`POST /accounts/tester/grants/:grant_ref/revoke`（永久撤销授权）、`GET /accounts/tester/receipts/:operation_id`（查审计回执）。

本定位拆分不削弱本节 `dev-test-accounts-v1` 既有的秘密隔离、不可变会话与累计账本合同；自测编排侧的配套执行分工见[自主试玩系统设计 §4.1](../../testing/governance/agent-runtime-self-playtest.design.md#selftest-account-positioning)与[自测手册](../../testing/manual/agent-runtime-self-playtest.manual.md#dev-test-accounts-validation)。

<a id="dev-test-accounts-boundaries"></a>
### 12.1 职责、信任与部署

Trace refs: O7-REQ-56c3a553-8216-4e44-86dc-bd368f3b53cb；承接 [REQ-DEV-TEST-ACCOUNTS-001](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-001)。

| 层 | 拥有的内容 | 下游与边界 |
| --- | --- | --- |
| 账号工具 | 非秘密账号目录、测试授权、会话绑定、准入／用量、操作引用、停用和诊断 | 只接受登记账号与固定工具，调用既有客户端；不复制世界权限与业务状态机 |
| 可信凭据保管 | 测试账号私钥、原生登录材料、解锁材料与受限签名调用 | 复用现有加密存储和角色用途；模型无秘密读取、raw sign、任意路径或 URL 入口 |
| Game Client | 登录、Owner／Executor 类型、canonical 编码、签名、发送和原结果查询 | 继续消费现有身份／世界 authority；合并部署不合并协议角色或共用不同用途的 key |
| 身份／世界服务 | 当前主体、授权、资源预算与业务结果 | 工具的目录、会话或 accepted 不能替代权威校验及真实结果 |
| 测试编排与 Runtime | setup、测试选择和效果核对由编排承担；Runtime 使用获准工具 | 世界 Stop／Revoke／清理仍调用既有 Owner 能力，工具服务不自动获得这些权限 |

一个可信服务包含账号、凭据和调用模块。服务运营者和可部署该服务的主体属于可信边界；此方案不抵御该主体控制全部测试凭据的风险。模型与服务采用不同受限安全主体或独立远程服务，不能以同 UID 的文件权限声称密钥不可读取。首版本工具的管理入口为可信运营者本地 CLI，以操作系统安全主体及私有管理目录所有权和访问权限认证、授权：目录由运营者拥有且仅该主体可访问，模型采用不同 UID，不能进入该目录或执行管理入口。该 CLI 可登记账号、修改测试授权；不建设远程管理 API，模型工具鉴权不能进入管理面。原生 `/session` 只核对登记账号当前身份，不授予工具管理员权限。

Rust 优先复用 `oasis7_client_storage`、`oasis7_game_client` 及既有协议类型。本地／普通服务进程可复用 native broker；其 Unix socket、文件与子进程不能直接搬入 Worker。若使用 Cloudflare，仅复用可在该平台运行的 custody DTO、密码与持久适配，不把整个 native 客户端链接进 Wasm。实施时选择一条可实际运行的部署路径即可，平台迁移不成为首版前置。

<a id="dev-test-accounts-workers"></a>
#### Workers 部署适配

在 `dev-test-accounts-v1` 内增加 Workers 适配时，九方法 DTO、不可变会话、原件 Scope、累计用量及拒绝/恢复语义沿用本节，不恢复退役的四角色发布或 TestSession 建设。共享纯合同由 `oasis7_custody_core::dev_test` 声明，native 与 Worker 消费同一类型及状态转换；协议签名、canonical 编码、完整 task fence 和世界回执继续复用 `oasis7_client_api`。纯合同不包含当前身份认证、可信时钟或持久化成功证明，反序列化历史记录不产生新权限。

| 适配职责 | Native | Workers |
| --- | --- | --- |
| 可信准入、扣额与原件关联 | 文件锁内原子持久化 | 同一 SQLite Durable Object 事务内持久化；按同一 grant/caller 汇总 A/B，不按连接或 session 清零 |
| SDK 原件与私密材料 | 原加密 vault/state 及受限 UID | 可信 Worker 的私有配置、加密存储及平台适配；模型不获得 Cookie、密钥、KEK、配置路径或任意签名接口 |
| 当前身份、权限与世界结果 | 正式 native 客户端 | 固定 HTTPS authority 的 fetch/crypto/store 适配，逐次核对身份及完整 fence；不得把本地代理响应冒充 Worker 执行 |
| 会话与重启 | 启动 epoch 使旧 session 无效，账本保留 | 平台休眠／同授权的实例替换从 SQLite 读取尚未关闭的不可变会话，每次按当前身份、授权版本、完整绑定与期限重验；服务授权轮换或关闭不能复活旧 session、权限或额度 |
| 恢复 | 旧授权退休，历史 query-only，新明确有限授权 | 相同合同；平台回滚与 DO 历史恢复不能恢复写权、旧余额或自动重发未知原件 |

Worker 本身不承载世界共识；Native 身份和世界 authority 的固定 HTTPS 地址、world/genesis/service key 以及合法测试身份是部署输入。Worker 业务执行链必须覆盖 Context 准备、签名原件先持久化、唯一首发与原件查询，不允许将模型 DTO 转换成任意 URL 或 raw sign。凭据、原件和预算必须在网络发送前满足持久化合同，跨异步等待后重验当前期限与授权；未知保持未知，不重签或更换原 ID。

部署采用独立 staging 应用并固定 Free 套餐的真实包大小、CPU、存储与调用限制，不以账户请求额度替代运行时可行性验证。管理与模型工具分离，Secrets 及部署权限仅由可信运营者持有；是否采用多个 Worker/DO 由状态原子性及安全边界决定，不能为复用旧配置增加本工具无关义务。生产/云端状态只在实际构建、部署、身份与 A/B 业务及恢复验收后声明。实现与剩余义务由 #5775、#5776、#5777 承接，本段不代表平台适配或云端部署已完成。

Cloudflare 的[单变量上限为 5KB，Free 的变量总数为 64](https://developers.cloudflare.com/workers/platform/limits/#environment-variables)，不能把合法的多账号配置假定为一个可部署 Secret。配置保留单片 `DEV_TEST_POLICY` 兼容入口；较大配置由 `DEV_TEST_POLICY_MANIFEST` 指定版本、分片数量和完整文本的 BLAKE3，按序读取 `DEV_TEST_POLICY_PART_01` 至 `_16`。每片不超过 4096 UTF-8 字节，总文本仍不超过 60KiB；缺片、空片、超限、摘要不符、未知 manifest 字段或同时配置单片与 manifest 均在鉴权、扣额及网络调用前拒绝，不降级回旧配置。未被 manifest 引用的旧片不参与配置。可信离线工具生成可供一次 bulk 更新的绑定映射，显式清除另一表示及多余旧片；与材料、凭据和其他绑定合计仍须满足平台变量数量上限。分片只改变部署表示，拼接后的完整策略文本及其摘要仍是原有 generation、会话与累计账本的依据，不产生新授权或重置用量。

##### 通用账号服务独立入口

Trace refs: O7-REQ-56c3a553-8216-4e44-86dc-bd368f3b53cb、O7-REQ-8b95aab7-037d-45cc-8d02-e320d1ea4570、O7-REQ-9dfc3e3f-250d-4e90-a246-42a7fcdc2ef5；适用 [PRD §6.3](hosted-public-join-managed-identity-custody.prd.md#63-通用账号服务的独立交付边界)。

`account-service-v1` 通过固定 `/accounts/mcp` 和 `account_service_call` 提供 accounts/open/describe/close，路由至与旧游戏 actor 不同名称的 SQLite DO。只读取 `ACCOUNT_SERVICE_POLICY` 及其引用的 Secrets，配置上限 5120 UTF-8 字节；不读取旧游戏 policy、Cookie、world/fence 或本机文件，不做外部 fetch。旧 `/mcp` 和 dev-test 原件不迁移、不重置。

策略包含单调 generation、有期限的 service_id、同一 service/caller 的有限额度、调用者 token Secret 引用、账号公开元数据与 credential Secret 引用、按 caller/account 的 grant 及单调授权版本。凭据由平台 Secret 保管，输出只包含账号公开元数据和 credential_version，不输出 Secret 名称或值。可信管理员在轮换凭据引用、停用、改变 provider/environment 或调用者凭据时提高相关 grant 的授权版本；别名变化和新增其他账号不改变已有会话的主体。没有凭据 Secret 的账号不能打开新会话。

一个 DO 事务原子保存策略版本、每 grant 的授权高水位、service/caller 的累计用量及全部不可变会话。相同授权版本的安全合同不能改变；移除后不能以旧版本重加。新授权版本使旧会话拒绝，但同一 service_id 的额度和截止时间不能扩张或清零。新 service_id 显式退休旧授权并使用新有限预算，退休 ID 不能恢复。普通实例替换保留原会话和期限；缺失初始化记录、损坏记录、配置 generation 回退、未知 schema 或容量不足均拒绝，不降级空状态。关闭不消耗调用额度，在额度耗尽后仍可执行；拒绝请求不扣额，accounts/open/describe 每次成功调用扣一次。

Cloudflare 默认允许活跃 DO 延迟采用新版本最多300秒，旧实例期间仍可能读取旧的 Secrets，不能把 Secrets API 成功当作授权已生效。账号策略发布采用 `wrangler versions secret bulk` 创建固定版本，再以 `wrangler versions deploy VERSION@100% --yes --durable-objects-code-update-mode immediate` 发布；普通代码部署同样设置 immediate。Wrangler 的普通 secret bulk API 不携带 DO 更新策略，不能用它代替上述受控发布。有效业务响应提供公开 policy_generation 供部署回读；未确认新策略时不声明停用/轮换生效。立即更新可能中断在途请求，持久化状态和原件保留，调用方按现有未知/恢复合同处理；不自动重发。依据：[Cloudflare DO更新策略](https://developers.cloudflare.com/durable-objects/deployments/durable-objects-code-updates/)。

管理仍采用可信部署配置发布，不把模型 token 变成管理员凭据。初版会话及授权高水位有明确容量上限，满额拒绝而不默默淘汰可复活的历史引用。恢复备份属于可信运维操作：恢复后先显式更换 service_id、退休旧授权并授予新有限预算，再允许消费者访问；不把备份中的余额证明为当前余额。本轮验证普通持久化和实例替换，不以该证据代签平台备份回滚演练。


<a id="account-service-online-management-design"></a>

##### 在线账号管理与正式身份适配（代码已合入，待获准环境部署验收）

Trace refs: O7-REQ-56c3a553-8216-4e44-86dc-bd368f3b53cb、O7-REQ-8b95aab7-037d-45cc-8d02-e320d1ea4570、O7-REQ-9dfc3e3f-250d-4e90-a246-42a7fcdc2ef5；承接 [在线管理与正式身份接入](hosted-public-join-managed-identity-custody.prd.md#account-service-online-management)。

在不改变独立账号服务与历史游戏 actor 的边界下，选择现有 Worker + SQLite DO，不新建数据库、不引入新的通用身份系统。相比扩大部署 Secret 或增加多份配置，动态目录把日常数据和部署信任分离；相比另建账号数据库，复用现有持久化权威避免授权及累计用量双写。

| 职责 | 目标与约束 |
| --- | --- |
| 部署信任 | 服务身份、环境、固定管理信任及必要 Secret 引用由可信平台配置提供；不是可由消费者修改的账号字段 |
| 管理面 | 独立受信管理员身份，优先采用已部署并核验的 Cloudflare Access；管理认证与角色显式验证，浏览器状态变更遵守来源和防跨站请求规则；未配置拒绝，禁止依赖未经验证的身份头或消费者 token |
| 目录与授权 | 现有 SQLite DO 持久化账号公开元数据、独立内部凭据引用、当前授权、版本及安全历史；管理变更与消费者授权检查、扣额和会话签发必须在同一 DO 权威提交边界内有明确顺序；维护操作按受影响对象及当前版本执行，成功必须有持久回执。同 service_id 不得提高 max_calls 或延长期限；安全合同变化按现行规则提高受影响 grant 的 authorization_version，旧 grant/service 高水位及退休记录不可删除、容量满拒绝。日常管理员不得扩大部署信任、复活失效授权或通过新服务 ID 放大预算；新的服务授权或故障恢复仍由可信运营者显式限定 |
| 凭据 | 仅由受信托管边界管理，先复用并验证既有安全存储能力；不把 secret 名称、值或可使用的会话材料放入列表、导出、审计和模型工具。新存储机制需独立评审，不自行设计密码算法 |
| 消费者 | 保持现有 accounts/open/describe/close 与不可变主体、有限期限、累计额度、拒绝/关闭语义；管理操作不进入普通 MCP 工具，不由模型任意指定第三方目的地 |
| 恢复与审计 | 记录授权来源、目标、非秘密变更结果与版本；冲突、未决操作与已提交分开；缺失/损坏记录、历史版本回退和无法确认权限时拒绝，而非重建空目录或重新发权 |

迁移先以隔离合成数据验证，保留相同 service_id、当前授权高水位、已消费额度、会话和关闭墓碑。已有静态凭据引用按原可信配置继续使用，不导出 Secret 明文。完整旧状态经可信运营者核对后才能切换目录事实源；缺失状态或版本冲突时停止，不覆盖旧配置，不把初始化当恢复。切换前旧入口仍有效，切换完成后以持久生效标记确认新目录为唯一事实源，核验旧管理写路径及仍活动旧版本已停止服务旧授权，不能以发布配置成功代替生效；未知结果先核对原持久回执，不重做迁移。禁止从旧部署重放失效授权；恢复遵守现有旧授权退休和显式有限授权合同。不自动操作线上数据。安全变更需要经独立评审的故障、并发及恢复测试，包含新旧路由拒绝、普通消费者与管理员隔离、跨环境拒绝、停用/轮换、过期和重新部署后的累计额度连续性。非秘密清单只用于管理与对账，不承诺凭据找回。

可选 OASIS7 正式身份接入复用 [原生身份与部署安全合同](hosted-public-join-key-based-onboarding-ops-and-native.md)；保留官方客户端和身份 authority 各自的权限，禁止构建通用登录代理或导出长期凭据。合法的独立测试身份、短期会话和真实登录由原有受支持入口及权威结果证明，不等同目录存在或世界准入。接入仅在动态目录完成且独立验证后进行；适配不可用时通用账号服务继续独立，身份及世界请求均不自动 fallback 或扩大授权。

实现先完成规范、独立架构评审和隔离测试计划，再按实际 crate/架构环进行边界锁定；只把已经完整验证的切片接入正式路径。无线上部署授权时测试只用合成身份及批准的非生产环境。管理 UI 需真实截图，真实部署与正式客户端验收另记录精确版本及结果。


Workers 的平台实例可能在请求间被替换，不能把易失内存当作会话存储。SQLite 保存无凭据的会话引用、不可变 grant/caller/绑定／动作范围、签发与到期时间及关闭墓碑；返回引用前必须提交成功。每次调用复用共享会话合同核对当前授权，session_ref 不提供认证。记录缺失、损坏或已关闭时拒绝，不补建；不从原操作推导新会话。逻辑服务重启／备份恢复须轮换 service_grant_id，旧会话因此失效；普通平台休眠不轮换授权、不延长期限或清零额度。Native 的启动 epoch 合同保持。

<a id="account-service-multi-environment"></a>
#### 统一入口与隔离环境（#11149，部分实现）

Trace refs: O7-REQ-eceb5bd0-3ef8-4fee-b21d-1e191fc5ae8b。承接[多环境管理要求](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-005)，沿用[单环境动态目录](#account-service-online-management-design)的历史、额度和凭据约束。

**现状与取舍。** 在 `39b2b14551`，`crates/oasis7_dev_test_worker/src/platform.rs` 将管理和 MCP 请求交给同一命名空间内的 `account-service-v1`。各站点的 `account_service/admin_http.rs` 分别校验 Access 受众、来源和 CSRF。`state/admin_authority.rs` 拒绝配置与真实身份环境不一致的登记。只拼接站点链接不能解决逐站认证和停用直连，合库则必须搬迁密封材料、计数和回执，增加串写风险。

选用一个管理 Worker、一个持久的环境登记表及各环境独有的 Worker 和 SQLite DO。统一入口通过平台预绑定的私有服务接口访问环境。管理 Worker 不持有环境解密密钥、消费者令牌或 Cloudflare 账号管理权限。每次操作只请求选中的环境。普通账号变更仍只维护一套目录命令。新增身份来源或扩容由运营者批量准备，日常新增环境只消费现有容量。首版不支持硬删除、跨环境复制凭据或合并导出。

##### 身份、权限与路由

| 主体 | 可执行动作 | 服务端约束 |
|---|---|---|
| 平台环境管理员 | 在批准范围内申请、查进度、停用、恢复和查环境审计 | 不自动授予账号内容访问权，也不能修改自身角色、信任来源和预算上限 |
| 环境只读管理员 | 查看授权环境目录和非秘密操作回执 | 导出须单独授权，不能登记、轮换或发权 |
| 环境维护管理员 | 在指定环境执行账号与授权命令和查询 | 不能增停环境或配置消费者身份，导出仍须单独授权 |
| 消费者 | 在当前获准站点调用已授权的 MCP 方法 | 不能通过 Bearer 或会话引用进入管理接口 |

- 管理入口 `/accounts/admin` 使用独立的 Access 应用。复用 JWS 验证，固定发行方、受众、有效期、可信公钥及主体映射，不信任邮箱头。使用已验签的发行方与稳定主体 ID（`iss`、`sub`）共同标识管理员，绑定权限、表单和回执。邮箱仅作附加限制，缺少主体、匹配歧义或仅邮箱相同均拒绝。当前权限来自受控、单调版本化的主体与范围配置。列表、详情、导出、回执和每次变更均重验，缺失、撤权、过期、版本落后或未知结果一律拒绝。按授权过滤后才返回列表或计数。不存在与无权目标对外同形。
- 详情使用 `/accounts/admin/environments/{id}`，目录操作 POST 到该环境，导出与回执使用其下的 `export` 和 `receipts/{operation_id}`。平台新增 POST 到环境集合，停用与恢复使用环境下独立动作。只接收规范化的单段 ID，拒绝重复选择器、路径别名和正文冲突。来源只取受信配置。禁止提交 URL、绑定名、任意请求头或代理目标。
- 每个页面独立保存选择。切换立即清空凭据、表单、回执和旧视图，撤销未发请求并丢弃迟到响应。禁用管理数据缓存，浏览器历史恢复时重验。写入要求严格同源、Fetch Metadata 和 CSRF，表单绑定主体、环境、动作、权限版本、生命周期版本及目录预期版本。旧表单只能在原目标且所有前置仍成立时提交。修改目标必须重新取表单。正式环境变更须显式确认目标 ID。
- 管理 Worker 只通过静态 Service Binding 的专用内部入口传递类型化命令。公共 fetch 不暴露该入口，也不把浏览器 JWT、Cookie 或消费令牌透传过去。目标仅接受受控管理服务，按独立的每环境服务身份验证短期请求，绑定签发方、接收方、原管理员、权限范围、动作、正文摘要、操作号、到期时间及版本，拒绝错投和重放。使用平台已有受支持的签名与验证组件。目标自己核对本地授权上限、实际环境和版本，不能仅凭网关传来的角色字符串写入。跨服务不记录原始材料、断言或私密请求体。

##### 谁保存什么，谁决定结果

| 位置 | 唯一负责的数据和判断 |
|---|---|
| 可信部署配置 | 可用的私有绑定、各自的服务身份和独立存储、身份来源白名单、主体权限、最大预算与期限。独立配置版本不得回退 |
| 管理端登记表 DO | 持久保留环境 ID 和规范名称的唯一占用、资源绑定、预期身份来源、生命周期意图、版本与原操作进度。按主体筛选路由。列表中的状态是目标确认后的投影 |
| 每环境独立 DO | 权威的启停状态与版本、不可变环境绑定、消费资格、目录及其版本、密封凭据引用、历史计数、会话、撤权记录和实际操作回执。所有管理及 MCP 入口共享同一提交检查 |

环境 ID 使用稳定小写 ASCII 标识，长度 1–64，仅允许字母、数字和内嵌短横线。保留 `production`、`test`、`technical-preview-b1` 给对应的真实身份环境。仅指定运营者可在旧站退役后为这三个 ID 一次性初始化新站。短名 B1 只作显示。新名称去除首尾空白并按统一规范比较，日常新增遇到重名、保留 ID 或同一资源重复绑定均拒绝。使用获准来源的真实环境 ID，来源配置固定服务身份及允许的环境范围。新环境从空闲资源取得独立的 Worker、命名空间、密钥和固定 HTTPS Origin。空闲资源默认拒绝一切业务，首次绑定在本地持久化后不可改绑。新资源以绑定记录作为实际环境来源，已分配资源核对既有绑定和策略，不以浏览器输入覆盖运行时配置。公开页只输出已校验并按上下文转义的环境名。

**提交与恢复。** 登记表在一个事务内按环境 ID、资源和操作号占位。环境命令按环境、主体、操作号和不可变请求内容核对。相同请求返回原回执，异内容冲突。只保留必要的非秘密结果，凭据操作复用现有受保护的内容比对，不在登记表保存凭据摘要。目标在同一事务校验预期版本、授权、期限和启停状态，再变更并保存回执。异步密封或网络等待后必须重新核对。跨 DO 无联合事务。管理端无法确认时显示“结果待核对”，仅查询原操作，不新分配或改投。中断恢复先对账目标回执，再推进登记表。失去历史、发现版本回退或存储损坏时隔离目标，禁止自动初始化替代。

| 操作 | 提交顺序和可观察结果 |
|---|---|
| 在线新增 | 检查权利、来源和剩余容量，预留空闲绑定并显示准备中。目标核对空白证明、唯一绑定、密钥可用性与有限策略，创建空动态目录和初始回执。确认前不签发消费者权限。登记表读到一致回执才显示可用 |
| 失败与重试 | 明确未占用时可修正后重新申请。已占用则保留原资源和操作号，失败原因可查。结果未知不释放资源，按原意图恢复。耗尽时不申请付费资源。重新核对时也要验证当前权限 |
| 停用 | 登记表先阻止新的管理写入并显示停用中。目标原子递增生命周期版本、记录停用、退休原消费授权和凭据版本并使旧会话失效，保留用量和历史。以目标提交为界，在途命令要么先提交可查，要么拒绝。未确认前明确提示直连消费可能仍可用，不宣称停用成功 |
| 恢复 | 重新核验平台权限、目标身份、历史、预算与期限，在原绑定上按预期版本提交并递增版本。过期策略须另获运营者批准。只恢复管理能力，消费需要新凭据和新授权。停用期间仅保留授权范围内的平台控制与审计，不允许目录写入、导出或 MCP 使用 |

**初始化与升级。** 同一单站内从静态目录升级仍保留迁移首回执及历史。统一后台的一次性切换放弃跨站复制或复用旧库，避免沿用旧权限，也明确中断原有会话。仅当运营者证明资源从未分配、登记表仍持有相同预约且目标校验全新存储时，首次绑定事务才同时写入不可变绑定、空目录、版本和序号 1 的初始化回执。重试读原结果。退役资源永久排除在资源池外，不能用空站流程处理丢失历史的服务。

**保留 ID 的初始化。** 网关和目标预置相同的专用来源和退役资源信息。每站独占一个新服务和一个空闲目标，旧资源不得进入清单。独立短期批准须在旧站退出后签发，不改变全局权限版本。只有指定 Access 主体可以确认专用表单。名称、期限、操作号和预算由服务端确定。操作号绑定退役证据、双方计划、主体和本次批准。网关在占位前核验目标签名预检，目标提交时再核实空白状态和全部期限。登记表和目标保留退役资源摘要，升级配置不得改写原身份。撤回批准不影响历史核对和启停。详见[操作说明](../../../crates/oasis7_dev_test_worker/README.md#用保留-id-初始化空站)。

**恢复与计费。** 停用事务封存每个消费者 Bearer 的独立版本下界，与账号 `credential_version` 分离。恢复消费前运营者须为原调用者换发独立新值和更高版本，目标校验未复用已退休材料且原授权已退休。鉴权时先核对令牌及版本，再执行包括 `accounts` 在内的任何方法。即使同一调用者已有新授权，旧令牌仍拒绝且不扣额。保留原 `service_id + caller_id` 计费键、累计值和上限，不以改 ID 或换密钥刷新额度。同服务不得延期。已过期只能另行批准独立的新服务预算，历史计数永久保留，不自动转换。无法证明连续性则不恢复消费。

**故障恢复。** 同一持久库的普通换实例不触发重置。快照恢复、状态丢失或跨库迁移前，运营者须先在恢复范围之外封锁全部入口，包括旧域名、服务绑定与直连 MCP，确认在途请求收敛、旧实例退出。独立于待恢复库保存不可回退的停用记录及版本下界。用独立的可信提交记录逐项核对最后的用量、授权退休、回执、环境和令牌版本。仅有格式正确的旧快照、登记表投影或非秘密导出不足以恢复。缺少证明、版本倒退或无法先行隔离时禁止执行恢复或重新开放。登记表和目标不得通过联动回滚消除隔离。

目标的生命周期检查覆盖旧直连、统一管理、消费及实例重建。环境操作回执保留操作者、环境、前后版本、动作、结果和操作号。任何旧配置、旧实例或恢复快照不能绕过停用。控制接口使用独立平台信任，不能因消费者服务到期而失去停用和核对能力。失联时禁止把缓存的状态当作新成功证明。

##### 接入顺序、验证与退出

1. 先用一份获准的隔离资源跑通登录、私有绑定、读取、写入、停用后直连拒绝、回执丢失后的原操作恢复。证明内部调用不可从公网触达、身份判定不能伪造、过期请求被拒绝，记录请求次数、延迟、容量与旧实例退出证据。未证明前不批量接入。
2. 按测试、B1、正式逐站批准。确认整站只承载待退役的账号业务，核对所有入口和依赖。先从外部冻结公网及私有流量，等待在途请求收敛。撤下旧绑定、凭据和信任，阻断预览地址、旧版本、备份和自动发布回切。按[退役步骤](../../../crates/oasis7_dev_test_worker/README.md#一次性退役旧账号站点)选用独立拒绝入口。保持原 DO 类和命名空间，仅封存数据，入口不读写存储。确认旧实例退出和全部入口关闭，在恢复范围外永久记录退役的资源和服务 ID。任一证据缺失都不能开放新站。
3. 新站使用独立 Worker、命名空间、地址、服务 ID、密钥和另批的预算与期限。新管理入口重新校验独立 Access 受众和主体授权。旧目录、回执、计数和撤权历史留在旧库，不迁移、不折抵新服务用量。旧表单、凭据、未决操作和会话不得转投同 ID 新站。重建授权后客户端显式配置新地址和新凭据，保留 `/accounts/mcp` 路径。游戏身份本身不受影响。
4. 失败时保持隔离，保留审计并前向修复。禁止恢复旧服务、重用旧资源或切换到其他站点。新站日常停用、换发和故障恢复仍遵守上述历史与计费约束。

验收见[统一后台测试矩阵](../../testing/manual/agent-runtime-self-playtest.manual.md#account-service-multi-environment-validation)。统一路由和资源分配已有隔离验证，三站切换仍待验收。[#10857](https://github.com/nil-studio/oasis7/issues/10857) 的独立站点结果不能代替本节验收。

<a id="dev-test-accounts-sessions"></a>
### 12.2 账号目录、测试授权与会话

Trace refs: O7-REQ-8b95aab7-037d-45cc-8d02-e320d1ea4570；承接 [REQ-DEV-TEST-ACCOUNTS-002](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-002)。

| 对象 | 必需内容与稳定关系 |
| --- | --- |
| 测试账号 | 稳定 account_ref、真实 account_id／公开身份、environment、别名、状态、可信内部 credential_ref；列表只返回获准非秘密字段 |
| 测试授权 | 当前调用主体、允许账号／世界与资源集合、动作范围、绝对到期、累计调用上限和并发限制；默认无权限，无无限额度 |
| 工具会话 | 不可变真实账号、environment／world、resource、授权版本、动作范围和不越父授权的期限；session_ref 只作引用，不能单独作为认证 |
| 操作关联 | 账号／资源作用域、稳定工具 request ID、正文摘要、既有客户端原 operation 引用和最后已核实状态；不随会话或服务重启更换操作身份 |

管理员通过原生合法开户／登录准备测试账号，然后登记可信凭据引用。首版支持已准备账号和世界，凭据引用由管理员配置；工具调用不能改变注册权限或自动导入其他用途的凭据。重复登记以真实账号和环境判断，别名不作为权限主体。

模型入口的最小合同为账号列表、打开指定账号会话、调用固定工具、查询原操作、关闭自身会话。CLI 与远程适配消费同一合同，名称与 DTO 在实现时统一导出；这些是待实现接口，不是现有命令。调用必须经过当前认证、会话绑定与账号状态校验；请求携带另一个账号、环境或资源时拒绝，不能用列表展示值覆盖服务记录。

每个会话固定目标。需要切换时打开另一个获准会话，A／B 并行互不改写；普通调用不接受全局 current_account。同一测试授权的累计用量持久保存，打开新会话、别名变更或服务重启均不清零。新增账号不修改既有会话和原操作；权限收缩或账号停用立即影响后续准入，扩大范围须由管理员更新授权并新建会话。每账号的写操作沿用客户端可支持的串行／并发边界，首版可串行写入而支持不同账号并行。

<a id="dev-test-accounts-operations"></a>
### 12.3 调用、停用与恢复

Trace refs: O7-REQ-9dfc3e3f-250d-4e90-a246-42a7fcdc2ef5；承接 [REQ-DEV-TEST-ACCOUNTS-003](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-003)。

工具层只包装既有 Game Client 的类型化操作和白名单参数，不接受模型传入凭据路径、服务 origin、签名原文或任意 shell。授权按实际读取／写入范围判断；游戏协议继续核对原生身份、Owner／Executor、fence 与业务预算。

首次发送前持久保存账号／资源、request ID、正文摘要和原生操作关联；准入与累计工具用量原子登记。同 ID 同正文查回原状态，同 ID 异正文返回冲突。发生超时、断线或重启后，根据已保存的原生 operation 查询；只有原客户端协议明确允许的同原请求恢复才可发送，不生成替代 nonce、任务或写操作。工具额度控制调用总量，内部请求受常规限流与超时控制。

停用账号／授权或关闭会话与后续准入使用同一串行化边界。完成该操作后不再接受新的执行；已经准入并可能发出的操作保留在途或 unknown，不承诺撤回已发生效果。关闭会话可报告已拒绝新调用；只有取得对应世界权威结果才报告 Stop、Revoke 或 Closed。结果查询仍需当前有效读权，关闭或过期本身不创造新的读取授权。

账号、累计用量和原操作持久化；Native 工具会话的活性只属于当前服务启动实例，重启后旧 session_ref 不能继续执行；Workers 平台实例替换按 §12.1 的持久会话边界处理，逻辑服务重启仍轮换授权并使旧引用失效。普通进程重启保留当前持久化授权及累计用量；客户端在该测试授权仍有效时重新认证并建立新会话，查询原账号／资源的旧操作，原操作身份保持不变。备份恢复后，恢复的旧测试授权保持失效且不能重新启用；管理员核对实际账号、权限、已有效果和未决操作后，须明确建立新的测试授权。缺失或无法核实的用量、原操作保留 unknown，不把备份值声明为最新余额，不据此自动重发旧写入，也不能从备份 active 标志恢复写权。此方案信任恢复操作者，不新增对抗恶意部署者的独立恢复 authority。

恢复管理入口须在同一配置控制锁与累计账本锁下生成工具快照，包含目录、授权和原操作关联；不回滚原生世界、身份密钥或SDK当前原件缓存。后者仍作为当前权限和原件证明的外部依赖，缺失时unknown。新私有恢复目标先持久化restore_pending，完成后保留旧grant ID/ref和凭据退休记录；恢复配置明确要求恢复记录，标记缺失不能降级普通启动。旧授权不能经apply/enable复活。可信管理员完成当前身份／权限、已有效果及未决原件核对后，以不同grant/credential明确授予新的有限预算；该新预算不是备份用量的当前余额。历史关联只供当前同scope读权下的Lookup，调用仍扣新授权额度；不能将历史Context导入新写入上下文或重签原nonce。


错误至少区分未认证／无权限、账号或环境不匹配、会话过期／停用、额度不足、原请求冲突、原生身份失效、下游拒绝和结果未知。输出含非秘密账号、session／operation 引用与可执行下一步；日志记录准入、拒绝、调用和恢复，排除密钥、Cookie、token 和完整私有正文。没有原结果或核对权限时保留 unknown／blocked，不把失败转为成功。

<a id="dev-test-accounts-adapters"></a>
### 12.4 外部 Agent 接入

Trace refs: O7-REQ-7405a6cf-1d2a-4518-8521-013b64ae33c7；承接 [REQ-DEV-TEST-ACCOUNTS-004](hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-004)。

先用实际外部 Agent 验证认证与只读工具调用，再固定适配方式。本地入口复用受限 socket／CLI；远程入口采用实际支持的 HTTPS／MCP 认证，凭据由可信连接器或宿主配置保管。若实际 connector 无法保管认证秘密或没有可用工具入口，记录具体缺口，不以添加 Runtime 名称或 curl 可达视为支持。

远程服务固定 HTTPS origin、认证 issuer／audience 或专用服务凭据、调用者与测试授权的映射。未认证请求不能枚举账号；有效认证也不能超出账号、动作和期限。可采用有限 Bearer 认证；泄露的有效 token 在其授权范围内可能被使用，通过短期／有限 scope、撤销、日志脱敏和服务端校验控制影响。

外部 Agent 共享账号与调用合同，传输和可信认证由入口适配；具体客户端名称、版本、认证方式和工具集合写入实际验收记录。本地与远程两类入口各选择一个真实消费者验证，分别记录结果；一条链受阻时其他就绪实现可继续，整体完成仍需两类入口的实际验收。

<a id="dev-test-accounts-reuse"></a>
### 12.5 当前复用依据与缺口

源码核对基线为 `3bd96334c7ce3ad09111ed25d586afd1e20bab64`；下表证明复用位置，不证明新 profile 已运行。

| 位置 | 可复用能力 | 实施需处理的差距 |
| --- | --- | --- |
| `oasis7_client_storage/src/identity_store.rs`；`oasis7_game_client/src/identity_cli.rs` | 加密身份／角色存储、原生创建与登录入口 | 账号台账、一次配置／解锁体验、凭据引用和错误提示 |
| `runtime_broker.rs`；`device_client.rs` | resource 到独立 identity／vault／配置的映射及工具白名单 | 当前仅静态最多 16 项、一个启动 unlock，预算 fingerprint 包含整个配置；增改账号须与旧授权／用量解耦 |
| `executor_gateway.rs`；`identity_client.rs` | 真实账号会话核对、正式 API、类型与原操作恢复 | 新账号会话到既有调用链的实际接线及双账号验证 |
| `custody_tool_host.rs` 与旧 Worker 组件 | 私有交接、固定 HTTPS、加密和 DTO 等已实现部分 | 当前 Host 仅 Control；不得当作业务工具、远程外部 Agent 接入或本工具已完成 |

<a id="dev-test-accounts-compatibility"></a>
### 12.6 现有组件与凭据边界

本工具使用明确的认证 audience／入口版本和独立授权记录，只接受按当前账号工具合同建立的授权；其他用途或版本的凭据、批准和预算不能被转换为新授权。未知版本拒绝，认证失败不回退到较弱入口。账号登记由管理员核对真实身份及当前权限，未决操作始终按原账号与原操作查询。

现有组件的 wire、签名用途、权限校验及真实已发生操作仍由其实际实现解释；文档退役不放宽代码行为，也不产生自动迁移。需要追溯时查阅[旧设计固定版本](https://github.com/nil-studio/oasis7/blob/3bd96334c7ce3ad09111ed25d586afd1e20bab64/doc/p2p/blockchain/hosted-public-join-managed-identity-custody.design.md#cloud-test-custody-design)。其未实现的扩张目标已退出本工具计划，不继续维护为另一套待交付设计。

对应 [PRD 退役记录](hosted-public-join-managed-identity-custody.prd.md#retired-cloud-custody-requirements) 中不可复用的旧 Cloudflare 托管墓碑标识对账（仅锚定已从有效设计移除的历史条款归档关系，不构成现行设计承接或待交付义务）：
Trace refs: O7-REQ-844f4b30-b7d5-4651-941e-17c21f37b4ac, O7-REQ-b799d81b-eafb-44e8-a0df-fda202d5d133, O7-REQ-f837065c-4da5-4e6f-8a53-f4e5900cf26c, O7-REQ-26945890-45d8-4be4-81af-5fe82c85aede, O7-REQ-b67f1215-00f3-4fbd-b8df-1c2ead4b3945, O7-REQ-17af77d2-a02e-41ea-8185-cbc0650e69e3, O7-REQ-f98670c4-c1fd-4610-8884-8eb2cf89c1eb。

<a id="dev-test-accounts-verification"></a>
### 12.7 验证与交付判定

使用[开发测试账号工具验收方法](../../testing/manual/agent-runtime-self-playtest.manual.md#dev-test-accounts-validation)逐项覆盖 AC-DEV-01～06。先验证实际接入和两账号最小读取／写入路径，再覆盖并发隔离、丢响应、重启、停用、错误账号／环境及旧凭据拒绝。普通合同／故障回归与真实 Agent 验收分别记录；不以组件通过、控制请求 accepted 或文档完成代替真实使用结果。

实现提供有限可配置的会话期限、累计调用／并发上限、请求大小和超时，并在所选部署验证拒绝行为及正常测试可完成；不足时由管理员明确建立新的授权配置。优先验证远程外部 Agent 接入、静态 broker 配置解耦和秘密隔离，再扩展工具集合。
