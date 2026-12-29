import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createPowerSurvivalQuoteRequestModule({
  buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
  generationTracker = null, getSocket, nextAuthNonce, sendJson, signAuthPayload, state,
}) {
  let localGeneration = 0;
  const currentGeneration = () => (generationTracker ? generationTracker.current() : localGeneration);
  const nextGeneration = () => (generationTracker ? generationTracker.bump() : ++localGeneration);

  function requestPowerSurvivalQuote(sellerAgentId, amount, requestedPricePerPu) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: currentGeneration, bumpGeneration: nextGeneration,
      getRequestState: () => state.powerSurvivalQuoteRequest,
      setRequestState: (next) => { state.powerSurvivalQuoteRequest = next; },
      clearQuote: () => { state.powerSurvivalQuote = null; },
      rejectWhenPendingReason: "power survival quote request already pending",
      disconnectedReason: "power survival quote requires a connected viewer websocket",
      supersededReason: "power survival quote request superseded",
      validateInput: () => {
        const seller = String(sellerAgentId || "").trim();
        const amountNumber = Number(amount);
        const priceNumber = Number(requestedPricePerPu);
        if (!seller || !Number.isSafeInteger(amountNumber) || amountNumber <= 0 || !Number.isSafeInteger(priceNumber) || priceNumber < 0) {
          return { ok: false, reason: "power survival quote requires a seller, positive whole-number amount, and non-negative whole-number price" };
        }
        return { ok: true, data: { seller, amountNumber, priceNumber } };
      },
      resolveSessionAgent: (s) => {
        if (!s.auth.available) return { ok: false, reason: s.auth.error || "power survival quote requires an active player session" };
        const boundAgentId = String(s.auth.boundAgentId || "").trim();
        if (!boundAgentId) return { ok: false, reason: "power survival quote requires a bound player Agent" };
        return { ok: true, agentId: boundAgentId };
      },
      actionId: "quote_power_survival",
      messageType: "quote_power_survival",
      buildRequestAndSigningTarget: ({ data }) => ({
        requestFields: { seller_agent_id: data.seller, amount: data.amountNumber, requested_price_per_pu: data.priceNumber },
        signingTarget: `seller_agent_id:${data.seller}|amount:${data.amountNumber}|requested_price_per_pu:${data.priceNumber}`,
      }),
      formatCatchReason: (error) => `power survival quote request failed: ${String(error)}`,
    });
  }

  return { requestPowerSurvivalQuote };
}
