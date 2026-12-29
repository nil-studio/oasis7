// First protection cannot grant a world lease or authorize ordinary credential management.
import { createBrowserGameDatabase, gameStorageFail as fail } from "./browser_game_identity.js";
import { createBrowserLocalIdentity } from "./browser_local_identity.js";
import { localCapabilities } from "./viewer_local_entry.js";

const validId = id => typeof id === "string" && /^[A-Za-z0-9_-]{16,128}$/.test(id);
const ok = value => value?.api_version === 2 && value.ok === true;
const live = value => Number.isSafeInteger(value) && value > Date.now();
const terminal = phase => ["cancelled", "expired", "exhausted"].includes(phase);

export function createFirstBind({ request, credentials, browserPasskeyOptions, serializePasskey,
  localIdentity: { location = globalThis.location, storage, indexedDB, cryptoImpl } = {} }) {
  return async (intent, accountId, current = () => true, cachedCapabilities) => {
    if (!["protect", "lookup", "cancel", "inspect"].includes(intent) || typeof accountId !== "string" || !accountId) return "unavailable";
    const origin = location.origin;
    const db = storage ?? createBrowserGameDatabase(indexedDB, { strict: true });
    let pending, hasValidPending = false;
    const check = () => {
      if (!current() || location.origin !== origin) fail("changed");
    };
    const session = async () => {
      const s = await request("/session");
      check();
      if (!ok(s) || s.authentication?.state !== "authenticated" || s.account?.account_id !== accountId) fail("changed");
      return s;
    };
    try {
      const advertised = intent === "inspect" ? cachedCapabilities : await request("/capabilities");
      const { namespace } = localCapabilities(advertised, origin);
      check();
      const guard = value => {
        check();
        const c = localCapabilities(value, origin);
        if (!c.session_cookie_present || c.namespace !== namespace || c.first_bind_available !== true
          || value.passkey?.available !== true) fail("unavailable");
      };
      const write = async (path, payload, expires, beforeSend) => {
        const s = await session();
        if (s.account.protection !== "local_only" || s.authentication.method !== "browser_local") fail("changed");
        return request(path, payload, "POST", fresh => {
          guard(fresh);
          if (expires !== undefined && !live(expires)) fail("expired");
          beforeSend?.();
        });
      };
      const store = createBrowserLocalIdentity({ location, namespace, storage: db, cryptoImpl });
      const key = "first-bind-v1:" + JSON.stringify([origin, namespace, accountId]);
      pending = await db.get(key);
      check();
      if (intent === "inspect") return pending != null ? "pending" : "none";
      const clear = async () => {
        await db.update(key, previous => {
          check();
          if (previous?.operation !== pending.operation || previous.publicKey !== pending.publicKey) fail("changed");
          return null;
        });
        pending = null;
        hasValidPending = false;
      };
      const confirmed = async () => {
        if ((await session()).account.protection !== "protected") return "pending";
        try {
          await store.retireProtected(pending.publicKey);
          await clear();
          return "protected";
        } catch { return "cleanup"; }
      };
      if (pending != null) {
        if (!validId(pending.operation) || !/^[a-f0-9]{64}$/.test(pending.publicKey)) fail("changed");
        hasValidPending = true;
        if (intent === "cancel") {
          const cancelled = await write("/ceremonies/" + pending.operation + "/cancel", {});
          if (!ok(cancelled)) return "pending";
          if (terminal(cancelled.phase)) {
            await clear();
            return cancelled.phase;
          }
          if (["consumed", "committed", "operation_committed"].includes(cancelled.phase)) return await confirmed();
          return "pending";
        }
        let result;
        try { result = await request("/operations/" + pending.operation); }
        catch (error) {
          // GC or a lost PREAUTH cookie is never proof of a failed binding.
          if (error.status !== 401 || error.payload?.api_version !== 2 || error.payload.ok !== false
            || error.payload.error_code !== "authentication_failed") throw error;
          const { account } = await session();
          if (account.protection === "protected") return await confirmed();
          if (account.protection !== "local_only" || account.first_bind_pending !== false) return "pending";
          await clear();
          return "not_applied";
        }
        check();
        if (!ok(result)) return "pending";
        if (terminal(result.phase)) {
          await clear();
          return result.phase;
        }
        if (result.phase !== "consumed") return "pending";
        if (result.session_matches !== true) return "sign_in";
        return await confirmed();
      }
      if (intent === "lookup" || intent === "cancel") return "none";
      guard(advertised);
      if (!credentials?.create) return "unavailable";
      const identity = await store.getExisting();
      const action = await write("/actions", { action_type: "first_bind" });
      if (!ok(action) || !validId(action.action_id) || !live(action.expires_at)) fail("invalid");
      const target = { intent: "first_bind", action_id: action.action_id };
      const options = await write("/local-identity/options", { ...target, public_key: identity.publicKeyHex }, action.expires_at);
      check();
      if (!ok(options) || !live(options.expires_at)) fail("invalid");
      const proof = await identity.signChallenge("first_bind", options.challenge);
      const authorized = await write("/local-identity/complete", proof, Math.min(action.expires_at, options.expires_at));
      if (!ok(authorized) || authorized.phase !== "first_bind_authorized" || authorized.action_id !== action.action_id) fail("invalid");
      const started = await write("/passkeys/registration/options", target, action.expires_at);
      check();
      const { ceremony_id, operation_id, expires_at } = started;
      if (!ok(started) || !validId(ceremony_id) || ceremony_id !== operation_id || !live(expires_at)) fail("invalid");
      const publicOptions = browserPasskeyOptions(started.options);
      // One non-secret reference, committed before prompting or sending. Another
      // tab cannot replace this attempt, even if the completion cookie is lost.
      pending = await db.update(key, previous => {
        check();
        if (previous != null) fail("pending");
        return { operation: operation_id, publicKey: identity.publicKeyHex };
      });
      check();
      if (pending?.operation !== operation_id || pending.publicKey !== identity.publicKeyHex) fail("changed");
      hasValidPending = true;
      let credential;
      try {
        credential = await credentials.create(publicOptions);
        if (!credential) fail("cancelled");
      } catch {
        const cancelled = await write("/ceremonies/" + ceremony_id + "/cancel", {});
        if (!ok(cancelled) || !terminal(cancelled.phase)) return "pending";
        await clear();
        return cancelled.phase;
      }
      check();
      let result, dispatched = false;
      try {
        result = await write("/passkeys/registration/complete",
          { ceremony_id, operation_id, response: serializePasskey(credential) },
          Math.min(expires_at, action.expires_at), () => { dispatched = true; });
      } catch (error) {
        // Only the exact local attempt can be released before the final POST.
        if (!dispatched) await clear();
        throw error;
      }
      if (!ok(result) || result.phase !== "account_protected" || result.account?.account_id !== accountId
        || result.account.protection !== "protected") return "pending";
      return await confirmed();
    } catch (error) {
      if (["session_expired", "session_revoked", "account_frozen"].includes(error.code)) return "sign_in";
      if (!hasValidPending && ["changed", "unavailable"].includes(error.code)) return error.code;
      if (hasValidPending || error.code === "pending") return "pending";
      return ["identity_missing", "changed", "unavailable", "expired"].includes(error.code) ? error.code : "failed";
    } finally { if (!storage) db.close(); }
  };
}

export function firstBindNotice(outcome, label) {
  const messages = {
    protected: ["已保护原账号。下次请用通行密钥登录。换机后仍须核对原玩家归属和操作权限。", "Your original account is protected. Use your passkey next time. A new device still needs player and control checks."],
    cleanup: ["已保护原账号，本机旧凭证清理未完成。请使用通行密钥登录。", "Account protected. Local cleanup is incomplete. Use your passkey to sign in."],
    cancelled: ["已取消保护，仍可使用原本机身份。", "Protection cancelled. Your local identity is unchanged."],
    expired: ["保护请求已过期，请核对当前账号后再试。", "Protection expired. Verify the current account before trying again."],
    pending: ["保护结果尚未确认。请核对原操作，不要重复绑定。若登录失效，请用刚创建的通行密钥登录。", "Result unknown. Check the original request without binding again. If signed out, use the new passkey."],
    sign_in: ["请用通行密钥重新登录并核对原账号。不会自动换号或接管世界。", "Sign in with your passkey to verify the original account. No automatic account switch or world takeover."],
    identity_missing: ["找不到原本机凭证。请回到原浏览器，不会创建替代身份。", "Local credential missing. Use the original browser. No replacement identity was created."],
    changed: ["当前账号或身份已变化，保护已停止。请核对登录账号。", "Account or identity changed. Protection stopped. Verify your sign-in."],
    not_applied: ["原账号尚未保护，已确认没有未决绑定。请自行决定是否重新保护。", "The original account is unprotected and no binding is pending. You can choose to try again."],
    none: ["本机没有待核对的保护操作。", "No outstanding protection request on this browser."],
  };
  return label(...(messages[outcome] || ["未能完成保护。请核对账号、原本机凭证和浏览器支持。", "Could not finish protection. Check your account, original local credential and browser support."]));
}

export function renderProtection(root, { account, authentication, capabilities, label, element, button,
  protect, pending, checking, logout }) {
  if (checking) {
    root.append(button(label("核对上次保护结果", "Check original protection result"), () => protect("lookup")));
    if (account.protection === "local_only" && authentication?.method === "browser_local") {
      root.append(button(label("取消未提交的保护挑战", "Cancel unsubmitted protection challenge"), () => protect("cancel")));
    }
  }
  if (account.protection === "local_only" || authentication?.method === "browser_local") {
    const local = account.protection === "local_only";
    root.append(element("p", local
      ? label("当前账号依赖本机凭证。清除浏览器数据或更换设备可能无法找回。保护账号会保留原玩家和进度。", "This account depends on this browser. Clearing its data or changing devices may lose access. Protect it to keep your player and progress.")
      : label("当前会话仍是原本机登录。敏感操作请用通行密钥重新认证。", "This session still uses local authentication. Use your passkey for sensitive actions.")));
    if (local && !checking) {
      const ready = authentication?.state === "authenticated" && authentication.method === "browser_local"
        && capabilities.local_identity?.first_bind_available === true && capabilities.passkey?.available === true;
      root.append(button(label("用通行密钥保护当前账号", "Protect this account with a passkey"), () => protect("protect"), !ready || pending));
    }
    root.append(button(label("退出后切换账号（不会合并）", "Sign out to switch accounts (no merging)"), logout));
    return true;
  }
  return false;
}
