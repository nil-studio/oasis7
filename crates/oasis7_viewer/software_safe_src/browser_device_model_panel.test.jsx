import { render, cleanup, fireEvent, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { BrowserDeviceModelPanel } from "./browser_device_model_panel.jsx";
afterEach(cleanup);
const fixture = (availability = "available") => ({
  subscribe: () => () => {}, snapshot: () => ({ revision: 1, source: "device", phase: "idle", checked: false }),
  availability: vi.fn(async () => availability), probe: vi.fn(async () => ({ source: "device" })),
});
it.each(["downloadable", "downloading", "unavailable"])("does not probe or download when device is %s", async (available) => {
  const session = fixture(available);
  const view = render(() => <BrowserDeviceModelPanel session={() => session} executionReady={true} locale="en" />);
  expect(session.availability).not.toHaveBeenCalled();
  expect(view.queryByLabelText(/key/i)).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Check device capability" }));
  await waitFor(() => expect(session.availability).toHaveBeenCalledOnce());
  await waitFor(() => expect(view.getByRole("button", { name: "Check device capability" })).toBeEnabled());
  expect(view.getByRole("button", { name: "Check local model connection" })).toBeDisabled();
  expect(session.probe).not.toHaveBeenCalled();
});
it("requires readiness, availability and separate local consent; capability is not a probe", async () => {
  const session = fixture(), [ready, setReady] = createSignal(false), stop = vi.fn();
  const view = render(() => <BrowserDeviceModelPanel session={() => session} executionReady={ready} locale="en" onStop={stop} />);
  const check = view.getByRole("button", { name: "Check local model connection" });
  fireEvent.click(view.getByRole("button", { name: "Check device capability" }));
  await view.findByText(/Installed; explicit tool check still required/);
  expect(check).toBeDisabled();
  setReady(true);
  expect(check).toBeDisabled();
  fireEvent.click(view.getByRole("checkbox", { name: /at most two local tool-check calls/ }));
  fireEvent.click(check);
  await waitFor(() => expect(session.probe).toHaveBeenCalledWith(1, { confirmed: true, signal: expect.any(AbortSignal) }));
  fireEvent.click(view.getByRole("button", { name: "Stop device check and new decisions" }));
  expect(stop).toHaveBeenCalledOnce();
});
it("ignores old capability after a provider instance is replaced", async () => {
  const old = fixture(), next = fixture("unavailable"), [session, setSession] = createSignal(old);
  let finish; old.availability.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  const view = render(() => <BrowserDeviceModelPanel session={session} executionReady={true} locale="zh-CN" />);
  fireEvent.click(view.getByRole("button", { name: "检查设备能力" }));
  await waitFor(() => expect(finish).toBeTypeOf("function"));
  setSession(next);
  finish("available");
  await waitFor(() => expect(view.getByText(/尚未检查设备能力/)).toBeTruthy());
  expect(view.getByRole("button", { name: "检查本地模型连接" })).toBeDisabled();
  expect(old.probe).not.toHaveBeenCalled(); expect(next.probe).not.toHaveBeenCalled();
});
