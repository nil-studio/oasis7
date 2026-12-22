import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { BrowserFirstDelegation } from "./browser_first_delegation.jsx";
import { inspectBrowserResources, submitFirstBrowserOperation } from "./browser_orthogonal_recovery.js";

vi.mock("./browser_orthogonal_recovery.js", () => ({ inspectBrowserResources: vi.fn(), submitFirstBrowserOperation: vi.fn() }));
afterEach(() => { cleanup(); vi.resetAllMocks(); });

it("requires separate consent for a local delegation and a paid build, then directs uncertain results to Continue", async () => {
  submitFirstBrowserOperation.mockResolvedValueOnce("registered").mockRejectedValueOnce(new Error("private-value"));
  render(() => <BrowserFirstDelegation tr={(_, en) => en} config={{ world: { world_id: "world" } }}
    accountId="player" entry={{}} approved={{ agentId: "agent" }} />);
  const button = screen.getByRole("button", { name: "Register or verify first delegation" });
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
  expect(screen.getAllByRole("button")).toEqual([screen.getByRole("button", { name: "Read signed resources" })]);
});

it("keeps resource reads separate from build consent and discards stale values on failure", async () => {
  inspectBrowserResources.mockResolvedValueOnce({
    view: { commit_tick: "9223372036854775809", electricity: "-3", data: "9223372036854775807" },
    continuation: { retained: 1 },
  }).mockRejectedValueOnce(new Error("private-value"));
  render(() => <BrowserFirstDelegation tr={(_, en) => en} config={{ world: { world_id: "world" } }}
    accountId="player" entry={{}} approved={{ agentId: "agent" }} ownerKey="owner" />);
  const read = screen.getByRole("button", { name: "Read signed resources" });
  const consent = screen.getByRole("checkbox");
  fireEvent.click(consent);
  fireEvent.click(read);
  expect(await screen.findByText(/Commit tick 9223372036854775809 · Electricity -3 · Data 9223372036854775807/)).toBeVisible();
  expect(screen.getByText(/Signed originals are still pending/)).toBeVisible();
  expect(consent).not.toBeChecked();
  expect(inspectBrowserResources.mock.calls[0][1]).toMatchObject({ accountId: "player", agentId: "agent", ownerKey: "owner" });
  fireEvent.click(read);
  expect(await screen.findByText(/Could not verify resources/)).toBeVisible();
  expect(screen.queryByText(/Commit tick/)).toBeNull();
  expect(document.body.textContent).not.toContain("private-value");
  expect(submitFirstBrowserOperation).not.toHaveBeenCalled();
});
