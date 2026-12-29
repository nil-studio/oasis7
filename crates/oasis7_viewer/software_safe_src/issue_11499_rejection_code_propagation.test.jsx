import { cleanup, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { tr } from "./viewer_i18n.js";
import { receiveGameplayResult, requestGameplayResult } from "./viewer_gameplay_result_recovery.js";
import { projectGameplayReceiptFeedback } from "./viewer_gameplay_receipt_feedback.js";
import { localizeStructuredGameplayReason } from "./viewer_gameplay_snapshot_i18n.js";
import { createViewerFeedbackModule } from "./viewer_feedback_module.js";
import { WorldStageHero } from "./viewer_world_stage_hero.jsx";
import { DetailsPanel } from "./viewer_details_panel.jsx";
import { ControlProofPanel } from "./control_proof_panel.jsx";
import * as core from "./legacy_core.js";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeBoundSnapshot() {
  return {
    time: 4100,
    model: {
      agents: {
        "participant:alice": { id: "participant:alice", name: "Alice", location_id: "loc-hub" },
      },
      locations: {
        "loc-hub": { id: "loc-hub", name: "Hub Alpha" },
      },
    },
    player_gameplay: {
      stage_id: "bootstrap",
      stage_status: "in_progress",
      goal_id: "first_session_loop.create_first_world_feedback",
      goal_title: "Create the first visible world feedback",
      available_actions: [
        {
          action_id: "schedule_recipe",
          label: "Schedule recipe",
          protocol_action: "gameplay_action.submit",
          target_agent_id: "participant:alice",
        },
      ],
      recent_feedback: null,
    },
  };
}

function makeFeedbackModule(state) {
  return createViewerFeedbackModule({
    clone: (value) => (value == null ? value : JSON.parse(JSON.stringify(value))),
    feedbackBadgeClass: () => "badge badge--warn",
    hostedActionPolicy: () => null,
    isAgentVisibleToCurrentSession: () => true,
    isLocaleZh: (locale) => String(locale || "").startsWith("zh"),
    localeText: tr,
    state,
  });
}

describe("issue #11499 lookup rejection_code propagation and zh/en localization", () => {
  it.each([
    {
      status: "rejected",
      rejectionCode: "agent_already_exists",
      zhLabel: "目标 Agent 已存在",
      enLabel: "Agent Already Exists",
    },
    {
      status: "rejected",
      rejectionCode: "insufficient_resource",
      zhLabel: "资源不足",
      enLabel: "Insufficient Resource",
    },
    {
      status: "rejected",
      rejectionCode: "factory_not_found",
      zhLabel: "设施不存在",
      enLabel: "Factory Not Found",
    },
    {
      status: "rejected",
      rejectionCode: "invalid_amount",
      zhLabel: "数量无效",
      enLabel: "Invalid Amount",
    },
    {
      status: "expired",
      rejectionCode: "world_service_intent_expired",
      zhLabel: "意图已过期",
      enLabel: "Intent Expired",
    },
  ])("propagates lookup rejection_code=$rejectionCode into Stage Hero, DetailsPanel, and ControlProofPanel", ({
    status,
    rejectionCode,
    zhLabel,
    enLabel,
  }) => {
    const scope = { endpointId: "wss://same/runtime", worldId: "world-11499" };
    const original = {
      action_id: "schedule_recipe",
      target_agent_id: "participant:alice",
      player_id: "player-alice",
      public_key: "pk-alice",
      auth: { nonce: 99, player_id: "player-alice", public_key: "pk-alice", signature: "sig" },
    };
    const feedback = {
      kind: "gameplay_action",
      action: "schedule_recipe",
      agentId: "participant:alice",
      targetAgentId: "participant:alice",
      requestAuthNonce: 99,
      originalRequest: original,
      gameplayScope: scope,
      stage: "unknown",
    };
    const snapshot = makeBoundSnapshot();
    const state = {
      uiLocale: "zh",
      connectionStatus: "connected",
      snapshot,
      viewerProtocol: { capabilities: ["gameplay_result_lookup_v1"] },
      auth: {
        available: true,
        source: "hosted_account_cookie",
        playerId: "player-alice",
        publicKey: "pk-alice",
        registrationStatus: "registered",
        runtimeStatus: "registered",
        boundAgentId: "participant:alice",
      },
      lastGameplayActionFeedback: feedback,
    };
    const account = { settleGameplayRequest: vi.fn(async () => true) };

    expect(requestGameplayResult(state, scope, vi.fn(), 100)).toBe(true);
    expect(receiveGameplayResult(state, scope, account, {
      player_id: "player-alice",
      action_id: "schedule_recipe",
      target_agent_id: "participant:alice",
      request_auth_nonce: 99,
      request_id: "req-11499",
      status,
      rejection_code: rejectionCode,
    })).toBe(true);

    const zhStructured = localizeStructuredGameplayReason(rejectionCode, "zh");
    const enStructured = localizeStructuredGameplayReason(rejectionCode, "en");
    expect(zhStructured.label).toBe(zhLabel);
    expect(enStructured.label).toBe(enLabel);

    const zhSummary = makeFeedbackModule(state).buildGameplaySummary("zh");
    const enSummary = makeFeedbackModule({ ...state, uiLocale: "en" }).buildGameplaySummary("en");

    expect(zhSummary.blockerKind).toBe(rejectionCode);
    expect(zhSummary.blockerLabel).toBe(zhLabel);
    expect(zhSummary.recentFeedback.code).toBe(rejectionCode);
    expect(zhSummary.recentFeedback.codeLabel).toBe(zhLabel);
    expect(zhSummary.controlProof.recentReceipt.code).toBe(rejectionCode);
    expect(zhSummary.controlProof.recentReceipt.reason).toBe(zhStructured.message);

    expect(enSummary.blockerKind).toBe(rejectionCode);
    expect(enSummary.blockerLabel).toBe(enLabel);
    expect(enSummary.recentFeedback.code).toBe(rejectionCode);
    expect(enSummary.recentFeedback.codeLabel).toBe(enLabel);
    expect(enSummary.controlProof.recentReceipt.code).toBe(rejectionCode);
    expect(enSummary.controlProof.recentReceipt.reason).toBe(enStructured.message);

    // 1) ControlProofPanel
    render(() => <ControlProofPanel proof={zhSummary.controlProof} locale="zh" tr={tr} />);
    const proofPanel = screen.getByTestId("control-proof-panel");
    expect(proofPanel).toHaveAttribute("data-proof-status", status);
    expect(proofPanel.textContent).toContain(zhLabel);
    expect(proofPanel.textContent).toContain("req-11499");
    expect(proofPanel.textContent).toContain(rejectionCode);
    cleanup();

    // 2) WorldStageHero & DetailsPanel
    const prevSnapshot = core.state.snapshot;
    const prevLocale = core.state.uiLocale;
    const prevAuth = { ...core.state.auth };
    const prevSelectedKind = core.state.selectedKind;
    const prevSelectedId = core.state.selectedId;
    try {
      core.state.uiLocale = "zh";
      core.state.snapshot = snapshot;
      core.state.connectionStatus = "connected";
      Object.assign(core.state.auth, state.auth);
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
      expect(heroBlocker.textContent).toContain(zhLabel);
      cleanup();

      core.state.selectedKind = "agent";
      core.state.selectedId = "participant:alice";
      vi.spyOn(core, "isAgentVisibleToCurrentSession").mockReturnValue(true);
      vi.spyOn(core, "selectedAgentId").mockReturnValue("participant:alice");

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
      expect(detailsReceipt).toHaveAttribute("data-receipt-code", rejectionCode);
      expect(detailsReceipt.textContent).toContain("schedule_recipe");
      expect(detailsReceipt.textContent).toContain("req-11499");
      expect(detailsReceipt.textContent).toContain(zhLabel);
      cleanup();
    } finally {
      core.state.snapshot = prevSnapshot;
      core.state.uiLocale = prevLocale;
      Object.assign(core.state.auth, prevAuth);
      core.state.selectedKind = prevSelectedKind;
      core.state.selectedId = prevSelectedId;
    }
  });

  it("extracts rejection_code from projectGameplayReceiptFeedback when code is absent", () => {
    const { recentFeedback } = projectGameplayReceiptFeedback(
      { recent_feedback: null },
      {
        kind: "gameplay_action",
        action: "schedule_recipe",
        targetAgentId: "participant:alice",
        stage: "rejected",
        response: { status: "rejected", rejection_code: "insufficient_resource" },
      },
      "participant:alice",
    );
    expect(recentFeedback.code).toBe("insufficient_resource");
  });
});
