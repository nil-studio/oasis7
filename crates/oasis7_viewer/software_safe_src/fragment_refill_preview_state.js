export function createFragmentRefillPreviewStateModule({ clone, generationTracker = null, state }) {
  function nonceMatches(pending, payload) {
    return pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;
  }
  function handleFragmentRefillPreview(quote) {
    const pending = state.fragmentRefillPreviewRequest;
    if (!quote || typeof quote !== "object" || pending?.status !== "pending" || !nonceMatches(pending, quote)) return false;
    const chunk = quote.chunk;
    if (!chunk || typeof chunk !== "object") return false;
    const coordinates = [chunk.x, chunk.y, chunk.z];
    if (!coordinates.every((coordinate) => typeof coordinate === "number" && Number.isSafeInteger(coordinate))) return false;
    if (`${coordinates[0]}:${coordinates[1]}:${coordinates[2]}` !== pending.requestKey) return false;
    state.fragmentRefillPreview = clone(quote);
    state.fragmentRefillPreviewRequest = { status: "received", error: null };
    return true;
  }

  function handleFragmentRefillPreviewError(error) {
    if (String(error?.action_id || "").trim() !== "preview_fragment_replenishment") return false;
    const pending = state.fragmentRefillPreviewRequest;
    if (pending?.status === "pending" && nonceMatches(pending, error)) {
      state.fragmentRefillPreview = null;
      state.fragmentRefillPreviewRequest = { status: "error", error: String(error?.message || error?.code || "fragment refill preview request failed") };
    }
    return true;
  }

  function invalidateFragmentRefillPreview() {
    generationTracker?.bump();
    state.fragmentRefillPreview = null;
    state.fragmentRefillPreviewRequest = { status: "idle", error: null };
  }

  return { handleFragmentRefillPreview, handleFragmentRefillPreviewError, invalidateFragmentRefillPreview };
}
