export function createMarketQuoteDecisionIntegration({ buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession, getSocket, nextAuthNonce, sendJson, signAuthPayload, state }) {
  let requestGeneration = 0;
  const nonceMatches = (pending, payload) => pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;

  async function requestMarketQuoteDecision(consume) {
    if (state.marketQuoteDecisionRequest?.status === "pending") return { ok: false, reason: "market preview request is already pending" };
    const normalized = Array.isArray(consume) ? consume.map((item) => ({ material: String(item?.material || "").trim(), amount: Number(item?.amount) })) : [];
    if (!normalized.length || normalized.some((item) => !item.material || !Number.isSafeInteger(item.amount) || item.amount <= 0)) {
      const reason = "market preview requires named materials and positive whole-number amounts";
      state.marketQuoteDecisionRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
    const socket = getSocket();
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      const reason = "market preview requires a connected viewer websocket";
      state.marketQuoteDecisionRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
    const generation = ++requestGeneration;
    try {
      await ensureHostedPlayerAuthAvailable();
      if (generation !== requestGeneration) return { ok: false, reason: "market preview request superseded" };
      const auth = state.auth; const agent = String(auth?.boundAgentId || "").trim();
      if (!auth?.available || !agent) {
        const reason = auth?.error || "market preview requires an active bound player session";
        state.marketQuoteDecisionRequest = { status: "error", error: reason };
        return { ok: false, reason };
      }
      await ensureRegisteredPlayerSession(agent);
      if (generation !== requestGeneration) return { ok: false, reason: "market preview request superseded" };
      const request = { consume: normalized, player_id: auth.playerId, public_key: auth.publicKey };
      const nonce = nextAuthNonce();
      const payload = buildAuthEnvelope({ operation: "gameplay_action", action_id: "quote_market_decision", target_agent_id: `market_consume:${JSON.stringify(normalized)}`, player_id: auth.playerId, public_key: auth.publicKey, nonce });
      request.auth = { scheme: "ed25519", player_id: auth.playerId, public_key: auth.publicKey, nonce, signature: await signAuthPayload(payload, auth) };
      if (generation !== requestGeneration) return { ok: false, reason: "market preview request superseded" };
      const latestSocket = getSocket(); const sameLiveSocket = typeof socket.addEventListener === "function" ? latestSocket === socket : true; if (!latestSocket || latestSocket.readyState !== WebSocket.OPEN || socket.readyState !== WebSocket.OPEN || !sameLiveSocket) {
        const reason = "market preview requires a connected viewer websocket";
        state.marketQuoteDecisionRequest = { status: "error", error: reason };
        return { ok: false, reason };
      }
      state.marketQuoteDecision = null;
      state.marketQuoteDecisionRequest = { status: "pending", error: null, requestAuthNonce: nonce };
      sendJson({ type: "quote_market_decision", request });
      return { ok: true, request: clone(request) };
    } catch (error) {
      if (generation !== requestGeneration) return { ok: false, reason: "market preview request superseded" };
      const reason = String(error);
      state.marketQuoteDecisionRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
  }

  function handleMarketQuoteDecision(quote, acceptUnsolicited = false) {
    if (!quote || typeof quote !== "object") return false;
    const pending = state.marketQuoteDecisionRequest;
    if (!acceptUnsolicited) {
      if (requestGeneration > 0 && pending?.status !== "pending") return false;
      if (pending?.status === "pending" && !nonceMatches(pending, quote)) return false;
    }
    state.marketQuoteDecision = clone(quote);
    state.marketQuoteDecisionRequest = { status: "received", error: null };
    return true;
  }

  function handleMarketQuoteDecisionError(error) {
    if (String(error?.action_id || "") !== "quote_market_decision") return false;
    const pending = state.marketQuoteDecisionRequest;
    if (requestGeneration > 0 && pending?.status !== "pending") return false;
    if (pending?.status === "pending" && !nonceMatches(pending, error)) return false;
    state.marketQuoteDecisionRequest = { status: "error", error: String(error?.message || error?.code || "market preview failed") };
    return true;
  }

  function invalidateMarketQuoteDecision() {
    requestGeneration += 1;
    state.marketQuoteDecision = null;
    state.marketQuoteDecisionRequest = { status: "idle", error: null };
  }

  function injectMarketQuoteDecisionForTest(quote) {
    return handleMarketQuoteDecision(quote, true);
  }

  return { requestMarketQuoteDecision, handleMarketQuoteDecision, handleMarketQuoteDecisionError, invalidateMarketQuoteDecision, injectMarketQuoteDecisionForTest };
}
