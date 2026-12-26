import { ProductValidationQuotePanel } from "./product_validation_quote_card.jsx";
import { PowerSurvivalQuotePanel } from "./power_survival_quote_card.jsx";
import { PowerSaleQuotePanel } from "./power_sale_quote_card.jsx";
import { FragmentRefillPreviewPanel } from "./fragment_refill_preview_card.jsx";
import { RefineQuotePreflightPanel } from "./refine_quote_preflight_card.jsx";
import { MarketQuoteDecisionPanel } from "./market_quote_decision_card.jsx";
import { WarDeclarationQuotePanel } from "./war_declaration_quote_card.jsx";
import { GovernanceVoteQuotePanel } from "./governance_vote_quote_card.jsx";
import { ScheduleRecipeQuotePanel } from "./schedule_recipe_quote_card.jsx";
import { TransferMaterialQuotePanel } from "./transfer_material_quote_card.jsx";

function isQuoteOrRequestActive(quote, requestState) {
  if (quote != null && typeof quote === "object" && Object.keys(quote).length > 0) {
    return true;
  }
  const status = String(requestState?.status || "idle").trim().toLowerCase();
  return Boolean(status && status !== "idle");
}

export function hasActiveIndustrialQuoteState(state) {
  if (!state) return false;
  return (
    isQuoteOrRequestActive(state.refineQuotePreflight, state.refineQuoteRequest)
    || isQuoteOrRequestActive(state.powerSaleQuote, state.powerSaleQuoteRequest)
    || isQuoteOrRequestActive(state.powerSurvivalQuote, state.powerSurvivalQuoteRequest)
    || isQuoteOrRequestActive(state.scheduleRecipeQuote, state.scheduleRecipeQuoteRequest)
    || isQuoteOrRequestActive(state.transferMaterialQuote, state.transferMaterialQuoteRequest)
    || isQuoteOrRequestActive(state.fragmentRefillPreview, state.fragmentRefillPreviewRequest)
    || isQuoteOrRequestActive(state.productValidationQuote, state.productValidationQuoteRequest)
  );
}

export function hasActiveStrategicQuoteState(state) {
  if (!state) return false;
  return (
    isQuoteOrRequestActive(state.marketQuoteDecision, state.marketQuoteDecisionRequest)
    || isQuoteOrRequestActive(state.warDeclarationQuote, state.warDeclarationQuoteRequest)
    || isQuoteOrRequestActive(state.governanceVoteQuote, state.governanceVoteQuoteRequest)
  );
}

export function ScheduleRecipeQuoteGameplayPanel(props) {
  return <ScheduleRecipeQuotePanel quote={props.core.state.scheduleRecipeQuote} requestState={props.core.state.scheduleRecipeQuoteRequest} requestScheduleRecipeQuote={props.core.requestScheduleRecipeQuote} locale={props.locale} tr={props.tr} />;
}
export function TransferMaterialQuoteGameplayPanel(props) {
  return <TransferMaterialQuotePanel requesterAgentId={props.core.state.auth.boundAgentId} quote={props.core.state.transferMaterialQuote} requestState={props.core.state.transferMaterialQuoteRequest} requestTransferMaterialQuote={props.core.requestTransferMaterialQuote} locale={props.locale} tr={props.tr} />;
}

export function RefineQuoteGameplayPanel(props) {
  return <RefineQuotePreflightPanel
    quote={props.core.state.refineQuotePreflight}
    requestState={props.core.state.refineQuoteRequest}
    requestRefineQuote={props.core.requestRefineQuote}
    locale={props.locale}
    tr={props.tr}
  />;
}

export function ProductValidationQuoteGameplayPanel(props) {
  return <ProductValidationQuotePanel
    quote={props.core.state.productValidationQuote}
    requestState={props.core.state.productValidationQuoteRequest}
    requestProductValidationQuote={props.core.requestProductValidationQuote}
    locale={props.locale}
    tr={props.tr}
  />;
}

export function PowerSurvivalQuoteGameplayPanel(props) {
  return <PowerSurvivalQuotePanel
    quote={props.core.state.powerSurvivalQuote}
    requestState={props.core.state.powerSurvivalQuoteRequest}
    requestPowerSurvivalQuote={props.core.requestPowerSurvivalQuote}
    locale={props.locale}
    tr={props.tr}
  />;
}

export function PowerSaleQuoteGameplayPanel(props) {
  return <PowerSaleQuotePanel
    quote={props.core.state.powerSaleQuote}
    requestState={props.core.state.powerSaleQuoteRequest}
    requestPowerSaleQuote={props.core.requestPowerSaleQuote}
    locale={props.locale}
    tr={props.tr}
  />;
}

export function FragmentRefillPreviewGameplayPanel(props) {
  return <FragmentRefillPreviewPanel quote={props.core.state.fragmentRefillPreview} requestState={props.core.state.fragmentRefillPreviewRequest} requestFragmentRefillPreview={props.core.requestFragmentRefillPreview} locale={props.locale} tr={props.tr} />;
}

export function MarketQuoteDecisionGameplayPanel(props) { return <MarketQuoteDecisionPanel quote={props.core.state.marketQuoteDecision} requestState={props.core.state.marketQuoteDecisionRequest} requestMarketQuoteDecision={props.core.requestMarketQuoteDecision} locale={props.locale} tr={props.tr} />; }
export function WarDeclarationQuoteGameplayPanel(props) { return <WarDeclarationQuotePanel quote={props.core.state.warDeclarationQuote} requestState={props.core.state.warDeclarationQuoteRequest} requestWarDeclarationQuote={props.core.requestWarDeclarationQuote} logicalTime={props.core.state.logicalTime} locale={props.locale} tr={props.tr} />; }
export function GovernanceVoteQuoteGameplayPanel(props) { return <GovernanceVoteQuotePanel quote={props.core.state.governanceVoteQuote} requestState={props.core.state.governanceVoteQuoteRequest} requestGovernanceVoteQuote={props.core.requestGovernanceVoteQuote} locale={props.locale} tr={props.tr} />; }

export function GameplayQuoteSimulatorsSection(props) {
  const locale = () => props.locale;
  const tr = props.tr;
  const industrialActive = () => hasActiveIndustrialQuoteState(props.core?.state);
  const strategicActive = () => hasActiveStrategicQuoteState(props.core?.state);
  return (
    <>
      <details
        class="diagnostic gameplay-proof-disclosure"
        data-testid="gameplay-industrial-quotes-disclosure"
        open={industrialActive() ? true : undefined}
      >
        <summary>
          <span>{tr(locale(), "工业与资源预检试算器", "Industrial & Resource Quote Calculators")}</span>
          <span class={industrialActive() ? "badge badge--accent" : "badge badge--diagnostic"}>
            {industrialActive()
              ? tr(locale(), "已有预估结果", "Active quote")
              : tr(locale(), "精炼 · 电力 · 排产 · 调拨 · 矿脉 · 验证 (7)", "Refine · Power · Recipe · Transfer · Ore · Validation (7)")}
          </span>
        </summary>
        <div class="stack flow-top">
          <RefineQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <PowerSaleQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <PowerSurvivalQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <ScheduleRecipeQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <TransferMaterialQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <FragmentRefillPreviewGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <ProductValidationQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
        </div>
      </details>
      <details
        class="diagnostic gameplay-proof-disclosure"
        data-testid="gameplay-strategic-quotes-disclosure"
        open={strategicActive() ? true : undefined}
      >
        <summary>
          <span>{tr(locale(), "市场、联盟与治理试算器", "Market, Alliance & Governance Calculators")}</span>
          <span class={strategicActive() ? "badge badge--accent" : "badge badge--diagnostic"}>
            {strategicActive()
              ? tr(locale(), "已有预估结果", "Active quote")
              : tr(locale(), "市场决策 · 战争预估 · 治理投票 (3)", "Market · War · Governance (3)")}
          </span>
        </summary>
        <div class="stack flow-top">
          <MarketQuoteDecisionGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <WarDeclarationQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
          <GovernanceVoteQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} />
        </div>
      </details>
    </>
  );
}
