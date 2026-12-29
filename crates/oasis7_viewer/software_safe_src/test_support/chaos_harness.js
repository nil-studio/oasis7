/**
 * L0-L2 asynchronous interleaving & degenerate-viewport chaos test harness (#11487).
 *
 * Provides deterministic fault-injection matrices:
 * 1. `runAsyncActionChaosMatrix(createSubject)` — 4-quadrant async interleaving matrix:
 *    Q1: Mid-`await` Disconnect / Epoch Bump (0 stale writebacks, 0 ghost dispatches)
 *    Q2: Mid-`await` Identity / Target Switch (0 cross-identity / cross-card state bleed)
 *    Q3: Sync Throw & Async Rejection Rollback (no TDZ ReferenceError, 100% lock/timer release, clean recovery)
 *    Q4: Double-Dispatch Reentrancy & Error Retention (exact 1 underlying dispatch, persistent visible error)
 * 2. `runDegenerateViewportMatrix(mountCanvasHost)` — 0x0 -> 1280x720 -> NaN/undefined camera matrix:
 *    Asserts soft `pausedWhileHidden` pause, zero fatal `onCanvasDetach`, clean ready recovery,
 *    and zero `NaN` / `Infinity` / `undefinedpx` DOM or inline-style leaks.
 */

const NONFINITE_STYLE_OR_TEXT_RE = /\bNaN\b|NaN%|NaNpx|\bInfinity\b|-Infinity|undefinedpx|nullpx|\[object Object\]/;

export function createControllableAsyncGate() {
  let reached = false;
  let settled = false;
  let resolveGate;
  let rejectGate;
  const reachedWaiters = [];

  const promise = new Promise((resolve, reject) => {
    resolveGate = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    rejectGate = (error) => {
      if (settled) return;
      settled = true;
      reject(error);
    };
  });

  return {
    markReached() {
      reached = true;
      while (reachedWaiters.length > 0) {
        const notify = reachedWaiters.shift();
        notify();
      }
    },
    wait() {
      this.markReached();
      return promise;
    },
    async waitUntilReached(maxMicrotaskTicks = 64) {
      if (reached) return;
      let resolved = false;
      const waiter = new Promise((resolve) => {
        reachedWaiters.push(() => {
          resolved = true;
          resolve();
        });
      });
      for (let tick = 0; tick < maxMicrotaskTicks && !reached && !resolved; tick += 1) {
        await Promise.resolve();
      }
      if (!reached) {
        await Promise.race([
          waiter,
          new Promise((_, reject) => {
            setTimeout(() => reject(new Error("chaos_harness: async gate was never reached before timeout")), 250);
          }),
        ]);
      }
    },
    resolve(value) {
      resolveGate(value);
    },
    reject(error) {
      rejectGate(error);
    },
    isReached() {
      return reached;
    },
    isSettled() {
      return settled;
    },
  };
}

function assertCondition(condition, message) {
  if (!condition) {
    throw new Error(`chaos_harness assertion failed: ${message}`);
  }
}

function assertNotTdzReferenceError(error, phaseLabel) {
  if (error instanceof ReferenceError) {
    throw new Error(`chaos_harness [${phaseLabel}]: unexpected TDZ / ReferenceError: ${error.message}`);
  }
}

async function settleInvocation(promiseOrValue, phaseLabel) {
  try {
    const value = await promiseOrValue;
    return { status: "fulfilled", value };
  } catch (error) {
    assertNotTdzReferenceError(error, phaseLabel);
    return { status: "rejected", reason: error };
  }
}

function assertLocksAndTimersReleased(subject, phaseLabel) {
  assertCondition(
    subject.isInFlight() === false,
    `[${phaseLabel}] transient inFlight/busy lock remained stuck at true`,
  );
  if (typeof subject.getPendingTimersCount === "function") {
    const timers = subject.getPendingTimersCount();
    assertCondition(
      timers === 0,
      `[${phaseLabel}] expected 0 residual pending timers/ACKs, found ${timers}`,
    );
  }
}

export async function runAsyncActionChaosMatrix(createSubject) {
  assertCondition(typeof createSubject === "function", "createSubject must be a factory function");

  // Quadrant 1: Mid-await Disconnect / Epoch Bump
  {
    const subject = await createSubject("mid_await_disconnect");
    try {
      const pending = Promise.resolve().then(() => subject.invoke());
      await subject.waitForSuspend();
      await subject.simulateDisconnect();
      await subject.resumeSuspend();
      await settleInvocation(pending, "Q1:mid_await_disconnect");

      assertLocksAndTimersReleased(subject, "Q1:mid_await_disconnect");
      assertCondition(
        subject.getDispatchCount() === 0,
        `[Q1:mid_await_disconnect] expected 0 ghost dispatches after mid-await disconnect/epoch bump, got ${subject.getDispatchCount()}`,
      );
      if (typeof subject.assertNoStaleWriteback === "function") {
        await subject.assertNoStaleWriteback();
      }
    } finally {
      await subject.cleanup?.();
    }
  }

  // Quadrant 2: Mid-await Identity / Target Switch
  {
    const subject = await createSubject("mid_await_identity_switch");
    try {
      const pending = Promise.resolve().then(() => subject.invoke());
      await subject.waitForSuspend();
      await subject.simulateIdentitySwitch();
      await subject.resumeSuspend();
      await settleInvocation(pending, "Q2:mid_await_identity_switch");

      assertLocksAndTimersReleased(subject, "Q2:mid_await_identity_switch");
      assertCondition(
        subject.getDispatchCount() === 0,
        `[Q2:mid_await_identity_switch] expected 0 cross-identity dispatches from superseded caller, got ${subject.getDispatchCount()}`,
      );
      if (typeof subject.assertIdentityIsolated === "function") {
        await subject.assertIdentityIsolated();
      }
    } finally {
      await subject.cleanup?.();
    }
  }

  // Quadrant 3a: Synchronous Throw Rollback & Subsequent Clean Recovery
  {
    const subject = await createSubject("sync_throw");
    try {
      await subject.injectFault("sync_throw");
      const outcome = await settleInvocation(
        Promise.resolve().then(() => subject.invoke()),
        "Q3a:sync_throw",
      );
      assertCondition(
        outcome.status === "rejected" || subject.allowHandledErrorReturn === true,
        "[Q3a:sync_throw] expected synchronous fault to reject or return handled failure",
      );
      assertLocksAndTimersReleased(subject, "Q3a:sync_throw");
      if (typeof subject.assertRolledBack === "function") {
        await subject.assertRolledBack("sync_throw");
      }
      if (typeof subject.clearFaultAndVerifyRecovery === "function") {
        await subject.clearFaultAndVerifyRecovery();
        assertLocksAndTimersReleased(subject, "Q3a:post_sync_throw_recovery");
      }
    } finally {
      await subject.cleanup?.();
    }
  }

  // Quadrant 3b: Async Rejection Rollback
  {
    const subject = await createSubject("async_reject");
    try {
      await subject.injectFault("async_reject");
      const outcome = await settleInvocation(
        Promise.resolve().then(() => subject.invoke()),
        "Q3b:async_reject",
      );
      assertCondition(
        outcome.status === "rejected" || subject.allowHandledErrorReturn === true,
        "[Q3b:async_reject] expected async rejection fault to reject or return handled failure",
      );
      assertLocksAndTimersReleased(subject, "Q3b:async_reject");
      if (typeof subject.assertRolledBack === "function") {
        await subject.assertRolledBack("async_reject");
      }
    } finally {
      await subject.cleanup?.();
    }
  }

  // Quadrant 4: Double-Dispatch Reentrancy & Error Retention
  {
    const subject = await createSubject("double_dispatch");
    try {
      const firstCall = Promise.resolve().then(() => subject.invoke());
      await subject.waitForSuspend();
      const secondCall = Promise.resolve().then(() => subject.invoke());
      await Promise.resolve();
      await subject.resumeSuspend();

      const [firstOutcome, secondOutcome] = await Promise.all([
        settleInvocation(firstCall, "Q4a:double_dispatch:first"),
        settleInvocation(secondCall, "Q4a:double_dispatch:second"),
      ]);
      assertCondition(
        firstOutcome.status === "fulfilled" || secondOutcome.status === "fulfilled",
        "[Q4a:double_dispatch] at least one invocation in a double-dispatch pair must succeed",
      );
      assertLocksAndTimersReleased(subject, "Q4a:double_dispatch");
      assertCondition(
        subject.getDispatchCount() === 1,
        `[Q4a:double_dispatch] expected underlying dispatch count === 1 under concurrent double-submit, got ${subject.getDispatchCount()}`,
      );
    } finally {
      await subject.cleanup?.();
    }
  }

  {
    const subject = await createSubject("error_retention");
    try {
      if (typeof subject.triggerRetainedError === "function") {
        await settleInvocation(
          Promise.resolve().then(() => subject.triggerRetainedError()),
          "Q4b:error_retention",
        );
        assertLocksAndTimersReleased(subject, "Q4b:error_retention");
        const retainedText = String((await subject.getRetainedErrorText()) || "").trim();
        assertCondition(
          retainedText.length > 0 && !NONFINITE_STYLE_OR_TEXT_RE.test(retainedText),
          `[Q4b:error_retention] expected persistent non-empty error feedback after busy lock cleared, got ${JSON.stringify(retainedText)}`,
        );
      }
    } finally {
      await subject.cleanup?.();
    }
  }
}

export function collectDomNonFiniteLeaks(rootNode) {
  if (!rootNode) return [];
  const leaks = [];
  const textContent = String(rootNode.textContent || "");
  if (NONFINITE_STYLE_OR_TEXT_RE.test(textContent)) {
    leaks.push(`visible text contains non-finite or formatting leak: ${JSON.stringify(textContent.slice(0, 160))}`);
  }
  const elements = [
    ...(rootNode.nodeType === 1 ? [rootNode] : []),
    ...(typeof rootNode.querySelectorAll === "function" ? Array.from(rootNode.querySelectorAll("*")) : []),
  ];
  for (const el of elements) {
    for (const attrName of ["style", "aria-valuenow", "aria-valuemax", "aria-valuemin", "value", "max"]) {
      const val = el.getAttribute?.(attrName);
      if (val && NONFINITE_STYLE_OR_TEXT_RE.test(val)) {
        leaks.push(`<${el.tagName.toLowerCase()}> attribute ${attrName}=${JSON.stringify(val)} leaked non-finite value`);
      }
    }
  }
  return leaks;
}

export async function runDegenerateViewportMatrix(mountCanvasHost) {
  assertCondition(typeof mountCanvasHost === "function", "mountCanvasHost must be a factory function");
  const host = await mountCanvasHost({ initialWidth: 0, initialHeight: 0 });
  try {
    // Phase 1: 0x0 initial / background collapsed viewport -> soft pause only, zero fatal detach
    await host.emitFirstFrame();
    if (typeof host.advanceWatchdogWindow === "function") {
      await host.advanceWatchdogWindow();
    }
    assertCondition(
      host.getFatalError() == null,
      `[Viewport:0x0] expected null fatal error on 0x0 collapsed canvas, got ${JSON.stringify(host.getFatalError())}`,
    );
    assertCondition(
      host.getFatalDetachCount() === 0,
      `[Viewport:0x0] expected 0 fatal onCanvasDetach calls on connected 0x0 canvas, got ${host.getFatalDetachCount()}`,
    );
    assertCondition(
      host.isPausedWhileHidden() === true,
      "[Viewport:0x0] expected pausedWhileHidden soft-pause state while canvas is 0x0",
    );
    assertCondition(
      host.getRendererStatus() !== "ready" && host.getRendererStatus() !== "unavailable",
      `[Viewport:0x0] expected soft-paused booting status on 0x0 canvas, got ${JSON.stringify(host.getRendererStatus())}`,
    );

    // Phase 2: Resize recovery to 1280x720 -> normal frame presentation
    await host.resizeViewport(1280, 720);
    await host.emitFirstFrame();
    assertCondition(
      host.isPausedWhileHidden() === false,
      "[Viewport:1280x720] expected pausedWhileHidden to clear after positive resize recovery",
    );
    assertCondition(
      host.getRendererStatus() === "ready",
      `[Viewport:1280x720] expected renderer status 'ready' after resize recovery, got ${JSON.stringify(host.getRendererStatus())}`,
    );
    assertCondition(
      host.getFatalError() == null && host.getFatalDetachCount() === 0,
      "[Viewport:1280x720] expected zero fatal errors or detaches during 1280x720 recovery",
    );

    // Phase 3: Degenerate camera telemetry { zoom: NaN, pan_x_px: undefined, pan_y_px: Infinity }
    await host.injectCameraTelemetry({
      zoom: Number.NaN,
      pan_x_px: undefined,
      pan_y_px: Number.POSITIVE_INFINITY,
    });
    assertCondition(
      host.getRendererStatus() === "ready" && host.getFatalError() == null,
      "[Viewport:NaN-camera] expected renderer to stay healthy 'ready' under NaN/undefined camera telemetry",
    );

    const container = host.getContainer?.();
    const domLeaks = collectDomNonFiniteLeaks(container);
    assertCondition(
      domLeaks.length === 0,
      `[Viewport:NaN-camera] DOM/style non-finite leak(s): ${domLeaks.join("; ")}`,
    );
    if (typeof host.getProjectedStylesSample === "function") {
      const sampleJson = JSON.stringify(await host.getProjectedStylesSample());
      assertCondition(
        !NONFINITE_STYLE_OR_TEXT_RE.test(sampleJson),
        `[Viewport:NaN-camera] projected style sample leaked non-finite token: ${sampleJson}`,
      );
    }

    // Phase 4: Negative / collapsed resize (-320 x -180) -> zero fatal detach and zero non-finite leaks
    await host.resizeViewport(-320, -180);
    assertCondition(
      host.getFatalError() == null && host.getFatalDetachCount() === 0,
      "[Viewport:negative-box] expected zero fatal errors or detaches on negative viewport dimensions",
    );
    const negativeDomLeaks = collectDomNonFiniteLeaks(host.getContainer?.());
    assertCondition(
      negativeDomLeaks.length === 0,
      `[Viewport:negative-box] DOM/style non-finite leak(s): ${negativeDomLeaks.join("; ")}`,
    );
    if (typeof host.getProjectedStylesSample === "function") {
      const negativeSampleJson = JSON.stringify(await host.getProjectedStylesSample());
      assertCondition(
        !NONFINITE_STYLE_OR_TEXT_RE.test(negativeSampleJson),
        `[Viewport:negative-box] projected style sample leaked non-finite token: ${negativeSampleJson}`,
      );
    }
  } finally {
    await host.cleanup?.();
  }
}
