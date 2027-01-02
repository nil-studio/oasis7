import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { FactoryProductionFailureDispositionCard } from "./factory_production_failure_disposition_card.jsx";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { WorldDiagnosticsSection } from "./viewer_world_diagnostics_section.jsx";
import { FallbackTradeoffPanel } from "./fallback_tradeoff_panel.jsx";
import { clearGameplayActionPending, markGameplayActionPending } from "./viewer_gameplay_action_helpers.js";
import * as core from "./domain_models/viewer_state_selectors.js";

describe("Slice UX-32 (#11977): I49-I54 failure pending loop, bilingual starter/fallback labels, revoke/logout focus & coarse touch targets", () => {
  const savedAuth = { ...core.state.auth };
  const savedHostedAdmission = core.state.hostedAdmission;

  afterEach(() => {
    clearGameplayActionPending();
    cleanup();
    vi.clearAllMocks();
    Object.assign(core.state.auth, savedAuth);
    core.state.hostedAdmission = savedHostedAdmission;
  });

  it("I49: FactoryProductionFailureDispositionCard tracks synchronous WebSocket pending state via gameplayActionPendingFor + observeViewerStateRevision and formats English material tokens", async () => {
    const [rev, setRev] = createSignal(0);
    clearGameplayActionPending();

    const action = {
      actionId: "request_snapshot",
      label: "Refresh gameplay snapshot",
      executeKind: "direct",
    };

    const onAction = vi.fn((act) => {
      markGameplayActionPending(act);
    });

    const tr = (loc, zh, en) => (String(loc).startsWith("zh") ? zh : en);
    render(() => (
      <FactoryProductionFailureDispositionCard
        locale="en"
        localeText={tr}
        onAction={onAction}
        observeViewerStateRevision={rev}
        disposition={{
          factoryId: "factory-1",
          recipeId: "recipe.smelter.iron_ingot",
          blockerKind: "insufficient_material",
          consumedInputs: [{ kind: "iron_ore", amount: 4 }, { kind: "carbon_fuel", amount: 1 }],
          lostInputs: [{ kind: "structural_frame", amount: 2 }],
          consumedPower: 6,
          lostPower: 2,
          recoveryAction: action,
        }}
      />
    ));

    const card = screen.getByTestId("viewer-factory-production-failure-disposition");
    expect(card).toHaveTextContent("Iron ore × 4, Carbon fuel × 1");
    expect(card).toHaveTextContent("Structural frame × 2");
    expect(card).not.toHaveTextContent(/iron_ore|carbon_fuel|structural_frame/);

    const btn = screen.getByTestId("factory-failure-recovery-action");
    expect(btn).toBeEnabled();
    expect(btn).not.toHaveAttribute("aria-busy");

    fireEvent.click(btn);
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(btn).toBeDisabled();
    expect(btn).toHaveAttribute("aria-busy", "true");
    expect(card.closest('[aria-busy="true"]')).toBeNull();

    fireEvent.click(btn);
    expect(onAction).toHaveBeenCalledTimes(1);

    clearGameplayActionPending(action);
    setRev((n) => n + 1);
    await waitFor(() => {
      expect(btn).toBeEnabled();
      expect(btn).not.toHaveAttribute("aria-busy");
    });
  });

  it("I50: IndustrialStarterOutcomeCard localizes material & production_only tokens in zh/en and binds c10-learn-btn aria-controls when expanded", () => {
    const profile = {
      profileId: "starter-v1",
      profileRevision: 1,
      candidateAvailable: true,
      energyLoop: null,
      settled: {
        jobId: 7,
        settledAt: 22,
        owner: "agent-0",
        acceptedBatches: 2,
        powerRequired: 16,
        consume: [{ kind: "iron_ore", amount: 8 }, { kind: "carbon_fuel", amount: 2 }],
        produce: [{ kind: "iron_ingot", amount: 6 }],
        byproducts: [{ kind: "slag", amount: 2 }],
      },
    };

    const zhView = render(() => <IndustrialStarterOutcomeCard profile={profile} locale={() => "zh-CN"} onLearnDelegation={() => {}} />);
    expect(zhView.container.textContent).toContain("铁锭 × 6");
    expect(zhView.container.textContent).toContain("炉渣 × 2");
    expect(zhView.container.textContent).toContain("铁矿石 × 8 · 碳燃料 × 2");
    expect(zhView.container.textContent).toContain("首产物里程碑已记录（仅产出验证）");
    expect(zhView.container.textContent).not.toMatch(/iron_ingot|iron_ore|carbon_fuel|production_only/);

    const learnBtn = screen.getByTestId("c10-learn-btn");
    expect(learnBtn).toHaveAttribute("aria-expanded", "false");
    expect(learnBtn).not.toHaveAttribute("aria-controls");

    fireEvent.click(learnBtn);
    const guide = screen.getByTestId("c10-inline-delegation-guide");
    expect(learnBtn).toHaveAttribute("aria-expanded", "true");
    expect(learnBtn.getAttribute("aria-controls")).toBe(guide.id);
    zhView.unmount();

    const enView = render(() => <IndustrialStarterOutcomeCard profile={profile} locale={() => "en-US"} />);
    expect(enView.container.textContent).toContain("Iron ingot × 6");
    expect(enView.container.textContent).toContain("Iron ore × 8 · Carbon fuel × 2");
    expect(enView.container.textContent).toContain("First output milestone recorded (production only)");
    expect(enView.container.textContent).not.toMatch(/iron_ingot|iron_ore|production_only/);
  });

  it("I51: StandingPolicyDilemmaSurface transfers and restores focus across two-step policy revocation and wires aria-busy/aria-describedby on confirm button", async () => {
    const [lockedState, setLockedState] = createSignal("settled");
    const fakeCore = {
      state: {
        logicalTime: 10,
        lastAgencyControlResponse: null,
        get snapshot() {
          return {
            player_gameplay: {
              standing_policies: [
                {
                  policy_id: "pol-smelter-1",
                  revision: 2,
                  status: { status: "paused_by_owner" },
                  last_submitted_request: { disposition: { state: lockedState() } },
                },
              ],
            },
          };
        },
      },
      sendAgencyControl: vi.fn(async () => ({ ok: true })),
    };

    const { container } = render(() => (
      <StandingPolicyDilemmaSurface core={fakeCore} agentId="agent-1" locale="zh-CN" />
    ));

    const revokeBtn = container.querySelector('[data-revoke-standing-policy="pol-smelter-1"]');
    revokeBtn.focus();
    fireEvent.click(revokeBtn);

    const cancelBtn = container.querySelector('[data-cancel-revoke-standing-policy="pol-smelter-1"]');
    const confirmBtn = container.querySelector('[data-confirm-revoke-standing-policy="pol-smelter-1"]');
    await waitFor(() => expect(cancelBtn).toHaveFocus());
    expect(confirmBtn).not.toHaveAttribute("aria-describedby");

    setLockedState("outcome_unknown");
    await waitFor(() => {
      const liveConfirm = container.querySelector('[data-confirm-revoke-standing-policy="pol-smelter-1"]');
      expect(liveConfirm).toBeDisabled();
      expect(liveConfirm).toHaveAttribute("aria-describedby", "policy-locked-reason-pol-smelter-1");
    });

    setLockedState("settled");
    const liveCancel = container.querySelector('[data-cancel-revoke-standing-policy="pol-smelter-1"]');
    fireEvent.click(liveCancel);
    await waitFor(() => {
      const restoredRevoke = container.querySelector('[data-revoke-standing-policy="pol-smelter-1"]');
      expect(restoredRevoke).toHaveFocus();
    });
  });

  it("I52: WorldDiagnosticsSection transfers/restores two-step logout focus and prevents dual simultaneous role='alert' banners", async () => {
    Object.assign(core.state.auth, {
      available: true,
      source: "hosted_account_cookie",
      registrationStatus: "registered",
      recoveryErrorCode: "control_lost",
      recoveryErrorMessage: "Control lost",
    });
    core.state.hostedAdmission = {
      active_player_sessions: 1,
      max_player_sessions: 4,
      remaining_issue_budget: 3,
      slot_lease_ttl_ms: 60000,
      issued_players_total: 1,
      released_players_total: 0,
      runtime_probe_error: "upstream_timeout",
    };

    const authSurface = () => ({
      currentTier: "player_session",
      currentTierReason: "active",
      tiers: [],
      capabilities: {
        prompt_control: { enabled: true, code: "enabled" },
        agent_chat: { enabled: true, code: "enabled" },
        main_token_transfer: { enabled: false, code: "strong_auth_required" },
      },
    });

    const { container } = render(() => (
      <WorldDiagnosticsSection
        locale={() => "zh-CN"}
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

    const alerts = container.querySelectorAll('[role="alert"]');
    expect(alerts).toHaveLength(1);
    expect(screen.getByTestId("diagnostics-recovery-error")).toHaveAttribute("role", "alert");
    expect(screen.getByTestId("diagnostics-admission-probe-error")).toHaveAttribute("role", "status");

    const logoutBtn = container.querySelector('[data-auth-action="logout"]');
    logoutBtn.focus();
    fireEvent.click(logoutBtn);

    const cancelLogoutBtn = screen.getByTestId("diagnostics-cancel-logout");
    await waitFor(() => expect(cancelLogoutBtn).toHaveFocus());

    fireEvent.click(cancelLogoutBtn);
    await waitFor(() => {
      expect(container.querySelector('[data-auth-action="logout"]')).toHaveFocus();
    });
  });

  it("I53: FallbackTradeoffPanel localizes requiredNextDecision and extended valueClass tokens in zh-CN while preserving English labels", () => {
    const legacyTr = (loc, zh, en) => (loc === "zh" ? zh : en);
    const zhView = render(() => (
      <FallbackTradeoffPanel
        locale="zh-CN"
        tr={legacyTr}
        options={[
          {
            valueClass: "reconcile_now",
            available: true,
            recommended: true,
            reason: "先核对原请求结果",
            progressKept: "保留已提交进度",
            cost: "无额外成本",
            opportunityCost: "延后新排产",
          },
        ]}
        noSafeFallbackHandoff={{
          reason: "修复与改道均不可用。",
          requiredNextDecisionActionId: "select_new_goal",
          requiredNextDecisionClass: "goal_selection",
        }}
      />
    ));

    expect(zhView.container.textContent).toContain("原单对账");
    expect(zhView.container.textContent).toContain("选择新目标");
    expect(zhView.container.textContent).not.toMatch(/Select New Goal|select_new_goal|reconcile_now/);
  });

  it("I54: viewer_terminal_shell_panels.css enforces >= 44px coarse-pointer touch targets on .beacon-crisis-link-pill and .beacon-crisis-draft-btn within <= 1184 wc -l", () => {
    const cssPath = resolve(process.cwd(), "viewer_terminal_shell_panels.css");
    const css = readFileSync(cssPath, "utf8");
    const newlineCount = (css.match(/\n/g) || []).length;
    expect(newlineCount).toBeLessThanOrEqual(1184);
    expect(css).toContain(".beacon-crisis-link-pill, .beacon-crisis-draft-btn { min-height: 44px; padding-inline: 12px; }");
  });
});
