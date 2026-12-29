import { createSignal } from "solid-js";
import { fireEvent, render, screen, within } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { createInitialWorldFeedState } from "./world_feed_state.js";
import { createWorldFeedTransport } from "./world_feed_transport.js";
import { createPowerSaleQuoteIntegration } from "./power_sale_quote_integration.js";
import { createGovernanceVoteQuoteIntegration } from "./governance_vote_quote_integration.js";
import { createWarDeclarationQuoteIntegration } from "./war_declaration_quote_integration.js";
import { createMarketQuoteDecisionIntegration } from "./market_quote_decision_integration.js";
import { createViewerQuoteProtocolFacade } from "./viewer_quote_protocol_facade.js";
import { createViewerControlLossModule, VIEWER_CONTROL_LOST_MESSAGE, VIEWER_CONTROL_LOST_MESSAGE_ZH } from "./viewer_control_loss_module.js";
import { createViewerGameplayActionModule } from "./viewer_gameplay_action_module.js";
import { createViewerAuthoritativeRecoveryModule } from "./viewer_authoritative_recovery_module.js";
import { ProductValidationQuotePanel } from "./product_validation_quote_card.jsx";
import { ScheduleRecipeQuotePanel } from "./schedule_recipe_quote_card.jsx";
import { TransferMaterialQuotePanel } from "./transfer_material_quote_card.jsx";
import { MarketQuoteDecisionPanel } from "./market_quote_decision_card.jsx";
import { GovernanceVoteQuotePanel } from "./governance_vote_quote_card.jsx";

const tr = (locale, zh, en) => (String(locale || "").startsWith("zh") ? zh : en);

describe("Issue #11416 Slice 1 regression suite (B1, B2, A3, A5, U1, U2)", () => {
  it("B1: does not latch worldFeed.requestInFlight when socket is not OPEN or sendJson throws", () => {
    let socket = { readyState: 0 };
    const state = { worldFeed: createInitialWorldFeedState() };
    const sendJson = vi.fn();
    const transport = createWorldFeedTransport({
      getSocket: () => socket,
      getState: () => state,
      render: vi.fn(),
      requestSnapshot: vi.fn(),
      sendJson,
    });

    expect(transport.requestWorldFeed({ cursor: null })).toBe(false);
    expect(state.worldFeed.requestInFlight).toBe(false);

    socket = { readyState: WebSocket.OPEN };
    sendJson.mockImplementationOnce(() => {
      throw new Error("socket write failed");
    });
    expect(transport.requestWorldFeed({ cursor: null })).toBe(false);
    expect(state.worldFeed.requestInFlight).toBe(false);

    expect(transport.requestWorldFeed({ cursor: null })).toBe(true);
    expect(state.worldFeed.requestInFlight).toBe(true);
    expect(sendJson).toHaveBeenCalledTimes(2);
  });

  it("B2 & A3: cancels superseded quote awaits on invalidation/disconnect, correlates request_auth_nonce, and clears pending war quotes on resetForConnection", async () => {
    let resolveAuth;
    const authGate = new Promise((resolve) => {
      resolveAuth = resolve;
    });
    let socket = { readyState: WebSocket.OPEN };
    const state = {
      auth: { available: true, playerId: "p1", publicKey: "pk1", boundAgentId: "agent-0" },
      powerSaleQuote: null,
      powerSaleQuoteRequest: { status: "idle", error: null },
      governanceVoteQuote: null,
      governanceVoteQuoteRequest: { status: "idle", error: null },
      warDeclarationQuote: null,
      warDeclarationQuoteRequest: { status: "idle", error: null },
      marketQuoteDecision: null,
      marketQuoteDecisionRequest: { status: "idle", error: null },
      refineQuotePreflight: { ok: true },
      refineQuoteRequest: { status: "pending", error: null },
      productValidationQuote: { product_id: "x" },
      productValidationQuoteRequest: { status: "pending", error: null },
      powerSurvivalQuote: null,
      powerSurvivalQuoteRequest: { status: "idle", error: null },
      scheduleRecipeQuote: null,
      scheduleRecipeQuoteRequest: { status: "idle", error: null },
      transferMaterialQuote: null,
      transferMaterialQuoteRequest: { status: "idle", error: null },
      fragmentRefillPreview: null,
      fragmentRefillPreviewRequest: { status: "idle", error: null },
    };
    const sendJson = vi.fn();
    let nonceCounter = 100;
    const deps = () => ({
      buildAuthEnvelope: (p) => p,
      clone: structuredClone,
      ensureHostedPlayerAuthAvailable: () => authGate,
      ensureRegisteredPlayerSession: vi.fn(),
      getSocket: () => socket,
      isTestApiEnabled: () => false,
      nextAuthNonce: () => ++nonceCounter,
      render: vi.fn(),
      sendJson,
      signAuthPayload: vi.fn(async () => "sig"),
      state,
    });

    const powerSaleQuote = createPowerSaleQuoteIntegration(deps);
    const inFlightPowerSale = powerSaleQuote.requestPowerSaleQuote("agent-buyer", 5, 1);
    powerSaleQuote.invalidatePowerSaleQuote();
    resolveAuth();
    await expect(inFlightPowerSale).resolves.toMatchObject({ ok: false });
    expect(state.powerSaleQuoteRequest.status).toBe("idle");
    expect(sendJson).not.toHaveBeenCalled();

    await expect(powerSaleQuote.requestPowerSaleQuote("agent-buyer", 5, 1)).resolves.toMatchObject({ ok: true });
    const assignedNonce = state.powerSaleQuoteRequest.requestAuthNonce;
    expect(powerSaleQuote.handlePowerSaleQuote({ sale_amount: 5, request_auth_nonce: assignedNonce + 99 })).toBe(false);
    expect(powerSaleQuote.handlePowerSaleQuote({ sale_amount: 5, request_auth_nonce: assignedNonce })).toBe(true);
    expect(state.powerSaleQuoteRequest).toEqual({ status: "received", error: null });

    const governanceVoteQuote = createGovernanceVoteQuoteIntegration(deps());
    await expect(governanceVoteQuote.requestGovernanceVoteQuote("", "approve", 1)).resolves.toMatchObject({ ok: false });
    expect(state.governanceVoteQuoteRequest.status).toBe("error");
    await expect(governanceVoteQuote.requestGovernanceVoteQuote("prop-1", "approve", 2)).resolves.toMatchObject({ ok: true });
    expect(governanceVoteQuote.handleGovernanceVoteQuote({ proposal_id: "prop-other", request_auth_nonce: state.governanceVoteQuoteRequest.requestAuthNonce })).toBe(false);
    expect(governanceVoteQuote.handleGovernanceVoteQuote({ proposal_id: "prop-1", request_auth_nonce: state.governanceVoteQuoteRequest.requestAuthNonce })).toBe(true);

    const marketQuoteDecision = createMarketQuoteDecisionIntegration(deps());
    await expect(marketQuoteDecision.requestMarketQuoteDecision([])).resolves.toMatchObject({ ok: false });
    expect(state.marketQuoteDecisionRequest.status).toBe("error");

    const warDeclarationQuote = createWarDeclarationQuoteIntegration(deps());
    await expect(warDeclarationQuote.requestWarDeclarationQuote("red", "blue", 3)).resolves.toMatchObject({ ok: true });
    expect(state.warDeclarationQuoteRequest.status).toBe("pending");
    expect(warDeclarationQuote.invalidateWarDeclarationQuoteForAuthoritativeSnapshot()).toBe(false);

    const facade = createViewerQuoteProtocolFacade({
      fragmentRefillPreview: { handleFragmentRefillPreview: vi.fn(), handleFragmentRefillPreviewError: vi.fn(() => false), invalidateFragmentRefillPreview: vi.fn() },
      governanceVoteQuote,
      handleRefineQuoteError: vi.fn(() => false),
      handleRefineQuotePreflight: vi.fn(),
      marketQuoteDecision,
      powerSaleQuote,
      powerSurvivalQuote: { handlePowerSurvivalQuote: vi.fn(), handlePowerSurvivalQuoteError: vi.fn(() => false), invalidatePowerSurvivalQuote: vi.fn() },
      productValidationQuote: { handleProductValidationQuote: vi.fn(), handleProductValidationQuoteError: vi.fn(() => false), resetProductValidationQuoteRequest: () => { state.productValidationQuote = null; state.productValidationQuoteRequest = { status: "idle", error: null }; } },
      scheduleRecipeQuote: { handleScheduleRecipeQuote: vi.fn(), handleScheduleRecipeQuoteError: vi.fn(() => false), invalidateScheduleRecipeQuote: vi.fn() },
      state,
      transferMaterialQuote: { handleTransferMaterialQuote: vi.fn(), handleTransferMaterialQuoteError: vi.fn(() => false), invalidateTransferMaterialQuote: vi.fn() },
      warDeclarationQuote,
    });
    facade.resetForConnection();
    expect(state.warDeclarationQuoteRequest).toEqual({ status: "idle", error: null });
    expect(state.refineQuoteRequest).toEqual({ status: "idle", error: null });
    expect(state.productValidationQuoteRequest).toEqual({ status: "idle", error: null });
  });

  it("A5 & U1: guards renew() result lookup by gameplay scope, catches authoritative recovery failures, and localizes control-lost & gameplay copy in zh", async () => {
    const state = {
      uiLocale: "zh",
      logicalTime: 12,
      worldId: "world-1",
      gameplayResultLookup: { keep: true },
      lastGameplayActionFeedback: null,
      auth: {
        available: true,
        source: "hosted_account_cookie",
        hostedAccountId: "acct-1",
        playerId: "player-1",
        publicKey: "pk-1",
        boundAgentId: "agent-0",
      },
    };
    const controlLoss = createViewerControlLossModule({ render: vi.fn(), state });
    controlLoss.markControlLost("agent-0");
    expect(state.auth.recoveryErrorMessage).toBe(VIEWER_CONTROL_LOST_MESSAGE_ZH);
    state.uiLocale = "en";
    expect(controlLoss.hiddenResponse().message).toBe(VIEWER_CONTROL_LOST_MESSAGE);

    state.uiLocale = "zh";
    let resolveRenew;
    const renewPromise = new Promise((resolve) => {
      resolveRenew = resolve;
    });
    const sendJson = vi.fn();
    const gameplayModule = createViewerGameplayActionModule({
      state,
      getSocket: () => ({ readyState: WebSocket.OPEN }),
      hostedWorldAccount: {
        hasPendingGameplayRequest: () => false,
        rememberGameplayRequest: vi.fn(),
        handleAuthorizationExpired: vi.fn(),
        renew: () => renewPromise,
      },
      quoteProtocolFacade: { handleQuoteGameplayActionError: () => false },
      clone: structuredClone,
      nextRequestId: () => 1,
      render: vi.fn(),
      sendJson,
      requestSnapshotSafe: () => true,
      sendControl: vi.fn(),
      currentBoundAgentControlError: () => null,
      sameSemanticFeedback: (a, b) => a === b,
      snapshotSemanticFeedback: (f) => ({ ...f }),
      createSemanticFeedback: (kind, action, agentId, extra) => ({ id: 1, kind, action, agentId, stage: "sent", requestAuthNonce: 77, ...extra }),
      ensureHostedPlayerAuthAvailable: vi.fn(),
      assertSemanticCapability: vi.fn(),
      ensureRegisteredPlayerSession: vi.fn(),
      buildGameplayActionAuthProof: vi.fn(async () => ({ nonce: 77, player_id: "player-1", public_key: "pk-1" })),
      scheduleGameplayActionAckTimeout: vi.fn(),
      clearPendingGameplayActionAckTimer: vi.fn(),
      markCurrentGameplayActionFeedbackError: vi.fn(),
      acceptRuntimeAckIdentity: () => true,
      isHostedAuthExpired: (e) => e?.code === "hosted_authorization_expired",
    });

    const feedback = { id: 1, kind: "gameplay_action", action: "inspect_target", agentId: "agent-0", targetAgentId: "agent-0", stage: "sent", requestAuthNonce: 77 };
    state.lastGameplayActionFeedback = feedback;
    gameplayModule.handleGameplayActionError({
      code: "hosted_authorization_expired",
      action_id: "inspect_target",
      target_agent_id: "agent-0",
      request_auth_nonce: 77,
    });
    expect(state.lastGameplayActionFeedback.effect).toBe("托管授权已过期；正在核对权威执行结果");

    // Simulate switching account before renew resolves: must not wipe gameplayResultLookup or send lookup for new account
    state.auth.hostedAccountId = "acct-2";
    resolveRenew();
    await Promise.resolve();
    expect(state.gameplayResultLookup).toEqual({ keep: true });
    expect(sendJson).not.toHaveBeenCalled();

    const recoveryModule = createViewerAuthoritativeRecoveryModule({
      state,
      getPendingSessionRegisterWaiter: () => null,
      getViewerControlLossModule: () => controlLoss,
      hostedWorldAccount: { handleAuthorizationExpired: vi.fn(), renew: vi.fn() },
      cancelHostedLeaseRefresh: vi.fn(),
      clearPendingSessionRegisterWaiter: vi.fn(),
      stopHostedSessionRefreshLoop: vi.fn(),
      clearHostedPlayerSession: vi.fn(),
      resolveAuthBootstrap: () => ({ available: false }),
      refreshHostedAdmissionState: vi.fn(async () => {}),
      releaseHostedPlayerSlot: vi.fn(async () => {}),
      sendJson: vi.fn(),
      render: vi.fn(),
      acceptRuntimeAckIdentity: () => true,
      clearHostedRuntimeSyncTimer: vi.fn(),
      persistHostedPlayerSession: vi.fn(),
      refreshHostedPlayerLease: vi.fn(async () => {}),
      syncHostedSessionRefreshLoop: vi.fn(),
      resolvePendingSessionRegisterWaiterAfterRuntimeAck: vi.fn(),
      maybeRecoverLocalTestStarterBindingFromSnapshot: vi.fn(),
      requestSnapshotSafe: vi.fn(),
      canAutoIssueHostedPlayerSession: () => true,
      isHostedAuthExpired: () => false,
      recoveryErrorRequiresExplicitRebind: () => false,
      ensureRegisteredPlayerSession: vi.fn(async () => {
        throw new Error("re-register boom");
      }),
      latestRequestedAgentId: () => "agent-0",
      rebindAgentIdFromRecoveryError: () => null,
      markPendingSemanticRebind: vi.fn(),
      retryPendingSessionRegisterWaiterWithForceRebind: vi.fn(),
    });
    recoveryModule.handleAuthoritativeRecoveryError({ code: "session_not_found", message: "missing" });
    await Promise.resolve();
    expect(state.auth.runtimeStatus).toBe("missing");
  });

  it("U2: gates pending ProductValidationQuotePanel, fixes TransferMaterial Route IDs aria-label, and shows stale warnings across quote panels on input drift", () => {
    const pvView = render(() => (
      <ProductValidationQuotePanel
        quote={{ product_id: "logistics_drone", submission_allowed: true }}
        requestState={{ status: "pending" }}
        requestProductValidationQuote={vi.fn()}
        locale="en"
        tr={tr}
      />
    ));
    const pvPanel = within(pvView.getByTestId("product-validation-quote-panel"));
    expect(pvPanel.getByRole("button", { name: /Requesting quote/i })).toBeDisabled();
    expect(pvPanel.queryByTestId("product-validation-quote")).not.toBeInTheDocument();
    pvView.unmount();

    const pvStale = render(() => (
      <ProductValidationQuotePanel
        quote={{ product_id: "logistics_drone", submission_allowed: true }}
        requestState={{ status: "received" }}
        requestProductValidationQuote={vi.fn()}
        locale="en"
        tr={tr}
      />
    ));
    fireEvent.input(within(pvStale.getByTestId("product-validation-quote-panel")).getByRole("spinbutton", { name: "Amount" }), { target: { value: "3" } });
    expect(within(pvStale.getByTestId("product-validation-quote-panel")).getByRole("status")).toHaveTextContent(/Inputs changed; this quote is stale/i);
    pvStale.unmount();

    const srView = render(() => (
      <ScheduleRecipeQuotePanel
        quote={{ factory_id: "factory-0", recipe_id: "assemble_hardware", batches: 1 }}
        requestState={{ status: "received" }}
        requestScheduleRecipeQuote={vi.fn()}
        locale="zh"
        tr={tr}
      />
    ));
    fireEvent.input(within(srView.getByTestId("schedule-recipe-quote-panel")).getByLabelText("批次"), { target: { value: "4" } });
    expect(within(srView.getByTestId("schedule-recipe-quote-panel")).getByRole("status")).toHaveTextContent("输入已变更；当前预估已过期");
    srView.unmount();

    const tmView = render(() => (
      <TransferMaterialQuotePanel
        requesterAgentId="agent-0"
        quote={{ kind: "iron_ingot", submission_feasible: true }}
        requestState={{ status: "received" }}
        requestTransferMaterialQuote={vi.fn()}
        locale="en"
        tr={tr}
      />
    ));
    const tmPanel = within(tmView.getByTestId("transfer-material-quote-panel"));
    expect(tmPanel.getByLabelText("Route IDs (optional, ordered)")).toBeInTheDocument();
    fireEvent.input(tmPanel.getByLabelText("Amount"), { target: { value: "99" } });
    expect(tmPanel.getByRole("status")).toHaveTextContent(/Inputs changed; this quote is stale/i);
    tmView.unmount();

    const mqView = render(() => (
      <MarketQuoteDecisionPanel
        quote={{ contributions: [], submission_allowed: true }}
        requestState={{ status: "received" }}
        requestMarketQuoteDecision={vi.fn()}
        locale="en"
        tr={tr}
      />
    ));
    fireEvent.input(within(mqView.getByTestId("market-quote-decision-panel")).getByLabelText("Amount"), { target: { value: "8" } });
    expect(within(mqView.getByTestId("market-quote-decision-panel")).getByRole("status")).toHaveTextContent(/Inputs changed; this preview is stale/i);
    mqView.unmount();

    const gvView = render(() => (
      <GovernanceVoteQuotePanel
        quote={{ proposal_topic: "Solar", recommended_governance_action: "cast_vote" }}
        requestState={{ status: "received" }}
        requestGovernanceVoteQuote={vi.fn()}
        locale="en"
        tr={tr}
      />
    ));
    fireEvent.input(within(gvView.getByTestId("governance-vote-quote-panel")).getByLabelText("Vote weight"), { target: { value: "5" } });
    expect(within(gvView.getByTestId("governance-vote-quote-panel")).getByRole("status")).toHaveTextContent(/Inputs changed; this quote is stale/i);
    gvView.unmount();

    // Mid-flight input edit while quote is cleared and request is pending must mark eventual response stale
    const [flightQuote, setFlightQuote] = createSignal(null);
    const [flightReq, setFlightReq] = createSignal({ status: "idle" });
    const inFlightView = render(() => (
      <ProductValidationQuotePanel
        quote={flightQuote()}
        requestState={flightReq()}
        requestProductValidationQuote={async () => {
          setFlightQuote(null);
          setFlightReq({ status: "pending" });
          return { ok: true };
        }}
        locale="en"
        tr={tr}
      />
    ));
    const inFlightPanel = within(inFlightView.getByTestId("product-validation-quote-panel"));
    fireEvent.submit(inFlightView.getByTestId("product-validation-quote-request-form"));
    // Edit amount while quote is null and request is in-flight
    fireEvent.input(inFlightPanel.getByRole("spinbutton", { name: "Amount" }), { target: { value: "3" } });
    // Response arrives for amount 1
    setFlightQuote({ product_id: "logistics_drone", submission_allowed: true });
    setFlightReq({ status: "received" });
    expect(inFlightPanel.getByRole("status")).toHaveTextContent(/Inputs changed; this quote is stale/i);
    inFlightView.unmount();
  });
});
