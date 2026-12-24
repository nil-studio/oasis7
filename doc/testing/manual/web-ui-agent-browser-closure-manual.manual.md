# oasis7：Web UI agent-browser 闭环测试操作手册

审计轮次: 11

## 文档定位
- 本文件是 Web UI `agent-browser` 闭环的 canonical `*.manual.md` 操作手册。
- 需求边界、成功标准与决策记录仍以 `doc/testing/manual/web-ui-agent-browser-closure-manual.prd.md` 为准。
- 任务与历史执行状态以 PR、实际 CI 与评审记录（Issue 按需） 为准。

## 适用范围
- 适用于 `oasis7_service_gateway` + canonical `viewer` Web 页面闭环。
- 本地启动器栈编排统一走 `oasis7_game_launcher` / `./scripts/run-launcher-stack.sh`（原 `oasis7_web_launcher` 及其 `/api/gui-agent/*` 控制面已随 `#10571` 退役）。
- 本手册只覆盖当前仍存在的 Web 链路，不再覆盖历史第二 Viewer 或退役视觉专项工具。
- 若目标是纯本地真实 provider-backed 游戏试玩或复现 `agent_chat`，先由操作者提供已授权的隔离 World Service 与通用本地 `oasis7_provider_local_bridge`，再接入 Viewer。下方 live server + `run-viewer-web.sh` 只用于隔离 debug 闭环。纯本地测试不构成 formal/public testnet 接入证据。

## 前置条件
- 已安装并验证当前仓库基线 `agent-browser 0.37.1`（`agent-browser --version`）
- 已安装 Node.js / npm
- 已安装 `python3`
- 首次安装或浏览器二进制异常时执行 `agent-browser install`；daemon/session 异常优先执行 `agent-browser doctor --offline --quick --json`
- 每轮必须使用 worktree-scoped named session；禁止使用默认 session 或影响其他任务的全局清理

### agent-browser 会话生命周期约定

- 运行前使用 `agent-browser session id --scope worktree --prefix <purpose>` 生成本轮唯一 session；同时保留 `session info --json` 作为 daemon/浏览器诊断证据。需要核对并行任务时使用 `agent-browser session list --json`，不得猜测或复用其他任务的 session。
- 所有命令显式传 `--session "$AB_SESSION"`，不要依赖 unnamed/default session。并行 actor 使用不同 session；共享 CDP 时额外使用一次性 `--pin-tab`，避免 tab fallback。
- `open` 后先使用 `wait --load domcontentloaded`，再使用 `wait --fn` 或 `wait --text` 等应用就绪信号；长连接 Viewer 不把 `networkidle` 作为唯一就绪条件。
- 退出路径必须通过 `trap` 只关闭本轮拥有的 `$AB_SESSION`。禁止全局关闭其他任务 session；回收失败必须保留诊断并标为 blocker。
- 需要持久登录时使用 `--restore --restore-save auto`，并用 `--restore-check-url`、`--restore-check-text` 或 `--restore-check-fn` 校验恢复结果；一次性验收默认不启用 restore。

## 纯本地真实 LLM 游戏测试入口

- 若需本地真实 provider-backed gameplay，先配置 World Service 身份与授权，并独立启动通用本地 `oasis7_provider_local_bridge`（默认 `127.0.0.1:5841`），再用 `scripts/run-producer-playtest.sh` 或 `scripts/worktree-harness.sh` 启动 Viewer。若使用预置 managed world，则提供该世界的 `OASIS7_LOCAL_WORLD_DIR`、`OASIS7_LOCAL_NODE_CONFIG`、`OASIS7_LOCAL_NODE_ID` 和原有私有 Viewer 配置，由 Launcher 管理 `oasis7_local_server --profile=local`（Linux 上为单源 Stage S1 HTTPS 网关，输出 `https://<host>:<port>/` 与首次启动私有登记链接 `${OASIS7_LOCAL_WORLD_DIR}/enroll.url`，旧 Viewer WebSocket bridge 已退役）。
- 需要对已经启动的页面做 agent-browser 留证时，优先复用输出的 `GAME_URL`，再执行本手册的采样步骤。
- 不要把单独的 `run-viewer-web.sh` 当作本地真实 provider-backed gameplay 启动方式；它不负责 provider bridge 或 launcher bootstrap。
- 若目标是本地启动 test 环境并证明本机入口接入 formal `public_testnet` 大世界，先按对应网络接入 runbook 启动并复核，再用本手册做页面采样。

<a id="w3-devlocal-builtin-llm"></a>

### W3：DevLocal Builtin LLM 免邮箱启动

W3 使用独立运行的已授权 DevLocal World Service、Builtin LLM、HostedPublicJoin
loopback test-login，以及实际记录中的 W3 起始资金和授权。验收前由服务操作者确认：

- 固定候选 source、World ID、genesis、branch、service public key 和测试 Agent。确认服务在隔离环境已运行，并从真实提交或初始化证据核对已准入的 WASM、build-suite metadata、模块版本及 Provider authority。通用 DevLocal 或 ordinary starter 的初始化结果不自动具备 W3 资金。
- 从服务私有配置载入 `OASIS7_WORLD_SERVICE_ENDPOINT`、`OASIS7_WORLD_SERVICE_PUBLIC_KEY`、`OASIS7_WORLD_SERVICE_WORLD_ID`、`OASIS7_WORLD_SERVICE_GENESIS_DIGEST`、`OASIS7_WORLD_SERVICE_SCOPE` 和 `OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY`。实际写操作另需当前玩家/Agent 的有效 owner 授权、签名与 scope。先用固定的公钥和世界身份验证真实签名读。公开读 scope 只用于读。
- 从权威 journal 核对 325 OC 的 `MainTokenGenesisInitialized`，以及 `starter-agent-0` 从 `dev_local_w3_starter_vesting` 即时认领 325 OC 的 `MainTokenVestingClaimed`。记录当前 tick、可用余额、Agent/owner binding/generation、未过期 grant、匹配的 invocation context、cognition allowance 和 world/branch/finality audience。已消费余额不会因重启补足，test-login 或 Prompt strong-auth 不会续期 grant。缺少 W3 预置记录、权限不足或 grant 已过期时报告阻断，由服务操作者按授权流程准备新的隔离验收环境。保留原 snapshot、journal 和签名。
- 从同一候选构建 Launcher、`oasis7_service_gateway` 和 LLM probe。先配置可用的 Builtin LLM。强授权公钥、私钥和 approval code 仅从私有测试配置载入，不在命令参数或产物中记录。

启动 Viewer 时分配新的输出目录和空闲 loopback 端口。下面命令在仓库根目录运行，
使用前述已经载入的 World Service 和强授权配置：

```bash
RUN_ID="w3-local-builtin-$(date +%Y%m%d-%H%M%S)"
OUTPUT_DIR="$PWD/output/w3-real-qa/$RUN_ID"
export OASIS7_HOSTED_TEST_LOGIN_ENABLED=1
test -n "${OASIS7_HOSTED_STRONG_AUTH_PUBLIC_KEY:-}"
test -n "${OASIS7_HOSTED_STRONG_AUTH_PRIVATE_KEY:-}"
test -n "${OASIS7_HOSTED_STRONG_AUTH_APPROVAL_CODE:-}"

./scripts/run-launcher-stack.sh \
  --run-id "$RUN_ID" \
  --output-dir "$OUTPUT_DIR" \
  --viewer-host 127.0.0.1 \
  --viewer-port 4289 \
  --live-bind 127.0.0.1:5189 \
  --web-bind 127.0.0.1:5289 \
  --deployment-mode trusted_local_only \
  --allow-trusted-local-playtest \
  --major-world-event-visibility restricted \
  --chain-disable \
  --agent-decision-source provider_backed \
  --with-llm \
  --no-auto-play \
  --json-ready
```

在 `session.meta` 核对 `STACK_READY=1`、`WORLD_SERVICE_MODE=external` 和
`DEPLOYMENT_MODE=trusted_local_only`。使用实际输出的带 `hosted_access` 的 loopback
Viewer URL。免邮箱 test-login 仍须返回实际 registration grant 并注册、绑定指定 Agent。
需要验证 PWT-004 时，另用同一有权环境运行
`./scripts/viewer-prompt-control-regression.sh --headed --full-gameplay --test-login`，
检查可见 preview/apply/rollback、每个动作对应的强授权反馈和版本收敛。

记录 Play 前的已验证持久化高度、Runtime `state.time` 和事件序号，再用可见动作推进。
要求实际已提交高度与 Runtime tick/事件推进相符；重启后用同一 WorldService 身份和
原持久化根复核恢复到已提交边界，再观察一次真实推进。若专门使用从高度 2 开始的
W3 测试世界，核对真实高度 3 提交和重启后高度 4 推进。资金和 grant 仍使用原权威记录。
页面就绪、mock、手工高度、单独 Rust 测试和 blocker 都不能代替该验收。

## 底层 Viewer Debug 闭环

只在独立调试进程中运行。启动前使用干净的调试环境，不继承 World Service 凭据、managed 路径或正式会话。此入口只用于页面、协议和诊断采样。

### 1. 启动 live server
```bash
env -u RUSTC_WRAPPER cargo run -p oasis7_legacy_viewer_host --bin oasis7_service_gateway -- diagnose llm_bootstrap --allow-debug-scenario --llm --bind 127.0.0.1:5023 --web-bind 127.0.0.1:5011
```

无 LLM 场景：
```bash
env -u RUSTC_WRAPPER cargo run -p oasis7_legacy_viewer_host --bin oasis7_service_gateway -- diagnose llm_bootstrap --allow-debug-scenario --no-llm --bind 127.0.0.1:5023 --web-bind 127.0.0.1:5011
```

### 2. 启动 Web Viewer
```bash
env -u NO_COLOR ./scripts/run-viewer-web.sh --address 127.0.0.1 --port 4173
```

### 3. 打开页面并采样
```bash
set -euo pipefail
command -v agent-browser >/dev/null || { echo "missing agent-browser" >&2; exit 1; }
agent-browser --version
agent-browser doctor --offline --quick --json
AB_SESSION="$(agent-browser session id --scope worktree --prefix viewer-manual)"
export AB_SESSION
mkdir -p output/playwright/viewer
VIEWER_EVIDENCE_DIR="$(mktemp -d "output/playwright/viewer/${AB_SESSION}.XXXXXX")"
cleanup() {
  local main_status=$?
  local close_status=0
  trap - EXIT INT TERM
  if agent-browser --session "$AB_SESSION" close >"$VIEWER_EVIDENCE_DIR/close.log" 2>&1; then
    close_status=0
  else
    close_status=$?
  fi
  if (( close_status != 0 )); then
    printf 'cleanup blocker: close_status=%s; see %s/close.log\n' "$close_status" "$VIEWER_EVIDENCE_DIR" >&2
  fi
  if ! printf 'main_status=%s\nclose_status=%s\n' "$main_status" "$close_status" >"$VIEWER_EVIDENCE_DIR/cleanup.status"; then
    printf 'could not write cleanup status\n' >&2
  fi
  if (( main_status != 0 )); then
    exit "$main_status"
  fi
  exit "$close_status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
agent-browser --session "$AB_SESSION" --headed open "http://127.0.0.1:4173/?ws=ws://127.0.0.1:5011&render_mode=viewer&test_api=1"
agent-browser --session "$AB_SESSION" wait --load domcontentloaded
agent-browser --session "$AB_SESSION" wait --fn "typeof window.__AW_TEST__ === 'object'"
agent-browser --session "$AB_SESSION" session info --json | tee "$VIEWER_EVIDENCE_DIR/session-info.json"
agent-browser --session "$AB_SESSION" snapshot -i
agent-browser --session "$AB_SESSION" eval "JSON.stringify(window.__AW_TEST__?.getState?.() ?? null)" | tee "$VIEWER_EVIDENCE_DIR/state.json"
agent-browser --session "$AB_SESSION" console | tee "$VIEWER_EVIDENCE_DIR/console.log"
agent-browser --session "$AB_SESSION" screenshot "$VIEWER_EVIDENCE_DIR/viewer-web.png"
```

本次采样失败保留原退出码；采样成功而 close 失败则返回 close 的非零码。`close.log` 与 `cleanup.status` 保存主动作和收尾诊断，close 失败标为 cleanup blocker；非零只证明关闭命令失败，不能单凭它断言进程仍活着。只关闭本次 session，不全局清理或无界重试。

## 推荐回归脚本
- 主入口 contract：
```bash
./scripts/viewer-primary-web-entry-regression.sh --headed
```
- 实时推进 / blocker：
```bash
./scripts/viewer-software-safe-step-regression.sh --headed --url "$GAME_URL"
```
- prompt/chat：
```bash
./scripts/viewer-software-safe-chat-regression.sh --headed
```

## 最小通过标准

本节只描述本次选定 surface 的最小采样。按 [S6 renderer/目的分流](../../../testing-manual.md#testing-software-renderer-scope)记录实际 renderer、renderMode 与验证目标；软件 viewer/compat DOM 通过不代签 Bevy/WASM/GPU、完整视觉、producer 或发布可玩性。真实图形 fatal 仍阻断受影响范围。

- `snapshot -i` 可见交互树，主视区正常加载。
- `state.json` 中 `renderMode=viewer`（旧 alias 不代签）。
- `connectionStatus=connected`，或页面显式返回可追溯 blocker。
- 至少产出 1 张截图、1 份 console 日志、1 份状态快照。

### QA infrastructure receiver evidence boundary

若本次采样用于状态提交、恢复、world scope 或 consumer parity 的 QA 证据，先按 [QA receiver source/scene method](../prd.md#qa-infrastructure-source-scene-method) 固定候选、world/branch/window、access mode 与 execution lane，再使用可见页面动作；`__AW_TEST__` 只可读取 readiness、当前状态、history 和诊断，不得代替玩家输入或权威 API/journal oracle。按 before/action/pending-or-outage/fresh-recovery/final 顺序保存截图、页面 state、console/request error 与可读的同候选 API/Agent authority refs，并校验每份 artifact 的路径、字节数和 digest。

provider-backed 样本另外记录 provider kind、model、endpoint route 和 preflight evidence/provenance（不写 secret）。Viewer 截图或文本相似不能独自证明状态相同；缺少候选/窗口/权威 join 时标 `blocked`/`unverified`，观察到字段冲突或重复效果时保留 exact failure signature。当前底层 Viewer Debug 和 mock/plumbing 样本仍只用于相应诊断，不提升到 provider、S6 full 或 release proof。桌面+narrow 外部 headed 和 provider-backed Agent parity 的 full 要求由 S6/QA root 界定。

## Canonical Viewer 专项
- 若只做 formal gameplay / summary 路径，优先跑 `viewer-software-safe-step-regression.sh`。
- 若验证 prompt/chat/rollback，优先跑 `viewer-software-safe-chat-regression.sh`。
- 若需要稳定观测一条标准 `AgentSpoke`，可在 runtime 启动前设置：
```bash
OASIS7_RUNTIME_AGENT_CHAT_ECHO=1
```

## launcher 控制面边界
- 原 `oasis7_web_launcher` 及其 `/api/gui-agent/*` 接口已随 `#10571`（`#10813` / `#10827`）退役；现行启动器栈通过 `oasis7_game_launcher` 与 `./scripts/run-launcher-stack.sh`（并行 worktree 下经 `./scripts/worktree-harness.sh`）编排启动。
- `agent-browser` 在启动器拉起的 Viewer 会话里用于页面加载、字段核对和截图留证。

## Fail-Fast
- F1 `ERR_CONNECTION_REFUSED`：先检查 4173/5011 监听与主页可达。
- F2 页面初始化崩溃：立即归档证据并判失败。
- F3 长时间无推进：优先使用 `viewer-software-safe-step-regression.sh` 判断是正常 blocker 还是异常卡死。
- F4 URL 被 shell 截断：带 `&` 的 URL 一律加引号。
- F5 `connecting` 且 `logicalTime=0`：读取 `window.__AW_TEST__.getState().lastError` / `errorCount`，归档 screenshot、console 与 state；WebGL/SwiftShader fatal 按 S6 环境/图形失败分类，已知 fatal 最多允许一次自动 reload，不能当作 gameplay 进展。
- F6 `agent-browser` daemon/IPC 读取失败（如 `Resource temporarily unavailable`）：保留 `session info --json` 与命令日志，确认本轮 session 仍存在后只重建本轮 session；不得重放非幂等 UI 动作，也不得全局关闭其他 session。

## 发布与延伸入口
- 系统总手册：`testing-manual.md`
- Viewer 操作手册：`doc/world-simulator/viewer/viewer-manual.manual.md`
- 发布前人工体验清单：`doc/testing/launcher/launcher-manual-test-checklist-2026-03-10.prd.md`
