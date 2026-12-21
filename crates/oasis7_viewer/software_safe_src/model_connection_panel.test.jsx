import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ModelConnectionPanel } from "./model_connection_panel.jsx";
function capabilities() {
  return { ok: true, enabled: true, authenticated: true, presets: [{ id: "deepseek-v1", model_id: "deepseek-chat" }] };
}
const connection = () => ({ id: "connection-1", version: 1, preset_id: "deepseek-v1", state: "ready", run_state: "idle", expires_at_ms: Date.now() + 120000, absolute_expires_at_ms: Date.now() + 7200000, calls_spent: 0, tokens_reserved: 0 });
function client(items = [connection()], cap = capabilities()) {
  return {
    capabilities: vi.fn(async () => cap),
    list: vi.fn(async () => items),
    read: vi.fn(async (value) => value),
    stop: vi.fn(async (value) => ({ ...value, version: value.version + 1, run_state: "stopped" })),
    forget: vi.fn(async (value) => ({ ...value, version: value.version + 1, state: "revoked", run_state: "stopped" })),
  };
}
function panel(api, locale = "en") { const result = render(() => <ModelConnectionPanel client={api} locale={locale} />); result.container.querySelector("details").open = true; return result; }
afterEach(() => { cleanup(); vi.useRealTimers(); });
describe("model connection panel", () => {
 it("hides retired management without losing access to a draining instance", async () => {
  const api = client([{ ...connection(), run_state: "running" }]);
  api.capabilities.mockResolvedValueOnce({ ok: true, enabled: false, authenticated: false,
    executor_available: false, reason: "deployment_unavailable" });
  const view = panel(api);
  await waitFor(() => expect(view.container.querySelector("details")).toBeNull());
  expect(api.list).not.toHaveBeenCalled();
  document.dispatchEvent(new Event("visibilitychange"));
  await waitFor(() => expect(view.container.textContent).toContain("Executor running"));
  expect(api.list).toHaveBeenCalledOnce();
 });
 it("does not query connections for a disabled or unauthenticated deployment", async () => {
  for (const patch of [{ enabled: false }, { authenticated: false }]) {
   const api = client([], { ...capabilities(), ...patch }); const result = panel(api);
   await waitFor(() => expect(api.capabilities).toHaveBeenCalled());
   expect(result.queryByRole("combobox", { name: "Session connections" })).toBeNull();
   expect(api.list).not.toHaveBeenCalled(); cleanup();
  }
 });
 it("shows an active run without also claiming it has not started", async () => {
  const api = client([{ ...connection(), run_state: "running", execution: { phase: "running" } }]);
  const result = panel(api);
  await waitFor(() => expect(result.container.textContent).toContain("Executor running"));
  expect(result.container.textContent).not.toContain("Run in progress");
  expect(result.container.textContent).not.toContain("not started");
 });
 it("keeps Stop and Forget distinct and refreshes CAS conflicts without an automatic retry", async () => {
  const api = client(); api.stop.mockRejectedValueOnce({ code: "version_conflict" }); const result = panel(api, "zh");
  await waitFor(() => expect(result.getByRole("button", { name: "停止新决策" })).toBeTruthy());
  fireEvent.click(result.getByRole("button", { name: "停止新决策" }));
  await waitFor(() => expect(api.list).toHaveBeenCalledTimes(2));
  expect(result.getByRole("alert").textContent).toContain("其他页面");
  expect(api.stop).toHaveBeenCalledOnce(); expect(api.forget).not.toHaveBeenCalled();
  fireEvent.click(result.getByRole("button", { name: "断开并忘记" }));
  await waitFor(() => expect(api.forget).toHaveBeenCalledTimes(1));
  expect(api.forget.mock.calls[0][0]).toMatchObject({ id: "connection-1", version: 1 });
  await waitFor(() => expect(result.container.textContent).toContain("已断开并忘记 · 已停止新决策"));
  expect(result.container.textContent).not.toContain("会话已过期");
 });

});

it.each([
 ["en", "New decisions stopped", "Call budget used / tokens reserved"],
 ["zh", "已停止新决策", "已占用调用预算 / token"],
])("shows management status and budget without legacy results in %s", async (locale, status, budget) => {
 const api = client([{
  ...connection(), run_state: "stopped", calls_spent: 3, tokens_reserved: 7,
  execution: { phase: "finished", reason: "model_failed", model_failure: "output_limit", successful_effects: 42 },
 }]);
 const result = panel(api, locale);
 await waitFor(() => expect(result.container.textContent).toContain(status));
 expect(result.container.textContent).toContain(budget + ": 3 / 7");
 expect(result.container.textContent).not.toMatch(/Model call did not complete|模型调用未完成|Model output reached|模型输出达到|Confirmed effects|已确认效果|42/);
});

it.each([
 ["stopped", "running", "Executor running"],
 ["stopped", "unknown", "Status unknown"],
 ["running", "unknown", "Executor running"],
])("does not present %s with %s evidence as safely stopped", async (run_state, phase, label) => {
 const result = panel(client([{ ...connection(), run_state, execution: { phase } }]));
 await waitFor(() => expect(result.container.textContent).toContain(label));
 expect(result.container.textContent).not.toContain("New decisions stopped");
 expect(result.getByRole("button", { name: "Stop new decisions" })).toBeEnabled();
});

it("does not present a stopped worker with an unknown connection state as safe", async () => {
 const result = panel(client([{ ...connection(), state: "unknown", run_state: "stopped" }]));
 await waitFor(() => expect(result.container.textContent).toContain("Status unknown · Status unknown"));
 expect(result.getByRole("button", { name: "Stop new decisions" })).toBeEnabled();
 expect(result.getByRole("button", { name: "Disconnect and forget" })).toBeEnabled();
});

it("keeps a known connection manageable when paginated history changes", async () => {
 const api=client(); api.read=vi.fn(async(value)=>({...value,version:2}));
 const result=panel(api); await waitFor(()=>expect(result.container.textContent).toContain("Model ready"));
 api.list.mockRejectedValueOnce({code:"list_changed"});
 fireEvent.click(result.getByRole("button",{name:"Refresh connection status"}));
 await waitFor(()=>expect(api.read).toHaveBeenCalledTimes(1));
 expect(result.getByRole("alert").textContent).toContain("list changed");
 fireEvent.click(result.getByRole("button",{name:"Disconnect and forget"}));
 await waitFor(()=>expect(api.forget).toHaveBeenCalledWith(expect.objectContaining({version:2})));
});

it("drops a last-known connection after an authoritative ownership denial", async () => {
 const api=client(); api.read=vi.fn(async()=>{throw {status:404,code:"request_failed"};});
 const result=panel(api); await waitFor(()=>expect(result.container.textContent).toContain("Model ready"));
 api.list.mockRejectedValueOnce({code:"list_changed"});
 fireEvent.click(result.getByRole("button",{name:"Refresh connection status"}));
 await waitFor(()=>expect(api.read).toHaveBeenCalledTimes(1));
 expect(result.container.textContent).not.toContain("Model ready");
 expect(result.queryByRole("button",{name:"Disconnect and forget"})).toBeNull();
});

it("recovers the full inventory on the next successful refresh", async () => {
 const api = client();
 const result = panel(api);
 await waitFor(() => expect(result.container.textContent).toContain("Model ready"));
 api.list.mockRejectedValueOnce({ code: "list_changed" });
 fireEvent.click(result.getByRole("button", { name: "Refresh connection status" }));
 await waitFor(() => expect(result.getByRole("alert").textContent).toContain("list changed"));
 api.list.mockResolvedValueOnce([{ ...connection(), id: "new-connection", run_state: "running" }]);
 fireEvent.click(result.getByRole("button", { name: "Refresh connection status" }));
 await waitFor(() => expect(result.container.textContent).toContain("Executor running"));
 expect(result.queryByRole("alert")).toBeNull();
});

it("management-only keeps legacy Stop/Forget while excluding paid controls and lease renewal", async () => {
 vi.useFakeTimers();
 const api = client([{ ...connection(), expires_at_ms: Date.now() + 2000, run_state: "running" }], { ok:true,enabled:true,authenticated:true,presets:[] });
 const result = render(() => <ModelConnectionPanel client={api} locale="en" />);
 await vi.advanceTimersByTimeAsync(0);
 expect(api.list).toHaveBeenCalledOnce();
 expect(result.container.querySelector("form")).toBeNull();
 expect(result.container.querySelector("input[type=password]")).toBeNull();
 expect(result.queryByRole("button", { name:"Test connection" })).toBeNull();
 expect(result.queryByRole("button", { name:"Confirm start" })).toBeNull();
 expect(result.queryByText(/Consent to a bounded/)).toBeNull();
 await vi.advanceTimersByTimeAsync(5000);
 expect(api.list).toHaveBeenCalledOnce();
 expect(api.read).not.toHaveBeenCalled();
 fireEvent.click(result.getByRole("button", { name:"Stop new decisions" }));
 await vi.advanceTimersByTimeAsync(0);
 expect(api.stop).toHaveBeenCalledOnce();
 fireEvent.click(result.getByRole("button", { name:"Disconnect and forget" }));
 await vi.advanceTimersByTimeAsync(0);
 expect(api.forget).toHaveBeenCalledOnce();

});
