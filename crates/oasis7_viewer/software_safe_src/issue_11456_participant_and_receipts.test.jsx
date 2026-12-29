import { cleanup, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { tr } from "./viewer_i18n.js";
import { projectGameplayReceiptFeedback } from "./viewer_gameplay_receipt_feedback.js";
import { receiveGameplayResult, requestGameplayResult } from "./viewer_gameplay_result_recovery.js";
import { createViewerFeedbackModule } from "./viewer_feedback_module.js";
import { ControlProofPanel } from "./control_proof_panel.jsx";
import { WorldStageHero } from "./viewer_world_stage_hero.jsx";
import { DetailsPanel } from "./viewer_details_panel.jsx";
import { TargetsPanel } from "./viewer_targets_panel.jsx";
import { InteractionPanel } from "./viewer_interaction_panel.jsx";
import * as core from "./legacy_core.js";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";

vi.mock("./viewer_runtime_config_module.js", () => ({
  viewerRuntimeConfig: vi.fn(() => ({
    deploymentMode: "hosted_public_join",
    browserGameClient: {
      endpoint: "/api/public/hosted-account/v2",
      servicePublicKey: "service-pk",
      world: { world_id: "oasis7-ecs-preview-20261228-r2", genesis_digest: "genesis-1" },
    },
  })),
}));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeHostedExistingStarterSnapshot(recentFeedback = null) {
  return {
    time: 3329,
    model: {
      agents: {
        "starter-agent-0": { id: "starter-agent-0", name: "Starter 0", location_id: "loc-hub" },
        "agent-1": { id: "agent-1", name: "Pioneer 1", location_id: "loc-hub" },
      },
      locations: {
        "loc-hub": { id: "loc-hub", name: "Hub Alpha" },
      },
    },
    player_gameplay: {
      stage_id: "bootstrap",
      stage_status: "branch_ready",
      goal_id: "first_session_loop.create_first_world_feedback",
      goal_title: "Create the first visible world feedback",
      available_actions: [
        {
          action_id: "claim_first_agent",
          label: "Claim first Agent",
          protocol_action: "gameplay_action.submit",
          target_agent_id: "starter-agent-0",
        },
        {
          action_id: "request_snapshot",
          label: "Refresh gameplay snapshot",
          protocol_action: "request_snapshot",
        },
      ],
      recent_feedback: recentFeedback,
    },
  };
}

function makeFeedbackModule(state) {
  return createViewerFeedbackModule({
    clone: (value) => (value == null ? value : JSON.parse(JSON.stringify(value))),
    feedbackBadgeClass: () => "badge badge--warn",
    hostedActionPolicy: () => null,
    isAgentVisibleToCurrentSession: () => false,
    isLocaleZh: (locale) => String(locale || "").startsWith("zh"),
    localeText: tr,
    state,
  });
}

describe("issue #11456 structured rejection receipts & 3-panel consistency", () => {
  it("correlates world_service_intent rejection with local claim_first_agent and preserves structured code", () => {
    const local = {
      kind: "gameplay_action",
      action: "claim_first_agent",
      targetAgentId: "starter-agent-0",
      stage: "pending",
      requestAuthNonce: 42,
      requestId: "req-42",
    };
    const runtimeFeedback = {
      action: "world_service_intent",
      target_agent_id: "starter-agent-0",
      request_auth_nonce: 42,
      request_id: "req-42",
      stage: "rejected",
      code: "agent_already_exists",
      reason: "AgentAlreadyExists: starter-agent-0",
    };
    const { recentFeedback } = projectGameplayReceiptFeedback(
      { recent_feedback: runtimeFeedback },
      local,
      "starter-agent-0",
    );
    expect(recentFeedback).toMatchObject({
      source: "runtime",
      action: "claim_first_agent",
      targetAgentId: "starter-agent-0",
      requestId: "req-42",
      stage: "rejected",
      code: "agent_already_exists",
    });
  });

  it("preserves structured code and reason on rejected and expired gameplay_action_result recovery", () => {
    const scope = { endpointId: "wss://b1/runtime", worldId: "oasis7-ecs-preview-20261228-r2" };
    const original = {
      action_id: "claim_first_agent",
      target_agent_id: "starter-agent-0",
      player_id: "p1",
      public_key: "pk1",
      auth: { nonce: 88, player_id: "p1", public_key: "pk1", signature: "sig" },
    };
    const feedback = {
      action: "claim_first_agent",
      targetAgentId: "starter-agent-0",
      requestAuthNonce: 88,
      originalRequest: original,
      gameplayScope: scope,
      stage: "unknown",
    };
    const state = {
      auth: { playerId: "p1", publicKey: "pk1", registrationStatus: "registered" },
      viewerProtocol: { capabilities: ["gameplay_result_lookup_v1"] },
      lastGameplayActionFeedback: feedback,
    };
    const account = { settleGameplayRequest: vi.fn(async () => true) };
    expect(requestGameplayResult(state, scope, vi.fn(), 100)).toBe(true);
    expect(receiveGameplayResult(state, scope, account, {
      player_id: "p1",
      action_id: "claim_first_agent",
      target_agent_id: "starter-agent-0",
      request_auth_nonce: 88,
      request_id: "ws-intent-88",
      status: "expired",
      reason_code: "world_service_intent_expired",
      reason: "intent expired before commit",
    })).toBe(true);
    expect(feedback.stage).toBe("expired");
    expect(feedback.code).toBe("world_service_intent_expired");
    expect(feedback.reason).toBe("intent expired before commit");
    expect(feedback.requestId).toBe("ws-intent-88");
  });

  it.each([
    {
      stage: "rejected",
      code: "agent_already_exists",
      expectedStatus: "rejected",
      expectedZhLabel: "目标 Agent 已存在",
      expectedEnLabel: "Agent Already Exists",
    },
    {
      stage: "expired",
      code: "world_service_intent_expired",
      expectedStatus: "expired",
      expectedZhLabel: "意图已过期",
      expectedEnLabel: "Intent Expired",
    },
  ])("renders $code consistently across WorldStageHero, DetailsPanel/InteractionPanel, and ControlProofPanel", ({
    stage,
    code,
    expectedStatus,
    expectedZhLabel,
    expectedEnLabel,
  }) => {
    const snapshot = makeHostedExistingStarterSnapshot({
      action: "claim_first_agent",
      target_agent_id: "starter-agent-0",
      request_id: "req-11456",
      stage,
      code,
      reason: code,
    });
    const baseState = {
      uiLocale: "zh",
      connectionStatus: "connected",
      snapshot,
      hostedAccess: { deployment_mode: "hosted_public_join" },
      auth: {
        available: true,
        source: "hosted_account_cookie",
        playerId: "player-hosted-1",
        publicKey: "abcdef1234567890",
        registrationStatus: "registered",
        runtimeStatus: "registered_unbound",
        boundAgentId: null,
      },
      lastGameplayActionFeedback: null,
    };

    const zhSummary = makeFeedbackModule(baseState).buildGameplaySummary("zh");
    const enSummary = makeFeedbackModule({ ...baseState, uiLocale: "en" }).buildGameplaySummary("en");

    expect(zhSummary.blockerKind).toBe(code);
    expect(zhSummary.blockerLabel).toBe(expectedZhLabel);
    expect(zhSummary.stageStatus).toBe("blocked");
    expect(zhSummary.controlProof.recentReceipt).toMatchObject({
      action: "claim_first_agent",
      targetAgentId: "starter-agent-0",
      requestId: "req-11456",
      stage,
      code,
      codeLabel: expectedZhLabel,
    });
    expect(enSummary.blockerLabel).toBe(expectedEnLabel);

    // 1) ControlProofPanel: never stuck on generic "等待权威回执 / 暂无回执明细"
    render(() => <ControlProofPanel proof={zhSummary.controlProof} locale="zh" tr={tr} />);
    const proofPanel = screen.getByTestId("control-proof-panel");
    expect(proofPanel).toHaveAttribute("data-proof-status", expectedStatus);
    expect(proofPanel.textContent).toContain(expectedZhLabel);
    expect(proofPanel.textContent).toContain("req-11456");
    expect(proofPanel.textContent).toContain(code);
    expect(proofPanel.textContent).not.toContain("暂无回执明细");
    expect(screen.getByTestId("control-proof-intent-receipt").textContent).toContain("claim_first_agent");
    cleanup();

    // 2) WorldStageHero: shows structured blocker instead of "暂无阻塞", routes to canonical participant entry
    const prevSnapshot = core.state.snapshot;
    const prevLocale = core.state.uiLocale;
    const prevAuth = { ...core.state.auth };
    const prevSelectedKind = core.state.selectedKind;
    const prevSelectedId = core.state.selectedId;
    try {
      core.state.uiLocale = "zh";
      core.state.snapshot = snapshot;
      core.state.connectionStatus = "connected";
      Object.assign(core.state.auth, baseState.auth);
      vi.spyOn(core, "buildGameplaySummary").mockReturnValue(zhSummary);

      render(() => (
        <WorldStageHero
          observeViewerStateRevision={() => 0}
          CalloutCard={(p) => <div data-testid="callout-card">{p.title}{p.children}</div>}
          EmptyEntityRecoveryCard={() => null}
          InlineHelpTip={() => null}
          ViewerEntryMenu={() => null}
          connectionStatusLabel={() => "已连接"}
          gameplayProgressLabel={() => "0%"}
          renderGameplayAction={() => {}}
        />
      ));
      const heroBlocker = screen.getByTestId("stage-hero-blocker-status");
      expect(heroBlocker.textContent).toContain(expectedZhLabel);
      expect(heroBlocker.textContent).not.toContain("暂无阻塞");
      expect(screen.getByTestId("stage-hero-canonical-entry-cta")).toBeVisible();
      expect(screen.queryByText("认领第一个 Agent")).toBeNull();
      expect(screen.queryByTestId("viewer-playthrough-action-recommended")?.textContent || "").not.toContain("认领");
      cleanup();

      // 3) DetailsPanel + InteractionPanel: display correlated action, code, and recovery guidance
      core.state.selectedKind = "agent";
      core.state.selectedId = "starter-agent-0";
      vi.spyOn(core, "isAgentVisibleToCurrentSession").mockReturnValue(false);
      vi.spyOn(core, "selectedAgentId").mockReturnValue("starter-agent-0");

      render(() => (
        <DetailsPanel
          observeViewerStateRevision={() => 0}
          requireMapAdmission={true}
          mapPlayer={null}
          InteractionPanel={() => <div data-testid="mock-interaction-panel" />}
          EmptyEntityRecoveryCard={() => null}
          DiagnosticDetails={() => null}
        />
      ));
      const detailsReceipt = screen.getByTestId("details-gameplay-receipt-feedback");
      expect(detailsReceipt).toHaveAttribute("data-receipt-code", code);
      expect(detailsReceipt.textContent).toContain("claim_first_agent");
      expect(detailsReceipt.textContent).toContain("starter-agent-0");
      expect(detailsReceipt.textContent).toContain("req-11456");
      expect(detailsReceipt.textContent).toContain(expectedZhLabel);
      cleanup();

      render(() => (
        <InteractionPanel
          observeViewerStateRevision={() => 0}
          describeAgentSessionStatus={() => ({ isCurrentSessionAgent: false, badge: "公开", badgeClass: "badge", detail: "" })}
          readAgentContextFixtureMetadata={() => null}
          readAgentContextFixtureGameplay={() => null}
          viewerVisualFixtureNameFromQuery={() => null}
          viewerTestApiEnabled={() => false}
          renderGameplayAction={() => {}}
          EmptyEntityRecoveryCard={() => null}
          PanelSection={(p) => <div>{p.children}</div>}
          FeedbackCard={() => null}
          EventCard={() => null}
          DiagnosticDetails={() => null}
          chatEntryCardClass={() => ""}
          chatEntryTitle={() => ""}
          chatEntryMeta={() => ""}
          chatEntryMessage={() => ""}
        />
      ));
      const interactionReceipt = screen.getByTestId("interaction-gameplay-receipt-feedback");
      expect(interactionReceipt).toHaveAttribute("data-receipt-code", code);
      expect(interactionReceipt.textContent).toContain("claim_first_agent");
      expect(interactionReceipt.textContent).toContain(code);
    } finally {
      core.state.snapshot = prevSnapshot;
      core.state.uiLocale = prevLocale;
      Object.assign(core.state.auth, prevAuth);
      core.state.selectedKind = prevSelectedKind;
      core.state.selectedId = prevSelectedId;
    }
  });
});

describe("issue #11456 hosted canonical participant entry routing", () => {
  it("never recommends legacy claim_first_agent for starter-agent-0 and distinguishes pending/bound/recovery_required/rejected states", () => {
    const snapshot = makeHostedExistingStarterSnapshot(null);
    const makeState = (authOverrides = {}, feedbackOverrides = null) => ({
      uiLocale: "zh",
      connectionStatus: "connected",
      snapshot,
      hostedAccess: { deployment_mode: "hosted_public_join" },
      auth: {
        available: true,
        source: "hosted_account_cookie",
        playerId: "player-hosted-2",
        publicKey: "fedcba0987654321",
        registrationStatus: "registered",
        runtimeStatus: "registered_unbound",
        boundAgentId: null,
        ...authOverrides,
      },
      lastGameplayActionFeedback: feedbackOverrides,
    });

    // recovery_required (authenticated & unbound in existing starter-agent-0 world)
    const recoverySummary = makeFeedbackModule(makeState()).buildGameplaySummary("zh");
    expect(recoverySummary.availableActions.some((a) => a.actionId === "claim_first_agent")).toBe(false);
    expect(recoverySummary.recommendedAction?.actionId).not.toBe("claim_first_agent");
    expect(recoverySummary.participantEntry).toMatchObject({
      active: true,
      state: "recovery_required",
    });
    expect(recoverySummary.participantEntry.summary).toContain("participant:<id>");

    // pending
    const pendingSummary = makeFeedbackModule(makeState({ syncInFlight: true })).buildGameplaySummary("zh");
    expect(pendingSummary.participantEntry).toMatchObject({
      active: true,
      state: "pending",
    });

    // rejected
    const rejectedSummary = makeFeedbackModule(makeState({}, {
      kind: "gameplay_action",
      action: "claim_first_agent",
      targetAgentId: "starter-agent-0",
      stage: "rejected",
      code: "agent_already_exists",
      reason: "agent_already_exists",
    })).buildGameplaySummary("zh");
    expect(rejectedSummary.participantEntry).toMatchObject({
      active: true,
      state: "rejected",
    });

    // bound
    const boundSummary = makeFeedbackModule(makeState({
      runtimeStatus: "registered",
      boundAgentId: "participant:player-hosted-2",
    })).buildGameplaySummary("zh");
    expect(boundSummary.participantEntry).toMatchObject({
      active: false,
      state: "bound",
      boundAgentId: "participant:player-hosted-2",
    });

    // TargetsPanel never offers legacy Claim Your First Agent for starter-agent-0
    const prevSnapshot = core.state.snapshot;
    const prevLocale = core.state.uiLocale;
    const prevAuth = { ...core.state.auth };
    try {
      core.state.uiLocale = "zh";
      core.state.snapshot = snapshot;
      Object.assign(core.state.auth, makeState().auth);
      vi.spyOn(core, "buildGameplaySummary").mockReturnValue(recoverySummary);

      render(() => (
        <TargetsPanel
          observeViewerStateRevision={() => 0}
          StarterOcOnboardingPanel={() => null}
          renderGameplayAction={() => {}}
          describeAgentSessionStatus={() => ({ kind: "public", badge: "公开", badgeClass: "badge", binding: {}, isCurrentSessionAgent: false })}
          renderResourceSummary={() => "-"}
        />
      ));
      const card = screen.getByTestId("targets-canonical-participant-entry-card");
      expect(card).toHaveAttribute("data-participant-entry-state", "recovery_required");
      expect(card.textContent).toContain("participant:<id>");
      expect(screen.queryByText("认领第一个 Agent")).toBeNull();
    } finally {
      core.state.snapshot = prevSnapshot;
      core.state.uiLocale = prevLocale;
      Object.assign(core.state.auth, prevAuth);
    }
  });

  it("preserves runtime-advertised claim_first_agent in noncanonical local worlds even when starter-agent-0 exists", () => {
    viewerRuntimeConfig.mockReturnValueOnce({
      deploymentMode: "trusted_local_only",
      browserGameClient: null,
    });
    const snapshot = makeHostedExistingStarterSnapshot(null);
    const localState = {
      uiLocale: "zh",
      connectionStatus: "connected",
      snapshot,
      hostedAccess: { deployment_mode: "trusted_local_only" },
      auth: {
        available: true,
        source: "local_test_api_ephemeral",
        playerId: "local-player-1",
        publicKey: "local-pk-1",
        registrationStatus: "registered",
        runtimeStatus: "registered_unbound",
        boundAgentId: null,
      },
      lastGameplayActionFeedback: null,
    };

    const summary = makeFeedbackModule(localState).buildGameplaySummary("zh");
    expect(summary.availableActions.some((a) => a.actionId === "claim_first_agent")).toBe(true);
    expect(summary.recommendedAction?.actionId).toBe("claim_first_agent");
    expect(summary.participantEntry?.active).toBe(false);
  });

  it.each([
    {
      stage: "rejected",
      code: "agent_already_exists",
      expectedStatus: "rejected",
      expectedZhLabel: "目标 Agent 已存在",
    },
    {
      stage: "expired",
      code: "world_service_intent_expired",
      expectedStatus: "expired",
      expectedZhLabel: "意图已过期",
    },
  ])("retains historical causal receipt alongside newer $code request in ControlProofPanel", ({
    stage,
    code,
    expectedStatus,
    expectedZhLabel,
  }) => {
    const snapshot = makeHostedExistingStarterSnapshot({
      action: "schedule_recipe_smelter_iron_ingot",
      target_agent_id: "participant:p1",
      request_id: "req-newer-999",
      stage,
      code,
      reason: code,
    });
    snapshot.model.agents["participant:p1"] = { id: "participant:p1", name: "Pioneer P1", location_id: "loc-hub" };
    snapshot.player_gameplay.primary_intent = {
      intent_id: "intent-prior-100",
      agent_id: "participant:p1",
      status: "accepted",
      message: "Move feedstock to smelter.",
      agency_read_model: {
        status: "available",
        causal_receipt_status: "committed_receipt_available",
        causal_receipt: {
          intent_id: "intent-prior-100",
          receipt_id: "receipt-prior-100",
          commit_id: "commit-prior-100",
          action_id: 19,
          action_kind: "move_agent",
          domain_event_refs: [42],
          disposition: "applied",
          primary_reason: "Prior move committed.",
          next_step: "observe_domain_result",
          actual_consequence: [{ type: "agent_moved" }],
        },
      },
    };
    const state = {
      uiLocale: "zh",
      connectionStatus: "connected",
      snapshot,
      hostedAccess: { deployment_mode: "hosted_public_join" },
      auth: {
        available: true,
        source: "hosted_account_cookie",
        playerId: "p1",
        publicKey: "pk-p1",
        registrationStatus: "registered",
        runtimeStatus: "registered",
        boundAgentId: "participant:p1",
      },
      lastGameplayActionFeedback: null,
    };
    const module = createViewerFeedbackModule({
      clone: (value) => (value == null ? value : JSON.parse(JSON.stringify(value))),
      feedbackBadgeClass: () => "badge badge--warn",
      hostedActionPolicy: () => null,
      isAgentVisibleToCurrentSession: (agentId) => agentId === "participant:p1",
      isLocaleZh: (locale) => String(locale || "").startsWith("zh"),
      localeText: tr,
      state,
    });
    const summary = module.buildGameplaySummary("zh");
    expect(summary.blockerLabel).toBe(expectedZhLabel);
    expect(summary.controlProof.agency?.causal_receipt?.receipt_id).toBe("receipt-prior-100");
    expect(summary.controlProof.recentReceipt).toMatchObject({
      action: "schedule_recipe_smelter_iron_ingot",
      requestId: "req-newer-999",
      stage,
      code,
    });

    render(() => <ControlProofPanel proof={summary.controlProof} locale="zh" tr={tr} />);
    const panel = screen.getByTestId("control-proof-panel");
    expect(panel).toHaveAttribute("data-proof-status", expectedStatus);
    expect(panel.textContent).toContain(expectedZhLabel);
    // Both historical causal receipt AND newer rejected/expired intent receipt are visible
    expect(screen.getByTestId("control-proof-receipt").textContent).toContain("receipt-prior-100");
    expect(screen.getByTestId("control-proof-receipt").textContent).toContain("commit-prior-100");
    const newerReceipt = screen.getByTestId("control-proof-intent-receipt");
    expect(newerReceipt.textContent).toContain("req-newer-999");
    expect(newerReceipt.textContent).toContain(code);
    expect(newerReceipt.textContent).toContain("schedule_recipe_smelter_iron_ingot");
  });
});
