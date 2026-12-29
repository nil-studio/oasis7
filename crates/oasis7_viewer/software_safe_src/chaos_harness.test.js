import { describe, expect, it } from "vitest";
import {
  createControllableAsyncGate,
  runAsyncActionChaosMatrix,
  runDegenerateViewportMatrix,
} from "./test_support/chaos_harness.js";

function createReferenceCompliantSubjectFactory(bugMode = "none") {
  return async (scenario) => {
    const gate = createControllableAsyncGate();
    const state = {
      connected: true,
      playerId: "player-a",
      inFlight: false,
      dispatchedPayloads: [],
      pendingTimers: 0,
      lastWriteOwner: null,
      errorText: "",
    };
    let fault = null;

    async function invoke() {
      if (state.inFlight && bugMode !== "allow_double_dispatch") {
        throw new Error("already_in_flight");
      }
      state.inFlight = true;
      const startPlayer = state.playerId;
      try {
        if (fault === "tdz_bug") {
          // Simulate Temporal Dead Zone ReferenceError
          throw new ReferenceError("Cannot access 'request' before initialization");
        }
        if (scenario === "mid_await_disconnect" || scenario === "mid_await_identity_switch" || scenario === "double_dispatch") {
          await gate.wait();
        }
        if (fault === "async_reject") {
          throw new Error("signing_rejected");
        }
        if (!state.connected && bugMode !== "ghost_dispatch_on_disconnect") {
          return { skipped: true };
        }
        if (state.playerId !== startPlayer && bugMode !== "cross_identity_bleed") {
          return { skipped: true };
        }
        if (fault === "sync_throw") {
          if (bugMode === "leak_timer_on_throw") state.pendingTimers += 1;
          throw new Error("ws_send_failed");
        }
        state.dispatchedPayloads.push({ playerId: startPlayer });
        state.lastWriteOwner = startPlayer;
        return { ok: true };
      } finally {
        if (!(bugMode === "stuck_lock_on_throw" && fault === "sync_throw")) {
          state.inFlight = false;
        }
      }
    }

    return {
      invoke,
      waitForSuspend: () => gate.waitUntilReached(),
      resumeSuspend: () => gate.resolve(),
      simulateDisconnect: () => {
        state.connected = false;
      },
      simulateIdentitySwitch: () => {
        state.playerId = "player-b";
      },
      injectFault: (kind) => {
        fault = bugMode === "tdz_reference_error" && kind === "sync_throw" ? "tdz_bug" : kind;
      },
      clearFaultAndVerifyRecovery: async () => {
        fault = null;
        await invoke();
        expect(state.dispatchedPayloads).toHaveLength(1);
      },
      isInFlight: () => state.inFlight,
      getPendingTimersCount: () => state.pendingTimers,
      getDispatchCount: () => state.dispatchedPayloads.length,
      assertNoStaleWriteback: () => {
        expect(state.lastWriteOwner).toBeNull();
      },
      assertIdentityIsolated: () => {
        expect(state.lastWriteOwner).not.toBe("player-a");
      },
      triggerRetainedError: async () => {
        state.inFlight = true;
        state.errorText = "Validation failed: route waypoint required";
        state.inFlight = false;
        if (bugMode === "unmount_error_on_idle") {
          state.errorText = "";
        }
      },
      getRetainedErrorText: () => state.errorText,
    };
  };
}

describe("chaos_harness self-verification & regression oracle traps (#11487)", () => {
  it("passes a compliant epoch-guarded async action across all 4 quadrants", async () => {
    await expect(runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("none"))).resolves.toBeUndefined();
  });

  it("catches Q1 ghost dispatches after mid-await disconnect, Q2 cross-identity bleed, Q3 TDZ / stuck locks / timer leaks, and Q4 double-dispatch / lost error", async () => {
    await expect(
      runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("ghost_dispatch_on_disconnect")),
    ).rejects.toThrow(/Q1:mid_await_disconnect/);

    await expect(
      runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("cross_identity_bleed")),
    ).rejects.toThrow(/Q2:mid_await_identity_switch/);

    await expect(
      runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("tdz_reference_error")),
    ).rejects.toThrow(/ReferenceError/);

    await expect(
      runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("stuck_lock_on_throw")),
    ).rejects.toThrow(/inFlight\/busy lock remained stuck/);

    await expect(
      runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("leak_timer_on_throw")),
    ).rejects.toThrow(/residual pending timers/);

    await expect(
      runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("allow_double_dispatch")),
    ).rejects.toThrow(/Q4a:double_dispatch/);

    await expect(
      runAsyncActionChaosMatrix(createReferenceCompliantSubjectFactory("unmount_error_on_idle")),
    ).rejects.toThrow(/Q4b:error_retention/);
  });

  it("verifies runDegenerateViewportMatrix passes compliant soft-pause hosts and rejects fatal 0x0 detaches or NaN style leaks", async () => {
    const createViewportFixture = (bugMode = "none") => async ({ initialWidth, initialHeight }) => {
      const container = document.createElement("div");
      const marker = document.createElement("div");
      container.appendChild(marker);
      let width = initialWidth;
      let height = initialHeight;
      let paused = false;
      let status = "booting";
      let fatal = null;
      let detaches = 0;

      return {
        emitFirstFrame() {
          if (width <= 0 || height <= 0) {
            if (bugMode === "fatal_detach_on_zero") {
              detaches += 1;
              fatal = { code: "detached" };
              status = "unavailable";
              return;
            }
            paused = true;
            return;
          }
          paused = false;
          status = "ready";
        },
        resizeViewport(w, h) {
          width = w;
          height = h;
          if (w < 0 && bugMode === "leak_nan_on_negative_resize") {
            marker.setAttribute("style", "left: NaN%;");
          }
        },
        injectCameraTelemetry(cam) {
          const z = Number.isFinite(cam.zoom) && cam.zoom > 0 ? cam.zoom : 1;
          const leftPx = bugMode === "leak_nan_style" ? `${cam.zoom}px` : `${Math.round(z * 100)}px`;
          marker.setAttribute("style", `left: ${leftPx};`);
          marker.textContent = bugMode === "leak_nan_text" ? `Zoom ${cam.zoom}%` : `Zoom ${Math.round(z * 100)}%`;
        },
        isPausedWhileHidden: () => paused,
        getRendererStatus: () => status,
        getFatalError: () => fatal,
        getFatalDetachCount: () => detaches,
        getContainer: () => container,
      };
    };

    await expect(runDegenerateViewportMatrix(createViewportFixture("none"))).resolves.toBeUndefined();
    await expect(runDegenerateViewportMatrix(createViewportFixture("fatal_detach_on_zero"))).rejects.toThrow(/Viewport:0x0/);
    await expect(runDegenerateViewportMatrix(createViewportFixture("leak_nan_style"))).rejects.toThrow(/Viewport:NaN-camera/);
    await expect(runDegenerateViewportMatrix(createViewportFixture("leak_nan_text"))).rejects.toThrow(/Viewport:NaN-camera/);
    await expect(runDegenerateViewportMatrix(createViewportFixture("leak_nan_on_negative_resize"))).rejects.toThrow(/Viewport:negative-box/);
  });
});
