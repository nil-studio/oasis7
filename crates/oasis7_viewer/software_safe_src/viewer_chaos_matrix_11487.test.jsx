import { createSignal } from "solid-js";
import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  createControllableAsyncGate,
  runAsyncActionChaosMatrix,
  runDegenerateViewportMatrix,
} from "./test_support/chaos_harness.js";
import { createViewerHostedAuthLifecycleModule } from "./viewer_hosted_auth_lifecycle_module.js";
import { createViewerLiveControlAndAuthProofModule } from "./viewer_live_control_and_auth_proof_module.js";
import { createSafeAlternativeModule } from "./viewer_safe_alternative_module.js";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";
import { createBrowserModelSession } from "./browser_model_session.js";
import { createPixelWorldHostRuntimeController } from "./pixel_world_host_runtime.js";
import { pixelWorldHotspotStyle } from "./pixel_world_hotspot_projection.js";
import { rendererEntityTargetStyle } from "./pixel_world_renderer_targets.jsx";
import { PixelWorldHostDiagnostics } from "./pixel_world_host_diagnostics.jsx";
import {
  generateEphemeralEd25519Keypair,
  importSigningIdentity,
  setSigningIdentityLookup,
} from "./viewer_auth_crypto.js";
import * as core from "./legacy_core.js";
import { tr } from "./viewer_i18n.js";

function createInMemoryWebStorage() {
  const map = new Map();
  return {
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => {
      map.set(key, String(value));
    },
    removeItem: (key) => {
      map.delete(key);
    },
    clear: () => {
      map.clear();
    },
  };
}

describe("Viewer L0-L2 async chaos & degenerate viewport matrices (#11487 Slice GATE-2)", () => {
  let sharedKeypair;
  let sharedSigningIdentity;

  beforeEach(async () => {
    sessionStorage.clear();
    localStorage.clear();
    if (!sharedKeypair) {
      sharedKeypair = await generateEphemeralEd25519Keypair();
      sharedSigningIdentity = await importSigningIdentity(sharedKeypair.publicKey, sharedKeypair.privateKey);
    }
    setSigningIdentityLookup(() => sharedSigningIdentity, () => 1);
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    vi.useRealTimers();
    document.body.innerHTML = "";
  });

  it("1. Hosted Reconnect (createViewerHostedAuthLifecycleModule.sendReconnectSync) survives 4-quadrant async chaos", async () => {
    await runAsyncActionChaosMatrix(async (scenario) => {
      const gate = createControllableAsyncGate();
      let fault = null;
      let pendingSyncTimers = 0;
      const dispatched = [];
      const state = {
        connectionStatus: "connected",
        auth: {
          available: true,
          source: "hosted_account_cookie",
          playerId: "player-1",
          publicKey: "pk-1",
          syncInFlight: false,
          registrationStatus: "registered",
          runtimeStatus: "registered",
          recoveryErrorCode: null,
          recoveryErrorMessage: null,
        },
        strongAuth: {},
      };

      const ensureHostedAuthSigningKey = vi.fn(async (authSnapshot) => {
        if (scenario === "mid_await_disconnect" || scenario === "mid_await_identity_switch" || scenario === "double_dispatch") {
          await gate.wait();
        }
        if (fault === "async_reject") {
          throw new Error("key_derivation_failed");
        }
        return authSnapshot;
      });

      const sendJson = vi.fn((frame) => {
        if (fault === "sync_throw") {
          throw new Error("ws_send_closed");
        }
        dispatched.push(frame);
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
        ensureHostedAuthSigningKey,
        authCredentials: () => ({}),
        scheduleHostedRuntimeSyncTimeout: () => {
          pendingSyncTimers += 1;
        },
        sendJson,
        clone: (v) => structuredClone(v),
        render: vi.fn(),
      });

      return {
        invoke: () => lifecycle.sendReconnectSync(),
        waitForSuspend: () => gate.waitUntilReached(),
        resumeSuspend: () => gate.resolve(),
        simulateDisconnect: () => {
          state.connectionStatus = "disconnected";
        },
        simulateIdentitySwitch: () => {
          state.auth = {
            ...state.auth,
            playerId: "player-2",
            publicKey: "pk-2",
            syncInFlight: false,
          };
        },
        injectFault: (kind) => {
          fault = kind;
        },
        clearFaultAndVerifyRecovery: async () => {
          fault = null;
          await lifecycle.sendReconnectSync();
          expect(dispatched).toHaveLength(1);
          // Simulate authoritative ack clearing transient runtime sync flag
          state.auth.syncInFlight = false;
          pendingSyncTimers = 0;
        },
        // Once reconnect_sync frame is dispatched over WS, syncInFlight awaits server reply;
        // before/without a successful send, syncInFlight must never remain stuck at true.
        isInFlight: () => (dispatched.length === 0 ? Boolean(state.auth.syncInFlight) : false),
        getPendingTimersCount: () => (dispatched.length === 0 ? pendingSyncTimers : 0),
        getDispatchCount: () => dispatched.length,
        assertNoStaleWriteback: () => {
          expect(state.auth.registrationStatus).toBe("registered");
          expect(state.auth.runtimeStatus).toBe("registered");
        },
        assertIdentityIsolated: () => {
          expect(state.auth.playerId).toBe("player-2");
          expect(state.auth.syncInFlight).toBe(false);
        },
        triggerRetainedError: () => {
          state.auth.recoveryErrorMessage = "Reconnect authority probe failed; retry available";
        },
        getRetainedErrorText: () => state.auth.recoveryErrorMessage,
      };
    });
  });

  it("2. Agency Control Signing & Quote Dispatch (createViewerLiveControlAndAuthProofModule) survives 4-quadrant async chaos", async () => {
    await runAsyncActionChaosMatrix(async (scenario) => {
      const gate = createControllableAsyncGate();
      let fault = null;
      let nonceSeq = 0;
      let sock = { readyState: WebSocket.OPEN, addEventListener: () => {} };
      const dispatched = [];
      const state = {
        auth: {
          available: true,
          playerId: "player-1",
          publicKey: sharedKeypair.publicKey,
          boundAgentId: "agent-alpha",
        },
        worldFeed: { status: "ready", worldId: "world-1", reorgEpoch: "3", stale: false },
        viewerProtocol: { capabilities: [] },
        pendingAgencyAcks: new Map(),
        lastControlFeedback: null,
      };

      const ensureRegisteredPlayerSession = vi.fn(async () => {
        if (scenario === "mid_await_disconnect" || scenario === "mid_await_identity_switch" || scenario === "double_dispatch") {
          await gate.wait();
        }
        if (fault === "async_reject") {
          throw new Error("session_registration_rejected");
        }
      });

      const sendJson = vi.fn((frame) => {
        if (fault === "sync_throw") {
          throw new Error("ws_broken_pipe");
        }
        dispatched.push(frame);
        if (frame.type === "agency_control_request") {
          const resolveAck = state.pendingAgencyAcks.get(frame.request_id);
          state.pendingAgencyAcks.delete(frame.request_id);
          resolveAck?.({ status: "ok", request_id: frame.request_id });
        }
      });

      const liveMod = createViewerLiveControlAndAuthProofModule({
        state,
        getSocket: () => sock,
        nextRequestId: () => ++nonceSeq,
        nextAuthNonce: () => ++nonceSeq,
        parseStepCount: (v) => Number(v?.count || 0),
        snapshotControlFeedback: (f) => ({ ...f }),
        normalizedGameplayActions: () => [],
        gameplayProtocolAction: () => null,
        ensureHostedPlayerAuthAvailable: vi.fn(async () => {}),
        ensureRegisteredPlayerSession,
        sendJson,
        render: vi.fn(),
        clone: (v) => structuredClone(v),
      });

      return {
        invoke: () => liveMod.sendAgencyControl(null, { operation: "set_stance", mode: "cautious" }, "req-chaos-1", { awaitAck: true }),
        waitForSuspend: () => gate.waitUntilReached(),
        resumeSuspend: () => gate.resolve(),
        simulateDisconnect: () => {
          sock = { readyState: WebSocket.CLOSED, addEventListener: () => {} };
        },
        simulateIdentitySwitch: () => {
          state.auth.playerId = "player-2";
          state.auth.boundAgentId = "agent-beta";
        },
        injectFault: (kind) => {
          fault = kind;
        },
        clearFaultAndVerifyRecovery: async () => {
          fault = null;
          const res = await liveMod.sendAgencyControl(null, { operation: "set_stance", mode: "cautious" }, "req-chaos-1", { awaitAck: true });
          expect(res.ok).toBe(true);
        },
        isInFlight: () => state.pendingAgencyAcks.size > 0,
        getPendingTimersCount: () => state.pendingAgencyAcks.size,
        getDispatchCount: () => dispatched.length,
        assertIdentityIsolated: () => {
          expect(dispatched.some((f) => f.agent_id === "agent-alpha")).toBe(false);
          expect(state.pendingAgencyAcks.size).toBe(0);
        },
        triggerRetainedError: () => {
          liveMod.sendControl("step", { count: 0 });
        },
        getRetainedErrorText: () => state.lastControlFeedback?.reason || "",
      };
    });

    // Sub-matrix 2b: Quote Dispatch (requestRefineQuote -> executeSignedQuoteRequest)
    await runAsyncActionChaosMatrix(async (scenario) => {
      const gate = createControllableAsyncGate();
      let fault = null;
      let nonceSeq = 0;
      let sock = { readyState: WebSocket.OPEN, addEventListener: () => {} };
      const dispatched = [];
      const state = {
        auth: {
          available: true,
          playerId: "player-1",
          publicKey: sharedKeypair.publicKey,
          boundAgentId: "agent-alpha",
        },
        worldFeed: { status: "ready", worldId: "world-1", reorgEpoch: "3", stale: false },
        viewerProtocol: { capabilities: [] },
        refineQuoteRequest: { status: "idle", error: null },
        refineQuotePreflight: null,
        pendingAgencyAcks: new Map(),
        lastControlFeedback: null,
      };

      const ensureRegisteredPlayerSession = vi.fn(async () => {
        if (scenario === "mid_await_disconnect" || scenario === "mid_await_identity_switch" || scenario === "double_dispatch") {
          await gate.wait();
        }
        if (fault === "async_reject") {
          throw new Error("quote_session_sync_rejected");
        }
      });

      const sendJson = vi.fn((frame) => {
        if (fault === "sync_throw") {
          throw new Error("quote_ws_write_failed");
        }
        dispatched.push(frame);
        if (frame.type === "quote_refine_compound") {
          state.refineQuoteRequest = { status: "ready", error: null };
        }
      });

      const liveMod = createViewerLiveControlAndAuthProofModule({
        state,
        getSocket: () => sock,
        nextRequestId: () => ++nonceSeq,
        nextAuthNonce: () => ++nonceSeq,
        parseStepCount: (v) => Number(v?.count || 0),
        snapshotControlFeedback: (f) => ({ ...f }),
        normalizedGameplayActions: () => [],
        gameplayProtocolAction: () => null,
        ensureHostedPlayerAuthAvailable: vi.fn(async () => {}),
        ensureRegisteredPlayerSession,
        sendJson,
        render: vi.fn(),
        clone: (v) => structuredClone(v),
      });

      return {
        allowHandledErrorReturn: true,
        invoke: async () => {
          const res = await liveMod.requestRefineQuote(100);
          if (!res.ok) {
            throw new Error(res.reason || "quote_failed");
          }
          return res;
        },
        waitForSuspend: () => gate.waitUntilReached(),
        resumeSuspend: () => gate.resolve(),
        simulateDisconnect: () => {
          sock = { readyState: WebSocket.CLOSED, addEventListener: () => {} };
        },
        simulateIdentitySwitch: () => {
          state.auth.playerId = "player-2";
          state.auth.boundAgentId = "agent-beta";
        },
        injectFault: (kind) => {
          fault = kind;
        },
        assertRolledBack: () => {
          expect(state.refineQuoteRequest.status).toBe("error");
        },
        clearFaultAndVerifyRecovery: async () => {
          fault = null;
          const res = await liveMod.requestRefineQuote(100);
          expect(res.ok).toBe(true);
        },
        isInFlight: () => state.refineQuoteRequest?.status === "pending",
        getDispatchCount: () => dispatched.length,
        assertIdentityIsolated: () => {
          expect(dispatched).toHaveLength(0);
        },
        triggerRetainedError: async () => {
          await liveMod.requestRefineQuote(0);
        },
        getRetainedErrorText: () => state.refineQuoteRequest?.error || "",
      };
    });
  });

  it("3. Safe Alternative Command & Panel (createSafeAlternativeModule + SafeAlternativePanel) survives 4-quadrant async chaos and retains visible DOM errors", async () => {
    await runAsyncActionChaosMatrix(async (scenario) => {
      sessionStorage.clear();
      const gate = createControllableAsyncGate();
      let fault = null;
      const dispatched = [];
      const ownerViewA = {
        world_id: "world-1",
        reorg_epoch: 5,
        player_id: "player-a",
        public_key: sharedKeypair.publicKey,
        agent_id: "agent-a",
        canonical_authority: { branch_id: "main", agent_identity_generation: 1 },
      };
      const state = {
        connectionStatus: "connected",
        auth: {
          available: true,
          playerId: "player-a",
          publicKey: sharedKeypair.publicKey,
          boundAgentId: "agent-a",
        },
        worldFeed: { status: "ready", worldId: "world-1", reorgEpoch: 5, stale: false },
        viewerProtocol: { capabilities: [] },
        canonicalOwnerWorldIdentity: { world_id: "world-1", genesis_digest: "g-1" },
        canonicalAgentOwnerView: structuredClone(ownerViewA),
      };

      const [uiTick, setUiTick] = createSignal(0);
      const bumpRender = () => setUiTick((n) => n + 1);

      const refreshOwner = vi.fn(async () => {
        if (fault === "async_reject") {
          throw new Error("owner_refresh_failed");
        }
      });

      const sendJson = vi.fn((frame) => {
        if (fault === "sync_throw") {
          throw new Error("ws_transport_down");
        }
        dispatched.push(frame);
      });

      const safeAlt = createSafeAlternativeModule({
        state,
        sendJson,
        render: bumpRender,
        refreshOwner,
      });

      const validProposal = {
        operation: "propose",
        data: {
          request_id: "req-alt-1",
          original: {
            goal: "Reach relay ridge before storm",
            waypoints: [
              { x_cm: 1000, y_cm: 2000, z_cm: 0 },
              { x_cm: 3000, y_cm: 4000, z_cm: 0 },
            ],
            arrival_tick: 42,
          },
        },
      };

      const fakeCore = {
        state,
        safeAlternative: safeAlt,
      };

      const mounted = render(() => {
        uiTick();
        return <SafeAlternativePanel core={fakeCore} locale="en" />;
      });

      const origSubtleSign = crypto.subtle.sign.bind(crypto.subtle);
      const signSpy = vi.spyOn(crypto.subtle, "sign").mockImplementation(async (...args) => {
        if (scenario === "mid_await_disconnect" || scenario === "mid_await_identity_switch" || scenario === "double_dispatch") {
          await gate.wait();
        }
        return origSubtleSign(...args);
      });

      return {
        invoke: () => safeAlt.command(validProposal),
        waitForSuspend: () => gate.waitUntilReached(),
        resumeSuspend: () => gate.resolve(),
        simulateDisconnect: () => {
          state.connectionStatus = "disconnected";
          state.worldFeed.stale = true;
        },
        simulateIdentitySwitch: () => {
          // Switch active player/publicKey mid-signing before canonicalAgentOwnerView snapshot catches up
          state.auth.playerId = "player-b";
          state.auth.publicKey = "ff".repeat(32);
          state.auth.boundAgentId = "agent-b";
        },
        injectFault: (kind) => {
          fault = kind;
        },
        clearFaultAndVerifyRecovery: async () => {
          fault = null;
          if (state.safeAlternative.original) {
            safeAlt.recover(true);
            expect(dispatched).toHaveLength(1);
          }
        },
        isInFlight: () => Boolean(state.safeAlternative.busy),
        getDispatchCount: () => dispatched.length,
        assertNoStaleWriteback: () => {
          expect(state.safeAlternative.original).toBeNull();
          expect(sessionStorage.length).toBe(0);
        },
        assertIdentityIsolated: () => {
          const playerBKey = `oasis7.safe-alternative.v1:${"ff".repeat(32)}:agent-b:world-1`;
          expect(sessionStorage.getItem(playerBKey)).toBeNull();
          expect(state.safeAlternative.original).toBeNull();
        },
        triggerRetainedError: () => {
          const compareBtn = mounted.container.querySelector(".safe-alternative-panel__btn--primary");
          compareBtn?.click();
        },
        getRetainedErrorText: () => {
          const statusEl = mounted.container.querySelector(".safe-alternative-panel__status");
          return statusEl?.textContent || "";
        },
        cleanup: () => {
          signSpy.mockRestore();
          mounted.unmount();
        },
      };
    });
  });

  it("4. Browser Model Session (createBrowserModelSession.probe) survives 4-quadrant async chaos with zero timer or credential bleed", async () => {
    await runAsyncActionChaosMatrix(async (scenario) => {
      const gate = createControllableAsyncGate();
      let fault = null;
      let online = true;
      let visibilityState = "visible";
      const dispatchedProbes = [];
      const dispatchedFetches = [];
      const backingStorage = createInMemoryWebStorage();

      const locks = {
        request: async (_name, maybeOpts, maybeFn) => {
          const fn = typeof maybeOpts === "function" ? maybeOpts : maybeFn;
          return fn();
        },
      };

      const fetchImpl = vi.fn(async (url, init) => {
        const parsedBody = JSON.parse(String(init?.body || "{}"));
        const isFirstProbeLeg = typeof parsedBody.tool_choice === "object" && parsedBody.tool_choice !== null;
        if (
          isFirstProbeLeg
          && (scenario === "mid_await_disconnect" || scenario === "mid_await_identity_switch" || scenario === "double_dispatch")
        ) {
          await gate.wait();
        }
        if (init?.signal?.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        if (fault === "sync_throw") {
          throw new Error("network_unreachable_sync");
        }
        if (fault === "async_reject") {
          return Promise.reject(new Error("upstream_502"));
        }
        dispatchedFetches.push(url);
        if (isFirstProbeLeg) {
          dispatchedProbes.push(url);
          return new Response(
            JSON.stringify({
              id: "chatcmpl-probe-1",
              model: "deepseek-flash",
              choices: [
                {
                  finish_reason: "tool_calls",
                  message: {
                    role: "assistant",
                    content: null,
                    tool_calls: [
                      {
                        id: "call_probe_fixture_1",
                        type: "function",
                        function: { name: "read_fixture", arguments: "{}" },
                      },
                    ],
                  },
                },
              ],
              usage: { prompt_tokens: 4, completion_tokens: 2, total_tokens: 6 },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(
          JSON.stringify({
            id: "chatcmpl-probe-2",
            model: "deepseek-flash",
            choices: [{ finish_reason: "stop", message: { role: "assistant", content: "OK" } }],
            usage: { prompt_tokens: 6, completion_tokens: 1, total_tokens: 7 },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      });

      const session = createBrowserModelSession({
        accountId: "acct-alpha",
        storage: backingStorage,
        locks,
        fetchImpl,
        documentRef: {
          get visibilityState() {
            return visibilityState;
          },
          addEventListener: () => {},
          removeEventListener: () => {},
        },
        navigatorRef: {
          get onLine() {
            return online;
          },
        },
        windowRef: {
          addEventListener: () => {},
          removeEventListener: () => {},
        },
      });

      await session.save("sk-deepseek-test-key-alpha-123456", session.snapshot().revision);
      const initialRev = session.snapshot().revision;
      let lastProbeError = "";

      return {
        invoke: async () => {
          try {
            return await session.probe(session.snapshot().revision);
          } catch (error) {
            lastProbeError = error?.code || error?.message || String(error);
            throw error;
          }
        },
        waitForSuspend: () => gate.waitUntilReached(),
        resumeSuspend: () => gate.resolve(),
        simulateDisconnect: async () => {
          online = false;
          await session.stop();
        },
        simulateIdentitySwitch: async () => {
          await session.logout();
        },
        injectFault: (kind) => {
          fault = kind;
        },
        clearFaultAndVerifyRecovery: async () => {
          fault = null;
          online = true;
          visibilityState = "visible";
          if (!session.snapshot().hasKey) {
            await session.save("sk-deepseek-test-key-alpha-123456", session.snapshot().revision);
          }
          const fetchCountBefore = dispatchedFetches.length;
          await session.probe(session.snapshot().revision);
          expect(session.snapshot().checked).toBe(true);
          expect(dispatchedFetches.length - fetchCountBefore).toBe(2);
        },
        isInFlight: () => Boolean(session.snapshot().checking),
        getDispatchCount: () => dispatchedProbes.length,
        assertNoStaleWriteback: () => {
          expect(session.snapshot().checked).toBe(false);
        },
        assertIdentityIsolated: () => {
          expect(session.snapshot().hasKey).toBe(false);
          expect(session.snapshot().checked).toBe(false);
          expect(session.snapshot().revision).not.toBe(initialRev);
        },
        triggerRetainedError: async () => {
          visibilityState = "hidden";
          await session.probe(session.snapshot().revision).catch((err) => {
            lastProbeError = err.code || err.message;
          });
          visibilityState = "visible";
        },
        getRetainedErrorText: () => lastProbeError,
        cleanup: () => {
          session.dispose();
        },
      };
    });
  });

  it("5. Pixel World Canvas Host (createPixelWorldHostRuntimeController + spatial projection HUD) survives 0x0 -> 1280x720 -> NaN/undefined -> negative viewport chaos", async () => {
    await runDegenerateViewportMatrix(async ({ initialWidth, initialHeight }) => {
      const canvas = document.createElement("canvas");
      canvas.id = "pixel-world-embedded-runtime-canvas";
      canvas.width = initialWidth;
      canvas.height = initialHeight;
      canvas.getContext = vi.fn(() => ({}));
      document.body.appendChild(canvas);

      const [rendererStatus, setRendererStatus] = createSignal("booting");
      const [rendererFatal, setRendererFatal] = createSignal(null);
      const [runtimeSource, setRuntimeSource] = createSignal("wasm_bindgen_runtime");
      const [rendererBackend, setRendererBackend] = createSignal("webgl2");
      const [cameraState, setCameraState] = createSignal({ zoom: 1, pan_x_px: 0, pan_y_px: 0 });
      const [, setRetainedSurface] = createSignal(null);
      const [, setRustRenderState] = createSignal(null);
      const [, setWorldRevision] = createSignal(0);
      const [, setCoreRevision] = createSignal(0);
      const [stageSize, setStageSize] = createSignal({ width: initialWidth, height: initialHeight });

      let fatalDetaches = 0;
      const confirmFirstFrame = vi.fn();
      const simulateFatal = vi.fn((fatal) => {
        fatalDetaches += 1;
        setRendererFatal(fatal);
        setRendererStatus("unavailable");
      });

      const sampleRenderState = {
        world_tick: 10,
        agents: [{ id: "a-1", pos: { x_cm: 200, y_cm: 300 } }],
        locations: [],
        visual_hotspots: [],
      };
      const sampleVisualState = {
        locations: [],
        fragmentTerrain: [],
        agents: [{ id: "a-1", pos: { x_cm: 200, y_cm: 300 } }],
        links: [],
        worldBounds: { width_cm: 1000, depth_cm: 1000 },
      };

      const adapterObj = {
        mount: vi.fn(async () => ({
          status: "booting",
          awaitingFirstFrame: true,
          backend: "webgl2",
          mountEpoch: 11,
          runtimeSource: "wasm_bindgen_runtime",
          runtimeModuleUrl: "/pkg/pixel_world_bridge.js",
          renderState: sampleRenderState,
          fatal: null,
        })),
        update: vi.fn(() => ({
          renderState: sampleRenderState,
          fatal: null,
        })),
        unmount: vi.fn(),
        confirmFirstFrame,
        simulateFatal,
        runtimeSource: () => "wasm_bindgen_runtime",
        runtimeModuleUrl: () => "/pkg/pixel_world_bridge.js",
        hotspotTestHitTargets: () => [],
        locationTestHitTargets: () => [],
      };

      const controller = createPixelWorldHostRuntimeController({
        adapter: () => adapterObj,
        spatial: { scope: () => "public", present: vi.fn(), resetScope: vi.fn(), refresh: vi.fn() },
        scopeGuard: { check: () => ({ blocked: false, changed: false, scope: "public" }) },
        worldViewState: () => ({ view: null }),
        renderInput: () => ({ tick: 10 }),
        rendererRoute: { mode: "embedded" },
        visualFixtureName: null,
        focusController: { handleKeyDown: vi.fn() },
        rendererStatus,
        setRendererStatus,
        rendererFatal,
        setRendererFatal,
        runtimeSource,
        setRuntimeSource,
        setRendererBackend,
        cameraState,
        setCameraState,
        setRetainedSurface,
        setRustRenderState,
        setWorldRevision,
        setCoreRevision,
        hoverSelection: () => null,
        hoveredHotspot: () => null,
        firstFrameTimeoutMs: 25,
      });

      const cleanups = [];
      controller.mountRuntimeLifecycle((fn) => cleanups.push(fn));
      controller.onCanvasMount(canvas);
      await vi.waitFor(() => expect(adapterObj.mount).toHaveBeenCalledTimes(1));

      const hudMount = render(() => {
        const entityStyle = () => rendererEntityTargetStyle(
          { id: "a-1", pos: { x_cm: 200, y_cm: 300 } },
          { width_cm: 1000, depth_cm: 1000 },
          stageSize(),
          cameraState(),
          { x: 0, y: 0 },
          stageSize(),
        );
        const hotspotStyle = () => pixelWorldHotspotStyle(
          { id: "h-1", pos: { x_cm: 400, y_cm: 500 } },
          { width_cm: 1000, depth_cm: 1000 },
          0,
          cameraState(),
          stageSize(),
        );
        return (
          <div data-testid="chaos-viewport-hud">
            <div data-testid="entity-projection-probe" style={entityStyle()} />
            <div data-testid="hotspot-projection-probe" style={hotspotStyle()} />
            <PixelWorldHostDiagnostics
              locale={() => "en"}
              renderState={() => sampleRenderState}
              visualState={() => sampleVisualState}
              rendererStatus={rendererStatus}
              rendererBackend={rendererBackend}
              runtimeSource={runtimeSource}
              rendererFatal={rendererFatal}
              rendererNeedsReload={() => false}
              hoverSelection={() => null}
              focusMode={() => false}
              maximized={() => false}
              renderDtoOpen={() => false}
              setRenderDtoOpen={() => {}}
              cameraState={cameraState}
              stageSize={stageSize}
            />
          </div>
        );
      });

      return {
        emitFirstFrame: () => {
          controller.onFirstFramePresented({ type: "first_frame_presented", backend: "webgl2", mount_epoch: 11 });
        },
        advanceWatchdogWindow: () => new Promise((resolve) => setTimeout(resolve, 40)),
        resizeViewport: (w, h) => {
          canvas.width = Math.max(0, Math.trunc(Number(w) || 0));
          canvas.height = Math.max(0, Math.trunc(Number(h) || 0));
          setStageSize({ width: w, height: h });
        },
        injectCameraTelemetry: (badCamera) => {
          setCameraState(badCamera);
        },
        isPausedWhileHidden: () => controller.isFirstFramePausedWhileHidden(),
        getRendererStatus: () => rendererStatus(),
        getFatalError: () => rendererFatal(),
        getFatalDetachCount: () => fatalDetaches,
        getContainer: () => hudMount.container,
        getProjectedStylesSample: () => ({
          entity: rendererEntityTargetStyle(
            { id: "a-1", pos: { x_cm: 200, y_cm: 300 } },
            { width_cm: 1000, depth_cm: 1000 },
            stageSize(),
            cameraState(),
            { x: 0, y: 0 },
            stageSize(),
          ),
          hotspot: pixelWorldHotspotStyle(
            { id: "h-1", pos: { x_cm: 400, y_cm: 500 } },
            { width_cm: 1000, depth_cm: 1000 },
            0,
            cameraState(),
            stageSize(),
          ),
        }),
        cleanup: () => {
          hudMount.unmount();
          for (const fn of cleanups) fn();
          controller.dispose();
          canvas.remove();
        },
      };
    });
  });

  it("6. Hosted signing-key recovery during ensureRegisteredPlayerSession / ensureHostedAuthSigningKey succeeds for same playerId while blocking external key/player drift", async () => {
    const installedByAuth = new WeakMap();
    setSigningIdentityLookup((auth) => installedByAuth.get(auth) || null, () => 1);
    let nonceSeq = 0;
    let injectRegisterDrift = null;
    const sock = { readyState: WebSocket.OPEN, addEventListener: () => {} };
    const dispatched = [];
    const state = {
      connectionStatus: "connected",
      auth: {
        available: true, source: "hosted_session", playerId: "hosted-player-1",
        publicKey: "aa".repeat(32), boundAgentId: "agent-hosted-1",
        syncInFlight: false, registrationStatus: "registered", runtimeStatus: "registered",
      },
      worldFeed: { status: "ready", worldId: "world-1", reorgEpoch: "3", stale: false },
      viewerProtocol: { capabilities: [] },
      refineQuoteRequest: { status: "idle", error: null }, refineQuotePreflight: null,
      pendingAgencyAcks: new Map(), lastControlFeedback: null,
    };

    const hostedMod = createViewerHostedAuthLifecycleModule({
      state, clone: (v) => structuredClone(v),
      installSession: (s, next) => { s.auth = next; installedByAuth.set(next, sharedSigningIdentity); return next; },
      clearSession: (s) => { s.auth = { available: false }; },
      hasSigningIdentity: (auth) => installedByAuth.has(auth),
      ensureHostedAuthSigningKey: async (auth) => {
        const rotated = { ...auth, publicKey: sharedKeypair.publicKey };
        state.auth = rotated; installedByAuth.set(rotated, sharedSigningIdentity); return rotated;
      },
      clearHostedRuntimeSyncTimer: () => {}, scheduleHostedRuntimeSyncTimeout: () => {},
      persistHostedPlayerAuthSession: () => {}, clearPersistedHostedPlayerAuthSession: () => {},
      hostedPlayerAuthEndpoints: () => ({ statusUrl: null, grantUrl: null }),
      canAutoIssueLocalTestPlayerSession: () => false,
      sendJson: (frame) => dispatched.push(frame), render: () => {}, setStatus: () => {},
    });

    await hostedMod.sendReconnectSync();
    expect(dispatched).toHaveLength(1);
    expect(dispatched[0].command.request.session_pubkey).toBe(sharedKeypair.publicKey);

    state.auth = { available: true, source: "hosted_session", playerId: "hosted-player-1", publicKey: null, boundAgentId: "agent-hosted-1" };
    const liveMod = createViewerLiveControlAndAuthProofModule({
      state, getSocket: () => sock, nextRequestId: () => ++nonceSeq, nextAuthNonce: () => ++nonceSeq,
      parseStepCount: (v) => Number(v?.count || 0), snapshotControlFeedback: (f) => ({ ...f }),
      normalizedGameplayActions: () => [], gameplayProtocolAction: () => null,
      ensureHostedPlayerAuthAvailable: async () => {},
      ensureRegisteredPlayerSession: async () => {
        if (injectRegisterDrift) { injectRegisterDrift(); return; }
        if (!installedByAuth.has(state.auth)) {
          const recovered = { ...state.auth, publicKey: sharedKeypair.publicKey };
          state.auth = recovered; installedByAuth.set(recovered, sharedSigningIdentity);
        }
      },
      sendJson: (frame) => dispatched.push(frame), render: () => {}, clone: (v) => structuredClone(v),
    });

    const controlRes = await liveMod.sendAgencyControl(null, { operation: "set_stance", mode: "cautious" }, "req-hosted-1");
    expect(controlRes.ok).toBe(true);
    expect(controlRes.frame.public_key).toBe(sharedKeypair.publicKey);

    state.auth = { available: true, source: "hosted_session", playerId: "hosted-player-1", publicKey: "bb".repeat(32), boundAgentId: "agent-hosted-1" };
    const quoteRes = await liveMod.requestRefineQuote(150);
    expect(quoteRes.ok).toBe(true);
    expect(quoteRes.request.public_key).toBe(sharedKeypair.publicKey);

    // Once keyed (installedByAuth.has(state.auth) === true), unexpected key rotation or playerId drift during ensureRegisteredPlayerSession must abort
    injectRegisterDrift = () => { state.auth = { ...state.auth, publicKey: "cc".repeat(32) }; };
    await expect(liveMod.sendAgencyControl(null, { operation: "set_stance", mode: "cautious" }, "req-drift-1"))
      .rejects.toThrow("world authority changed during agency control signing");
    installedByAuth.set(state.auth, sharedSigningIdentity);
    state.auth.publicKey = sharedKeypair.publicKey;
    const quoteDriftRes = await liveMod.requestRefineQuote(150);
    expect(quoteDriftRes.ok).toBe(false);
  });
});
