import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { advanceTrial, choices, freshTrial, inventory, readTrial, storeTrial } from "./viewer_first_iron_trial.js";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";
import { createTrialFlow } from "./viewer_first_iron_trial.jsx";
import { mountPasskeyAccount } from "./viewer_passkey_account_module.js";
import { HostedLoginGate } from "./viewer_hosted_login_gate.jsx";
import * as core from "./legacy_core.js";

vi.mock("./viewer_runtime_config_module.js", () => ({ viewerRuntimeConfig: vi.fn() }));
vi.mock("./legacy_core.js", () => ({
  state: { uiLocale: "zh-CN", hostedLogin: {}, hostedAccess: { deployment_mode: "hosted_public_join" },
    auth: { available: false, error: "viewer auth bootstrap is unavailable" } },
  isLocaleZh: locale => locale.startsWith("zh"), disableLegacyHostedSession: vi.fn(),
  joinHostedAccountWorld: vi.fn(), invalidateHostedAccountSession: vi.fn(),
}));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  viewerRuntimeConfig.mockReset();
  vi.unstubAllGlobals();
  sessionStorage.clear();
  localStorage.clear();
});
function mountGate(status = 401, decide) {
  const fetch = vi.fn(async (url, init) => {
    if (url === "https://api.deepseek.com/chat/completions") return decide(init);
    const failure = status === 503 || url.endsWith("/session");
    return { ok: !failure, status: failure ? status : 200,
      json: async () => failure ? { error_code: status === 503 ? "identity_store_unavailable" : "session_expired" }
        : { ok: true, registration_enabled: true, native_key: { available: true }, passkey: { available: true } } };
  });
  vi.stubGlobal("fetch", fetch);
  render(() => <HostedLoginGate />);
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

  function allowByok() {
    vi.stubGlobal("isSecureContext", true);
    viewerRuntimeConfig.mockReturnValue({ deploymentMode: "hosted_public_join", browserGameClient: { byokEnabled: true } });
  }
  function mockDevice(prompt, availability = "available") {
    const destroy = vi.fn();
    const api = { availability: vi.fn(async () => availability), create: vi.fn(async () => ({ prompt, destroy })) };
    vi.stubGlobal("LanguageModel", api);
    return { api, destroy };
  }
  const choose = value => fireEvent.change(screen.getByRole("combobox"), { target: { value } });
  const keyInput = () => screen.getByLabelText("本次使用的 DeepSeek API Key");
  const enterKey = () => fireEvent.input(keyInput(), { target: { value: "trial-fixture" } });
  const pay = /用我的 Key 付费执行/;
  function reply(plan) {
    return new Response(JSON.stringify({ model: "deepseek-flash", choices: [{
      finish_reason: "stop", message: { role: "assistant", content: JSON.stringify({ plan }) },
    }] }));
  }

  it("defaults to local decisions and replans from actual resources without any provider request", async () => {
    allowByok();
    const answers = [["far", "build", "charge", "smelt"], ["charge", "build", "smelt"], ["build", "smelt"], ["smelt"]];
    const prompt = vi.fn(async () => JSON.stringify({ plan: answers.shift() }));
    const { destroy } = mockDevice(prompt);
    const fetch = mountGate();
    click("开始试玩");
    expect(screen.getByRole("combobox")).toHaveValue("device");
    fireEvent.input(await screen.findByRole("textbox"), { target: { value: "多留矿石" } });
    const button = await screen.findByRole("button", { name: "让 R7 执行" });
    expect(prompt).not.toHaveBeenCalled();
    fireEvent.click(button);
    await waitFor(() => expect(readTrial()?.done).toBe(true), { timeout: 4500 });
    const observations = prompt.mock.calls.map(([text]) => JSON.parse(text.split("\n").at(-1)));
    expect(observations.map(s => [s.power, s.ore, s.built, s.charged])).toEqual([
      [12, 0, false, false], [6, 8, false, false], [8, 8, false, true], [8, 8, true, true],
    ]);
    expect(observations.every(s => s.goal === "多留矿石")).toBe(true);
    expect(destroy).toHaveBeenCalledTimes(4);
    expect(fetch.mock.calls.every(([, init]) => init.method === "GET")).toBe(true);
    expect(screen.getAllByRole("listitem")).toHaveLength(4);
    expect(inventory(readTrial())).toEqual({ power: 0, ore: 4 });
    expect(sessionStorage.getItem("oasis7.first-iron.v1")).not.toContain("多留矿石");
    expect(core.joinHostedAccountWorld).not.toHaveBeenCalled();
  });

  it("never switches to a paid provider after a device failure", async () => {
    allowByok();
    const { destroy } = mockDevice(async () => { throw Error("unavailable"); });
    const decide = vi.fn();
    mountGate(401, decide);
    click("开始试玩");
    fireEvent.click(await screen.findByRole("button", { name: "让 R7 执行" }));
    expect(await screen.findByText(/设备 AI 暂不可用/)).toBeVisible();
    expect(screen.getByRole("combobox")).toHaveValue("device");
    expect(decide).not.toHaveBeenCalled();
    expect(destroy).toHaveBeenCalledOnce();
    expect(readTrial()).toEqual(freshTrial());
  });

  it("does not download or auto-fallback and sends only explicitly authorized one-run BYOK", async () => {
    allowByok();
    const { api } = mockDevice(vi.fn(), "downloadable");
    const answers = [["near", "build", "smelt"], ["build", "smelt"], ["smelt"]];
    const decide = vi.fn(async () => reply(answers.shift()));
    mountGate(401, decide);
    click("开始试玩");
    expect(await screen.findByText(/本机 AI 未就绪/)).toBeVisible();
    expect(api.create).not.toHaveBeenCalled();
    choose("byok");
    expect(screen.getByRole("button", { name: pay })).toBeDisabled();
    const input = keyInput();
    enterKey();
    expect(decide).not.toHaveBeenCalled();
    click(pay);
    expect(input).toHaveValue("");
    await waitFor(() => expect(readTrial()?.done).toBe(true), { timeout: 4000 });
    expect(decide).toHaveBeenCalledTimes(3);
    for (const [init] of decide.mock.calls) {
      expect(init).toMatchObject({ credentials: "omit", method: "POST", redirect: "error", headers: { Authorization: "Bearer trial-fixture" } });
      expect(init.body).not.toContain("trial-fixture");
      expect(JSON.parse(init.body)).toMatchObject({ model: "deepseek-flash", max_tokens: 96 });
    }
    expect(JSON.stringify([localStorage, sessionStorage])).not.toContain("trial-fixture");
    click("再玩一次");
    expect(screen.getByRole("combobox")).toHaveValue("device");
    choose("byok");
    expect(keyInput()).toHaveValue("");
  });

  it.each(["manual", "pagehide"])("aborts a paid run and ignores late results on %s", async mode => {
    allowByok();
    let finish;
    const decide = vi.fn(() => new Promise(resolve => { finish = resolve; }));
    mountGate(401, decide);
    click("开始试玩");
    choose("byok");
    enterKey();
    choose("device");
    choose("byok");
    expect(keyInput()).toHaveValue("");
    enterKey();
    click(pay);
    await waitFor(() => expect(decide).toHaveBeenCalledTimes(1));
    if (mode === "manual") click("停止执行");
    else window.dispatchEvent(new Event("pagehide"));
    expect(decide.mock.calls[0][0].signal.aborted).toBe(true);
    finish(reply(["far"]));
    expect(keyInput()).toHaveValue("");
    click(/去近矿/);
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(readTrial().route).toBe("near");
    expect(decide).toHaveBeenCalledTimes(1);
  });

  it.each([
    [() => reply(["near", "smelt"]), /计划不符合/],
    [() => reply(["stop"]), /决定停下/],
    [() => new Response("private-error", { status: 401 }), /未接受这个 Key/],
    [() => new Response("", { status: 503 }), /请求未完成/],
  ])("keeps manual control on invalid plan, stop or provider failure %#", async (respond, message) => {
    allowByok();
    const decide = vi.fn(respond);
    mountGate(401, decide);
    click("开始试玩");
    choose("byok");
    enterKey();
    click(pay);
    expect(await screen.findByText(message)).toBeVisible();
    expect(screen.queryByText(/private-error|trial-fixture/)).toBeNull();
    expect(keyInput()).toHaveValue("");
    expect(readTrial()).toEqual(freshTrial());
    click(/用 1 套/);
    click(/去近矿/);
    click(/冶炼 ·/);
    expect(readTrial().done).toBe(true);
    expect(decide).toHaveBeenCalledTimes(1);
  });
  it.each([[true, null], [true, {}], [true, { byokEnabled: false }], [false, { byokEnabled: true }]])("hides BYOK without a trusted browser deployment %#", async (secure, browserGameClient) => {
    vi.stubGlobal("isSecureContext", secure);
    viewerRuntimeConfig.mockReturnValue({ deploymentMode: "hosted_public_join", browserGameClient });
    mountGate();
    click("开始试玩");
    expect(await screen.findByText(/本机 AI 未就绪/)).toBeVisible();
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(screen.queryByLabelText(/DeepSeek API Key/)).toBeNull();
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
