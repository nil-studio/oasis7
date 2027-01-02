import fs from "node:fs";
import path from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./domain_models/viewer_state_selectors.js";
import { AgentClaimChoiceCard } from "./agent_claim_choice_card.jsx";
import { FactoryCapabilityBackpressureCard } from "./factory_capability_backpressure_card.jsx";
import { FirstChatUnlockPreview } from "./first_chat_unlock_preview.jsx";
import { RecipeSubstitutionPanel } from "./recipe_substitution_panel.jsx";
import {
  RecoveryOptionComparisonPanel,
  formatRecoverySummaryForLocale,
} from "./recovery_option_comparison_panel.jsx";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";
import { clearGameplayActionPending, markGameplayActionPending } from "./viewer_gameplay_action_helpers.js";

afterEach(() => {
  clearGameplayActionPending();
  core.state.lastGameplayActionFeedback = null;
  core.setRenderHook(null);
  cleanup();
});

const viewerRoot = path.resolve(import.meta.dirname, "..");

describe("Round-10 Slice UX-29 (#11938): I43-I48 gameplay backpressure, substitution/claim locale, recovery semantics & safe-alternative loops", () => {
  it("I43: enforces >= 44px coarse-pointer touch targets on targets/command inline controls within viewer_terminal_shell_panels.css line budget", () => {
    const panelsCss = fs.readFileSync(path.join(viewerRoot, "viewer_terminal_shell_panels.css"), "utf8");
    expect(panelsCss.split("\n").length).toBeLessThanOrEqual(1185);
    expect(panelsCss).toContain(".world-feed__filter-pill { min-height: 44px;");
    for (const sel of [
      ".targets-callsign-toggle-btn",
      ".targets-depot-overview__more-btn",
      ".list-item__quick-command",
      ".command-surface__prompt-reset",
      ".command-location-tactical-card__header .route-handoff-btn",
    ]) {
      expect(panelsCss).toContain(sel);
    }
  });

  it("I44: exposes role=alert on full output backpressure, links disabled reasons via aria-describedby, and tracks real synchronous gameplay pending/ack lifecycle", async () => {
    const [rev, setRev] = createSignal(0);
    core.setRenderHook(() => setRev((n) => n + 1));

    const clearAction = { actionId: "clear_byproduct_to_sink:slag", label: "清运炉渣" };
    const rackAction = { actionId: "commission_capability_rack", label: "挂载模块机架" };
    const onAction = vi.fn((action) => {
      markGameplayActionPending(action, action.label);
      core.state.lastGameplayActionFeedback = {
        kind: "gameplay_action",
        action: action.actionId,
        stage: "signing",
      };
      core.requestRender();
      return { ok: true, feedback: core.state.lastGameplayActionFeedback };
    });

    const view = render(() => (
      <FactoryCapabilityBackpressureCard
        locale="zh-CN"
        observeViewerStateRevision={() => rev()}
        view={{ factory_id: "factory.smelter.mk1", is_backpressured: true, base_recipe_slots: 1, effective_concurrent_job_slots: 1 }}
        actions={[
          { actionId: "commission_capability_drone", label: "挂载物流无人机", disabledReason: "缺少模块机架" },
          rackAction,
          clearAction,
          { actionId: "build_factory_assembler_mk1_slag_backfill", label: "炉渣回填建厂", disabledReason: "已结算炉渣不足 4" },
        ]}
        onAction={onAction}
      />
    ));

    expect(view.getByTestId("capability-backpressure-alert")).toHaveAttribute("role", "alert");

    const mountBtn = view.getByTestId("capability-action-commission_capability_drone");
    expect(mountBtn).toBeDisabled();
    const mountReasonId = mountBtn.getAttribute("aria-describedby");
    expect(mountReasonId).toBeTruthy();
    expect(document.getElementById(mountReasonId)).toHaveTextContent("缺少模块机架");

    const backfillBtn = view.getByTestId("capability-btn-slag-backfill");
    expect(backfillBtn).toBeDisabled();
    const backfillReasonId = backfillBtn.getAttribute("aria-describedby");
    expect(backfillReasonId).toBeTruthy();
    expect(document.getElementById(backfillReasonId)).toHaveTextContent("已结算炉渣不足 4");

    const rackBtn = view.getByTestId("capability-action-commission_capability_rack");
    const clearBtn = view.getByTestId("capability-btn-clear-sink");
    expect(rackBtn).toBeEnabled();
    expect(clearBtn).toBeEnabled();

    fireEvent.click(clearBtn);
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(clearBtn).toHaveAttribute("aria-busy", "true");
    expect(clearBtn).toBeDisabled();
    expect(rackBtn).not.toHaveAttribute("aria-busy");
    expect(rackBtn).toBeDisabled();

    // Remains busy while awaiting authoritative acknowledgement after timer window
    core.state.lastGameplayActionFeedback = {
      kind: "gameplay_action",
      action: clearAction.actionId,
      stage: "pending",
    };
    core.requestRender();
    expect(clearBtn).toHaveAttribute("aria-busy", "true");

    // Settles when authoritative acknowledgement commits
    core.state.lastGameplayActionFeedback = {
      kind: "gameplay_action",
      action: clearAction.actionId,
      stage: "committed",
    };
    clearGameplayActionPending(clearAction);
    await waitFor(() => expect(clearBtn).not.toHaveAttribute("aria-busy"));
    expect(clearBtn).toBeEnabled();
    expect(rackBtn).toBeEnabled();
  });

  it("I45 & I46: renders Chinese translations under BCP-47 zh-CN locale and humanizes snake_case tokens in RecipeSubstitutionPanel, FirstChatUnlockPreview, and AgentClaimChoiceCard", () => {
    const subView = render(() => (
      <RecipeSubstitutionPanel
        locale="zh-CN"
        model={{
          roots: [{ recipe: "recipe.iron", work: 2 }],
          previews: [{
            slot: "slot-1",
            status: "available",
            nextAction: "explicit_confirmation",
            nextRecheck: 12,
            candidates: [{
              kind: "new_recipe",
              target: "recipe.alt",
              recipeInputs: [{ kind: "iron_ore", amount: 4 }, { kind: "carbon_fuel", amount: 1 }],
              recipeOutputs: [{ kind: "iron_ingot", amount: 2 }],
              recipePower: 6,
              terminal: 24,
              logistics: "co_located",
              buffer: "bounded",
              valueClass: "equivalent",
              risks: ["byproduct_increase", "custom_thermal_drift"],
              causalEquivalent: true,
            }],
          }],
          decisions: [],
          truncated: false,
        }}
      />
    ));

    expect(subView.getByRole("heading", { name: "配方替代" })).toBeInTheDocument();
    expect(subView.container.textContent).toContain("铁矿 × 4 · 碳燃料 × 1");
    expect(subView.container.textContent).toContain("同址账本 / 有界缓冲 / 等值替代");
    expect(subView.container.textContent).toContain("副产增加 · custom thermal drift");
    expect(subView.container.textContent).not.toMatch(/iron_ore|co_located|byproduct_increase|custom_thermal_drift/);
    subView.unmount();

    const chatView = render(() => (
      <FirstChatUnlockPreview
        locale="zh-CN"
        preview={{
          chat_purpose: "Start a first conversation with the Agent you control.",
          recommended_unlock_action: "claim_starter_oc",
        }}
      />
    ));
    expect(chatView.container.textContent).toContain("目的");
    expect(chatView.container.textContent).toContain("与当前有控制权的 Agent 开始第一次对话。");
    expect(chatView.container.textContent).toContain("领取初始 OC");
    chatView.unmount();

    const claimView = render(() => (
      <AgentClaimChoiceCard
        locale={() => "zh-CN"}
        publishedCandidates={() => [{ id: "agent-1", name: "开拓者" }]}
        choiceQuote={() => ({ fallback_reason: "candidate_rationale_missing", claim_choice_class: "wait_or_fund_first" })}
      />
    ));
    expect(claimView.container.textContent).toContain("首个候选 Agent");
    expect(claimView.container.textContent).toContain("候选路线理由尚未发布");
    claimView.unmount();
  });

  it("I47: exposes role=list and role=listitem on RecoveryOptionComparisonPanel and humanizes unknown status tokens in Chinese", () => {
    const summary = formatRecoverySummaryForLocale(
      { recoveryAssessments: [{ kind: "repair", status: "pending_audit_check", reasonCode: "unsupported_recovery_action" }] },
      "",
      "zh-CN",
    );
    expect(summary).toContain("修复：未知：Pending Audit Check");
    expect(summary).not.toContain("pending_audit_check");

    render(() => (
      <RecoveryOptionComparisonPanel
        locale="zh-CN"
        tr={(_loc, zh) => zh}
        continuation={{
          recoveryOptionComparisons: [
            { kind: "repair", timeClass: "short", resourceClass: "focused_local_input", riskClass: "low", retainedBenefit: "保留炉体", recommendationReason: "最快恢复" },
            { kind: "rebuild", timeClass: "medium", resourceClass: "broader_local_reinvestment", riskClass: "moderate", retainedBenefit: "扩容槽位", recommendationReason: "消除瓶颈" },
          ],
        }}
      />
    ));

    const list = screen.getByRole("list", { name: "恢复选项" });
    expect(list).toBeInTheDocument();
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
  });

  it("I48: escalates SafeAlternativePanel error to single role=alert, sets aria-busy on secondary async buttons, and hands off focus across two-step cancel confirmation", async () => {
    let resolveConfirm;
    const command = vi.fn(() => new Promise((resolve) => { resolveConfirm = resolve; }));
    const record = {
      request_id: "req-48",
      generation: 1,
      valid_until_tick: 120,
      state: "awaiting_confirmation",
      original: { goal: "haul", waypoints: [{ x_cm: 100, y_cm: 200, z_cm: 0 }], arrival_tick: 20 },
      candidates: [{
        candidate_id: "cand-1",
        candidate_digest: "dig-1",
        goal: "Direct haul",
        to: { x_cm: 100, y_cm: 200, z_cm: 0 },
        scope: { agent_id: "a-1", from: { x_cm: 0, y_cm: 0, z_cm: 0 }, to: { x_cm: 100, y_cm: 200, z_cm: 0 }, maximum_effects: 1 },
        cost_upper_bound: 2,
        risk: "position_change",
        consequences: "Direct move",
        retractability: "Before execute",
        recommendation: "Safe endpoint",
        required_authority: "current_agent_owner",
      }],
    };
    const mockCore = {
      state: { logicalTime: 10, safeAlternative: { status: "awaiting_confirmation", record, error: "" } },
      safeAlternative: { command, recover: vi.fn(async () => ({})) },
    };

    const view = render(() => <SafeAlternativePanel core={mockCore} locale="en" />);

    const textarea = view.container.querySelector("textarea");
    fireEvent.input(textarea, { target: { value: "{broken" } });
    fireEvent.click(view.getByRole("button", { name: "Compare alternatives" }));

    const alertEl = await view.findByRole("alert");
    expect(alertEl).toHaveTextContent(/Invalid waypoint JSON format/);
    assertSurfaceInvariants(view.container, { locale: "en" });

    fireEvent.input(textarea, { target: { value: '[{"x_cm":100,"y_cm":200,"z_cm":0}]' } });
    await waitFor(() => expect(view.queryByRole("alert")).toBeNull());

    const declineBtn = view.getByTestId("safe-alt-decline-cancel");
    declineBtn.focus();
    fireEvent.click(declineBtn);

    const abortBtn = await view.findByTestId("safe-alt-abort-cancel");
    await waitFor(() => expect(document.activeElement).toBe(abortBtn));

    fireEvent.click(abortBtn);
    const restoredDeclineBtn = await view.findByTestId("safe-alt-decline-cancel");
    await waitFor(() => expect(document.activeElement).toBe(restoredDeclineBtn));

    const confirmCandBtn = view.getByRole("button", { name: "Confirm this exact candidate" });
    fireEvent.click(confirmCandBtn);
    expect(confirmCandBtn).toHaveAttribute("aria-busy", "true");

    resolveConfirm({});
    await waitFor(() => expect(confirmCandBtn).not.toHaveAttribute("aria-busy"));
  });
});
