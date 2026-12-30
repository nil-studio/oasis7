import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { BrowserByokSurface } from "./browser_byok_surface.jsx";
import { createBrowserOwnerIdentity } from "./browser_game_identity.js";
import { createPasskeyAccountClient, isInvalidAccountSession } from "./viewer_passkey_account_module.js";
import { createScopedEpochTracker } from "./domain_models/scoped_epoch_tracker.js";

function authenticatedAccount(session) {
  const id = session?.account?.account_id;
  if (session?.api_version !== 2 || session.ok !== true) throw new Error("account_response_invalid");
  if (session.authentication?.state === "expired") return null;
  if (session.authentication?.state !== "authenticated") throw new Error("account_response_invalid");
  if (typeof id !== "string" || !id.trim() || id.length > 512) throw new Error("account_response_invalid");
  return id;
}

// The Viewer connection has its own ephemeral signer. Only the durable owner
// for this account, world and genesis can also reopen the Continue partition.
export function BrowserCanonicalEntry(props) {
  const read = value => typeof value === "function" ? value() : value;
  const tr = (cn, en) => String(read(props.locale) || "en").startsWith("zh") ? cn : en;
  const [binding, setBinding] = createSignal(null), [agentId, setAgentId] = createSignal(null);
  const [busy, setBusy] = createSignal(false), [error, setError] = createSignal(""), [errorCode, setErrorCode] = createSignal("");
  const identities = props.identityStore || createBrowserOwnerIdentity();
  const client = props.accountClient || createPasskeyAccountClient();
  const owners = new Map();
  const epochTracker = createScopedEpochTracker();
  let previousModel = null;

  async function refresh() {
    const current = epochTracker.next();
    // Unmount before waiting for the account. Abort old operations and discard
    // consent even if verification never completes or returns the same account.
    setBusy(true); setBinding(null); setAgentId(null); props.onCanonicalAgent?.(null); setError(""); setErrorCode("");
    async function verifyAccount() {
      let account = null;
      try { account = authenticatedAccount(await client.session()); }
      catch (failure) { if (!failure || !isInvalidAccountSession(failure)) throw failure; }
      if (current() && previousModel && previousModel.account !== account) {
        await previousModel.logout();
        previousModel = null;
      }
      return account;
    }
    try {
      const account = await verifyAccount();
      if (!current() || !account) return;
      const config = read(props.config);
      const scope = { worldId: config?.world?.world_id, genesisDigest: config?.world?.genesis_digest, accountId: account };
      if (!scope.worldId || !scope.genesisDigest) throw new Error("game_configuration_invalid");
      const trust = JSON.stringify(config);
      const key = JSON.stringify(scope);
      const player = props.mapPlayer;
      if (player && (player.accountId !== account || player.world !== scope.worldId || !player.agentId))
        throw new Error("account_changed");
      const previous = owners.get(key);
      const identity = (player || previous) ? await identities.getExisting(scope) : await identities.getOrCreate(scope);
      if (!current()) return;
      if (previous && previous !== identity.publicKeyHex) throw new Error("owner_mismatch");
      if (!identity.publicKeyHex || typeof identity.sign !== "function") throw new Error("owner_invalid");
      owners.set(key, identity.publicKeyHex);
      const confirmed = await verifyAccount();
      if (!current()) return;
      if (confirmed !== account || JSON.stringify(read(props.config)) !== trust) throw new Error("account_changed");
      const owner = { publicKey: identity.publicKeyHex, identityId: identity.publicKeyHex, sign: identity.sign };
      if (player !== props.mapPlayer) throw new Error("account_changed");
      if (player) { setAgentId(player.agentId); props.onCanonicalAgent?.(player.agentId); }
      setBinding({ account, config, owner });
    } catch (failure) {
      if (!current()) return;
      setErrorCode(String(failure?.code || failure?.message || "entry_error"));
      setError(failure?.message === "owner_mismatch" || failure?.code === "identity_missing"
        ? tr("本机玩家身份已改变或缺失。请恢复原身份后重试。", "The browser owner identity changed or is missing. Restore the original identity and retry.")
        : tr("未能核对登录或恢复本账号的本机玩家身份。请检查登录与浏览器存储后重试。", "Account or browser owner identity could not be verified. Check sign-in and browser storage, then retry."));
    } finally {
      if (current()) setBusy(false);
    }
  }
  onMount(() => { void refresh(); });
  onCleanup(() => { epochTracker.dispose(); previousModel = null; });
  const participantState = () => {
    if (busy()) return "pending";
    if (agentId()) return "bound";
    if (error()) {
      return ["owner_mismatch", "identity_missing"].includes(errorCode()) ? "recovery_required" : "rejected";
    }
    return "recovery_required";
  };
  const participantStateLabel = () => ({
    pending: tr("待确认", "Pending"),
    bound: tr("已绑定", "Bound"),
    recovery_required: tr("待入场 / 归属恢复", "Entry / Recovery Required"),
    rejected: tr("已拒绝", "Rejected"),
  })[participantState()];
  return <section
    id="viewer-canonical-participant-entry"
    class="stack"
    data-testid="viewer-canonical-participant-entry"
    data-participant-entry-state={participantState()}
    aria-label={tr("普通账号首局入口", "Ordinary account first session")}
  >
    <div class="badge-row">
      <h2>{tr("开始第一座工厂", "Start your first factory")}</h2>
      <span class={`badge ${participantState() === "bound" ? "badge--good" : participantState() === "rejected" ? "badge--warn" : "badge--accent"}`}>
        {participantStateLabel()}
      </span>
    </div>
    <p>{tr("先登录账号，再核对本世界的玩家身份。新账号通过正式参与者入口分配独立玩家身份，已有账号恢复原归属绑定。", "Sign in, then verify your player identity in this world. New accounts receive a dedicated player identity through canonical participant entry, and returning accounts recover their existing binding.")}</p>
    <div class="toolbar">
      <button type="button" disabled={busy()} onClick={() => void refresh()}>{tr("核对登录与玩家身份", "Verify account and player identity")}</button>
      <Show when={!binding() && !busy()}>
        <button
          type="button"
          data-testid="canonical-entry-open-account-menu"
          onClick={() => {
            if (typeof document === "undefined") return;
            const menu = document.querySelector("details.entry-menu");
            if (menu) {
              menu.open = true;
              const accountDetails = menu.querySelector("details");
              if (accountDetails) accountDetails.open = true;
              (menu.querySelector("button, input, summary") || menu)?.focus?.();
            }
          }}
        >
          {tr("打开账号入口", "Open Account Entry")}
        </button>
      </Show>
    </div>
    <Show when={!binding() && !busy() && !error()}><p role="status">{tr("在账号面板登录后，点击上方按钮继续。", "Sign in through the account panel, then use the button above to continue.")}</p></Show>
    <Show when={error()}><p role="alert">{error()}</p></Show>
    <Show keyed when={binding()}>{verified =>
      <BrowserByokSurface {...props.surfaceProps} firstSession={true} delegationPins={props.delegationPins} locale={props.locale} config={verified.config}
        accountId={verified.account} ownerSigner={verified.owner} agentId={agentId}
        onModelLogoutReady={logout => { previousModel = { account: verified.account, logout }; }}
        onCanonicalAgent={id => { setAgentId(id); props.onCanonicalAgent?.(id); return true; }} />
    }</Show>
  </section>;
}
