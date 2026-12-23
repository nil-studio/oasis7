import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { DeviceControlPanel } from "./viewer_device_control_panel.jsx";

afterEach(cleanup);

it("displays the quote, sends once on explicit confirmation and distinguishes start from settlement", async () => {
  let pending = false, settled = false;
  const close = vi.fn();
  const run = vi.fn(async cmd => {
    if (cmd.kind === "status") return { current: true, installed: true, agent: "A", world: "W",
      pending, operation: pending ? "op" : undefined,
      control: { logical_tick: "12", generation: "2", proof_until_tick: "28" } };
    if (cmd.kind === "scope") return { task_id: "smelt", factories: ["foundry"] };
    if (cmd.kind === "preview") return { kind: "produce", request: { factory_id: "foundry" }, world: "W", genesis: "genesis",
      summary: { power: "8", duration: 3, consume: [{ kind: "ore", amount: 4 }], produce: [{ kind: "iron", amount: 1 }] } };
    if (cmd.kind === "confirm") { pending = true; return { operation: "op" }; }
    if (cmd.kind === "lookup") {
      pending = !settled;
      return { status: "committed", committed_tick: "15", generation: "2",
        delivery: settled ? { status: "settled", produce: [{ kind: "iron", amount: 1 }] } : { status: "unconfirmed" } };
    }
    throw new Error("unexpected command");
  });
  const showMap = vi.fn(), hideMap = vi.fn();
  const ui = render(() => <DeviceControlPanel accountId="account" open={async () => ({ close, run, showMap, hideMap })} t={zh => zh} />);
  const press = async name => {
    const button = await screen.findByRole("button", { name });
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
  };
  await press("在地图上查看机器人");
  await screen.findByRole("button", { name: "返回生产面板" });
  expect(showMap).toHaveBeenCalledOnce();
  expect(screen.queryByRole("button", { name: "查看原任务和工厂" })).toBeNull();
  await press("返回生产面板");
  expect(hideMap).toHaveBeenCalledOnce();
  await press("查看原任务和工厂");
  await press("核价 · 一批铁锭");
  await screen.findByText(/ore × 4 → iron × 1/);
  expect(run.mock.calls.some(([cmd]) => cmd.kind === "confirm")).toBe(false);
  await press("确认生产一批");
  await press("查原单与结算");
  await screen.findByText(/已开工，结算待核对/);
  expect(screen.queryByText(/已结算/)).toBeNull();
  settled = true;
  await press("查原单与结算");
  await screen.findByText(/已结算 · iron × 1/);
  expect(run.mock.calls.filter(([cmd]) => cmd.kind === "confirm")).toHaveLength(1);
  ui.unmount();
  expect(close).toHaveBeenCalledOnce();
});
