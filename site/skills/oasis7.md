---
name: oasis7
description: Legacy Local Provider callback bridge workflow (`oasis7_provider_local_bridge`) for local launcher stack previews and scoped `P0-001` parity smoke. For agent-initiated external gameplay, use `skills/oasis7-play/SKILL.md` instead.
---

# Oasis7 (Legacy Local Provider Callback Bridge)

## Overview

`oasis7` documents the legacy callback-oriented Local Provider workflow, where the local runtime polls `oasis7_provider_local_bridge` for candidate decisions. It is retained for local launcher stack previews, internal bridge diagnostics, and scoped `P0-001` parity smoke—**not** as the primary product interface for external Agent Runtimes that actively observe the world and submit authorized task actions.

For agent-initiated external gameplay (reading task goals and observations, dynamically discovering capabilities, submitting authorized actions, and reconciling canonical receipts), use the official gameplay Skill at `skills/oasis7-play/SKILL.md` together with `crates/oasis7_game_client/README.md` (see `doc/product/agents-world-simulation/external-agent-runtime-play.prd.md#external-runtime-canonical-interface`).

This copy is self-contained and does not require the deleted private skill wrapper. Choose one entry path before installing components or probing services. Gateway and workspace prerequisites depend on the selected Provider CLI. These are operating instructions, not evidence that a fresh machine, a release bundle, or a real provider has passed acceptance. Match commands to the source revision or installed bundle being tested and record the actual result.

## When To Use

Use this skill **only** when you explicitly need to configure legacy Local Provider callback gameplay, start or diagnose `oasis7_provider_local_bridge`, launch the Viewer with `provider_backed` and `loopback_http`, or run `P0-001` parity smoke. Do **not** use it as the onboarding path for agent-initiated external task play (`skills/oasis7-play/SKILL.md`), unrelated provider work, changes to read-only `third_party/` code, or Viewer-only styling.

## Execution Lanes

Local Provider real-play can run without a Viewer:

- `headless_agent`: smoke, CI, servers, low-spec machines, and no-UI regression.
- `player_parity`: player-feel runs for producers and QA.

For Local Provider execution and regression lanes, the Viewer is optional and is
not the authority execution path; this scope does not waive Viewer player
acceptance (see [README.en.md](../../README.en.md#connect-your-own-agent),
[README.md](../../README.md#接入自己的-agent), and
[provider-agent-dual-mode.prd.md](../../doc/world-simulator/llm/provider-agent-dual-mode.prd.md)).
A headless or `P0-001` smoke pass does not prove graphical interaction, parity
with `player_parity`, Viewer L4/L5 player acceptance, or release go, and a
Viewer pass does not substitute for applicable L1–L3 protocol regression.

## Core Workflow

### 1. Choose the entry path and its prerequisites

| Entry | Use it for | Required prerequisites |
| --- | --- | --- |
| Generic Provider bridge + source launcher | Local real-provider gameplay | Authorized World Service, configured Provider CLI and bridge, usable source build or build tools, available ports |
| Release-bundle launcher | Inspect installed bundle wiring | Compatible bundle with `run-game.sh`, authorized World Service and a separately configured healthy bridge |
| Deterministic mock | No-billing plumbing only | Isolated test World Service and compatible bridge in mock mode |

Use `env -u RUSTC_WRAPPER cargo ...` for canonical source builds. Browser BYOK
follows the separate product contract
`doc/product/agents-world-simulation/self-supplied-model-connection.prd.md`.

### 2. Configure and start a real Provider bridge

Configure an authorized Provider CLI and its actual health endpoint. Only if
the CLI consumes a Gateway/workspace, configure those components; the isolated
runtime-agent setup is documented in `scripts/setup-provider-oasis7-runtime.sh`.

```bash
: "${OASIS7_PROVIDER_CLI_BIN:?configure an executable Provider CLI}"
: "${OASIS7_PROVIDER_HEALTH_URL:?configure its health endpoint}"
env -u RUSTC_WRAPPER OASIS7_PROVIDER_CLI_BIN="$OASIS7_PROVIDER_CLI_BIN" \
  cargo run -p oasis7_provider_local_bridge --bin oasis7_provider_local_bridge -- \
  --gateway-health-url "$OASIS7_PROVIDER_HEALTH_URL" --bind 127.0.0.1:5841
```

The bridge runs in the foreground. Use the configured auth token if required.
Inspect `/v1/provider/info` and `/v1/provider/health` on the actual loopback
endpoint. A health response alone is not real cognition evidence; the contract
smoke requires authorized credentials and a Runtime-issued decision/feedback
pair. See the remote Provider operator runbook.

### 3. Start local real-provider gameplay

In another terminal, load the authorized World Service settings from the
operator's private configuration and verify the signed read against the pinned
World ID, genesis and service public key. Supply the applicable session or
Agent authority for writes. With both services running:

```bash
./scripts/run-launcher-stack.sh --chain-disable --agent-decision-source provider_backed \
  --agent-provider-lane local --agent-provider-transport loopback_http \
  --viewer-port 48420 --web-bind 127.0.0.1:48421 --live-bind 127.0.0.1:48422 --json-ready
```

Check `WORLD_SERVICE_MODE=external` and `STACK_READY=1` in the launcher
metadata. Use the reported GAME_URL and separately verify actual model
responses, authorized committed actions and persistence in the pinned World.

### 4. Credentials, billing and mock diagnostics

Real provider calls can incur charges. Use authorized inference credentials,
never expose secrets in logs or evidence. Quota errors stay visible; the
bridge does not automatically recharge. Builtin LLM diagnostics use separate
`config.toml` / `OASIS7_LLM_*` settings and `scripts/check-active-llm-provider.sh --pretty`.

For no-billing plumbing only:

```bash
env -u RUSTC_WRAPPER cargo run -p oasis7_provider_local_bridge --bin oasis7_provider_local_bridge -- --mode mock
```

Select `--agent-provider-lane local-mock` on the launcher. Mock and chat echo
are not real LLM or player-parity evidence.

### 5. Release bundle and advanced manual launcher path

For bundle-first operators, obtain the installer asset for the intended tag and
platform from `https://github.com/nil-studio/oasis7/releases`, then install/extract it.
Verify that the chosen bundle contains `run-game.sh`. Do not treat `latest`, an
asset name, or these instructions as proof of a usable build for every platform.
The bundle is an alternative launcher entry, not a prerequisite of the source path.

Start and verify the selected provider bridge separately before these manual
launcher diagnostics. Preserve the selected provider's authorized credential configuration; repo bridge/smoke scripts are not implied to be in the bundle.

Repo source path:

```bash
env -u RUSTC_WRAPPER cargo run -p oasis7_launcher_backend --bin oasis7_game_launcher -- \
  --chain-disable \
  --with-llm \
  --agent-decision-source provider_backed \
  --agent-provider-transport loopback_http \
  --agent-provider-url http://127.0.0.1:5841 \
  --agent-provider-connect-timeout-ms 15000 \
  --agent-provider-profile oasis7_p0_low_freq_npc \
  --agent-execution-lane player_parity
```

Release bundle path:

```bash
./run-game.sh \
  --chain-disable \
  --with-llm \
  --agent-decision-source provider_backed \
  --agent-provider-transport loopback_http \
  --agent-provider-url http://127.0.0.1:5841 \
  --agent-provider-connect-timeout-ms 15000 \
  --agent-provider-profile oasis7_p0_low_freq_npc \
  --agent-execution-lane player_parity
```

Use the bridge's actual URL if overridden. The manual examples use
`loopback_http`, a `15000` ms connect timeout, and profile
`oasis7_p0_low_freq_npc`; confirm support in the selected source/bundle.

### 6. Run scoped parity smoke

The no-UI regression lane is:

```bash
bash scripts/provider-parity-p0.sh \
  --provider-only \
  --samples 1 \
  --ticks 4 \
  --timeout-ms 15000 \
  --agent-provider-url http://127.0.0.1:5841 \
  --agent-provider-connect-timeout-ms 15000 \
  --agent-provider-profile oasis7_p0_low_freq_npc \
  --execution-mode headless_agent
```

The `P0-001` sample target is `status=passed`, `goal_completed=true`, and
`invalid_action_count=0`. Record the tested source/build/Skill, selected provider
backend, execution lane, environment, actual artifacts, and uncovered scope.
A passing sample is not full builtin/Local Provider parity, a graphical player
run, or a release go decision. Missing prerequisites remain blocked/unknown;
legacy results do not certify a new candidate. Gameplay self-test requirements
remain in `doc/testing/manual/agent-runtime-self-playtest.manual.md`.

### 7. Chain key safety

Manual Local Provider launchers use their configured
chain startup path unless `--chain-disable` is explicitly selected. Confirm the
actual profile before starting; prefer disposable local trial state and do not
connect a diagnostic run to a formal/public network unintentionally.

Node private keys must never enter Git, issues, evidence, screenshots, shared
shell history, or CI logs. Public keys are environment identity material, not
secrets; label them by environment. Preserve recovery and cleanup boundaries for
the selected chain storage profile.

## Debug Checklist

First identify the route, source/build, configured backend, and actual bind URL.
Then inspect the applicable branch:

1. **Provider bridge:** inspect readiness, sanitized configuration,
   `/v1/provider/info` and `/v1/provider/health`, then inference credentials,
   upstream quota and billing errors.
2. **Provider CLI:** inspect the selected CLI configuration. Probe
   `127.0.0.1:18789/health` and check runtime-agent workspace only for a
   Gateway/workspace-backed CLI.
3. **Manual bundle/launcher:** verify `run-game.sh` / executable identity,
   provider mode, URL, profile, timeout, and the separately started bridge.
4. **Parity:** inspect `output/provider_parity/*`, exit status, lane, and actual
   world/receipt results; retain failed attempts and distinguish mock output.

No health probe alone proves player authority, `agent_chat`, `prompt_control`,
end-to-end playability, or a fresh acceptance window. Use the current dual-mode
contract and matching evidence to decide what the tested candidate proves.
Changing the onboarding route does not establish `agent_chat` or `prompt_control`
as end-to-end player-authority paths or lift their existing contract limitations.

## Repo Anchors

- Source launcher: `scripts/run-launcher-stack.sh`.
- Remote bridge operations: `doc/world-runtime/runtime/provider-remote-https-bridge-operator-runbook.md`.
- Bridge: `crates/oasis7_provider_local_bridge/src/bin/oasis7_provider_local_bridge.rs`.
- Launcher: `crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher.rs`.
- Legacy workspace installer/policy: `scripts/setup-provider-oasis7-runtime.sh` and `tools/provider/oasis7_provider_workspace/AGENTS.md`.
- Parity harness: `scripts/provider-parity-p0.sh`.
- Dual-mode contract/verdict: `doc/world-simulator/llm/provider-agent-dual-mode.prd.md` and `doc/world-simulator/llm/provider-agent-dual-mode-contract.md`.
- Historical parity provenance: [provider-agent-parity-p0-t4-closure-2026-03-17.md (fixed commit `026b8aaf`)](https://github.com/nil-studio/oasis7/blob/026b8aaffc425d26abfe50a15c66171e812b75ee/doc/testing/provider-agent-parity-p0-t4-closure-2026-03-17.md) (file removed from current tree in #6615); historical provenance only, not a current candidate's verdict.
- Delivery facts: the applicable PR, actual CI/review and test records; Issue/Project tracking is optional under the repository workflow.

## Output Expectations

Give exact commands for the chosen route. State which process supplies each
actual port; mention `18789` only when the selected legacy route consumes it.
Distinguish source builds from bundles, workspace/profile from documentation,
mock from real LLM evidence, and a bounded smoke from current gameplay/release
acceptance. Never expose credentials or turn unknown results into PASS.
