import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

function normalizeRouteIds(value) {
  const values = Array.isArray(value) ? value : String(value || "").split(/[\n,]/);
  return values.map((routeId) => String(routeId || "").trim()).filter(Boolean);
}

export function createTransferMaterialQuoteRequestModule({
  buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
  generationTracker = null, getSocket, nextAuthNonce, sendJson, signAuthPayload, state,
}) {
  let localGeneration = 0;
  const currentGeneration = () => (generationTracker ? generationTracker.current() : localGeneration);
  const nextGeneration = () => (generationTracker ? generationTracker.bump() : ++localGeneration);

  function requestTransferMaterialQuote(requesterAgentId, fromLedger, toLedger, kind, amount, distanceKm, requestedPriority = null, routeIds = [], autoReroute = false) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: currentGeneration, bumpGeneration: nextGeneration,
      getRequestState: () => state.transferMaterialQuoteRequest,
      setRequestState: (next) => { state.transferMaterialQuoteRequest = next; },
      clearQuote: () => { state.transferMaterialQuote = null; },
      rejectWhenPendingReason: "transfer material quote request already pending",
      disconnectedReason: "transfer material quote requires a connected viewer websocket",
      supersededReason: "transfer material quote request superseded",
      validateInput: () => {
        const agent = String(requesterAgentId || "").trim();
        const from = String(fromLedger || "").trim();
        const to = String(toLedger || "").trim();
        const material = String(kind || "").trim();
        const quantity = Number(amount);
        const distance = Number(distanceKm);
        const priority = requestedPriority == null || requestedPriority === "" ? null : String(requestedPriority).trim().toLowerCase();
        const normalizedRouteIds = normalizeRouteIds(routeIds);
        const reroute = autoReroute === true;
        if (!agent || !from || !to || !material || !Number.isSafeInteger(quantity) || quantity <= 0 || !Number.isSafeInteger(distance) || distance < 0 || (priority !== null && !["urgent", "standard"].includes(priority))) {
          return { ok: false, reason: "transfer material quote requires source, destination, material, positive amount, non-negative distance, and a known priority" };
        }
        return { ok: true, data: { agent, from, to, material, quantity, distance, priority, normalizedRouteIds, reroute } };
      },
      resolveSessionAgent: (s, data) => {
        if (!s.auth.available) return { ok: false, reason: s.auth.error || "transfer material quote requires an active player session" };
        const boundAgentId = String(s.auth.boundAgentId || "").trim();
        if (!boundAgentId || boundAgentId !== data.agent) {
          return { ok: false, reason: "transfer material quote requires the requested Agent to be bound to this player session" };
        }
        return { ok: true, agentId: boundAgentId };
      },
      actionId: "quote_transfer_material",
      messageType: "quote_transfer_material",
      buildRequestAndSigningTarget: ({ data }) => {
        const requestFields = {
          requester_agent_id: data.agent, from_ledger: data.from, to_ledger: data.to, kind: data.material,
          amount: data.quantity, distance_km: data.distance, requested_priority: data.priority,
          ...(data.normalizedRouteIds.length ? { route_ids: data.normalizedRouteIds } : {}),
          ...(data.reroute ? { auto_reroute: true } : {}),
        };
        const signingTarget = {
          amount: data.quantity, ...(data.reroute ? { auto_reroute: true } : {}), distance_km: data.distance,
          from_ledger: data.from, kind: data.material, requested_priority: data.priority, requester_agent_id: data.agent,
          ...(data.normalizedRouteIds.length ? { route_ids: data.normalizedRouteIds } : {}), to_ledger: data.to,
        };
        return { requestFields, signingTarget: JSON.stringify(signingTarget) };
      },
      formatCatchReason: (error) => `transfer material quote request failed: ${String(error)}`,
    });
  }

  return { requestTransferMaterialQuote };
}
