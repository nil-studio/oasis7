import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { BrowserOrthogonalContinue } from "./browser_orthogonal_continue.jsx";
import { continueBrowserOutbox } from "./browser_orthogonal_recovery.js";

vi.mock("./browser_orthogonal_recovery.js", () => ({ continueBrowserOutbox: vi.fn() }));
afterEach(() => { cleanup(); vi.resetAllMocks(); });

it("requires a click and distinguishes pending originals from a reconciled queue", async () => {
  let finish;
  continueBrowserOutbox.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
    .mockResolvedValueOnce("reconciled");
  render(() => <BrowserOrthogonalContinue locale={() => "en"} />);
  const button = screen.getByRole("button", { name: "Continue saved requests" });
  expect(continueBrowserOutbox).not.toHaveBeenCalled();
  fireEvent.click(button);
  expect(button).toBeDisabled();
  finish("pending");
  expect(await screen.findByText(/still need server confirmation/)).toBeVisible();
  fireEvent.click(button);
  expect(await screen.findByText(/No requests remain/)).toBeVisible();
});

it("reports an unknown result without exposing credentials or retrying on teardown", async () => {
  continueBrowserOutbox.mockRejectedValueOnce(new Error("fixture-private-value"))
    .mockImplementationOnce(() => new Promise(() => {}));
  const { unmount } = render(() => <BrowserOrthogonalContinue locale={() => "zh-CN"} />);
  const button = screen.getByRole("button", { name: "继续核对待发请求" });
  fireEvent.click(button);
  expect(await screen.findByText(/无法确认结果/)).toBeVisible();
  expect(document.body.textContent).not.toContain("fixture-private-value");
  fireEvent.click(button);
  const signal = continueBrowserOutbox.mock.calls[1][0];
  unmount();
  expect(signal.aborted).toBe(true);
  expect(continueBrowserOutbox).toHaveBeenCalledTimes(2);
});

it.each([
  ["sign_in_required", /Sign in with the account/],
  ["account_changed", /account changed/],
  ["identity_missing", /No local player identity/],
  ["session_missing", /No saved delegation/],
  ["outbox_uninitialized", /Outbox setup is incomplete/],
  ["outbox_recovery_required", /Outbox could not be verified/],
  ["delegate_pending", /original delegation is awaiting/],
  ["revoke_pending", /original revocation is awaiting/],
  ["legacy_run_active", /hosted run is still active/],
  ["legacy_migration_required", /Hosted execution is still enabled/],
  ["legacy_state_unknown", /Replay is paused/],
  ["reconciled", /Result unconfirmed/],
])("shows only the local guidance for %s without publishing raw failures", async (code, message) => {
  continueBrowserOutbox.mockRejectedValueOnce(Object.assign(new Error("private fixture"), { code }));
  render(() => <BrowserOrthogonalContinue locale={() => "en"} />);
  fireEvent.click(screen.getByRole("button"));
  expect(await screen.findByText(message)).toBeVisible();
  expect(screen.getByRole("button")).toBeEnabled();
  expect(document.body.textContent).not.toContain("private fixture");
  expect(continueBrowserOutbox).toHaveBeenCalledOnce();
});

it("keeps earlier-session evidence separate from retryable current requests", async () => {
  continueBrowserOutbox.mockResolvedValueOnce("old_epoch_proof");
  render(() => <BrowserOrthogonalContinue locale={() => "zh-CN"} />);
  fireEvent.click(screen.getByRole("button"));
  expect(await screen.findByText(/旧会话原件仍需服务端证明/)).toBeVisible();
});
