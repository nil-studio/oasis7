# Remote HTTPS Provider Bridge Operator Runbook

- 适用范围: `agent_provider_transport=remote_https` 的 repo-owned 参考装配。
- 当前参考实现: `oasis7_provider_local_bridge` + `nginx` HTTPS 反向代理。

## 目标端点

target lane 对外必须暴露以下 4 个 provider contract 端点:

- `GET /v1/provider/info`
- `GET /v1/provider/health`
- `POST /v1/world-simulator/decision-context`
- `POST /v1/world-simulator/feedback-context`

bridge 还可保留以下 bare 路由用于 legacy compatibility-only 输入：

- `POST /v1/world-simulator/decision`（旧 `DecisionRequest` / `DecisionResponse` DTO）
- `POST /v1/world-simulator/feedback`（旧 `FeedbackEnvelope` DTO）

bare 路由不承载 `ContinuousAgentRequestContextV1`、`ContinuousAgentResponseContextV1` 或
`FeedbackEnvelopeV1`，不得作为 target cognition、receipt 或 production async 证明。当前
HTTP body 没有 `compatibility_lane` 字段；路由/adapter 配置是 lane 选择依据。

repo-owned 参考装配中，这些端点由 `oasis7_provider_local_bridge` 提供，公网 `https://` 入口由 `nginx` 代理到本机 `127.0.0.1:5841`。参考 nginx 模板已包含按 IP 与 `Authorization` 的限流，以及连接数限制，用来降低单个 bearer 快速耗尽上游配额的风险。

## 仓库资产

- Per-user route manager: `scripts/provider-remote-https/manage-user-route.py`
- Bridge 启动脚本: `scripts/provider-remote-https/start-remote-provider-bridge.sh`
- 环境变量模板: `scripts/provider-remote-https/remote-provider-bridge.env.example`
- systemd 模板: `scripts/provider-remote-https/oasis7-remote-provider-bridge.service`
- nginx 模板: `scripts/provider-remote-https/t2t.oasis7.tech.nginx.conf`

systemd 模板默认使用低权限专用用户:

- remote provider bridge: `oasis7-provider`

部署时须先创建对应 user/group，并把 env 文件权限授权给该用户。

## ECS 目录建议

```text
/opt/oasis7/remote-provider-bridge/
  current/                      # 指向当前发布目录
  releases/<release-id>/        # 每次上传一份独立 release
/etc/oasis7/remote-provider-bridge.env
/etc/nginx/ssl/t2t.oasis7.tech.pem
/etc/nginx/ssl/t2t.oasis7.tech.key
```

## 必需输入

- `OASIS7_PROVIDER_BRIDGE_ROOT`：发布目录。
- `OASIS7_PROVIDER_CLI_WRAPPER`：已配置且可执行的通用 Provider CLI/adapter 的绝对路径。
- `OASIS7_REMOTE_LLM_HEALTH_URL`：实际健康检查地址。
- 单 token 模式：`OASIS7_PROVIDER_BRIDGE_AUTH_TOKEN`。
- 显式 per-user 模式：`OASIS7_PROVIDER_AUTH_ROUTE_MAP_PATH` 和 `OASIS7_REMOTE_LLM_ROUTES_PATH`；外部 adapter 必须实际消费 route label 与配置，启动成功不证明上游路由。

由实际 CLI/adapter 配置获准的 inference key、model、base URL 和超时。环境模板不预选供应商；不从退役额度桥账本派生 bearer，不自动充值。

`OASIS7_PROVIDER_BRIDGE_AUTH_TOKEN` 建议至少用:

```bash
openssl rand -hex 32
```

## Per-User Token Key Mode

通用桥支持显式 `bridge bearer token -> route label`；上游 `api_key/model/base_url` 由所选外部 CLI/adapter 消费，须独立验证真实路由。

需要两份 JSON:

- `/etc/oasis7/remote-provider-auth-routes.json`
  - `bridge bearer token -> route label`
- `/etc/oasis7/remote-provider-llm-routes.json`
  - `route label -> { api_key, model, base_url }`

示例模板已预铺在 ECS:

- `/etc/oasis7/remote-provider-auth-routes.json.example`
- `/etc/oasis7/remote-provider-llm-routes.json.example`

启用 per-user mode 时，正式 env 需要至少新增:

```bash
OASIS7_PROVIDER_AUTH_ROUTE_MAP_PATH=/etc/oasis7/remote-provider-auth-routes.json
OASIS7_REMOTE_LLM_ROUTES_PATH=/etc/oasis7/remote-provider-llm-routes.json
```

此时可不再使用单一 `OASIS7_PROVIDER_BRIDGE_AUTH_TOKEN` / `OASIS7_REMOTE_LLM_API_KEY` 作为唯一真值。

推荐不要手改 JSON，直接用脚本给用户签发 bridge token:

```bash
python3 scripts/provider-remote-https/manage-user-route.py upsert-user \
  --auth-routes /etc/oasis7/remote-provider-auth-routes.json \
  --llm-routes /etc/oasis7/remote-provider-llm-routes.json \
  --user alice \
  --api-key "$ALICE_PROVIDER_API_KEY" \
  --model "$ALICE_PROVIDER_MODEL" \
  --base-url "$ALICE_PROVIDER_BASE_URL"
```

脚本行为:

- 若用户没有 bridge token，脚本会生成随机 bearer token。
- 若用户已有 bridge token，默认沿用原 token，只更新上游 `api_key/model/base_url`。
- 需要轮换 bridge token 时，加 `--rotate-bridge-token`。
- 运行成功后会输出该用户应使用的 bridge bearer token 和一条 `curl` 样例。

## 本机验证

在 ECS 上准备好环境变量文件后，启动 remote provider bridge:

```bash
/opt/oasis7/remote-provider-bridge/current/scripts/provider-remote-https/start-remote-provider-bridge.sh
```

另开终端验证 provider 合同:

```bash
curl -sS -H "Authorization: Bearer $OASIS7_PROVIDER_BRIDGE_AUTH_TOKEN" \
  http://127.0.0.1:5841/v1/provider/info

curl -sS -H "Authorization: Bearer $OASIS7_PROVIDER_BRIDGE_AUTH_TOKEN" \
  http://127.0.0.1:5841/v1/provider/health
```

per-user mode 下，可先签发一个测试用户，再用脚本输出的 bearer token 验证:

```bash
python3 /opt/oasis7/remote-provider-bridge/current/scripts/provider-remote-https/manage-user-route.py upsert-user \
  --auth-routes /etc/oasis7/remote-provider-auth-routes.json \
  --llm-routes /etc/oasis7/remote-provider-llm-routes.json \
  --user alice \
  --api-key "$ALICE_PROVIDER_API_KEY" \
  --model "$ALICE_PROVIDER_MODEL" \
  --base-url "$ALICE_PROVIDER_BASE_URL"

curl -sS -H "Authorization: Bearer <alice-bridge-token>" \
  http://127.0.0.1:5841/v1/provider/info
```

## nginx 验证

当前使用下文通用 provider contract smoke 对获准的 loopback 或 HTTPS 入口分别验证，显式提供测试账号 bearer 与真实 Runtime-issued decision/feedback pair；在目标 host 本地执行 loopback 检查，从获准客户端执行 HTTPS 检查，不互相代签。

多主机 live-gate 使用操作者已获准的显式 bridge bearer，不再读取退役账本或执行充值/对账变更。仅为选中的端点在私有环境中配置 `OASIS7_PROVIDER_LIVE_TEST_AUTH_TOKEN`、`OASIS7_PROVIDER_LIVE_PROD_AUTH_TOKEN`；loopback 另需 `OASIS7_PROVIDER_LIVE_CREDENTIALS_FILE` 指定 SSH 凭据，public-only 不需要 SSH。低额度负例需独立获准测试账号的 `OASIS7_PROVIDER_LIVE_LOWQUOTA_AUTH_TOKEN`，不得复用普通 bearer 或耗尽生产账号额度。

```bash
# 已通过私有环境设置实际 bearer；不在命令行或日志中填写值。
./scripts/provider-remote-https/provider-bridge-live-gate.sh \
  --skip-loopback --target-context-payload-file "$RUNTIME_CONTEXT_PAIRS" \
  --decision-count 1
```

同时检查 loopback 时去掉 `--skip-loopback` 并准备所选 host 的 SSH 凭据及对应 bearer。默认 CI 仅执行无副作用合同回归；明确提供上述真实前置后才可使用 `OASIS7_CI_RUN_PROVIDER_LIVE_GATE=true`，不代签真实环境。历史 bare 兼容模式仍须显式标记，不构成 target cognition 证明。

公网入口验证:

```bash
curl -sS -H "Authorization: Bearer <token>" https://t2t.oasis7.tech/v1/provider/info
curl -sS -H "Authorization: Bearer <token>" https://t2t.oasis7.tech/v1/provider/health
```

自动化合同 smoke:

```bash
./scripts/provider-remote-https/provider-bridge-contract-smoke.sh \
  --base-url https://t2t.oasis7.tech \
  --auth-token <token> \
  --target-context-payload-file <runtime-issued-context-pairs.json> \
  --decision-count 1 \
  --min-successes 1
```

该脚本同时验证 `/v1/provider/info`、`/v1/provider/health`、target
`POST /v1/world-simulator/decision-context` 与配对的
`POST /v1/world-simulator/feedback-context`。`<runtime-issued-context-pairs.json>`
必须是 Runtime 产生的 JSON wrapper artifact，根对象为
`{"requests":[{"decision_context":<ContinuousAgentRequestContextV1>,
"feedback_context":<FeedbackEnvelopeV1>}]}`；脚本会在发出请求前拒绝 bare DTO、缺失
identity/capability context、非 canonical digest、错配 feedback 或不足的 pair 数量。
provider bridge 仍会执行其自身的 canonical hash、Runtime binding 与 feedback 合同校验；
本地脚本不把自造 payload 或脚本输出升级为 Runtime attestation。默认允许 health 返回
`degraded`，因为上游 health URL 可能返回 `HTTP 401`；target cognition proof 仍要求两个
target POST 都成功。若需要把 health 也作为硬门禁，追加 `--require-health-ok`。

如需单独审计旧兼容入口，必须显式标记为 legacy，且该结果不能替代 target cognition proof：

```bash
./scripts/provider-remote-https/provider-bridge-contract-smoke.sh \
  --base-url https://t2t.oasis7.tech \
  --auth-token <token> \
  --legacy-compatibility-only \
  --decision-count 1 \
  --min-successes 1
```

若上游对默认 User-Agent 做了额外拦截，可在 env 里显式覆写:

```bash
OASIS7_REMOTE_LLM_USER_AGENT=curl/8.5.0
```

## Runtime 接入

在启动 Viewer 前，从私有配置载入已授权的 World Service 端点、世界身份和读写所需凭据。核对实际服务公钥和签名读，独立验证远程 Provider 桥。

```bash
env -u RUSTC_WRAPPER cargo run -p oasis7_launcher_backend --bin oasis7_game_launcher -- \
  --chain-disable \
  --with-llm \
  --agent-decision-source provider_backed \
  --agent-provider-backend provider_local_bridge \
  --agent-provider-contract worldsim_provider_v1 \
  --agent-provider-transport remote_https \
  --agent-provider-url https://t2t.oasis7.tech \
  --agent-provider-auth-token <token> \
  --agent-provider-connect-timeout-ms 15000 \
  --agent-provider-profile oasis7_p0_low_freq_npc \
  --agent-execution-lane player_parity
```

## 当前已知边界

- 该参考装配复用 `oasis7_provider_local_bridge` 的 provider contract 和 prompt/decision parser，因此 `provider_id` 仍会表现为 `provider_local_bridge`。
- `provider_health` 默认通过 `OASIS7_REMOTE_LLM_HEALTH_URL` 做 upstream 探针；若上游兼容服务不支持该路径，需要显式改成可用的健康检查地址。
- 未配置并验证真实 Provider CLI、授权凭据、模型及健康端点时，不能完成最终 smoke。
