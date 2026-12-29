import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createWarDeclarationQuoteIntegration({ buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession, getSocket, nextAuthNonce, sendJson, signAuthPayload, state }) {
  let requestGeneration = 0;
  const requestKey = (aggressor, defender, intensity) => `${aggressor}|${defender}|${intensity}`;
  const nonceMatches = (pending, payload) => pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;

  function requestWarDeclarationQuote(aggressorAllianceId, defenderAllianceId, intensity) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: () => requestGeneration, bumpGeneration: () => ++requestGeneration,
      getRequestState: () => state.warDeclarationQuoteRequest,
      setRequestState: (next) => { state.warDeclarationQuoteRequest = next; },
      clearQuote: () => { state.warDeclarationQuote = null; },
      rejectWhenPendingReason: "war quote request is already pending",
      disconnectedReason: "war quote requires a connected viewer websocket",
      supersededReason: "war quote request superseded",
      validateInput: () => {
        const aggressor = String(aggressorAllianceId || "").trim();
        const defender = String(defenderAllianceId || "").trim();
        const strength = Number(intensity);
        if (!aggressor || !defender || aggressor === defender || !Number.isSafeInteger(strength) || strength < 1 || strength > 10) {
          return { ok: false, reason: "war quote requires two different alliances and an intensity from 1 to 10" };
        }
        return { ok: true, data: { aggressor, defender, strength } };
      },
      resolveSessionAgent: (s) => {
        const agent = String(s.auth?.boundAgentId || "").trim();
        if (!s.auth?.available || !agent) return { ok: false, reason: s.auth?.error || "war quote requires an active bound player session" };
        return { ok: true, agentId: agent };
      },
      actionId: "quote_declare_war",
      messageType: "quote_declare_war",
      buildRequestAndSigningTarget: ({ data }) => ({
        requestFields: { aggressor_alliance_id: data.aggressor, defender_alliance_id: data.defender, intensity: data.strength },
        signingTarget: `aggressor_alliance_id:${data.aggressor}|defender_alliance_id:${data.defender}|intensity:${data.strength}`,
      }),
      buildPendingExtras: ({ data }) => ({
        requestKey: requestKey(data.aggressor, data.defender, data.strength),
      }),
    });
  }

  function handleWarDeclarationQuote(quote) {
    const pending = state.warDeclarationQuoteRequest;
    if (!quote || typeof quote !== "object" || pending?.status !== "pending" || !nonceMatches(pending, quote)
      || pending.requestKey !== requestKey(String(quote.actor_alliance_id || "").trim(), String(quote.target_alliance_id || "").trim(), Number(quote.intensity))) {
      return false;
    }
    state.warDeclarationQuote = clone(quote);
    state.warDeclarationQuoteRequest = { status: "received", error: null };
    return true;
  }

  function handleWarDeclarationQuoteError(error) {
    const pending = state.warDeclarationQuoteRequest;
    if (String(error?.action_id || "") !== "quote_declare_war" || pending?.status !== "pending" || !nonceMatches(pending, error)) return false;
    state.warDeclarationQuoteRequest = { status: "error", error: String(error?.code || error?.message || "war quote failed") };
    return true;
  }

  function invalidateWarDeclarationQuoteForAuthoritativeSnapshot() {
    if (state.warDeclarationQuoteRequest?.status === "pending") return false;
    state.warDeclarationQuote = null;
    state.warDeclarationQuoteRequest = { status: "idle", error: null };
    return true;
  }

  function invalidateWarDeclarationQuote() {
    requestGeneration += 1;
    state.warDeclarationQuote = null;
    state.warDeclarationQuoteRequest = { status: "idle", error: null };
  }

  function injectWarDeclarationQuoteForTest(quote) {
    state.warDeclarationQuote = clone(quote);
    state.warDeclarationQuoteRequest = { status: "received", error: null };
    return clone(quote);
  }

  return { requestWarDeclarationQuote, handleWarDeclarationQuote, handleWarDeclarationQuoteError, invalidateWarDeclarationQuoteForAuthoritativeSnapshot, invalidateWarDeclarationQuote, injectWarDeclarationQuoteForTest };
}
