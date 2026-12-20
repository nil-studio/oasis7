import { createBrowserGameDatabase, createBrowserOwnerIdentity } from "./browser_game_identity.js";
import { assertNoLegacyRun } from "./browser_legacy_run_guard.js";
import { browserControlOrigin, createBrowserControlOperation } from "./orthogonal_browser_control.js";
import { openBrowserDelegatedSession } from "./orthogonal_browser_session.js";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";

// Only the Launcher-injected, pinned world is eligible. No query parameters,
// local settings, endpoint discovery or fallback to the Viewer command socket.
export async function continueBrowserOutbox(signal) {
  const pins = viewerRuntimeConfig().orthogonalContinue;
  if (!pins || !globalThis.isSecureContext) throw new Error("Continue unavailable");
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
  const requireSameAccount = async () => {
    check();
    if (await account() !== accountId) throw Object.assign(new Error("account changed"), { code: "account_changed" });
    check();
  };
  const beforeSend = async kind => {
    await requireSameAccount();
    // Signed reads can still reconcile a receipt during a deployment drain.
    // Every original POST needs fresh exclusion evidence for this account.
    if (kind === "authority" || kind === "resume") return;
    if (kind !== "intent") throw new Error("unexpected Continue operation");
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
    const actor = owner.publicKeyHex.match(/../g).map(byte => parseInt(byte, 16));
    const partitionJson = JSON.stringify({ world: pins.world, service: pins.servicePublicKey, actor });
    session = await budget.bounded(() => openBrowserDelegatedSession({
      endpoint, partitionJson, timeoutMs: budget.remaining(),
    }, owner), late => late.close());
    const status = await budget.bounded(() => session.continueExisting(beforeSend));
    await budget.bounded(requireSameAccount);
    if (status.oldEpochRequiresProof.length) return "old_epoch_proof";
    return status.retained === 0 ? "reconciled" : "pending";
  } finally {
    signal.removeEventListener("abort", close);
    close();
  }
}
