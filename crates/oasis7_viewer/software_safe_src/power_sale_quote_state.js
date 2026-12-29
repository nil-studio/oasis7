export function createPowerSaleQuoteStateModule({ clone, generationTracker = null, isTestApiEnabled, render, state }) {
  function nonceMatches(pending, payload) {
    return pending?.requestAuthNonce == null || payload?.request_auth_nonce == null || payload.request_auth_nonce === pending.requestAuthNonce;
  }
  function handlePowerSaleQuote(quote, acceptUnsolicited = false) {
    const pending = state.powerSaleQuoteRequest;
    if (!quote || typeof quote !== "object" || (!acceptUnsolicited && (pending?.status !== "pending" || !nonceMatches(pending, quote)))) return false;
    state.powerSaleQuote = clone(quote);
    state.powerSaleQuoteRequest = { status: "received", error: null };
    render();
    return true;
  }
  function handlePowerSaleQuoteError(error) {
    if (String(error?.action_id || "").trim() !== "quote_power_sale") return false;
    const pending = state.powerSaleQuoteRequest;
    if (pending?.status === "pending" && nonceMatches(pending, error)) {
      state.powerSaleQuoteRequest = { status: "error", error: String(error?.message || error?.code || "power sale quote request failed") };
    }
    render();
    return true;
  }
  function invalidatePowerSaleQuote() {
    generationTracker?.bump();
    state.powerSaleQuote = null;
    state.powerSaleQuoteRequest = { status: "idle", error: null };
  }
  function injectPowerSaleQuoteForTest(quote) {
    if (!isTestApiEnabled()) throw new Error("injectPowerSaleQuoteForTest requires test_api=1");
    handlePowerSaleQuote(quote, true);
    return clone(state.powerSaleQuote);
  }
  return { handlePowerSaleQuote, handlePowerSaleQuoteError, injectPowerSaleQuoteForTest, invalidatePowerSaleQuote };
}
