import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createFragmentRefillPreviewRequestModule({
  buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
  generationTracker = null, getSocket, nextAuthNonce, sendJson, signAuthPayload, state,
}) {
  let localGeneration = 0;
  const currentGeneration = () => (generationTracker ? generationTracker.current() : localGeneration);
  const nextGeneration = () => (generationTracker ? generationTracker.bump() : ++localGeneration);

  function requestFragmentRefillPreview(x, y, z) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: currentGeneration, bumpGeneration: nextGeneration,
      getRequestState: () => state.fragmentRefillPreviewRequest,
      setRequestState: (next) => { state.fragmentRefillPreviewRequest = next; },
      clearQuote: () => { state.fragmentRefillPreview = null; },
      rejectWhenPendingReason: "fragment refill preview request already pending",
      disconnectedReason: "fragment refill preview requires a connected viewer websocket",
      supersededReason: "fragment refill preview request superseded",
      validateInput: () => {
        const chunk = { x: Number(x), y: Number(y), z: Number(z) };
        if (!Object.values(chunk).every(Number.isSafeInteger)) {
          return { ok: false, reason: "fragment refill preview requires whole-number chunk coordinates" };
        }
        return { ok: true, data: { chunk } };
      },
      resolveSessionAgent: (s) => {
        if (!s.auth.available) return { ok: false, reason: s.auth.error || "fragment refill preview requires an active player session" };
        const boundAgentId = String(s.auth.boundAgentId || "").trim();
        if (!boundAgentId) return { ok: false, reason: "fragment refill preview requires a bound player Agent" };
        return { ok: true, agentId: boundAgentId };
      },
      actionId: "preview_fragment_replenishment",
      messageType: "preview_fragment_replenishment",
      buildRequestAndSigningTarget: ({ data: { chunk } }) => ({
        requestFields: { chunk },
        signingTarget: `chunk:${chunk.x}:${chunk.y}:${chunk.z}`,
      }),
      buildPendingExtras: ({ data: { chunk } }) => ({ requestKey: `${chunk.x}:${chunk.y}:${chunk.z}` }),
      formatCatchReason: (error) => `fragment refill preview request failed: ${String(error)}`,
    });
  }

  return { requestFragmentRefillPreview };
}
