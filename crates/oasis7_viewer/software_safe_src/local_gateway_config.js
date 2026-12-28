import { createBrowserGameDatabase, createBrowserOwnerIdentity } from "./browser_game_identity.js";

const fail = (code = "invalid_gateway_binding") => {
  throw Object.assign(new Error("invalid local gateway binding"), { code });
};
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
    || location.pathname !== "/" || location.search || location.hash || navigator.serviceWorker?.controller) fail("invalid_gateway_context");
  const response = await fetch("/local-config.json", {
    credentials: "omit", redirect: "error", cache: "no-store", mode: "same-origin", signal: AbortSignal.timeout(5000),
  }).catch(() => { throw Object.assign(new Error("local gateway unreachable"), { code: "read_unavailable" }); });
  const size = Number(response.headers.get("content-length"));
  if (response.status !== 200 || !Number.isInteger(size) || size < 1 || size > 4096
    || response.headers.has("content-encoding")) fail("invalid_gateway_config");
  const raw = await response.arrayBuffer();
  if (raw.byteLength !== size) fail("invalid_gateway_config");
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
    let owner;
    try { owner = await owners.getExisting(scope); }
    catch (error) {
      if (error?.code === "identity_missing") fail("owner_key_missing");
      throw error;
    }
    if (config.ownerPublicKey !== owner.publicKeyHex) fail("owner_key_mismatch");
    return owner;
  } finally { storage.close(); }
}

const LOCAL_GATEWAY_LOCALE_PREFIX = "oasis7.viewer.locale.v1";

export function normalizeLocalGatewayLocale(raw) {
  const value = String(raw || "").trim().toLowerCase();
  if (value === "zh" || value.startsWith("zh-") || value.startsWith("zh_")) return "zh";
  if (value === "en" || value.startsWith("en-") || value.startsWith("en_")) return "en";
  return null;
}

function preferenceSegmentForLocation(loc) {
  const pathname = loc?.pathname || "/";
  return pathname === "/" || pathname === "/viewer.html" ? "viewer" : pathname;
}

export function writeLocalGatewayLocale(locale, win = globalThis.window) {
  const normalized = normalizeLocalGatewayLocale(locale);
  if (!normalized) return null;
  try {
    const segment = preferenceSegmentForLocation(win?.location);
    win?.localStorage?.setItem(`${LOCAL_GATEWAY_LOCALE_PREFIX}:${segment}`, normalized);
  } catch (_) {}
  return normalized;
}

export function readStoredLocalGatewayLocale(win = globalThis.window) {
  try {
    const store = win?.localStorage;
    if (!store) return null;
    const segment = preferenceSegmentForLocation(win?.location);
    for (const candidateKey of [
      `${LOCAL_GATEWAY_LOCALE_PREFIX}:${segment}`,
      `${LOCAL_GATEWAY_LOCALE_PREFIX}:viewer`,
      "oasis7:viewer:ui-locale:viewer",
    ]) {
      const matched = normalizeLocalGatewayLocale(store.getItem(candidateKey));
      if (matched) return matched;
    }
    const rawPrefs = store.getItem("oasis7.viewer.preferences.v1");
    if (rawPrefs) {
      const direct = normalizeLocalGatewayLocale(rawPrefs);
      if (direct) return direct;
      const parsed = JSON.parse(rawPrefs);
      const fromJson = normalizeLocalGatewayLocale(parsed?.uiLocale ?? parsed?.locale);
      if (fromJson) return fromJson;
    }
  } catch (_) {}
  return null;
}

// The loopback enrollment and local gateway servers intentionally forbid query
// strings on `/` (matching `localConfig()` rejecting any `location.search`).
// Resolve UI locale strictly from stored preferences and `navigator.languages`.
export function resolveLocalGatewayLocale(win = globalThis.window) {
  const fromStorage = readStoredLocalGatewayLocale(win);
  if (fromStorage) return fromStorage;
  try {
    const nav = win?.navigator;
    const candidates = Array.isArray(nav?.languages) && nav.languages.length > 0
      ? nav.languages
      : [nav?.language];
    for (const tag of candidates) {
      const matched = normalizeLocalGatewayLocale(tag);
      if (matched) return matched;
    }
  } catch (_) {}
  return "en";
}
