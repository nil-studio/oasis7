import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./domain_models/viewer_state_selectors.js";
import { InteractionPanel } from "./viewer_interaction_panel.jsx";
import { InteractionAdvancedPanels } from "./viewer_interaction_advanced_panels.jsx";
import { FactoryCapabilityBackpressureCard } from "./factory_capability_backpressure_card.jsx";
import { DetailsPanel } from "./viewer_details_panel.jsx";
import { WorldDiagnosticsSection } from "./viewer_world_diagnostics_section.jsx";
import { FirstChatUnlockPreview } from "./first_chat_unlock_preview.jsx";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";

function PanelSectionStub(props) {
  return (
    <section class={props.class || ""}>
      <h3>{props.title}</h3>
      {props.children}
    </section>
  );
}

function FeedbackCardStub(props) {
  return (
    <div data-testid="stub-feedback-card" data-agent={props.feedback?.agentId || ""}>
      {props.display?.summary || props.feedback?.reason || props.feedback?.stage || ""}
    </div>
  );
}

function EventCardStub(props) {
  return (
    <article class={props.class || ""}>
      <div>{props.title}</div>
      {props.children}
    </article>
  );
}

function DiagnosticDetailsStub() {
  return <div />;
}

describe("Round-7 Slice UX-20 (#11756): I25–I30 Chat, Backpressure, Advanced Prompt, Details, Diagnostics & FirstChatPreview", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("I25: InteractionPanel disables Send Chat on empty draft, preserves sync rejection across unrelated revision ticks, marks aria-busy while in flight, and clears/isolates feedback on agent switch", () => {
    const [rev, setRev] = createSignal(0);
    const bump = () => setRev((n) => n + 1);

    core.state.uiLocale = "en";
    core.state.selectedKind = "agent";
    core.state.selectedId = "agent-a";
    core.state.selectedObject = { id: "agent-a", name: "Agent Alpha" };
    core.state.chatDraft = { agentId: "agent-a", message: "", dirty: false };
    core.state.chatHistory = [];
    core.state.lastChatFeedback = { id: "fb-a", kind: "chat", agentId: "agent-a", stage: "error", reason: "alpha_timeout" };
    core.state.lastPromptFeedback = { id: "pf-a", kind: "prompt", agentId: "agent-a", stage: "error", reason: "alpha_prompt_blocked" };
    core.state.snapshot = {
      model: {
        agents: {
          "agent-a": { id: "agent-a", name: "Agent Alpha" },
          "agent-b": { id: "agent-b", name: "Agent Beta" },
        },
        locations: {},
      },
      player_gameplay: {},
    };

    vi.spyOn(core, "selectedAgentId").mockImplementation(() => {
      rev();
      return core.state.selectedId;
    });
    vi.spyOn(core, "isAgentVisibleToCurrentSession").mockReturnValue(true);
    vi.spyOn(core, "buildGameplaySummary").mockReturnValue({});
    vi.spyOn(core, "buildAuthSurfaceModel").mockReturnValue({
      currentTier: "player_session",
      source: "hosted_account_cookie",
      capabilities: {
        agent_chat: { enabled: true, code: "enabled", reason: "" },
        prompt_control: { enabled: true, code: "enabled", reason: "" },
        main_token_transfer: { enabled: false, code: "preview_only", reason: "Preview only" },
      },
    });
    vi.spyOn(core, "selectedAgentBindingInfo").mockReturnValue({ playerId: "p-1", publicKey: "abcdef0123456789" });
    vi.spyOn(core, "snapshotSemanticFeedback").mockImplementation((fb) => fb || null);
    vi.spyOn(core, "describeSemanticFeedback").mockImplementation((fb) =>
      fb ? { badgeClass: "badge badge--warn", label: fb.stage, summary: fb.reason } : null,
    );
    vi.spyOn(core, "describePromptVersionState").mockReturnValue({
      currentVersion: 1,
      nextRollbackTargetVersion: 0,
      restoredFromVersion: null,
      summary: "v1 active",
      detail: "",
    });
    let inFlight = false;
    vi.spyOn(core, "isAgentChatInFlight").mockImplementation(() => inFlight);
    const sendSpy = vi.spyOn(core, "sendAgentChat").mockReturnValue({
      ok: false,
      reason: "Chat rate limit active",
    });

    const view = render(() => (
      <InteractionPanel
        observeViewerStateRevision={() => rev()}
        describeAgentSessionStatus={() => ({
          isCurrentSessionAgent: true,
          badgeClass: "badge badge--good",
          badge: "Bound",
          detail: "",
        })}
        readAgentContextFixtureMetadata={() => null}
        readAgentContextFixtureGameplay={() => null}
        viewerVisualFixtureNameFromQuery={() => ""}
        viewerTestApiEnabled={() => false}
        renderGameplayAction={() => {}}
        EmptyEntityRecoveryCard={() => null}
        PanelSection={PanelSectionStub}
        FeedbackCard={FeedbackCardStub}
        EventCard={EventCardStub}
        DiagnosticDetails={DiagnosticDetailsStub}
        chatEntryCardClass={() => "event-card"}
        chatEntryTitle={() => "Chat"}
        chatEntryMeta={() => "Meta"}
        chatEntryMessage={(e) => e.message}
      />
    ));

    assertSurfaceInvariants(view.container, { locale: "en-US" });
    const sendBtn = view.container.querySelector('[data-chat-send="1"]');
    const textarea = view.container.querySelector("#agent-chat-message");

    // Empty draft disables Send Chat and ignores Ctrl+Enter
    expect(sendBtn).toBeDisabled();
    fireEvent.keyDown(textarea, { key: "Enter", ctrlKey: true });
    expect(sendSpy).not.toHaveBeenCalled();

    // Agent A feedback is shown on Agent A
    expect(view.container.textContent).toContain("alpha_timeout");

    // Typing non-empty draft enables Send; synchronous rejection renders role="alert"
    fireEvent.input(textarea, { target: { value: "Check north relay" } });
    expect(sendBtn).not.toBeDisabled();
    fireEvent.click(sendBtn);
    expect(sendSpy).toHaveBeenCalledWith("agent-a", "Check north relay");
    expect(view.getByTestId("interaction-chat-send-error")).toHaveAttribute("role", "alert");
    expect(view.getByTestId("interaction-chat-send-error")).toHaveTextContent("Chat rate limit active");
    expect(textarea).toHaveAttribute("aria-invalid", "true");

    // Unrelated viewer state revision ticks keep the rejection alert and aria-invalid intact while agent-a stays selected
    bump();
    expect(view.getByTestId("interaction-chat-send-error")).toHaveTextContent("Chat rate limit active");
    expect(textarea).toHaveAttribute("aria-invalid", "true");

    // In-flight state sets aria-busy="true" and announces Sending…
    inFlight = true;
    bump();
    expect(sendBtn).toHaveAttribute("aria-busy", "true");
    expect(view.getByTestId("agent-chat-inflight-status")).toHaveTextContent("Sending…");

    // Switching to Agent B clears local error and hides Agent A's chat/prompt feedback
    inFlight = false;
    core.state.selectedId = "agent-b";
    bump();
    expect(view.queryByTestId("interaction-chat-send-error")).toBeNull();
    expect(textarea).not.toHaveAttribute("aria-invalid");
    expect(view.container.textContent).not.toContain("alpha_timeout");
  });

  it("I26: FactoryCapabilityBackpressureCard localizes slot/material tokens without mixed zh/en leaks and sets region aria-label", () => {
    const view = render(() => (
      <FactoryCapabilityBackpressureCard
        locale="en"
        view={{
          factory_id: "factory.assembler.mk1",
          base_recipe_slots: 1,
          effective_concurrent_job_slots: 2,
          is_backpressured: true,
          mounted_slots: [
            { slot_id: "s1", kind: "module_rack", remaining_service_units: 3, status: { state: "active" } },
          ],
          occupancy: [{ kind: "slag", committed_total: 12, capacity_limit: 12, saturated: true }],
          clearance_comparisons: [
            {
              byproduct_kind: "slag",
              available_amount: 12,
              clear_to_sink_quote: { electricity_cost: 6 },
              slag_subgrade_backfill_quote: { slag_required: 8, structural_frame_offset: 2 },
            },
          ],
        }}
        actions={[]}
      />
    ));
    assertSurfaceInvariants(view.container, { locale: "en-US" });
    const region = view.getByRole("region", { name: "Mounted Capabilities & Byproduct Backpressure" });
    expect(region).toHaveTextContent("Module rack · Uses left 3 · Active");
    expect(region).toHaveTextContent("Slag: 12/12 [Full]");
    expect(view.getByTestId("capability-backpressure-alert")).toHaveAttribute("role", "status");
  });

  it("I27: InteractionAdvancedPanels humanizes visible Folded/Expanded badges, exposes aria-expanded on visibility toggle, and announces strong-auth grant errors via role=alert", () => {
    const [visible, setVisible] = createSignal(true);
    core.state.strongAuth = {
      approvalCode: "",
      lastGrantActionId: "prompt.apply",
      lastGrantExpiresAtUnixMs: 1800000000000,
      lastGrantError: "Strong-auth approval code expired.",
    };
    core.state.promptDraft = {
      dirty: false,
      systemPrompt: "",
      shortTermGoal: "",
      longTermGoal: "",
      rollbackTargetVersion: 0,
    };

    const view = render(() => (
      <InteractionAdvancedPanels
        locale={() => "en"}
        PanelSection={PanelSectionStub}
        FeedbackCard={FeedbackCardStub}
        promptVersionState={() => ({
          currentVersion: 2,
          nextRollbackTargetVersion: 1,
          restoredFromVersion: null,
          summary: "v2",
          detail: "",
        })}
        promptOverridesVisible={visible}
        promptSettingsSummary={() => "Expand on demand."}
        canControlSelectedAgent={() => true}
        promptSettingsButtonLabel={() => (visible() ? "Hide Prompt Overrides" : "Show Prompt Overrides")}
        promptControlsEnabled={() => true}
        promptControlDisabledReason={() => ""}
        authSurface={() => ({ capabilities: { prompt_control: { enabled: true } } })}
        promptFeedback={() => null}
        promptFeedbackDisplay={() => null}
        promptRecoveryRequired={() => false}
        mainTokenTransferCapability={() => ({ enabled: false })}
        assetLaneStatusText={() => "Preview only"}
        mainTokenTransferPolicy={() => null}
        assetLaneDetail={() => "Preview only"}
      />
    ));

    assertSurfaceInvariants(view.container, { locale: "en-US" });
    expect(within(view.container).getByText("Expanded")).toBeInTheDocument();
    expect(view.container.querySelector('[data-prompt-visibility-toggle="1"]')).toHaveAttribute("aria-expanded", "true");
    expect(view.getByTestId("strong-auth-grant-status")).toHaveAttribute("role", "status");
    expect(view.getByTestId("strong-auth-grant-error")).toHaveAttribute("role", "alert");
    expect(view.getByTestId("strong-auth-grant-error")).toHaveTextContent("Strong-auth approval code expired.");

    setVisible(false);
    expect(within(view.container).getByText("Folded by default")).toBeInTheDocument();
    expect(view.container.querySelector('[data-prompt-visibility-toggle="1"]')).toHaveAttribute("aria-expanded", "false");
    core.state.strongAuth = { approvalCode: "", lastGrantActionId: null, lastGrantExpiresAtUnixMs: null, lastGrantError: null };
  });

  it("I28: DetailsPanel renders a single empty state when unselected, sets role=alert on rejected gameplay receipts, and supports dismissing Last Error", () => {
    const [rev, setRev] = createSignal(0);
    core.state.uiLocale = "en";
    core.state.selectedKind = null;
    core.state.selectedId = null;
    core.state.selectedObject = null;
    core.state.snapshot = { model: { agents: {}, locations: {} } };
    core.state.lastError = "WebSocket frame timeout";

    vi.spyOn(core, "buildGameplaySummary").mockReturnValue({
      recentFeedback: {
        stage: "rejected",
        action: "schedule_recipe",
        code: "insufficient_power",
        codeLabel: "Rejected",
        reason: "Not enough grid power",
      },
    });
    vi.spyOn(core, "buildWorldScaleSurface").mockReturnValue({
      physicalTruth: { worldBoundsLabel: "64 km × 48 km", nearestLocations: [] },
    });

    const view = render(() => (
      <DetailsPanel
        observeViewerStateRevision={() => rev()}
        InteractionPanel={() => <div class="empty" data-testid="primary-interaction-empty">Select an agent to unlock prompt/chat controls.</div>}
        EmptyEntityRecoveryCard={() => <div data-testid="empty-recovery" />}
        DiagnosticDetails={DiagnosticDetailsStub}
      />
    ));

    assertSurfaceInvariants(view.container, { locale: "en-US" });
    expect(view.getAllByTestId("primary-interaction-empty")).toHaveLength(1);
    expect(view.container.textContent).not.toContain("Select an agent or location from Targets first.");

    const receiptCard = view.getByTestId("details-gameplay-receipt-feedback");
    expect(receiptCard).toHaveAttribute("role", "alert");

    const errorAlert = view.getByTestId("details-last-error-alert");
    expect(errorAlert).toHaveAttribute("role", "alert");
    expect(errorAlert).toHaveTextContent("WebSocket frame timeout");

    fireEvent.click(view.getByTestId("details-dismiss-last-error"));
    expect(view.queryByTestId("details-last-error-alert")).toBeNull();

    // A new distinct error automatically resurfaces
    core.state.lastError = "Secondary transport error";
    setRev((n) => n + 1);
    expect(view.getByTestId("details-last-error-alert")).toHaveTextContent("Secondary transport error");
    core.state.lastError = null;
  });

  it("I29: WorldDiagnosticsSection folds Hosted Slot Admission badges, drops redundant zh event-kind English tail, announces recovery/probe errors via role=alert, and filters/caps Recent Events", () => {
    core.state.auth = {
      ...core.state.auth,
      available: true,
      registrationStatus: "registered",
      runtimeStatus: "registered",
      boundAgentId: "agent-0",
      recoveryErrorCode: "control_lost",
      recoveryErrorMessage: "",
    };
    core.state.hostedAdmission = {
      active_player_sessions: 3,
      max_player_sessions: 16,
      effective_player_sessions: 3,
      runtime_bound_player_sessions: 3,
      runtime_only_player_sessions: 0,
      runtime_probe_status: "healthy",
      remaining_issue_budget: 13,
      slot_lease_ttl_ms: 60000,
      issued_players_total: 9,
      released_players_total: 6,
      runtime_probe_error: null,
    };
    core.state.recentEvents = Array.from({ length: 10 }, (_, idx) => ({
      id: idx + 1,
      time: 100 + idx,
      kind: idx === 2 ? "PowerAlert" : "AgentMoved",
    }));
    vi.spyOn(core, "summarizeEventTitle").mockReturnValue("unknown");

    const authSurface = () => ({
      currentTier: "player_session",
      source: "hosted_account_cookie",
      deploymentHint: "hosted_public_join",
      currentTierReason: "Ready",
      reconnect: null,
      tiers: [],
      capabilities: {
        prompt_control: { enabled: true, code: "enabled" },
        agent_chat: { enabled: true, code: "enabled" },
        main_token_transfer: { enabled: false, code: "preview_only" },
      },
    });

    const view = render(() => (
      <WorldDiagnosticsSection
        locale={() => "zh"}
        authSurface={authSurface}
        hostedRecoveryHint={() => null}
        showRebindNotice={() => false}
        hostedActionMatrixView={() => []}
        tierBadgeClass={() => "badge"}
        promptFeedback={() => null}
        promptFeedbackDisplay={() => null}
        chatFeedback={() => null}
        chatFeedbackDisplay={() => null}
      />
    ));

    assertSurfaceInvariants(view.container, { locale: "zh-CN" });
    expect(view.getByTestId("diagnostics-recovery-error")).toHaveAttribute("role", "alert");

    const admissionDetails = view.getByTestId("diagnostics-admission-telemetry");
    expect(admissionDetails.open).toBe(false);
    expect(admissionDetails.querySelector("summary")).toHaveTextContent("活跃席位 3/16");

    // Chinese event titles omit redundant "(AgentMoved)" English tail
    expect(view.container.textContent).toContain("行动体移动");
    expect(view.container.textContent).not.toContain("行动体移动 (AgentMoved)");

    // Default caps visible recent events to 8 with Show all (10) toggle
    expect(view.container.querySelectorAll(".diagnostics-recent-event-card")).toHaveLength(8);
    const toggleBtn = view.getByTestId("diagnostics-events-toggle-all");
    expect(toggleBtn).toHaveTextContent("展开全部 (10)");
    fireEvent.click(toggleBtn);
    expect(view.container.querySelectorAll(".diagnostics-recent-event-card")).toHaveLength(10);

    // Filter recent events by keyword
    const filterInput = view.getByTestId("diagnostics-events-filter");
    fireEvent.input(filterInput, { target: { value: "电力告警" } });
    expect(view.container.querySelectorAll(".diagnostics-recent-event-card")).toHaveLength(1);
    expect(view.container.querySelector(".diagnostics-recent-event-card")).toHaveTextContent("电力告警");

    // Reset global test mutations
    core.state.auth.recoveryErrorCode = null;
    core.state.hostedAdmission = null;
    core.state.recentEvents = [];
  });

  it("I30: FirstChatUnlockPreview normalizes full backend wire defer_effect so the 2-sentence starter gate explanation renders once instead of twice", () => {
    const gate = "First chat passes the starter OC gate with a positive liquid OC balance or an existing starter OC claim record. An existing starter OC record keeps this gate open even after the balance is spent.";
    const view = render(() => (
      <FirstChatUnlockPreview
        locale="en"
        preview={{
          chat_purpose: "Start a first conversation with the Agent you control.",
          immediate_playable_help: "Ask what the Agent can do next for the current gameplay goal.",
          first_question_or_action_hint: "Ask: What should we do first?",
          resource_boundary: `Starter OC grants initial liquid OC and a one-time first-chat unlock. ${gate} It is separate from economic slot-1 claim and upkeep funding.`,
          defer_effect: `Deferring leaves your Agent binding unchanged and creates no economic claim or upkeep obligation. ${gate}`,
          recommended_unlock_action: "claim_starter_oc",
        }}
      />
    ));
    assertSurfaceInvariants(view.container, { locale: "en-US" });
    expect(view.container.textContent.split(gate)).toHaveLength(2);
    expect(
      view.container.querySelector('[data-preview-field="defer_effect"]'),
    ).toHaveTextContent("Deferring leaves your Agent binding unchanged and creates no economic claim or upkeep obligation.");
  });
});
