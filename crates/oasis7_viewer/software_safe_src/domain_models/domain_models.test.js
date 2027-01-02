import * as viewerSelectorsNamespace from "./viewer_state_selectors.js";
import { describe, expect, it } from "vitest";
import {
  KEYED_ACTION_STATES,
  clearLastAgencyControlResponseIntent,
  createKeyedActionStore,
  selectAgentPromptProfile,
  selectAuthorityEpoch,
  selectChatDraft,
  selectHostedLoginState,
  selectPlayerGameplay,
  selectPromptDraft,
  selectSafeAlternativeDraft,
  selectSafeAlternativeState,
  selectSelectedTarget,
  selectViewerAuth,
  selectViewerSnapshot,
  selectViewerState,
  syncHostedAccountSignInIntent,
  updateChatDraftIntent,
  updatePromptDraftIntent,
  updateSafeAlternativeDraftIntent,
  updateStrongAuthApprovalCodeIntent,
} from "./index.js";

describe("L2 domain_models: createKeyedActionStore", () => {
  it("isolates composite entity keys during concurrent pending operations and blocks duplicate clicks on the same key", async () => {
    const store = createKeyedActionStore({ nowFn: () => 1000 });
    let resolveCardA;
    let resolveCardB;

    const promiseA = store.run("agent-0::site-a", () => new Promise((res) => { resolveCardA = res; }), {
      terminalSuccessState: KEYED_ACTION_STATES.DISPATCHED,
      allowReplayWhenDispatched: false,
    });

    expect(store.isBusy("agent-0::site-a")).toBe(true);
    expect(store.isBusy("agent-0::site-b")).toBe(false);
    expect(store.hasAnyBusy("agent-0::")).toBe(true);
    expect(store.hasAnyBusy("agent-1::")).toBe(false);

    // Duplicate trigger on card A is skipped immediately without calling actionFn
    let duplicateRan = false;
    const dupOutcome = await store.run("agent-0::site-a", async () => {
      duplicateRan = true;
    });
    expect(dupOutcome.skipped).toBe(true);
    expect(dupOutcome.reason).toBe("already_pending");
    expect(duplicateRan).toBe(false);

    // Card B runs independently while card A is still pending
    const promiseB = store.run("agent-0::site-b", () => new Promise((res) => { resolveCardB = res; }));
    expect(store.isBusy("agent-0::site-b")).toBe(true);

    resolveCardB({ ok: true });
    const resB = await promiseB;
    expect(resB.ok).toBe(true);
    expect(store.getStatus("agent-0::site-b")).toBe(KEYED_ACTION_STATES.IDLE);
    expect(store.isBusy("agent-0::site-a")).toBe(true);

    resolveCardA({ receiptId: "r-1" });
    const resA = await promiseA;
    expect(resA.ok).toBe(true);
    expect(store.getStatus("agent-0::site-a")).toBe(KEYED_ACTION_STATES.DISPATCHED);
    expect(store.getEntry("agent-0::site-a").data).toEqual({ receiptId: "r-1" });

    // Dispatched key rejects replay when allowReplayWhenDispatched=false
    const replay = await store.run("agent-0::site-a", async () => ({}), {
      allowReplayWhenDispatched: false,
    });
    expect(replay.skipped).toBe(true);
    expect(replay.reason).toBe("already_dispatched");
  });

  it("handles classifyResult rejections, thrown errors, disposition states, and prefix/key resets", async () => {
    const store = createKeyedActionStore();

    const rejected = await store.run(
      "policy:pol-1",
      async () => ({ ok: false, reason: "grant_expired" }),
      {
        classifyResult: (res) => (res?.ok === false
          ? { ok: false, status: KEYED_ACTION_STATES.EXPIRED, message: res.reason }
          : { ok: true }),
      },
    );
    expect(rejected.ok).toBe(false);
    expect(store.getStatus("policy:pol-1")).toBe(KEYED_ACTION_STATES.EXPIRED);
    expect(store.getError("policy:pol-1")).toBe("grant_expired");
    expect(store.lastError()).toBe("grant_expired");

    const unknownErr = Object.assign(new Error("ack timed out"), {
      dispositionState: KEYED_ACTION_STATES.OUTCOME_UNKNOWN,
    });
    const timedOut = await store.run("policy:pol-2", async () => {
      throw unknownErr;
    });
    expect(timedOut.ok).toBe(false);
    expect(store.getStatus("policy:pol-2")).toBe(KEYED_ACTION_STATES.OUTCOME_UNKNOWN);
    expect(store.getError("policy:pol-2")).toBe("ack timed out");

    await expect(
      store.run("policy:pol-3", async () => {
        throw new Error("fatal");
      }, { rethrow: true }),
    ).rejects.toThrow("fatal");
    expect(store.getStatus("policy:pol-3")).toBe(KEYED_ACTION_STATES.FAILED);

    store.resetKey("policy:pol-3");
    expect(store.getStatus("policy:pol-3")).toBe(KEYED_ACTION_STATES.IDLE);

    store.resetByPrefix("policy:");
    expect(store.getStatus("policy:pol-1")).toBe(KEYED_ACTION_STATES.IDLE);
    expect(store.getStatus("policy:pol-2")).toBe(KEYED_ACTION_STATES.IDLE);

    store.clearLastError();
    expect(store.lastError()).toBe("");

    expect(() => store.getStatus("   ")).toThrow(TypeError);
    expect(() => store.transition("k1", "bogus_status")).toThrow(RangeError);
  });

  it("drops stale in-flight completions and rejections across resetScope() when switching target agents", async () => {
    const store = createKeyedActionStore();
    let resolveInFlight;
    let rejectInFlight;

    const pResolve = store.run(
      "reprioritize::agent-a",
      () => new Promise((res) => { resolveInFlight = res; }),
      { terminalSuccessState: KEYED_ACTION_STATES.DISPATCHED },
    );
    const pReject = store.run(
      "reprioritize::agent-a-err",
      () => new Promise((_, rej) => { rejectInFlight = rej; }),
    );

    const nextEpoch = store.resetScope();
    expect(nextEpoch).toBe(1);
    expect(store.getScopeEpoch()).toBe(1);
    expect(store.isBusy("reprioritize::agent-a")).toBe(false);

    resolveInFlight({ ok: true });
    rejectInFlight(new Error("late failure from old agent"));

    const [out1, out2] = await Promise.all([pResolve, pReject]);
    expect(out1).toEqual({ skipped: true, stale: true, reason: "scope_reset" });
    expect(out2).toEqual({ skipped: true, stale: true, reason: "scope_reset" });
    expect(store.getStatus("reprioritize::agent-a")).toBe(KEYED_ACTION_STATES.IDLE);
    expect(store.lastError()).toBe("");
  });
});

describe("L2 domain_models: viewer_state_selectors & explicit intents", () => {
  it("reads domain slices safely and applies explicit draft/account/agency intents without raw view mutation", () => {
    const mockCore = {
      state: {
        selectedKind: "agent",
        selectedId: "agent-7",
        selectedObject: { id: "agent-7" },
        viewerProtocol: { authorityEpoch: 19 },
        auth: { available: true, boundAgentId: "agent-7" },
        hostedLogin: { accountSignedIn: false, accountId: null },
        lastAgencyControlResponse: { status: "error" },
        safeAlternative: { status: "awaiting_confirmation" },
        snapshot: {
          player_gameplay: { active_agent_id: "agent-7" },
          model: {
            agent_prompt_profiles: {
              "agent-7": { short_term_goal_override: "Hold relay" },
            },
          },
        },
      },
    };

    expect(selectViewerState(mockCore)).toBe(mockCore.state);
    expect(selectViewerSnapshot(mockCore)).toBe(mockCore.state.snapshot);
    expect(selectPlayerGameplay(mockCore)).toEqual({ active_agent_id: "agent-7" });
    expect(selectViewerAuth(mockCore)).toEqual({ available: true, boundAgentId: "agent-7" });
    expect(selectHostedLoginState(mockCore)).toEqual({ accountSignedIn: false, accountId: null });
    expect(selectSelectedTarget(mockCore)).toEqual({
      kind: "agent",
      id: "agent-7",
      object: { id: "agent-7" },
    });
    expect(selectAgentPromptProfile("agent-7", mockCore)).toEqual({
      short_term_goal_override: "Hold relay",
    });
    expect(selectAuthorityEpoch(mockCore)).toBe(19);
    expect(selectSafeAlternativeState(mockCore)).toEqual({ status: "awaiting_confirmation" });

    updateChatDraftIntent(
      {
        agentId: "agent-7",
        message: "Inspect smelter",
        riskPosture: "guarded",
        candidateGuardrails: { electricity_floor: 40 },
      },
      mockCore,
    );
    expect(selectChatDraft(mockCore)).toEqual({
      agentId: "agent-7",
      message: "Inspect smelter",
      dirty: true,
      riskPosture: "guarded",
      candidateGuardrails: { electricity_floor: 40 },
    });

    updateChatDraftIntent({ message: "" }, mockCore);
    expect(selectChatDraft(mockCore).dirty).toBe(false);

    updatePromptDraftIntent(
      {
        systemPrompt: "Sys",
        shortTermGoal: "Short",
        longTermGoal: "Long",
        rollbackTargetVersion: -3.7,
        dirty: true,
      },
      mockCore,
    );
    expect(selectPromptDraft(mockCore)).toEqual({
      systemPrompt: "Sys",
      shortTermGoal: "Short",
      longTermGoal: "Long",
      rollbackTargetVersion: 0,
      dirty: true,
    });
    updatePromptDraftIntent({ rollbackTargetVersion: 4.9 }, mockCore);
    expect(selectPromptDraft(mockCore).rollbackTargetVersion).toBe(4);

    expect(updateStrongAuthApprovalCodeIntent("CODE-99", mockCore)).toBe("CODE-99");
    expect(mockCore.state.strongAuth.approvalCode).toBe("CODE-99");

    syncHostedAccountSignInIntent({ signedIn: true, accountId: "acct-42" }, mockCore);
    expect(mockCore.state.hostedLogin).toEqual({
      accountSignedIn: true,
      accountId: "acct-42",
    });

    clearLastAgencyControlResponseIntent(mockCore);
    expect(mockCore.state.lastAgencyControlResponse).toBeNull();

    updateSafeAlternativeDraftIntent(
      { goal: "North", waypoints: "[]", arrival: "55" },
      mockCore,
    );
    expect(selectSafeAlternativeDraft(mockCore)).toEqual({
      goal: "North",
      waypoints: "[]",
      arrival: "55",
    });

    // Null/missing state fail-safe guards
    const emptyCore = {};
    expect(selectViewerState(emptyCore)).toBeNull();
    expect(selectSelectedTarget(emptyCore)).toEqual({ kind: null, id: null, object: null });
    expect(updateChatDraftIntent({ message: "noop" }, emptyCore)).toBeNull();
    expect(updatePromptDraftIntent({ dirty: true }, emptyCore)).toBeNull();
    expect(updateStrongAuthApprovalCodeIntent("x", emptyCore)).toBe("");
    expect(syncHostedAccountSignInIntent({ signedIn: true }, emptyCore)).toBeNull();
  });

  it("exposes only the explicit audited L2->L3 surface and withholds test-only/internal legacy_core injectors", () => {
    expect(typeof viewerSelectorsNamespace.selectViewerState).toBe("function");
    expect(typeof viewerSelectorsNamespace.sendGameplayAction).toBe("function");
    expect("injectPowerSaleQuoteForTest" in viewerSelectorsNamespace).toBe(false);
    expect("disposeViewerTransportForTest" in viewerSelectorsNamespace).toBe(false);
    expect("expirePendingAgentChatOverallTimeoutForTest" in viewerSelectorsNamespace).toBe(false);
    expect("injectSnapshot" in viewerSelectorsNamespace).toBe(false);
    expect("registerPlayerSessionForTest" in viewerSelectorsNamespace).toBe(false);
    expect("handleControlCompletionAck" in viewerSelectorsNamespace).toBe(false);
  });
});
