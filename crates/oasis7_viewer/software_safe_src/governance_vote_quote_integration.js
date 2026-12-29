import { executeSignedQuoteRequest } from "./transport_session/signed_quote_request_runner.js";

export function createGovernanceVoteQuoteIntegration({ buildAuthEnvelope, clone, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession, getSocket, nextAuthNonce, sendJson, signAuthPayload, state }) {
  let requestGeneration = 0;
  const requestKey = (proposal, option, weight) => `${proposal}|${option}|${weight}`;
  const nonceMatches = (pending, payload) => pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;

  function requestGovernanceVoteQuote(proposalKey, option, weight) {
    return executeSignedQuoteRequest({
      state, getSocket, sendJson, clone, buildAuthEnvelope, nextAuthNonce, signAuthPayload,
      ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
      getGeneration: () => requestGeneration, bumpGeneration: () => ++requestGeneration,
      getRequestState: () => state.governanceVoteQuoteRequest,
      setRequestState: (next) => { state.governanceVoteQuoteRequest = next; },
      clearQuote: () => { state.governanceVoteQuote = null; },
      rejectWhenPendingReason: "governance quote request is already pending",
      disconnectedReason: "governance quote requires a connected viewer websocket",
      supersededReason: "governance quote request superseded",
      validateInput: () => {
        const proposal = String(proposalKey || "").trim();
        const choice = String(option || "").trim();
        const voteWeight = Number(weight);
        if (!proposal || !choice || !Number.isSafeInteger(voteWeight) || voteWeight < 1) {
          return { ok: false, reason: "governance quote requires a proposal, option, and positive vote weight" };
        }
        return { ok: true, data: { proposal, choice, voteWeight } };
      },
      resolveSessionAgent: (s) => {
        const agent = String(s.auth?.boundAgentId || "").trim();
        if (!s.auth?.available || !agent) return { ok: false, reason: s.auth?.error || "governance quote requires an active bound player session" };
        return { ok: true, agentId: agent };
      },
      actionId: "quote_governance_vote",
      messageType: "quote_governance_vote",
      buildRequestAndSigningTarget: ({ data }) => ({
        requestFields: { proposal_key: data.proposal, option: data.choice, weight: data.voteWeight },
        signingTarget: `proposal_key:${data.proposal}|option:${data.choice}|weight:${data.voteWeight}`,
      }),
      buildPendingExtras: ({ data }) => ({
        proposalKey: data.proposal,
        requestKey: requestKey(data.proposal, data.choice, data.voteWeight),
      }),
    });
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
