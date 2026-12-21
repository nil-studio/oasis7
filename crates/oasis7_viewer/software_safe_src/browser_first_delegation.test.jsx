import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { BrowserFirstDelegation } from "./browser_first_delegation.jsx";
import { submitFirstBrowserOperation } from "./browser_orthogonal_recovery.js";

vi.mock("./browser_orthogonal_recovery.js", () => ({ submitFirstBrowserOperation: vi.fn() }));
afterEach(() => { cleanup(); vi.resetAllMocks(); });

it("requires separate consent for a local delegation and a paid build, then directs uncertain results to Continue", async () => {
  submitFirstBrowserOperation.mockResolvedValueOnce("registered").mockRejectedValueOnce(new Error("private-value"));
  render(() => <BrowserFirstDelegation tr={(_, en) => en} config={{ world: { world_id: "world" } }}
    accountId="player" entry={{}} approved={{ agentId: "agent" }} />);
  const button = screen.getByRole("button");
  expect(button).toBeDisabled();
  expect(document.body.textContent).toContain("100 ticks · 32");
  const consent = screen.getByRole("checkbox");
  fireEvent.click(consent);
  fireEvent.click(button);
  expect(await screen.findByText(/Sign and submit Smelter/)).toBeDisabled();
  expect(consent).not.toBeChecked();
  expect(submitFirstBrowserOperation.mock.calls.map(args => args[2])).toEqual(["delegate"]);
  fireEvent.click(consent);
  fireEvent.click(button);
  expect(await screen.findByText(/Do not submit another build/)).toBeVisible();
  expect(document.body.textContent).not.toContain("private-value");
  expect(submitFirstBrowserOperation.mock.calls.map(args => args[2])).toEqual(["delegate", "intent"]);
  expect(screen.queryByRole("button")).toBeNull();
});
