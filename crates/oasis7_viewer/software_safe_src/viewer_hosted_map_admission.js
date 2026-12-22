// Optional #10343 path. The local account, canonical participant and Viewer
// connection are three different identities. Only their intersection can play.
import { createBrowserFirstOwner } from "./browser_first_owner.js";
import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
import { createPasskeyAccountClient } from "./viewer_passkey_account_module.js";
import { pixelWorldScope } from "./pixel_world_scope.js";

const stop = code => { throw Object.assign(new Error(code), { code }); };

function failure(code) {
  if (["session_expired", "account_changed", "world_full", "not_eligible", "control_elsewhere",
    "render_failed", "rate_limited", "registration_closed", "indexeddb_unavailable"].includes(code)) return code;
  if (code === "participant_account_changed") return "account_changed";
  if (["identity_missing", "participant_owner_mismatch", "participant_original_missing"].includes(code))
    return "control_elsewhere";
  if (["participant_registration_pending", "registration_pending", "operation_pending",
    "participant_original_conflict", "participant_binding_required", "map_wait"].includes(code)) return "verify_world";
  return "world_unavailable";
}

const owned = (state, accountId, agentId, world, keepDuringRenewal = false) => {
  const auth = state.auth;
  // Only preserve an already proved, unchanged session during the normal
  // background renewal. A new or rebound session still needs a registered ACK.
  const renewing = keepDuringRenewal && auth?.syncInFlight === true
    && auth.registrationStatus === "registering" && auth.runtimeStatus === "registering"
    && auth.pendingRequestedAgentId == null && !auth.pendingForceRebind;
  return auth?.available === true && auth.source === "hosted_account_cookie"
    && auth.hostedAccountId === accountId && auth.playerId && auth.deviceSessionId
    && auth.publicKey && auth.sessionEpoch != null && !auth.revokeReason && !auth.error
    && (renewing || (auth.registrationStatus === "registered" && auth.runtimeStatus === "registered"))
    && auth.boundAgentId === agentId && auth.controlLostAgentId !== agentId
    && state.worldId === world && state.connectionStatus === "connected";
};

export function createHostedMapAdmission({
  core, config, publish, accountClient = createPasskeyAccountClient(), protocol = loadBrowserGameProtocol,
  firstOwner = createBrowserFirstOwner, timeoutMs = 20000,
}) {
  const { state } = core;
  let surface, inFlight, admitted, waiting, disposed = false;
  const world = config?.world?.world_id;
  const current = (ticket, renewing = false) => ticket.auth === state.auth && ticket.scope === pixelWorldScope(state)
    && owned(state, ticket.accountId, ticket.agentId, world, renewing);
  const presents = agentId => surface?.presents(world, agentId) === true;

  function observe() {
    if (admitted && (!surface || surface.failed() || !current(admitted, true))) {
      admitted = null;
      publish(null);
    }
    waiting?.();
  }

  function waitForFrame(accountId, agentId, signal) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => finish("map_wait"), timeoutMs);
      const abort = () => finish("participant_stopped");
      function finish(error) {
        clearTimeout(timer);
        signal.removeEventListener("abort", abort);
        waiting = null;
        if (error) reject(Object.assign(new Error(error), { code: error }));
        else resolve({ accountId, agentId, auth: state.auth, scope: pixelWorldScope(state) });
      }
      signal.addEventListener("abort", abort, { once: true });
      waiting = () => {
        if (signal.aborted || disposed) return abort();
        const auth = state.auth;
        if (auth.hostedAccountId !== accountId) return finish("account_changed");
        if (auth.revokeReason || auth.controlLostAgentId === agentId ||
          (auth.boundAgentId && auth.boundAgentId !== agentId)) return finish("control_elsewhere");
        if (surface?.failed()) return finish("render_failed");
        if (owned(state, accountId, agentId, world) && presents(agentId)) finish();
      };
      waiting();
    });
  }

  async function admit({ accountId, signal, original }) {
    if (!world || !signal || !accountId || disposed || inFlight) return { phase: "world_unavailable" };
    const attempt = {};
    inFlight = attempt;
    const active = () => inFlight === attempt && !signal.aborted && !disposed;
    function check() { if (!active()) stop("participant_stopped"); }
    async function verifySession() {
      check();
      const session = await accountClient.session();
      check();
      if (!session?.ok || session.api_version !== 2 || session.authentication?.state !== "authenticated")
        stop("session_expired");
      if (session.account?.account_id !== accountId) stop("account_changed");
      return session.account;
    }

    let entry;
    try {
      await verifySession();
      const codec = await protocol();
      check();
      entry = firstOwner({ accountId, config, codec, signal, isCurrent: active });
      const seen = await entry.read();
      check();
      const bound = seen.state.status === "bound";
      if (bound && seen.state.control_generation !== "0") stop("control_elsewhere");
      if (seen.state.status === "pending" && seen.local?.operation !== seen.state.client_operation_id)
        stop("participant_original_missing");
      if (!bound && seen.state.status !== "pending" && !seen.generation) stop("participant_binding_unverified");
      if (original && (seen.state.status !== "pending" || original !== seen.local?.operation))
        stop("participant_original_conflict");

      // Every admission originates from a player click. openObserved rechecks
      // the exact reservation under the browser lock before creating any key.
      const { participant, operation, ownerSigner } = await entry.openObserved(true, seen);
      check();
      let agentId;
      if (bound) {
        const verified = await participant.inspect();
        if (verified.state !== "bound" || verified.agentId !== seen.state.agent_id)
          stop("participant_binding_required");
        agentId = verified.agentId;
      } else {
        let proof;
        try {
          // An existing possibly-sent request is looked up, never resent.
          proof = original ? await participant.continueOriginal(true) : await participant.registerParticipant(true);
        } catch (error) {
          if (error.code === "participant_original_not_sent") {
            const pending = await entry.read();
            check();
            if (operation && pending.state.status === "pending" && operation === pending.local?.operation
              && operation === pending.state.client_operation_id)
              return { phase: "confirm_original", original: pending.local.operation };
          }
          throw error;
        }
        const raw = codec.build("field", JSON.stringify({ json: proof.ownerControl.rawJson, path: ["view", "canonical_agent_owner", "agent_id"] }));
        agentId = JSON.parse(raw);
      }
      if (typeof agentId !== "string" || !agentId.trim()) stop("participant_binding_required");
      check();
      const account = await verifySession();
      if (!owned(state, accountId, agentId, world)) {
        if (state.auth?.available && state.auth.hostedAccountId && state.auth.hostedAccountId !== accountId)
          stop("account_changed");
        await core.joinHostedAccountWorld(account, { takeover: false });
      }
      check();
      const ticket = await waitForFrame(accountId, agentId, signal);
      const final = await entry.read();
      check();
      if (final.state.status !== "bound" || final.state.agent_id !== agentId ||
        final.state.control_generation !== "0" || (bound && (seen.state.owner_key_digest !== final.state.owner_key_digest
          || seen.state.owner_generation !== final.state.owner_generation))) stop("participant_binding_required");
      if (!bound) {
        // A receipt and a matching Agent ID alone cannot pin the Owner.
        // Open the now-bound account in recovery-only mode and require its
        // signed owner view to match the exact key that submitted the grant.
        const recovered = await entry.openObserved(true, final);
        check();
        if (!ownerSigner?.publicKeyHex || recovered.ownerSigner?.publicKeyHex !== ownerSigner.publicKeyHex)
          stop("participant_owner_mismatch");
        const verified = await recovered.participant.inspect();
        if (verified.state !== "bound" || verified.agentId !== agentId) stop("participant_binding_required");
      }
      await verifySession();
      check();
      if (!current(ticket) || !presents(agentId) || !surface.focus(agentId) || !current(ticket)) stop("map_wait");
      admitted = ticket;
      publish(Object.freeze({ accountId, agentId, world }));
      return { phase: "admitted" };
    } catch (error) {
      return { phase: failure(error?.code) };
    } finally {
      entry?.close();
      inFlight = null;
    }
  }

  return {
    admit, observe,
    surface(value) { surface = value; observe(); },
    dispose() { disposed = true; waiting?.(); surface = admitted = null; },
  };
}
