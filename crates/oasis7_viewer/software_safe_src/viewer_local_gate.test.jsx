import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { HostedLoginGate } from "./viewer_hosted_login_gate.jsx";
import { createViewerLocalEntry } from "./viewer_local_entry.js";
import * as core from "./legacy_core.js";

vi.mock("./legacy_core.js", () => ({
  state: { uiLocale: "zh-CN", hostedLogin: {}, hostedAccess: { deployment_mode: "hosted_public_join" },
    auth: { available: false } },
  isLocaleZh: locale => locale.startsWith("zh"), disableLegacyHostedSession: vi.fn(),
  joinHostedAccountWorld: vi.fn(), invalidateHostedAccountSession: vi.fn(),
}));
vi.mock("./viewer_local_entry.js", async importOriginal => ({
  ...(await importOriginal()), createViewerLocalEntry: vi.fn(),
}));
const click = name => fireEvent.click(screen.getByRole("button", { name }));
const next = name => screen.findByRole("button", { name });
const ready = { phase: "account_ready", accountId: "local-player" };
let active, run, close, admit, caps, posts;

beforeEach(() => {
  active = null; posts = [];
  core.state.uiLocale = "zh-CN";
  caps = { api_version: 2, ok: true, csrf_token: "test", registration_enabled: true, passkey: { available: true },
    local_identity: { available: true, protocol_version: 1, algorithm: "Ed25519", origins: [location.origin],
      namespace: "demo", enrollment_enabled: true, first_bind_available: true, session_cookie_present: false,
      options_path: "/api/public/hosted-account/v2/local-identity/options",
      complete_path: "/api/public/hosted-account/v2/local-identity/complete" } };
  vi.stubGlobal("fetch", vi.fn(async (path, init) => {
    if (init.method !== "GET") posts.push(path);
    const session = path.endsWith("/session");
    const failed = session && !active;
    return { ok: !failed, status: failed ? 401 : 200,
      json: async () => failed ? { api_version: 2, ok: false, error_code: "session_expired" }
        : session ? { api_version: 2, ok: true, authentication: { state: "authenticated" },
          account: { account_id: active, display_name: "Pilot" } } : caps };
  }));
  run = vi.fn(async () => ({ phase: "new_player" }));
  close = vi.fn();
  createViewerLocalEntry.mockImplementation(({ client }) => ({
    run: async action => { await client.capabilities(); return run(action); }, close,
  }));
  admit = vi.fn(async () => ({ phase: "pending" }));
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.clearAllMocks(); });

describe("hosted game entry", () => {
  it.each([["zh-CN", "登录后进入游戏", "使用通行密钥登录"], ["en", "Sign In to Play", "Sign in with passkey"]])(
    "keeps account access without starting a separate game when admission is unavailable (%s)", async (locale, title, label) => {
      core.state.uiLocale = locale;
      render(() => <HostedLoginGate />);
      await waitFor(() => expect(screen.getByRole("button", { name: label })).toBeEnabled());
      expect(screen.getByRole("dialog", { name: title })).toBeVisible();
      expect(screen.queryByRole("button", { name: /试玩|trial/i })).toBeNull();
      expect(posts).toEqual([]);
      expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
      expect(createViewerLocalEntry).not.toHaveBeenCalled();
    },
  );
  it("shows account service errors without creating a new player", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: false, status: 503, json: async () => ({ error_code: "identity_store_unavailable" }) })));
    render(() => <HostedLoginGate />);
    expect(await screen.findByText(/HTTP 503/)).toBeVisible();
    expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
    expect(createViewerLocalEntry).not.toHaveBeenCalled();
  });
  it("never opens the teaching flow or writes on mount and requests one admission only after a confirmed account", async () => {
    let release;
    run.mockImplementationOnce(() => new Promise(resolve => { release = resolve; }));
    render(() => <HostedLoginGate requestAdmission={admit} />);
    expect(screen.queryByText("开始试玩")).toBeNull();
    expect(screen.queryByText("开始游戏")).toBeNull();
    await waitFor(() => expect(run).toHaveBeenCalledWith("inspect"));
    release({ phase: "new_player" });
    const button = await next("开始游戏");
    expect(posts).toHaveLength(0);
    expect(admit).not.toHaveBeenCalled();
    run.mockImplementationOnce(async () => { active = ready.accountId; return ready; });
    fireEvent.click(button); fireEvent.click(button);
    await waitFor(() => expect(admit).toHaveBeenCalledTimes(1));
    expect(run.mock.calls.map(([a]) => a)).toEqual(["inspect", "enroll"]);
    expect(admit.mock.calls[0][0]).toMatchObject({ accountId: ready.accountId });
    expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
    expect(screen.queryByText("开始游戏")).toBeNull();
    expect(screen.queryByText(/已进入世界/)).toBeNull();
  });
  it("traps keyboard focus and keeps the existing account shortcut within this entry", async () => {
    render(() => <HostedLoginGate requestAdmission={admit} openAccount />);
    await waitFor(() => expect(screen.getByRole("button", { name: "使用通行密钥登录" })).toBeEnabled());
    expect(screen.queryByText(/创建账号|开始试玩/)).toBeNull();
    expect(run).not.toHaveBeenCalled();
    click("返回");
    const start = await next("开始游戏");
    const signIn = await next("已有账号登录");
    start.focus();
    fireEvent.keyDown(start, { key: "Tab", shiftKey: true });
    expect(signIn).toHaveFocus();
    fireEvent.keyDown(signIn, { key: "Tab" });
    expect(start).toHaveFocus();
    expect(posts).toHaveLength(0);
  });
  it("sends an existing account through the same adapter and locks retries on uncertain admission", async () => {
    active = ready.accountId;
    render(() => <HostedLoginGate requestAdmission={admit} openAccount />);
    await next("继续游戏");
    click("继续游戏");
    await screen.findByText(/尚未确认/);
    expect(screen.queryByRole("button")).toBeNull();
    expect(admit).toHaveBeenCalledTimes(1);
    expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
    expect(run).not.toHaveBeenCalled();
  });
  it("does not enroll when the deployment cannot protect or accept a local account", async () => {
    caps.local_identity.first_bind_available = false;
    render(() => <HostedLoginGate requestAdmission={admit} />);
    await next("已有账号登录");
    expect(screen.queryByText("开始游戏")).toBeNull();
    expect(admit).not.toHaveBeenCalled();
    expect(posts).toHaveLength(0);
  });
  it("reopens a failed database on explicit inspection without registering or discarding local progress", async () => {
    run.mockResolvedValueOnce({ phase: "indexeddb_unavailable" })
      .mockResolvedValueOnce({ phase: "resume_available" });
    render(() => <HostedLoginGate requestAdmission={admit} />);
    await next("重新核对");
    expect(createViewerLocalEntry).toHaveBeenCalledTimes(1);
    click("重新核对");
    await next("继续游戏");
    expect(close).toHaveBeenCalledTimes(1);
    expect(createViewerLocalEntry).toHaveBeenCalledTimes(2);
    expect(run.mock.calls.map(([action]) => action)).toEqual(["inspect", "inspect"]);
    expect(posts).toHaveLength(0);
    expect(admit).not.toHaveBeenCalled();
  });
  it("rechecks a returning session, blocking a tab that changed accounts", async () => {
    active = "initial";
    run.mockResolvedValue({ phase: "existing_session" });
    render(() => <HostedLoginGate requestAdmission={admit} />);
    await next("继续游戏");
    active = "different";
    click("继续游戏");
    await screen.findByText(/账号已变化/);
    expect(admit).not.toHaveBeenCalled();
    expect(posts).toHaveLength(0);
  });
  it("asks for fresh proof to reconcile a lost request, then requires a separate retry click", async () => {
    run.mockResolvedValueOnce({ phase: "outcome_unknown", nextAction: "resume" })
      .mockResolvedValueOnce({ phase: "enroll_retry" });
    render(() => <HostedLoginGate requestAdmission={admit} />);
    await next("用本机身份核对");
    click("用本机身份核对");
    await next("重试登记");
    expect(run.mock.calls.map(([a]) => a)).toEqual(["inspect", "resume"]);
    click("重试登记");
    await waitFor(() => expect(run).toHaveBeenCalledWith("enroll"));
    expect(admit).not.toHaveBeenCalled();
  });
  it("never automatically resumes, creates an account, or joins after unmount", async () => {
    let release;
    run.mockResolvedValueOnce({ phase: "resume_available" })
      .mockImplementationOnce(() => new Promise(resolve => { release = resolve; }));
    const view = render(() => <HostedLoginGate requestAdmission={admit} />);
    await next("继续游戏");
    expect(run).toHaveBeenCalledTimes(1);
    click("继续游戏");
    await waitFor(() => expect(run).toHaveBeenCalledWith("resume"));
    view.unmount(); active = ready.accountId; release(ready);
    await Promise.resolve();
    expect(close).toHaveBeenCalled();
    expect(admit).not.toHaveBeenCalled();
  });
  it("offers the existing passkey login without a second registration or auto-join", async () => {
    core.state.uiLocale = "en";
    run.mockResolvedValueOnce({ phase: "local_identity_retired", nextAction: "passkey_login" });
    render(() => <HostedLoginGate requestAdmission={admit} />);
    await next("Sign in");
    click("Sign in");
    await waitFor(() => expect(screen.getByRole("button", { name: "Sign in with passkey" })).toBeEnabled());
    expect(screen.queryByText("Create account without email")).toBeNull();
    expect(posts).toHaveLength(0);
    expect(admit).not.toHaveBeenCalled();
  });
  it.each(["entry_unavailable", "local_identity_corrupt", "session_expired", "registration_closed", "outcome_unknown"])(
    "keeps account access on %s, with no implicit recovery or teaching", async phase => {
      run.mockResolvedValue({ phase });
      render(() => <HostedLoginGate requestAdmission={admit} />);
      await next("已有账号登录");
      expect(screen.queryByText(/开始游戏|开始试玩/)).toBeNull();
      expect(posts).toHaveLength(0);
      expect(admit).not.toHaveBeenCalled();
    });
  it.each([["world_full", "世界已满"], ["not_eligible", "暂无进入资格"], ["control_elsewhere", "其他设备"],
    ["unknown", "尚未确认"]])("shows the admission result %s without claiming world access", async (phase, expected) => {
    active = ready.accountId;
    run.mockResolvedValue({ phase: "existing_session" });
    admit.mockResolvedValueOnce({ phase });
    render(() => <HostedLoginGate requestAdmission={admit} />);
    await next("继续游戏");
    click("继续游戏");
    await screen.findByText(new RegExp(expected));
    expect(admit).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("开始游戏")).toBeNull();
    expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
  });
});

it("keeps an issued login behind the map gate and asks explicitly before sending a saved original", async () => {
  active = ready.accountId;
  core.state.auth.available = true;
  try {
    run.mockResolvedValue({ phase: "existing_session" });
    const original = "1".repeat(64);
    admit.mockResolvedValueOnce({ phase: "confirm_original", original }).mockResolvedValueOnce({ phase: "verify_world" });
    render(() => <HostedLoginGate admissionRequired requestAdmission={admit} />);
    fireEvent.click(await next("继续游戏"));
    fireEvent.click(await next("继续原登记"));
    await next("重新核对");
    expect(admit).toHaveBeenCalledTimes(2);
    expect(admit.mock.calls[1][0]).toMatchObject({ accountId: active, original });
    expect(screen.queryByText("开始试玩")).toBeNull();
  } finally { core.state.auth.available = false; }
});

it("does not turn an observed device allowance into map admission, and rechecks expiry", async () => {
  active = ready.accountId;
  run.mockResolvedValue({ phase: "existing_session" });
  admit.mockResolvedValueOnce({ phase: "control_confirmed", remaining: "2" })
    .mockResolvedValueOnce({ phase: "control_inactive" });
  render(() => <HostedLoginGate requestAdmission={admit} />);
  fireEvent.click(await next("继续游戏"));
  await screen.findByText(/剩余 2 批/);
  fireEvent.click(await next("重新核对"));
  await screen.findByText(/没有可用的生产授权/);
  expect(admit.mock.calls[1][0].accountId).toBe(active);
  expect(screen.queryByText("开始游戏")).toBeNull();
  expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
});

describe("formal map enrollment", () => {
  const config = { endpoint: "/api/public/hosted-account/v2", servicePublicKey: "11".repeat(32),
    world: { world_id: "world", genesis_digest: "genesis" }, identity: { service_id: "identity", environment_id: "test", instance_epoch: "1" },
    participantIssuerPublicKey: "22".repeat(32) };
  function host() {
    caps.local_identity.enrollment_recovery = true;
    const original = fetch, phases = { formal_participant_lookup: true, formal_owner_view: true, formal_owner_lookup: true,
      formal_device_control: true, formal_handover: true, formal_first_factory: true, formal_task_create: true,
      formal_goal_publish: true, complete_cold_entry: true, participant_registration: true, participant_recovery: true };
    const info = { api_version: 2, ok: true, schema_revision: 1, identity: config.identity, world: config.world,
      world_service_public_key: config.servicePublicKey, phase_capabilities: phases,
      participant_policy: { ...config.world, authority_source: "governed", available: true, policy: { ...config.world,
        identity_namespace: config.identity, issuer_public_key: config.participantIssuerPublicKey, registry_complete: true, enabled: true } } };
    const discover = vi.fn(async init => {
      expect(init.method ?? "GET").toBe("GET");
      expect(init.redirect).toBe("error");
      return new Response(JSON.stringify(info));
    });
    vi.stubGlobal("fetch", (url, init) => url === config.endpoint + "/entry/discovery" ? discover(init) : original(url, init));
    return { info, phases, discover };
  }
  const mountMap = () => render(() => <HostedLoginGate requestAdmission={admit} mapConfig={config} />);
  it("checks public readiness before displaying start and again before writing", async () => {
    const { phases, discover } = host();
    mountMap();
    const button = await next("开始游戏");
    phases.complete_cold_entry = false;
    fireEvent.click(button);
    await screen.findByText(/暂不开放新登记/);
    expect(discover).toHaveBeenCalledTimes(2);
    expect(run.mock.calls).toEqual([["inspect"]]);
    expect(admit).not.toHaveBeenCalled();
    expect(posts).toEqual([]);
  });
  it("only enters on explicit start after both checks", async () => {
    const { discover } = host();
    mountMap();
    const button = await next("开始游戏");
    expect(run.mock.calls).toEqual([["inspect"]]);
    run.mockImplementationOnce(async () => { active = ready.accountId; return ready; });
    fireEvent.click(button);
    await waitFor(() => expect(admit).toHaveBeenCalledTimes(1));
    expect(discover).toHaveBeenCalledTimes(2);
    expect(run.mock.calls).toEqual([["inspect"], ["enroll"]]);
  });
  it("keeps new enrollment closed without the matching registry or recovery policy", async () => {
    const { info, discover } = host();
    info.participant_policy.policy.identity_namespace = { ...config.identity, instance_epoch: "2" };
    mountMap();
    await screen.findByText(/暂不开放新登记/);
    caps.local_identity.enrollment_recovery = false;
    fireEvent.click(await next("重新核对"));
    await waitFor(() => expect(run).toHaveBeenCalledTimes(2));
    expect(discover).toHaveBeenCalledTimes(1);
    expect(posts).toEqual([]);
  });
  it("never enrolls against unexpected trust", async () => {
    const { info } = host();
    info.world_service_public_key = "33".repeat(32);
    mountMap();
    await screen.findByText(/暂时无法核对入口/);
    expect(posts).toEqual([]);
    expect(screen.queryByText("开始游戏")).toBeNull();
  });
  it("does not require open enrollment for a returning account", async () => {
    const { discover } = host();
    caps.local_identity.enrollment_enabled = false;
    active = ready.accountId;
    run.mockResolvedValueOnce(ready);
    mountMap();
    fireEvent.click(await next("继续游戏"));
    await waitFor(() => expect(admit).toHaveBeenCalledTimes(1));
    expect(discover).not.toHaveBeenCalled();
    expect(posts).toEqual([]);
  });
});
