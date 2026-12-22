import { createBrowserGameDatabase, createBrowserOwnerIdentity } from "./browser_game_identity.js";
import { assertNoLegacyRun, browserAgentLockName } from "./browser_legacy_run_guard.js";
import { browserControlOrigin, createBrowserControlOperation } from "./orthogonal_browser_control.js";
import { openBrowserDelegatedSession } from "./orthogonal_browser_session.js";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";

const reject = code => { throw Object.assign(new Error(code), { code }); };

function exclusive(name, run) {
  if (!navigator.locks?.request) reject("locks_unavailable");
  return navigator.locks.request(name, { mode: "exclusive", ifAvailable: true }, lock => {
    if (!lock) reject("agent_busy");
    return run();
  });
}

export function continueBrowserOutbox(signal) {
  return withBrowserOutbox(signal);
}

// Entry.inspect revalidates the participant and signed owner view. Do not
// derive a player or target from the Viewer selection or the account name.
export function submitFirstBrowserOperation(signal, binding, operation) {
  if (!["delegate", "intent"].includes(operation)) reject("operation_invalid");
  return withBrowserOutbox(signal, binding, operation);
}

export function inspectBrowserResources(signal, binding) {
  return withBrowserOutbox(signal, binding, "view");
}

// Only the Launcher-injected, pinned world is eligible. No query parameters,
// local settings, endpoint discovery or fallback to the Viewer command socket.
async function withBrowserOutbox(signal, binding, operation = "continue") {
  const pins = viewerRuntimeConfig().orthogonalContinue;
  if (!pins || !globalThis.isSecureContext) throw new Error("Continue unavailable");
  const bound = operation !== "continue";
  if (bound && (!binding?.agentId || !binding.accountId || !binding.ownerKey
    || pins.world.world_id !== binding.config?.world?.world_id
    || pins.world.genesis_digest !== binding.config.world.genesis_digest
    || pins.servicePublicKey !== binding.config.servicePublicKey)) reject("binding_changed");
  const endpoint = browserControlOrigin(location.origin);
  const check = () => signal.throwIfAborted();
  const budget = createBrowserControlOperation(endpoint, 30000, { check });
  const account = async () => {
    const reply = await fetch(endpoint + "/api/public/hosted-account/v2/session", {
      signal, credentials: "same-origin", mode: "same-origin", redirect: "error", cache: "no-store",
    });
    if (reply.status === 401) throw Object.assign(new Error("sign-in required"), { code: "sign_in_required" });
    if (!reply.ok) throw new Error("account lookup failed");
    const value = await reply.json();
    const id = value?.account?.account_id;
    if (value?.api_version !== 2 || value.ok !== true || value.authentication?.state !== "authenticated"
      || typeof id !== "string" || !id.trim() || id.length > 512) throw new Error("sign-in required");
    return id;
  };
  const accountId = await budget.bounded(account);
  if (bound && accountId !== binding.accountId) reject("account_changed");
  const requireSameAccount = async () => {
    check();
    if (await account() !== accountId) throw Object.assign(new Error("account changed"), { code: "account_changed" });
    check();
  };
  let playerId;
  const verifyEntry = async () => {
    const verified = await binding.verify();
    if (typeof verified !== "string" || !verified.trim() || (playerId && verified !== playerId)) reject("binding_changed");
    playerId = verified;
  };
  let locked = false;
  const beforeSend = async kind => {
    await requireSameAccount();
    if (operation === "view") {
      if (kind !== "authority" && kind !== "view") reject("operation_invalid");
      return;
    }
    // Signed reads can still reconcile a receipt during a deployment drain.
    // Every original POST needs fresh exclusion evidence for this account.
    if (kind === "authority" || kind === "resume") return;
    if (kind !== (bound ? operation : "intent")) throw new Error("unexpected Continue operation");
    if (!locked) reject("locks_unavailable");
    if (bound) await verifyEntry();
    await assertNoLegacyRun({ signal });
    await requireSameAccount();
  };
  const database = createBrowserGameDatabase();
  let session;
  const close = () => { session?.close(); database.close(); };
  signal.addEventListener("abort", close, { once: true });
  try {
    const owner = await budget.bounded(() => createBrowserOwnerIdentity({ storage: database }).getExisting({
      worldId: pins.world.world_id, genesisDigest: pins.world.genesis_digest, accountId,
    }));
    if (bound && owner.publicKeyHex !== binding.ownerKey) reject("binding_changed");
    const actor = owner.publicKeyHex.match(/../g).map(byte => parseInt(byte, 16));
    const partitionJson = JSON.stringify({ world: pins.world, service: pins.servicePublicKey, actor });
    const run = async () => {
      check();
      if (bound) {
        await budget.bounded(requireSameAccount);
        await budget.bounded(verifyEntry);
      }
      session = await budget.bounded(() => openBrowserDelegatedSession({
        endpoint, partitionJson, timeoutMs: budget.remaining(),
      }, owner, { createNew: operation === "delegate" }), late => late.close());
      if (operation === "view") {
        const snapshot = await budget.bounded(() => session.inspectResources(binding.agentId, beforeSend));
        // Discard the signed response if ownership changed during the read.
        await budget.bounded(verifyEntry);
        await budget.bounded(requireSameAccount);
        return snapshot;
      }
      if (operation === "delegate") {
        await budget.bounded(() => session.registerFirst(beforeSend));
        await budget.bounded(requireSameAccount);
        return "registered";
      }
      const status = await budget.bounded(() => bound
        ? session.executeFirst({ action_id: "build_factory_smelter_mk1", target_agent_id: binding.agentId,
          actor_agent_id: null, player_id: playerId, public_key: null, auth: null }, beforeSend)
        : session.continueExisting(beforeSend));
      await budget.bounded(requireSameAccount);
      if (status.oldEpochRequiresProof.length) return "old_epoch_proof";
      return status.retained === 0 ? "reconciled" : "pending";
    };
    // Continue on a browser without Web Locks is limited to signed reads.
    if (!bound && !navigator.locks?.request) return await run();
    const lockKey = JSON.stringify([pins.world.world_id, pins.world.genesis_digest, pins.servicePublicKey, owner.publicKeyHex]);
    return await exclusive("oasis7:browser-outbox:" + lockKey, async () => {
      locked = true;
      try {
        return await (bound ? exclusive(browserAgentLockName(pins.world, accountId, binding.agentId), run) : run());
      } finally { locked = false; }
    });
  } finally {
    signal.removeEventListener("abort", close);
    close();
  }
}
