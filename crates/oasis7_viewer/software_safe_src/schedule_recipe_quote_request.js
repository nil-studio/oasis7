import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createScheduleRecipeQuoteRequestModule({
  buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
  generationTracker = null, getSocket, nextAuthNonce, sendJson, signAuthPayload, state,
}) {
  let localGeneration = 0;
  const currentGeneration = () => (generationTracker ? generationTracker.current() : localGeneration);
  const nextGeneration = () => (generationTracker ? generationTracker.bump() : ++localGeneration);

  function requestScheduleRecipeQuote(factoryId, recipeId, batches) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: currentGeneration, bumpGeneration: nextGeneration,
      getRequestState: () => state.scheduleRecipeQuoteRequest,
      setRequestState: (next) => { state.scheduleRecipeQuoteRequest = next; },
      clearQuote: () => { state.scheduleRecipeQuote = null; },
      rejectWhenPendingReason: "schedule recipe quote request already pending",
      disconnectedReason: "schedule recipe quote requires a connected viewer websocket",
      supersededReason: "schedule recipe quote request superseded",
      validateInput: () => {
        const factory = String(factoryId || "").trim();
        const recipe = String(recipeId || "").trim();
        const batchCount = Number(batches);
        if (!factory || !recipe || !Number.isSafeInteger(batchCount) || batchCount <= 0) {
          return { ok: false, reason: "schedule recipe quote requires a factory, recipe, and positive whole-number batches" };
        }
        return { ok: true, data: { factory, recipe, batchCount } };
      },
      resolveSessionAgent: (s) => {
        if (!s.auth.available) return { ok: false, reason: s.auth.error || "schedule recipe quote requires an active player session" };
        const boundAgentId = String(s.auth.boundAgentId || "").trim();
        if (!boundAgentId) return { ok: false, reason: "schedule recipe quote requires a bound player Agent" };
        return { ok: true, agentId: boundAgentId };
      },
      actionId: "quote_schedule_recipe",
      messageType: "quote_schedule_recipe",
      buildRequestAndSigningTarget: ({ data }) => ({
        requestFields: { factory_id: data.factory, recipe_id: data.recipe, batches: data.batchCount },
        signingTarget: `factory_id:${data.factory}|recipe_id:${data.recipe}|batches:${data.batchCount}`,
      }),
      formatCatchReason: (error) => `schedule recipe quote request failed: ${String(error)}`,
    });
  }

  return { requestScheduleRecipeQuote };
}
