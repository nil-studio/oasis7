import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { advanceTrial, choices, freshTrial, inventory, readTrial, storeTrial } from "./viewer_first_iron_trial.js";
import { nextTrialPlan } from "./viewer_trial_agent.js";
import { createTrialFlow } from "./viewer_first_iron_trial.jsx";
import { mountPasskeyAccount } from "./viewer_passkey_account_module.js";
import { HostedLoginGate } from "./viewer_hosted_login_gate.jsx";
import * as core from "./legacy_core.js";

vi.mock("./legacy_core.js", () => ({
  state: { uiLocale: "zh-CN", hostedLogin: {}, hostedAccess: { deployment_mode: "hosted_public_join" },
    auth: { available: false, error: "viewer auth bootstrap is unavailable" } },
  isLocaleZh: locale => locale.startsWith("zh"), disableLegacyHostedSession: vi.fn(),
  joinHostedAccountWorld: vi.fn(), invalidateHostedAccountSession: vi.fn(),
}));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  sessionStorage.clear();
  localStorage.clear();
});
function mountGate(status = 401, decide) {
  const fetch = vi.fn(async (url, init) => {
    if (url.endsWith("/first-iron/decision")) return decide(JSON.parse(init.body), init);
    const failure = status === 503 || url.endsWith("/session");
    return { ok: !failure, status: failure ? status : 200,
      json: async () => failure ? { error_code: status === 503 ? "identity_store_unavailable" : "session_expired" }
        : { ok: true, registration_enabled: true, native_key: { available: true }, passkey: { available: true } } };
  });
  vi.stubGlobal("fetch", fetch);
  render(() => <HostedLoginGate observeViewerStateRevision={() => {}} />);
  return fetch;
}
const click = name => fireEvent.click(screen.getByRole("button", { name }));
const complete = (...actions) => actions.reduce(advanceTrial, freshTrial());

describe("first iron before signing in", () => {
  it("plays both branches, recovers from low power and returns from account setup", async () => {
    const fetch = mountGate();
    expect(screen.getAllByRole("button")).toHaveLength(2);
    click("开始试玩");
    click(/去远矿/);
    click(/用 1 套/);
    expect(screen.getByText(/还差 2 电/)).toBeVisible();
    click(/展开太阳能板/);
    click(/冶炼 ·/);
    expect(inventory(readTrial())).toEqual({ power: 0, ore: 4 });
    click("保存并进入世界");
    await waitFor(() => expect(screen.getByRole("button", { name: "免邮箱创建账号" })).toBeEnabled());
    expect(screen.queryByText(/过期|bootstrap/)).toBeNull();
    const secret = screen.getByLabelText("私钥种子");
    fireEvent.input(secret, { target: { value: "unsent-test-input" } });
    click("返回试玩");
    expect(secret.value).toBe("");
    click("再玩一次");
    click(/去近矿/);
    click(/用 1 套/);
    click(/冶炼 ·/);
    expect(inventory(readTrial())).toEqual({ power: 2, ore: 0 });
    expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
    for (const [url, init] of fetch.mock.calls) {
      expect(url).toMatch(/\/(session|capabilities)$/);
      expect(init.method).toBe("GET");
    }
  });

  it("keeps account errors visible and the trial playable without a model or service", async () => {
    mountGate(503);
    click("已有账号？登录");
    expect(await screen.findByText(/账号服务暂时不可用/)).toBeVisible();
    click("返回");
    click("开始试玩");
    for (const count of [3, 2, 1]) {
      click("规则提示 · 剩余 " + count);
      await waitFor(() => expect(screen.getByText(/规则提示 · 去近矿/)).toBeVisible());
    }
    expect(screen.getByRole("button", { name: /剩余 0/ })).toBeDisabled();
    expect(readTrial().tips).toBe(0);
    cleanup();
    mountGate();
    click("继续试玩");
    expect(screen.getByRole("button", { name: /剩余 0/ })).toBeDisabled();
  });

  it("ignores impossible actions and corrupted checkpoints", () => {
    const blocked = complete("far", "build", "smelt");
    expect(choices(blocked)).toEqual(["charge"]);
    storeTrial({ ...blocked, done: true });
    expect(readTrial()).toBeNull();
    storeTrial({ ...blocked, tips: 10 });
    expect(readTrial()).toBeNull();
    expect(advanceTrial(blocked, "near")).toBe(blocked);
  });

  function response(plan, remaining = 11, status = 200) {
    return { ok: status === 200, status, json: async () => ({ plan, remaining }) };
  }
  it("delegates only on explicit run and reconsiders every action from fresh inventory", async () => {
    const requests = [];
    const answers = [["far", "build", "charge", "smelt"], ["charge", "build", "smelt"], ["build", "smelt"], ["smelt"]];
    mountGate(401, (body, init) => {
      requests.push({ body, init });
      return response(answers.shift(), 12 - requests.length);
    });
    click("开始试玩");
    expect(screen.getByRole("combobox")).toHaveValue("official");
    fireEvent.input(screen.getByRole("textbox"), { target: { value: "多留矿石" } });
    expect(requests).toHaveLength(0);
    click("让 R7 执行");
    await waitFor(() => expect(readTrial()?.done).toBe(true), { timeout: 4300 });
    expect(requests.map(({ body: { route, built, charged } }) => [route, built, charged])).toEqual([
      [null, false, false], ["far", false, false], ["far", false, true], ["far", true, true],
    ]);
    expect(new Set(requests.map(({ body }) => body.request_id)).size).toBe(4);
    for (const { body, init } of requests) {
      expect(init).toMatchObject({ credentials: "omit", method: "POST", redirect: "error" });
      expect(body).toEqual({ goal: "多留矿石", route: body.route, built: body.built, charged: body.charged, request_id: expect.any(String) });
    }
    expect(screen.getAllByRole("listitem")).toHaveLength(4);
    expect(inventory(readTrial())).toEqual({ power: 0, ore: 4 });
    expect(sessionStorage.getItem("oasis7.first-iron.v1")).not.toContain("多留矿石");
    expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
  });
  it("discards a late response after manual stop", async () => {
    let finish;
    mountGate(401, () => new Promise(resolve => { finish = resolve; }));
    click("开始试玩");
    click("让 R7 执行");
    click("停止执行");
    finish(response(["far"]));
    click(/去近矿/);
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(readTrial().route).toBe("near");
    expect(screen.queryByText(/今日官方剩余/)).toBeNull();
  });
  it.each([
    [response(["near", "smelt"]), /计划不符合/],
    [response(["stop"]), /决定停下/],
    [response([], 0, 429), /今日免费额度/],
    [response([], null, 503), /官方 DeepSeek 暂不可用/],
  ])("leaves control with the player on stop, invalid plan or service failure %#", async (reply, message) => {
    const decide = vi.fn(() => reply);
    mountGate(401, decide);
    click("开始试玩");
    click("让 R7 执行");
    expect(await screen.findByText(message)).toBeVisible();
    expect(readTrial()).toEqual(freshTrial());
    click(/用 1 套/);
    click(/去近矿/);
    click(/冶炼 ·/);
    expect(readTrial().done).toBe(true);
    expect(decide).toHaveBeenCalledTimes(1);
  });
  it("never downloads a device model or silently switches to the official service", async () => {
    const session = { prompt: vi.fn(async () => '{"plan":["smelt"]}'), destroy: vi.fn() };
    const api = { availability: vi.fn(async () => "downloadable"), create: vi.fn(async () => session) };
    vi.stubGlobal("LanguageModel", api);
    const decide = vi.fn();
    mountGate(401, decide);
    click("开始试玩");
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "device" } });
    click("让 R7 执行");
    expect(await screen.findByText(/设备 AI 暂不可用/)).toBeVisible();
    expect(api.create).not.toHaveBeenCalled();
    expect(decide).not.toHaveBeenCalled();
    api.availability.mockResolvedValue("available");
    const ask = () => nextTrialPlan(freshTrial(), "save power", true, new AbortController().signal);
    await expect(ask()).rejects.toThrow("invalid_plan");
    session.prompt.mockResolvedValueOnce('{"plan":["near","build","smelt"]}');
    await expect(ask()).resolves.toEqual(["near", "build", "smelt"]);
    expect(session.destroy).toHaveBeenCalledTimes(2);
  });
});

describe("trial handoff", () => {
  function setup(result, id = "a") {
    const flow = createTrialFlow();
    flow.update(complete("near", "build", "smelt"));
    flow.open("account", true);
    let account = null;
    const finish = async () => { account = { account_id: id }; return result; };
    const client = { capabilities: async () => ({ passkey: { available: true }, registration_enabled: true }),
      session: async () => ({ account }), credentials: async () => ({}), sessions: async () => ({}),
      register: finish, login: finish };
    const root = document.createElement("div");
    const join = vi.fn();
    const form = mountPasskeyAccount(root, { client, onJoinWorld: join, onAccountState: flow.accountChanged,
      beginHandoff: flow.beginHandoff });
    async function submit(name = "免邮箱创建账号") {
      await form.refresh();
      within(root).getByText(name).click();
      await vi.waitFor(() => expect(root.getAttribute("aria-busy")).toBe("false"));
      const message = root.textContent;
      form.dispose();
      return message;
    }
    return { flow, join, submit, root, client, form };
  }
  const success = { phase: "account_registered", account: { account_id: "a" } };
  it("saves once to the confirmed account, leaving takeover explicit", async () => {
    const { flow, submit, join } = setup(success);
    join.mockRejectedValueOnce({ code: "control_elsewhere", payload: { world_session_epoch: 2 } });
    await submit();
    expect(join.mock.calls).toEqual([[{ account_id: "a" }]]);
    expect(readTrial("a").done).toBe(true);
    expect(readTrial()).toBeNull();
    expect(flow.beginHandoff()).toBeNull();
    flow.accountChanged({ signedIn: true, accountId: "b" });
    expect(flow.saved()).toBeNull();
    flow.accountChanged({ signedIn: true, accountId: "a" });
    expect(flow.saved().route).toBe("near");
  });
  it.each([[success, "b"], [{ ...success, next_action: "fresh_authentication" }, "a"],
    [{ ...success, phase: "operation_committed" }, "a"]])("rejects ambiguous or changed identity %#", async (result, id) => {
    const { submit, join } = setup(result, id);
    await submit();
    expect(join).not.toHaveBeenCalled();
    expect(readTrial("a")).toBeNull();
    expect(readTrial("b")).toBeNull();
  });
  it("keeps the normal login path manual and drops a cancelled handoff", async () => {
    const { flow, submit, client, join } = setup({ ...success, phase: "authenticated" });
    const finish = client.login;
    client.login = async () => {
      flow.start();
      return finish();
    };
    await submit("使用通行密钥登录");
    expect(flow.page()).toBe("play");
    expect(flow.trial().done).toBe(true);
    expect(join).not.toHaveBeenCalled();
    expect(readTrial("a")).toBeNull();
  });
  it("reports expiry after an established session and never silently rejoins", async () => {
    const { client, form, root, join } = setup(success);
    client.session = async () => ({ account: { account_id: "a" } });
    await form.refresh();
    expect(root.textContent).toContain("账号已登录");
    client.session = async () => { throw { status: 401, code: "session_expired", endpoint: "/session" }; };
    await form.refresh();
    expect(root.textContent).toContain("已过期");
    form.dispose();
    expect(join).not.toHaveBeenCalled();
  });
  it("preserves the confirmed registration notice through repeated anonymous session checks", async () => {
    const { submit, client, join } = setup({ phase: "operation_committed", next_action: "fresh_authentication" });
    client.session = async () => { throw { status: 401, code: "session_expired", endpoint: "/session" }; };
    const message = await submit();
    expect(message).toContain("账号已创建");
    expect(message).not.toContain("已过期");
    expect(join).not.toHaveBeenCalled();
  });
  it("does not join after backing out or when saving is unavailable", async () => {
    const { flow, submit, join } = setup({ ...success, phase: "authenticated" });
    const previous = flow.beginHandoff();
    flow.start();
    flow.open("account", true);
    expect(previous("a")).toBe(false);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw Error("quota"); });
    await submit("使用通行密钥登录");
    expect(join).not.toHaveBeenCalled();
    expect(flow.saveFailed()).toBe(true);
    expect(flow.trial().done).toBe(true);
  });
});
