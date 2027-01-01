import { createEffect, createSignal, createUniqueId, Show } from "solid-js";
import {
 readFirstSessionSmelterFocusSource,
 resolveFirstSessionSmelterFocusModel,
} from "./first_session_smelter_focus.js";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
import { ensureModelConnectionStyles } from "./model_connection_styles.js";

export function FirstSessionSmelterFocusCard(props) {
 ensureModelConnectionStyles();
 const uid = createUniqueId();
 const consentHintId = `smelter-focus-consent-hint-${uid}`;
 const [nextConsent, setNextConsent] = createSignal(false);
 const [stoppedHere, setStoppedHere] = createSignal(false);
 const rawLocale = () => (typeof props.locale === "function" ? props.locale() : props.locale || "en");
 const isZh = () => String(rawLocale() || "").toLowerCase().startsWith("zh");
 const tr = (zh, en) => (isZh() ? zh : en);
 const activeSource = () => (typeof props.source === "function"
  ? props.source()
  : (props.source ?? readFirstSessionSmelterFocusSource()));
 const isBusy = () => Boolean(activeSource()?.busy);
 const moduleEntity = () => (typeof props.module === "function" ? props.module() : props.module);
 const projectedProfile = () => (typeof props.projectedProfile === "function" ? props.projectedProfile() : props.projectedProfile);
 const model = () => resolveFirstSessionSmelterFocusModel({
  moduleEntity: moduleEntity(),
  source: activeSource(),
  projectedProfile: projectedProfile() || null,
 });

 createEffect(() => {
  const quoteId = model()?.quoteEstimate?.contextOperationId || "";
  void quoteId;
  setNextConsent(false);
 });

 let lastScopeKey = "";
 createEffect(() => {
  const scopeKey = `${model()?.factoryId || ""}:${JSON.stringify(activeSource()?.state?.fence || null)}`;
  if (scopeKey !== lastScopeKey) {
   lastScopeKey = scopeKey;
   setStoppedHere(false);
  }
 });

 const materialLabel = (kind) => ({
  iron_ore: tr("铁矿", "Iron ore"),
  carbon_fuel: tr("碳燃料", "Carbon fuel"),
  iron_ingot: tr("铁锭", "Iron ingot"),
  slag: tr("炉渣", "Slag"),
  structural_frame: tr("结构框架", "Structural frame"),
  heat_coil: tr("加热线圈", "Heating coil"),
  refractory_brick: tr("耐火砖", "Refractory brick"),
  maintenance_part: tr("维护零件", "Maintenance part"),
 }[kind] || kind);

 const formatStacks = (items) => {
  const list = Array.isArray(items)
   ? items
   : Object.entries(items || {}).filter(([, amount]) => Number(amount) > 0).map(([kind, amount]) => ({ kind, amount }));
  return list.map((item) => `${materialLabel(item.kind)} × ${item.amount}`).join(" · ") || "—";
 };

 const recipeLabel = (recipeId) => (recipeId === "recipe.smelter.iron_ingot"
  ? tr("铁锭冶炼（1 批）", "Iron-ingot smelting (1 batch)")
  : `${recipeId || "—"} (${tr("1 批", "1 batch")})`);

 const phaseBadgeText = (phase) => {
  switch (phase) {
   case "quoted": return tr("正式报价待确认", "Authenticated quote staged");
   case "checking": return tr("条件核对占用中", "Condition check active");
   case "admitted": return tr("世界已受理 · 待结算", "Admitted · awaiting settlement");
   case "unknown": return tr("原件结果未知 · 只读核对", "Outcome unknown · lookup only");
   case "rejected": return tr("请求未通过 / 已过期", "Rejected or expired");
   case "settled": return tr("首批已实际结算 · 单批已停手", "First batch settled · stopped");
   default: return tr("待发起首批生产", "Awaiting first batch");
  }
 };

 const adoptionHeadline = (info) => {
  const rec = info.delegationRecord;
  const target = `${recipeLabel(info.recipeId)} · ${tr("冶炼厂", "Smelter")} ${info.factoryId}`;
  if (info.phase === "awaiting_batch") {
   return tr(
    `尚未提交排产（目标：${target}）。`,
    `No production request submitted yet (${target}).`,
   );
  }
  if (info.phase === "quoted") {
   return tr(
    `已暂存单批正式报价（尚未提交动作原件）：${target}`,
    `Authenticated 1-batch quote staged in this browser (no action original submitted yet): ${target}`,
   );
  }
  if (info.phase === "checking") {
   return tr(
    `条件核对占用中（尚未提交排产动作）：${target}`,
    `Condition check open on this smelter (no production action submitted yet): ${target}`,
   );
  }
  if (info.phase === "rejected" && !rec.hasActionOriginal) {
   return tr(
    `报价或条件核对未通过（未生成排产动作提交）：${target}`,
    `Quote or condition check did not pass (no production action was submitted): ${target}`,
   );
  }
  const actorText = rec.actorMode === "agent"
   ? tr("Agent 单批有界委托已采用", "Adopted by 1-batch Agent delegation")
   : rec.actorMode === "player"
    ? tr("玩家手动单批请求已采用", "Adopted by 1-batch player submission")
    : tr("基于世界记录核实（本机未留存提交端模式）", "Verified from world record (local submitter mode unrecorded)");
  return `${actorText}：${target}`;
 };

 const adoptionAuditRecordLine = (info) => {
  const rec = info.delegationRecord;
  if (!rec.operationId) return "";
  const isCheckOnly = info.phase === "quoted" || info.phase === "checking" || (info.phase === "rejected" && !rec.hasActionOriginal);
  return isCheckOnly
   ? `${tr("核对编号", "Check ID")} ${rec.operationId}`
   : `${tr("原件", "Original")} ${rec.operationId}`;
 };

 const worldStatusSummary = (info) => {
  const rec = info.delegationRecord;
  switch (info.phase) {
   case "unknown":
    return tr(
     "原请求结果待确认：暂扣产出且禁止重发，请先只读回读。",
     "Outcome unverified: output withheld and resubmission is blocked while unknown.",
    );
   case "quoted":
    return tr(
     "单批签名报价已暂存（未提交）；下方产出仅为预估。",
     "1-batch quote staged (unsubmitted); outputs below are estimates, not settled output.",
    );
   case "checking":
    return info.conditionCheck?.expired
     ? tr(
      "已过期的条件核对仍占用决策槽位，请先结束再重新核价。",
      "An expired condition check still holds this smelter's decision slot; end it before re-quoting.",
     )
     : tr(
      "打开的条件核对正占用决策槽位，尚未提交排产。",
      "An open condition check holds this smelter's decision slot; no job submitted.",
     );
   case "rejected":
    if (info.rejectionState?.quoteOnly) {
     return info.rejectionState.windowActive
      ? tr(
       "报价或条件核对未通过（原窗口仍有效，未提交排产动作）。",
       "The quote or condition check did not pass (check window active; no production action submitted).",
      )
      : tr(
       "报价或条件核对未通过（未提交排产动作），不会自动重发。",
       "The quote or condition check did not pass (no production action submitted); no auto-retry.",
      );
    }
    return info.rejectionState?.windowActive
     ? tr(
      "排产请求已被明确拒绝或过期（原核对窗口仍有效，单批许可不重置）。",
      "The submitted request was explicitly rejected or expired (check window active; 1-batch permit not reset).",
     )
     : tr(
      "排产请求已被明确拒绝或已过期，不会自动重发。",
      "The submitted request was explicitly rejected or expired; no auto-retry.",
     );
   case "admitted": {
    const jobPart = rec.pendingJobId !== null
     ? `${tr("世界作业", "World job")} #${rec.pendingJobId}`
     : tr("世界已受理排产请求", "Production request admitted by world");
    const readyPart = rec.pendingReadyAtTick !== null
     ? ` · ${tr("预计结算步", "Ready tick")} ${rec.pendingReadyAtTick}`
     : ` · ${tr("结算步待公布", "Settlement tick pending")}`;
    return `${jobPart}${readyPart}。${tr("作业受理不等于产品已结算。", "Job admission is not product settlement.")}`;
   }
   case "settled": {
    const sr = info.settledReceipt;
    const tickPart = sr?.settledAt !== null && sr?.settledAt !== undefined
     ? `${tr("结算步", "Settled tick")} ${sr.settledAt}`
     : tr("结算步未单列", "Settled tick unpublished");
    return `${tr("世界作业", "World job")} #${sr?.jobId} · ${tickPart} · ${tr("实际产出", "Actual output")} ${formatStacks(sr?.produce)}${sr?.byproducts?.length ? ` · ${tr("实际副产物", "Actual byproducts")} ${formatStacks(sr.byproducts)}` : ""}`;
   }
   default:
    return info.pendingBuild
     ? tr("冶炼厂建造已受理，待结算。", "Smelter construction admitted; awaiting settlement.")
     : !info.factoryBuilt
      ? tr("场地已领取，冶炼厂待建。", "Site claimed; smelter not built yet.")
      : tr("冶炼厂已就位，待确认首笔单批排产。", "Smelter ready for first 1-batch confirmation.");
  }
 };

 const nextStockCopy = (info) => {
  const c = info.continuation;
  if (!info.factoryBuilt) {
   return tr("冶炼厂建成后开放厂内库存核对。", "Factory stock check opens after smelter construction.");
  }
  if (!c.quotaKnown) {
   return `${tr("厂内库存", "Factory stock")}: ${formatStacks(info.inputMaterials)} · ${tr("电力", "Electricity")}: ${info.electricity ?? "—"}`;
  }
  if (c.stockSufficient) {
   return tr(
    `库存够下一批：${formatStacks(info.inputMaterials)} · 电力 ${info.electricity}`,
    `Stock sufficient for next batch: ${formatStacks(info.inputMaterials)} · electricity ${info.electricity}`,
   );
  }
  const parts = [];
  if (c.missingInputs.length > 0) {
   const detail = c.missingInputs
    .map((m) => `${materialLabel(m.kind)} ${tr("缺", "short")} ${m.deficit}${m.heldByAgent > 0 ? ` (${tr("个人持有", "held by Agent")} ${m.heldByAgent})` : ""}`)
    .join(" · ");
   parts.push(`${tr("厂内库存不足下一批", "Factory stock insufficient for next batch")}: ${detail}`);
  }
  if (!c.electricitySufficient) {
   parts.push(
    c.electricityKnown
     ? `${tr("电力不足下一批", "Electricity insufficient for next batch")} (${info.electricity}/${c.requiredPower})`
     : tr("当前电力余额尚未核实", "Current electricity balance unverified"),
   );
  }
  return parts.join("；");
 };

 const continuationPermissionCopy = (info) => {
  const c = info.continuation;
  const auth = c.scheduleAuthority;
  const authNote = auth.state === "active"
   ? `${tr("排产余量", "Schedule allowance")} ${auth.remainingUnits}/${auth.limitUnits}`
   : auth.state === "revoke_required"
    ? `${tr("排产余量不足", "Allowance exhausted")} (${auth.remainingUnits}/${auth.limitUnits})`
    : tr("未授予排产权限", "Schedule authority not granted");

  if (c.stopReason === "delegation_one_batch_completed") {
   return info.delegationRecord.actorMode === "agent"
    ? tr(
     `当前未获准继续：单批委托已自然停手（${authNote}），不会发生第二次模型扣费。`,
     `Not currently permitted to continue: 1-batch delegation stopped naturally (${authNote}); no second model charge.`,
    )
    : tr(
     `当前未获准继续：单批排产已自然停手（${authNote}），不会自动续产。`,
     `Not currently permitted to continue: 1-batch production run settled and stopped naturally (${authNote}).`,
    );
  }
  if (c.stopReason === "unknown_original_locked") {
   return tr(
    "当前未获准继续：原请求结果未知，新确认已锁定。",
    "Not currently permitted to continue: original outcome unknown; new confirmations locked.",
   );
  }
  if (c.stopReason === "awaiting_world_settlement") {
   return tr(
    "当前未获准继续：本批待世界结算，单批许可不叠加。",
    "Not currently permitted to continue: batch awaiting settlement; 1-batch permit never queues a second.",
   );
  }
  return tr(
   `当前未获准继续：无新单批确认（${authNote}），不会后台续跑。`,
   `Not currently permitted to continue: no new 1-batch confirmation (${authNote}).`,
  );
 };

 return (
  <Show when={model()}>
   {(info) => (
    <section
     class="smelter-delegation-focus"
     data-testid="first-session-smelter-focus-card"
     data-smelter-focus-phase={info().phase}
     aria-label={tr("首座冶炼厂委托执行与停手状态", "First smelter delegation execution and stop status")}
    >
     <div class="smelter-delegation-focus__header">
      <strong>{tr("首局单批委托与本厂真实结算", "First-session 1-batch delegation & smelter settlement")}</strong>
      <span
       class="smelter-delegation-focus__badge"
       data-testid="smelter-focus-phase-badge"
       data-phase={info().phase}
      >
       {phaseBadgeText(info().phase)}
      </span>
     </div>

     <div class="smelter-delegation-focus__grid">
      <div class="smelter-delegation-focus__cell" data-testid="smelter-focus-adoption">
       <strong>{tr("采用与原请求", "Adopted & original")}:</strong>{" "}
       {adoptionHeadline(info())}
       <Show when={info().delegationRecord.operationId || info().delegationRecord.modelNote}>
        <details class="diagnostic" data-testid="smelter-focus-audit-details">
         <summary>{tr("原件编号与备注", "Original ID & note")}</summary>
         <Show when={adoptionAuditRecordLine(info())}>
          <div>{adoptionAuditRecordLine(info())}</div>
         </Show>
         <Show when={info().delegationRecord.modelNote}>
          <div>
           {tr("Agent 备注（仅作建议）", "Agent note (advice only)")}: {info().delegationRecord.modelNote}
          </div>
         </Show>
        </details>
       </Show>
      </div>

      <div class="smelter-delegation-focus__cell" data-testid="smelter-focus-world-status">
       <strong>{tr("世界受理与结算", "Admission & settlement")}:</strong>{" "}
       {worldStatusSummary(info())}
      </div>

      <div
       class="smelter-delegation-focus__cell"
       data-testid="smelter-focus-next-stock"
       data-stock-sufficient={info().continuation.stockSufficient ? "true" : "false"}
      >
       <strong>{tr("下一批物料与电力", "Next-batch stock & power")}:</strong>{" "}
       {nextStockCopy(info())}
      </div>

      <div
       class="smelter-delegation-focus__cell"
       data-testid="smelter-focus-continuation-permission"
       data-continuation-permitted={info().continuation.continuationPermitted ? "true" : "false"}
      >
       <strong>{tr("继续权限与停手", "Continuation & stop")}:</strong>{" "}
       {continuationPermissionCopy(info())}
      </div>
     </div>

     <Show when={info().quoteEstimate}>
      {(quote) => (
       <div class="smelter-delegation-focus__cell" data-testid="smelter-focus-quote-estimate">
        <strong>{tr("暂存报价（预估，非实际产出）", "Staged quote (estimate, not settled output)")}:</strong>{" "}
        {tr("投入上限", "Input limit")} {formatStacks(quote().maxConsume)} · {tr("电力上限", "Electricity limit")} {quote().maxElectricity ?? "—"}
        <Show when={quote().estimatedProduce}>
         {" · "}{tr("预计产出", "Estimated output")} {formatStacks(quote().estimatedProduce)}
        </Show>
        <Show when={quote().estimatedByproducts?.length}>
         {" · "}{tr("预计副产物", "Estimated byproducts")} {formatStacks(quote().estimatedByproducts)}
        </Show>
       </div>
      )}
     </Show>

     <Show when={info().outcomeProfile}>
      <div data-testid="smelter-focus-reused-outcome-card">
       <IndustrialStarterOutcomeCard
        profile={info().outcomeProfile}
        locale={() => (isZh() ? "zh" : "en")}
        onLearnDelegation={props.onLearnDelegation}
       />
      </div>
     </Show>

     <Show when={stoppedHere() && info().settledReceipt && (info().phase === "settled" || info().phase === "checking")}>
      <p data-testid="smelter-focus-natural-stop-note">
       {info().phase === "checking"
        ? tr(
         "已在此自然停手：首产物保留在账本中，无额外费用（可结束下方打开的条件核对）。",
         "Stopped here safely: settled output remains in the ledger with zero extra charges (end open check below when ready).",
        )
        : tr(
         "已在此自然停手：首产物保留在世界账本中，无额外排产或模型费用。",
         "Stopped here safely: settled first output remains in the world ledger with zero extra charges.",
        )}
      </p>
     </Show>

     <Show when={isBusy()}>
      <div class="feedback-detail" role="status" data-testid="smelter-focus-busy-status">
       {tr("正在等待世界核对结果…", "Waiting for world response…")}
      </div>
     </Show>

     <Show when={info().continuation.canConfirmNextQuote}>
      <div class="stack" data-testid="smelter-focus-next-confirm-box">
       <label class="smelter-delegation-focus__check">
        <input
         type="checkbox"
         checked={nextConsent()}
         disabled={isBusy()}
         onChange={(event) => setNextConsent(event.currentTarget.checked)}
        />
        <span id={consentHintId}>{tr("确认下一批投入与电力上限，由我手动提交（不调用模型）", "Confirm next-batch input & power limits and submit directly (no model call)")}</span>
       </label>
       <div class="smelter-delegation-focus__actions">
        <button
         type="button"
         data-testid="smelter-focus-submit-next-batch"
         aria-busy={isBusy() ? "true" : undefined}
         aria-describedby={!nextConsent() ? consentHintId : undefined}
         disabled={!nextConsent() || isBusy()}
         onClick={() => {
          setStoppedHere(false);
          setNextConsent(false);
          activeSource()?.confirmStagedNextBatchDirect?.();
         }}
        >
         {tr("由我确认并提交下一批", "Confirm and submit next batch myself")}
        </button>
        <button
         type="button"
         data-testid="smelter-focus-stop-from-quote"
         aria-busy={isBusy() ? "true" : undefined}
         disabled={isBusy()}
         onClick={() => {
          setNextConsent(false);
          setStoppedHere(true);
          activeSource()?.dismissStagedNextBatchLocally?.();
         }}
        >
         {tr("暂不继续，保留当前成果停手", "Do not continue; stop with current outcome")}
        </button>
       </div>
      </div>
     </Show>

     <div class="smelter-delegation-focus__actions">
      <Show when={typeof activeSource()?.refreshReadOnly === "function"}>
       <button
        type="button"
        data-testid="smelter-focus-readonly-refresh"
        aria-busy={isBusy() ? "true" : undefined}
        disabled={isBusy() || !activeSource()?.canRefreshReadOnly}
        onClick={() => activeSource()?.refreshReadOnly?.()}
       >
        {tr("只读回读原请求与结果", "Read back original request and result")}
       </button>
      </Show>

      <Show when={info().continuation.canEndConditionCheck}>
       <button
        type="button"
        data-testid="smelter-focus-end-check"
        aria-busy={isBusy() ? "true" : undefined}
        disabled={isBusy()}
        onClick={() => activeSource()?.endConditionCheck?.(info().conditionCheck)}
       >
        {tr("结束这次条件核对", "End this condition check")}
       </button>
      </Show>

      <Show when={info().continuation.canRequestNextQuote}>
       <button
        type="button"
        data-testid="smelter-focus-request-next-quote"
        aria-busy={isBusy() ? "true" : undefined}
        disabled={isBusy()}
        onClick={() => {
         setStoppedHere(false);
         activeSource()?.requestNextBatchQuote?.();
        }}
       >
        {tr("核对下一批正式报价（不调用模型）", "Review next-batch quote (no model call)")}
       </button>
      </Show>

      <Show when={info().settledReceipt && info().phase === "settled" && !stoppedHere()}>
       <button
        type="button"
        data-testid="smelter-focus-natural-stop"
        onClick={() => {
         setStoppedHere(true);
         activeSource()?.dismissStagedNextBatchLocally?.();
        }}
       >
        {tr("保留当前成果，在此停手", "Keep current outcome and stop here")}
       </button>
      </Show>
     </div>
    </section>
   )}
  </Show>
 );
}
