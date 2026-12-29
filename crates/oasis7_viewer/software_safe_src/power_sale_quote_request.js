import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createPowerSaleQuoteRequestModule({
  buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
  generationTracker = null, getSocket, nextAuthNonce, sendJson, signAuthPayload, state,
}) {
  let localGeneration = 0;
  const currentGeneration = () => (generationTracker ? generationTracker.current() : localGeneration);
  const nextGeneration = () => (generationTracker ? generationTracker.bump() : ++localGeneration);

  function requestPowerSaleQuote(buyerAgentId, amount, requestedPricePerPu) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: currentGeneration, bumpGeneration: nextGeneration,
      getRequestState: () => state.powerSaleQuoteRequest,
      setRequestState: (next) => { state.powerSaleQuoteRequest = next; },
      clearQuote: () => { state.powerSaleQuote = null; },
      rejectWhenPendingReason: "power sale quote request already pending",
      disconnectedReason: "power sale quote requires a connected viewer websocket",
      supersededReason: "power sale quote request superseded",
      validateInput: () => {
        const buyer = String(buyerAgentId || "").trim();
        const amountNumber = Number(amount);
        const priceNumber = Number(requestedPricePerPu);
        if (!buyer || !Number.isSafeInteger(amountNumber) || amountNumber <= 0 || !Number.isSafeInteger(priceNumber) || priceNumber < 0) {
          return { ok: false, reason: "power sale quote requires a buyer, positive whole-number amount, and non-negative whole-number price" };
        }
        return { ok: true, data: { buyer, amountNumber, priceNumber } };
      },
      resolveSessionAgent: (s) => {
        if (!s.auth.available) return { ok: false, reason: s.auth.error || "power sale quote requires an active player session" };
        const seller = String(s.auth.boundAgentId || "").trim();
        if (!seller) return { ok: false, reason: "power sale quote requires a bound player Agent" };
        return { ok: true, agentId: seller };
      },
      actionId: "quote_power_sale",
      messageType: "quote_power_sale",
      buildRequestAndSigningTarget: ({ data }) => ({
        requestFields: { buyer_agent_id: data.buyer, amount: data.amountNumber, requested_price_per_pu: data.priceNumber },
        signingTarget: `buyer_agent_id:${data.buyer}|amount:${data.amountNumber}|requested_price_per_pu:${data.priceNumber}`,
      }),
      formatCatchReason: (error) => `power sale quote request failed: ${String(error)}`,
    });
  }

  return { requestPowerSaleQuote };
}
