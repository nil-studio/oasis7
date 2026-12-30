import { fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as core from "./domain_models/viewer_state_selectors.js";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { ReprioritizeActionForm } from "./reprioritize_action_form.jsx";
import { TargetListWindow } from "./target_list_window.jsx";
import { TargetsBeaconsCrisesSection } from "./targets_beacons_crises_section.jsx";
import { FacilityTacticalCard } from "./viewer_command_tactical_cards.jsx";
import { LiveControlStatus } from "./viewer_live_control_status.jsx";
import { tr } from "./viewer_i18n.js";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";

describe("Slice UX-12 (#11637): Stage-to-Command Execution Loop, Focus Command Isolation, Reprioritize Lock & Target Pan Sync (X1-X6)", () => {
  beforeEach(() => {
    core.state.selectedKind = "agent";
    core.state.selectedId = "agent-a";
    core.state.chatHistory = [];
    core.state.chatDraft = { agentId: "agent-a", message: "", dirty: false };
    core.state.lastChatFeedback = null;
    core.state.lastPromptFeedback = null;
  });

  it("X1 & X2: isolates per-agent drafts & feedback in Focus Command Surface, preserves restored draft across pre-send failures, and offers 1-click bound-agent unlock CTA", () => {
    const [activeSel, setActiveSel] = createSignal({ kind: "agent", id: "agent-a" });
    core.state.auth = {
      playerId: "player-1",
      boundAgentId: "agent-a",
      source: "hosted_player_session",
      registrationStatus: "registered",
      runtimeStatus: "ready",
    };
    core.state.snapshot = {
      model: {
        agents: {
          "agent-a": { id: "agent-a", label: "Alpha Unit" },
          "agent-b": { id: "agent-b", label: "Bravo Unit" },
        },
        locations: {},
        agent_player_bindings: {
          "agent-a": "player-1",
          "agent-b": "player-1",
        },
      },
      player_gameplay: {},
    };
    core.state.lastChatFeedback = {
      id: 91,
      agentId: "agent-a",
      stage: "error",
      reason: "Alpha channel timeout",
      code: "chat_timeout",
    };

    const authSpy = vi.spyOn(core, "buildAuthSurfaceModel").mockImplementation(() => ({
      capabilities: {
        agent_chat: activeSel().id === "agent-a"
          ? { enabled: true, reason: "" }
          : { enabled: false, reason: "Selected agent is not bound for direct chat." },
      },
    }));
    const inFlightSpy = vi.spyOn(core, "isAgentChatInFlight").mockReturnValue(false);
    const sendSpy = vi.spyOn(core, "sendAgentChat").mockReturnValue({
      ok: false,
      reason: "agent_chat rate limit active",
    });

    const view = render(() => (
      <div id="viewer-focus-command-drawer">
        <PixelWorldFocusCommandSurface
          locale={() => "en"}
          selection={activeSel}
          renderState={() => ({ locations: [], agents: [{ id: "agent-a" }, { id: "agent-b" }] })}
          onSelect={(sel) => setActiveSel(sel)}
        />
      </div>
    ));
    assertSurfaceInvariants(view.container);

    // Empty draft disables Send button
    const sendBtn = view.container.querySelector('[data-chat-send="1"]');
    const textarea = view.container.querySelector("#agent-chat-message");
    expect(sendBtn).toBeDisabled();

    // Typing a draft for agent-a enables Send; synchronous rejection surfaces role="alert"
    fireEvent.input(textarea, { target: { value: "Hold northern ridge" } });
    expect(sendBtn).not.toBeDisabled();
    fireEvent.click(sendBtn);
    expect(sendSpy).toHaveBeenCalledWith("agent-a", "Hold northern ridge");
    expect(screen.getByRole("alert")).toHaveTextContent("agent_chat rate limit active");
    expect(textarea).toHaveAttribute("aria-invalid", "true");

    // Agent A's feedback card is visible on Agent A
    expect(view.container.textContent).toContain("Code: chat_timeout");

    // Switching to Agent B hides Agent A's feedback & draft, links aria-describedby, and renders Switch to bound agent CTA
    fireEvent.click(view.container.querySelector('[data-focus-agent-pill="agent-b"]'));
    expect(activeSel()).toEqual({ kind: "agent", id: "agent-b" });
    expect(textarea.value).toBe("");
    expect(view.container.textContent).not.toContain("Code: chat_timeout");
    expect(textarea).toHaveAttribute("aria-describedby", "focus-chat-disabled-reason");

    // Simulate core clearing shared draft on target switch; returning to agent-a restores cached draft
    core.state.chatDraft = { agentId: "agent-b", message: "", dirty: false };
    const switchBoundBtn = view.getByTestId("focus-switch-bound-agent");
    fireEvent.click(switchBoundBtn);
    expect(activeSel()).toEqual({ kind: "agent", id: "agent-a" });
    expect(textarea.value).toBe("Hold northern ridge");

    // Enqueued async send preserves restored draft if pre-send registration/signing fails before onAfterSend
    sendSpy.mockImplementationOnce(() => {
      core.state.lastChatFeedback = { id: 102, agentId: "agent-a", stage: "registering" };
      return { ok: true, feedback: { id: 102, agentId: "agent-a", stage: "registering" } };
    });
    fireEvent.click(sendBtn);
    expect(core.state.chatDraft.message).toBe("Hold northern ridge");
    core.state.lastChatFeedback = { id: 102, agentId: "agent-a", stage: "error", reason: "signing failed" };
    core.requestRender();
    expect(textarea.value).toBe("Hold northern ridge");

    // Once onAfterSend transmits ("sent") and clears shared draft, cached per-agent draft clears too
    sendSpy.mockImplementationOnce(() => {
      core.state.lastChatFeedback = { id: 103, agentId: "agent-a", stage: "sent" };
      core.state.chatDraft.message = "";
      core.state.chatDraft.dirty = false;
      return { ok: true, feedback: { id: 103, agentId: "agent-a", stage: "sent" } };
    });
    fireEvent.click(sendBtn);
    expect(textarea.value).toBe("");

    authSpy.mockRestore();
    inFlightSpy.mockRestore();
    sendSpy.mockRestore();
    view.unmount();
  });

  it("X3: locks ReprioritizeActionForm during pending stage, supports Ctrl+Enter submit, and preserves in-flight keyed tracker across target switches", () => {
    const [revision, setRevision] = createSignal(0);
    const [targetId, setTargetId] = createSignal("agent-a");
    core.state.snapshot = {
      model: {
        agent_prompt_profiles: {
          "agent-a": { short_term_goal_override: "Old goal", system_prompt_override: "", long_term_goal_override: "" },
          "agent-b": { short_term_goal_override: "", system_prompt_override: "", long_term_goal_override: "" },
        },
      },
    };
    const sendPromptSpy = vi.spyOn(core, "sendPromptControl").mockReturnValue({
      ok: true,
      feedback: { id: 501, action: "prompt_apply", agentId: "agent-a", requestId: "req-501" },
    });
    const epochSpy = vi.spyOn(core, "selectAuthorityEpoch").mockReturnValue("ep-1");

    const view = render(() => (
      <ReprioritizeActionForm
        action={{ actionId: "reprioritize", label: "Reprioritize goal", targetAgentId: targetId() }}
        locale="en"
        tr={tr}
        observeState={revision}
      />
    ));
    assertSurfaceInvariants(view.container);

    fireEvent.click(view.getByTestId("viewer-available-action-reprioritize"));
    const goalInput = screen.getByLabelText("Replacement short-term goal");
    fireEvent.input(goalInput, { target: { value: "Secure alloy convoy" } });

    // Ctrl+Enter submits once
    fireEvent.keyDown(goalInput, { key: "Enter", ctrlKey: true });
    expect(sendPromptSpy).toHaveBeenCalledTimes(1);

    // Stage "pending" keeps submit & cancel locked
    core.state.lastPromptFeedback = {
      id: 501,
      action: "prompt_apply",
      agentId: "agent-a",
      requestId: "req-501",
      stage: "pending",
    };
    setRevision((n) => n + 1);
    expect(screen.getByRole("button", { name: "Apply new goal" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();

    // Switching targetAgentId while agent-a is in-flight closes editor without wiping agent-a's keyed pending tracker
    setTargetId("agent-b");
    setTargetId("agent-a");
    fireEvent.click(view.getByTestId("viewer-available-action-reprioritize"));
    expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();

    // Late rejection for req-501 surfaces cleanly on agent-a
    core.state.lastPromptFeedback = {
      id: 501,
      action: "prompt_apply",
      agentId: "agent-a",
      requestId: "req-501",
      stage: "rejected",
      reason: "Epoch expired",
    };
    setRevision((n) => n + 1);
    expect(screen.getByRole("alert")).toHaveTextContent("Epoch expired");

    sendPromptSpy.mockRestore();
    epochSpy.mockRestore();
    view.unmount();
  });

  it("X4, X5 & X6: pans stage on crisis/beacon card click, avoids double applySelection in tactical cards, and exposes cross-page Locate Selected + LiveControlStatus recovery cue", () => {
    const panEvents = [];
    const onPan = (ev) => panEvents.push(ev.detail);
    window.addEventListener("oasis7:pixel-world-pan-to-entity", onPan);
    const applySpy = vi.spyOn(core, "applySelection").mockImplementation(() => ({ kind: "location", id: "loc-1" }));

    // X5: FacilityTacticalCard custom onSelectTarget does NOT double-call core.applySelection
    core.state.snapshot = {
      model: {
        locations: {
          "loc-1": { id: "loc-1", name: "Alpha Hub", pos: { x_cm: 1200, y_cm: 1200 } },
        },
        agents: {},
      },
      player_gameplay: {},
    };
    const customSelect = vi.fn();
    const tacView = render(() => (
      <FacilityTacticalCard
        module={() => ({ id: "fac-1", kind: "factory", label: "Smelter", location_id: "loc-1", pos: { x_cm: 1000, y_cm: 1000 } })}
        locale={() => "en"}
        renderState={() => ({ locations: [{ id: "loc-1", label: "Alpha Hub", pos: { x_cm: 1200, y_cm: 1200 } }], agents: [] })}
        onSelectTarget={customSelect}
      />
    ));
    fireEvent.click(tacView.getByTestId("command-facility-jump-location"));
    expect(customSelect).toHaveBeenCalledTimes(1);
    expect(customSelect).toHaveBeenCalledWith({ kind: "location", id: "loc-1" });
    expect(applySpy).not.toHaveBeenCalled();
    tacView.unmount();

    // X4: Crisis and Beacon cards dispatch stage pan on selection
    const bcView = render(() => (
      <TargetsBeaconsCrisesSection
        locale={() => "en"}
        activeCategory={() => "all"}
        hasBeacons={() => true}
        hasCrises={() => true}
        displayedCrises={() => [{ id: "crisis-1", kind: "dust_storm", phase: "active", pos: { x_cm: 1000, y_cm: 2000 } }]}
        displayedBeacons={() => [{ id: "beacon-1", side: "buy", material_kind: "iron_ore", remaining_qty: 10, remaining_ttl_ticks: 8, pos: { x_cm: 3000, y_cm: 4000 } }]}
        resolveLocationLabel={(id) => id}
        isSelectedTarget={() => false}
        onClearFilter={() => {}}
      />
    ));
    fireEvent.click(bcView.getByTestId("viewer-select-crisis-crisis-1"));
    expect(panEvents.at(-1)).toEqual({ kind: "spatial_crisis", id: "crisis-1" });
    fireEvent.click(bcView.getByTestId("viewer-select-beacon-beacon-1"));
    expect(panEvents.at(-1)).toEqual({ kind: "site_beacon", id: "beacon-1" });
    bcView.unmount();

    // X6a: TargetListWindow offers 1-click Locate selected jump when selected item is on page 2
    const items = Array.from({ length: 65 }, (_, i) => ({ id: `agent-${i}` }));
    const listView = render(() => (
      <TargetListWindow items={items} locale="en" kind="agent" selectedId="agent-58">
        {(entry) => <div data-row={entry().id}>{entry().id}</div>}
      </TargetListWindow>
    ));
    const jumpBtn = listView.getByTestId("target-list-locate-selected-agent");
    expect(jumpBtn).toHaveTextContent("Locate selected (page 2)");
    fireEvent.click(jumpBtn);
    expect(listView.container.querySelector('[data-row="agent-58"]')).not.toBeNull();
    listView.unmount();

    // X6b: LiveControlStatus exposes polite live announcement and unconfirmed recovery guidance
    const statusView = render(() => (
      <LiveControlStatus
        locale={() => "en"}
        tr={tr}
        state={{ controlProfile: "live", liveControlState: null, liveControlPendingRequestId: null }}
      />
    ));
    const hud = within(statusView.container).getByRole("status");
    expect(hud).toHaveAttribute("aria-live", "polite");
    expect(statusView.getByTestId("live-control-unconfirmed-hint")).toHaveTextContent("refresh connection");
    statusView.unmount();

    window.removeEventListener("oasis7:pixel-world-pan-to-entity", onPan);
    applySpy.mockRestore();
  });
});
