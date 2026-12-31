import { createEffect, createSignal, Show } from "solid-js";
import {
 readFirstSessionSmelterFocusSource,
 resolveFirstSessionSmelterFocusModel,
} from "./first_session_smelter_focus.js";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
import { ensureModelConnectionStyles } from "./model_connection_styles.js";

export function FirstSessionSmelterFocusCard(props) {
 ensureModelConnectionStyles();
 const [nextConsent, setNextConsent] = createSignal(false);
 const [stoppedHere, setStoppedHere] = createSignal(false);
 const rawLocale = () => (typeof props.locale === "function" ? props.locale() : props.locale || "en");
 const isZh = () => String(rawLocale() || "").toLowerCase().startsWith("zh");
 const tr = (zh, en) => (isZh() ? zh : en);
 const activeSource = () => (typeof props.source === "function"
  ? props.source()
  : (props.source ?? readFirstSessionSmelterFocusSource()));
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

 const adoptionSummary = (info) => {
  const rec = info.delegationRecord;
  const target = `${recipeLabel(info.recipeId)} · ${tr("冶炼厂", "Smelter")} ${info.factoryId}`;
  const opSuffix = rec.operationId ? ` · ${tr("核对编号", "Check ID")} ${rec.operationId}` : "";
  if (info.phase === "awaiting_batch") {
   return tr(
    `当前尚未在这座冶炼厂提交生产请求（预定配方：${target}）。`,
    `No production request has been submitted on this smelter yet (target: ${target}).`,
   );
  }
  if (info.phase === "quoted") {
   return tr(
    `已获取本厂单批正式报价（尚未提交动作原件）：${target}${opSuffix}`,
    `Authenticated 1-batch quote staged in this browser (no action original submitted yet): ${target}${opSuffix}`,
   );
  }
  if (info.phase === "checking") {
   return tr(
    `本厂条件核对占用中（尚未提交排产动作原件）：${target}${opSuffix}`,
    `Condition check open on this smelter (no production action submitted yet): ${target}${opSuffix}`,
   );
  }
  if (info.phase === "rejected" && !rec.hasActionOriginal) {
   return tr(
    `报价或条件核对未通过（未生成排产动作提交）：${target}${opSuffix}`,
    `Quote or condition check did not pass (no production action was submitted): ${target}${opSuffix}`,
   );
  }
  const actorText = rec.actorMode === "agent"
   ? tr("Agent 单批有界委托已采用", "Adopted by 1-batch Agent delegation")
   : rec.actorMode === "player"
    ? tr("玩家手动单批请求已采用", "Adopted by 1-batch player submission")
    : tr("基于世界记录核实（本机未留存提交端模式）", "Verified from world record (local submitter mode unrecorded)");
  const origSuffix = rec.operationId ? ` · ${tr("原件", "Original")} ${rec.operationId}` : "";
  return `${actorText}：${target}${origSuffix}`;
 };

 const worldStatusSummary = (info) => {
  const rec = info.delegationRecord;
  switch (info.phase) {
   case "unknown":
    return tr(
     "原请求终局尚未确认。结果未知时不显示实际产出，也不提供重发；请使用下方只读回读核对原件与世界记录。",
     "Original request outcome is still unverified. Actual output is withheld and resubmission is blocked while unknown; use read-only refresh below.",
    );
   case "quoted":
    return tr(
     "已取得本厂 1 批正式签名报价，尚未向世界提交排产；下方所列产出与副产物仅为报价预估，非实际产出。",
     "An authenticated 1-batch quote is staged and not submitted yet; outputs and byproducts listed for the quote are estimates, not settled output.",
    );
   case "checking":
    return info.conditionCheck?.expired
     ? tr(
      "本厂存在一份已过期的条件核对占用决策槽位；需先明确结束该次条件核对后才能重新核价，期间无新产出结算。",
      "An expired condition check still holds this smelter's decision slot; explicitly end it before re-quoting. No new output is settled.",
     )
     : tr(
      "本厂当前有一份打开的条件核对占用决策槽位，尚未提交排产作业。",
      "An open condition check currently holds this smelter's decision slot; no production job has been submitted.",
     );
   case "rejected":
    if (info.rejectionState?.quoteOnly) {
     return info.rejectionState.windowActive
      ? tr(
       "报价或条件核对未能通过，原核对窗口仍在有效期内；尚未向世界提交排产动作，也未产生实际产出。",
       "The quote or condition check did not pass while its original check window remains active; no production action was submitted and no output settled.",
      )
      : tr(
       "报价或条件核对未能通过（未提交排产动作）；未产生新的实际产出，Agent 不会自行重发或补产。",
       "The quote or condition check did not pass (no production action submitted); no new output settled and the Agent will not retry or backfill production.",
      );
    }
    return info.rejectionState?.windowActive
     ? tr(
      "排产请求已被明确拒绝或过期，原条件核对期限尚未结束；未产生实际产出，Agent 的单批许可也不会自动重置或补产。",
      "The submitted request was explicitly rejected or expired while its original check window remains active; no output settled and the 1-batch permit was not reset.",
     )
     : tr(
      "排产请求已被明确拒绝或已过期；未产生新的实际产出，Agent 不会自行重发或补产。",
      "The submitted request was explicitly rejected or expired; no new output settled and the Agent will not retry or backfill production.",
     );
   case "admitted": {
    const jobPart = rec.pendingJobId !== null
     ? `${tr("世界作业", "World job")} #${rec.pendingJobId}`
     : tr("世界已受理排产请求", "Production request admitted by world");
    const readyPart = rec.pendingReadyAtTick !== null
     ? ` · ${tr("预计结算步", "Scheduled ready tick")} ${rec.pendingReadyAtTick}`
     : ` · ${tr("结算步待世界推进公布", "Settlement tick pending world execution")}`;
    return `${jobPart}${readyPart}。${tr("作业受理不代表产品已结算；实际铁锭与炉渣仅在世界结算完成后显示。", "Job admission is not product settlement; actual ingots and slag appear only after world settlement.")}`;
   }
   case "settled": {
    const sr = info.settledReceipt;
    const tickPart = sr?.settledAt !== null && sr?.settledAt !== undefined
     ? `${tr("结算步", "Settled tick")} ${sr.settledAt}`
     : tr("结算步未在回执单列", "Settled tick unpublished in receipt");
    return `${tr("世界作业", "World job")} #${sr?.jobId} · ${tickPart} · ${tr("实际产出", "Actual output")} ${formatStacks(sr?.produce)}${sr?.byproducts?.length ? ` · ${tr("实际副产物", "Actual byproducts")} ${formatStacks(sr.byproducts)}` : ""}`;
   }
   default:
    return info.pendingBuild
     ? tr("冶炼厂建造已受理，等待世界建成结算。", "Smelter construction admitted and awaiting world settlement.")
     : !info.factoryBuilt
      ? tr("场地已领取，冶炼厂尚未建成。", "Site claimed; smelter is not built yet.")
      : tr("冶炼厂已就位，待核对并确认首笔单批排产。", "Smelter is built and awaiting the first 1-batch production confirmation.");
  }
 };

 const nextStockCopy = (info) => {
  const c = info.continuation;
  if (!info.factoryBuilt) {
   return tr("下一批库存核对：冶炼厂建成后开放厂内输入仓核对。", "Next-batch stock: factory input stock opens after smelter construction settles.");
  }
  if (!c.quotaKnown) {
   return `${tr("当前厂内库存", "Current factory stock")}: ${formatStacks(info.inputMaterials)} · ${tr("当前电力", "Current electricity")}: ${info.electricity ?? "—"}（${tr("获取单批报价后核定精确下一批定额", "fetch a 1-batch quote to verify exact per-batch quota")}）`;
  }
  if (c.stockSufficient) {
   return tr(
    `库存够下一批：厂内可用材料（${formatStacks(info.inputMaterials)}）与当前电力（${info.electricity}）满足下一批 1 批定额。`,
    `Stock sufficient for next batch: factory input stock (${formatStacks(info.inputMaterials)}) and electricity (${info.electricity}) cover 1 more batch.`,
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
   ? `${tr("世界排产授权余量", "World schedule allowance")} ${auth.remainingUnits}/${auth.limitUnits}`
   : auth.state === "revoke_required"
    ? `${tr("世界排产授权余量不足", "World schedule allowance exhausted")} (${auth.remainingUnits}/${auth.limitUnits})`
    : tr("尚未授予本厂排产权限", "Smelter schedule authority not granted");

  if (c.stopReason === "delegation_one_batch_completed") {
   return info.delegationRecord.actorMode === "agent"
    ? tr(
     `当前未获准继续：首笔单批委托已完成并自然停手（${authNote}）。未明确确认新批次前，不会发生第二次模型扣费或自动排产。`,
     `Not currently permitted to continue: the 1-batch delegation completed and stopped naturally (${authNote}). No second model charge or schedule occurs without a new confirmation.`,
    )
    : tr(
     `当前未获准继续：首笔单批排产已结算并自然停手（${authNote}）。未明确确认新批次前，不会自动续产或调用模型。`,
     `Not currently permitted to continue: the 1-batch production run settled and stopped naturally (${authNote}). No automatic continuation or model call occurs without a new confirmation.`,
    );
  }
  if (c.stopReason === "unknown_original_locked") {
   return tr(
    "当前未获准继续：存在结果未知的原操作请求，核清终局前锁定新排产确认。",
    "Not currently permitted to continue: an original request outcome is unknown, so new confirmations stay locked until verified.",
   );
  }
  if (c.stopReason === "awaiting_world_settlement") {
   return tr(
    "当前未获准继续：本批作业尚在等待世界结算，单批许可已消耗且不会叠加第二批。",
    "Not currently permitted to continue: the current batch is awaiting world settlement; the 1-batch permit is spent and never queues a second batch.",
   );
  }
  return tr(
   `当前未获准继续：未获新的单批确认（${authNote}）；Agent 不会在后台续跑或再次扣费。`,
   `Not currently permitted to continue: no new 1-batch confirmation is active (${authNote}); the Agent will not continue or charge in the background.`,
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
       <strong>{tr("本次采用与原请求", "Adopted action & original")}:</strong>{" "}
       {adoptionSummary(info())}
       <Show when={info().delegationRecord.modelNote}>
        <br />
        <span>
         {tr("Agent 备注（仅作建议，以世界结算为准）", "Agent note (advice only; world settlement is authoritative)")}:{" "}
         {info().delegationRecord.modelNote}
        </span>
       </Show>
      </div>

      <div class="smelter-delegation-focus__cell" data-testid="smelter-focus-world-status">
       <strong>{tr("世界受理与结算进度", "World admission & settlement")}:</strong>{" "}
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
       <strong>{tr("继续权限与停手边界", "Continuation & stop status")}:</strong>{" "}
       {continuationPermissionCopy(info())}
      </div>
     </div>

     <Show when={info().quoteEstimate}>
      {(quote) => (
       <div class="smelter-delegation-focus__cell" data-testid="smelter-focus-quote-estimate">
        <strong>{tr("当前正式报价（预估，非实际已结算产出）", "Staged authenticated quote (estimate, not settled output)")}:</strong>{" "}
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
         "已在此自然停手：未提交下一批排产，首产物结果保留在世界账本中，无额外排产或模型费用（如需释放当前打开的条件核对槽位，可点击下方「结束这次条件核对」）。",
         "Stopped here safely without submitting a next batch: your settled output remains in the world ledger with zero extra scheduling or model charges (end the open condition check below when ready).",
        )
        : tr(
         "已在此自然停手：当前首产物结果保留在世界账本中，不会触发任何额外排产或模型费用。",
         "Stopped here safely: your settled first output remains in the world ledger with zero extra scheduling or model charges.",
        )}
      </p>
     </Show>

     <Show when={info().continuation.canConfirmNextQuote}>
      <div class="stack" data-testid="smelter-focus-next-confirm-box">
       <label class="smelter-delegation-focus__check">
        <input
         type="checkbox"
         checked={nextConsent()}
         disabled={Boolean(activeSource()?.busy)}
         onChange={(event) => setNextConsent(event.currentTarget.checked)}
        />
        <span>{tr("我已核对这份下一批报价的完整投入与电力上限，由我自己提交本批（不调用模型）", "I confirm this next-batch quote's full input and electricity limits and will submit it myself (no model call)")}</span>
       </label>
       <div class="smelter-delegation-focus__actions">
        <button
         type="button"
         data-testid="smelter-focus-submit-next-batch"
         disabled={!nextConsent() || Boolean(activeSource()?.busy)}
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
         disabled={Boolean(activeSource()?.busy)}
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
        disabled={Boolean(activeSource()?.busy) || !activeSource()?.canRefreshReadOnly}
        onClick={() => activeSource()?.refreshReadOnly?.()}
       >
        {tr("只读回读原请求与结果", "Read back original request and result")}
       </button>
      </Show>

      <Show when={info().continuation.canEndConditionCheck}>
       <button
        type="button"
        data-testid="smelter-focus-end-check"
        disabled={Boolean(activeSource()?.busy)}
        onClick={() => activeSource()?.endConditionCheck?.(info().conditionCheck)}
       >
        {tr("结束这次条件核对", "End this condition check")}
       </button>
      </Show>

      <Show when={info().continuation.canRequestNextQuote}>
       <button
        type="button"
        data-testid="smelter-focus-request-next-quote"
        disabled={Boolean(activeSource()?.busy)}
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
