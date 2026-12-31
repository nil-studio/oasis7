import { Show, createEffect, createSignal } from "solid-js";
import {
  createExpertAuditPreferenceControl,
  createObservatoryAudioCueController,
  resolveGameplayProgressionTier,
  resolvePhase4DiscreteCueSignals,
  resolveVisibleQuotePanelsForTier,
} from "./viewer_phase4_playability_escort.js";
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
  const win = typeof window !== "undefined" ? window : undefined;
  const expertPref = createExpertAuditPreferenceControl({ windowRef: win });
  const audioCtrl = createObservatoryAudioCueController({ windowRef: win });
  const [expertAudit, setExpertAudit] = createSignal(expertPref.read());
  const [audioState, setAudioState] = createSignal(audioCtrl.getState());
  const tier = () => resolveGameplayProgressionTier(props.core?.state);
  const vis = () => resolveVisibleQuotePanelsForTier({
    tier: tier(),
    expertFullAudit: expertAudit(),
    state: props.core?.state,
  });
  const industrialActive = () => hasActiveIndustrialQuoteState(props.core?.state);
  const strategicActive = () => hasActiveStrategicQuoteState(props.core?.state);
  const toggleExpert = () => {
    const next = !expertAudit();
    expertPref.write(next);
    setExpertAudit(next);
  };
  const toggleAudio = () => {
    const cur = audioState();
    const next = cur.status === "available"
      ? audioCtrl.disable()
      : (cur.status === "paused_awaiting_gesture" ? audioCtrl.resumeWithGesture() : audioCtrl.enableWithGesture());
    setAudioState(next);
  };
  createEffect(() => {
    const cues = resolvePhase4DiscreteCueSignals(props.core?.state);
    if (cues.s03Key) audioCtrl.playDiscreteCue("S03", cues.s03Key);
    if (cues.s04Key) audioCtrl.playDiscreteCue("S04", cues.s04Key);
    if (cues.s05Key) audioCtrl.playDiscreteCue("S05", cues.s05Key);
  });
  const hasLockedInd = () => {
    const v = vis();
    return !(v.refineLegacy && v.powerSale && v.powerSurvival && v.scheduleRecipe && v.transferMaterial && v.fragmentRefill && v.productValidation);
  };
  const hasLockedStr = () => {
    const v = vis();
    return !(v.marketDecision && v.warDeclaration && v.governanceVote);
  };
  const sharedReadonlyCopy = () => tr(
    locale(),
    "以下试算器均为已签名只读预估，不会提交动作、扣除资源或生成回执。",
    "All calculators below return signed read-only quotes; they never submit actions, spend resources, or create receipts.",
  );
  return (
    <>
      <div class="toolbar" data-testid="phase4-progressive-disclosure-bar">
        <span class="badge" data-testid="gameplay-progression-tier-badge">{`Tier ${tier()}`}</span>
        <button type="button" class={expertAudit() ? "badge badge--accent" : "badge"} aria-pressed={expertAudit() ? "true" : "false"} data-testid="phase4-expert-audit-toggle" onClick={toggleExpert}>
          {tr(locale(), "专家全量视图", "Expert / Full Audit")}
        </button>
        <button type="button" class={audioState().status === "available" ? "badge badge--good" : "badge"} aria-pressed={audioState().cuesOptIn ? "true" : "false"} data-testid="phase4-sound-cues-toggle" onClick={toggleAudio}>
          {audioState().status === "available"
            ? tr(locale(), `微音效 ${audioState().volumePct}%`, `Sound cues ${audioState().volumePct}%`)
            : (audioState().status === "paused_awaiting_gesture" ? tr(locale(), "点击恢复微音效", "Tap to resume sound cues") : tr(locale(), "开启离散微音效", "Enable discrete sound cues"))}
        </button>
      </div>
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
          <div class="feedback-detail" data-testid="gameplay-industrial-readonly-banner">{sharedReadonlyCopy()}</div>
          <Show when={vis().refineLegacy}><RefineQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().powerSale}><PowerSaleQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().powerSurvival}><PowerSurvivalQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().scheduleRecipe}><ScheduleRecipeQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().transferMaterial}><TransferMaterialQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().fragmentRefill}><FragmentRefillPreviewGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().productValidation}><ProductValidationQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={hasLockedInd()}>
            <details class="diagnostic" data-testid="gameplay-industrial-tier-locked-drawer">
              <summary>{tr(locale(), "后续里程碑与旧版诊断试算器", "Later-tier & diagnostic quote calculators")}</summary>
              <div class="stack flow-top">
                <Show when={!vis().refineLegacy}><RefineQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().powerSale}><PowerSaleQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().powerSurvival}><PowerSurvivalQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().scheduleRecipe}><ScheduleRecipeQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().transferMaterial}><TransferMaterialQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().fragmentRefill}><FragmentRefillPreviewGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().productValidation}><ProductValidationQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
              </div>
            </details>
          </Show>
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
          <div class="feedback-detail" data-testid="gameplay-strategic-readonly-banner">{sharedReadonlyCopy()}</div>
          <Show when={vis().marketDecision}><MarketQuoteDecisionGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().warDeclaration}><WarDeclarationQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={vis().governanceVote}><GovernanceVoteQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
          <Show when={hasLockedStr()}>
            <details class="diagnostic" data-testid="gameplay-strategic-tier-locked-drawer">
              <summary>{tr(locale(), "后续里程碑与暂缓战略试算器", "Later-tier & deferred strategic calculators")}</summary>
              <div class="stack flow-top">
                <Show when={!vis().marketDecision}><MarketQuoteDecisionGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().warDeclaration}><WarDeclarationQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
                <Show when={!vis().governanceVote}><GovernanceVoteQuoteGameplayPanel core={props.core} locale={locale()} tr={tr} /></Show>
              </div>
            </details>
          </Show>
        </div>
      </details>
    </>
  );
}
