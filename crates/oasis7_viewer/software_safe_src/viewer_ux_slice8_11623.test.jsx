// @vitest-environment jsdom
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { BeaconCrisisInspectorCard } from "./beacon_crisis_inspector_card.jsx";
import { AgentCallsignEditor } from "./agent_service_record_badges.jsx";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { StarterOcOnboardingPanel } from "./viewer_starter_oc_panels.jsx";
import { WorldDiagnosticsSection } from "./viewer_world_diagnostics_section.jsx";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";
import { DeviceControlPanel } from "./viewer_device_control_panel.jsx";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Issue #11623 Slice UX-8 (I13-I18): crisis outcrop copy, callsign error recovery, BYOK/policy/starter-OC disabled ARIA, logout confirmation, and safe-alt/device form polish", () => {
  it("I13: localizes post-storm outcrop material labels and guards non-positive/missing forecast countdowns in English", () => {
    const prevSnap = core.state.snapshot;
    const prevSel = { kind: core.state.selectedKind, id: core.state.selectedId };
    const crisisObj = {
      id: "crisis-1",
      kind: "dust_storm",
      phase: "forecast",
      remaining_lead_ticks: 0,
      host_location_id: "loc-1",
      post_storm_outcrop: { bonus_material: "iron_ore", bonus_qty: 5, expires_at_tick: 120 },
    };
    try {
      core.state.selectedKind = "spatial_crisis";
      core.state.selectedId = "crisis-1";
      core.state.snapshot = {
        model: { locations: { "loc-1": { id: "loc-1", name: "Ridge Sector" } }, agents: {} },
        player_gameplay: {},
      };

      const enView = render(() => (
        <BeaconCrisisInspectorCard
          locale={() => "en"}
          renderState={() => ({ spatial_crises: [crisisObj] })}
        />
      ));
      expect(enView.container.textContent).toContain("Forecast · timing pending");
      expect(enView.container.textContent).not.toContain("T-0 ticks");
      expect(enView.container.textContent).not.toContain("T-NaN");
      expect(screen.getByTestId("crisis-upside-summary")).not.toHaveTextContent("iron_ore");
      enView.unmount();

      const zhView = render(() => (
        <BeaconCrisisInspectorCard
          locale={() => "zh"}
          renderState={() => ({ spatial_crises: [crisisObj] })}
        />
      ));
      expect(screen.getByTestId("crisis-upside-summary")).toHaveTextContent("铁矿");
      expect(screen.getByTestId("crisis-upside-summary")).not.toHaveTextContent("iron_ore");
      assertSurfaceInvariants(zhView.container, { locale: "zh" });
    } finally {
      core.state.snapshot = prevSnap;
      core.state.selectedKind = prevSel.kind;
      core.state.selectedId = prevSel.id;
    }
  });

  it("I14: clears stale AgentCallsignEditor errors on input or agent switch, binds aria-invalid/aria-describedby, and localizes fallback rejection copy", async () => {
    const sendAgencyControl = vi.fn(async () => ({ ok: false }));
    const [agentId, setAgentId] = createSignal("agent-1");

    const view = render(() => (
      <AgentCallsignEditor
        core={{ sendAgencyControl }}
        agentId={agentId()}
        currentCallsign=""
        locale="zh"
      />
    ));

    const input = view.container.querySelector("[data-callsign-input]");
    const saveBtn = view.container.querySelector("[data-callsign-save]");
    const clearBtn = view.container.querySelector("[data-callsign-clear]");

    expect(clearBtn).toBeDisabled();
    fireEvent.input(input, { target: { value: "先锋一号" } });
    expect(clearBtn).not.toBeDisabled();
    fireEvent.click(saveBtn);

    await waitFor(() => {
      const errNode = view.container.querySelector("[data-callsign-error]");
      expect(errNode).not.toBeNull();
      expect(errNode).toHaveTextContent("代号保存被拒绝");
      expect(errNode).not.toHaveTextContent("rejected");
      expect(input).toHaveAttribute("aria-invalid", "true");
      expect(input).toHaveAttribute("aria-describedby", errNode.id);
    });
    assertSurfaceInvariants(view.container, { locale: "zh" });

    fireEvent.input(input, { target: { value: "先锋二号" } });
    expect(view.container.querySelector("[data-callsign-error]")).toBeNull();
    expect(input).not.toHaveAttribute("aria-invalid");
    expect(input).not.toHaveAttribute("aria-describedby");

    fireEvent.click(saveBtn);
    await waitFor(() => expect(view.container.querySelector("[data-callsign-error]")).not.toBeNull());
    setAgentId("agent-2");
    await waitFor(() => expect(view.container.querySelector("[data-callsign-error]")).toBeNull());
  });

  it("I15 & I16: links disabled BYOK, StandingPolicyDilemmaSurface, and StarterOcOnboardingPanel buttons to mounted hint IDs via aria-describedby", () => {
    const snap = { revision: 1, hasKey: false, checking: false, checked: false, callsReserved: 0, tokensReserved: 0 };
    const api = {
      snapshot: () => snap,
      subscribe: () => () => {},
      dispose: vi.fn(),
      save: vi.fn(async () => {}),
      probe: vi.fn(async () => {}),
      stop: vi.fn(async () => {}),
      forget: vi.fn(async () => {}),
    };

    const view = render(() => (
      <div>
        <BrowserModelConnectionPanel accountId="owner" executionReady={true} locale="en" createSession={() => api} />
        <StandingPolicyDilemmaSurface
          core={{
            state: {
              logicalTime: 10,
              snapshot: {
                player_gameplay: {
                  dilemma_inbox: {
                    cards: [
                      {
                        card_id: "c1",
                        escalation_cause: { priority_class: "guardrail_breached", summary: "Storm ahead" },
                        verified_options: [
                          { kind: "halt", label: "Halt convoy", allowed: true },
                          { kind: "force_march", label: "Force march", allowed: false, blocked_reason: "Insufficient shield reserve" },
                        ],
                      },
                    ],
                  },
                  standing_policies: [
                    {
                      policy_id: "pol-9",
                      revision: 2,
                      status: { status: "paused_by_owner" },
                      last_submitted_request: { disposition: { state: "pending" } },
                    },
                  ],
                },
              },
            },
          }}
          agentId="agent-1"
          locale="en"
        />
        <StarterOcOnboardingPanel
          locale="en"
          gameplay={{
            availableActions: [
              {
                actionId: "claim_starter_oc",
                label: "Claim Starter OC",
                targetAgentId: "agent-shared-1",
              },
            ],
          }}
        />
      </div>
    ));

    const saveKeyBtn = screen.getByRole("button", { name: "Save key" });
    const testConnBtn = screen.getByRole("button", { name: "Test connection" });
    expect(saveKeyBtn).toHaveAttribute("aria-describedby", screen.getByTestId("byok-save-consent-hint").id);
    expect(testConnBtn).toHaveAttribute("aria-describedby", screen.getByTestId("byok-probe-hint").id);

    const blockedDilemmaBtn = view.container.querySelector('[data-dilemma-option="force_march"]');
    const dilemmaReason = screen.getByTestId("dilemma-option-blocked-reason-force_march");
    expect(dilemmaReason).toHaveTextContent("Insufficient shield reserve");
    expect(blockedDilemmaBtn).toHaveAttribute("aria-describedby", dilemmaReason.id);

    const resumeBtn = view.container.querySelector('[data-resume-standing-policy="pol-9"]');
    const revokeBtn = view.container.querySelector('[data-revoke-standing-policy="pol-9"]');
    expect(resumeBtn).toHaveAttribute("aria-describedby", "policy-locked-reason-pol-9");
    expect(revokeBtn).toHaveAttribute("aria-describedby", "policy-locked-reason-pol-9");

    const starterReason = screen.getByTestId("starter-oc-blocked-reason");
    const starterBtn = screen.getByRole("button", { name: /Claim Starter OC/i });
    expect(starterBtn).toHaveAttribute("aria-describedby", starterReason.id);

    assertSurfaceInvariants(view.container, { locale: "en" });
  });

  it("I17: requires two-step confirmation before releasing hosted player session and localizes Chinese Hosted Action Matrix tokens", async () => {
    const logoutSpy = vi.spyOn(core, "logoutHostedPlayerSession").mockResolvedValue(undefined);
    const prevAuth = { ...core.state.auth };
    const prevLocale = core.state.uiLocale;
    try {
      core.state.uiLocale = "zh";
      core.state.auth = { ...core.state.auth, available: true, source: "hosted_account_cookie", playerId: "p-1" };

      const view = render(() => (
        <WorldDiagnosticsSection
          observeViewerStateRevision={() => 1}
          locale={() => "zh"}
          authSurface={() => ({
            currentTier: "player_session",
            source: "hosted_account_cookie",
            tiers: [],
            capabilities: {
              prompt_control: { enabled: true },
              agent_chat: { enabled: true },
              main_token_transfer: { enabled: false, code: "preview_only" },
            },
          })}
          hostedRecoveryHint={() => null}
          showRebindNotice={() => false}
          tierBadgeClass={() => "badge"}
          hostedActionMatrixView={() => [
            {
              actionId: "main_token.transfer",
              enabled: false,
              code: "preview_only",
              requiredAuth: "strong_auth",
              availability: "preview_only",
              reason: "观察器仅提供预览",
            },
          ]}
          recentEvents={() => []}
          promptFeedback={() => null}
          promptFeedbackDisplay={() => null}
          chatFeedback={() => null}
          chatFeedbackDisplay={() => null}
        />
      ));

      const releaseBtn = view.container.querySelector('[data-auth-action="logout"]');
      fireEvent.click(releaseBtn);
      expect(logoutSpy).not.toHaveBeenCalled();

      const cancelBtn = screen.getByTestId("diagnostics-cancel-logout");
      fireEvent.click(cancelBtn);
      expect(view.container.querySelector('[data-auth-action="logout"]')).not.toBeNull();

      fireEvent.click(view.container.querySelector('[data-auth-action="logout"]'));
      fireEvent.click(screen.getByTestId("diagnostics-confirm-logout"));
      await waitFor(() => expect(logoutSpy).toHaveBeenCalledTimes(1));

      const matrix = screen.getByTestId("diagnostics-hosted-matrix-disclosure");
      expect(matrix.textContent).toContain("所需权限：强认证");
      expect(matrix.textContent).toContain("可用性：仅预览");
      expect(matrix.textContent).not.toContain("strong_auth");
      expect(matrix.textContent).not.toContain("preview_only");
      assertSurfaceInvariants(view.container, { locale: "zh" });
    } finally {
      Object.assign(core.state.auth, prevAuth);
      core.state.uiLocale = prevLocale;
    }
  });

  it("I18: clears SafeAlternativePanel & DeviceControlPanel JSON errors on edit, requires 2-step cancel confirmation, and announces handover code copy via role=status", async () => {
    const command = vi.fn(async () => ({}));
    const record = {
      request_id: "req-1",
      state: "awaiting_confirmation",
      original: { goal: "move", waypoints: [{ x_cm: 1, y_cm: 0, z_cm: 0 }], arrival_tick: 10 },
      candidates: [],
    };
    const sharedCore = {
      state: { logicalTime: 10, safeAlternative: { status: "awaiting_confirmation", record, error: "" } },
      safeAlternative: { command, recover: vi.fn(async () => ({})) },
    };

    const safeView = render(() => <SafeAlternativePanel core={sharedCore} locale="en" />);
    const waypointsBox = safeView.container.querySelector("textarea");
    fireEvent.input(waypointsBox, { target: { value: "{invalid" } });
    fireEvent.click(screen.getByRole("button", { name: "Compare alternatives" }));

    await waitFor(() => {
      expect(waypointsBox).toHaveAttribute("aria-invalid", "true");
      expect(waypointsBox.getAttribute("aria-describedby")).toBeTruthy();
    });
    assertSurfaceInvariants(safeView.container, { locale: "en" });

    fireEvent.input(waypointsBox, { target: { value: '[{"x_cm":1,"y_cm":2,"z_cm":0}]' } });
    expect(waypointsBox).not.toHaveAttribute("aria-invalid");

    fireEvent.click(screen.getByTestId("safe-alt-decline-cancel"));
    expect(command).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("safe-alt-confirm-cancel"));
    await waitFor(() => expect(command).toHaveBeenCalledWith({ operation: "cancel", data: { request_id: "req-1" } }));
    safeView.unmount();

    const writeText = vi.fn(async () => {});
    Object.defineProperty(globalThis.navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    const run = vi.fn(async (cmd) => {
      if (cmd.kind === "status") {
        return { world: "w1", agent: "a1", installed: false, current: false, pending: false, control: { logical_tick: 1, generation: 1, proof_until_tick: "20" } };
      }
      if (cmd.kind === "target") {
        return { handover_id: "h-1", device_fingerprint: "fp-123456" };
      }
      if (cmd.kind === "scope") {
        return { task_id: "task-1", factories: ["fac-1"] };
      }
      return {};
    });

    const devView = render(() => (
      <DeviceControlPanel
        accountId="acc-1"
        t={(zh, en) => en}
        open={async () => ({ run, close: () => {} })}
        back={() => {}}
      />
    ));

    const prepBtn = await screen.findByRole("button", { name: "Prepare this device" });
    fireEvent.click(prepBtn);
    const copyBtn = await screen.findByTestId("device-copy-handover-code");
    fireEvent.click(copyBtn);
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(devView.container.querySelector('[role="status"]')).toHaveTextContent("Handover code copied.");
    });

    fireEvent.click(screen.getByRole("button", { name: "Inspect original task and factories" }));
    const codeBox = await screen.findByLabelText("Target device code");
    fireEvent.input(codeBox, { target: { value: "not-json" } });
    fireEvent.click(screen.getByRole("button", { name: "Review one-time approval" }));
    expect(codeBox).toHaveAttribute("aria-invalid", "true");
    fireEvent.input(codeBox, { target: { value: '{"handover_id":"h","device_fingerprint":"f"}' } });
    expect(codeBox).not.toHaveAttribute("aria-invalid");
    assertSurfaceInvariants(devView.container, { locale: "en" });
  });
});
