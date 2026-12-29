function normalizeRouteIds(value) {
  const values = Array.isArray(value) ? value : String(value || "").split(/[\n,]/);
  return values.map((routeId) => String(routeId || "").trim()).filter(Boolean);
}

export function createTransferMaterialQuoteRequestModule({ buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession, generationTracker = null, getSocket, nextAuthNonce, sendJson, signAuthPayload, state }) {
  let localGeneration = 0;
  const currentGeneration = () => (generationTracker ? generationTracker.current() : localGeneration);
  const nextGeneration = () => (generationTracker ? generationTracker.bump() : ++localGeneration);

  async function requestTransferMaterialQuote(requesterAgentId, fromLedger, toLedger, kind, amount, distanceKm, requestedPriority = null, routeIds = [], autoReroute = false) {
    if (state.transferMaterialQuoteRequest?.status === "pending") return { ok: false, reason: "transfer material quote request already pending" };
    const agent = String(requesterAgentId || "").trim(); const from = String(fromLedger || "").trim(); const to = String(toLedger || "").trim(); const material = String(kind || "").trim(); const quantity = Number(amount); const distance = Number(distanceKm); const priority = requestedPriority == null || requestedPriority === "" ? null : String(requestedPriority).trim().toLowerCase(); const normalizedRouteIds = normalizeRouteIds(routeIds); const reroute = autoReroute === true;
    if (!agent || !from || !to || !material || !Number.isSafeInteger(quantity) || quantity <= 0 || !Number.isSafeInteger(distance) || distance < 0 || (priority !== null && !["urgent", "standard"].includes(priority))) {
      const reason = "transfer material quote requires source, destination, material, positive amount, non-negative distance, and a known priority";
      state.transferMaterialQuoteRequest = { status: "error", error: reason }; return { ok: false, reason };
    }
    const socket = getSocket();
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      const reason = "transfer material quote requires a connected viewer websocket";
      state.transferMaterialQuoteRequest = { status: "error", error: reason }; return { ok: false, reason };
    }
    const generation = nextGeneration();
    try {
      await ensureHostedPlayerAuthAvailable();
      if (generation !== currentGeneration()) return { ok: false, reason: "transfer material quote request superseded" };
      if (!state.auth.available) {
        const reason = state.auth.error || "transfer material quote requires an active player session";
        state.transferMaterialQuoteRequest = { status: "error", error: reason }; return { ok: false, reason };
      }
      const boundAgentId = String(state.auth.boundAgentId || "").trim();
      if (!boundAgentId || boundAgentId !== agent) {
        const reason = "transfer material quote requires the requested Agent to be bound to this player session";
        state.transferMaterialQuoteRequest = { status: "error", error: reason }; return { ok: false, reason };
      }
      await ensureRegisteredPlayerSession(boundAgentId);
      if (generation !== currentGeneration()) return { ok: false, reason: "transfer material quote request superseded" };
      const request = { requester_agent_id: agent, from_ledger: from, to_ledger: to, kind: material, amount: quantity, distance_km: distance, requested_priority: priority, ...(normalizedRouteIds.length ? { route_ids: normalizedRouteIds } : {}), ...(reroute ? { auto_reroute: true } : {}), player_id: state.auth.playerId, public_key: state.auth.publicKey };
      const nonce = nextAuthNonce();
      const signingTarget = { amount: quantity, ...(reroute ? { auto_reroute: true } : {}), distance_km: distance, from_ledger: from, kind: material, requested_priority: priority, requester_agent_id: agent, ...(normalizedRouteIds.length ? { route_ids: normalizedRouteIds } : {}), to_ledger: to };
      const payload = buildAuthEnvelope({ operation: "gameplay_action", action_id: "quote_transfer_material", target_agent_id: JSON.stringify(signingTarget), player_id: state.auth.playerId, public_key: state.auth.publicKey, nonce });
      request.auth = { scheme: "ed25519", player_id: state.auth.playerId, public_key: state.auth.publicKey, nonce, signature: await signAuthPayload(payload, state.auth) };
      if (generation !== currentGeneration()) return { ok: false, reason: "transfer material quote request superseded" };
      const latestSocket = getSocket(); const sameLiveSocket = typeof socket.addEventListener === "function" ? latestSocket === socket : true; if (!latestSocket || latestSocket.readyState !== WebSocket.OPEN || socket.readyState !== WebSocket.OPEN || !sameLiveSocket) {
        const reason = "transfer material quote requires a connected viewer websocket";
        state.transferMaterialQuoteRequest = { status: "error", error: reason }; return { ok: false, reason };
      }
      state.transferMaterialQuote = null;
      state.transferMaterialQuoteRequest = { status: "pending", error: null, requestAuthNonce: nonce };
      sendJson({ type: "quote_transfer_material", request });
      return { ok: true, request: clone(request) };
    } catch (error) {
      if (generation !== currentGeneration()) return { ok: false, reason: "transfer material quote request superseded" };
      const reason = `transfer material quote request failed: ${String(error)}`;
      state.transferMaterialQuoteRequest = { status: "error", error: reason }; return { ok: false, reason };
    }
  }
  return { requestTransferMaterialQuote };
}
