import { cborCanonicalEncode, signAuthPayload } from "./viewer_auth_crypto.js";
import { canonicalAgentChatView, currentCanonicalReorgEpoch } from "./viewer_canonical_owner_read_module.js";
import { runWithTransientBusyLock, sendGuardedJson } from "./transport_session/index.js";
const uuid = () => crypto.randomUUID();
const equal = (a, b) => { const x = cborCanonicalEncode(a); const y = cborCanonicalEncode(b); return x.length === y.length && x.every((v, i) => v === y[i]); };
export function createSafeAlternativeModule({ state, sendJson, render, refreshOwner }) {
  state.safeAlternative = { record: null, original: null, status: "idle", error: "", outcome: null, busy: false };
  const storageKey = () => `oasis7.safe-alternative.v1:${state.auth.publicKey}:${state.auth.boundAgentId}:${state.worldFeed?.worldId}`;
  function saved() {
    const text = sessionStorage.getItem(storageKey());
    return text ? JSON.parse(text) : null;
  }
  function command(operation) {
    const ui = state.safeAlternative;
    if (ui.busy) return Promise.reject(new Error("Safe alternative command is already in flight"));
    if (saved() || (ui.original && ui.status === "unknown")) return Promise.reject(new Error("Recover the original command first"));
    return runWithTransientBusyLock(
      {
        isBusy: () => ui.busy,
        setBusy: (value) => { ui.busy = value; },
        createBusyError: () => new Error("Safe alternative command is already in flight"),
        onAfterChange: render,
      },
      async () => {
        await refreshOwner();
        const view = state.canonicalAgentOwnerView || canonicalAgentChatView(state);
        if (operation?.operation === "propose") {
          const original = operation.data?.original;
          if (!original?.goal?.trim() || !Array.isArray(original.waypoints) || !original.waypoints.length || original.waypoints.length > 8
            || original.waypoints.some(p => ![p.x_cm, p.y_cm, p.z_cm].every(Number.isSafeInteger))
            || (original.arrival_tick != null && (!Number.isSafeInteger(original.arrival_tick) || original.arrival_tick < 0))) throw new Error("Valid original goal, centimeter coordinates and optional arrival tick required");
          if (original.waypoints.length === 1 && original.arrival_tick == null) throw new Error("A single untimed destination is already supported; provide the actual route or timing constraint");
        }
        const world = state.canonicalOwnerWorldIdentity;
        const authorityMatches = () => (
          Boolean(view && world)
          && state.connectionStatus !== "disconnected"
          && state.worldFeed?.stale !== true
          && view.world_id === state.worldFeed?.worldId
          && view.reorg_epoch === currentCanonicalReorgEpoch(state)
          && view.player_id === state.auth.playerId
          && view.public_key === state.auth.publicKey
          && world.world_id === view.world_id
          && view.agent_id === state.auth.boundAgentId
        );
        if (!authorityMatches()) throw new Error("Current owner authority is required");
        const request = { api_rev: 1, client_operation_id: uuid(), world_id: world.world_id,
          genesis_digest: world.genesis_digest, branch_id: view.canonical_authority.branch_id,
          reorg_epoch: view.reorg_epoch, agent_id: view.agent_id, owner_binding: view.player_id,
          owner_generation: view.canonical_authority.agent_identity_generation, operation };
        const domain = `safe_alternative.${operation.operation}.v1`;
        const signature = await signAuthPayload(cborCanonicalEncode(["oasis7.world-service.v1", domain, request]), state.auth);
        if (!/^awviewauth:v1:[0-9a-f]{128}$/.test(signature) || !authorityMatches() || !equal(view, state.canonicalAgentOwnerView || canonicalAgentChatView(state))) throw new Error("Owner authority changed while signing");
        const original = { request, subject_public_key: view.public_key, signature_hex: signature.slice(14) };
        // Store before the first send. Transport failures retain the exact signed command.
        sessionStorage.setItem(storageKey(), JSON.stringify(original));
        ui.original = original; ui.status = "unknown"; ui.error = ""; ui.outcome = null;
        sendGuardedJson(sendJson, { type: "safe_alternative", request: original });
      },
    );
  }
  function recover(retry = false) {
    const original = state.safeAlternative.original || saved();
    if (!original) throw new Error("No original command to recover");
    if (original.subject_public_key !== state.auth.publicKey || original.request.owner_binding !== state.auth.playerId
      || original.request.agent_id !== state.auth.boundAgentId || original.request.world_id !== state.worldFeed?.worldId
      || original.request.reorg_epoch !== currentCanonicalReorgEpoch(state)) throw new Error("Original command belongs to another owner or world authority");
    state.safeAlternative.original = original; state.safeAlternative.status = "unknown";
    sendGuardedJson(sendJson, { type: "safe_alternative", request: original, recover: !retry }, { onAfterSend: render });
  }
  function receive(message) {
    const ui = state.safeAlternative;
    if (!ui.original || !equal(message.request, ui.original)) return;
    const command = ui.original.request;
    if (command.agent_id !== state.auth.boundAgentId || command.owner_binding !== state.auth.playerId
      || command.reorg_epoch !== currentCanonicalReorgEpoch(state) || command.world_id !== state.worldFeed?.worldId
      || ui.original.subject_public_key !== state.auth.publicKey) return;
    const owner = state.canonicalAgentOwnerView;
    if (owner && (owner.canonical_authority?.branch_id !== command.branch_id
      || owner.canonical_authority?.agent_identity_generation !== command.owner_generation)) return;
    const result = message.result;
    const status = result?.outcome?.status;
    ui.error = result?.error || "";
    if (status === "committed") {
      const record = result.outcome.receipt;
      if (record?.request_id !== command.operation.data.request_id || record?.agent_id !== command.agent_id) {
        ui.error = "Mismatched alternative receipt"; ui.status = "unknown";
      } else { ui.record = record; ui.status = record.state; ui.outcome = null; ui.original = null; sessionStorage.removeItem(storageKey()); }
    } else if (["rejected", "expired"].includes(status)) {
      ui.outcome = result.outcome;
      ui.error = String(result?.error || result?.outcome?.reason || result?.outcome?.message || "").trim();
      ui.status = status; ui.original = null; sessionStorage.removeItem(storageKey());
    } else { ui.status = "unknown"; }
    render();
  }
  return { command, recover, receive, uuid };
}
