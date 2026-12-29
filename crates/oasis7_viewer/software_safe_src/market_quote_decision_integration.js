import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createMarketQuoteDecisionIntegration({ buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession, getSocket, nextAuthNonce, sendJson, signAuthPayload, state }) {
  let requestGeneration = 0;
  const nonceMatches = (pending, payload) => pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;

  function requestMarketQuoteDecision(consume) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: () => requestGeneration, bumpGeneration: () => ++requestGeneration,
      getRequestState: () => state.marketQuoteDecisionRequest,
      setRequestState: (next) => { state.marketQuoteDecisionRequest = next; },
      clearQuote: () => { state.marketQuoteDecision = null; },
      rejectWhenPendingReason: "market preview request is already pending",
      disconnectedReason: "market preview requires a connected viewer websocket",
      supersededReason: "market preview request superseded",
      validateInput: () => {
        const normalized = Array.isArray(consume) ? consume.map((item) => ({ material: String(item?.material || "").trim(), amount: Number(item?.amount) })) : [];
        if (!normalized.length || normalized.some((item) => !item.material || !Number.isSafeInteger(item.amount) || item.amount <= 0)) {
          return { ok: false, reason: "market preview requires named materials and positive whole-number amounts" };
        }
        return { ok: true, data: { normalized } };
      },
      resolveSessionAgent: (s) => {
        const agent = String(s.auth?.boundAgentId || "").trim();
        if (!s.auth?.available || !agent) return { ok: false, reason: s.auth?.error || "market preview requires an active bound player session" };
        return { ok: true, agentId: agent };
      },
      actionId: "quote_market_decision",
      messageType: "quote_market_decision",
      buildRequestAndSigningTarget: ({ data: { normalized } }) => ({
        requestFields: { consume: normalized },
        signingTarget: `market_consume:${JSON.stringify(normalized)}`,
      }),
    });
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
