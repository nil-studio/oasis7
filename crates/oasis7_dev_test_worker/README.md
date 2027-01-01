# 开发测试账号 Workers 服务

本 crate 实现新的 `dev-test-accounts-v1` Worker/SQLite Durable Object 适配，承接 #5776、#5076 与[设计 §12.1](../../doc/p2p/blockchain/hosted-public-join-managed-identity-custody.design.md#dev-test-accounts-workers)。它不使用旧四角色 custody/TestSession，也不把业务转发给 native SDK 代理。身份／世界仍由固定 HTTPS authority 承担；签名、原件和工具预算由本服务持有。

## 构建与检查

安装固定 `worker-build 0.7.5` 以及 `wasm32-unknown-unknown` target；使用仓库固定 Rust 工具链和 Node 22+。在本目录执行 `./scripts/verify.sh`，依次运行 host 合同、Wasm Clippy、固定 npm lock 安装、真实 Wasm 打包、workerd/SQLite 回归和 Wrangler dry-run。打包产物在忽略的 `build/` 中。`npm test` 需要先构建，不能用空入口代替实际 Wasm 测试。

生产 Rust 模块同时接受 host 与 Wasm 类型检查；host 构建没有文件系统、native SDK 或 HTTP 服务 fallback。实际运行入口仍为 Worker/DO，host 单元测试只调用纯合同逻辑。

本地组件证据不代表真实 authority、Cloudflare 发布或真实外部 Agent 验收。云端业务部署与验收由 #5777 继续记录。

## 部署配置与资源

`wrangler.toml` 仅声明新应用 `oasis7-dev-test-5076` 和一个 SQLite DO namespace；使用 `workers.dev`，不创建自定义域、付费资源或日志收集，不修改账户已有 Worker。普通 fetch 入口只路由 `/mcp` 到单个 actor；业务在 DO 内执行。

必须先以私有、本地文件准备 `DEV_TEST_POLICY` binding，匹配实际发布 origin、固定 identity origin、当前合法账号／世界／Executor fence 及独立 service key。配置只引用 Secrets 名称，禁止把 cookie、私钥、模型认证、宿主路径写入该文件。`Resource` 的序列化摘要必须等于 grant 的 `executor_config_digest`；无匹配材料时服务拒绝启动业务。

每个 caller 使用独立 `DEV_TEST_*` Bearer Secret（32 字节小写 hex），每个 resource 使用独立材料 Secret JSON，字段仅为 `executor_seed` 和 `identity_cookie`。`DEV_TEST_STATE_KEK` 为独立随机 32 字节小写 hex 的 AES-GCM 包装密钥。材料应来自显式新建的隔离测试主体；不复用模型供应商认证。禁止把 Secrets 写入终端输出、Issue、PR、普通变量或测试归档。仅固定 public key、匿名引用和不可逆摘要可进入报告。

未配置、错误或缺失的 Secret、HTTPS 校验失败、身份或完整 fence 不一致均拒绝业务；不自动登录、换 key、重建世界或扩大权限。

Cloudflare 单个变量／Secret 上限为 5KB。双账号完整 fence 可能超出该值，不能只依据本地 60KiB 配置上限上传单个 Secret。可信 operator 使用 `operator_policy <公共policy文件> --bindings` 生成可合并到 `wrangler secret bulk` 输入的公共配置绑定映射：小配置仍使用 `DEV_TEST_POLICY`；较大配置使用 `DEV_TEST_POLICY_MANIFEST` 和最多16个 `DEV_TEST_POLICY_PART_01`～`_16`，每片最多4096 UTF-8字节，总计最多60KiB。manifest固定版本1、片数及完整文本BLAKE3，Worker完整重组、验摘要后才解析和使用配置。缺片、损坏、混合单片和manifest均拒绝，不回退。输出中的null用于在同一次bulk更新中删除旧表示／旧片；不要过滤这些null或单独覆盖某片。先部署支持分片的代码，再提交绑定更新；核对材料、凭据、历史残留与配置合计不超过Free的64个变量。原始配置输出与现有单片调用保持兼容；分片不轮换服务授权、不清零账本，也不改变会话合同。

## 持久化与恢复边界

DO 中的 policy tombstone、初始化锚和每个 grant/caller 的账本通过同步 SQLite CAS 更新。业务准入和额度必须落账后才发 native 请求。metadata 不消耗业务额度，close 按合同不扣额；失败／未知请求不返还已经保留的额度。

业务原件使用独立 KEK 加密，AAD 绑定完整 resource scope、kind 和原操作 ID；先持久化再发送。重放及查询只读取原 Context/Move，不重新签名或再次提交。响应丢失、缓存丢失、损坏、错误 KEK、缺 marker、scope 冲突均保留 unknown，不能当作未开始。

平台休眠或同授权实例替换从 SQLite 恢复尚未关闭的不可变 session，仍按当前身份、完整 grant 绑定与期限重验；缺失／损坏不补建，关闭使用永久墓碑。逻辑服务重启或备份恢复必须轮换 service_grant_id，旧 session 失效；账本和原件保留。策略 generation 不可回退，同版本不能改变授权合同；删除再添加 grant 必须提升 authorization version。正式恢复必须发布更高 generation、全新 `service_grant_id` 和显式更高版本授权，原 grant 永久退休。需要查历史时显式配置 `history_grants`；只有已退休且同 caller、同完整 scope 的原件可供 query-only lookup，不能借历史 Context 新发 Move。不得回滚 native world/key/binding 或将旧 SQL 备份当作当前权限。

目前没有向模型公开的管理、导出、清空或恢复路由。备份、恢复和 Secret 轮换必须由可信 operator 离线准备并独立核对；没有真实云端恢复结果前不能声称已验证完整恢复。

## 有限验收

先固定源码、构建、公开 origin、authority trust、账号 A/B、完整 fence、到期时间、有限 max_calls、允许坐标及每一步操作 ID。外部 Agent 仅接收受限 MCP 工具和正式游戏 Skill；connector 保管 Bearer。独立核对 canonical 原操作结果及实际世界效果，不以 HTTP 200、accepted 或 fixture 替代业务成功。对跨响应丢失／重启的同原件恢复、错误 scope、异正文、过期／停用／关闭及余额连续性分别保留证据。

## 受信本地材料交接

隔离账号已通过正式 SDK 完成登录与合法 Executor 绑定后，可用 `cargo run -p oasis7_client_storage --example dev_test_worker_material --locked -- --identity-config <私有配置> --login-operation <原登录ID> --executor-directory <原vault> --unlock-file <私有unlock> --expected-account <已核账号> --expected-executor <已核fence公钥> --output <新私有文件>` 生成一次性材料文件。该 operator 工具只读原 SDK vault／session，核对账号、Executor 与独立 identity key，不生成／替换 key，不发网络请求；结果仅写新建0600文件，拒绝覆盖、symlink、FIFO／设备、宽权限或错误 scope，不打印秘密。

材料文件须由可信 operator 直接导入指定 Worker Secret，不能经过模型消息、普通配置或日志。导入后按运行终点保留或清理私有交接文件；Worker 仍须在线重验账号／权限与完整 fence，离线导出不代表当前可用。它不属于 Worker 的生产依赖或模型工具入口，也不提供备份恢复或权限重授权能力。

## 明确传输别名

`Resource.endpoint` 固定实际 HTTPS 传输目的地；可选 `identity_audience` 仅指定既有身份 authority 的 Origin，省略时等于 endpoint。显式别名也纳入资源摘要与 grant pin，不能由工具参数指定；原 world、RP、身份 scope、服务公钥和完整 fence 不变。别名必须由可信 operator 验证，不能用它绕过 TLS 或重绑已有 SDK 配置。

`cargo run -p oasis7_dev_test_worker --example operator_policy --locked -- <公共policy文件>` 只接受不超过60KiB的普通文件，完成闭合配置验证后补齐空的 resource pin；已有错误 pin 会被拒绝。该离线工具无网络或 Secret 导出能力，不属于 MCP 入口。


## 独立通用账号服务

`POST /accounts/mcp` 使用标准 MCP 初始化、发现与 `account_service_call`。它与旧 `/mcp` 游戏工具采用不同 DO actor 名称；不需要任何 `DEV_TEST_*` 绑定、本机进程、游戏配置或外部身份后端。工具仅允许 `accounts`、`open`、`describe`、`close`，没有游戏动作、秘密读取或远程管理方法。

可信管理员通过版本化 Secrets 发布 `ACCOUNT_SERVICE_POLICY`（完整 JSON 不超过5120 UTF-8字节）和引用的 Secrets。示例仅含公开引用：

```json
{"version":1,"generation":1,"service_id":"example-run","origin":"https://YOUR-WORKER.workers.dev","expires_at_unix":2000000000,"max_calls":100,"credentials":[{"caller_id":"consumer","token_secret":"ACCOUNT_SERVICE_CONSUMER_TOKEN","expires_at_unix":2000000000,"revoked":false}],"accounts":{"A":{"alias":"Development account","account_id":"account-A","provider":"example","environment":"test","credential_secret":"ACCOUNT_SERVICE_A_CREDENTIAL_V1","credential_version":1,"disabled":false}},"grants":[{"grant_ref":"consumer-A","caller_id":"consumer","account_ref":"A","authorization_version":1,"expires_at_unix":2000000000,"enabled":true}]}
```

示例时间仅用于展示结构，实际测试须提供短期有限期限。consumer token 是独立随机的64位小写十六进制 Secret；账号 credential 是独立的非空 Secret（不超过5120字节），不能把 policy 或消费者 token 当作账号 credential。服务核对 Secret 存在性并保管引用，不验证凭据能否登录第三方服务。公开账号字段不得放入密码、Cookie或私密目标。原始凭据、Secret名称和token不进入工具回复。

工具调用示例：

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"account_service_call","arguments":{"method":"accounts"}}}
```

从目录选择 grant_ref 后，用 `open` 携带绝对 Unix 秒 `expires_at_unix`（不超过服务、调用者及 grant 的最早到期时间），保留 session_ref；`describe` 和 `close` 携带 session_ref。每个成功 accounts/open/describe 调用扣同 service/caller 的一次额度，结果 `value.usage` 返回累计用量和上限。拒绝不扣额；close不扣额，额度耗尽时仍能关闭。服务不设置全局“当前账号”，并行会话各自固定账号。

别名变化、新增账号及普通 Worker 实例替换保留既有会话及累计用量。轮换账号 credential Secret 引用/版本、改变provider/environment、停用账号/授权或改变调用者凭据时，提高受影响 grant 的 authorization_version；旧会话随安全合同变化拒绝，不能用旧版本恢复移除的grant。每次配置更新提高generation，同 generation 不同正文及generation回退拒绝。同service_id不得提高max_calls或延长期限；新的显式有限授权使用新service_id，旧ID退休且不能重用，历史计数不删除。策略的可信高水位先持久化，即使所有消费者已被撤销，也不能通过之后回退配置复活旧授权。

边界：每份policy最多16个调用者、32个账号、64个grant；DO保留最多64个会话引用、128个grant高水位和128个累计用量条目、32个退休service ID，完整状态不超过64KiB。容量不足或持久记录缺失/损坏拒绝，不静默清零或淘汰安全记录。当前不提供管理后台、明文凭据导出、第三方登录自动续期或平台备份回滚API；这些不由目录/会话验收代签。可信管理员做备份恢复时先发布新的service_id和有限授权，旧授权退休。

验证：`cargo test -p oasis7_dev_test_worker --lib --locked`；构建实际Wasm后 `node --test tests/account-service.test.mjs` 验证没有任何游戏绑定、outbound调用为0，以及账号切换、授权隔离、轮换、停用、额度与SQLite实例重建。实际Cloudflare部署和版本替换单独记录，不用Miniflare代签云端。


### 策略发布与生效核对

仅适用于未退役站点。已退役资源禁止重新发布策略和业务版本。

Cloudflare活跃DO默认可能延迟采用新版本300秒；实测普通 `secret bulk` 成功后的下一次请求仍读到旧别名。本应用把普通部署的DO更新策略设为immediate。策略/凭据更新使用以下两步（在包目录运行，Secret文件仅可信运营者可读）：

```sh
node node_modules/wrangler/bin/wrangler.js versions secret bulk /PRIVATE/PATH/bindings.json
node node_modules/wrangler/bin/wrangler.js versions deploy CREATED_VERSION_ID@100% --yes --durable-objects-code-update-mode immediate
```

版本ID取第一步真实返回值，不能复用旧版本或输出秘密文件内容。普通 `wrangler secret bulk` 走独立API且不携带DO策略，不能作为停用/轮换已完成的证明。发布后回读业务响应中的 `value.policy_generation`、原session及累计用量，再判断新策略生效；保留旧版本传播期间的失败记录。立即更新可能中断在途请求，消费者按未知结果处理，不以重置存储或重发游戏动作恢复。

<a id="统一只读账号后台独立部署"></a>
## 统一账号后台（独立部署）

本节对应 [#11149 的多环境设计](../../doc/p2p/blockchain/hosted-public-join-managed-identity-custody.design.md#account-service-multi-environment)。
默认部署不启用此入口。以下域名和环境均为示例，没有发布到正式、测试或 B1 站点。

### 管理员如何使用

1. 在浏览器地址栏打开运营者提供的统一站点，例如 `https://admin.example.test/accounts/admin`，通过该站点的 Cloudflare Access 登录。
2. 列表只显示你有权限的环境。核对环境 ID、角色、状态和到期时间，点“查看目录”。没有授权时页面显示空列表，停用或过期时没有进入链接。
3. 在详情中核对环境和账号 ID。选择“切换环境”返回列表，或分别打开两个标签页。各页使用自己的 URL，例如 `/accounts/admin/environments/sandbox-one`。B1 只作显示名，实际 ID 为 `technical-preview-b1`。
4. 有维护权限时，展开“登记账号”。填写本环境唯一的账号引用（例如 `demo-01`）、账号 ID、别名、提供方和新凭据。先保存操作号，再核对弹窗中的环境和对象。正式环境还要手动输入 `production`。看到“已提交”后返回目录核对记录。登记不会自动发放消费权限。
5. 在“新增授权或缩短有效期”中填入新授权引用、运营者已配置的调用者 ID、账号引用和到期时间（Unix 秒）。期限不能超过调用者或服务的有效期。已有授权只能收缩，不能更换对象。永久撤销后需使用新引用重新授权。
6. 修改别名、轮换凭据、停用或启用账号都使用账号引用。轮换和停用会使旧会话失效。停用保留授权，重新启用后尚有效的授权可用于新会话。要彻底撤权，请单独执行“永久撤销授权”。
7. 超时、断线或看到“结果待核对”时不要重复提交。回原环境点“核对原操作回执”，或在详情页输入操作号查询。只能核对自己的操作，查不到不能证明失败。提交被拒绝（409）时先按号核对，再从最新目录取表单，避免重放旧请求。
8. 有独立导出权限时点击“导出非秘密清单”，核对下载文件中的 `environment`。清单含当前站点的目录和授权，没有凭据，不能作为恢复备份。请妥善保管。

未退役的单站继续使用原地址。退役后旧链接失效，向运营者取得新地址，重新登录、登记和授权。客户端改用新站的 `/accounts/mcp` 和新凭据。浏览器离开页面时清空内容，历史恢复时重新请求权限。核对结果请使用页面链接，避免刷新 POST 页面重发凭据。

遇到 401 时重新登录。403 时核对主体和访问来源，从地址栏重新打开入口。404 可能表示无权限或目标不存在，不能靠更换地址获取授权。503 时联系运营者核对绑定、配置版本、服务期限和目标账本。不要提交令牌、Cookie 或完整响应给工单。

### 平台管理员如何新增和启停环境

在统一站点登录后，点“环境管理”。只有平台环境管理员能看到此链接。账号目录为空时仍可管理已授权环境。只有目录权限的管理员应联系运营者申请平台权限。平台管理员也不能为自己添加目录权限。

1. **新增**。在 `/accounts/admin/environments` 选择一个标为“可新增”的环境 ID。核对身份来源，填写唯一的名称、每个调用者的调用上限和到期时间（UTC Unix 秒），点“新增环境”并核对弹窗中的 ID。系统只从已批准的空闲资源中分配站点。没有合适 ID 或容量时，请运营者准备资源。
2. **查看结果**。点“刷新环境状态”回到 `/accounts/admin/environments/{id}/lifecycle`，核对环境 ID、操作号和版本变化。新建成功显示“已启用”，初始版本从 0 变到 1。环境目录为空。有该环境维护权的管理员可回到“账号目录”登记账号。新建环境不创建游戏身份，不签发消费令牌。
3. **处理未决操作**。看到“准备中”“停用中”或“恢复中”时，用“核对原操作”查询同一笔回执。断线后从环境列表重新进入。不要刷新 POST、换资源或重复申请。长期未确认时，将环境 ID、操作号和提交时间交给运营者核查，原资源仍保留。停用中会阻断新的目录操作，直连消费仍可能可用。
4. **停用**。在环境详情输入完整环境 ID，点“停用环境”并再次确认。核对“已停用”和递增的版本。目录、用量和历史保留，原消费凭据、授权和会话失效。
5. **恢复**。输入原 ID，点“恢复管理”。确认版本再次递增，回到目录核对历史账号。原预算和期限不变。消费须由[运营者换发凭据](#运营者如何发放和换发消费凭据)并由目录维护者重新授权。已过期、额度受限或无可用日志容量时向运营者核对。

### 运营者如何准备隔离站点

[网关配置样例](wrangler.gateway.example.toml) 初始无公开路由。仅在获准的独立部署使用。各 Worker 独享自己的 SQLite DO 命名空间，仅管理目录时，网关绑定目标的 `AccountDirectory` 命名入口。沿用仓库锁定的构建工具，在本目录执行离线验证。

```sh
npm ci --ignore-scripts --no-audit --no-fund
./scripts/build.sh
npm test
npx --no-install wrangler deploy --config wrangler.gateway.example.toml --dry-run --outdir build/dry-gateway
```

可选 Chrome 回归使用仓库的 Playwright 和本机 OpenSSL。测试只在回环地址临时启动 HTTPS，退出后清理证书。先在 `../../scripts/ci-browser-tools` 按锁文件安装依赖，设置 `OASIS7_PLAYWRIGHT_CHROME_PATH` 为 Chrome 可执行文件绝对路径，再运行 `OASIS7_ACCOUNT_BROWSER_TEST=1 npm test`。这个测试在本机签发短期模拟身份并将浏览器请求送入 workerd，不验证真实 Access 登录。

| 位置 | 需配置的内容 |
|---|---|
| 两个隔离目标 | 各自使用 `build/environment_target.mjs`，保留原站点策略和已有账本。核对 `ACCOUNT_SERVICE_ENVIRONMENT` 与策略及目录环境一致。站点必须已经完成初始化且当前策略已生效 |
| 网关 | 使用 `build/account_gateway.mjs`。把样例中的 `service` 换为对应目标 Worker 名，保留命名入口和一致的绑定名。配置独立 Access 应用保护整个管理域名，先限制允许的登录主体，再接入 HTTPS 域名。保持预览地址和 workers.dev 关闭 |
| 身份 | 网关 Secret `ACCOUNT_GATEWAY_TRUST` 使用下方 JSON 结构。填入独立应用的发行方、受众、有效公钥和稳定主体。邮箱仅可作附加限制。环境成员表按同一主体 ID 授予 `reader` 或 `maintainer`。平台权限不会自动获得目录访问权 |
| 服务密钥 | 每个目标独立生成随机 32 字节，通过受控 Secret 配置为 64 位小写十六进制文本。在目标命名为 `ACCOUNT_DIRECTORY_KEY`，网关对应绑定名后加 `_KEY`，例如 `ACCOUNT_ENV_ONE_KEY`。双方配置中的 `service_key_sha256` 填原始 32 字节的 SHA-256 小写十六进制指纹。禁止复用密钥或给网关配置站点凭据、消费者令牌和解密密钥 |

未配置 `ACCOUNT_GATEWAY_CSRF_KEY` 时保留只读入口。要启用管理功能，请先更新所有目标的命名入口，再给网关设置独立随机 32 字节的同名 Secret（64 位小写十六进制，不与服务密钥共用）。不要记录请求正文或身份断言。网关无需目标密封密钥。

- 维护要求目标已启用动态目录，在目标配置凭据密封密钥。网关 `members` 中该主体为 `maintainer`，目标 `subjects` 和 `maintainers` 也要包含同一主体。旧站初始化、静态迁移及密钥设置仍由站点运营者单独执行。
- 导出要求网关环境条目和对应目标分别在 `exporters` 中列出该主体，同时保留目录读取权限。读取或维护角色本身不授予导出权。
- 变更以表单 POST 到详情地址。回执和导出分别使用该地址下的 `receipts/{operation_id}`、`export`。站点故障时禁止切换到另一环境重试。

下列 JSON 分别是网关的 `ACCOUNT_GATEWAY_TRUST`、`ACCOUNT_GATEWAY_CATALOG` 和第一个目标的 `ACCOUNT_DIRECTORY_READER`。尖括号为占位符。示例只列一项，第二个目标须使用独立的真实 ID、服务、绑定、密钥和相应的主体范围。未使用的绑定应从部署配置移除。

```json
{
  "access_issuer": "https://team.cloudflareaccess.com",
  "access_audience": "<gateway-audience>",
  "principals": [{"subject": "<access-sub>", "role": "admin"}],
  "public_jwks": [{"kty":"RSA","kid":"<kid>","alg":"RS256","n":"<modulus>","e":"AQAB"}]
}
```

```json
{
  "origin": "https://admin.example.test",
  "issuer": "https://team.cloudflareaccess.com",
  "audience": "<gateway-audience>",
  "revision": 1,
  "environments": [{
    "id": "sandbox-one", "name": "隔离环境一", "binding": "ACCOUNT_ENV_ONE",
    "service_id": "<site-service-id>", "service_key_sha256": "<fingerprint>",
    "lifecycle_version": 1, "expires_at_unix": 0, "status": "active",
    "members": {"<access-sub>": "reader"}, "exporters": []
  }]
}
```

```json
{
  "gateway": "https://admin.example.test",
  "issuer": "https://team.cloudflareaccess.com",
  "revision": 1, "environment": "sandbox-one",
  "service_id": "<site-service-id>", "service_key_sha256": "<fingerprint>",
  "lifecycle_version": 1, "subjects": ["<access-sub>"], "enabled": true,
  "maintainers": [], "exporters": []
}
```

将 `expires_at_unix` 的 0 替换为真实站点策略到期秒数。网关另设 `ACCOUNT_GATEWAY_REVISION` 为与清单一致的十进制字符串。首次接入从 1 开始。每个目标都要在版本 1 成功完成一次授权读取并核对结果，再进入后续版本。

主体、范围、密钥或配置内容变动必须分配更高版本，同步更新网关清单、信任配置和各目标授权配置。保持每版原始 JSON 字节不变。站点必须同时认可该主体和版本，切换中不一致时拒绝操作。撤权时优先阻断对应入口，确认新版本已落地后再恢复。回退也须使用新的更高版本，禁止删除历史。停止统一入口时撤下网关路由，保留站点、账本及防重放记录。跨站读取不写入账号账本，网关和目标会记录配置版本，目标另记短期请求号。

### 启用独立网关的环境管理

先在隔离部署按[双站测试](tests/account-registry.test.mjs)核对配置。使用合成身份，确保 Access 已保护整个管理域名。以下配置只用于经批准的独立资源。静态清单中的存量站点不会被自动迁移或开放启停。保留它们的原身份、目录与账本。

| 位置 | 核对项 |
|---|---|
| 网关 | 在上述信任、清单和 CSRF 密钥之外配置 `ACCOUNT_REGISTRY_INVENTORY` 和 `ACCOUNT_REGISTRY_DIRECTORIES` 两个 JSON 字符串。清单、资源和授权使用同一递增版本 |
| 资源 | `INVENTORY` 含 `revision`、`sources` 和 `slots`。来源指定 `id`、`service_id`、`operators`（Access 主体 ID）、`environments`（预批准的新 ID）、`max_calls` 和 `expires_at_unix`。每个资源指定独立 `binding`、`worker`、`namespace`、`origin` 与 `service_key_sha256`。可分配资源另设 `source`，指纹对应控制密钥。静态站点也要列出，不填来源，沿用目录指纹 |
| 私有绑定 | 可分配资源例如 `ACCOUNT_ENV_ONE` 绑定目标的 `AccountDirectory`，`ACCOUNT_ENV_ONE_CONTROL` 绑定同一目标的 `AccountControl`。网关两个绑定名分别加 `_KEY` 后对应目标 `ACCOUNT_DIRECTORY_KEY` 和 `ACCOUNT_PLATFORM_KEY`，两者独立。不要给目标控制接口添加公网路由 |
| 目录授权 | `ACCOUNT_REGISTRY_DIRECTORIES` 按每个可分配资源的目录绑定名配置 `service_key_sha256`、`members`、`exporters`。目标的 `ACCOUNT_DIRECTORY_READER` 在首次分配前使用空环境字符串，限定同一服务、网关、发行方、成员和版本 |
| 目标 | 每个空白目标单独部署。准备空账号、空授权和空消费凭据的有限策略及独立密封密钥。用 `ACCOUNT_SITE_AUTHORITY` 限定资源、来源权限、预算、期限与凭据版本。核实旧写入实例退出和命名空间从未分配，再由受信运营者配置 `ACCOUNT_SITE_RELEASE` 和绑定发布版本、资源及实际 DO ID 的 `ACCOUNT_SITE_CONTROL`，首次申请时空白证明必须仍有效 |
| 首次预约 | 确认登记表从未使用后，设置短期 `ACCOUNT_REGISTRY_BOOTSTRAP`。其 JSON 包含 `actor_id`（网关命名空间中 `account-gateway-v1` 的实际 DO ID）、`revision`（十进制字符串）和 `unused_until`（未来 900 秒以内的 Unix 秒）。首次预约提交后移除该证明。不能用它修复或重置旧库 |

启用后用平台管理员和独立的目录维护者分别登录。按[验收手册](../../doc/testing/manual/agent-runtime-self-playtest.manual.md#account-service-multi-environment-validation)检查回执、跨站隔离和停用后的直连拒绝。发生历史缺失、配置回退或无法确定资源归属时，先隔离入口，按外部可信记录核对。禁止删除表、复用旧 ID 或重发未决操作。

### 运营者如何发放和换发消费凭据

适用于统一后台新建且已确认启用的独立站点。日常平台管理和账号维护均无发放权限。每次启用期间最多提交一个批次，每批 1–16 位调用者。第一批确定计费身份范围，以后只能为其中的调用者换发。先核对环境、服务、预算、期限和启用版本。

1. 保留空白 `ACCOUNT_SERVICE_POLICY` 模板和既有控制配置。发放不修改网关、目录或控制的 `revision`，不改变 `ACCOUNT_SITE_AUTHORITY.versions` 的空映射。使用已验证的 `build/environment_target.mjs`，确认旧代码已退出。向独立运营任务提供名为 `ACCOUNT_ISSUANCE` 的 Service Binding，指向该站点的 `AccountIssuance`。不要将此绑定交给网关、浏览器或公网路由。
2. 目标和运营任务单独配置该站专用的 `ACCOUNT_ISSUANCE_KEY`。每位调用者的消费令牌仅在目标保存为 `ACCOUNT_SERVICE_CONSUMER_` 前缀的 Secret，另通过获准渠道交给对应调用者。每项使用独立的随机 32 字节小写十六进制值，不能与控制、目录、密封或其他站点的密钥复用。
3. 在目标设置 `ACCOUNT_SITE_CONSUMERS`，示例如下。仅在首次绑定成功后设置。将指纹替换为发放密钥原始 32 字节的 SHA-256 小写十六进制值，到期秒数改为服务有效期内的未来时刻。每次换发递增批次 `generation` 和相应调用者在 `versions` 中的版本，并替换令牌值。更换 Secret 名称不能替代轮换。

```json
{
  "issuer_key_sha256": "REPLACE_WITH_FINGERPRINT",
  "generation": 2,
  "versions": {"runner": 1},
  "credentials": [
    {"caller_id":"runner","token_secret":"ACCOUNT_SERVICE_CONSUMER_RUNNER","expires_at_unix":0,"revoked":false}
  ]
}
```

4. 在受控任务内调用 [confirmIssuance](platform/account_operator.mjs)。`target` 从本次批准的清单取得，包含实际 DO 的 `actor_id`、`environment`、`service_id`、控制证明的 `release` 与 `revision`、当前启用版本 `lifecycle_version`、批次 `generation` 以及 `settings_sha256`。最后一项用 [issuanceDigest](platform/environment_rpc.mjs) 对目标 `ACCOUNT_SITE_CONSUMERS` 的原始 JSON 字符串计算，保留完全相同的字节。运营任务无需读取消费令牌。不要从外部请求构造目标。
5. 执行一次 `await confirmIssuance(env, 'apply', target)`。返回 `true` 表示该批次已提交。响应丢失或结果为 `false` 时用原目标执行 `await confirmIssuance(env, 'lookup', target)`。只有 `true` 才能确认当前批次和实际值一致。未确认时保持隔离并核查发布记录，勿重放或改投其他站点。禁止记录原始请求、凭据或绑定内容。
6. 由目录维护者另行登记并新增授权。验证客户端可用及累计用量。旧凭据仍会被拒绝。停用后先恢复管理，再换发、重新授权并使用新会话。恢复按最后提交的配置核对，即使待发批次未完成，也无需重新提供旧令牌。日常换发不延长服务期限或增加预算。

在已构建的 Worker 目录执行 `node --test tests/account-issuance.test.mjs tests/account-registry.test.mjs`，可复核回执丢失、并发提交、两站共用网关和换发前后的隔离行为。首次发放后禁止回退至无法读取该批次记录的代码。

### 一次性退役旧账号站点

此操作会中断该站全部服务，不能用作日常停用或重置。旧目录、授权、令牌、会话和未决操作作废，旧库封存，不删除数据或注销游戏身份。新站须按[保留 ID 初始化步骤](#用保留-id-初始化空站)独立办理。

1. 按测试、B1、正式逐站取得批准。核实 Worker、DO 和路由独占。默认入口还可能承载 `/mcp` 或其他业务，共用或归属不明时停止。列出域名、workers.dev、预览和版本地址、私有绑定、直连和自动发布来源。
2. 先从部署之外阻断所有访问和旧版本回切，等待在途请求结束。移除旧网关路由和私有调用绑定，撤销旧站 Access 授权、消费和服务凭据。保持外部封锁，不把任何请求重定向到新站。
3. 核对待退役的独占目标和现有 DO 类，显式将入口指定为 [account_retired.mjs](platform/account_retired.mjs)。保持原命名空间，不新增迁移。先检查下方离线打包结果仅含拒绝入口。获准发布时只向该目标发布已核对的版本，确认全部流量已切换、旧实例已退出。
4. 核验全部旧入口。到达退役代码的 HTTP 和 DO 请求均返回 410，私有 RPC 返回空结果。被外层封锁的地址须核验阻断配置。单个地址的 410 无法证明全站退役。在备份恢复范围之外记录退役服务和资源、版本、时间及脱敏验证结果，禁止旧版本、旧绑定、自动发布或备份回切。失败保持封锁。
5. 新站须另批服务 ID、期限和预算，使用全新 Worker、地址、命名空间、信任和密钥。旧库不得加入资源池。新站日常停用与恢复仍保留历史和计费约束。

构建普通 Worker 后在本目录运行[隔离演练](tests/account-retired.test.mjs)和打包预检。以下命令不会修改线上部署。

```sh
node --test tests/account-retired.test.mjs
npx --no-install wrangler deploy platform/account_retired.mjs --env test --dry-run --outdir build/dry-retired
```

### 用保留 ID 初始化空站

此操作仅适用于替换 `test`、`technical-preview-b1` 和 `production` 的旧账号站点。普通“新增环境”不能使用这三个 ID。请先在隔离部署验证，真实切换仍须按站批准。

**预置新站。** 先在新网关同一版清单里为三个 ID 分别预留独立来源和资源。不要逐站修改全局权限版本。每个来源只列一个 ID，只关联一个空白目标，使用独立的新服务 ID、命名空间、Worker、密钥和 HTTPS 地址。不得把旧站再加入静态目录或空闲资源。按上面的步骤准备控制、目录和密封配置。

在该来源以及目标 `ACCOUNT_SITE_AUTHORITY.authority` 内加入相同的 `replacement` 对象。示例中的值必须按实际站点替换。指定的 `operator` 需为受信 Access 发行方内的稳定主体 ID，也须在两端的 `operators` 中。目录维护者和其他平台管理员不能替代该主体初始化。

```json
{
  "environment": "test",
  "operator": "approved-access-subject",
  "retired_worker": "previous-test-worker",
  "retired_namespace": "previous-test-namespace",
  "retired_origin": "https://previous-test.example.test",
  "retired_service_id": "previous-test-service"
}
```

**逐站批准。** 先按[旧站退役步骤](#一次性退役旧账号站点)封锁并核实所有旧入口，完成外部退役记录。新目标须有独立的未使用资源证明。运营者在新目标、再在统一网关配置相同的 `ACCOUNT_REPLACEMENT_APPROVAL` JSON，每次只办理一站。以下占位值不能直接使用。

```json
{
  "environment": "test",
  "service_id": "fresh-test-service",
  "receipt": "REPLACE_WITH_RETIREMENT_RECORD_DIGEST",
  "retired_at": 0,
  "approved_at": 0,
  "until": 0,
  "max_calls": 0,
  "expires_at_unix": 0
}
```

- `receipt` 填外部退役记录的非零 64 位小写十六进制摘要。服务只校验两端配置一致性，无法自行证明 Cloudflare 已撤回旧版本。禁止将凭据和会话写入记录。
- 时间均为 Unix 秒。退役后才可批准，窗口从 `approved_at` 到 `until` 最多 900 秒。登录、批准及目标空闲证明均预留超过 30 秒。每调用者次数和服务到期时间须另批并在两端上限内，到期时间不能早于批准窗口结束。
- 在两端使用同一受控发布，核实旧实例退出。不得将旧配置、旧服务预算或旧受众复制到新站。不要在首次初始化前配置消费批次。

**操作与核对。** 指定运营者从统一入口进入“环境管理”，选择“待初始化”的真实 ID。核对预算和到期时间，手动输入完整 ID，点击“初始化空目录”。服务在登记前向目标做签名预检。只有看到操作已确认、版本从 0 到 1、目录为空才能继续。此后按需登记账号、[发放消费凭据](#运营者如何发放和换发消费凭据)和单独授权。

若结果未确认，只用“核对原操作”。预检通过仍可能发生传输故障，查不到回执不能认定未提交。长期未决时隔离该资源并按原操作号核查，不改投、不重发、不清库。撤下临时批准前先冻结新提交，等在途请求结束，再撤网关和目标配置并核对旧实例已退出。仅更改配置无法证明即时撤销。保留静态计划、控制证明、原账本及退役记录。撤下临时批准后仍可核对回执、停用和恢复。

### 入口切换后如何重新接入

每次只切一站，先隔离样板，再依次核验测试、B1、正式。每站先获得独立批准。沿用真实 ID `test`、`technical-preview-b1`、`production`。以下地址只是示例，实际新地址由运营者另行交付。

1. **运营者**按[退役](#一次性退役旧账号站点)和[空站初始化](#用保留-id-初始化空站)步骤完成核验。确认新目录、授权和用量均为空，公开 `/SKILL.md`、统一后台与导出的环境 ID 一致。记录新旧版本和资源对应关系。撤下临时批准并验证原回执可查，再按[消费凭据发放流程](#运营者如何发放和换发消费凭据)单独发放新凭据。
2. **管理员**舍弃旧书签和未提交的表单。从统一网关 `/accounts/admin` 重新登录 Access。按[管理员步骤](#管理员如何使用)选择环境、登记账号、发放限时授权。使用 `oasis7` 身份时，先在匹配的身份服务登录，用 `account-service-oasis7-enrollment` 核对账号 ID 和环境。登记已有游戏身份不会创建新游戏身份。只拿到令牌、尚无有效授权时，列举请求也会被拒绝。
3. **消费者**为每站新建独立私有目录、配置和令牌文件。目录权限为 `0700`，文件为 `0600`。停用旧配置，删除本地旧令牌和会话副本，不复用授权引用。客户端的 `endpoint` 只填新消费站的 HTTPS 源地址。原生客户端自动追加 `/accounts/mcp`，通用 MCP 客户端填写带此路径的完整地址。不要把请求发给统一管理网关。

示例 `service.json` 只引用本地文件，令牌通过私密渠道交付。

```json
{
  "endpoint": "https://new-test.example.test",
  "bearer_token_file": "/private/account-test/bearer"
}
```

下面在可信终端演示测试环境的 A 账号。预先将 `cfg` 和 `identity` 设为配置文件绝对路径，`op` 为身份登录操作号，`session` 为私有目录中尚不存在的新文件路径。验证命令由本地密钥管理器通过非终端标准输入提供身份库解锁材料。

```sh
oasis7_game_client account-service-accounts --service-config "$cfg"
oasis7_game_client account-service-open --service-config "$cfg" --grant-ref grant-a --ttl-secs 60 --out-session-file "$session"
oasis7_game_client account-service-describe --service-config "$cfg" --session-file "$session"
oasis7_game_client account-service-oasis7-verify --service-config "$cfg" --session-file "$session" \
  --identity-config "$identity" --operation "$op" --expected-environment test
oasis7_game_client account-service-close --service-config "$cfg" --session-file "$session"
```

双账号验收时，在关闭前另开 B 的独立会话，按 A → B → A 交替核验各自的身份配置、操作号与会话文件。完成后分别关闭并确认不能再查询，清除本地会话文件。按[逐站验收表](../../doc/testing/manual/agent-runtime-self-playtest.manual.md#account-service-multi-environment-validation)撤销本轮临时授权和凭据。

任何一步失败就暂停该站接入，隔离入口，保留最新账本与未决操作记录。只在新站修复并核对原回执。不得通过旧版本、旧绑定、旧域名转发或备份恢复旧服务。其他站点保持不变。

## 测试与正式账号服务部署

以下普通发布步骤仅适用于未退役站点。禁止向退役目标重新发布业务入口。

`--env test` 部署 `oasis7-accounts-test`，`--env production` 部署 `oasis7-accounts`。
每个环境声明自己的 SQLite DO binding，不使用跨 Worker `script_name`，账号、会话与额度独立。
默认无环境命令仍指向历史验收 Worker；不得用默认命令更新新环境。
新环境不配置旧游戏 Secrets。分别通过 Secrets 发布各自的有限 `ACCOUNT_SERVICE_POLICY`
和消费者、账号凭据，策略 `origin` 必须等于该环境 HTTPS Origin。

### 核对公开环境标识

部署后分别打开站点的 `/`、`/skill` 和 `/SKILL.md`。三个页面应显示同一个完整 ID。测试站为 `test`，正式站为 `production`，B1 为 `technical-preview-b1`。将 ID 与管理页、导出和客户端实际身份环境逐项比对。看到“未确认”、旧版误标或不一致时，暂停发送凭据，先请运营者核对站点和版本。

公开说明仅使用部署时明确设置的公开文本变量 `ACCOUNT_SERVICE_ENVIRONMENT`。环境 ID 长度为 1–64 个字符，仅含小写 ASCII 字母、数字和内部短横线。不能使用简称 `b1`。变量缺失、类型或格式不符时，静态页面仍可访问，显示“未确认”。运营者应在核实站点实际绑定后填写对应的 ID，该变量会公开展示。发布前先核查其类型和值，不能把它用作令牌、账号凭据或密封密钥。旧配置若复用了该名，先隔离并更换涉及的秘密及引用，再发布。不要为迎合页面修改真实账号环境。

公开请求不访问 DO、不扣额度，不读取私有策略或根据域名推断环境。页面不能证明站点已启用或消费者已获授权。业务入口仍为 `POST /accounts/mcp`，消费者令牌由管理员通过私密渠道提供。

### 发布测试和正式版本

构建后部署：

```sh
node node_modules/wrangler/bin/wrangler.js deploy --env test --durable-objects-code-update-mode immediate
node node_modules/wrangler/bin/wrangler.js deploy --env production --durable-objects-code-update-mode immediate
```

策略更新每条命令也必须指定对应 `--env`，先 `versions secret bulk`，再部署返回的精确版本，
并显式指定 immediate 更新；随后核对业务返回的 `policy_generation`。
生产环境初次验收使用有限的独立合成账号；不代表已接入真实第三方账号登录。

## 非生产测试者自助账号 API（`/accounts/tester/*`）

仅面向非生产测试站点（`ACCOUNT_SERVICE_ENVIRONMENT` 明确非空且不等于 `production`，如 `test`、`technical-preview-b1`）。在站点配置独立随机 64 位小写十六进制 Secret `ACCOUNT_TESTER_API_TOKEN`（不得与消费者 token、KEK、CSRF key 或站点密钥共用）后，测试者或测试 Agent 可携带 `Authorization: Bearer <ACCOUNT_TESTER_API_TOKEN>` 自助管理动态目录并取回完整测试凭据（混带 `Cf-Access-Jwt-Assertion` 或命中 `production` 环境/账号一律拒绝）：

- `GET /accounts/tester/accounts`：列出目录账号（非秘密元数据）、有效授权与 `policy_generation`。
- `GET /accounts/tester/accounts/:account_ref/credential`：返回指定非生产账号的完整凭据（对 `SealedVault` 使用 KEK + AAD 解封，或读取非生产 `WorkerSecret`）。
- `POST /accounts/tester/migrate`：将静态目录迁移为动态目录。
- `POST /accounts/tester/accounts`：登记新账号（必填 `account_ref`、`account_id`、`alias`、`provider`、`material`，可选 `environment`、`operation_id`、`expected_generation`；凭据强制加密落入 `SealedVault`）。
- `POST /accounts/tester/accounts/:account_ref/alias`：修改别名（`alias`）。
- `POST /accounts/tester/accounts/:account_ref/credential`：轮换凭据（`material`）。
- `POST /accounts/tester/accounts/:account_ref/status`：启停账号（`disabled: true|false`）。
- `POST /accounts/tester/grants`：新增或缩短授权（`grant_ref`、`caller_id`、`account_ref`、`expires_at_unix`）。
- `POST /accounts/tester/grants/:grant_ref/revoke`：永久撤销授权。
- `GET /accounts/tester/receipts/:operation_id`：查询审计回执（写操作审计主体统一记为 `tester-api`）。
