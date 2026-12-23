// Optional #10343 path. The local account, canonical participant and Viewer
// connection are three different identities. Only their intersection can play.
import { createBrowserFirstOwner } from "./browser_first_owner.js";
import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
import { createPasskeyAccountClient } from "./viewer_passkey_account_module.js";
import { authSigningIdentity } from "./viewer_auth_session_module.js";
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

// Require both the installed Viewer session and a separately held production
// device matching the exact World grant. A matching key does not
// establish task authority or permit ordinary Owner actions on a successor.
async function deviceStatus(entry, seen, auth) {
  if (!seen.control || seen.state.control_generation !== seen.control.generation) return "control_elsewhere";
  const device = seen.control.current;
  if (device === null) return "control_inactive";
  const identity = authSigningIdentity(auth);
  if (!identity || identity.publicKey !== auth.publicKey) return "control_elsewhere";
  return await entry.matchesControlDevice(seen) ? "control_confirmed" : "control_elsewhere";
}

function sameDeviceScope(a, b) {
  const prior = a.publication, next = b.publication;
  const old = a.control.current, current = b.control?.current;
  return b.state.status === "bound" && old && current && prior && next
    && ["agent_id", "owner_key_digest", "owner_generation", "control_generation"].every(k => a.state[k] === b.state[k])
    && ["account_key", "binding_digest", "policy_digest", "branch_id", "reorg_epoch"].every(k => a.control[k] === b.control[k])
    && ["device_fingerprint", "grant_id", "task_id", "valid_until_tick", "remaining_batches"].every(k => old[k] === current[k])
    && prior.authority_context === next.authority_context
    && prior.anchor.active_authority_id === next.anchor.active_authority_id
    && BigInt(b.control.logical_tick) >= BigInt(a.control.logical_tick)
    // The qualified checkpoint includes the head record. Both digests
    // advance with the head, but neither can change at the same position.
    && (next.anchor.position > prior.anchor.position
      ? next.anchor.record_id !== prior.anchor.record_id && next.checkpoint_digest !== prior.checkpoint_digest
      : next.anchor.position === prior.anchor.position && next.anchor.record_id === prior.anchor.record_id
        && next.checkpoint_digest === prior.checkpoint_digest && a.control.logical_tick === b.control.logical_tick);
}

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

  let deviceView;
  function observe() {
    deviceView?.();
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

  // A device session never publishes an Owner ticket. A fresh interactive
  // choice after a committed handover may rotate the hosted slot with CAS.
  async function openDevices(accountId, signal) {
    let entry, closed = false;
    const active = () => !disposed && !closed && !signal.aborted;
    const check = () => { if (!active()) stop("participant_stopped"); };
    async function session() {
      check();
      const s = await accountClient.session();
      check();
      if (s?.ok !== true || s.api_version !== 2 || s.authentication?.state !== "authenticated"
        || s.account?.account_id !== accountId) stop("session_expired");
      return s.account;
    }
    let watch;
    function hideMap() {
      if (deviceView === watch) deviceView = undefined;
      watch = undefined;
    }
    function close() { hideMap(); closed = true; entry?.close(); }
    try {
      await session();
      const codec = await protocol();
      check();
      const installed = seen => {
        const key = authSigningIdentity(state.auth);
        return Boolean(active() && key && key.publicKey === state.auth.publicKey
          && owned(state, accountId, seen.state.agent_id, world) && presents(seen.state.agent_id));
      };
      entry = firstOwner({ accountId, config, codec, signal, isCurrent: active, deviceInstalled: installed });
      const first = await entry.read();
      check();
      if (!first.deviceControl || !first.control || first.state.status !== "bound") stop("control_elsewhere");
      // Keep the owner panels gated. An installed device may look at
      // the live frame while this exact map and session are still current.
      async function showMap(onLost) {
        await session();
        const seen = await entry.read();
        if (seen.state.agent_id !== first.state.agent_id || !seen.deviceControl
          || !await entry.matchesControlDevice(seen) || !installed(seen)) stop("control_elsewhere");
        await session();
        const agentId = seen.state.agent_id;
        const ticket = { accountId, agentId, auth: state.auth, scope: pixelWorldScope(state) };
        if (!installed(seen) || !surface.focus(agentId) || !current(ticket) || !presents(agentId)) stop("map_wait");
        watch = deviceView = () => {
          if (active() && current(ticket, true) && presents(agentId) && !surface?.failed()) return;
          hideMap();
          onLost();
        };
      }
      return { close, showMap, hideMap, async run(command) {
        await session();
        if (command.kind !== "join") return entry.deviceAction(true, command);
        const seen = await entry.read();
        const proposal = await entry.deviceAction(true, { kind: "resume" });
        const scope = command.confirmed;
        if (!scope || scope.agentId !== proposal.agentId || scope.agentId !== first.state.agent_id
          || scope.expectedEpoch !== proposal.expectedEpoch || scope.generation !== proposal.generation
          || scope.fingerprint !== proposal.fingerprint || scope.generation !== seen.control?.generation
          || scope.fingerprint !== seen.control.current?.device_fingerprint || !await entry.matchesControlDevice(seen))
          stop("control_elsewhere");
        const account = await session();
        if (!installed(seen)) await core.joinHostedAccountWorld(account, { takeover: true, expectedEpoch: scope.expectedEpoch });
        check();
        const ticket = await waitForFrame(accountId, scope.agentId, signal);
        const latest = await entry.read();
        await session();
        if (!sameDeviceScope(seen, latest) || !current(ticket) || !await entry.matchesControlDevice(latest)
          || !installed(latest) || !surface.focus(scope.agentId)) stop("control_elsewhere");
        return { status: "installed" };
      } };
    } catch (error) {
      close();
      throw error;
    }
  }

  async function admit({ accountId, signal, original, devicePanel }) {
    if (!world || !signal || !accountId || disposed || inFlight) return { phase: "world_unavailable" };
    if (devicePanel === true && !original) return openDevices(accountId, signal);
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
      // A new admission supersedes any previously published Owner ticket.
      // Retire it before the first await, including when a later read
      // observes a takeover, a revocation, or cannot verify the device.
      if (admitted) {
        admitted = null;
        publish(null);
      }
      await verifySession();
      const codec = await protocol();
      check();
      entry = firstOwner({ accountId, config, codec, signal, isCurrent: active });
      const seen = await entry.read();
      check();
      const bound = seen.state.status === "bound";
      if (bound && seen.state.control_generation !== "0") {
        // Never synthesize a new Owner, register, or rotate a hosted session
        // based on an account login. Inspect a previously installed device.
        if (original) stop("participant_original_conflict");
        const auth = state.auth;
        const status = await deviceStatus(entry, seen, auth);
        check();
        if (status !== "control_confirmed") return { phase: status };
        const ticket = { accountId, agentId: seen.state.agent_id, auth, scope: pixelWorldScope(state) };
        if (!current(ticket)) stop("control_elsewhere");
        const latest = await entry.read();
        check();
        if (!sameDeviceScope(seen, latest)) stop("participant_binding_required");
        await verifySession();
        check();
        if (await deviceStatus(entry, latest, auth) !== "control_confirmed" || !current(ticket)) stop("control_elsewhere");
        check();
        // Keep the gate visible until a dedicated production path verifies
        // the task fence and quote. Never unlock the Owner session here.
        return { phase: status, remaining: latest.control.current.remaining_batches };
      }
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
