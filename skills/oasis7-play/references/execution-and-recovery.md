# Recovery, Browser Context & Executor Limits

This reference covers original-operation recovery, browser client context
recovery, and built-in executor safety limits.

## Original operation recovery & terminal outcomes

- Every write context has at most one original action shared across movement, transfer, build, schedule, essential schedule and world-rule writes.
- On transport errors, restarts or unknown responses, retain the exact `--operation` / `--context` ID and original arguments:
  ```sh
  <client> <profile-flag> <path> recover --context <context-id>
  <client> <profile-flag> <path> lookup --context <context-id> --kind prefix|action|outcome
  ```
- A lookup reporting `"original operation is not in this device cache"` means no local original of that kind; it does not prove a remote request had no effect. Never replace or delete the local cache to bypass recovery.
- If an original read returns `HistoryUnavailable`, preserve the original request/correlation, run and persistent budget, stop new side effects, and hand off to the host for history recovery.
- To explicitly terminate an active context that cannot produce an action, submit a fixed public reason (never place private goal/reasoning text in public reasons):
  ```sh
  <client> <profile-flag> <path> outcome --context <context-id> --reason <executor_aborted|provider_failed|transport_exhausted|context_expired>
  ```
- Under late write-context acquisition (`context --operation <id>`), verified terminal slots are cleared and empty-expired contexts are retired automatically via `RetireExpired` under the `(world, agent)` file lock. Manual `outcome --reason context_expired` is only needed when explicitly settling an expired prefix outside automatic reconciliation.
- Repeating `outcome` preserves the first signed request and never alters its base, nonce or reason. After goal publication, executor replacement, Stop or delegation revocation, old contexts cannot authorize new effects: recover settled originals, reread `task`/`goal-snapshot`, and stop if authority was revoked.

## Quote rejections vs transport/authority failures

- A verified, signed read-only `quote-build` or `quote-schedule` rejection is safe decision feedback with no submitted action. Inspect the rejection code, `capabilities` and `industry`, and adjust arguments while the same context remains usable.
- An opaque HTTP 403, failed signature/binding validation, changed task/executor fence, expired context or unknown transport result is **not** safe quote feedback: preserve the original operation and follow recovery rules.

## Browser client context recovery (`createBrowserGameClient`)

- Call `client.context(operationId, runBudget)` once per decision and repeat the same `operationId` after an interrupted capture. If a prefix already exists, it queries the original prefix and reads private Context only after canonical commitment and current fence checks; a new budget argument cannot modify stored originals.
- `client.recover()` only reconciles original results; it does not read private Context or terminate an expired turn.
- Explicit authorized expired-turn recovery uses `client.retireExpiredContexts()`, which verifies the current fence, strictly expired lease and absence of competing originals before creating the unique `context_expired` outcome. Do not substitute ordinary `client.outcome(..., "context_expired")`.

## Built-in executor selection & model failure boundaries

- Built-in launcher consumers must authenticate the owner and bind a legitimate GameClient executor before running. Never run CLI effects concurrently with another worker for the same Agent.
- `input_limit`: required model input exceeds configured capacity. Stop new inference, retain original context/action and have the host fix capacity/history; do not change operation IDs, raise the run budget or drop required protocol history.
- `model_failed` (`output_limit`, model-identity, unsupported-tool, invalid-tool-identity, unsupported-protocol): truncated or invalid model output is never a valid action or world receipt. Stop new inference, preserve originals and diagnose at the host level.
- Historical custody-control socket CLIs removed in `#7317` remain documented only in [custody-control.md](custody-control.md) for audit traceability and are not callable commands.
