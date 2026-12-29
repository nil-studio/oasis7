export function createWarDeclarationQuoteIntegration({ buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession, getSocket, nextAuthNonce, sendJson, signAuthPayload, state }) {
  let requestGeneration = 0;
  const requestKey = (aggressor, defender, intensity) => `${aggressor}|${defender}|${intensity}`;
  const nonceMatches = (pending, payload) => pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;

  async function requestWarDeclarationQuote(aggressorAllianceId, defenderAllianceId, intensity) {
    if (state.warDeclarationQuoteRequest?.status === "pending") return { ok: false, reason: "war quote request is already pending" };
    const aggressor = String(aggressorAllianceId || "").trim(); const defender = String(defenderAllianceId || "").trim(); const strength = Number(intensity);
    if (!aggressor || !defender || aggressor === defender || !Number.isSafeInteger(strength) || strength < 1 || strength > 10) {
      const reason = "war quote requires two different alliances and an intensity from 1 to 10";
      state.warDeclarationQuoteRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
    const socket = getSocket();
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      const reason = "war quote requires a connected viewer websocket";
      state.warDeclarationQuoteRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
    const generation = ++requestGeneration;
    try {
      await ensureHostedPlayerAuthAvailable();
      if (generation !== requestGeneration) return { ok: false, reason: "war quote request superseded" };
      const auth = state.auth; const agent = String(auth?.boundAgentId || "").trim();
      if (!auth?.available || !agent) {
        const reason = auth?.error || "war quote requires an active bound player session";
        state.warDeclarationQuoteRequest = { status: "error", error: reason };
        return { ok: false, reason };
      }
      await ensureRegisteredPlayerSession(agent);
      if (generation !== requestGeneration) return { ok: false, reason: "war quote request superseded" };
      const request = { aggressor_alliance_id: aggressor, defender_alliance_id: defender, intensity: strength, player_id: auth.playerId, public_key: auth.publicKey };
      const nonce = nextAuthNonce();
      const payload = buildAuthEnvelope({ operation: "gameplay_action", action_id: "quote_declare_war", target_agent_id: `aggressor_alliance_id:${aggressor}|defender_alliance_id:${defender}|intensity:${strength}`, player_id: auth.playerId, public_key: auth.publicKey, nonce });
      request.auth = { scheme: "ed25519", player_id: auth.playerId, public_key: auth.publicKey, nonce, signature: await signAuthPayload(payload, auth) };
      if (generation !== requestGeneration) return { ok: false, reason: "war quote request superseded" };
      const latestSocket = getSocket(); const sameLiveSocket = typeof socket.addEventListener === "function" ? latestSocket === socket : true; if (!latestSocket || latestSocket.readyState !== WebSocket.OPEN || socket.readyState !== WebSocket.OPEN || !sameLiveSocket) {
        const reason = "war quote requires a connected viewer websocket";
        state.warDeclarationQuoteRequest = { status: "error", error: reason };
        return { ok: false, reason };
      }
      state.warDeclarationQuote = null;
      state.warDeclarationQuoteRequest = { status: "pending", error: null, requestKey: requestKey(aggressor, defender, strength), requestAuthNonce: nonce };
      sendJson({ type: "quote_declare_war", request });
      return { ok: true, request: clone(request) };
    } catch (error) {
      if (generation !== requestGeneration) return { ok: false, reason: "war quote request superseded" };
      const reason = String(error);
      state.warDeclarationQuoteRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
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
