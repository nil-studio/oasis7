import { describe, expect, it, vi } from "vitest";
import {
  captureEpochGuardSnapshot,
  executeSignedQuoteRequest,
  isOpenViewerSocket,
  isSameLiveSocket,
  runWithTransientBusyLock,
  createRawSocketJsonSender,
  sendGuardedJson,
  sendGuardedJsonWithAck,
  trySendGuardedJson,
} from "./index.js";

describe("L1 transport_session primitives (#11486 Slice ARCH-2)", () => {
  it("tracks epoch, live socket identity, signer drift, and transient busy locks cleanly", async () => {
    let generation = 1;
    let currentSocket = { readyState: 1, addEventListener() {} };
    const state = {
      wsUrl: "ws://127.0.0.1:9000/ws",
      auth: { available: true, playerId: "p-1", publicKey: "pk-1", boundAgentId: "agent-1" },
      worldFeed: { worldId: "w-1" },
    };
    const guard = captureEpochGuardSnapshot({
      getGeneration: () => generation,
      getSocket: () => currentSocket,
      state,
    });
    expect(isOpenViewerSocket(currentSocket)).toBe(true);
    expect(isSameLiveSocket(currentSocket, currentSocket)).toBe(true);
    expect(guard.isCurrent({ requireSocket: true, requireSigner: true })).toBe(true);

    state.auth = { ...state.auth, playerId: "p-2" };
    expect(guard.isSignerCurrent()).toBe(false);
    expect(guard.isCurrent({ requireSigner: true })).toBe(false);

    state.auth = { ...state.auth, playerId: "p-1" };
    currentSocket = { readyState: 1, addEventListener() {} };
    expect(guard.isSocketCurrent()).toBe(false);

    generation += 1;
    expect(guard.isGenerationCurrent()).toBe(false);

    let busy = false;
    const transitions = [];
    await expect(
      runWithTransientBusyLock(
        {
          isBusy: () => busy,
          setBusy: (v) => { busy = v; },
          onAfterChange: () => transitions.push(busy),
        },
        async () => {
          await expect(
            runWithTransientBusyLock(
              {
                isBusy: () => busy,
                setBusy: (v) => { busy = v; },
                createBusyError: () => new Error("already_busy"),
              },
              async () => {},
            ),
          ).rejects.toThrow("already_busy");
          throw new Error("boom");
        },
      ),
    ).rejects.toThrow("boom");
    expect(busy).toBe(false);
    expect(transitions).toEqual([true, false]);
  });

  it("rolls back optimistic state and ACK timers immediately when sendJson throws", async () => {
    let inFlight = false;
    expect(() =>
      sendGuardedJson(
        () => { throw new Error("ws_closed"); },
        { type: "ping" },
        {
          onBeforeSend: () => { inFlight = true; },
          onRollback: () => { inFlight = false; },
        },
      ),
    ).toThrow("ws_closed");
    expect(inFlight).toBe(false);

    expect(trySendGuardedJson(() => { throw new Error("closed"); }, { type: "noop" })).toBe(false);
    expect(trySendGuardedJson(() => {}, { type: "noop" }, { when: () => false })).toBe(false);
    expect(trySendGuardedJson(() => {}, { type: "ok" })).toBe(true);

    vi.useFakeTimers();
    try {
      const ackMap = new Map();
      expect(() =>
        sendGuardedJsonWithAck(
          () => { throw new Error("send_failed"); },
          { type: "agency_control_request" },
          { ackMap, requestId: "req-1", timeoutMs: 5000 },
        ),
      ).toThrow("send_failed");
      expect(ackMap.size).toBe(0);

      const sent = [];
      const ackPromise = sendGuardedJsonWithAck(
        (frame) => sent.push(frame),
        { type: "agency_control_request", request_id: "req-2" },
        {
          ackMap,
          requestId: "req-2",
          timeoutMs: 1000,
          createTimeoutResponse: () => ({ status: "error", error: { message: "timed_out" } }),
        },
      );
      expect(sent).toHaveLength(1);
      expect(ackMap.has("req-2")).toBe(true);
      vi.advanceTimersByTime(1000);
      await expect(ackPromise).resolves.toEqual({ status: "error", error: { message: "timed_out" } });
      expect(ackMap.size).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("aborts signed quote dispatch on mid-signing player identity drift and rolls back pending state on send failure", async () => {
    let generation = 0;
    const state = {
      auth: { available: true, playerId: "p-1", publicKey: "pk-1", boundAgentId: "agent-0" },
      quote: { old: true },
      quoteReq: { status: "idle", error: null },
    };
    const socket = { readyState: 1, addEventListener() {} };
    const sent = [];

    const driftResult = await executeSignedQuoteRequest({
      state,
      getSocket: () => socket,
      sendJson: (m) => sent.push(m),
      clone: (v) => structuredClone(v),
      buildAuthEnvelope: (v) => v,
      nextAuthNonce: () => 7,
      signAuthPayload: async () => {
        // Simulate mid-signing account switch without generation bump.
        state.auth = { ...state.auth, playerId: "p-2", publicKey: "pk-2" };
        return "sig-1";
      },
      ensureHostedPlayerAuthAvailable: async () => {},
      ensureRegisteredPlayerSession: async () => {},
      getGeneration: () => generation,
      bumpGeneration: () => ++generation,
      getRequestState: () => state.quoteReq,
      setRequestState: (next) => { state.quoteReq = next; },
      clearQuote: () => { state.quote = null; },
      validateInput: () => ({ ok: true, data: { amount: 5 } }),
      disconnectedReason: "disconnected",
      supersededReason: "quote superseded",
      resolveSessionAgent: (s) => ({ ok: true, agentId: s.auth.boundAgentId }),
      actionId: "quote_test",
      messageType: "quote_test",
      buildRequestAndSigningTarget: ({ data }) => ({
        requestFields: { amount: data.amount },
        signingTarget: `amount:${data.amount}`,
      }),
    });
    expect(driftResult).toEqual({ ok: false, reason: "quote superseded" });
    expect(sent).toHaveLength(0);

    // Restore signer and verify sendJson throw transitions pending -> error instead of hanging pending.
    state.auth = { available: true, playerId: "p-1", publicKey: "pk-1", boundAgentId: "agent-0" };
    const sendFailResult = await executeSignedQuoteRequest({
      state,
      getSocket: () => socket,
      sendJson: () => { throw new Error("socket write failed"); },
      clone: (v) => structuredClone(v),
      buildAuthEnvelope: (v) => v,
      nextAuthNonce: () => 8,
      signAuthPayload: async () => "sig-2",
      ensureHostedPlayerAuthAvailable: async () => {},
      ensureRegisteredPlayerSession: async () => {},
      getGeneration: () => generation,
      bumpGeneration: () => ++generation,
      getRequestState: () => state.quoteReq,
      setRequestState: (next) => { state.quoteReq = next; },
      clearQuote: () => { state.quote = null; },
      validateInput: () => ({ ok: true, data: { amount: 10 } }),
      disconnectedReason: "disconnected",
      supersededReason: "quote superseded",
      resolveSessionAgent: (s) => ({ ok: true, agentId: s.auth.boundAgentId }),
      actionId: "quote_test",
      messageType: "quote_test",
      buildRequestAndSigningTarget: ({ data }) => ({
        requestFields: { amount: data.amount },
        signingTarget: `amount:${data.amount}`,
      }),
      formatCatchReason: (err) => `quote failed: ${String(err)}`,
    });
    expect(sendFailResult.ok).toBe(false);
    expect(state.quoteReq.status).toBe("error");
    expect(state.quoteReq.error).toContain("socket write failed");
  });
});

describe("L1 transport_session: createRawSocketJsonSender", () => {
  it("serializes JSON over an OPEN WebSocket and throws when closed or missing", () => {
    let activeSocket = null;
    const sendJson = createRawSocketJsonSender(() => activeSocket);
    expect(() => sendJson({ type: "hello" })).toThrow("viewer websocket is not connected");

    const sent = [];
    activeSocket = { readyState: 0, send: (frame) => sent.push(frame) };
    expect(() => sendJson({ type: "hello" })).toThrow("viewer websocket is not connected");

    activeSocket = { readyState: 1, send: (frame) => sent.push(frame) };
    sendJson({ type: "request_snapshot" });
    expect(sent).toEqual(['{"type":"request_snapshot"}']);
  });
});
