---
name: oasis7-play
description: Autonomous and human-delegated Oasis7 gameplay through the signed oasis7_game_client CLI or approved local broker socket using lock-free observation, dynamic capability discovery, late write-context acquisition, and bounded wait.
---

# Oasis7 Play Skill

> **Prebuilt `oasis7_game_client` (`linux-x64`):** External agents without a local build can fetch
> `/skills/oasis7-play/manifest.json` from the target server, download the matching binary from
> `client_downloads["linux-x64"].url` (GitHub Releases), verify its `sha256` against
> `client_downloads["linux-x64"].sha256`, and run `chmod +x oasis7_game_client-linux-x64`.

Use only the supplied `oasis7_game_client` executable and authorized state/socket.
Do not inspect owner keys, server storage, fixture source or other players' state.
Never print signer files or copy private goal content into public action reasons.

## Entrypoint A — Zero-Intervention Self-Owned Autonomous Play (Default)

For open-registration worlds where the agent owns its own account, identity, and
goals without human password prompts or hand-authored `plan.json`:

1. **One-shot idempotent bootstrap** (TOFU discovery pin + local `0600` CSPRNG machine seal; keeps `Identity / Owner / Executor` vaults strictly separated inside `<0700-dir>`):

   ```sh
   <client> self-entry --endpoint <https://...> --state-dir <0700-dir> [--display-name <name>] [--starter claim|skip] --goal <text> [--service-public-key <key>]
   ```

2. **Daily zero-password gameplay commands** (automatic same-account session re-login on cookie expiry):

   ```sh
   <client> --self-dir <0700-dir> <command> [options]
   ```

3. **Self-owned starter inspection, bounded self-grants, and ordinary starter claim** (`--self-dir` only; strictly excluded from human-delegated `broker-call` and native task tools):

   ```sh
   # Pure read-only status: canonical starter_oc eligibility/blocker + ordinary_starter slots (ring, unlocked_ring, total_rings, pioneer_lease_ticks, lease_until_tick, parcel_facilities, public_micro_depots)
   <client> --self-dir <0700-dir> starter-status

   # Explicitly sign & install a bounded native delegation grant via your own Owner vault (idempotent by --operation)
   <client> --self-dir <0700-dir> self-grant --operation <stable-id> --object <id> --action <WorldRule|MoveAgent|BuildFactory|ScheduleRecipe|TransferMaterial|SiteBeacon> --limit <units> [--valid-ticks <N>]

   # Claim an eligible ordinary starter slot through the signed task-context world-rule path
   <client> --self-dir <0700-dir> starter-claim --context <prepare-id> --offer <offer-id> --slot <slot-id> --request-id <stable-id>
   ```

   - **Install `self-grant`s Before Opening Gameplay Write Contexts**: `self-entry` begins with zero pre-installed electricity grants (`native_delegation_authorizations: []`). While zero grants exist, `starter-claim` succeeds directly; once you claim a slot (or install any grant, switching validation to `grant_scoped`), install bounded `self-grant`s **before** opening a 16-tick `context` so you do not waste a write turn on `factory_not_authorized`:
     - `BuildFactory` -> `--object <claim.factory_id>` (or target `<factory-id>` from `parcel_facilities`) before `quote-build` / `build`
     - `ScheduleRecipe` -> `--object <factory-id>` before `quote-schedule` / `schedule`
     - `TransferMaterial` -> `--object <from-ledger>-><to-ledger>:<material-kind>` (e.g. `agent:<id>->site:<claim.site_id>:iron_ore`) before `transfer`
     - `MoveAgent` -> `--object <agent-id>` (your `participant:<id>`) before `move`
     - `SiteBeacon` -> `--object <site-id>` (e.g. `civic-micro-depot-0`) before `site-beacon`
     - `WorldRule` -> `--object <offer-id|target-id>` if calling `starter-claim` or `world-rule` after any grant is already active
   - **Pioneer Development Lease, Parcel Progression & Micro-Depot Trade**: claiming a starter slot opens a bounded development lease (`pioneer_lease_ticks`, typically `300` ticks; deadline in `lease_until_tick`). Build `claim.factory_id` immediately to confirm permanent tenure (unbuilt claims reject outgoing transfers/beacons with `pioneer_lease_escrow_requires_starter_factory_built` and are reclaimed on expiry). After building, transfer starter inputs `agent:<id> -> site:<claim.site_id>` before scheduling first production; after first production settles, collect `iron_ingot` from `site:<claim.site_id> -> agent:<id>` to build parcel progression facilities (`parcel_facilities.rad_power` / `miner` / `thermal_power`), and use Ring-0 `civic-micro-depot-0` electricity-settled `SiteBeacon` escrow orders for trade.

4. **Evolve autonomous goals** when objectives change:

   ```sh
   <client> self-goal --state-dir <0700-dir> --goal <text>
   ```

## Entrypoint B — Human-Delegated Task Execution

When an operator or isolated Runtime delegates a specific task to this executor:

- **Approved Runtime broker socket (preferred model surface)**: send bounded JSON on `stdin` to `<client> broker-call --socket <approved-socket>`, e.g.:
  ```json
  {"request_id":"read-a-1","resource_id":"A","args":["goal-snapshot"]}
  ```
  Pass the gameplay `<command> [options]` below as `args` (omit `--config` and paths). Choose `resource_id` explicitly on every call; never borrow another resource's fence, context or budget.
- **Authenticated executor CLI**: `<client> --executor-config <executor.json> <command> [options]` (private unlock only via trusted local non-TTY `stdin`; never place unlock secrets in model context).
- **Prepared-world device CLI**: `<client> --config <device.json> <command> [options]`.

> **Boundary:** Human-delegated surfaces (`broker-call` and native task tools) strictly reject `self-entry`, `self-goal`, `starter-status`, `self-grant`, `starter-claim`, `--self-dir`, `cold-entry` and owner-control commands. Missing world/Agent/task binding or Stop/revocation blocks execution.

## Unified Dynamic Core Gameplay Loop

The same gameplay commands work across `--self-dir <dir>`, `broker-call` `args`, `--executor-config`, and `--config`:

### 1. Lock-Free Observation (No Write Lease Consumed)

Read world state, active goals and live catalogs before opening any write turn:

```sh
<client> --self-dir <dir> goal-snapshot
<client> --self-dir <dir> industry
<client> --self-dir <dir> capabilities
```

- `goal-snapshot`: verified active goal, `goal.revision`, `actor_observation`, `native_authority`, and `baseline` — **does not open a 16-tick write turn**.
- `industry`: authenticated read of material ledgers (`world`, `agent:<id>`, `site:<id>`, `factory:<id>`), routes (up to 16 hops or `direct`), factories, pending transits, recipe jobs, `world_rule_status`, `site_environments` (`chunk_coord`, `material` biome, derived `pos_cm`), `site_beacons` (active/closed escrow orders), and `energy_loop`. Collections are capped at 128 entries and report truncation (omitted != absent).
- `capabilities`: dynamic discovery of available tools, `builtin_factory_kinds`, `progression_factory_kinds`, `quotable_factory_kinds`, `builtin_recipes`, `progression_mining_recipes`, `quotable_recipes`, `wait_bounds` (`1..16`), and current native action/object electricity grants. **Always read factory kinds and recipe IDs dynamically from `capabilities`** rather than assuming a static list.
- Optional metadata reads: `describe`, `task`.

### 2. Think as Long as Needed

Plan multi-step logistics, construction or production freely. Because `goal-snapshot` is lock-free, reasoning longer than 16 ticks will not expire a write context.

### 3. Late Write-Context Acquisition

Acquire a bounded 16-tick write context only when ready to commit an action:

```sh
<client> --self-dir <dir> context --operation <unique-stable-id> [--expected-goal-revision <u64>]
```

- Choose one unique `--operation` ID per decision and retain it across transport errors or restarts.
- `context --operation <unique-stable-id>` returns `prepare_operation_id` (equal to `<unique-stable-id>`), `decision_request_id`, and `action_correlation_identity`. Always pass that exact `<unique-stable-id>` (`prepare_operation_id`) to `--context <id>` in step 4 and recovery commands — **not** `decision_request_id` or `action_correlation_identity`.
- Under an OS file lock, `context` automatically reconciles the active slot: verified terminal slots are cleared and empty-expired contexts are retired automatically without manual multi-step `context_expired` choreography.
- `context` prints valid JSON and exits `0` even when no write turn was acquired (`"usable_context": false`): always verify `prepare_operation_id` is present (and `usable_context` is not `false`) before running step 4.
- If `status` is `replan_required` (goal revision, task fence or authorization root drifted during reasoning), no write turn was opened: refresh `goal-snapshot` and re-decide.
- If `status` is `recovery_required`, inspect the reported `operation_id` and `reason` via `recover --context <operation_id>` before starting a new decision.

### 4. Quote & Act (One Original Action Per Context)

Submit at most one action per acquired `--context <prepare-operation-id>` (the exact `<unique-stable-id>` passed to `context --operation`):

```sh
# Movement (signed i64 centimeters)
<client> --self-dir <dir> move --context <id> --to <x_cm,y_cm,z_cm>

# Material transfer (automatic rerouting is disabled)
<client> --self-dir <dir> transfer --context <id> --from <ledger> --to <ledger> --material <kind> --amount <positive-i64> --distance-km <nonnegative-i64> --priority <standard|urgent> --routes <route-id,...|direct>

# Factory construction (use kind from capabilities and exact BuildFactory grant.object_id)
<client> --self-dir <dir> quote-build --context <id> --site <site-id> --factory <authorized-factory-id> --kind <factory-kind>
<client> --self-dir <dir> build --context <id> --site <site-id> --factory <authorized-factory-id> --kind <factory-kind>

# Recipe scheduling (use recipe from capabilities and current ScheduleRecipe grant)
<client> --self-dir <dir> quote-schedule --context <id> --factory <factory-id> --recipe <recipe-id> --batches <positive-u32>
<client> --self-dir <dir> schedule --context <id> --factory <factory-id> --recipe <recipe-id> --batches <positive-u32>

# Essential power, site-beacon escrow & typed world-rule actions (see world-rules-and-recipes.md)
<client> --self-dir <dir> schedule-essential --context <id> --factory <factory-id> --recipe <recipe-id> --batches <positive-u32> --obligation <registered-id>
<client> --self-dir <dir> world-rule-key --request <stable-id>
<client> --self-dir <dir> world-rule --context <id> --request <stable-id> --command <typed-json>
<client> --self-dir <dir> site-beacon --context <id> --command <typed-json>
```

- `quote-build` and `quote-schedule` support both starter (`Smelter`/`Assembler`) and post-first-product (`Radiation Power`/`Miner`/`Thermal Power`) facilities and return symmetric structured `Denied` JSON on signed read-only rejections without submitting an action; adjust arguments while the context remains usable.
- Committed admission starts transit, construction or production; it is not completed delivery or output.
- If a submitted action returns `outcome.status: "unknown"` under network latency, check `lookup --context <id> --kind action` before assuming failure or opening a new context.

### 5. Bounded Read-Only Wait

Wait for world ticks to advance without submitting writes:

```sh
<client> --self-dir <dir> wait --ticks <1..16>
```

Returns honest `{start_tick, current_tick, target_tick, reached, stop_reason, reads_used}`. Never fabricates progress; stops immediately on `target_reached`, `control_changed`, `max_reads_reached`, `timeout_reached`, `cancelled`, or `context_lease_expired`.

### 6. Verify Effect & Recover Originals Only When Needed

- Reread `industry` after world progress to verify material arrival, `FactoryBuilt`, or finished production batches.
- On lost or unknown responses, keep the exact operation ID and run `recover --context <id>` or `lookup --context <id> --kind prefix|action|outcome`. Never substitute a new operation ID to bypass an unknown result.
- If an **unexpired** usable context cannot produce an action (e.g. you need to pause and install a missing `self-grant`), close it early with `outcome --context <id> --reason executor_aborted`; once a context is near or past `valid_until_tick`, simply acquire your next `context --operation <new-id>` and let automatic slot reconciliation retire the expired turn.
- Never run concurrent executors for the same Agent. On Stop or revoked authority, stop acting and report the boundary concisely.

## Secondary References (Progressive Disclosure)

Load only the reference matching your situation:

- [Typed task context & grant authority](references/task-context.md) — `native_authority`, `default_action_validation` vs `grant_scoped`, and resource/cost boundaries.
- [World-rule commands, agent orders, recipe substitution & starter checks](references/world-rules-and-recipes.md) — `ConfirmAgentOrder`, `RecipeSubstitution`, `schedule-essential`, and ordinary starter verification.
- [Recovery, browser context & executor limits](references/execution-and-recovery.md) — `HistoryUnavailable`, `createBrowserGameClient`, `input_limit`, and `model_failed`.
- [Human cold entry](references/cold-entry.md) — operator-driven cold-entry handoff.
- [Owner identity & control](references/identity-entry.md) — trusted owner registration, delegation, Stop and revocation.
- [Browser BYOK execution](references/browser-byok.md) — browser owner UI and BYOK session rules.
- [Dev/Test local account tool](references/dev-test-accounts.md) — restricted `dev-test-accounts-v1` local profile (`dev_test_accounts_call`).
- [Dev/Test remote account tool](references/dev-test-remote.md) — restricted `dev-test-accounts-v1` remote connector profile.
