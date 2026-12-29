export function createGovernanceVoteQuoteIntegration({ buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession, getSocket, nextAuthNonce, sendJson, signAuthPayload, state }) {
  let requestGeneration = 0;
  const requestKey = (proposal, option, weight) => `${proposal}|${option}|${weight}`;
  const nonceMatches = (pending, payload) => pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;

  async function requestGovernanceVoteQuote(proposalKey, option, weight) {
    if (state.governanceVoteQuoteRequest?.status === "pending") return { ok: false, reason: "governance quote request is already pending" };
    const proposal = String(proposalKey || "").trim(); const choice = String(option || "").trim(); const voteWeight = Number(weight);
    if (!proposal || !choice || !Number.isSafeInteger(voteWeight) || voteWeight < 1) {
      const reason = "governance quote requires a proposal, option, and positive vote weight";
      state.governanceVoteQuoteRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
    const socket = getSocket();
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      const reason = "governance quote requires a connected viewer websocket";
      state.governanceVoteQuoteRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
    const generation = ++requestGeneration;
    try {
      await ensureHostedPlayerAuthAvailable();
      if (generation !== requestGeneration) return { ok: false, reason: "governance quote request superseded" };
      const auth = state.auth; const agent = String(auth?.boundAgentId || "").trim();
      if (!auth?.available || !agent) {
        const reason = auth?.error || "governance quote requires an active bound player session";
        state.governanceVoteQuoteRequest = { status: "error", error: reason };
        return { ok: false, reason };
      }
      await ensureRegisteredPlayerSession(agent);
      if (generation !== requestGeneration) return { ok: false, reason: "governance quote request superseded" };
      const request = { proposal_key: proposal, option: choice, weight: voteWeight, player_id: auth.playerId, public_key: auth.publicKey };
      const nonce = nextAuthNonce();
      const payload = buildAuthEnvelope({ operation: "gameplay_action", action_id: "quote_governance_vote", target_agent_id: `proposal_key:${proposal}|option:${choice}|weight:${voteWeight}`, player_id: auth.playerId, public_key: auth.publicKey, nonce });
      request.auth = { scheme: "ed25519", player_id: auth.playerId, public_key: auth.publicKey, nonce, signature: await signAuthPayload(payload, auth) };
      if (generation !== requestGeneration) return { ok: false, reason: "governance quote request superseded" };
      const latestSocket = getSocket(); const sameLiveSocket = typeof socket.addEventListener === "function" ? latestSocket === socket : true; if (!latestSocket || latestSocket.readyState !== WebSocket.OPEN || socket.readyState !== WebSocket.OPEN || !sameLiveSocket) {
        const reason = "governance quote requires a connected viewer websocket";
        state.governanceVoteQuoteRequest = { status: "error", error: reason };
        return { ok: false, reason };
      }
      state.governanceVoteQuote = null;
      state.governanceVoteQuoteRequest = { status: "pending", error: null, proposalKey: proposal, requestKey: requestKey(proposal, choice, voteWeight), requestAuthNonce: nonce };
      sendJson({ type: "quote_governance_vote", request });
      return { ok: true, request: clone(request) };
    } catch (error) {
      if (generation !== requestGeneration) return { ok: false, reason: "governance quote request superseded" };
      const reason = String(error);
      state.governanceVoteQuoteRequest = { status: "error", error: reason };
      return { ok: false, reason };
    }
  }

  function handleGovernanceVoteQuote(quote) {
    const pending = state.governanceVoteQuoteRequest;
    if (!quote || typeof quote !== "object" || pending?.status !== "pending" || !nonceMatches(pending, quote)) return false;
    const replyProposal = String(quote.proposal_key || quote.proposal_id || "").trim();
    if (pending.proposalKey && replyProposal && replyProposal !== pending.proposalKey) return false;
    state.governanceVoteQuote = clone(quote);
    state.governanceVoteQuoteRequest = { status: "received", error: null };
    return true;
  }

  function handleGovernanceVoteQuoteError(error) {
    const pending = state.governanceVoteQuoteRequest;
    if (String(error?.action_id || "") !== "quote_governance_vote" || pending?.status !== "pending" || !nonceMatches(pending, error)) return false;
    state.governanceVoteQuoteRequest = { status: "error", error: String(error?.code || error?.message || "governance quote failed") };
    return true;
  }

  function invalidateGovernanceVoteQuote() {
    requestGeneration += 1;
    state.governanceVoteQuote = null;
    state.governanceVoteQuoteRequest = { status: "idle", error: null };
  }

  return { requestGovernanceVoteQuote, handleGovernanceVoteQuote, handleGovernanceVoteQuoteError, invalidateGovernanceVoteQuote };
}
