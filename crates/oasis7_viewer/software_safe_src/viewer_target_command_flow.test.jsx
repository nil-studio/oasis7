import { fireEvent, screen, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./pixel_world_host.jsx", () => ({ PixelWorldHost: () => <div data-testid="pixel-world-host" /> }));

let dispose = null;
let core = null;

function samplePlayableSnapshot() {
  return {
    time: 12,
    config: {
      space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 },
    },
    model: {
      agents: {
        "agent-0": {
          id: "agent-0",
          name: "Agent 0",
          location_id: "loc-0",
          pos: { x_cm: 2_900_000, y_cm: 3_450_000, z_cm: 0 },
          resources: { alloy: 3 },
        },
      },
      locations: {
        "loc-0": {
          id: "loc-0",
          name: "Factory Anchor",
          pos: { x_cm: 7_150_000, y_cm: 2_200_000, z_cm: 0 },
          profile: { radius_cm: 55_000 },
          resources: { iron: 0 },
        },
        "loc-1": {
          id: "loc-1",
          name: "Assembly Nexus",
          pos: { x_cm: 4_550_000, y_cm: 1_200_000, z_cm: 0 },
          profile: { radius_cm: 38_000 },
          resources: {},
        },
      },
      agent_player_bindings: {
        "agent-0": "viewer-bound",
      },
      agent_player_public_key_bindings: {
        "agent-0": "oc:pk:viewer-session-key",
      },
    },
  };
}

beforeEach(async () => {
  vi.resetModules();
  window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&hosted_bootstrap=0&locale=en");
  document.body.innerHTML = "";
  core = await import("./legacy_core.js");
  const { mountViewerApp } = await import("./main.jsx");
  await core.initializeSoftwareSafeCore();
  const root = document.createElement("div");
  document.body.appendChild(root);
  dispose = mountViewerApp(root);
  core.state.auth = {
    ...core.state.auth,
    available: true,
    playerId: "viewer-bound",
    publicKey: "oc:pk:viewer-session-key",
    privateKey: "test-private-key",
    source: "local_test_api_ephemeral",
    registrationStatus: "registered",
    runtimeStatus: "registered",
    boundAgentId: "agent-0",
  };
  core.injectSnapshot(samplePlayableSnapshot(), { returnState: false });
});

afterEach(() => {
  dispose?.();
  dispose = null;
  core = null;
  document.body.innerHTML = "";
});

describe("viewer primary rail active state and target-command workflow", () => {
  it("tracks aria-current=location across World, Targets, Command, and Escape back to World", () => {
    const rail = screen.getByRole("navigation", { name: /primary entry section navigation/i });
    const worldLink = within(rail).getByRole("link", { name: "World" });
    const targetsLink = within(rail).getByRole("link", { name: "Targets" });
    const commandLink = within(rail).getByRole("link", { name: "Command" });

    expect(worldLink).toHaveAttribute("aria-current", "location");
    expect(targetsLink).not.toHaveAttribute("aria-current");
    expect(commandLink).not.toHaveAttribute("aria-current");

    fireEvent.click(targetsLink);
    expect(targetsLink).toHaveAttribute("aria-current", "location");
    expect(worldLink).not.toHaveAttribute("aria-current");

    fireEvent.click(commandLink);
    expect(commandLink).toHaveAttribute("aria-current", "location");
    expect(targetsLink).not.toHaveAttribute("aria-current");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(worldLink).toHaveAttribute("aria-current", "location");
    expect(commandLink).not.toHaveAttribute("aria-current");
  });

  it("provides bidirectional one-click handoff between Targets and Command drawers", () => {
    const rail = screen.getByRole("navigation", { name: /primary entry section navigation/i });
    const targetsPanel = document.getElementById("viewer-targets-panel");
    const commandPanel = document.getElementById("viewer-details-panel");

    core.state.selectedKind = null;
    core.state.selectedId = null;
    core.state.selectedObject = null;
    core.requestRender();

    fireEvent.click(within(rail).getByRole("link", { name: "Command" }));
    const selectTargetBtn = within(commandPanel).getByTestId("viewer-command-switch-target");
    expect(selectTargetBtn).toHaveTextContent("Select Target →");

    fireEvent.click(selectTargetBtn);
    expect(window.location.hash).toBe("#viewer-targets-panel");
    expect(document.activeElement).toBe(targetsPanel);

    expect(within(targetsPanel).getByText(/Lock onto an agent or location in Targets first/i)).toBeInTheDocument();
    fireEvent.click(within(targetsPanel).getByTestId("viewer-playthrough-select-agent"));

    expect(within(targetsPanel).queryByText(/Lock onto an agent or location in Targets first/i)).not.toBeInTheDocument();
    const openCommandBtn = within(targetsPanel).getByTestId("viewer-targets-open-command");
    expect(openCommandBtn).toHaveTextContent("Open Command →");

    fireEvent.click(openCommandBtn);
    expect(window.location.hash).toBe("#viewer-details-panel");
    expect(document.activeElement).toBe(commandPanel);
    expect(within(rail).getByRole("link", { name: "Command" })).toHaveAttribute("aria-current", "location");
    expect(within(commandPanel).getByTestId("viewer-command-switch-target")).toHaveTextContent("Switch Target");
  });

  it("distinguishes filter no-match from empty snapshot and clears active filter on Escape before closing Targets", () => {
    const rail = screen.getByRole("navigation", { name: /primary entry section navigation/i });
    const targetsPanel = document.getElementById("viewer-targets-panel");
    const stagePanel = document.getElementById("viewer-stage-panel");

    fireEvent.click(within(rail).getByRole("link", { name: "Targets" }));
    const searchInput = within(targetsPanel).getByLabelText("Filter targets");
    expect(within(targetsPanel).queryByTestId("viewer-clear-entity-search")).not.toBeInTheDocument();

    fireEvent.input(searchInput, { target: { value: "unmatched-query" } });
    expect(within(targetsPanel).getByTestId("viewer-clear-entity-search")).toBeInTheDocument();
    expect(within(targetsPanel).getByText("No agents match the current filter.")).toBeInTheDocument();
    expect(within(targetsPanel).getByText("No locations match the current filter.")).toBeInTheDocument();
    expect(within(targetsPanel).queryByText("No agents in current snapshot.")).not.toBeInTheDocument();

    // IME Escape must not clear the filter or close the drawer.
    fireEvent.keyDown(searchInput, { key: "Escape", isComposing: true });
    expect(searchInput.value).toBe("unmatched-query");
    expect(window.location.hash).toBe("#viewer-targets-panel");

    // First plain Escape clears the active filter while keeping Targets open.
    fireEvent.keyDown(searchInput, { key: "Escape" });
    expect(searchInput.value).toBe("");
    expect(window.location.hash).toBe("#viewer-targets-panel");
    expect(within(targetsPanel).getByText("Agent 0", { selector: ".list-item__title" })).toBeInTheDocument();

    // Second plain Escape when filter is empty closes Targets back to World.
    fireEvent.keyDown(searchInput, { key: "Escape" });
    expect(window.location.hash).toBe("#viewer-stage-panel");
    expect(document.activeElement).toBe(stagePanel);
  });

  it("submits Agent Chat on Ctrl+Enter or Meta+Enter while ignoring plain Enter and IME composition", () => {
    core.applySelection({ kind: "agent", id: "agent-0" });
    const commandPanel = document.getElementById("viewer-details-panel");
    const sendSpy = vi.spyOn(core, "sendAgentChat").mockReturnValue({ ok: true });

    const textarea = within(commandPanel).getByLabelText("Message");
    fireEvent.input(textarea, { target: { value: "Inspect ore stockpile" } });
    expect(within(commandPanel).getByText(/Ctrl \/ ⌘ \+ Enter to send/i)).toBeInTheDocument();

    fireEvent.keyDown(textarea, { key: "Enter" });
    expect(sendSpy).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: "Enter", ctrlKey: true, isComposing: true });
    expect(sendSpy).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: "Enter", ctrlKey: true });
    expect(sendSpy).toHaveBeenCalledTimes(1);
    expect(sendSpy).toHaveBeenLastCalledWith("agent-0", "Inspect ore stockpile");

    fireEvent.keyDown(textarea, { key: "Enter", metaKey: true });
    expect(sendSpy).toHaveBeenCalledTimes(2);
    sendSpy.mockRestore();
  });

  it("renders human-readable locked target names instead of raw kind:id and filters Targets by category tabs", () => {
    const targetsPanel = document.getElementById("viewer-targets-panel");
    const commandPanel = document.getElementById("viewer-details-panel");

    core.applySelection({ kind: "agent", id: "agent-0" });
    expect(targetsPanel.querySelector(".target-lock-bar")).toHaveTextContent("Agent 0");
    expect(targetsPanel.querySelector(".target-lock-bar")).not.toHaveTextContent("agent:agent-0");
    expect(commandPanel.querySelector(".target-lock-bar")).toHaveTextContent("Agent 0");
    expect(commandPanel.querySelector(".target-lock-bar")).not.toHaveTextContent("agent:agent-0");

    const allTab = within(targetsPanel).getByTestId("viewer-targets-tab-all");
    const agentTab = within(targetsPanel).getByTestId("viewer-targets-tab-agent");
    const locTab = within(targetsPanel).getByTestId("viewer-targets-tab-location");

    expect(allTab).toHaveTextContent("All (3)");
    expect(agentTab).toHaveTextContent("Agents (1)");
    expect(locTab).toHaveTextContent("Locations (2)");
    expect(allTab).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(locTab);
    expect(locTab).toHaveAttribute("aria-pressed", "true");
    expect(within(targetsPanel).queryByText("Agent 0", { selector: ".list-item__title" })).not.toBeInTheDocument();
    expect(within(targetsPanel).getByText("Factory Anchor")).toBeInTheDocument();

    fireEvent.click(agentTab);
    expect(agentTab).toHaveAttribute("aria-pressed", "true");
    expect(within(targetsPanel).getByText("Agent 0", { selector: ".list-item__title" })).toBeInTheDocument();
    expect(within(targetsPanel).queryByText("Factory Anchor")).not.toBeInTheDocument();

    fireEvent.click(allTab);
    expect(within(targetsPanel).getByText("Factory Anchor")).toBeInTheDocument();
  });

  it("populates and clears Agent Chat drafts from tactical quick-prompt chips", () => {
    core.applySelection({ kind: "agent", id: "agent-0" });
    const commandPanel = document.getElementById("viewer-details-panel");
    const textarea = within(commandPanel).getByLabelText("Message");

    expect(within(commandPanel).queryByTestId("agent-chat-clear-draft")).not.toBeInTheDocument();
    const firstChip = within(commandPanel).getByTestId("agent-chat-quick-prompt-0");
    fireEvent.click(firstChip);

    expect(textarea.value).toContain("Report your current progress");
    expect(core.state.chatDraft.message).toBe(textarea.value);
    const clearBtn = within(commandPanel).getByTestId("agent-chat-clear-draft");
    expect(clearBtn).toBeInTheDocument();

    fireEvent.click(clearBtn);
    expect(textarea.value).toBe("");
    expect(core.state.chatDraft.message).toBe("");
    expect(within(commandPanel).queryByTestId("agent-chat-clear-draft")).not.toBeInTheDocument();
  });
});
