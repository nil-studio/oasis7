# oasis7 免邮箱注册与多凭证账号体系：系统设计
> 配套系统设计 · v1.1 · 2026-10-14 · `implementation candidate`
>
> **目标：用标准公钥认证建立和恢复稳定账号，复用既有玩家与世界接入能力；不把注册便利性变成账号丢失、越权绑定或资产接管。**

| 文档身份 | 内容 |
| --- | --- |
| 配对产品文档 | [《免邮箱注册与多凭证账号体系》v1.0](hosted-public-join-key-based-onboarding.prd.md) |
| 产品输入版本 | 以同一 Git / PR 版本的配对 PRD 为准；不把旧附件摘要当作后续变更的放行凭据 |
| 系统设计路径 | `doc/p2p/blockchain/hosted-public-join-key-based-onboarding.design.md` |
| 产品归属 | 玩家接入与发行；系统合同归属 hosted identity / player-session 专业域 |
| 历史代码核对基线 | `nil-studio/oasis7`，`main` 提交 `f69c8a666024fa564e52314965025b019fa42d4c`，2026-10-13 读取；同 PR 实现候选的实际路由见 §11.2 |
| 承接需求 | `PRD-KEYAUTH-001`～`012`、`AC-01`～`16`、`NFR-01`～`12` |
| 设计主责角色 | `producer_system_designer`；实现由 identity / runtime / viewer 工程职责共同承接，未虚构人员分派 |
| 适用阶段 | P0：受控 hosted Web 邀请测试闭环；P1：受保护原生客户端登录密钥 |
| 状态边界 | 本文约束同 PR 的 P0 实现候选；真实云事务、真实设备矩阵、性能与邀请资格尚未验收，不是公开放量凭据；交付事实以 Git、PR、CI 与评审记录为准 |
本文以[配对 PRD](hosted-public-join-key-based-onboarding.prd.md)为唯一产品输入，不维护第二套账号需求。产品文档后续按仓库产品分类规范归入“玩家接入与发行”时，本系统设计仍留在专业域，通过更新配对链接承接，避免复制两份长期权威。
## 0. 设计摘要与阅读入口
采用**模块化单体 + 标准 WebAuthn 验证 + 持久事务存储 + 独立账号会话 + 既有世界会话适配**。P0 不新建身份微服务集群，不引入通用 IAM 平台，不要求 Redis、外部钱包、托管资产服务或链上交易成为注册前置。
| 决策 | 本设计采用的方案 | 主要收益 / 代价 |
| --- | --- | --- |
| 网页公钥认证 | 本地身份用于首次游戏与同浏览器续玩，通行密钥用于保护账号和跨设备登录 | 首次操作无需系统验证弹窗，未保护前丢失浏览器数据可能失去访问能力 |
| 账号标识 | 保留 `hosted_account_id`、既有 `player_id`；公钥只是凭证 | 换凭证不换号；需要独立凭证和索引记录 |
| 本地持久化 | `file` 配置语义保留，v2 实现改为本地 SQLite；v2 启动拒绝旧 JSON，保留原文件 | 避免自研多文件事务；增加一个嵌入式数据库依赖，不增加服务 |
| 云端持久化 | Tablestore 新 v2 表，P0 同一身份命名空间置于同一分区键，使用本地事务 | 使唯一性、挑战消费和恢复替换可原子提交；不能宣称无限横向扩展 |
| 多设备 | 多个账号登录会话；同一玩家在同一世界保留一个控制会话，切换须明确确认 | 不让第二台设备仅登录就踢掉第一台；不扩展多端同时控制玩法 |
| 撤销 | 持久状态和版本为准；推送加速，30 秒授权新鲜度上限兜底 | 在网络分区中也不无限放行旧凭证；身份服务故障会阻断后续玩家新动作 |
| 邮箱恢复 | 预登记新凭证、固定恢复目标、等待/审批、再次邮箱验证、新凭证持有证明、原子替换 | 防止审批后偷换新密钥；比普通登录多必要步骤 |
| 发布兼容 | 先验证 v2 读写和旧存储拒绝边界，再开放新注册；关闭注册不关闭登录 | 新账号一旦产生，邮箱唯一旧版本不再是无损回退目标 |
核心机制见 [存储与事务](#storage)、[认证协议](#webauthn)、[恢复](#recovery)、[世界接入与撤销](#world-sessions)；实施定位见 [代码改动与交付](#delivery)，验收见 [测试矩阵](hosted-public-join-key-based-onboarding-ops-and-native.md#validation)。

<a id="scope"></a>
## 1. 目标、边界与不可破坏的不变量
### 1.1 P0 必须完成
无 SMTP 的免邮箱注册和登录、旧邮箱账号保留、多凭证管理、账号会话退出、可选邮箱恢复、注册与世界准入分离、端到端撤销、两种存储后端的一致性、灰度和可访问性保护，构成一个完整交付面。不能仅提交 Passkey 按钮和 happy path 后就开放真实用户。

P1 增加原生 Ed25519 **登录**密钥及项目定义的加密备份格式；不要求 runtime 改成使用 Passkey 算法。钱包连接、资产自托管、节点密钥管理、跨任意网站 SSO、自动账号合并和人工弱证明接管不在范围。
### 1.2 不变量
| ID | 必须始终成立 |
| --- | --- |
| INV-01 | 账号 ID 不等于邮箱、公钥、凭证 ID、昵称或浏览器生成的玩家 ID；替换凭证不改变原玩家映射。 |
| INV-02 | 一个身份域内的一个公钥凭证只能属于一个账号；已撤销公钥凭证不能经注册接口重新激活。 |
| INV-03 | 挑战的用途、身份域、账号、发起上下文与操作目标由服务端绑定；成功只能产生一次授权效果。 |
| INV-04 | 账号已创建、账号已登录、世界准入通过、控制会话生效是不同事实；不能相互代签。 |
| INV-05 | 只凭公钥字符串、旧会话或任意邮箱验证码不能为已有公钥账号追加或替换凭证。 |
| INV-06 | 账号冻结是独立状态；认证成功不得写 `status=active` 自动解冻。 |
| INV-07 | 凭证撤销影响该凭证派生的登录会话及其世界能力；退出单个登录会话不删除共享凭证。 |
| INV-08 | 恢复的新凭证激活、旧公钥失效、安全版本更新和恢复结果落档在一个身份事务内完成。 |
| INV-09 | 登录、恢复、增加凭证不改写 `signer_ref`，不签发资产或 operator/governance 权限。 |
| INV-10 | 网络不确定性不能变成第二次开户、重复消耗邀请、重复占 slot 或重放世界 intent。 |
| INV-11 | 限流、挑战消费、唯一绑定不能靠进程内锁或负载均衡粘性会话在多实例下“近似成立”。 |
| INV-12 | 注册开关、邮箱可用性和世界健康分别治理；停止新注册不得遗弃既有纯公钥账号。 |
<a id="baseline"></a>
## 2. 当前代码核对与必要改造
下表保留变更前固定提交的改造基线；不能把它当作同 PR 实现候选仍然只有邮箱登录的现状。候选实现位于 `hosted_identity/{service,credentials,email,recovery,world}.rs`，实际接口和未完成验收见 §11.2、§18.4；这些核对不代表完成全仓安全审计。生产 custody 目标仍不能视为实现事实。[R7](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/doc/p2p/blockchain/hosted-public-join-managed-identity-custody.design.md)
| 已核对代码 | 当前行为 | 本次必须处理的衔接 |
| --- | --- | --- |
| `hosted_account_identity.rs` | 初始化依赖 SMTP；只支持 email；`complete_login_with_key` 同时完成账户写入与玩家 session 签发，issue 失败会把 OTP challenge 放回待处理集合 [R1](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_identity.rs) | 邮件成为可选 adapter；身份认证提交与世界接入分开；已消费认证证明不得因满员重新变成可用。 |
| `hosted_account_store_backend.rs` | 账户带单个 `login_channel`；file 有 `accounts_by_id` / `account_id_by_factor`，Tablestore 以 factor 行保存账户 [R2](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_store_backend.rs) | v2 使用独立账号、凭证、索引和会话记录。已经存在于 v2 的账号和关联 ID 保持不变。 |
| 同一 store 文件 | file 登录会先改内存再保存；已有账号 touch 会写 `status=active`，Tablestore touch 也会更新状态 [R2](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_store_backend.rs) | 提交成功前不发布内存新状态；冻结判断和最后验证时间更新分离。这里是新增冻结能力必须修正的路径，不推断现有线上已有冻结事故。 |
| `hosted_player_session.rs` | 一个 player 映射一个 active release token；issue 时先 release 旧 slot；有 30 秒 pending-registration、120 秒 slot lease [R3](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_player_session.rs) | 将账号登录会话与 world control lease 分开；普通登录不调用重发；切换先验证、后原子生效，不能提前释放旧有效会话。 |
| `runtime_live/session_policy.rs` | 每个 player 一个 active public key，轮换更新 session epoch，旧 key 加入撤销集合 [R4](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/viewer/runtime_live/session_policy.rs) | 保留单控制会话模型；新增身份授权有效性检查和明确接管，不把多凭证直接映射成多控制 key。 |
| `viewer_hosted_auth_state_module.js` | localStorage 保存恢复令牌/registration grant 等材料；读取时重写白名单，不恢复旧 privateKey [R5](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7_viewer/software_safe_src/viewer_hosted_auth_state_module.js) | 保留旧私钥清洗；新账号登录 cookie 不进入 JS，长期恢复令牌逐步退出 localStorage。 |
| 既有 hosted identity/custody 设计 | 四类身份与 public/identity/custody/private control 分离 [R7](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/doc/p2p/blockchain/hosted-public-join-managed-identity-custody.design.md) | 接入多凭证，不合并签名权限。 |
**结论：这不是仅给 `normalize_login_channel` 增加一个值。** 完整范围是身份事务、凭证生命周期、会话派生关系及 runtime 撤销链；世界玩法、共识规则和资产签名算法不随本次重做。
### 2.1 需求承接与分配表
| 上游需求 | 具体义务与适用条件 | 本设计条款 | 主责与依赖 | 未覆盖范围 |
| --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；[REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) | 新采用 Hosted 便利入口停止后，保留免费基础身份、原世界映射与正常控制；仅 Passkey 玩家也有正常入口。 | [同身份接续](#hosted-independent-continuation) | 原身份与世界运营责任方；identity / viewer / agent / runtime | 本次是具体 profile 的目标接线，不证明生产部署、P1 生成/备份或任意跨站迁移已完成。 |
| Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；[REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) | 便利停止后由原合法消费者取得所选组合的受保护原件，并按当前读权核对原请求。 | [原件接续](#hosted-independent-request-recovery) | 原客户端/玩家设备存储与世界结果 authority | 不新增跨 origin/客户端凭证搬运，不接收缺少所选用户侧原件路径的远程托管执行组合。 |
| Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；[REQ-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-018) | 可信机器身份的首次注册、独立登录与原操作恢复；关闭新注册保留已有账号。 | [机器注册](#machine-registration) | identity / SDK；按[机器身份回归](#machine-registration-validation)验证 | 仅身份前置，不证明世界准入、逐账号 Agent/owner 或完整冷入场。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | P0 在声明的 `viewer` 入口使用可发现凭证完成认证；通行密钥是本设计选用的协议，不改变产品的 primary mode。 | [条款](#webauthn) | identity / viewer / runtime | 不证明真实设备兼容、生产 custody 或公开放量。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 身份认证失败、中断或会话失效时提供真实恢复路径；稳定账号登录与重新认证不得恢复已失效 authority。 | [条款](#auth-flows) | identity / viewer / runtime | 不证明真实邮件送达、真实设备矩阵或 P1 原生密钥。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 撤销或凭证失效后，入口必须保持阻塞/恢复语义；凭证唯一归属和最后凭证保护属于实现该失败边界的专业规则。 | [条款](#credential-management) | identity / viewer / runtime | 不定义产品层的凭证存储 schema。 |
| 产品 N/A：reason=当前产品要求不定义旧邮箱账户的数据迁移策略；scope=旧 hosted account 与 player 映射的持久化迁移；[PRD-KEYAUTH-004](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-004) | 保留旧邮箱账号与玩家映射；迁移必须保持既有身份关系且不得按公钥重建。 | [条款](#migration) | identity / viewer / runtime | 产品层不承诺具体迁移格式、存储或回滚机制。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | 账号创建、世界准入与 runtime 绑定分别判定；账号登录态不等于世界名额或控制会话，hosted session 仍属于 `viewer` deployment context。 | [条款](#world-sessions) | identity / viewer / runtime | 不授予额外资产、治理或 operator 权限。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 恢复仅能沿固定候选、等待和原子替换流程继续；不得以回退或重新认证复活旧会话。 | [条款](#recovery) | identity / viewer / runtime | 不证明真实设备、生产恢复服务或灾备。 |
| 产品 N/A：reason=资产签名和治理权限由专业权限 authority 管理，当前产品入口要求未授予登录以外的专业权限；scope=资产与治理操作的凭证授权；[PRD-KEYAUTH-008](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-008) | 登录不能扩张资产及治理授权；认证态不能被解释为 signer、治理或资产控制权。 | [条款](#world-sessions) | identity / viewer / runtime 与既有专业 authority | 不定义资产 custody 或治理 signer 的生产托管。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 超时或回复未知时保持原操作身份并先核对；阶段反馈不得把自动重试、fallback 或局部成功伪装成完成。 | [条款](#viewer) | identity / viewer / runtime | 不证明所有 hosted API 均已完成运行验收。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | 认证存储、迁移、关闭注册及安全回退失败必须保留可解释的 blocked/恢复状态，不得静默启用另一 authority。 | [条款](#storage) | identity / viewer / runtime | 数据库事务、迁移步骤和回退门槛仍由本专业设计定义。 |
| 产品 N/A：reason=P1 原生凭证不是当前受支持 hosted viewer 入口的产品承诺；scope=P1 原生密钥注册、备份与 P0 禁用策略；[PRD-KEYAUTH-011](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-011) | P1 原生受保护密钥和备份；P0 禁用入口。 | [原生边界](#native) | viewer_engineer | 本次 P0 不开放原生密钥。 |
| 产品 N/A：reason=来源/用途/验证状态元数据属于凭证协议的专业隐私合同，产品层没有对应独立 Trace 要求；scope=credential provenance 与验证元数据；[PRD-KEYAUTH-012](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-012) | 区分凭证来源、用途、验证状态并最小披露；不能把登录或验证信息暴露给无关 surface。 | [条款](#webauthn) | identity / viewer / runtime | 不宣称已完成隐私审计或真实设备验证。 |
| Trace refs: O7-REQ-45c9a6e2-d624-4a57-bced-b96b6aa78f69；[Flow-KEYAUTH-008](hosted-public-join-key-based-onboarding.prd.md#imported-key-login) 产品 N/A：reason=网页会话内导入已绑定 Ed25519 密钥属于托管登录凭证的专业安全补充合同，不改变产品 primary mode；scope=会话内密钥导入、内存挑战签名与一次消费； | 允许在当前浏览器会话内存中显式导入已绑定 Ed25519 密钥签署登录/重认证挑战，不持久化长期私钥且不静默建号或合并账号。 | [会话内密钥导入](#imported-key-web) | identity / viewer | 详述维护于同目录分册 §15.2.1；不代表客户端受保护生成或加密备份已开放。 |
<a id="architecture"></a>
## 3. 总体架构与信任边界
### 3.1 组件关系
以下为目标逻辑关系，不代表新增六个独立部署服务。

```text
玩家浏览器 / P1 原生客户端
  │  WebAuthn 响应 / 邮箱证明 / 原生挑战签名
  ▼
稳定公共入口：同源 Viewer + 身份 API + 世界接入代理
  │
  ├─ HostedIdentityService
  │    ├─ WebAuthnAdapter / EmailAdapter / NativeKeyAdapter(P1)
  │    ├─ CeremonyService / AccountPolicy / RecoveryService
  │    └─ IdentityStoreV2 + AuditOutbox + QuotaStore
  │           ├─ file: 本地 SQLite
  │           └─ tablestore: 同身份分区本地事务
  │
  ├─ AccountSessionService —— 账号登录态，不占世界名额
  │
  └─ HostedWorldSessionAdapter
       ├─ 既有资格 / 邀请 authority
       ├─ 既有玩家映射、slot 与 registration grant
       └─ RuntimeSessionPolicy + 授权新鲜度检查

资产 custody / node / governance / private control
  └─ 独立权限和签名系统；不由上述登录成功自动开放
```

P0 将上述模块放在现有 launcher 的可复用 Rust 模块中。只有确定存在独立部署需求时才抽出进程；不得为了组织代码先引入网络 hop、独立数据库和第二套账号主键。
### 3.2 单一主责
| 事实 | 唯一主责 | 消费方式 |
| --- | --- | --- |
| 凭证归属、账号状态、安全版本 | IdentityStoreV2 | 认证和 runtime 授权检查只读权威结果，不信任浏览器自报 |
| 玩家在某世界的身份 | 既有玩家注册/映射 authority | 本设计建立稳定关联，不重新定义世界身份作用域 |
| 邀请资格与赠送预算 | 既有 admission / 资源 authority | 账号注册与资格授予分别幂等；不新增影子权益账本 |
| 当前玩家控制 key、世界 session epoch | runtime / 既有 session authority | 通过版本化 registration grant 验证并接管 |
| 资产、创作者高风险动作 | 对应 signer / policy authority | 消费认证来源，但不能将其等同于资产签名 |
| UI 阶段状态 | Viewer 的服务端投影 | UI 不创造账号、撤销或世界提交真值 |
### 3.3 公共入口与多节点
P0 用稳定的同源入口承载账号页和认证 API；世界节点在反向代理后切换。`RP ID`、`allowed_origins`、`identity_service_id`、`environment_id` 固定配置，不从 Host、转发头、world URL 或用户参数推导。

示例域名均为不可直接部署的占位：`https://play.example.invalid`。正式值必须在开放第一个真实 Passkey 前固定。不同环境使用不同 RP ID 和存储命名空间，不将 production RP 设为所有 staging 子域都能借用的宽泛父域。

WebAuthn 的凭证有 RP/来源作用域；本方案仅在标准边界内使用，并不承诺任意世界节点网址都可直接认证。[W1](https://www.w3.org/TR/webauthn-3/) P0 不做跨站自动登录跳转；独立站点接入须另行采用经过验证的授权码交接方案，不把完整 cookie、私钥或长期游戏令牌放进 URL。

<a id="model"></a>
## 4. 身份、凭证与数据模型
### 4.1 标识与命名空间
`IdentityNamespace = (identity_service_id, environment_id)`；RP 配置及版本保存在该命名空间的元数据中。数据库发现身份域或 RP 不匹配时拒绝启动认证写入，不自动初始化一个空库。

保留原 `hosted_account_id` 与 `player_id` 的格式和数值。新账号由服务端分配新的不可混淆标识；若继续旧序列，必须在事务中分配。WebAuthn 使用独立随机 UUID 的 16 字节值作为 `userHandle`，不由邮箱、昵称或公钥派生；该 UUID 为账号长期字段，凭证轮换不变。

临时注册 attempt 可预分配账号 ID / userHandle，但只有注册事务提交才产生有效账号。空洞序列不是错误，不能为了补号复用被放弃的标识。
### 4.2 核心记录
以下是实现合同字段，不是向浏览器全量开放的 JSON。
| 记录 | 必要字段 | 约束 |
| --- | --- | --- |
| `AccountRecordV2` | `account_id`、`user_handle`、`status`、`row_version`、`policy_version`、`security_epoch`、`has_ever_public_key`、`created_at`、`last_authenticated_at`、`last_recovery_id` | `has_ever_public_key` 只可由 false 变 true；认证不能解冻；security epoch 只能递增。 |
| `PlayerBinding` | `account_id`、`world_identity_scope`、`player_id`、`source`、`binding_version` | 导入旧映射时必须保留作用域；不根据当前选中的 world 猜旧 player 归属。 |
| `CredentialRecordV2` | `credential_record_id`、`account_id`、`type`、`state`、`version`、`label`、`created_at`、`last_used_at`、`public_material`、`registered_via` | public_material 为类型联合体；最多 10 个 active 公钥凭证；撤销为终态。 |
| `CredentialLookup` | `scope`、`key_digest`、`canonical_key`、`credential_record_id`、`account_id`、`state` | 唯一行键 + 事务内不存在条件；digest 相同仍比较原始 canonical bytes。 |
| `AccountSession` | `session_id`、`token_digest`、`account_id`、`origin_credential_id`、`origin_credential_version`、`issued_security_epoch`、`auth_method`、`auth_time`、`expires_at`、`idle_expires_at`、`revoked_at`、`recovery_context` | 登出一条 session 不改 CredentialRecord；不能通过更新 auth_method 洗掉原始派生关系。 |
| `CeremonyRecord` | `ceremony_id`、`kind`、`namespace`、`rp_config_version`、`owner_context_digest`、`target_account_id?`、`target_digest?`、`expires_at`、`failed_attempts`、`status`、`server_state`、`result_ref?` | server_state 只在服务端；32 字节随机挑战、120 秒 TTL、最多 5 次无效响应。 |
| `SensitiveAction` | `action_id`、`account_id`、`session_id`、`action_type`、`target_digest`、`account_policy_version`、`proof_credential_id`、`proof_time`、`expires_at`、`state` | 新鲜证明绑定具体动作；5 分钟窗口不是通用全权限令牌。 |
| `RecoveryRequest` | `recovery_id`、`account_id`、`email_credential_id/version`、`candidate_credential_id/digest`、`account_policy_version_at_start`、`security_epoch_at_start`、`created_at`、`not_before`、`expires_at`、`state`、`approved_by?`、`result_ref?` | 同账号最多一个活跃申请；候选 key、邮箱版本与目标账号不可偷换。 |
| `OperationReceipt` | `operation_id`、`kind`、`owner_context_digest`、`request_digest`、`state`、`result_ids`、`committed_at` | 只存非秘密结果；幂等查询不重新签发 session token。 |
| `OutboxEvent` | `event_id`、`account_id`、`event_type`、`state_version`、`safe_payload`、`attempts`、`delivery_state` | 与安全变更同事务写入；重复投递由 event_id 去重。 |
安全中心列表使用 `credential_record_id`，不得拿 WebAuthn raw credential ID 当公开路由标识。凭证内部引用也不公开跨账号可枚举的集合。
### 4.3 凭证类型联合体
```text
CredentialPublicMaterial =
  WebAuthn {
    rp_id, credential_id_bytes, user_handle,
    cose_public_key, cose_algorithm,
    sign_count, backup_eligible, backup_state,
    transports_hint, library_record_version
  }
  | Email {
    normalized_address_encrypted,
    lookup_hmac, normalization_version,
    verified_at, bound_at,
    recovery_enabled, recovery_eligible_since
  }
  | BrowserLocalEd25519 {
    public_key_bytes, origin, namespace, protocol_version
  }
  | NativeEd25519(P1) {
    public_key_bytes, key_fingerprint,
    identity_service_id, environment_id, protocol_version
  }
```

Passkey 不限定为 Ed25519，不能转换后强塞进现有游戏消息验签器。`transports_hint`、凭证标签、User-Agent 都是展示或选择提示，不是额外身份真实性证明。库导出的序列化记录必须带 schema / library-format 版本，升级先做旧记录解析回归。

WebAuthn lookup 以 `(namespace, rp_id, credential_id_bytes)` 唯一。原生和浏览器公钥共用 `(namespace, Ed25519, public_key_bytes)` 唯一性保护，校验时严格分开凭证类型和签名用途。新 Passkey 不根据同一个 `userHandle` 就跳过 credential ID 和公钥核对。

账号新增单向状态 `local_only → protected`，已有账号和其他注册方式默认 `protected`，不得因活跃凭证数、设备缺失或恢复失败退回本地首次绑定。只有本机新登记可创建 `local_only`，同时设置 `has_ever_public_key=true`。本机凭证使用独立类型，排除在通用 is_public_key 敏感授权判断之外。该账号的唯一登录凭证限定来源及身份域，不能授权邮箱绑定、原生密钥、资产、治理或普通凭证管理。保护后本机凭证不计入可保留公钥数，不可用于新登录和二次认证。
### 4.4 邮箱规范化与释放
迁移必须沿用现有规范化结果，不在同批变更擅自删除 `+tag`、合并点号或改变历史邮箱等价规则。新增规则需有独立版本和冲突分析。邮箱索引用服务端带版本的 HMAC，原地址加密保存；普通摘要 hash 不能被宣传为阻止邮箱字典枚举。

首版一个账号最多一个 active 邮箱因子。替换时验证旧账号权限与新邮箱，事务内停用旧绑定并建立新绑定；旧恢复申请失效，新邮箱的 24 小时成熟期重新计时。移除的邮箱可以在新的 OTP 验证和唯一性检查后重新登记，但不能凭旧 OTP 或旧 lookup 直接接回原账号。

公钥撤销墓碑与邮箱可重新验证绑定的生命周期不同，不能用统一“删除索引即可复用”实现两者。

没有绑定邮箱的账号向下游输出 `email=null` 或不包含该字段，不生成伪造邮箱补齐旧接口。昵称、模型服务关联和玩家映射以稳定账号标识对接；下游可选服务若仍强制邮箱，须修正其合同或明确局部不可用，不能反向阻断已承诺的普通游玩与公钥登录。

<a id="storage"></a>
## 5. 存储、事务与幂等
### 5.1 统一原子接口
IdentityCore 只依赖类型化的 `IdentityStoreV2`。事务接口至少支持：按键读取、读取版本校验、条件创建、条件更新、删除、范围分页，以及**单个身份事务的全成全败**。事务返回 `Committed / Conflict / Rejected / OutcomeUnknown`，不把网络超时统一映射为失败。

关键原子单位：
| 事务 | 必须一起提交的内容 |
| --- | --- |
| `RegisterAccount` | 挑战消费、账号、userHandle 索引、首凭证、唯一 lookup、首个账号 session、注册计数消费、operation receipt、审计事件 |
| `AuthenticateAccount` | 挑战消费、账号/凭证最新状态核对、计数/最后使用信息、一次新账号 session、receipt |
| `BindCredential` | action proof 消费、账号版本核对、新凭证、唯一 lookup、`has_ever_public_key=true`、receipt/outbox |
| `RevokeCredential` | 保留凭证证明与版本核对、目标 credential 撤销/version 增加、action 消费、receipt/outbox |
| `ReplaceEmail` | 新邮箱证明消费、旧绑定撤销、新绑定与 lookup、恢复申请失效、action 消费、receipt/outbox |
| `CompleteRecovery` | 恢复条件复核、最终 OTP 和新 key 证明消费、新凭证激活、旧公钥撤销、security_epoch 增加、申请完成、新恢复后 session、receipt/outbox |
| `RevokeAccountSession` | 目标 session 标记撤销、授权证明消费（适用时）、receipt/outbox |
这些事务不包含 SMTP 网络发送、WebAuthn 密码学计算、runtime RPC、节点调用或世界提交。先做有界的协议验证，再在短事务内重新读取所有安全条件并提交；不能用事务外读取的“active”状态覆盖刚完成的撤销。
### 5.2 file v2：SQLite，而不是手写多文件事务
保留 `OASIS7_HOSTED_ACCOUNT_STORE_BACKEND=file` 作为“本地身份存储”的部署选择，新增显式 v2 数据库路径。v2 启动拒绝旧 JSON 数据源，SQLite 路径也拒绝 `.json` 扩展名和非 SQLite 文件。

采用 `rusqlite` 或仓库最终统一的 SQLite adapter，由独立有界 blocking worker 执行；不在 async executor 上直接做同步磁盘 IO。推荐 `WAL + synchronous=FULL`，提交以数据库 COMMIT 成功为准，不先更新进程缓存。SQLite WAL 的多连接共享要求同主机，不能把文件放到 NFS 并据此宣称多机共享身份。[W5](https://www.sqlite.org/wal.html)[W6](https://www.sqlite.org/pragma.html#pragma_synchronous)

可使用以下最小记录表统一映射两种后端；领域验证仍由类型化 Rust 代码负责，不向外开放任意 JSON 写入：

```sql
CREATE TABLE identity_records (
    namespace   TEXT NOT NULL,
    record_key  TEXT NOT NULL,
    kind        TEXT NOT NULL,
    account_id  TEXT,
    row_version INTEGER NOT NULL,
    expires_at  INTEGER,
    payload     BLOB NOT NULL,
    PRIMARY KEY (namespace, record_key)
);
CREATE INDEX identity_by_account
    ON identity_records(namespace, account_id, kind, record_key);
CREATE INDEX identity_by_expiry
    ON identity_records(namespace, expires_at)
    WHERE expires_at IS NOT NULL;
```

写事务用 `BEGIN IMMEDIATE`，读取目标版本后条件变更；忙冲突有总截止时间，不无限排队。P0 的 file 部署只支持一个逻辑身份 authority，多个世界通过它访问，不支持每个节点复制一份可写 SQLite。

备份使用 SQLite 一致性备份能力或停写后的完整快照，不能在运行中只复制主 `.sqlite` 而漏掉 WAL。上线锁定的 SQLite 必须包含官方已发布的 WAL-reset 修复，以及 [RUSTSEC-2026-0459](https://rustsec.org/advisories/RUSTSEC-2026-0459.html) 所述 DB/WAL 页大小不一致引发的未初始化内存泄露修复；当前最低版本为 3.54.0。身份存储初始化、离线 epoch 维护和只读快照导出均在打开数据库前检查实际 SQLite 版本；只读打开也不能豁免。依赖锁与真实数据库/备份回归必须核对底层版本，不能只根据 Rust wrapper 版本认为已修复。[W5](https://www.sqlite.org/wal.html)
### 5.3 Tablestore v2：明确事务能力，不假定 BatchWrite 原子
新表使用 `namespace` 作为第一主键、`record_key` 作为第二主键。P0 一个身份命名空间的账号、lookup、challenge、recovery、session、限流和 outbox 记录放在**同一分区键值**，事务涉及的行必须全部属于该分区。

Tablestore 官方本地事务限定同一分区键值，且需要表具备相应能力，不能假设现有表自动支持；自动递增主键能力也不能与本地事务混用。[W4](https://www.alibabacloud.com/help/en/tablestore/table-store-service/developer-reference/startlocaltransaction) 本设计不把普通 BatchWrite 或多个条件 PutRow 当作事务。

实现需补齐 `StartLocalTransaction`、带 transaction_id 的读写、`CommitTransaction`、`AbortTransaction` 适配，并以隔离环境真实调用验证。现有 `aliyun_tablestore_rs` 代码只核对到普通读写路径，本次没有证明该 Rust SDK 已封装全部本地事务接口；缺失时在该依赖适配层补齐官方协议调用，不引入“先写账号、再写凭证、失败以后补”的不安全替代。[R2](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_store_backend.rs)[W4](https://www.alibabacloud.com/help/en/tablestore/table-store-service/developer-reference/startlocaltransaction)

使用新表显式建档并探测事务能力。认证服务启动时遇到无事务能力、错误 namespace、过旧 schema 或缺失安全配置，应拒绝开放相关写接口，保留明确健康诊断；不得自动切到 file 或另一张空表。

**容量边界：** 同一身份分区写事务存在串行化压力，这是以受控测试的简单正确性换取扩展边界。本文只以 PRD 的 10,000 账号、30,000 凭证、5 次/秒、20 并发目标验证，不声明无限多节点身份写扩展。超出范围须先验证或另做分片唯一性设计，不能直接把 `namespace` 随机拆分。
### 5.4 提交结果未知的处理
每个变更携带服务端签发/认可的 `operation_id`，并把 `OperationReceipt` 与业务写入放在同一事务。遇到提交响应丢失：

1. 保留原操作 ID，不开始新开户、不重用旧签名创建新 session。
2. 在同身份命名空间建立新的串行化事务，读取 receipt。前一事务尚未决时允许返回 `operation_pending`，不把一次“未找到”当成未提交证明。
3. receipt 已存在且请求摘要相同：返回同一非秘密结果；摘要不同：返回 `idempotency_conflict`。
4. 只有确认前一事务已终止且未提交，才可在原挑战仍有效时继续同一操作；过期则重新认证。首次本机登记失去原查询上下文时，按[同钥核对](#local-identity-protocol)验证旧登记已失效及公钥未被占用。

`Set-Cookie` 中的新 session token 只在首次成功认证响应发送。响应丢失且浏览器没有拿到 cookie 时，状态查询仅能确认“账号已建立/操作已完成”，随后用新鲜凭证登录；不保存一份长期可重复领取的明文 session token 作为幂等回执。
### 5.5 后端约束与清理
两种后端运行同一 store contract suite，不能只测试内存 fake。未完成挑战过期即失效，数据清理延迟不延长权限；已成功的 operation receipt 建议保留 7 天便于解释重试。WebAuthn server_state 在消费后立即去掉，只留下结果引用与摘要。

公钥撤销索引保留最小墓碑用于拒绝重新激活；其他安全审计依 PRD 保留 90 天，运行诊断 30 天，完整 IP 最多 7 天。账号注销与法定删除的细则不由本次定义，永久保存个人数据不是默认前提。

<a id="webauthn"></a>
## 6. WebAuthn 协议与验证边界
### 6.1 验证库与配置
当前候选已将 `webauthn-rs-core = 0.5.5` 纳入 Cargo.lock，通过 `WebAuthnAdapter` 使用同库的配对注册/认证状态；高层 Passkey API 的 resident 要求是机会性提示，故采用 core builder 明确要求 resident 与 UV，discoverable 登录使用空 allowlist 后注入权威凭证。没有只修改浏览器 JSON、手写密码验证或启用 conditional mediation 的旁路。[W2](https://docs.rs/webauthn-rs/0.5.5/webauthn_rs/struct.Webauthn.html)[W3](https://docs.rs/crate/webauthn-rs/0.5.5/features) 已加入依赖不等于完成真实设备或全部跨平台验收。

`WebAuthnAdapter` 包装库 API，不向业务模块泄露不受版本控制的库内部结构。必须实测默认注册选项是否真正满足可发现凭证目标；不能仅凭库名包含 Passkey 就认定 resident credential 创建成功。若高层 API 无法一致配置并验证 resident 要求，使用同库经过审查的 core 适配能力，不能只修改发给浏览器的 JSON 而让服务端保留另一套状态。
| 参数 | 本设计要求 |
| --- | --- |
| `rp.id` | 固定配置的稳定身份域；精确匹配登记的配置版本 |
| `user.id` | 账号稳定随机 UUID bytes；不是邮箱或 public key hash |
| `user.name/displayName` | 系统分配的非敏感显示名称；不参与身份验证 |
| `residentKey` | `required`；同时为兼容环境设置相应 resident 要求 |
| `userVerification` | `required`；PIN、系统解锁等可满足，不能只认指纹 |
| `authenticatorAttachment` | 不强制 platform；允许满足条件的安全密钥和跨设备认证器 |
| `attestation` | `none`；不以未要求的硬件证明宣称设备真实型号或不可复制 |
| `pubKeyCredParams` | 优先 ES256，兼容允许列表可含 RS256；只接受实际验证库支持且已测试的算法 |
| `excludeCredentials` | 已认证账号登记备用凭证时填入现有凭证；公开建号不泄露其他账号列表 |
| discoverable 登录 | 不让用户填账号；`allowCredentials` 留空，由返回的凭证查找后完整验证 |
| `timeout` | 客户端提示 120 秒；服务端独立执行 120 秒过期，不能由客户端延长 |
浏览器支持检测不能仅靠 `isUserVerifyingPlatformAuthenticatorAvailable()`：返回 false 不代表外部安全密钥或另一台设备一定不可用。P0 由明确点击触发认证，不依赖自动填充或 conditional mediation 才能登录；库的 feature 名不等于必须在 UI 自动唤起。
### 6.2 认证仪式状态
```text
pending ──有效响应+事务提交──> consumed(result_ref)
   ├────无效响应──────────> pending(failed_attempts + 1)
   ├────达到失败上限──────> exhausted
   ├────到期──────────────> expired
   └────服务端确认取消────> cancelled
```

状态转移需条件写/事务保护。验签在事务外可重做，**权限效果不能重做**。事务提交前再次核对 pending、期限、失败上限、目标账号、安全版本及敏感操作目标。并发请求一个提交成功，其他只能读同一结果或被拒绝。

`server_state` 包含库生成的完整配对验证状态，不把服务器期待的 challenge/origin/验证策略交给客户端回传决定。存储层对状态设保留时间和访问权限；不在日志里输出 challenge response 或库 state 的 Debug。

未登录仪式绑定随机 32 字节 pre-auth 浏览器上下文 cookie，服务端只保存其摘要。已登录敏感仪式同时绑定当前 account session。Origin 校验、CSRF 防护、用户意图和 challenge binding 共同防护登录 CSRF；有正确签名并不自动证明它是当前浏览器发起的登录。
### 6.3 必须覆盖的标准验证
完整标准验证委托库完成，集成层负责执行部署和业务约束，不能只拿一段签名调用 Ed25519 verifier。WebAuthn 标准分别定义注册与认证校验，并要求依赖方处理 challenge、来源、RP、用户验证及凭证记录等条件。[W1](https://www.w3.org/TR/webauthn-3/)
| 类别 | 集成必须证明的条件 |
| --- | --- |
| 解码 | 限定请求大小；二进制字段严格 base64url 解码；拒绝畸形 COSE/CBOR、重复或冲突字段 |
| 注册类型 | `webauthn.create`、正确 challenge/origin/RP、所需用户验证与支持算法 |
| 登录类型 | `webauthn.get`、正确 challenge/origin/RP、所需用户验证与签名 |
| 跨源 | P0 只接受顶层同源路径；拒绝意外 `crossOrigin` / topOrigin 组合，不为内嵌浏览器关闭验证 |
| 凭证归属 | raw ID、存储 credential、userHandle 与账号对应；查到记录不等于认证通过 |
| 生命周期 | 账号未冻结、credential active、版本匹配；提交时重查，避免撤销竞态 |
| counter | 保存库返回的计数与状态更新；异常进入风险处理，不用 counter 代替 challenge 一次性消费 |
| 同步凭证 | 保存可用的 backup flags 以解释风险；不将“已同步”宣称为项目保证可恢复 |
| resident 能力 | 能执行不输入账号的 discoverable 登录；不能只依赖可被客户端伪造的扩展提示证明兼容性 |
普通注册的 `attestation=none` 不提供硬件背书。本设计不把一次无 attestation 的 create 响应夸大成可信硬件证明；账号绑定仍由服务端仪式、现有账号证明与后续真实认证约束。恢复候选另要求最终新凭证 assertion，见 §9。

计数异常可能涉及并发与同步行为。实现应保留库安全检查；不可为了“兼容同步”全局忽略错误。已识别的异常可拒绝本次登录并要求其他凭证/恢复，不能仅因一次计数异常永久冻结整个账号。该策略需在同步凭证回归中核验。

<a id="auth-flows"></a>
## 7. 注册、登录、幂等与中断恢复
### 7.1 新账号注册
```text
浏览器               IdentityService              IdentityStoreV2
  │ capabilities          │                              │
  │ register/options ────>│ 创建配对状态 ─────────────────>│ pending
  │<── options/attempt ───│                              │
  │ 系统 create()         │                              │
  │ register/finish ─────>│ 库验证 + 业务检查              │
  │                       │ RegisterAccount 事务 ────────>│
  │                       │ account/credential/session   │ COMMIT
  │<── account_created ──│ + Set-Cookie                  │
  │                       │                              │
  │ world-session 请求 ──>│ 资格/容量/绑定独立处理         │
```

`register/options` 只建立短期 attempt，不占 world slot，不发免费额度，也不建立可用账号。`register/finish` 在已验证的 server-state 约束下创建账号、凭证和账号 session；响应中的 `world_state=not_requested` 不得写成 `runtime_bound`。

相同 attempt、相同有效响应的重试：只产生一次账号和一次 session。不同 attempt、不同且分别经用户确认的新凭证，不依据 IP、设备指纹或昵称自动合并；产品 UI 应提醒“已有账号请登录”，但不能推断两次注册必属同一真人。

若凭证已在认证器创建而服务端未提交，保留本页内的响应用于有效期内重试；不写入分析事件或持久化任意裸响应。页面刷新导致材料丢失时先查询原 attempt；已提交可重新登录，未提交且无法恢复则重新创建，提示认证器中可能存在未登记条目。不得自动调用系统删除凭证接口删除用户其他凭证。
### 7.2 无用户名登录
`authenticate/options` 建立绑定浏览器上下文的 discoverable 仪式，不返回全站 credential ID 列表。服务端收到响应后，以 userHandle/credential ID 查候选记录，但只在完整库验证及状态复核成功后确定账号并创建新登录会话。

已登录浏览器选择“切换账号”是明确动作；普通添加凭证不能转成新账号登录。跨标签页用前端 generation 防止旧请求覆盖 UI；服务端将 attempt 绑定发起 session/浏览器上下文，涉及账号切换时复核用户显式选择。收到成功响应后重新读取 `/session` 确认当前账号，再展示世界归属，不仅相信过期响应体。

查不到凭证、userHandle 不匹配、已撤销及签名无效，向未认证者返回统一的 `authentication_failed`，内部审计记录具体原因。已认证用户在自己的安全中心可以看到其凭证的撤销原因；不能以“错误可解释”为由公开别人的账号存在性。
### 7.3 普通邮箱登录兼容
邮箱兼容指既有邮箱账号可通过 v2 `/api/public/hosted-account/v2/email/login/options` 与 `/api/public/hosted-account/v2/email/login/complete` 重新认证，内部走 `EmailAdapter → 身份事务 → AccountSession`，不是保留第二套旧登录 authority。启用 v2 时，旧 `/api/public/hosted-account/login/start` 与 `/api/public/hosted-account/login/complete` 返回 `identity_v2_required`；旧接口仅限 v2 未开启且满足 §13.4 安全回退条件的部署，完整路由边界见 §11.2。

OTP 必须绑定 `purpose`（登录、绑定邮箱、恢复开始、恢复完成）、因子/版本、目标账号（适用时）和发起上下文。一个登录 OTP 不可拿去完成恢复或改变邮箱。OTP 存储采用带秘密的验证摘要，不能对低熵验证码仅做公开 hash 后声称抗离线猜测；发送与验证材料不入日志。

邮箱账号不存在且允许邮箱注册时，验证后走统一开户事务；关闭注册但已有邮箱账号时仍可登录。外部未验证响应不暴露该地址是否建号。邮件不可用时 capabilities 标明 email unavailable；WebAuthn 不依赖 SMTP 初始化成功。

**关键兼容修正：** 世界满员或 session 签发失败不再把已通过的 OTP 放回待处理集合；返回“已登录，尚未进入世界”，后续依账号 session 重试准入。[R1](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_identity.rs)
### 7.4 认证结果查询不等于授权重放
`operation/status` 仅允许原 pre-auth 上下文或目标账号持有人读取，返回阶段、公开错误、已完成结果引用与安全下一步，不返回 session token、完整邮箱或原证明。跨浏览器持有 attempt ID 不足以领取结果。

无论 WebAuthn、邮箱还是原生登录，旧证明都不能在新浏览器、其他 session 或另一个目标世界换取全新认证。需要新权限时必须执行新的有效仪式。

<a id="local-identity-protocol"></a>
### 7.5 本机身份登记与回访
与 §6 的 Passkey 和原生密钥流程分离，复用 §5 事务、§6.2 上下文和 §11 的 v2 路由保护。服务端公布固定来源、身份域及登记和回访能力。关闭新登记不影响已有身份回访与保护。创建新账号须同时满足部署注册开关和本地身份开放条件。没有准入能力的环境不得宣称可进入正式世界。

1. `options` 接收 `intent`、`public_key`，仅 `first_bind` 另携 `action_id`。仅在显式核对未决登记时，`resume` 可附 `enrollment_operation_id`。服务端生成唯一的 `operation_id` 和随机 nonce，按 §4.2 存储一次性仪式，固定用途、来源、身份域、公钥、发起上下文、有效期及适用账号、会话、凭证和策略版本。服务端保存的 `operation_id` 同时作为仪式 ID。登录前的 options 对已知、未知和失效公钥不暴露账号是否存在。有效登录态不得被静默覆盖。
2. `challenge` 对象只含下表六项。浏览器逐项核对当前操作、实际来源、已选身份域与本机持久化公钥，拒绝未知字段、非法格式、来源或意图变化。以 Ed25519 对以下数组的紧凑 JSON 的 UTF-8 字节签名，无 BOM、空格、转义斜杠或末尾换行。不得接受任意待签字节或把世界请求交给本机登录签名器。

```js
JSON.stringify(["oasis7.local-identity.v1", intent, origin, namespace, public_key, operation_id, nonce])
```

| 字段 | 规范值 |
| --- | --- |
| `intent` | `enroll` 新登记、`resume` 已有身份回访、`first_bind` 仅授权本次首次保护 |
| `origin` | 配置允许且与当前浏览器一致的规范 HTTPS origin，无路径、查询、用户信息或片段 |
| `namespace` | 部署对 §4.1 身份域提供的固定唯一 ASCII 标识，匹配 `[A-Za-z0-9_.:-]{1,128}`，不由请求指定或拼接猜测 |
| `public_key` | 32 字节公钥，64 位小写十六进制字符串 |
| `operation_id` | 服务端随机不透明引用，匹配 `[A-Za-z0-9_-]{16,128}` |
| `nonce` | 32 个随机字节，64 位小写十六进制字符串 |

3. `complete` 只接收 `operation_id`、`signature`（64 字节，128 位小写十六进制）。服务端用原存储字段重建消息并验证。写事务重读上下文、版本和一次性状态，验证有效期、限流及来源，原子消费仪式并写回执。相同提交按 §7.4 返回非秘密结果，异参冲突拒绝。验签失败不产生登录、绑定或新账号。
4. `enroll` 以唯一公钥索引保证同一身份只登记一次。新建时原子写入账号、凭证、索引、会话和回执。并发落败或已登记时不再开户，核对原结果，必要时以同一公钥发起 `resume`。撤销、已保护或其他类型的索引不得重用。按来源、部署和新建预算限流，不能把新设备当作独立自然人。
   - 若本机已写入凭证但首次登记中断，按原公钥和部署域保存非秘密登记阶段及已有操作引用。回访先核对会话和原结果。可确认尚未发送或原操作已终止且未登记时，玩家可明确选择以同一公钥重试登记。结果未知时只允许核对，不能重建公钥或从一次回访失败推定无账号。
5. `resume` 仅对同域同来源、活动账号及有效本机凭证且处于 `local_only` 的记录发放账号会话。失败不隐式转为 `enroll`。如原响应丢失，先查操作和当前会话，确认未取得登录态才做新鲜证明。凭证更新、部署故障及身份未知均不得隐式创建替代角色。
#### 首次登记未送达时的同钥核对
1. 浏览器保留首次登记的用途和操作号，以及最近一次尝试的操作号。先查当前会话和原操作。预认证失效后，没有会话且能证明本机记录的原始用途是 `enroll` 时，玩家可选择用原密钥核对。只有服务端声明 `local_identity.enrollment_recovery=true` 才在新的 `resume` 请求中附原登记操作号（32 字节随机值的无填充 base64url，43 字符）。缺少原用途、普通回访、网络故障或仍在处理时均不能据此重试登记。
2. 在同一身份域内，用公钥索引一条有期限的随机登记代次。并行 `enroll` 挑战共享当前代次，保留期覆盖其全部有效挑战。每次签发登记挑战更新该代次的末次登记操作号。开户事务在创建唯一索引前复核原代次仍存在且一致。过期重建不得复用代次，缺失旧代次的挑战不得提交。核对挑战固定原操作号以及读取到的代次与末次登记操作号，仍签署上列六个字段。签名前的响应不区分公钥状态。
3. 同钥证明通过后，已登记且有效的身份按普通回访处理。若要确认未登记，须在同一写事务复核挑战、来源、代次与末次登记操作号，核对仍可读取的原登记及回执，确认完整公钥索引不存在。任何已提交、类型或公钥冲突、撤销、已保护、冻结、存储不确定均不得返回未登记。消费核对挑战、使该代次失效及写专用回执必须原子完成，旧登记迟到也不能提交。没有当前代次时仍须核实没有新代次出现。沿用来源和部署限额。
4. 核对成功但未开户时返回 HTTP 200，仅含 `api_version=2`、`ok=true`、`phase=enrollment_retry_available`、`account_retained=false`、本次 `operation_id` 和原 `enrollment_operation_id`。不签发账号 Cookie，不产生世界权限。按核对上下文查询或幂等重放只能返回同一非登录结果。此类非登录回执只保留至核对仪式到期后 600 秒，超出保留期重新核对，禁止将未找到或 401 当成未登记。
5. 客户端核对完整响应、两次操作号、当前身份域和本机记录，重新确认无会话。只有玩家再次确认后才能用原公钥申请新登记挑战。仍受两个注册开关、限额和唯一索引约束，其他标签页已完成登记时改走回访。

<a id="credential-management"></a>
## 8. 凭证管理、重新认证与邮箱绑定
### 8.1 操作授权而非一个“刚登录过”布尔值
敏感动作先创建 `SensitiveAction`，绑定当前账号、session、动作类型、目标摘要、账号版本和到期时间，再用已有凭证证明授权。即使当前 session 的 auth_time 在 5 分钟内，也不能自动把它变成任意目标的修改权。

**P0 每个敏感动作都要求一个绑定该动作的新断言**；5 分钟窗口只允许完成已经明确授权的同一个动作，不允许从旧登录证明衍生新的修改目标。提交时仍检查用户确认、CSRF、目标摘要和安全策略版本。后续减少重复弹窗属于单独优化，未经安全验证不复用通用“刚认证过”状态。

授权产生与消费是服务端事实。`action_token` 若作为客户端引用，必须是高熵不可猜值，绑定当前 session、短期且一次性；不能作为 URL 查询参数、写入日志或当跨设备万能恢复链接。
### 8.2 允许路径
| 情况 | 允许证明 | 额外检查 |
| --- | --- | --- |
| 本机身份首次保护 | §8.4 专用本机证明与新 Passkey 验证 | 只在本地未保护状态开放，不能签发普通 bind 权限 |
| 旧邮箱账号首次添加公钥 | 新近验证的原邮箱 | `has_ever_public_key=false` 在提交时仍成立 |
| 已有公钥账号添加另一个公钥 | 已有 active 公钥新鲜认证 | 新凭证标准登记、唯一性、active 数量 < 10 |
| 撤销公钥 | 另一个将保留的 active 公钥新鲜认证 | proof credential 不等于删除目标；提交后至少一个 active 公钥 |
| 添加/替换/解绑邮箱 | 已有公钥新鲜认证；纯邮箱旧账号按其受支持路径 | 新邮箱验证码、唯一性、取消依赖旧邮箱的恢复申请 |
| 退出当前账号 session | 当前 session | 只影响该 session 及其 world 会话 |
| 退出其他账号 session | 公钥新鲜认证；从未有公钥的旧账号可用邮箱 | 保留本次明确选择的 session，不误删凭证 |
| 公钥全丢、用邮箱替换 | §9 完整恢复 | 不能借“active 公钥数为 0”回到旧邮箱首次升级分支 |
两个标签页同时撤销不同凭证时，保留凭证证明和最终数量必须在同一事务重新核对；禁止各自根据事务外的“两把 key”判断都可删除。限制计数由 store 中 active 记录判定，不信任浏览器上传数量。
### 8.3 变更与取消竞态
凭证添加、邮箱变更、恢复和撤销都绑定预期 `account.policy_version` 以及相关 credential version。安全状态冲突返回 `state_changed`，重新读取后由用户决定下一步，不在后台悄悄将证明重定向到新的目标。

`row_version` 是数据库并发写版本，`policy_version` 是安全设置版本。普通登录的最后使用时间、计数等更新不能仅因 row_version 变化使等待中的恢复申请失效；提交事务重新读取并合并这类观测字段。

凭证、邮箱、恢复策略变更会递增 policy_version，并使依赖旧安全状态的 action 或恢复申请失效；恢复流程本身的合法状态转换按申请版本更新，不自我取消。普通凭证变更不必自动撤销所有正常账号 session；恢复完成和紧急冻结另递增 `security_epoch`，形成账号级失效屏障。

邮箱绑定页面明确区分通知信息与登录/恢复能力。此 PRD 选择的是“启用邮箱登录与恢复”，只有完成明确授权和验证才激活；任意资料表单填入地址不能顺带增加登录权限。
### 8.4 本机身份首次绑定通行密钥
1. 玩家选择保护账号。当前 `local_only` 会话在 `/actions` 申请 `first_bind`，目标固定为本账号首个 Passkey。按 §7.5 对该动作发起独立挑战，服务端把原 action、目标摘要、凭证版本和策略版本绑定到该 operation。成功仅使这条 action 可用于一次同账号 WebAuthn 创建。首次凭证的候选与最终归属必须按该创建仪式验证。登录签名、旧 cookie 或其他 action 均不可替代。
2. 以 `intent=first_bind` 和原 `action_id` 进入 §6 标准注册验证，沿用原 userHandle。服务端事务重验会话、未保护状态、本机凭证归属、证明、action、唯一索引及新凭证，消费 action 和创建仪式，添加 Passkey，标记 `protected` 并递增策略版本，写入回执及审计。保留原账号、玩家、控制关系、历史资产与未决操作，禁止触发新准入或再次发放资源。
3. 保护完成时停用本机凭证的独立登录和证明能力。保留发起绑定的原活动会话的凭证关联供 §10 校验与撤销，同一事务仅轮转当前 cookie 的 token 摘要，保持 session_id、来源凭证版本和 world lease 的 parent_session_id 不变，旧 token 失效，不能将其认证方式提升为 Passkey，不能延长原期限。同时撤销该本机凭证派生的其他会话，按 §10.6 传播。仅允许在原期限及原范围内继续，来源撤销或过期即失效。该过渡期间仍可从已验证的正式登录方式撤销原设备会话与凭证。后续敏感动作须走正式凭证重新认证。清理本机签名材料以服务端确认已保护为前提，清理失败不恢复本机登录权。
4. 并发提交至多完成一次。失败、取消或冲突未提交时保留本机访问，不覆盖其他账号。响应丢失时以操作回执和 `/session` 复核，必要时用已绑定通行密钥重登。不能证明提交失败时不重复申请绑定。登录已有账号是独立的显式切换，不将另一账号绑定、合并或转移至当前玩家。邮箱按原有已验证凭证管理和恢复规则启用。

<a id="recovery"></a>
## 9. 邮箱恢复与原子凭证替换
### 9.1 信任边界与产品澄清
预先启用邮箱恢复意味着信任邮箱可在受限流程后替换登录凭证。等待与通知降低部分风险，不能阻止掌握邮箱且未被发现的攻击者最终完成恢复；邮箱登录本身也能进入普通 gameplay，这是配对 PRD 的选择，而非等价于原公钥持有证明。

为使“批准恢复”对应确定的新 key，系统在**恢复申请建立前预登记候选凭证**，待最后提交才激活。配对 PRD 的 Flow-KEYAUTH-006 已区分候选预登记、最终持有证明与激活；两份文档共同约束“不先审批不确定目标，也不在最后任意换 key”。

候选登记只产生 `recovery_candidate`，不能登录、取得 gameplay 或修改账号。每个账号只允许一个活跃恢复候选，不计入 10 个 active 公钥上限，但受恢复频率/大小保护。
### 9.2 流程
| 阶段 | 服务端动作 | 用户可见含义 |
| --- | --- | --- |
| `eligibility` | 以已登记邮箱重新验证；检查 bound/eligible_since 满 24 小时、未冻结、邮箱版本匹配 | 确认具备申请资格，尚未替换账号 |
| `candidate_prepare` | 给原 userHandle 创建 `recovery_candidate` 仪式；验证新凭证登记响应并固定 candidate digest | 系统已保存将来要使用的新凭证，但它尚不能登录 |
| `waiting` | 事务创建申请、唯一活跃申请索引、通知 outbox；记录 created/not_before/expires | 显示申请编号、候选标签/指纹、最早可完成时间 |
| `approved` | 原有效公钥持有人对特定 recovery_id/candidate_digest 新鲜授权 | 可以提前结束等待，但不代表已完成最终验证 |
| `cancelled` | 原有效公钥持有人明确取消，或已授权申请人放弃；候选失效 | 已取消申请不能重新到期生效 |
| `finish_verification` | 再验同一邮箱；为已固定候选发起新的 WebAuthn assertion，验证实际持有新 key | 重新确认邮箱和将接管账号的凭证 |
| `completed` | 单事务替换凭证、递增安全版本、记录恢复来源、失效旧会话、创建恢复后 session | 仍是同一账号；旧登录凭证已失效 |
| `expired/blocked` | 超过创建后 7 天，或冻结/争议/邮箱/账号版本失配 | 无自动接管，需要明确重新处理 |
默认等待不少于 24 小时；首版采用 `not_before=max(created_at+24h, notification_accepted_at+24h)`，除非原有效公钥明确批准。这里的 SMTP accepted 只表示发送服务接受，不代表已送达或真正持有人已阅读。通知长期失败时不走未批准的自动完成路径；7 天总期限不因重试被延长。

申请建立后，不允许更换 candidate、目标邮箱或目标账号。需要变更时取消旧申请并重建，重新满足成熟期/等待期等规则。申请人可以重新验证同一邮箱恢复申请上下文，但不能因此更换候选；丢失候选 key 则取消重来。
### 9.3 完成事务的判定顺序
1. 读取申请及账号，核对 active、namespace、状态、created/expires/not_before 和服务器时间可信状态。
2. 校验恢复邮箱仍是同一 credential/version、恢复已启用且成熟期有效；新旧绑定变动不能被原申请忽略。
3. 校验批准（如用来提前完成）明确绑定相同候选和申请版本；批准者当时证明有效且申请未被取消。
4. 校验新的 `recovery_complete` OTP、候选 key assertion、新鲜挑战、申请归属及安全版本。
5. 在同一事务中原子消费最终证明，激活候选，撤销旧 active 公钥并增加其版本，`security_epoch += 1`，标记申请 completed，写 receipt/outbox。
6. 所有旧账号 session 因旧 security_epoch 逻辑失效，无须逐个同步扫全表才能建立安全屏障；索引状态可后续整理。
7. 可以在同事务建立新 epoch 下的恢复后 session，`auth_method=webauthn`，但保留 `recovery_context=email_recovery:<id>`；不修改资产 signer。

候选 key 已预留的唯一 lookup 只能由同 recovery_id 激活；一个被取消或过期的候选不能直接登录。取消申请与完成申请同时到达，必须只有一个终态，后来的请求读到已取消或已完成；不能先返成功再异步撤销旧 key。

恢复后发送 outbox 通知是提交后重试任务；发送失败不回滚已经完成的 credential replacement，也不恢复旧 session。UI 和审计能区分“恢复已完成，通知待重试”。
### 9.4 防止时间与历史状态被绕过
恢复时间由可信服务器 UTC 时钟判断，受时钟健康探测约束；不能用客户端时间或倒计时结束事件授权。时钟大幅跳变、节点间偏差超出配置上限时暂停自动完成和过期敏感判断，保持需人工/有效旧凭证确认的阻断状态。

导入历史邮箱时若没有可信 bound_at，不将账号 created_at 猜成恢复成熟时间；以导入时刻开始恢复成熟期，不影响其即时普通邮箱登录或纯邮箱账号添加第一把公钥。

冻结不由成功 OTP 解开。管理人员没有“拿到截图就换 key”的接口；账号保护性冻结和后续处置继续依现有受限运营权限，不能由公钥登录新建 private-control 能力。

<a id="world-sessions"></a>
## 10. 账号会话、世界会话、准入与撤销传播
### 10.1 两层 session，不扩张世界控制语义
新增 `AccountSession` 表示“这个浏览器已登录账号”，不占 world slot。既有 `device_session_id` 继续表示一条 world registration/control 会话；额外记录它的 `parent_account_session_id`、来源 credential 与安全版本。不能把两个 ID 重新取名后仍当成同一个对象。

```text
Account A
  ├─ Credential P：同步 Passkey
  │   ├─ AccountSession S1：电脑
  │   │    └─ WorldSession W1：world-X 当前控制者
  │   └─ AccountSession S2：手机（已登录，尚未接管控制）
  └─ Credential Q：备用安全密钥
      └─ AccountSession S3
```

退出 S2 不影响 P，也不终止 W1；撤销 P 会使 S1/S2 及 W1 失效，但不撤销 Q/S3。恢复完成则通过账号 security_epoch 同时失效所有旧 session。原生备份复制同一 key 不产生新独立凭证，也不能独立撤销其某个副本。
### 10.2 浏览器 session 载体
P0 账号登录使用随机 32 字节 opaque token，放入 `__Host-oasis7_sid` cookie：`Secure; HttpOnly; Path=/; SameSite=Lax`，不设 Domain。服务端保存带 key-id 的 token 摘要；日志只记内部 session_id。cookie 和 CSRF token 的机制不能被误表述为消灭 XSS 风险，HttpOnly 主要阻止脚本直接读取 token。[W7](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html)[W8](https://cheatsheetseries.owasp.org/cheatsheets/Cross-Site_Request_Forgery_Prevention_Cheat_Sheet.html)

本设计新增建议值：账号 session 绝对最长 30 天、空闲最长 7 天；敏感操作新鲜认证窗口仍为 PRD 的 5 分钟。安全变更、恢复和重新登录需要旋转 token；普通活动可以更新有界的空闲时间，但不能超过绝对期限或撤销状态。

UI 不持久化账号 bearer token；刷新通过 cookie 请求 `/session`。WebSocket 连接必须校验 Origin；world 会话用短期一次性、绑定本页临时 key 的登记授权建立。不得为 WebSocket 方便把账号 token 塞进 query string。

旧 `release_token` 如仍为底层兼容接口所需，由同源服务端会话适配层持有/关联，不在新 UI 的 localStorage 暴露。旧数据导入或旧浏览器刷新不能自动升级成账号管理权限；见 §13。
### 10.3 准入与 slot 的独立操作
`JoinWorldOperation(account_id, world_scope, parent_session, join_attempt_id)` 经服务端认证后，依次读取玩家映射、资格、容量和当前控制会话。玩家 ID 从权威映射取得，不能接受浏览器传来的任意 player_id 替换。

邀请消费在已有资格 authority 内以 `(invitation_id, account_id)` 或其既有等价键幂等提交。身份事务与世界/权益事务不做跨系统假原子：邀请已兑换且绑定失败，用户仍保留资格，重试不会再扣一次；未确认兑换结果时保持同操作查询，不拿新邀请码强行补偿。

slot 是可过期占用，不是账号属性。发出的 pending 会话仍按既有 30 秒 pending-registration 与 120 秒 slot lease 基线处理，不以这些 slot TTL 冒充身份撤销有效期。[R3](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_player_session.rs)
本机身份沿用相同准入、初始供给、重复领取与离线规则。限额判定同时考虑身份域、入口来源、部署容量和资格预算。新公钥不能自动得到新邀请、可转移权益或额外补贴。清站点数据、身份绑定与重复请求不重置世界权益。无人控制时按原租约回收控制资源，持续生产和已委托动作按世界规则执行。
### 10.4 多设备接管与顺序修正
已有控制会话属于另一账号 session 时，第二台设备登录只得到 `authenticated + control_elsewhere`，可以管理安全设置，或明确选择“在此设备继续”。接管是普通世界控制切换，不等于注销其他设备的账号 session。

接管先验证当前登录、资格、目标、期望 world/session epoch、候选临时 key；再通过 world authority 的 compare-and-swap/既有原子提交点完成 key 轮换。**不能复用“先 release 旧 slot、再检查新准入”的顺序。** 新控制建立失败前保持旧控制可用；成功后旧控制被明确标为 replaced，账号 session 仍可登录。[R3](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_player_session.rs)[R4](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/viewer/runtime_live/session_policy.rs)

接管要求用户显式确认和新近有效登录因子；邮箱在本 PRD 中可用于普通游戏登录，因此不能偷偷将“邮箱用户恢复普通游玩”变成必须原公钥。账号管理、资产与跨设备账号 session 撤销仍执行其更强规则。

同一账号 session 的多个标签页仍不能并发创建互相覆盖的临时控制 key：保留原 join attempt；需要换 key 时按受控重连/明确切换处理。迟到的旧 refresh/release 请求必须核对 `device_session_id + world_epoch`，不能释放新接管者的 slot。
#### 规范 Owner 与换机接续
账号恢复、控制接管和规范 Owner 能力分开验收。浏览器当前按世界、创世摘要和账号取本机 Owner，participant 原件还以 Owner 公钥分区。本机缓存缺失无法证明世界无玩家。下列接续能力须由世界权威和实际消费者共同实现，不能由账号适配器代签。

1. 在 `browser_canonical_entry.jsx` 创建密钥前，以有效账号会话查询授权范围内的既有玩家映射及 participant 摘要，核对环境、账号、世界、创世摘要、玩家、Agent、规范 Owner 公钥和授权版本。只有权威确认从未建立且无待决登记，才可创建首个 Owner 并走原登记。并发登记由权威按相同账号与世界范围唯一提交。已登记时只取原密钥或进入续接。结果未知时核对原操作。
2. 保护账号时逐世界展示规范 Owner、可续接范围及有效期。已保护后才首次进入世界的玩家，在正式登记完成后可补办。玩家明确选择允许换机继续时，由原 Owner 另签授权，绑定该身份域与账号、世界和创世摘要、原 participant、允许的普通控制范围、期限、版本与撤销条件。授权由世界权威验证并持久化，以世界侧已验证的签名授权和持久提交回执为准。普通 Web 会话、账号绑定证明和客户端本地标记均不可代签。授权提交失败或结果未知时单独显示账号已保护、世界授权待核对，沿原操作查询。无预授权时由仍持有原 Owner 的设备对本次候选和授权范围单独批准。原设备已丢失且无有效授权时仅恢复账号，保留原角色并提示缺少控制授权。
3. 新设备用新鲜正式登录证明、明确接管确认及新设备临时控制公钥的持有证明申请接续。世界权威重验可信签发方、账号归属、Owner 授权、时效、范围、准入及预期控制版本，按 §10.4 原子切换，返回绑定当前 epoch 的短期受限委托与原 participant 引用。重复请求查同一结果，失败不破坏旧控制。撤销或到期后禁止继续派生和续期，按 §10.6 传播。
4. `browser_participant_entry.js` 与世界读写入口分别核对原规范 Owner 和实际受托签名者。原件仍按原 Owner 和世界分区，恢复只查询原请求。受托者不可改写归属、签发新 Owner、扩大授权、代签高风险资产动作或复制历史。原有仅接受 Owner 签名的操作在没有正式委托支持时保持不可用。接续使用独立、用途受限的世界请求，不把账号服务的核验结果解释为原 Owner 的 master_signature 或已有会话委托。首个受托闭环须在异机查到原工厂、在原任务授权内手动提交一批并核对结算。仅可读或当前权限不足时不得宣告已恢复操作。
#### 首次登记与签发记录
登录后先查询当前账号在目标世界的归属。玩家点击「开始游戏」可连续完成这些步骤，无需额外注册页面。各步必须能在原操作上恢复。

1. **核对身份。** `POST /participant/binding` 使用当前会话、CSRF 校验和空对象。账号取自服务端会话，世界取自受信配置。签发方以独立用途签名查询，绑定身份域、账号、世界与创世摘要、目标节点、策略代次、分支、重组版本、短时有效区间及本次随机数。返回前核验节点签名与原请求、复核会话和目标。签名查询留在服务端。读取结果不能授权生产、代签 Owner 操作或查询私有库存。
2. **记录签发。** 在发出参与者登记许可之前，将原操作、Owner 公钥和业务摘要与按服务、环境、账号、世界、创世摘要定位的记录放入同一事务。跨实例代次仍可查到历史。完全相同的请求可续查，冲突不得覆盖原件。签发记录只能证明请求可能已发出。签名后崩溃、响应丢失或节点仍在排队时，继续查原请求。签发记录不能证明已入场，也不能因超时删除。
3. **判定首次资格。** 世界必须在可信当前分支明确确认登记开放、名册完整且无该绑定。签发方还须证明该范围从开户以来未签发登记许可且无其他待决请求。新账号可在开户事务写入来源和当前实例代次，核对时检查原件、签发记录和同一持续有效的签发权限。只允许共用同一事务约束的签发者。轮换时先使旧签发者失去权限并核对旧请求。旧库缺少连续证据、回滚或代次变化均须先对账，禁止用空表补出起点。
4. **预留首次登记。** 两台设备都可能查到空结果。创建本机 Owner 前，客户端先持久化随机操作标识和仅本机持有的恢复凭据。服务端复核当前会话与上述资格，在账号世界记录上原子预留该操作并绑定恢复证明。续办、完成或取消均须核验原申请方对本次操作的证明，绑定账号、世界、预留代次、动作和请求标识。完成时还须绑定目标 Owner 公钥。其他申请方只得到待核对状态。公开的操作标识本身不能接管预留。按原操作恢复后才生成或取回同一 Owner 并签署登记请求。
5. **完成登记。** 未确认原绑定时，所有可能创建新绑定的许可签发路径均须在同一事务复核预留、当前身份和签发条件，将预留转为绑定原请求和 Owner 的签发记录。首次登记已签发且结果未明时只允许完全相同的原件重试。确认已有绑定后，同一 Owner 可沿既有流程使用新操作标识恢复，免于首次预留。仅当能在事务中证明尚未签发并使旧预留永久失效时，才可取消该预留。世界仍按原账号与世界唯一提交，沿用资格、容量、资源和回执规则。只有世界确认归属及控制后才进入可操作界面。

只读查询可以先于首次登记能力部署。无法证明首次资格的版本只允许恢复、核对或报告受阻，不向调用方返回可新建的结论。
### 10.5 版本化身份授权上下文
向 world adapter/runtime 传递以下**新设计**上下文，不能假设现有 grant 已含这些字段：

```text
HostedAuthContextV2 {
  version, identity_service_id, environment_id,
  account_id, account_session_id,
  credential_record_id, credential_version,
  account_security_epoch,
  auth_method, auth_time, recovery_context,
  world_identity_scope, world_id, player_id,
  device_session_id, session_public_key,
  world_session_epoch, capabilities,
  checked_at, issued_at, expires_at, nonce, issuer_key_id
}
```

以服务端专用登记/授权 issuer 签名，使用版本和用途分离的签名字节；验签 allowlist 不从请求指定。绑定 namespace、world、player、短期公钥和 session，防止一个世界的 grant 到另一个世界或另一个 key 使用。

注册 grant 的一次性 nonce ledger 与身份挑战的消费 ledger 仍分别存在：前者防重用世界登记授权，后者防重用登录证明。不能因为有一个 ledger 就删除另一个；它们对应不同 authority 和消费动作。
### 10.6 撤销的端到端时限
身份服务签发基于权威快照的短期授权，最长 30 秒；`expires_at` 由**成功权威读取开始时刻/快照新鲜度**约束，不以本次缓存命中时间重新开始计时。运行节点允许时钟误差最多 5 秒，周期检查最多 5 秒；设计上限约 40 秒，给 PRD 的 60 秒目标留余量。

撤销推送/outbox 只用于加速；断连和漏推也必须因授权新鲜度超期拒绝后续新玩家操作。不能只在 WebSocket 握手验一次，更不能让一次登录得到长期离线 JWT 后等自然过期才撤销。
| 动作 | 权威变更 | Runtime 必须拒绝的后续行为 |
| --- | --- | --- |
| 撤销 credential P | P.state=revoked、version 增加 | 来源为 P 的所有账号 session 及其派生 world session 的新操作和续期 |
| 退出 AccountSession S | S.revoked_at 设置 | S 派生的 world session；不影响其他 session 使用同凭证 |
| 恢复完成 / 账号冻结 | security_epoch 增加，或 status frozen | 全部旧 epoch 会话；不得通过旧 refresh 复活 |
| 单世界控制接管 | world session epoch/key 更新 | 旧控制者在该世界的新控制输入；不等于全账号退出 |
续期必须读取账号、来源凭证和 session 的当前有效状态；action proof 失效不能被旧签名重新生成。IdentityStore 故障时不能借缓存持续续发授权；runtime 在新鲜度耗尽后停止新的受认证玩家动作，允许符合既有权限的 guest observation 和恢复提示。

**不回滚世界历史：** 已接受 intent、已 committed receipt、独立 Agent 授权仍按各自 authority 处理。账号 session 失效不自动撤销离线 Agent 委托，重新登录也不延长它；原结果未知时按原请求核对，不重发新世界动作。

<a id="hosted-independent-continuation"></a>
### 10.7 Hosted 便利入口停止后的同身份正常接续
Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；承接 [REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) / [AC-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#ac-entry-free-001)。本节为 [Hosted 便利入口 profile](../../readme/governance/player-support-and-service-lifecycle.design.md#support-service-profile-policy)新增技术接收条款，核对基线为 2026-11-05、`4912e079baca375637fdd4eff36be58edec32c42`；原实现状态、部署开关及 §18.4 的验证条件保持原范围。

该 profile 停止的是所声明的附加部署或入口便利。免费基础身份和世界通路须在其外继续交付；[退出政策](../../readme/governance/player-support-and-service-lifecycle.design.md#support-service-exit-policy)的 T1/T2 不构成账号、凭证、issuer、world 权限或原件的失效时刻。实际采用部署须明确下表原运营责任方；便利交付责任终止不解除尚未被合法接收的基础职责。

| 保留的基础职责 | 原 owner、存储与接续关系 |
| --- | --- |
| 账号、认证与身份签发 | 原身份运营责任方由 identity 工程主责维护同一 IdentityStoreV2、namespace、账号/凭证状态、安全 epoch、PlayerBinding 与受控 issuer。稳定 RP ID、allowed_origins、身份 HTTPS origin 和当前信任配置继续由 §3.3/§10.5 决定；新入口不能初始化空库或换 issuer 冒充原身份。 |
| 同身份网关与权威世界 | 原身份运营责任方保留[现有 HTTPS participant/owner/executor 网关](../../world-simulator/llm/external-agent-game-api.design.md#api-independent-entry-continuation)，继续由已配置的 endpoint/service_public_key/world 只转发固定 literal-loopback WorldService。原世界运营责任方由 runtime 工程主责保持准入、控制 epoch、canonical 历史/receipt 与受控私有正文的原 authority；native 客户端不绕过网关直连任意节点。 |
| 正常玩家入口 | viewer 主责保留同 RP/来源的免费基础账号页和世界入口，其认证、join、合法动作及原结果消费者不得只打包在退役的附加页面中。agent 主责维护声明采用的原生 SDK/Runtime 组合；正常读写和领域完成按 [API 独立接续](../../world-simulator/llm/external-agent-game-api.design.md#api-independent-entry-continuation)接收。 |
| 请求原件与已确认结果 | 本 profile 选择玩家设备上的原浏览器 capsule 或既有受保护 SDK operation cache，由原客户端保持读取能力；世界 authority 持有原 canonical 请求/receipt 和授权历史。具体保管、合法消费者与未接收的远程执行范围按 [§12.5](#hosted-independent-request-recovery)；便利材料窗口届满不删除这些权威对象。 |

正常接续先用当前合法凭证登录原账号，再以 `/session` 核对账号，并查询原 join attempt/绑定或已采纳 participant 的 owner-view；由权威结果核对同一 service/environment/account、world/genesis、player 与原 Agent。已有角色不重注册、不重复领取 starter；确无角色时仍沿原首次准入合同。需要控制切换时按 §10.4 明确确认、核期望 epoch 并原子接管；登录成功和便利退出本身均不接管、撤销或延长世界授权。

仅有 P0 Passkey 的玩家继续使用上述免费 Viewer，不要求原先可跳过的邮箱或备份成为新前置。玩家明确选择原生入口时，先在同源基础页以原凭证登录，经 §8 的新鲜敏感 `bind` 授权，按 §15.2.1 的 `native-key/options`、`complete` 和 `purpose=bind` 将合法候选公钥绑定到同一账号，再独立执行原生登录。候选 key 的生成/保护必须属于该部署已支持的方式；未提供时保留原生入口缺项并继续提供基本 Viewer，不能导出 Passkey、复制 cookie 或用新账号替代。原生登录 key 仍不是 owner/delegate signer，后者须分别满足原世界 authority。

本节要求免费正常通路在便利层停止后仍可用，不以 guest observation 或安全停止代替。若基础 IdentityStore、固定网关、WorldService 或当前授权实际不可用，按 §10.6 的原新鲜度、撤销和原请求合同处理并报告受影响能力；这是基础故障，不能计为正常独立接续。迁移基础责任、RP/origin 或存储仍须原 authority 的既有迁移/恢复合同，本节不新增身份库、签发者或离线授权。

<a id="api"></a>
## 11. HTTP / 内部接口合同
### 11.1 验证映射表
| 上游需求 | 本设计条款 | 独立义务与适用条件 | 准确验证方法 / test / manual source | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；[REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) | [同身份接续](#hosted-independent-continuation) | 便利停止后同账号认证、原角色/控制保持；正常接续与基础故障分开判定。 | [HI01–HI03/HI05](../../testing/manual/hosted-passkey-account.manual.md#hosted-independent-continuation-validation)，按该方法联用实际世界读写判据。 | 同候选部署/入口范围、原身份/控制关联与差量；方法待执行。 | 静态合同不证明基础服务正在运行、P1 已开放、跨站迁移或全部可选服务已验收。 |
| Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；[REQ-ENTRY-FREE-001](../../product/player-entry-distribution/free-entry-world-progression-and-recognition.prd.md#req-entry-free-001) | [原件接续](#hosted-independent-request-recovery) | 原合法消费者持有可读取的用户侧原件，按原 scope/读权恢复；材料缺失不生成替代请求。 | [HI04/HI05](../../testing/manual/hosted-passkey-account.manual.md#hosted-independent-continuation-validation)，分别核同 tab capsule、原 SDK cache 与错误消费者。 | 同候选原件持有/读取、原请求和结果关联；方法待执行。 | 不证明浏览器材料跨 origin/客户端可搬运或任意远程 executor 原件已交接。 |
| Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196；[REQ-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#req-ext-018) | [机器注册](#machine-registration) | 双开关控制首次开户；原操作绑定、原子消费、受保护存储与独立登录。 | [机器注册回归](../../../crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/machine_registration_tests.rs)，canonical hosted_identity 测试过滤器；客户端与 CLI 另见 §17.6。 | 当前候选 PR 的冻结 HEAD 与测试记录。 | 不证明世界准入、逐账号 Agent/owner、公开 bootstrap 或 OpenClaw/Codex 冷入场。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [条款](#webauthn) | P0 可发现凭证仅作为声明 viewer 入口的认证方式。 | [验收手册](../../testing/manual/hosted-passkey-account.manual.md#contract-suite)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 真实设备、真实云事务、性能与外部灾备须另验。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [条款](#auth-flows) | 身份认证失败、中断或会话失效时须沿可解释恢复路径重新认证。 | [验收手册](../../testing/manual/hosted-passkey-account.manual.md#contract-suite)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 真实设备、真实邮件送达、生产恢复服务须另验。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [条款](#credential-management) | 撤销或凭证失效后保持 blocked/恢复语义，不复活旧认证 authority。 | [验收手册](../../testing/manual/hosted-passkey-account.manual.md#contract-suite)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 真实设备、云事务与性能须另验。 |
| [PRD-KEYAUTH-004](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-004)；产品 N/A：reason=当前产品要求不定义旧邮箱账户的数据迁移策略；scope=旧 hosted account 与 player 映射的持久化迁移。 | [条款](#migration) | 迁移必须保留旧账号/玩家映射且不得按公钥重建。 | [验收手册](../../testing/manual/hosted-passkey-account.manual.md#contract-suite)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 不代表具体迁移格式、回滚或云端事务已验收。 |
| Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264；[REQ-ENTRY-MODE-001](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001) | [条款](#world-sessions) | 账号创建、世界准入、runtime 绑定分别判定；登录态和 hosted session 不产生新访问模式。 | [验收手册](../../testing/manual/hosted-passkey-account.manual.md#contract-suite)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 不证明真实设备、真实准入资格或额外控制权限。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [条款](#recovery) | 恢复只沿固定候选、等待与原子替换流程进行，不恢复已失效 authority。 | [验收手册](../../testing/manual/hosted-passkey-account.manual.md#contract-suite)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 真实设备、生产恢复服务与外部灾备须另验。 |
| 产品 N/A：reason=资产签名和治理权限由专业权限 authority 管理，当前产品入口要求未授予登录以外的专业权限；scope=资产与治理操作的凭证授权；[PRD-KEYAUTH-008](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-008) | [条款](#world-sessions) | 登录不能扩张资产及治理授权；认证态不能被解释为 signer、治理或资产控制权。 | N/A; reason=当前候选缺少对登录态执行资产/治理操作的匹配负例; scope=credential-to-asset/governance authorization; owner_role=identity_engineer; evidence_ref=doc/p2p/blockchain/hosted-public-join-key-based-onboarding.design.md#world-sessions; re-evaluate=加入并运行对应权限边界回归时。 | 对应实现任务的 Issue evidence 与冻结候选回归结果。 | 不证明资产 custody、治理 signer 或生产权限隔离。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [条款](#viewer) | 超时、断连或结果未知时保持原请求身份并先核对，不用 fallback/自动重试伪装完成。 | [契约测试](../../../crates/oasis7_viewer/software_safe_src/viewer_passkey_account_module.test.js)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 真实设备、服务端运行与外部灾备须另验。 |
| Trace refs: O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270；[REQ-ENTRY-MODE-002](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002) | [条款](#storage) | 认证存储、迁移或回退失败须保留可解释的 blocked/恢复状态，不静默切换 authority。 | [验收手册](../../testing/manual/hosted-passkey-account.manual.md#contract-suite)；候选 hosted v2 / 隔离测试环境。 | 同候选测试记录 | 数据库、云端事务、性能和外部灾备须另验。 |
| 产品 N/A：reason=P1 原生凭证不是当前受支持 hosted viewer 入口的产品承诺；scope=P1 原生密钥注册、备份与 P0 禁用策略；[PRD-KEYAUTH-011](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-011) | [原生边界](#native) | P1 原生备份不属于 P0 发布。 | N/A: reason=P1原生密钥明确不在P0实现范围; scope=首版WebPasskey; owner_role=viewer_engineer; evidence_ref=doc/p2p/blockchain/hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-011; re-evaluate=启用原生密钥入口时。 | P1 专项验收 | 不证明原生安全存储和备份。 |
| 产品 N/A：reason=凭证来源、用途和验证元数据属于专业隐私合同，当前产品层无对应独立要求；scope=credential provenance 与验证元数据；[PRD-KEYAUTH-012](hosted-public-join-key-based-onboarding.prd.md#prd-keyauth-012) | [条款](#webauthn) | 区分凭证来源、用途、验证状态并最小披露。 | N/A; reason=仓内没有直接覆盖凭证来源/用途/验证元数据隐私边界的精确回归; scope=credential provenance and verification metadata; owner_role=identity_engineer; evidence_ref=doc/p2p/blockchain/hosted-public-join-key-based-onboarding.design.md#webauthn; re-evaluate=增加并运行对应隐私回归时。 | 对应实现任务的 Issue evidence 与冻结候选隐私回归结果。 | 不宣称已完成隐私审计或真实设备验证。 |
| Trace refs: O7-REQ-45c9a6e2-d624-4a57-bced-b96b6aa78f69；[Flow-KEYAUTH-008](hosted-public-join-key-based-onboarding.prd.md#imported-key-login) 产品 N/A：reason=网页会话内导入已绑定 Ed25519 密钥属于托管登录凭证的专业安全补充合同，不改变产品 primary mode；scope=会话内密钥导入、内存挑战签名与一次消费； | [会话内密钥导入](#imported-key-web) | 仅接受已绑定有效 Ed25519 公钥挑战签名，原始种子不进存储且关闭即释放（协议细则见同目录分册 §15.2.1）。 | [契约测试](../../../crates/oasis7_viewer/software_safe_src/viewer_passkey_account_module.test.js) 与 `NativeIdentityChallengeV1` 跨端编码黄金夹具；本地单元层，`test_tier_required`。 | 同候选测试记录 | 不证明客户端受保护密钥生成或跨设备加密备份已发布。 |
### 11.2 路由与版本策略
下表列出账号 API，统一前缀为 `/api/public/hosted-account/v2`。本机身份与首次保护为新增设计，是否可用以实际实现和能力声明为准。接口受 v2 配置、固定 RP/origin、事务后端、邮箱与世界开关约束；存在接口不表示通过真实环境放量验收。启用 v2 时，旧 email `login/start|complete` 及旧 player-session 发行/续期/释放入口拒绝请求并返回 `identity_v2_required`，不提供第二套兼容登录 authority；关闭 v2 的旧部署才保留原接口。

所有写接口默认要求同源、CSRF token、JSON 内容类型、大小限制和目标上下文核对。凭证材料只进入专门认证接口，不通过 URL 传递。GET 仅查询，不消费挑战、取消恢复或修改账号。
| 方法 / 相对路径 | 输入要点 | 输出 / 安全要求 |
| --- | --- | --- |
| `GET /capabilities` | 无认证必填项 | API version、CSRF token、注册开关、Passkey/邮箱/邮箱恢复可用性、本机身份能力、来源与身份域、原生密钥支持模式；不返回 secrets 或内部存储地址 |
| `POST /participant/binding` | 当前账号会话、CSRF、空对象 | 按 §10.4 核对原参与者，仅返回最小摘要、可核对的原操作引用或未知状态 |
| `POST /local-identity/options` | §7.5 的用途、公钥及适用动作引用 | 返回 challenge 和 expires_at。核对未决登记时绑定原操作引用，按用途独立校验上下文 |
| `POST /local-identity/complete` | 原 operation_id、签名 | 登记或回访首次成功签发账号 cookie，首次绑定证明仅授权指定 action，确认未登记仅返回同钥重试回执 |
| `POST /passkeys/registration/options` | `intent=new_account / bind / first_bind`；两种绑定均携带 action_id | ceremony、options、expires；目标账号从受验证上下文取得，不信任自报 account_id |
| `POST /passkeys/registration/complete` | ceremony、标准 registration response、服务端 operation_id | 新账号或绑定凭证结果；恢复候选走独立 recovery 路由 |
| `POST /passkeys/authentication/options` | 显式登录/切换意图 | discoverable options；不要求邮箱，不枚举账号 |
| `POST /passkeys/authentication/complete` | ceremony、标准 assertion、operation_id | 首次提交设置新 cookie；重复提交只返回安全结果 |
| `POST /actions` | action_type、目标内部引用、expected_version | 服务端建立特定敏感动作，不直接执行 |
| `POST /actions/{id}/reauth/options` | 当前账号 session | 绑定该 action 的旧凭证验证选项 |
| `POST /actions/{id}/reauth/complete` | ceremony、标准 assertion、operation_id | 一次性已授权 action；仅指定操作可消费 |
| `POST /actions/{id}/email/options|complete` | 当前账号 session；complete 携带专用 OTP | 只允许从未拥有公钥的旧邮箱账号首次升级；已有/曾有公钥账号不得走弱证明旁路 |
| `POST /ceremonies/{id}/cancel` | 原尝试上下文或归属账号 session | 原子取消未完成仪式；已消费状态如实返回，不能撤销已提交账号或凭证 |
| `GET /session` | cookie | 当前账号摘要、认证方式与 CSRF token；不返回 bearer token，不代签世界控制状态 |
| `POST /logout` | 当前 session | 撤销自身 session 并清 cookie，重复调用幂等 |
| `GET /credentials` | 当前 session、分页 cursor | 本账号登录方式摘要；不返回私钥、完整原始认证记录 |
| `PATCH /credentials/{id}` | label、expected_version | 仅修改标签；不能通过 PATCH 换 key、改 owner 或改 active |
| `POST /credentials/{id}/revoke` | action_id、保留凭证证明、expected_version、operation_id | 撤销结果、affected session 提示、生效上限 |
| `GET /sessions` | 当前 session、分页 cursor | 本账号会话摘要，不把同步凭证当设备；未知设备如实标记 |
| `POST /sessions/{id}/revoke` | action_id（非自身时）、operation_id | 定向退出；不修改 credential |
| `POST /email/login/options|complete` | options 携带 email；complete 携带 otp_id、otp_code、原 operation_id | 可选邮箱登录/注册通过同一 v2 身份事务；邮箱投递未验收不影响 Passkey 通道 |
| `POST /email/binding/options` | action_id、新邮箱、intent | 专用 OTP challenge；发码不等于绑定 |
| `POST /email/binding/complete` | action_id、OTP、operation_id | 原子绑定/替换；恢复资格重新计时 |
| `POST /email/unbind` | credential_id、action_id、expected_version、operation_id=action_id | 保留所需可用公钥后解绑；旧恢复申请失效 |
| `POST /recovery/eligibility/options` | 已绑定邮箱、可选原 recovery_id | 专用重新验证 OTP；发码不授予账号接管权限 |
| `POST /recovery/eligibility` | 专用邮箱重新验证证明 | 受限恢复上下文；不允许新提交邮箱接管旧账号 |
| `POST /recovery/candidate/options|complete` | HttpOnly 恢复上下文；标准 create 响应 | 预登记固定候选；complete 返回后续申请用的 operation_id，不激活登录凭证 |
| `POST /recovery` | 恢复上下文、候选完成返回的 operation_id | 固定目标申请、最早完成时间、过期时间；未知提交继续核对原操作 |
| `GET /recovery/{id}` | 已认证 owner 或有效恢复上下文 | 当前状态；ID 本身不足以读取 |
| `POST /recovery/{id}/approve` | 原有效公钥 action、expected_version、operation_id=action_id | 对固定候选批准；不自动完成 |
| `POST /recovery/{id}/cancel` | 原公钥 action 的 operation_id，或 eligibility 签发的 cancel_operation_id | 原子取消固定候选；无法取消已 committed 恢复 |
| `POST /recovery/{id}/completion/options` | 合法恢复上下文 | 最终专用 OTP 与候选 assertion 的绑定上下文 |
| `POST /recovery/{id}/complete` | 最终 OTP、候选 assertion、operation_id | 原子完成；旧 session 无效；新 session 保留恢复来源 |
| `POST /account/freeze` | 当前有效公钥新鲜证明、明确风险确认、operation_id | 保护性冻结与 epoch 屏障；无凭证者走已授权受限支持路径，不提供弱证明重置 |
| `GET /operations/{id}` | 原尝试上下文或账号 session | 非秘密进度/结果；不凭旧签名领取新 token |
| `POST /world/join` | public_key、服务端格式 join_attempt_id、takeover、可选 expected_epoch | v2 账号映射到世界玩家，显式接管；默认拒绝未配置准入，仅 `open_preview` 可走受控预览 |
| `POST /world/refresh|release` | public_key、device_session_id、expected_epoch | 重查账号/凭证/session 与世界 epoch；迟到释放不能释放新控制者 |
v2 world adapter 使用以上 `/world/*` 路由及版本化身份授权；既有公开 `/api/public/player-session/*` 不承担 v2 兼容授权。`open_preview` 不是正式邀请兑换或资格 authority，正式准入、真实世界首会话与撤销链路仍须独立验收。登录界面和安全中心不直接调用私有 operator 接口。

新增公共路径须逐条登记到 hosted public allowlist；不能为省事放开 `/api/*` 或把所有 account 子路径自动认作匿名可访问。匿名、已登录、action proof 和恢复 proof 在 handler 前分别分类校验。
### 11.3 公共响应格式
```json
{
  "api_version": 2,
  "ok": true,
  "operation_id": "opaque-operation-id",
  "phase": "account_registered",
  "account": {
    "account_id": "opaque-account-id",
    "display_name": "玩家 7K2M"
  },
  "authentication": { "state": "authenticated", "method": "webauthn" },
  "world": { "state": "not_requested" },
  "next_action": "request_world_admission",
  "diagnostic_id": "opaque-diagnostic-id"
}
```

以上只是字段示意，示例标识不是有效 token。不得在响应中加一个笼统 `can_control=true` 覆盖 world、Agent、资产和账号管理所有授权。

失败示例：

```json
{
  "api_version": 2,
  "ok": false,
  "phase": "world_admission",
  "error_code": "world_full",
  "retryable": true,
  "next_action": "retry_world_admission",
  "authentication": { "state": "authenticated" },
  "account_retained": true,
  "diagnostic_id": "opaque-diagnostic-id"
}
```

`retryable=true` 表示允许指定的安全重试，不表示重新发送全部历史操作。未知事务结果只能给 `check_original_operation`，不能返回“重新注册”。
### 11.4 错误码与 HTTP 语义
| HTTP / 错误码 | 适用范围 | 安全下一步 |
| --- | --- | --- |
| 400 `invalid_request` | 格式、长度或无法解析的参数 | 修正输入，不暴露反序列化内部栈 |
| 401 `authentication_failed` | 未认证调用的未知/无效/撤销凭证 | 新鲜认证或使用其他已登记方式；不自动开户 |
| 401 `session_expired` / `session_revoked` | 已知 session 上下文 | 重新认证；不以旧 refresh 换新权限 |
| 403 `reauth_required` | 已登录但无指定 action 的有效证明 | 执行相应重新认证 |
| 403 `account_frozen` | 已有充分身份上下文的被冻结账号 | 显示受限支持/恢复入口；认证不解冻 |
| 409 `credential_conflict` | 已认证绑定冲突 | 保留当前账号；不透露另一 owner |
| 409 `last_credential_protected` | 删除最后有效公钥/唯一邮箱 | 先增加和验证保留凭证 |
| 409 `state_changed` | 账号/凭证/恢复版本变化 | 刷新状态并重新确认，不自动改目标 |
| 409 `control_elsewhere` | 世界已有其他控制者 | 明确选择接管或保持现状 |
| 409 `idempotency_conflict` | 同 operation_id 不同请求 | 停止自动重试，核对原操作 |
| 410 `ceremony_expired` / `recovery_expired` | 原上下文有读取资格 | 获取新挑战或重新建立申请 |
| 429 `rate_limited` | 注册/认证/恢复各自额度 | 指定 Retry-After，区分受影响通道 |
| 503 `identity_store_unavailable` | 存储/事务不可用 | 保持安全失败，不造临时账号 |
| 503 `email_unavailable` | 邮箱相关动作 | 只暂停该通道，公钥登录独立 |
| 202 `operation_pending` | 提交结果仍未确定 | 用原操作 ID 查询；不是成功也不是失败 |
| 403/409 `recovery_not_ready` | 已验证恢复上下文 | 展示 not_before/阻断原因，不自动完成 |
异常详情通过 diagnostic_id 关联受限日志，不回传数据库 endpoint、AK、文件绝对路径、凭证原文或完整邮箱。

<a id="viewer"></a>
## 12. Viewer 状态、刷新与安全存储
<a id="viewer-trial"></a>
### 本机身份与正式首局
Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264

对应[首次进入](hosted-public-join-key-based-onboarding.prd.md#trial-first)与[入口证据](../../product/player-entry-distribution/access-modes-and-release-readiness.prd.md#ac-entry-mode-001)。Viewer 只消费正式世界的首局状态。移除独立教学入口、资源计算、存档、临时机器人和教学专用模型执行。旧教学结果不得兑换资产。

| 玩家操作 | 消费与结果 |
| --- | --- |
| 打开游戏 | 先探测能力和账号会话。已有有效账号继续使用，加载中、未登录、本机可续玩、已知失效、已撤销和服务错误分别提示。探测不开户、不领资源、不启动模型 |
| 开始游戏 | 在受支持的安全来源，按实际 origin、身份域和独立用途查本机凭证。新玩家明确开始后才创建；提交至 IndexedDB 后重新读取并验签自检，多标签竞争只使用原子写入的胜出记录。再按 §7.5 登记并核对会话 |
| 继续游戏 | 同一浏览器重启后用原凭证回访。有效会话可直接按 §10 查询原世界绑定。只有本次明确的入场意图和匹配的账号会话允许发起首次 join，旧请求结果未知时先对账。无资格、容量不足或存在其他控制者时展示真实原因和恢复选项 |
| 正式首局 | runtime 已确认控制后定位机器人和场地，展示真实资源、可行操作和当前阻塞。无需模型也能手动推进。Agent 沿用正式授权、费用确认和停止规则。渲染失败显示恢复入口，不启动文字模拟 |
| 保护账号 | 未绑定时提示本机数据丢失风险。允许跳过，按 §8.4 原地绑定。分别显示账号保护与 §10.4 世界接续授权状态，恢复或取消时不重发世界请求 |
| 登录已有账号 | 明确告知当前未绑定身份的可用范围，确认后切换会话并清理原控制状态，不自动合并或隐式换号 |

浏览器用 Web Crypto 创建独立、不可导出的 Ed25519 签名密钥。持久化记录只存签名 CryptoKey、公钥和校验所需的来源、域、用途、协议版本。不可导出不代表能够抵御同源恶意脚本，也不构成硬件身份或真人证明。拒绝写入、读回不一致、原凭证损坏或缺少能力时停止登记，提供重试和正式登录，禁止临时明文存储。无痕或其他易失环境须说明离开后可能无法找回。丢失全部浏览器数据后不能辨认旧号，清楚标示新建与找回原号的区别。

退出撤销当前会话并停止自动续玩，切换账号不删除未保护的独立凭证。选择忘记此设备须先明确告知可能永久失去访问权，让玩家选择先保护账号，确认后才删除本机材料。删除本机记录不代表服务端已撤销或删除世界角色。重新登录仍须具备合法凭证与当前控制授权。
### 12.1 分离状态机
前端至少维护四个正交对象：`registrationState`、`accountSessionState`、`worldAdmissionState`、`controlSessionState`。恢复是独立流程，不占用一个通用 `loginStatus` 状态槽。
| 状态组 | 枚举示意 | 不能误读成 |
| --- | --- | --- |
| 注册 | idle / user_prompt / verifying / registered / outcome_unknown / cancelled / failed | registered 不等于已经进入世界 |
| 账号 | guest / authenticated / expired / revoked / frozen | authenticated 不等于新鲜公钥证明 |
| 准入 | not_requested / checking / denied / waiting / admitted | admitted 不等于 runtime 绑定成功 |
| 控制 | not_bound / registering / bound / replaced / revoked / recovery_needed | 页面打开或 WS 已连接不等于可控制 |
账号/会话失效优先阻止新的认证操作，但不抹掉已有原请求结果；世界回执和历史意图视图继续按其授权及已知事实呈现。不同错误不得互相覆盖成“注册失败”。
账号登录以 `/session` 为依据，`credentials` / `sessions` 管理列表独立加载并单独提供失败提示和重试；列表不可用不能阻止认证回调或世界入口。列表报告 session 失效时必须清除账号、列表与页内签名器，并通知失效；不把未知网络故障解释成已退出。每次失败只展示本地阶段、固定接口路径、HTTP 状态、安全错误码及格式受限的诊断编号，不展示响应原文或浏览器异常详情。

原生密钥 options 成功后、调用本地签名前即保存原 ceremony/operation 引用。本地签名失败先由原上下文取消：只有服务端确认 cancelled/expired/exhausted 才释放；已提交返回安全回执并重新核对 session；取消响应丢失或结果未知时保留原引用，重试先核对原操作，不能盲目建立第二个挑战。

原生挑战的存储清理期限为证明到期后 10 分钟，允许原上下文查询 expired/cancelled；证明有效期仍为 120 秒，保留不延长授权。

上下文丢失或超出保留窗口时如实提示无法确认原结果，不把 authentication_failed 推断成取消成功；超过保留窗口仍无法查询时，明确提示先刷新页面确认当前 session、必要时执行新鲜认证，并保留原结果未知的事实，不在当前页面自动分配新挑战。
### 12.2 跨标签页与重新进入
同源多标签页通过 BroadcastChannel 或等价本地通知同步“session_changed / revoked”，但通知不是授权依据；每个标签页收到事件后向服务端核对。前端请求携带本地 generation，旧结果不能覆盖新账号 UI；generation 只是 UI 防竞态，不替代服务端 action/session 绑定。

刷新后先调用 `/session`，再查询目标世界原 join attempt/既有绑定状态。先核对已有结果，必要时注册新页内临时 key；绝不恢复浏览器长期 player privateKey，也不自动重发原世界 intent。

同 tab reload 的短期世界控制恢复可以保留加密 recovery capsule：仅 `sessionStorage` 保存账号范围、原 join attempt、临时控制 key 与尚未终结的原签名玩法请求的 AES-GCM 密文；独立随机 AES key 为 IndexedDB 中 non-extractable CryptoKey，不持久化裸私钥或账号 bearer。

恢复须先通过当前 cookie 的 `/session` 账号匹配，再以原 attempt 查询 `/world/join`，权威 bound 后才继续控制；候选 pending 不能借 `/world/refresh` 获取授权。该机制不保存长期登录 key、不自动重发玩法 intent，也不改变服务端 current-only refresh/fence。

hosted 玩法发送前必须先完成原请求 nonce/签名原件的加密保存；保存不可用则不得发送。reload 安全恢复控制后，只在 endpoint、world、authority epoch、公共 Feed source fence（branch/generations）与 reorg epoch 均匹配原记录时安装 unknown 反馈并沿原 nonce 对账，不为未确定请求分配新 nonce。

当前 scope 未验证或不匹配时保留加密原件，不把它呈现为当前世界请求，也不允许当前世界的同 nonce 终态清理另一 scope 的原件。仅精确匹配的权威终态（含明确拒绝）可清理原请求；received/pending、传输错误和超时不清理。

原 tab 通过按 capsule ID 的 exclusive Web Lock 持有使用权；复制 sessionStorage 的新 tab 遇到已持有 lock 必须拒绝恢复，不能生成新 attempt 绕过确认。缺 IndexedDB、Web Locks、存储权限或加密能力时不写恢复材料，保留页内控制并明确要求重新确认控制；未知/损坏恢复材料不得猜测成功。退出或账号切换删除 capsule 与加密 key；真实其他控制者、失效 epoch、撤销均遵循原 fail-closed 和明确接管合同。此存储防止裸 key 落盘，不承诺防御同源脚本执行或浏览器 profile 被完全控制。
### 12.3 存储白名单
| 位置 | 允许 | 禁止 |
| --- | --- | --- |
| HttpOnly cookie | 短期 pre-auth 上下文、账号 session token | 被返回到 JS、被加入 URL 或分析埋点 |
| JS 内存 | 系统响应的短暂处理材料、CSRF token、页内临时会话 key、进行中请求引用 | 跨页面持久保存标准响应和长期登录私钥 |
| localStorage | 语言、UI 偏好、非秘密目标 world/operation 引用；继续清理旧 privateKey | 账号 bearer、长期 release token、原生私钥、OTP、恢复完成证明 |
| sessionStorage | 当前 tab 的短期世界控制 AES-GCM recovery capsule 和非秘密账号/attempt 引用；受 Web Lock 排他约束 | 裸控制私钥、长期登录私钥、账号 bearer、registration grant、OTP |
| IndexedDB | 短期 capsule 的不可导出随机 AES CryptoKey（退出或切换时删除），以及独立分区的不可导出本机登录 CryptoKey、登记阶段及非秘密操作引用（按本节本机身份生命周期清理） | 裸控制或账号私钥、可导出包裹 key、账号 bearer、长期恢复令牌；禁止与 Owner 或 Executor 混用 |
| 系统认证器 | Passkey 的认证器管理材料 | 产品不得声称自己可任意导出、备份或删除其私钥 |
| 原生安全存储（P1） | 明确隔离的登录 key，按本地保护合同访问 | 节点、治理或资产 key 冒充登录身份 |
CSRF/Origin 防护与 Cookie 安全属性必须同时存在。对来自受信任反向代理的请求才能采纳转发来源，不能信任公网随便提供的 `X-Forwarded-For` 来绕过限流。[W7](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html)[W8](https://cheatsheetseries.owasp.org/cheatsheets/Cross-Site_Request_Forgery_Prevention_Cheat_Sheet.html)
### 12.4 兼容与可访问性
真实支持矩阵包含 PRD 指定的桌面/手机浏览器及一个满足用户验证要求的硬件安全密钥。内嵌环境提供打开系统浏览器入口；认证器缺失显示可行替代，不降低 userVerification。

区分用户取消、设备不支持、服务器不可达与明确验证失败。某些浏览器异常可能不能精确区分“用户取消”和“未找到凭证”，UI 应使用不超出可观测信息的表述，不假装读取到了系统内部原因。

按钮需键盘可达，焦点从系统弹窗返回后落在可理解位置；状态变化可由读屏感知；复制诊断只包含脱敏编号。首次操作 300 毫秒内反馈，不以无限 spinner 隐藏失败。

<a id="hosted-independent-request-recovery"></a>
### 12.5 独立入口的原件保管与恢复消费
Trace refs: O7-REQ-32e47f2a-2da3-4ca6-aaf0-ef522be4b898；接 [同身份正常通路](#hosted-independent-continuation)。本 profile 的基本 Viewer 与原生客户端分别消费既有原件，不把登录 receipt、join attempt、世界 action 或 executor correlation 合并为一种成功凭证。

| 原件及持有者 | 便利停止后的合法消费者与边界 |
| --- | --- |
| 玩家浏览器中的同 tab capsule 与 non-extractable AES key | 免费基础 Viewer 在原 origin 按 §12.2 先 `/session`、原 join/控制和精确 scope 核对，再恢复原请求。RP 相同不使另一 origin 能读取此存储；跨 tab、跨设备或 native 不得自动搬运、解密或补签。原退出/账号切换清理规则保持，材料已丢失时不假定原请求未发生。 |
| 玩家设备上的受保护 SDK operation cache/outbox | 本 profile 选择在玩家设备运行的原客户端及其既有受保护 operation cache；该客户端按原发送前规则持久保存正文、签名、nonce 与 correlation。附加页面/连接协助结束后，仍由这个原消费者以原用途密钥和当前授权读取自己的原件，不通过 owner 身份自动解密另一 executor 的 outbox。便利服务内的引用/摘要不替代该本地原件，窗口届满不清除 unknown 原件。 |
| 原世界 authority 的请求、receipt、私有正文与历史 | 当前获权主体沿各原结果接口读取；执行方已停止但仍获独立读权时可核原结果，owner 查询旧 executor 仍须原 signer/历史 binding 和当前 owner/fence。便利方不自动向 owner 解密旧 executor 私有 outbox，也不以新登录生成历史正文。 |

恢复顺序为当前认证与读权、可用原件及其原 scope、原请求查询、匹配的权威结果，之后才按当前条件继续新的合法意图。浏览器 gameplay 使用原协商 lookup，native 使用原 payload/correlation；仅原领域允许的精确重放可重送原字节，不能统一重试所有动作。由远程托管 executor 独占原件、或没有上述用户侧存储及原合法消费者的组合，不在本次 profile 接收范围；其已接受的历史服务/执行义务仍归原责任方，不因该排除缩减。任何另行采用的交接须由原 authority 设计并验证，本文不以未来“须有”代替交付、不虚构通用导出包。具体判定见 [HI04/HI05](../../testing/manual/hosted-passkey-account.manual.md#hosted-independent-continuation-validation) 与 [AI03–AI05](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-independent-entry-validation)。

<a id="migration"></a>
## 13. 旧账号存储、旧会话与兼容回退
### 13.1 账号权威与数据保留
已经存在于 v2 的账号、凭证、玩家映射和存储备份继续沿用既有保护。保留旧账号文件及其备份。存储故障应在原身份权威的恢复边界处理。
### 13.2 启动拒绝条件
Identity v1 旧 JSON 账本导入参数（`OASIS7_HOSTED_IDENTITY_LEGACY_SNAPSHOT`、`OASIS7_HOSTED_IDENTITY_LEGACY_WRITERS_FENCED`、`OASIS7_HOSTED_ACCOUNT_STORE_PATH` 与 `.oasis7-hosted-account-store.json` 围栏）及 P0 拒启开关 `OASIS7_HOSTED_NATIVE_KEY_ENABLED` 已随迁移完成下线；当配置了 Identity v2 参数时无需显式设置 `OASIS7_HOSTED_IDENTITY_V2_ENABLED=1` 即默认启用 v2，显式置 `0`/`false` 时若已存在 v2 SQLite 或 Tablestore 表仍拒绝降级启动。
### 13.3 旧浏览器会话
现有浏览器恢复材料缺少本设计完整的 credential/session 派生关系。[R5](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7_viewer/software_safe_src/viewer_hosted_auth_state_module.js) 不能拿一份旧 release_token 直接换成具有凭证管理能力的账号 session。

受控切换时要求旧浏览器用已有邮箱重新认证；页面显示“登录方式升级，请重新登录”，保留非秘密目标世界和原请求引用。既有 runtime 会话必须在切换边界结束或按受限兼容方案取得可验证派生信息，不能以无限 legacy-grace 绕过 60 秒撤销承诺。

trusted-local bootstrap 与本地 QA test-login 保持原部署边界，不通过它们迁移为正式 hosted 玩家账号。迁移过程不将 host/node key 注入浏览器。
### 13.4 回退矩阵
| 发布状态 | 安全回退 | 禁止操作 |
| --- | --- | --- |
| v2 尚未开放写入 | 核对已配置的 v2 存储和旧数据来源，保留旧文件及备份 | 启动失败后直接覆盖原数据或将其替换为空库 |
| 已有 v2 凭证和新账号 | 保留 v2 IdentityService；可回退 Viewer 非关键界面或关闭新注册 | 回到 email-only 身份服务，要求纯公钥用户补邮箱 |
| 邮件服务故障 | 关闭 email capabilities，维持 Passkey 登录和备用凭证恢复 | 公钥认证也初始化失败，或放松 OTP 校验 |
| 某类认证器存在安全缺陷 | 有意暂停受影响 credential class，说明恢复方案，按策略撤销派生会话 | 把有损安全阻断称为无损降级 |
| 身份数据库可能回滚 | 隔离恢复实例，完成账本/撤销对账并提升外部灾备 epoch 后放行 | 从旧快照上线，复活已撤销 key 或旧恢复申请 |
### 13.5 灾备恢复与防止撤销复活
事务持久化保护进程崩溃，不等于陈旧备份回滚安全。身份库灾备恢复时必须进入 maintenance fence；从独立保留的安全审计/备份增量重建撤销和恢复终态。恢复部署使用新的 `identity_instance_epoch` 或等价外部版本屏障，令所有旧 session/grant/未决挑战失效，客户端重新认证。

外部版本屏障只能防旧 session/grant 被重新接受，**不能单独证明旧 credential 没有被撤销**。如果无法补齐撤销/恢复历史，不得自动重新开放这些账号的旧公钥登录；保持受限状态并走可验证处置。不能因为拿到一份可读快照就宣称账号控制权已经恢复正确。

RP ID 变更是另一个账号可访问性迁移，不由数据库备份恢复解决。已生成 Passkey 的旧 RP 服务必须在迁移期间保留有效入口；跨 RP 迁移另行建立用户再次验证与新凭证绑定路径。

<a id="deployment"></a>
<a id="machine-registration"></a>
<a id="imported-key-web"></a>
<a id="native"></a>
<a id="operations"></a>
## 14–16. 部署安全基线、原生本地密钥备份与运行故障（分册）

原第 14–16 节（部署/配置安全基线、P1 原生本地密钥与机器注册、限流与运行故障）已按 #6507 拆分至同目录分册 [`hosted-public-join-key-based-onboarding-ops-and-native.md`](hosted-public-join-key-based-onboarding-ops-and-native.md)，不改变既有安全与验收边界。

## 17. 验收追踪、测试层级与安全反例
### 17.1 PRD → 系统设计 → 验收
下表保留配对 PRD 的全部需求 ID，不发明已存在的 Issue、CI 结果或已实施测试函数。
| PRD-ID | 本设计主要承接 | 对应 AC | 必须证明的系统结果 |
| --- | --- | --- | --- |
| PRD-KEYAUTH-001 | [§6](#webauthn)、[§7.5](#local-identity-protocol)、[§12](#viewer-trial)、[§14](#deployment) | AC-01、AC-16、AC-17、AC-18 | 无邮箱、无系统弹窗开始游戏，保护时验证真实通行密钥能力 |
| PRD-KEYAUTH-002 | [§4](#model)、[§7](#auth-flows)、[§13](#migration) | AC-02、AC-17 | 退出/刷新/换设备后同账号和原 player；登录失败不开户 |
| PRD-KEYAUTH-003 | [§5](#storage)、[§8](#credential-management)、[§10](#world-sessions) | AC-03、AC-04、AC-05、AC-18 | 多凭证唯一绑定、保留 key 证明、原子撤销与最后凭证保护 |
| PRD-KEYAUTH-004 | [§7.3](#auth-flows)、[§8](#credential-management)、[§13](#migration) | AC-06、AC-07 | 旧邮箱升级不换号、邮箱可选、既有 key 账号不走首次升级旁路 |
| PRD-KEYAUTH-005 | [§10](#world-sessions)、[§12](#viewer) | AC-04、AC-08 | 多账号 session 与单世界控制独立；退出不误删同步 Passkey |
| PRD-KEYAUTH-006 | [§9](#recovery)、[§5](#storage) | AC-05、AC-07、AC-09 | 备用 key、邮箱成熟/等待/批准/取消、最终证明、原子替换 |
| PRD-KEYAUTH-007 | [§10.3](#world-sessions)、[§16.1](#operations) | AC-10 | 资格/slot/额度独立，邀请原子消费与重复请求安全 |
| PRD-KEYAUTH-008 | [§1](#scope)、[§3](#architecture)、[§10.5](#world-sessions) | AC-11 | 所有新认证/恢复方式均不能开放资产和 operator 权限 |
| PRD-KEYAUTH-009 | [§7](#auth-flows)、[§11](#api)、[§12](#viewer) | AC-12、AC-17 | 取消、超时、未知结果、重试、跨标签页正确反馈 |
| PRD-KEYAUTH-010 | [§5](#storage)、[§13](#migration)、[§14](#deployment) | AC-13、AC-16、AC-18 | 验证两后端及旧存储拒绝，关闭注册不关闭登录，回退不遗弃新账号 |
| PRD-KEYAUTH-011 | [§15](#native) | AC-14 | 原生 key 受保护生成、签名、备份/导入、篡改拒绝；仅 P1 |
| PRD-KEYAUTH-012 | [§6](#webauthn)、[§11](#api)、[§16](#operations) | AC-11、AC-15 | 跨域/跨用途拒绝、隐私最小化、日志不能重放认证 |
### 17.2 NFR 承接
| NFR | 系统设计和判定 |
| --- | --- |
| NFR-01 | §16.3 两后端真实负载，保留 PRD 的样本量、5 次/秒与 P95/错误率目标 |
| NFR-02 | §12 用户点击 300ms 内反馈；不以服务端计时替代 UI 反馈证据 |
| NFR-03 | §10.6 30 秒新鲜度 + 5 秒时钟 + 5 秒检查余量；端到端必须 ≤60 秒 |
| NFR-04 | §6 challenge 32 字节、120 秒、5 次错误、持久原子消费 |
| NFR-05 | §16.1 来源/部署挑战配额、来源/环境新账号配额与独立登录预算 |
| NFR-06 | §5 原子事务；至少 20 路竞争同凭证、同尝试、同邀请 |
| NFR-07 | §12.4 真实平台/浏览器/硬件密钥矩阵，记录发布时版本 |
| NFR-08 | §12 键盘、读屏、非指纹验证和受限环境替代入口 |
| NFR-09 | §12.3、§16.2 网络/日志/错误报告检查；P1 加本地导入导出 |
| NFR-10 | §5.4、§13.5 重启、提交未知与灾备边界；不丢已提交映射 |
| NFR-11 | §14 capabilities、分通道开关，无 SMTP 和关闭注册分别验证 |
| NFR-12 | §4、§13 稳定 ID、类型联合体、schema/旧邮箱迁移和新方式扩展 |
### 17.3 Required：可重复的单元/契约/集成测试
本机身份须用浏览器与服务端共同的签名样本核对编码和作用域，覆盖来源、域、用途、候选与上下文不匹配、挑战超时、同公钥并发、未知提交、撤销及关闭注册后的回访。分别验证本地写入失败、首次绑定取消与竞态、同一权益重复领取、接管回执丢失及已撤销委托拒绝。确认旧账号不进入首次绑定路径。分别模拟登记请求未到达、响应丢失、核对回执遗失和代次回收。覆盖旧登记先提交、核对先提交、新挑战先创建三种顺序，以及已撤销、冻结、跨域和注册关闭时的结果。

所有固定时间参数通过注入 Clock 测试，不让 CI 实等 24 小时或 7 天。目标测试组如下，名称仅为分组建议：
| 测试组 | 正向与必须覆盖的反例 |
| --- | --- |
| `ceremony_contract` | 正确注册/登录；用途错误、origin/RP 错误、UV 缺失、过期、5 次耗尽、重启后重放 |
| `store_contract` | SQLite、Tablestore 同一测试语义；条件创建、版本冲突、唯一 lookup、失败不发布内存新状态 |
| `commit_ambiguity` | 持久提交前/中/后崩溃；COMMIT 已成功但响应丢失；结果未知不制造第二账号/session |
| `credential_binding` | 20 路同 credential 竞争；同 ID 异公钥；已有账号被提交新公钥；错误 userHandle；上限 10 |
| `last_credential_race` | 两把 key 被两个并发请求分别删除；proof key 同时撤销；必须至少一个操作拒绝 |
| `email_compatibility` | 纯邮箱旧账号首次升级；`has_ever_public_key=true` 且 active 为 0 时不能绕路；邮箱冲突无错误合并 |
| `freeze_integrity` | frozen 账号收到正确 OTP/Passkey 仍不能自动写 active；状态只由授权解冻流程更改 |
| `recovery_state_machine` | 不满成熟期/等待期；预登记不能登录；批准后换 candidate；过期、邮箱更换、同时取消/完成 |
| `recovery_atomicity` | 新 key 生效、旧 key 撤销、epoch 和 receipt 必须同提交；无法产生双活或全丢中间态 |
| `session_lineage` | 一把同步 Passkey 两个 session；登出一个不删凭证；撤销凭证后派生 session 全部失效 |
| `runtime_revocation` | 已打开 WS、漏推、短期授权过期、陈旧缓存续期、跨节点切换、旧 release 请求均受阻 |
| `join_idempotency` | 账号成功但 world_full；邀请兑换后 RPC 丢失；控制接管失败不预先踢掉旧控制者 |
| `authority_separation` | email / Passkey / recovered session 不能覆盖资产、高风险 prompt、node/governance 门禁 |
| `web_request_security` | 登录 CSRF、action CSRF、伪造转发 IP、越权 ID、过大/畸形响应、跨环境 grant |
| 旧账号存储拒绝 | 旧导入配置拒绝，旧文件字节保持，现有 v2 存储仍阻止旧 writer 回退 |
| `feature_isolation` | 关闭新注册仍能登录；无 SMTP 仍能 Passkey；test-login 不可经公网访问 |
现有 Tablestore 实现的部分代码被 `#[cfg(not(test))]` 包围。[R2](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_store_backend.rs) 新测试结构必须让真实 adapter 可由集成 harness 编译和调用，不能以所有测试都走 file/fake 证明云端事务正确。外部存储调用放在隔离集成环境，并只使用测试凭据。
### 17.4 Full：真实环境与用户体验证据
桌面与窄屏在中英文下使用全新浏览器配置，从开始游戏到实际生产和绑定，核对同机重启及异机登录后的同一玩家、机器人、工厂、权属、里程碑与原请求。区别仅恢复账号、获准接管、首产物已结算和真实模型执行。单独验证原设备不在线时的有效预授权接续，以及无授权、真实渲染失败、存储不可用和无模型手动路径。不得以模拟截图、账号登录或单端回执代签。

真实 Safari/Chrome/Edge 与手机浏览器完成创建、登录、取消、第二凭证、跨设备、撤销、恢复及清除 cookie 后返回。虚拟认证器用于自动化回归，不替代系统凭证管理器同步、硬件 PIN、设备丢失和内嵌浏览器证据。

执行 PRD 的至少 20 名首次用户观察，报告无协助 60 秒内到达账号创建结果的比例，目标至少 80%；如实保留取消、受限环境、系统交互等样本。注册完成和 world 排队分开计时。

两存储后端分别进行 5 次/秒的性能验收、提交响应丢失故障注入、关闭 SMTP、暂停注册、重启、恢复旧快照的安全演练。多实例 Tablestore 验证全局计数与一次消费；SQLite 不以多机副本测试冒充共享存储。
### 17.5 证明范围与完成定义
P0 放量必须同时满足全部 P0 AC、NFR 安全不变量、真实支持矩阵、旧账号存储拒绝、关闭注册仍可登录及恢复演练。P1 的 AC-14 尚未实现不阻断 P0，受保护客户端生成及加密备份必须保持关闭；`import_only` 仅按 §15.2.1 开放会话内导入。

测试报告须绑定候选提交、构建、模式 `viewer`、hosted deployment、存储后端、RP/环境、浏览器/认证器版本和证据窗口。文档链接、单元测试通过、虚拟认证器成功都不能证明生产 custody、多节点最终性或真人持续回访成立。

本候选已运行身份契约、签名世界授权、loopback Tablestore 协议和 Chromium 虚拟认证器回归；这些证据不替代真实 SMTP/Tablestore、真实设备支持矩阵、性能及首次用户验收。新注册默认关闭，完整 P0 放量仍以本节验收为门禁。

<a id="machine-registration-validation"></a>
### 17.6 机器身份前置回归
`hosted_identity::machine_registration` 覆盖双开关、独立存储连接的公钥竞争、原回执重放/重启、提交前关闭注册、错 owner/服务域/用途/期限、公钥冲突、HTTP Origin/CSRF 和失败/取消后清理不解除原 operation。现有 native-key 撤销、冻结和会话派生测试继续适用，机器注册不另建凭据权限类别。原生注册回执不包含会话，重新签发登录仍须独立用途的有效证明。

`oasis7_game_client_identity::identity_client` 覆盖固定服务信任、逐字段挑战重算、加密身份重开/错误密码/拒绝覆盖、原件跨服务隔离、丢提交回包后重启的精确重放，以及无秘密的历史状态。CLI 集成测试验证真实 executable 使用私有 stdin 初始化并重开身份、重复初始化拒绝和本地状态查询；这些离线测试不访问注册服务。密码 envelope 和文件权限/无链接/认证篡改的共用回归分别由 `oasis7_secure_envelope` 与 `oasis7_client_storage` 承担。

这些是普通身份/协议测试，不代签生产启用、真实部署、游戏成果或两 Runtime 冷入场。完整入口仍按[冷入场场景](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cold-entry)及[独立试玩](../../testing/manual/agent-runtime-self-playtest.manual.md#st-02)验收，缺少前置时记录 blocked/not_run。

<a id="delivery"></a>
## 18. 代码落点、交付顺序与设计交接
### 18.1 代码落点
表中“现有”路径已在基线或本次输入中核对；“建议新增”是待实施结构，不是仓库现存文件的声明。
| 位置 | 类型 | 改造 |
| --- | --- | --- |
| `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/email.rs` | 现有 | v2 通过 EmailAdapter 完成邮箱验证并建立账号会话。已移除旧邮箱登录和回环诊断入口 |
| `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/store.rs` | 现有 | IdentityStore 使用 SQLite 或 Tablestore 持久化 v2 身份。启动时拒绝旧账号文件，不导入旧格式 |
| `.../hosted_player_session.rs` | 现有 | 账号 session 与控制 lease 关联，重排接管顺序，旧 release 绑定 epoch |
| `crates/oasis7_runtime_host/src/viewer/runtime_live/session_policy.rs` | 现有 | 保留单控制 key/epoch；增加身份上下文版本和短期新鲜度校验 |
| `crates/oasis7_viewer/software_safe_src/viewer_hosted_auth_state_module.js` | 现有 | 新 cookie 登录态、旧私钥/敏感恢复材料清理、正交状态投影 |
| `.../viewer_hosted_login_state_module.js`、`.../viewer_hosted_login_registration_bridge.js` | 输入中已核对的既有模块 | 注册/登录/准入分别反馈，不让旧 promise 或重试换号 |
| `hosted_identity/{model,service,webauthn,email,policy,recovery,store,session,audit}.rs` | 建议新增模块组 | 模块化封装；是否提取为库模块由编译边界决定，不新建独立部署服务 |
| `hosted_identity/store.rs`、`hosted_identity/store/tablestore.rs` | 已有 | 统一事务合同、SQLite 和 Tablestore |
| Viewer Passkey adapter / 安全中心模块 | 建议新增 | 标准编码转换、capabilities、凭证/会话/恢复 UI；不复制服务端权限判断 |
| identity schema migration / 契约测试 / 真实环境 smoke | 建议新增验证入口 | 明确候选与后端；不能伪装为已经存在的测试脚本 |
`hosted_access` 公共路由白名单、registration grant 结构/验签入口以及恢复令牌处理也须按调用链同步更新。路径级具体函数与 feature 编译组合在实施时确定，不能只修改文档列出的几个文件而漏掉绕行入口。
### 18.2 交付顺序
本机身份先交付持久化与服务端登记，再接入首次保护和正式首局。原玩家查询、授权接续、准入、故障处理和兼容验证完成后切换默认入口。原生 P1 独立交付。

**第一段：身份基础与事务。** 建立模型、统一 store contract、两后端事务及旧存储拒绝；修正冻结状态，加入 challenge 一次消费和 receipt。功能开关关闭，旧账户读取保持受控。

**第二段：注册与会话。** 接入 WebAuthn、邮箱兼容、HttpOnly 账号 session、正交 UI；增加无 SMTP 路径。身份与 world 准入拆开，完成多设备账号登录但单世界控制的适配。

**第三段：安全闭环。** 凭证管理、邮箱绑定、预登记恢复、最后凭证保护、完整 runtime 撤销链和限流；旧会话升级与安全回退同步实现，不能作为“未来优化”。

**第四段：证据与开放。** 两后端集成、真实设备、用户观察、存储拒绝与回退演练通过后，才开启公开注册。保持文档目标、实现状态和公开 claims 分开。

这是减少无意义 PR 分裂的组织建议，不意味着大型改造可跳过评审或在安全链未闭合时部分上线。若 Tablestore 事务 SDK 适配必须独立上游提交，可作为依赖交付，但不能用不原子的临时后端替代 P0 安全结果。
### 18.3 P0 采用后的产品与系统边界
| 澄清项 | 必须同步的语义 | 是否改变核心产品方向 |
| --- | --- | --- |
| 账号 session 与 world device session | 多设备登录不等于多端同时控制；控制接管须明确确认 | 否，落实现有 runtime 边界，需进入 UI 流程 |
| 恢复候选预登记 | 申请审批绑定具体候选 key；等待结束才激活并再次证明持有 | 否，细化恢复步骤，不能留空目标 |
| file v2 存储 | 本地存储仍是 file 部署方式，但数据从 JSON 显式迁入 SQLite | 否，属于系统选型；部署/备份文档必须更新 |
| 旧浏览器认证 | 无完整派生关系的旧 release_token 不自动换成账号管理权限；切换可要求重登 | 否，不丢身份，但不是“全程免操作”升级 |
| 邮箱成熟时间缺失 | 不伪造历史 bound_at；恢复资格从可信时间起算 | 否，不影响旧邮箱普通登录 |
| 新鲜 action、默认 session TTL、恢复频率 | 本文新增的技术默认值需在配置与用户提示中一致 | 是具体参数补充，不应被误当作现有产品实测或既有正式值 |
托管身份 PRD 的 SC-1 / AC-2 和“玩家接入与发行”根产品已采用 P0 的网页推荐 Passkey、邮箱可选与多凭证账号接入合同；本节明确其产品与系统分工，不将 P1 原生密钥升级为已发布能力。资产/custody 原有边界、受控技术预览的公开阶段及 §18.4 尚待验证条件继续保留。
### 18.4 尚待实施验证的明确条件
P0 代码候选已有 SQLite 事务、标准 WebAuthn、可选邮箱与恢复、v2 账号/世界会话接口及受控预览适配；这不等于已完成全部 P0 放量条件。以下是仍需实施或取得真实证据的门禁，不要求用户重新作已讨论过的产品选择：

- Tablestore 目标实例/新表确实支持本地事务，Rust SDK 适配可编译并真实提交/回滚；否则该 backend 不得开放 v2 写入。
- 当前适配固定 `webauthn-rs-core 0.5.5`，配对状态要求 resident/UV、无 attachment 强制、attestation none；虚拟认证器证明不能替代真实浏览器/硬件支持矩阵或系统同步恢复验证。
- 稳定正式 RP/origin、身份服务 namespace、旧 player 作用域、真实部署 secrets 由现有配置和部署 owner 落实；本文不杜撰域名或读取私密配置。
- 30 秒新鲜度检查必须覆盖所有 hosted 新操作和 refresh 路径；未覆盖的旁路是 P0 缺陷，不是文档免责项。
- 默认世界准入仍安全拒绝；`open_preview` 不实现正式邀请兑换/资格 authority。真实世界进入、控制接管、失效传播与完整玩家首会话不得由本地身份测试代签。
- 两后端 P95、20 名用户观察、恢复通知及灾备演练有真实证据；设计目标本身不能替代这些结果。

<a id="references"></a>
## 19. 依据、版本与设计决策性质
所有产品参数以配对 PRD 为基础；本文新增选型、接口、表结构、30 秒新鲜度、SQLite 和预登记恢复等是**设计决策**，不是对当前代码能力的描述。外部标准用于核验机制边界，不代表项目已通过相应标准认证。
### 19.1 仓库与产品依据
| 标识 | 来源及核对范围 | 支持内容 |
| --- | --- | --- |
| P | 同目录配对 PRD v1.0，以同一 Git / PR 版本为准 | 12 条需求、16 个 AC、12 个 NFR，以及邮箱恢复和 P1 范围 |
| [R1](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_identity.rs) | 固定提交的 `hosted_account_identity.rs`，初始化与 275–540 行登录完成路径 | email/SMTP、OTP 与玩家 issue 耦合 |
| [R2](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_account_store_backend.rs) | 固定提交的 `hosted_account_store_backend.rs`，账户结构及 165–470 行读写路径 | file/Tablestore 存储、状态 touch、同步 runtime 与测试编译边界 |
| [R3](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/bin/oasis7_game_launcher/hosted_player_session.rs) | 固定提交的 `hosted_player_session.rs`，1–255 与 360–640 行 | session 结构、lease TTL、一个 active token 和重发顺序 |
| [R4](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7/src/viewer/runtime_live/session_policy.rs) | 固定提交的 `runtime_live/session_policy.rs`，1–240 行 | 单 active key、rotation/revoke 与 session epoch |
| [R5](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/crates/oasis7_viewer/software_safe_src/viewer_hosted_auth_state_module.js) | 固定提交的 `viewer_hosted_auth_state_module.js`，读取/持久化方法 | 浏览器恢复材料及旧 privateKey 不恢复 |
| [R6](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/doc/product/player-entry-distribution/prd.md) | “玩家接入与发行”根产品文档 | 账号/会话恢复归属及与世界/Agent 权限的边界 |
| [R7](https://github.com/nil-studio/oasis7/blob/f69c8a666024fa564e52314965025b019fa42d4c/doc/p2p/blockchain/hosted-public-join-managed-identity-custody.design.md) | 托管身份与 custody 系统设计 | 四类身份、服务平面分离、尚未交付的 custody 目标 |
### 19.2 外部一手资料
| 标识 | 资料 | 本文使用范围 |
| --- | --- | --- |
| [W1](https://www.w3.org/TR/webauthn-3/) | W3C WebAuthn Level 3 | RP/来源、注册/认证、credential record、用户验证 |
| [W2](https://docs.rs/webauthn-rs/0.5.5/webauthn_rs/struct.Webauthn.html) | webauthn-rs 官方 API 文档 | 配对 state、Passkey / discoverable 接口、服务器保存状态要求 |
| [W3](https://docs.rs/crate/webauthn-rs/0.5.5/features) | webauthn-rs 官方 feature 文档 | feature 开关与版本核对，不代表已经加入项目依赖 |
| [W4](https://www.alibabacloud.com/help/en/tablestore/table-store-service/developer-reference/startlocaltransaction) | 阿里云 Tablestore 本地事务 API | 同分区原子性、新表能力、事务接口约束 |
| [W5](https://www.sqlite.org/wal.html) | SQLite 官方 WAL 文档 | 单机文件边界、WAL 备份和已公开修复注意事项 |
| [W6](https://www.sqlite.org/pragma.html#pragma_synchronous) | SQLite 官方 PRAGMA 文档 | 持久性和同步配置 |
| [W7](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html) | OWASP Session Management Cheat Sheet | cookie/session 安全原则 |
| [W8](https://cheatsheetseries.owasp.org/cheatsheets/Cross-Site_Request_Forgery_Prevention_Cheat_Sheet.html) | OWASP CSRF Prevention Cheat Sheet | Origin、CSRF token 与跨站请求约束 |
| [W9](https://www.rfc-editor.org/rfc/rfc9106.html) | RFC 9106 | Argon2id 密码派生背景；本文参数为设计建议 |
| [W10](https://doc.libsodium.org/secret-key_cryptography/aead/chacha20-poly1305/xchacha20-poly1305_construction) | libsodium XChaCha20-Poly1305 文档 | 认证加密与附加数据机制 |
