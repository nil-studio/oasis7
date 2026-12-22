import { createBrowserGameDatabase, createBrowserOwnerIdentity } from "./browser_game_identity.js";

const fail = () => { throw new Error("invalid local gateway binding"); };
const exact = (value, keys) => value && typeof value === "object" && !Array.isArray(value)
  && Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key));
const identifier = value => typeof value === "string" && value.trim() === value && value.length > 0
  && new TextEncoder().encode(value).length <= 512 && !/[\u0000-\u001f\u007f]/.test(value);
const key = value => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);

export function validateLocalConfig(value, enroll) {
  const common = ["playerId", "agentId", "servicePublicKey"];
  if (!exact(value, common.concat(enroll ? ["enroll", "worldId"] : ["world", "ownerPublicKey"]))
    || !key(value.servicePublicKey) || !identifier(value.playerId) || !identifier(value.agentId)
    || new TextEncoder().encode(value.agentId).length > 256) fail();
  if (enroll) {
    if (value.enroll !== true || !identifier(value.worldId)) fail();
  } else {
    if (!key(value.ownerPublicKey) || !exact(value.world, ["world_id", "genesis_digest"])
      || !identifier(value.world.world_id) || !identifier(value.world.genesis_digest)) fail();
    Object.freeze(value.world);
  }
  return Object.freeze(value);
}

// Never accept a URL-supplied endpoint, world, actor or service key. Enrollment
// is the only use of the Launcher fragment; it must already have been removed.
export async function localConfig(enroll = false) {
  if (window !== window.top || !isSecureContext || location.protocol !== "https:"
    || !["127.0.0.1", "[::1]"].includes(location.hostname)
    || location.pathname !== "/" || location.search || location.hash || navigator.serviceWorker?.controller) fail();
  const response = await fetch("/local-config.json", {
    credentials: "omit", redirect: "error", cache: "no-store", mode: "same-origin", signal: AbortSignal.timeout(5000),
  }).catch(() => { throw Object.assign(new Error("local gateway unreachable"), { code: "read_unavailable" }); });
  const size = Number(response.headers.get("content-length"));
  if (response.status !== 200 || !Number.isInteger(size) || size < 1 || size > 4096
    || response.headers.has("content-encoding")) fail();
  const raw = await response.arrayBuffer();
  if (raw.byteLength !== size) fail();
  return validateLocalConfig(JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw)), enroll);
}

export async function localOwner(config) {
  // Genesis is derived *after* the owner is bound. Use the pre-genesis service
  // identity for key lookup; the outbox still uses the complete genesis digest.
  const scope = {
    worldId: config.world?.world_id ?? config.worldId,
    genesisDigest: "local-service:" + config.servicePublicKey,
    accountId: config.playerId,
  };
  const storage = createBrowserGameDatabase(undefined, { strict: true });
  try {
    const owners = createBrowserOwnerIdentity({ storage });
    if (config.enroll === true) return await owners.getOrCreate(scope);
    const owner = await owners.getExisting(scope);
    if (config.ownerPublicKey !== owner.publicKeyHex) fail();
    return owner;
  } finally { storage.close(); }
}
