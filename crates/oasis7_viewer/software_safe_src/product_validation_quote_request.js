import { quoteDependencyFingerprint } from "./viewer_quote_dependencies.js";
import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createProductValidationQuoteRequestModule({
  buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
  getSocket, nextAuthNonce, sendJson, signAuthPayload, state,
}) {
  let requestGeneration = 0;
  function resetProductValidationQuoteRequest() {
    requestGeneration += 1;
    state.productValidationQuote = null;
    state.productValidationQuoteRequest = { status: "idle", error: null };
  }

  function requestProductValidationQuote(productId, amount) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: () => requestGeneration, bumpGeneration: () => ++requestGeneration,
      bumpBeforeValidation: true,
      getRequestState: () => state.productValidationQuoteRequest,
      setRequestState: (next) => { state.productValidationQuoteRequest = next; },
      clearQuote: () => { state.productValidationQuote = null; },
      disconnectedReason: "product validation quote requires a connected viewer websocket",
      supersededReason: "quote request superseded",
      validateInput: () => {
        const normalizedProductId = String(productId || "").trim();
        const amountNumber = Number(amount);
        if (!normalizedProductId || !Number.isSafeInteger(amountNumber) || amountNumber <= 0) {
          return { ok: false, reason: "product validation quote requires a product id and positive whole-number amount" };
        }
        return { ok: true, data: { normalizedProductId, amountNumber } };
      },
      resolveSessionAgent: (s) => {
        if (!s.auth.available) return { ok: false, reason: s.auth.error || "product validation quote requires an active player session" };
        const boundAgentId = String(s.auth.boundAgentId || "").trim();
        if (!boundAgentId) return { ok: false, reason: "product validation quote requires a bound player Agent" };
        return { ok: true, agentId: boundAgentId };
      },
      actionId: "quote_validate_product",
      messageType: "quote_product_validation",
      buildRequestAndSigningTarget: ({ data, state: s }) => {
        const dependencyInputs = { product_id: data.normalizedProductId, amount: data.amountNumber };
        return {
          requestFields: dependencyInputs,
          signingTarget: `product_id:${data.normalizedProductId}|amount:${data.amountNumber}`,
          dependencyInputs,
          dependencyFingerprint: quoteDependencyFingerprint(s, "product", dependencyInputs),
        };
      },
      verifyPostSign: ({ state: s, preSignContext, socketValid }) => {
        if (!socketValid || preSignContext.dependencyFingerprint !== quoteDependencyFingerprint(s, "product", preSignContext.dependencyInputs)) {
          return { ok: false, reason: "quote inputs changed; request a fresh quote", nextState: { status: "idle", error: null } };
        }
        return { ok: true };
      },
      buildPendingExtras: ({ preSignContext }) => ({
        dependencyInputs: preSignContext.dependencyInputs,
        dependencyFingerprint: preSignContext.dependencyFingerprint,
      }),
      formatCatchReason: (error) => `product validation quote request failed: ${String(error)}`,
    });
  }

  return { requestProductValidationQuote, resetProductValidationQuoteRequest };
}
