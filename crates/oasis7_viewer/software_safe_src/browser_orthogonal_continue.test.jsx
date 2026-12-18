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
