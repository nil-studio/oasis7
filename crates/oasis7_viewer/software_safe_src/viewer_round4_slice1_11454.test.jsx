import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createViewerHostedAuthLifecycleModule } from "./viewer_hosted_auth_lifecycle_module.js";
import { createViewerLiveControlAndAuthProofModule } from "./viewer_live_control_and_auth_proof_module.js";
import { createViewerHostedSessionReconnectModule } from "./viewer_hosted_session_reconnect_module.js";
import { createViewerSessionRegisterModule } from "./viewer_session_register_module.js";
import {
  authCredentials,
  captureSessionContext,
  installSession,
  isSessionContextCurrent,
} from "./viewer_auth_session_module.js";
import {
  generateEphemeralEd25519Keypair,
  importSigningIdentity,
  setSigningIdentityLookup,
} from "./viewer_auth_crypto.js";
import { createSafeAlternativeModule } from "./viewer_safe_alternative_module.js";
import { SafeAlternativePanel, hasActiveSafeAlternativeState } from "./safe_alternative_panel.jsx";
import { FactoryProductionFailureDispositionCard } from "./factory_production_failure_disposition_card.jsx";
import { ReprioritizeActionForm } from "./reprioritize_action_form.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";
import { TargetsBeaconsCrisesSection } from "./targets_beacons_crises_section.jsx";
import { NextDispatchCliffhangerBar } from "./cliffhanger_relief_surface.jsx";
import * as core from "./legacy_core.js";
import { tr } from "./viewer_i18n.js";

describe("Viewer Round-4 Slice 1 (#11454: B1, B5, A1, A2, A4, A5, U1, U2, U5)", () => {
  beforeEach(() => {
    sessionStorage.clear();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("B1: rolls back syncInFlight and skips timeout arming when sendJson throws in sendReconnectSync / probeHostedRuntimeSession", async () => {
    const state = {
      connectionStatus: "connected",
      auth: {
        available: true,
        source: "hosted_account_cookie",
        playerId: "p-1",
        publicKey: "pk-1",
        syncInFlight: false,
        registrationStatus: "registered",
        runtimeStatus: "registered",
        recoveryErrorCode: null,
        recoveryErrorMessage: null,
      },
      strongAuth: {},
    };
    const scheduleHostedRuntimeSyncTimeout = vi.fn();
    const sendJson = vi.fn(() => {
      throw new Error("socket closed");
    });

    const lifecycle = createViewerHostedAuthLifecycleModule({
      state,
      LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE: "legacy_bootstrap",
      HOSTED_STRONG_AUTH_GRANT_ROUTE: "/grant",
      HOSTED_PLAYER_SESSION_RELEASE_ROUTE: "/release",
      isHostedPublicJoinDeploymentMode: () => true,
      initialWsUrl: () => "ws://127.0.0.1:5011",
      resolveStoredLocalTestPlayerSession: () => null,
      installSession: vi.fn(),
      generateEphemeralEd25519Keypair: vi.fn(),
      getAuthNonceCounter: () => 0,
      persistLocalTestPlayerSession: vi.fn(),
      maybeRecoverLocalTestStarterBindingFromSnapshot: vi.fn(),
      ensureHostedAuthSigningKey: vi.fn(async (a) => a),
      authCredentials: () => ({}),
      scheduleHostedRuntimeSyncTimeout,
      sendJson,
      clone: (v) => structuredClone(v),
      render: vi.fn(),
    });

    expect(() => lifecycle.probeHostedRuntimeSession()).toThrow("socket closed");
    expect(state.auth.syncInFlight).toBe(false);
    expect(state.auth.runtimeStatus).toBe("registered");
    expect(scheduleHostedRuntimeSyncTimeout).not.toHaveBeenCalled();

    await expect(lifecycle.sendReconnectSync()).rejects.toThrow("socket closed");
    expect(state.auth.syncInFlight).toBe(false);
    expect(state.auth.registrationStatus).toBe("registered");
    expect(state.auth.runtimeStatus).toBe("registered");
    expect(scheduleHostedRuntimeSyncTimeout).not.toHaveBeenCalled();
  });

  it("A1: rejects sendAgencyControl when player identity switches during signing and cleans up pendingAgencyAcks on sendJson failure", async () => {
    const kp = await generateEphemeralEd25519Keypair();
    const signingId = await importSigningIdentity(kp.publicKey, kp.privateKey);
    setSigningIdentityLookup(() => signingId, () => 1);

    const sock = { readyState: WebSocket.OPEN };
    const state = {
      auth: { available: true, playerId: "p-1", publicKey: kp.publicKey, boundAgentId: "agent-0" },
      worldFeed: { status: "ready", worldId: "w-1", reorgEpoch: "0", stale: false },
      viewerProtocol: { capabilities: [] },
      pendingAgencyAcks: new Map(),
    };
    const sendJson = vi.fn(() => {
      throw new Error("ws broken");
    });

    const liveMod = createViewerLiveControlAndAuthProofModule({
      state,
      getSocket: () => sock,
      nextRequestId: () => 1,
      nextAuthNonce: () => 1,
      ensureHostedPlayerAuthAvailable: vi.fn(async () => {}),
      ensureRegisteredPlayerSession: vi.fn(async () => {}),
      sendJson,
      render: vi.fn(),
      clone: (v) => structuredClone(v),
    });

    const origSign = crypto.subtle.sign.bind(crypto.subtle);
    const signSpy = vi.spyOn(crypto.subtle, "sign").mockImplementationOnce(async (...args) => {
      const sig = await origSign(...args);
      state.auth.playerId = "p-2";
      return sig;
    });

    await expect(
      liveMod.sendAgencyControl("agent-0", { operation: "ping" }, "req-1", { awaitAck: true }),
    ).rejects.toThrow("world authority changed during agency control signing");
    expect(sendJson).not.toHaveBeenCalled();
    signSpy.mockRestore();

    state.auth.playerId = "p-1";
    await expect(
      liveMod.sendAgencyControl("agent-0", { operation: "ping" }, "req-2", { awaitAck: true }),
    ).rejects.toThrow("ws broken");
    expect(state.pendingAgencyAcks.size).toBe(0);
  });

  it("A2: skips onRefreshFailure when refreshHostedPlayerLease returns superseded null and aborts dispatchSessionRegisterRequest if renew invalidates context", async () => {
    const onRefreshFailure = vi.fn();
    const recState = { auth: {} };
    await installSession(recState, {
      available: true,
      source: "hosted_browser_storage",
      playerId: "p-1",
      releaseToken: "rel-1",
      publicKey: null,
      privateKey: null,
      syncInFlight: false,
    });
    const reconnectMod = createViewerHostedSessionReconnectModule({
      authHasSigningKeyMaterial: () => false,
      legacyViewerAuthBootstrapSource: "legacy_bootstrap",
      onRefreshFailure,
      refreshHostedPlayerLease: vi.fn(async () => null),
      registerHostedPlayerSession: vi.fn(),
      sendReconnectSync: vi.fn(),
      state: recState,
    });
    await expect(reconnectMod.syncHostedPlayerSessionOnConnect()).resolves.toMatchObject({
      ok: false,
      skipped: true,
    });
    expect(onRefreshFailure).not.toHaveBeenCalled();

    let connGen = 1;
    const regState = {
      wsUrl: "ws://127.0.0.1:5011",
      auth: {
        available: true,
        source: "hosted_account_cookie",
        playerId: "p-1",
        publicKey: "pk-1",
        registrationStatus: "issued",
        runtimeStatus: "issued",
        syncInFlight: false,
      },
    };
    const regMod = createViewerSessionRegisterModule({
      state: regState,
      windowRef: window,
      LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE: "legacy_bootstrap",
      SESSION_REGISTER_ACK_TIMEOUT_MS: 5000,
      getWaiter: () => null,
      setWaiter: vi.fn(),
      isTestApiEnabled: () => true,
      clearHostedRuntimeSyncTimer: vi.fn(),
      captureSessionContext,
      isSessionContextCurrent,
      authCredentials,
      ensureHostedAuthSigningKey: vi.fn(async (a) => a),
      authConnectionGeneration: () => connGen,
      hostedWorldAccount: {
        renew: vi.fn(async () => {
          connGen += 1;
          regState.auth = {
            ...regState.auth,
            playerId: "p-new",
            registrationStatus: "registered",
            syncInFlight: false,
          };
        }),
      },
      refreshHostedPlayerLease: vi.fn(),
      buildSessionRegisterAuthProof: vi.fn(async () => ({})),
      sendJson: vi.fn(),
      render: vi.fn(),
    });

    await expect(regMod.dispatchSessionRegisterRequest("agent-0", false)).rejects.toThrow(
      "registration context was invalidated",
    );
    expect(regState.auth.registrationStatus).toBe("registered");
    expect(regState.auth.syncInFlight).toBe(false);
  });

  it("A4: blocks concurrent SafeAlternativeModule.command during async refresh/signing and formats rejected outcomes without raw JSON.stringify", async () => {
    let releaseRefresh;
    const refreshOwner = vi.fn(
      () =>
        new Promise((res) => {
          releaseRefresh = res;
        }),
    );
    const state = {
      auth: { publicKey: "ab".repeat(32), playerId: "p", boundAgentId: "a", privateKey: null },
      worldFeed: { worldId: "w", reorgEpoch: "0", stale: false },
      viewerProtocol: { capabilities: ["canonical_agent_chat_v1"] },
      canonicalOwnerWorldIdentity: { world_id: "w", genesis_digest: "g" },
      canonicalAgentOwnerView: {
        agent_id: "a",
        player_id: "p",
        public_key: "ab".repeat(32),
        world_id: "w",
        reorg_epoch: 0,
        canonical_authority: { branch_id: "b", agent_identity_generation: 1 },
      },
      logicalTime: 10,
    };
    const sendJson = vi.fn();
    const mod = createSafeAlternativeModule({ state, sendJson, render: vi.fn(), refreshOwner });

    const proposeOp = {
      operation: "propose",
      data: {
        request_id: "r-1",
        original: { goal: "move", waypoints: [{ x_cm: 1, y_cm: 0, z_cm: 0 }], arrival_tick: 12 },
        valid_until_tick: 30,
      },
    };
    const first = mod.command(proposeOp);
    expect(state.safeAlternative.busy).toBe(true);
    await expect(mod.command(proposeOp)).rejects.toThrow("already in flight");
    releaseRefresh();
    await first.catch(() => {});
    expect(state.safeAlternative.busy).toBe(false);

    const fakeOriginal = {
      request: {
        agent_id: "a",
        owner_binding: "p",
        reorg_epoch: 0,
        world_id: "w",
        branch_id: "b",
        owner_generation: 1,
        operation: proposeOp,
      },
      subject_public_key: "ab".repeat(32),
      signature_hex: "cd".repeat(64),
    };
    state.safeAlternative.original = fakeOriginal;
    state.safeAlternative.status = "unknown";
    mod.receive({
      request: fakeOriginal,
      result: { outcome: { status: "rejected", reason: "policy_denied" } },
    });
    expect(state.safeAlternative.status).toBe("rejected");
    expect(state.safeAlternative.error).not.toContain("{");

    const view = render(() => (
      <SafeAlternativePanel core={{ state, safeAlternative: mod }} locale="zh" />
    ));
    expect(view.container.textContent).toContain("请求已拒绝");
    expect(view.container.textContent).not.toContain('{"status"');
    view.unmount();

    // Initial proposal receiving an expired outcome with no reason/record keeps hasActiveSafeAlternativeState true.
    state.safeAlternative.record = null;
    state.safeAlternative.original = fakeOriginal;
    state.safeAlternative.status = "unknown";
    mod.receive({
      request: fakeOriginal,
      result: { outcome: { status: "expired" } },
    });
    expect(state.safeAlternative.status).toBe("expired");
    expect(state.safeAlternative.error).toBe("");
    expect(hasActiveSafeAlternativeState({ state })).toBe(true);
    const expiredView = render(() => (
      <SafeAlternativePanel core={{ state, safeAlternative: mod }} locale="en" />
    ));
    expect(expiredView.container.querySelector("details")).toHaveAttribute("data-safe-alt-active", "true");
    expect(expiredView.container.textContent).toContain("Expired");
    expiredView.unmount();

    // Transient ui.busy during initial proposal must not relocate complementary <Show> slots or drop pre-send errors.
    state.safeAlternative = { record: null, original: null, status: "idle", error: "", outcome: null, busy: false };
    state.safeAlternativeDraft = {
      goal: "move",
      waypoints: '[{"x_cm":1,"y_cm":0,"z_cm":0},{"x_cm":2,"y_cm":0,"z_cm":0}]',
      arrival: "-5",
    };
    refreshOwner.mockResolvedValueOnce(undefined);
    const [rev, setRev] = createSignal(0);
    const modWithRender = createSafeAlternativeModule({
      state,
      sendJson,
      render: () => setRev((n) => n + 1),
      refreshOwner,
    });
    const dualSlot = render(() => {
      rev();
      const active = hasActiveSafeAlternativeState({ state });
      return active ? (
        <div data-slot="promoted">
          <SafeAlternativePanel core={{ state, safeAlternative: modWithRender }} locale="en" />
        </div>
      ) : (
        <div data-slot="deferred">
          <SafeAlternativePanel core={{ state, safeAlternative: modWithRender }} locale="en" />
        </div>
      );
    });
    fireEvent.click(dualSlot.getByRole("button", { name: "Compare alternatives" }));
    await vi.waitFor(() => {
      expect(dualSlot.container.querySelector('[data-slot="deferred"]')).not.toBeNull();
      expect(dualSlot.container.textContent).toContain("Valid original goal, centimeter coordinates and optional arrival tick required");
    });
  });

  it("B5: disables FactoryProductionFailureDispositionCard recovery action button when disabledReason is present", () => {
    const onAction = vi.fn();
    render(() => (
      <FactoryProductionFailureDispositionCard
        locale="en"
        localeText={tr}
        onAction={onAction}
        disposition={{
          failureKind: "PowerShortfall",
          consumedInputs: [],
          lostInputs: [],
          consumedPower: 0,
          lostPower: 0,
          recoveryAction: {
            actionId: "resume_batch",
            label: "Resume batch",
            executeKind: "direct",
            disabledReason: "Insufficient depot power",
          },
        }}
      />
    ));

    const btn = screen.getByTestId("factory-failure-recovery-action");
    expect(btn).toBeDisabled();
    fireEvent.click(btn);
    expect(onAction).not.toHaveBeenCalled();
  });

  it("A5 + U5: prevents duplicate in-flight dispatch & cross-agent state leak across ReprioritizeActionForm, StandingPolicyDilemmaSurface, and SubsurfaceDiscoverySurface, and localizes EN blocker_code", async () => {
    const [targetAgent, setTargetAgent] = createSignal("agent-a");
    const promptSpy = vi.spyOn(core, "sendPromptControl").mockImplementation(() => {
      const fb = { id: 77, action: "prompt_apply", agentId: "agent-a", stage: "sent", requestId: 9 };
      core.state.lastPromptFeedback = fb;
      return { ok: true, feedback: fb };
    });

    const repView = render(() => (
      <ReprioritizeActionForm
        locale="en"
        tr={tr}
        observeState={() => {}}
        action={{ label: "Reprioritize", targetAgentId: targetAgent() }}
      />
    ));
    fireEvent.click(repView.getByTestId("viewer-available-action-reprioritize"));
    const textarea = repView.container.querySelector("#viewer-reprioritize-goal");
    fireEvent.input(textarea, { target: { value: "Secure north relay" } });
    fireEvent.submit(repView.container.querySelector("form"));
    fireEvent.submit(repView.container.querySelector("form"));
    expect(promptSpy).toHaveBeenCalledTimes(1);

    setTargetAgent("agent-b");
    expect(repView.getByTestId("viewer-reprioritize-action")).toHaveAttribute("data-reprioritize-open", "false");
    promptSpy.mockRestore();
    repView.unmount();

    let resolveAgency;
    const sendAgencyControl = vi.fn(
      () =>
        new Promise((res) => {
          resolveAgency = res;
        }),
    );
    const spdCore = {
      state: {
        logicalTime: 10,
        snapshot: {
          player_gameplay: {
            dilemma_inbox: {
              cards: [
                {
                  card_id: "c-1",
                  escalation_cause: { priority_class: "guardrail_breached", policy_id: "pol-active", summary: "Power dip" },
                  verified_options: [
                    {
                      kind: "pause_standing_policy",
                      action_ref: "standing_policy:pause:pol-active",
                      label: "Pause policy",
                      allowed: true,
                    },
                  ],
                },
              ],
            },
            standing_policies: [
              {
                policy_id: "pol-active",
                revision: 1,
                status: { status: "active" },
              },
              {
                policy_id: "pol-pending",
                revision: 2,
                status: { status: "paused_by_owner" },
                last_submitted_request: { disposition: { state: "pending" } },
              },
            ],
            starter_cognitive_folding: {
              owner_electricity: 120,
              secondary_drawer_default_collapsed: true,
              pipeline_summary: {
                stages: [
                  {
                    stage: "blocked",
                    count: 1,
                    entries: [{ summary: "Smelter stalled", blocker_code: "low_power" }],
                  },
                ],
              },
            },
          },
        },
      },
      sendAgencyControl,
    };

    const spdView = render(() => (
      <StandingPolicyDilemmaSurface core={spdCore} agentId="agent-0" locale="en" />
    ));
    expect(spdView.container.querySelector('[data-revoke-standing-policy="pol-pending"]')).toBeDisabled();
    fireEvent.click(spdView.container.querySelector('[data-pipeline-stage="blocked"]'));
    expect(spdView.container.textContent).toContain("Blocked: Low power");
    expect(spdView.container.textContent).not.toContain("(low_power)");

    const optBtn = spdView.container.querySelector('[data-dilemma-option="pause_standing_policy"]');
    fireEvent.click(optBtn);
    fireEvent.click(optBtn);
    expect(sendAgencyControl).toHaveBeenCalledTimes(1);
    resolveAgency({ ok: true, response: { status: "ok" } });
    spdView.unmount();

    const [activeSubAgent, setActiveSubAgent] = createSignal("agent-0");
    const subSendAgency = vi.fn(async () => ({ ok: true, response: { status: "ok" } }));
    const subCore = {
      state: {
        snapshot: {
          model: {
            agents: { "agent-0": {}, "agent-1": {} },
            locations: { "site-1": { id: "site-1", name: "Crater Alpha" } },
          },
          player_gameplay: {
            subsurface_site_masks: {
              "site-1": { unrevealed_subsurface_layer: true },
            },
            subsurface_pocket_reveals: [],
          },
        },
      },
      sendAgencyControl: subSendAgency,
    };
    const subView = render(() => (
      <SubsurfaceDiscoverySurface core={subCore} agentId={activeSubAgent()} locale="en" />
    ));
    const surveyBtn = () => subView.container.querySelector('[data-subsurface-survey-btn="site-1"]');
    fireEvent.click(surveyBtn());
    await vi.waitFor(() => {
      expect(surveyBtn()).toHaveTextContent("Dispatched");
    });
    expect(surveyBtn()).toBeDisabled();
    fireEvent.click(surveyBtn());
    expect(subSendAgency).toHaveBeenCalledTimes(1);

    setActiveSubAgent("agent-1");
    expect(surveyBtn()).not.toBeDisabled();
    expect(surveyBtn()).toHaveTextContent("Dispatch Survey");
    subView.unmount();
  });

  it("U1 + U2: avoids nested interactive roles/tabIndex inside target <button> cards and aligns cliffhanger <progress> accessible value", () => {
    const tView = render(() => (
      <TargetsBeaconsCrisesSection
        locale={() => "en"}
        activeCategory={() => "all"}
        hasCrises={() => true}
        hasBeacons={() => true}
        displayedCrises={() => [{ id: "crs-1", kind: "solar_storm", pos: { x_cm: 1000, y_cm: 2000 } }]}
        displayedBeacons={() => [{ id: "bcn-1", side: "buy", material_kind: "iron_ingot", qty: 5 }]}
        isSelectedTarget={() => true}
        resolveLocationLabel={(id) => id}
        onClearFilter={() => {}}
      />
    ));
    const outerButtons = [...tView.container.querySelectorAll("button.list-item")];
    expect(outerButtons.length).toBe(2);
    for (const btn of outerButtons) {
      expect(btn.querySelectorAll('button, a[href], [role="link"], [role="button"], [tabindex]')).toHaveLength(0);
    }
    tView.unmount();

    const cView = render(() => (
      <NextDispatchCliffhangerBar
        locale="zh"
        view={{
          progressBps: 8500,
          progressPct: 85,
          completedUnits: 17,
          targetUnits: 20,
          milestoneSummary: "首炉钢锭",
          remainingTicksOrUnits: "3",
        }}
      />
    ));
    const progress = cView.container.querySelector("progress");
    expect(progress).not.toBeNull();
    expect(progress.getAttribute("max")).toBe("10000");
    expect(progress.getAttribute("value")).toBe("8500");
    expect(progress.hasAttribute("aria-valuenow")).toBe(false);
    expect(progress.getAttribute("aria-label")).toBe("下一步触发进度");
  });
});

describe("Viewer Round-4 Slice 1 additional U1/U5 coverage (#11454)", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("U5: localizes strongAuth.lastGrantActionId status copy in InteractionAdvancedPanels across ZH and EN", async () => {
    const { InteractionAdvancedPanels } = await import("./viewer_interaction_advanced_panels.jsx");
    core.state.strongAuth.lastGrantActionId = "prompt_apply";
    core.state.strongAuth.lastGrantExpiresAtUnixMs = 1790000000000;
    try {
      const baseProps = {
        PanelSection: (sp) => <section>{sp.children}</section>,
        FeedbackCard: () => null,
        canControlSelectedAgent: () => true,
        promptOverridesVisible: () => true,
        promptControlsEnabled: () => true,
        promptControlDisabledReason: () => "",
        promptSettingsSummary: () => "",
        promptSettingsButtonLabel: () => "Toggle",
        promptVersionState: () => ({ currentVersion: 1, nextRollbackTargetVersion: 0 }),
        authSurface: () => ({ capabilities: { prompt_control: { enabled: true } } }),
        promptFeedback: () => null,
        promptFeedbackDisplay: () => ({}),
        promptRecoveryRequired: () => false,
        mainTokenTransferCapability: () => ({ enabled: false }),
        assetLaneStatusText: () => "idle",
        mainTokenTransferPolicy: () => ({}),
        assetLaneDetail: () => "",
      };

      const zhView = render(() => <InteractionAdvancedPanels {...baseProps} locale={() => "zh"} />);
      expect(zhView.container.textContent).toContain("最近授权动作：prompt_apply");
      expect(zhView.container.textContent).not.toContain("lastGrant=");
      zhView.unmount();

      const enView = render(() => <InteractionAdvancedPanels {...baseProps} locale={() => "en"} />);
      expect(enView.container.textContent).toContain("Last grant: prompt_apply");
      expect(enView.container.textContent).not.toContain("lastGrant=");
      enView.unmount();
    } finally {
      core.state.strongAuth.lastGrantActionId = null;
      core.state.strongAuth.lastGrantExpiresAtUnixMs = null;
    }
  });
});
