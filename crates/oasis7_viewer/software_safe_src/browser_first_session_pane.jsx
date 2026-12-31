import { batch, createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import {
 firstSessionFacts,
 firstSessionGrantDraft,
 firstSessionSupplySummary,
 firstSessionWorkspaceState,
} from "./browser_first_session_facts.js";
import { createScopedEpochTracker } from "./domain_models/scoped_epoch_tracker.js";
import { directActionSelection } from "./browser_game_permit.js";
import { registerFirstSessionSmelterFocusSource } from "./first_session_smelter_focus.js";
import { ensureModelConnectionStyles } from "./model_connection_styles.js";

const joinIds = (...ids) => ids.filter(Boolean).join(" ") || undefined;

export function BrowserFirstSessionPane(props) {
 ensureModelConnectionStyles();
 const tr = (cn, en) => String(typeof props.locale === "function" ? props.locale() : props.locale || "en").startsWith("zh") ? cn : en;
 const driver = () => props.driver(), state = () => props.state();
 const [facts, setFacts] = createSignal(null), [busy, setBusy] = createSignal(false), [error, setError] = createSignal("");
 const [offerId, setOfferId] = createSignal(""), [slotId, setSlotId] = createSignal("");
 const [draft, setDraft] = createSignal(null), [consent, setConsent] = createSignal(false);
 const [delegateBatch, setDelegateBatch] = createSignal(false);
 const [preview, setPreview] = createSignal(null), [transferKind, setTransferKind] = createSignal(""), [amount, setAmount] = createSignal("1");
 const [choice, setChoice] = createSignal("");
 const epochTracker = createScopedEpochTracker();
 onCleanup(() => epochTracker.dispose());
 let installed, installedDriver, draftHeadingRef = null, previewHeadingRef = null;
 const fence = () => state()?.fence, agentId = () => fence()?.agent_id;
 const setupOnly = () => state()?.phase === "formal_bound";
 const disabled = () => busy() || !state()?.ready || ["running", "direct_running", "preparing"].includes(state()?.phase);
 const offers = () => Object.values(facts()?.starter.offers ?? {});
 const offer = () => facts()?.starter.offers?.[offerId()];
 const sortedSlots = (entry) => [...(entry?.available_slots ?? [])].sort((a, b) => String(a).localeCompare(String(b), undefined, { numeric: true }));
 const validSlots = (entry) => sortedSlots(entry).filter((id) => Boolean(entry?.offer?.slots?.[id]));
 const slot = () => validSlots(offer()).includes(slotId()) ? offer()?.offer.slots?.[slotId()] : undefined;
 const digest = (domain, value) => driver().operationId(domain, value);
 const materialName = (kind) => facts()?.state?.material_profiles?.[kind]?.display_name || ({ iron_ore: tr("铁矿", "Iron ore"), carbon_fuel: tr("碳燃料", "Carbon fuel"), iron_ingot: tr("铁锭", "Iron ingot"), slag: tr("炉渣", "Slag"), structural_frame: tr("结构框架", "Structural frame"), heat_coil: tr("加热线圈", "Heating coil"), refractory_brick: tr("耐火砖", "Refractory brick"), maintenance_part: tr("维护零件", "Maintenance part") })[kind] || kind;
 const readable = (materials) => (Array.isArray(materials) ? materials : Object.entries(materials || {}).map(([kind, amount]) => ({ kind, amount })))
  .map((item) => `${materialName(item.kind)} × ${item.amount}`).join(" · ") || "—";
 const readableKinds = (kinds) => (kinds || []).map((kind) => materialName(kind)).join(tr("、", ", ")) || "—";
 function guidance(code) {
  if (code === "ordinary_starter_supply_unavailable") return offers().length
   ? tr("当前公开方案的有限材料、电力或可用场地不足，暂时无法领取。请读取当前资源与作业，核对是否有其他可用方案；不保证后续补充供给。", "Finite materials, electricity or available sites are insufficient for the published starter. Read current resources and jobs to check for another available offer; later replenishment is not guaranteed.")
   : tr("这个世界尚未公布可领取的公共起步方案。请稍后读取当前资源与作业，查看是否已公布方案；当前不能领取。", "This world has not published a public starter offer. Read current resources and jobs later to check for a published offer; there is nothing to claim now.");
  if (code === "ordinary_starter_owner_already_claimed") return tr("本账号已经领取过起步方案。请读取当前资源与作业，核对已有领取记录与工厂；不能重复领取。", "This account has already claimed its starter. Read current resources and jobs to inspect the existing claim and factory; it cannot claim again.");
  if (["ordinary_starter_actor_blocked", "ordinary_starter_not_eligible", "ordinary_starter_supplier_cannot_claim"].includes(code)) return tr("当前账号或 Agent 不符合本世界的领取条件。请在上方核对玩家身份和当前任务，再刷新领取状态；重复提交不会取得资格。", "This account or Agent does not meet this world's claim conditions. Verify the player identity and current task above, then refresh claim status; repeated submissions do not establish eligibility.");
  if (["ordinary_starter_participant_required", "ordinary_starter_participant_missing", "ordinary_starter_owner_missing", "ordinary_starter_current_owner_mismatch", "task_fence_changed", "game_session_changed", "executor_not_bound", "task_unavailable", "task_scope_required", "executor_takeover_confirmation_required"].includes(code)) return tr("玩家身份、任务或执行权限尚未核实，或已经改变。请在上方核对登录、玩家身份和当前任务，确认新的权限后再继续；已有原件仍需保留并查询。", "The player identity, task or executor authority is unverified or has changed. Verify sign-in, player identity and the current task above, then explicitly confirm authority before continuing; retain and look up existing originals.");
  if (["ordinary_starter_world_binding_unavailable", "ordinary_starter_world_binding_mismatch", "ordinary_starter_offer_binding_changed"].includes(code)) return tr("当前起步方案与本世界的绑定尚未核实或已改变，不能领取。请在上方核对玩家身份和当前任务，再读取当前资源与作业。", "The starter's binding to this world is unverified or has changed, so it cannot be claimed. Verify player identity and the current task above, then read current resources and jobs.");
  if (["ordinary_starter_recipe_obligation_changed", "ordinary_starter_factory_profile_changed", "ordinary_starter_construction_power_changed", "ordinary_starter_recipe_unavailable"].includes(code)) return tr("起步方案的生产或建造条件已改变，当前方案不可用。请刷新公开供应并核对其他可用方案；没有可用方案时，需要世界发布更新。", "The starter's production or construction conditions changed, so this offer is unavailable. Refresh published offers and check other available options; if none are available, an updated world offer is needed.");
  if (["ordinary_starter_offer_missing", "ordinary_starter_offer_unavailable", "ordinary_starter_slot_missing", "ordinary_starter_slot_occupied", "ordinary_starter_slot_claimed", "ordinary_starter_factory_unavailable", "ordinary_starter_site_authority_changed"].includes(code)) return tr("所选起步方案或场地已不可用。请读取当前资源与作业，再选择仍可用的方案和场地；不要沿用旧选择提交。", "The selected starter offer or site is no longer available. Read current resources and jobs, then choose an available offer and site; do not submit the stale selection.");
  if (["operation_unknown", "operation_pending", "original_action_requires_recovery", "original_result_requires_recovery", "native_grant_not_committed", "native_grant_readback_required"].includes(code)) return tr("已有请求的结果或结束状态仍未确认。请保留原件，使用下方“只读核对原件”查询；结果未知时不要再次提交。已确认拒绝或过期的请求，按本页原期限提示处理。", "An existing request's result or closure is still unverified. Retain the original and use “Look up original operations” below; do not submit again while the result is unknown. For a confirmed rejection or expiry, follow this page's original-deadline guidance.");
  if (["device_model_unsupported", "device_model_not_ready", "device_model_unavailable", "device_model_failed", "device_context_limit"].includes(code)) return tr("设备模型不能完成本次任务。当前接入仅验英文模型输入输出；核对浏览器和模型能力，或明确选择手动/BYOK 后重新核对原件。不会自动回退。", "The on-device model could not complete this task. This adapter checks English model input/output only. Review browser/model support or explicitly choose manual/BYOK and inspect originals. No automatic fallback.");
  if (code === "recovery_required") return tr("先前操作尚未完成核对。请先在下方只读核对原件；若本页显示条件核对仍打开，按提示结束或等待原期限。结果未知时保留原件，不要重复提交。", "A previous operation still needs verification. Look up original operations below first. If this page shows an open condition check, follow its guidance to end it or wait for its original deadline. Retain unknown originals and do not resubmit them.");
  if (["context_expired", "quote_expired"].includes(code)) return tr("这次条件核对或报价已过期。若本页提供“结束这次条件核对”，先明确结束，再重新核对当前条件；已有原件时先只读查询，并按原期限提示处理。", "This condition check or quote has expired. If “End this condition check” is available here, explicitly end it before checking current conditions again. Look up existing originals first and follow the original-deadline guidance.");
  if (code === "context_not_expired") return tr("原条件核对尚在有效期内。若结束请求已被拒绝，请等待原期限后读取当前资源与作业，再明确重新核对；原件结果未知时只读查询。", "The original condition check is still valid. If its cleanup request was rejected, wait for the original deadline, read current resources and jobs, then explicitly check again. Unknown originals remain lookup-only.");
  if (["quote_rejected", "context_rejected"].includes(code)) return tr("当前条件未能通过核对，不能提交这份报价。请检查材料、电力和授权；若本页仍显示打开的条件核对，先明确结束，再重新核对当前条件。已有原件时先只读查询。", "Current conditions did not pass verification, so this quote cannot be submitted. Check materials, electricity and authority. If a condition check remains open here, explicitly end it before checking current conditions again. Look up existing originals first.");
  if (["action_permit_invalid", "action_permit_scope_mismatch", "action_permit_fence_conflict"].includes(code)) return tr("当前操作与已确认的对象、投入或权限不一致。请在上方核对当前任务和执行权限，再核对本次操作的完整投入并明确确认；旧原件保持原状。", "This operation does not match the confirmed object, inputs or authority. Verify the current task and executor authority above, then review and explicitly confirm this operation's full inputs; existing originals remain unchanged.");
  if (["agent_busy", "already_running"].includes(code)) return tr("同一 Agent 正在执行其他操作。请先等待该操作结束，或在发起它的页面停止，再只读核对原件。", "This Agent is already executing another operation. Wait for it to finish or stop it on the page that started it, then look up the original operations.");
  return tr("未能完成这次核对。请检查登录、连接和浏览器存储，在下方只读核对已有原件，再读取当前资源与作业；结果未知时不要重复提交。技术原因可在下方凭据详情中查看。", "This check could not be completed. Check sign-in, connectivity and browser storage, look up existing original operations below, then read current resources and jobs. Do not resubmit while a result is unknown; technical details are available below.");
 }
 async function refresh({ reconcileOriginals = false } = {}) {
  if (!state()?.ready && !setupOnly()) return;
  const current = driver(), isCurrent = epochTracker.capture();
  const observed = await current.firstSessionView(reconcileOriginals ? { reconcileOriginals: true } : undefined);
  if (current !== driver() || !isCurrent()) return;
  const value = firstSessionFacts(observed, agentId());
  batch(() => {
   setFacts(value);
   const entries = Object.entries(value.starter.offers || {});
   const viable = entries.find(([, entry]) => !entry?.blocker && validSlots(entry).length > 0);
   const currentOffer = offerId() ? value.starter.offers?.[offerId()] : null;
   const currentViable = Boolean(currentOffer && !currentOffer.blocker && validSlots(currentOffer).length > 0);
   if (!currentOffer || (!currentViable && viable)) {
    const id = (viable || entries[0])?.[0] || ""; setOfferId(id);
    setSlotId(validSlots(value.starter.offers?.[id])[0] || "");
   } else {
    const availableSlots = validSlots(currentOffer);
    if (!availableSlots.includes(slotId())) setSlotId(availableSlots[0] || "");
   }
   const nextSupply = firstSessionSupplySummary(value);
   if (!transferKind() || !nextSupply.heldStarterKinds.includes(transferKind())) {
    const suggested = nextSupply.suggestedTransferKind;
    setTransferKind(suggested);
    setAmount(suggested ? String(value.agentMaterials[suggested]) : "1");
   } else if (Number(amount()) > (value.agentMaterials[transferKind()] ?? 0)) {
    setAmount(String(value.agentMaterials[transferKind()]));
   }
  });
 }
 async function act(action, { reconcileOriginals = false } = {}) {
  if (busy()) return;
  const isCurrent = epochTracker.capture(); setBusy(true); setError(""); setConsent(false);
  try { await action(); }
  catch (failure) { if (isCurrent()) setError(failure?.code || "game_operation_failed"); }
  finally {
   if (isCurrent()) {
    try { await refresh({ reconcileOriginals }); }
    catch (failure) {
     if (isCurrent()) {
      if (setupOnly()) { setFacts(null); setDraft(null); }
      if (!error()) setError(failure?.code || "game_operation_failed");
     }
    }
    if (isCurrent()) setBusy(false);
   }
  }
 }
 createEffect(() => {
  const key = `${driver() ? "session" : "none"}:${JSON.stringify(fence() || null)}:${state()?.ready === true}:${setupOnly()}`;
  if (installed === key && installedDriver === driver()) return; installed = key; installedDriver = driver(); epochTracker.invalidate();
  setFacts(null); setDraft(null); setPreview(null); setConsent(false); setDelegateBatch(false);
  setTransferKind(""); setAmount("1"); setChoice(""); setBusy(false); setError("");
  if ((state()?.ready || setupOnly()) && driver()?.firstSessionView) void act(async () => {});
 });
 function chooseDraft(value) {
  setDraft(value);
  setConsent(false);
  setPreview(null);
  if (value) queueMicrotask(() => { draftHeadingRef?.focus?.(); });
 }
 function cancelDraft() {
  setDraft(null);
  setConsent(false);
 }
 function cancelPreview() {
  setPreview(null);
  setConsent(false);
  setDelegateBatch(false);
 }
 const reservedGrant = (objectId, action) => facts()?.allGrants.find(({ grant }) =>
  !grant.revoked && grant.object_id === objectId && grant.action_kinds.includes(action));
 const claimGrant = () => reservedGrant(offerId(), "WorldRule");
 function grant(objectId, action, limit) {
  const reserved = reservedGrant(objectId, action);
  if (reserved) {
   const current = reserved.grant;
   chooseDraft({ type: "grant", value: { permitId: digest("first-session-revoke-grant", { fence: fence(), id: current.grant_id, revision: current.revision }),
    confirmedFence: fence(), operation: { operation: "revoke", grant_id: current.grant_id, expected_revision: String(current.revision) } } });
   return;
  }
  const value = firstSessionGrantDraft({ digest, fence: fence(), tick: facts().tick, objectId, action, limit,
   priorAuthorities: facts().allGrants.filter(({ grant }) => grant.object_id === objectId && grant.action_kinds.includes(action))
    .map(({ grant }) => ({ id: grant.grant_id, revision: grant.revision, revoked: grant.revoked })) });
  chooseDraft({ type: "grant", value });
 }
 async function claimDraft() {
  const prior = facts().actionOriginals.filter((item) => item.mode === "direct" && item.selection?.action?.type === "WorldRule"
   && ["rejected", "expired"].includes(item.state)).at(-1);
  const permitId = digest("first-session-starter-claim", { fence: fence(), owner: facts().starter.owner_binding, offer: offerId(), slot: slotId(),
   ...(prior ? { explicitRetryOf: prior.operationId } : {}) });
  const action = await driver().starterClaim({ offerId: offerId(), slotId: slotId(), requestId: permitId });
  chooseDraft({ type: "direct", value: { permitId, confirmedFence: fence(), selection: directActionSelection(action, agentId()) } });
 }
 async function quote(kind) {
  const claim = facts().claim;
  const phase = facts().first ? `independent:${facts().first.job_id}` : "first";
  const permitId = await driver().nextPreviewPermitId({ kind, factory: claim.factory_id, phase });
  const result = await driver().preview({ permitId, confirmedFence: fence(), kind, selection: kind === "build"
   ? { site: claim.site_id, factory: claim.factory_id, kind: "factory.smelter.mk1" }
   : { factory: claim.factory_id, recipe: claim.recipe_id, batches: 1 } });
  setDelegateBatch(false); setPreview(result); setDraft(null); setConsent(false);
  if (result) queueMicrotask(() => { previewHeadingRef?.focus?.(); });
 }
 const transferMax = () => transferKind() ? Math.max(0, Number(facts()?.agentMaterials?.[transferKind()] ?? 0)) : 0;
 const transferAmountError = () => {
  if (!transferKind()) return "";
  const raw = String(amount() ?? "").trim();
  const parsed = Number(raw);
  if (!raw || !/^\d+$/.test(raw) || !Number.isSafeInteger(parsed) || parsed <= 0) {
   return tr("请输入大于 0 的整数补料数量。", "Enter a whole number greater than 0.");
  }
  const available = transferMax();
  if (parsed > available) {
   return tr(`补料数量不能超过当前持有上限（最多 ${available}）。`, `Supply amount cannot exceed held stock (max ${available}).`);
  }
  return "";
 };
 function transferDraft() {
  if (transferAmountError()) return;
  const factory = facts().factory, count = Number(String(amount() ?? "").trim()), kind = transferKind();
  if (!facts().canTransfer || !factory?.input_ledger?.startsWith("site:") || !Number.isSafeInteger(count) || count <= 0
   || count > (facts().agentMaterials[kind] ?? 0) || !Object.hasOwn(facts().claim.materials, kind)) return;
  const action = { type: "TransferMaterial", data: { requester_agent_id: agentId(), from_ledger: `agent:${agentId()}`,
   to_ledger: factory.input_ledger, kind, amount: count, distance_km: 0, priority: null, route_ids: [], auto_reroute: false } };
  const objectId = `${action.data.from_ledger}->${action.data.to_ledger}:${kind}`;
  if (!facts().hasGrant(objectId, "TransferMaterial", 1)) { grant(objectId, "TransferMaterial", 1); return; }
  const permitId = digest("first-session-transfer", { fence: fence(), action, available: facts().agentMaterials[kind], tick: facts().tick });
  chooseDraft({ type: "direct", value: { permitId, confirmedFence: fence(), selection: directActionSelection(action, agentId()) } });
 }
 async function executeDraft() {
  if (!draft() || !consent() || (setupOnly() ? busy() || unknownOriginalBlocked() || draft()?.type !== "grant" : actionDisabled())) return;
  const current = draft();
  const isTransfer = current.type !== "grant" && current.value?.selection?.action?.type === "TransferMaterial";
  await act(async () => {
   setDraft(null);
   if (current.type === "grant") await driver().nativeGrant(current.value);
   else {
    await driver().directAction(current.value);
    if (isTransfer) setTransferKind("");
   }
  });
 }
 async function executePreview() {
  if (!preview() || !consent() || actionDisabled()) return;
  const agent = delegateBatch();
  if (agent && !canDelegate()) return;
  const current = preview();
  const permitId = agent ? digest("first-session-agent-one-batch", { fence: fence(), factory: current.selection.factory, recipe: current.selection.recipe })
   : digest("first-session-player-action", { fence: fence(), context: current.contextOperationId });
  await act(async () => {
   // A lost result must not let the other route resubmit this quote.
   setPreview(null);
   if (agent) await driver().start({ modelConfirmed: true, delegation: { permitId, selection: current.selection, contextOperationId: current.contextOperationId } });
   else await driver().directAction({ permitId, confirmedFence: current.confirmedFence, selection: current.selection, contextOperationId: current.contextOperationId });
  });
 }
 const firstBatch = () => preview()?.selection.kind === "first_production" && !facts()?.first;
 const deviceModel = () => driver()?.modelSource === "device";
 const canDelegate = () => {
  if (!firstBatch() || (props.formalOnly && (!state()?.formalNative || !["device", "byok"].includes(driver()?.modelSource)))) return false;
  state();
  const model = driver()?.modelSession?.snapshot();
  return model?.checked === true && (deviceModel()
   ? model.source === "device" && model.phase === "ready" && !model.stopped : model.hasKey === true);
 };
 function changeExecution(agent) {
  setConsent(false);
  setDelegateBatch(agent);
 }
 createEffect(() => {
  if (delegateBatch() && !canDelegate()) changeExecution(false);
 });
 const previewExpired = (pending) => {
  try { return pending.context?.valid_until_tick !== undefined && BigInt(facts().tick) > BigInt(pending.context.valid_until_tick); } catch { return false; }
 };
 const rejectedCleanup = (pending) => pending.hasOriginal && pending.originalStates?.length > 0
  && pending.originalStates.every((value) => ["rejected", "expired"].includes(value));
 const workspace = () => firstSessionWorkspaceState({
  facts: facts(),
  state: state(),
  formalOnly: Boolean(props.formalOnly),
  offerId: offerId(),
  slotId: slotId(),
  transferKind: transferKind(),
  draft: draft(),
  preview: preview(),
  error: error(),
 });
 const unknownOriginalBlocked = () => workspace().blockerKind === "unknown_or_pending_original";
 const actionDisabled = () => disabled() || unknownOriginalBlocked();
 const readBtnDisabled = () => setupOnly() ? busy() : disabled();
 const hasStarterBlockerNotice = () => Boolean(facts()?.starter.blocker || !offers().length || !facts()?.starter.eligible);
 const hasOfferBlockerNotice = () => Boolean(offer()?.blocker && offer()?.blocker !== facts()?.starter.blocker);
 const claimBtnDisabled = () => actionDisabled() || !slot() || Boolean(offer()?.blocker) || !facts()?.starter.eligible;
 const setupClaimGrantDisabled = () => busy() || unknownOriginalBlocked();
 const buildBtnDisabled = () => actionDisabled() || Boolean(facts()?.pendingBuild);
 const transferBtnDisabled = () => actionDisabled() || !transferKind() || !facts()?.canTransfer || Boolean(transferAmountError());
 const scheduleBtnDisabled = () => actionDisabled() || Boolean(!facts()?.first && workspace().supply.batchAdmitted);
 const draftSubmitDisabled = () => (setupOnly() ? busy() || unknownOriginalBlocked() || draft()?.type !== "grant" : actionDisabled()) || !consent();
 const previewSubmitDisabled = () => actionDisabled() || !consent();
 const unregisterSmelterFocus = registerFirstSessionSmelterFocusSource(() => ({
  facts: facts(),
  state: state(),
  workspace: workspace(),
  preview: preview(),
  error: error(),
  busy: busy(),
  formalOnly: Boolean(props.formalOnly),
  canRefreshReadOnly: !busy()
   && !["running", "direct_running", "preparing"].includes(state()?.phase)
   && (setupOnly() || Boolean(state()?.ready) || (!["unprepared", "stopped"].includes(state()?.phase) && typeof driver()?.recover === "function")),
  refreshReadOnly: () => {
   if (busy() || ["running", "direct_running", "preparing"].includes(state()?.phase)) return;
   setDraft(null);
   if (!setupOnly() && !state()?.ready) {
    if (["unprepared", "stopped"].includes(state()?.phase) || typeof driver()?.recover !== "function") return;
    void act(async () => { await driver().recover(); });
    return;
   }
   void act(async () => {}, { reconcileOriginals: true });
  },
  endConditionCheck: (pending) => {
   if (!pending?.contextOperationId || !pending?.permitId || actionDisabled()) return;
   void act(async () => {
    await driver().endPreview({
     confirmedFence: fence(),
     contextOperationId: pending.contextOperationId,
     permitId: pending.permitId,
    });
    setPreview(null);
    setConsent(false);
   });
  },
  requestNextBatchQuote: () => {
   const f = facts(), ws = workspace();
   if (actionDisabled() || !f?.first || !f?.factory || Boolean(f.pendingRecipe) || ws.supply.batchAdmitted || ws.authority.schedule.state !== "active") return;
   setChoice("produce");
   void act(() => quote("schedule"));
  },
  confirmStagedNextBatchDirect: () => {
   const f = facts(), ws = workspace(), current = preview();
   if (
    actionDisabled()
    || !f?.first
    || !f?.factory
    || Boolean(f.pendingRecipe)
    || ws.supply.batchAdmitted
    || ws.authority.schedule.state !== "active"
    || !current
    || current.selection?.kind !== "first_production"
    || current.selection.factory !== f.claim?.factory_id
   ) return;
   const hasStock = (current.selection.maxConsume || []).every(({ kind, amount }) => Number(f.inputMaterials?.[kind] ?? 0) >= amount)
    && Number.isSafeInteger(f.electricity)
    && f.electricity >= current.selection.maxElectricity;
   if (!hasStock) return;
   const permitId = digest("first-session-player-action", { fence: fence(), context: current.contextOperationId });
   void act(async () => {
    setPreview(null);
    await driver().directAction({
     permitId,
     confirmedFence: current.confirmedFence,
     selection: current.selection,
     contextOperationId: current.contextOperationId,
    });
   });
  },
  dismissStagedNextBatchLocally: () => {
   setChoice("");
   setPreview(null);
   setConsent(false);
  },
 }));
 onCleanup(unregisterSmelterFocus);
 const progressSteps = () => {
  const f = facts(), ws = workspace();
  const prep = Boolean(ws.anchor.preparationMode);
  const noSite = Boolean(f && !f.claim && !ws.anyEligibleSite);
  const claimed = Boolean(f?.claim);
  const built = Boolean(f?.factory);
  const supplied = ws.supply.supplied;
  const settled = Boolean(f?.first);
  const flags = [claimed, built, supplied, settled];
  const currentIdx = (prep || noSite) ? -1 : flags.findIndex((done) => !done);
  const labels = [
   tr("1. 领取起步包", "1. Claim starter"),
   tr("2. 建造冶炼厂", "2. Build smelter"),
   tr("3. 送入原料", "3. Supply inputs"),
   tr("4. 首批产出结算", "4. Settle first batch"),
  ];
  return labels.map((label, idx) => ({
   label,
   state: flags[idx] ? "done" : idx === currentIdx ? "current" : "upcoming",
  }));
 };
 const authorityText = (slotState, actionLabel) => {
  if (!slotState || slotState.state === "unavailable") return `${actionLabel}: ${tr("待选定对象", "Select target first")}`;
  if (slotState.state === "active") return `${actionLabel}: ${tr("已生效", "Active")} (${slotState.remainingUnits}/${slotState.limitUnits})`;
  if (slotState.state === "revoke_required") return `${actionLabel}: ${tr("旧授权额度不足，需先撤销", "Prior grant insufficient; revoke first")}`;
  return `${actionLabel}: ${tr("尚未授权", "Not authorized yet")} (${tr("需", "needs")} ${slotState.requiredUnits})`;
 };
 const stageAuthoritySummary = () => {
  const ws = workspace(), auth = ws.authority;
  if (!facts()?.claim) return authorityText(auth.claim, tr("领取权限", "Claim right"));
  if (!facts()?.factory) return authorityText(auth.build, tr("建厂权限", "Build right"));
  const parts = [];
  if (ws.anchor.effectiveTransferKind) {
   parts.push(authorityText(auth.transfer, `${tr("补料权限", "Supply right")} (${materialName(ws.anchor.effectiveTransferKind)})`));
  }
  parts.push(authorityText(auth.schedule, tr("单批生产权限", "Batch schedule right")));
  return parts.join(" · ");
 };
 const anchorHeading = () => {
  const a = workspace().anchor;
  if (a.preparationMode === "formal_setup") return tr("准备态（仅只读核对与预授权，冷入场生产尚未开放）", "Preparation mode (inspection & pre-authorization only; cold-entry production closed)");
  if (a.preparationMode === "executor_setup") return tr("准备态（待登记本机执行身份，尚未进入首厂操作）", "Preparation mode (executor registration required before first-factory operations)");
  if (a.stage === "no_eligible_site") return tr("当前无合资格可用场地", "No eligible starter site available");
  if (!facts()) return tr("等待读取世界场地与首厂状态", "Waiting to read world site and factory facts");
  if (!facts()?.claim) return `${tr("候选场地", "Candidate site")} ${a.siteId || "—"} · ${tr("预定冶炼厂", "Planned smelter")} ${a.factoryId || "—"}`;
  return `${tr("当前锚定场地", "Anchored site")} ${a.siteId} · ${tr("冶炼厂", "Smelter")} ${a.factoryId}`;
 };
 const anchorStageBadge = () => {
  const stage = workspace().anchor.stage;
  if (stage === "formal_setup" || stage === "executor_setup") return tr("准备态单列", "Preparation only");
  if (stage === "no_eligible_site") return tr("场地受阻", "Site blocked");
  if (stage === "claim_starter") return tr("待领取场地与起步材料", "Awaiting starter claim");
  if (stage === "build_admitted") return tr("建造已受理，待世界结算", "Build admitted · awaiting settlement");
  if (stage === "build_smelter") return tr("场地已就位，待建造冶炼厂", "Site claimed · smelter unbuilt");
  if (stage === "supply_inputs") return tr("冶炼厂已建成，待补齐厂内原料", "Smelter built · inputs needed in factory");
  if (stage === "batch_admitted") return tr("首产已受理，待世界结算", "First batch admitted · awaiting settlement");
  if (stage === "ready_first_batch") return tr("首厂准备就绪（尚未结算产出）", "Factory ready (no product settled yet)");
  if (stage === "first_settled") return tr("首批产出已结算", "First batch settled");
  return tr("读取中", "Reading");
 };
 const primaryBlockerCopy = () => {
  const ws = workspace(), a = ws.anchor;
  switch (ws.blockerKind) {
   case "formal_setup_only": return tr("当前处于准备态，世界余额与现场生产操作未开放，不能在此代签冷入场。", "Currently in preparation mode; balances and production actions remain closed and cannot substitute for cold-entry play.");
   case "formal_executor_unverified":
   case "executor_unverified": return tr("当前浏览器的任务范围与执行身份尚未核实。", "Task scope and browser executor identity are not verified yet.");
   case "unknown_or_pending_original": return tr("存在尚未确认终局的原操作请求；结果未知前禁止重复提交。", "An original operation result is still unverified; duplicate submission is blocked while its outcome is unknown.");
   case "prior_check_window_active": return tr("上次被拒或过期请求的原核对窗口仍在有效期内，尚未释放。", "The original check deadline of the prior rejected or expired request is still active.");
   case "prior_check_ended": return tr("上次请求已拒绝或过期，原核对期限已结束，旧报价不再有效。", "The prior request was rejected or expired and its check window ended; the old quote cannot be reused.");
   case "condition_check_expired": return tr("当前打开的条件核对或正式报价已过期，不能继续按旧报价提交。", "The open condition check or quote has expired and cannot be submitted.");
   case "condition_check_open": return tr("当前有一份未结束的条件核对占用决策槽位。", "An open condition check currently holds the decision slot.");
   case "awaiting_player_confirmation": return tr("已生成待确认承诺草稿，尚未勾选明确授权并提交。", "A player commitment draft is staged and awaiting your explicit confirmation.");
   case "awaiting_quote_confirmation": return tr("已取得正式签名报价，尚未确认完整投入上限与执行方式。", "An authenticated quote is staged and awaiting your explicit input-limit confirmation.");
   case "no_eligible_site": return tr("当前没有可领取的合资格场地或公开起步供给不足。", "No eligible site or public starter supply is currently available to claim.");
   case "selected_offer_unavailable": return tr("当前所选方案或场地不可领取，但本世界仍有其他可用起步方案。", "The currently selected offer or site is unavailable, though another published offer is still claimable.");
   case "claim_grant_revoke_required": return tr("候选起步包存在旧领取授权但额度不足，须先撤销旧授权。", "An existing starter-claim grant has insufficient allowance and must be revoked first.");
   case "claim_grant_missing": return `${tr("候选场地", "Candidate site")} ${a.siteId || "—"} ${tr("尚未授予起步包领取权限。", "does not have starter-claim authority yet.")}`;
   case "starter_not_claimed": return `${tr("候选场地", "Candidate site")} ${a.siteId || "—"} ${tr("尚未提交领取请求，场地与建材尚未归属本账号。", "has not been claimed yet; site and starter materials are not assigned to this account.")}`;
   case "build_admitted_pending_settlement": return `${tr("冶炼厂", "Smelter")} ${a.factoryId} ${tr("建造请求已受理，正在等待世界结算建成。", "construction is admitted and awaiting world settlement.")}`;
   case "build_grant_revoke_required": return `${tr("冶炼厂", "Smelter")} ${a.factoryId} ${tr("旧建厂授权额度不足，须先撤销后再重授。", "has an insufficient build grant that must be revoked before re-authorizing.")}`;
   case "build_grant_missing": return `${tr("冶炼厂", "Smelter")} ${a.factoryId} ${tr("尚未授予建厂业务权限", "lacks build authority")} (${tr("需电力额度", "needs allowance")} ${a.requiredBuildPower})${tr("。", ".")}`;
   case "smelter_not_built": return `${tr("场地", "Site")} ${a.siteId} ${tr("尚未建成冶炼厂，已领原料暂不能投入生产。", "has no built smelter yet, so claimed materials cannot enter production.")}`;
   case "supply_location_unmatched": return tr("当前 Agent 位置或场地权限与工厂输入仓不匹配，暂不能本地补料。", "Current Agent location or site authority does not match the factory input ledger; local supply is blocked.");
   case "transfer_grant_revoke_required": return `${materialName(a.effectiveTransferKind)} ${tr("的旧补料授权额度不足，须先撤销。", "has an insufficient supply grant that must be revoked first.")}`;
   case "transfer_grant_missing": return `${tr("厂内尚缺你手上的原料", "Factory input stock still lacks held materials")} (${readableKinds(ws.supply.unstockedHeldKinds)})，${tr("且", "and")} ${materialName(a.effectiveTransferKind)} ${tr("尚未授予送入工厂权限。", "is not authorized for factory transfer yet.")}`;
   case "factory_inputs_unstocked": return `${tr("冶炼厂已建成，但以下已领原料仍在个人账本、未送入工厂输入仓", "Smelter is built, but held starter inputs have not been supplied to the factory ledger yet")}: ${readableKinds(ws.supply.unstockedHeldKinds)}${tr("。", ".")}`;
   case "factory_inputs_empty": return tr("工厂输入仓当前为空，且个人账本暂无可送入的起步原料。", "Factory input stock is empty and no claimed starter inputs remain in your personal ledger.");
   case "schedule_grant_revoke_required": return `${tr("冶炼厂", "Smelter")} ${a.factoryId} ${tr("的旧生产授权额度不足，须先撤销。", "has an insufficient production grant that must be revoked first.")}`;
   case "schedule_grant_missing": return `${tr("厂内原料已到位，但冶炼厂", "Factory inputs are stocked, but smelter")} ${a.factoryId} ${tr("尚未授予单批生产权限（需电力额度 8）。", "lacks one-batch production authority (needs 8 electricity allowance).")}`;
   case "batch_admitted_pending_settlement": return tr("生产请求回执已确认，但世界尚未完成该批次产出结算（请求确认不代表产品已产出）。", "The production request is confirmed, but the world has not settled product output yet (request confirmation is not product settlement).");
   case "first_batch_not_submitted": return tr("冶炼厂与厂内原料已就绪，尚未核对并提交首笔铁锭排产报价。", "Smelter and factory inputs are ready; the first iron-ingot batch quote has not been reviewed and submitted yet.");
   case "world_facts_read_failed": return tr("当前未能读取世界资源与作业快照。", "Could not read current world resources and jobs.");
   case "world_facts_loading": return tr("正在读取当前场地、库存与权限事实。", "Reading current site, stock and authority facts.");
   default: return tr("当前首厂无阻塞，首批铁锭已由世界真实结算。", "No first-factory blocker; the first iron-ingot batch is settled by the world.");
  }
 };
 const nextCommitmentCopy = () => {
  const ws = workspace(), a = ws.anchor;
  switch (ws.nextKind) {
   case "formal_review_claim_grant": return tr("可仅预审并确认起步包领取权限（不触发实际领取或模型调用）。", "Optionally review and confirm starter-claim authority only (no claim submission or model call).");
   case "formal_read_world_records": return tr("读取世界已登记的领取与结算记录；冷入场操作须在正式执行就绪后进行。", "Read world claim and settlement records; cold-entry execution requires an active verified executor.");
   case "inspect_formal_task": return tr("先在上方只读核对当前任务与正式执行身份。", "Inspect the current task and formal executor identity above first.");
   case "register_browser_executor": return tr("先在上方勾选并点击「核对任务并登记执行身份」。", "Confirm the task and click “Check task and register executor” above first.");
   case "lookup_original_readonly": return tr("点击下方「只读核对原件」或本面「读取当前资源与作业」核实原请求结果。", "Use “Look up original operations” below or “Read current resources and jobs” here for read-only verification.");
   case "wait_original_deadline": return tr("等待原条件核对期限结束后再读取当前资源与作业。", "Wait for the original check deadline to pass, then read current resources and jobs.");
   case "explicit_recheck_conditions": return tr("点击「明确重新核对当前条件」以新许可重新核价。", "Click “Explicitly check current conditions again” to request a fresh check.");
   case "end_condition_check": return tr("先点击「结束这次条件核对」释放当前槽位，再补料或重新获取正式报价。", "Click “End this condition check” first, then supply materials or request a fresh quote.");
   case "lookup_and_refresh": return tr("先只读核对原件，再读取当前资源与作业刷新状态。", "Look up existing originals first, then read current resources and jobs.");
   case "confirm_grant_revoke": return tr("在下方确认框勾选并提交撤销旧授权承诺，随后再单独确认新授权额度。", "Confirm and submit the grant revocation below, then separately review the new allowance.");
   case "confirm_grant_install": return tr("核对下方授权对象与电力额度上限，勾选后提交这项世界业务授权（不直接扣料或排产）。", "Verify the target object and electricity allowance below, then confirm and submit this native grant.");
   case "confirm_claim_submit": return `${tr("核对下方场地", "Verify site")} ${a.siteId || "—"} ${tr("及起步物资明细，勾选后提交一次性起步包领取承诺。", "and starter kit below, then confirm and submit this one-time starter claim.")}`;
   case "confirm_transfer_submit": return `${tr("核对送入工厂输入仓的原料与数量，勾选后提交本地零距离补料承诺。", "Verify material kind and quantity for the factory input ledger below, then confirm and submit the transfer.")}`;
   case "confirm_build_quote": return `${tr("核对建厂完整建材与电力投入上限，勾选确认后提交建造", "Verify full construction material and electricity limits below, then confirm to build smelter")} ${a.factoryId || "—"}${tr("。", ".")}`;
   case "confirm_production_quote": return tr("核对单批铁锭完整投入（含维护零件与电力上限），明确选择自己提交或仅本批委托 Agent。", "Verify full one-batch inputs (including maintenance and electricity limits), then choose manual submit or one-batch Agent delegation.");
   case "select_available_offer": return tr("在下方「公开供应 / 可用场地」切换到仍可领取的方案与场地。", "Select another available published offer and site below.");
   case "prepare_claim_authority": return `${tr("点击「准备领取权限」，先为候选方案授予", "Click “Review claim authority” to authorize starter claim (limit 1) for")} ${a.siteId || "—"}${tr(" 领取权限。", ".")}`;
   case "review_starter_claim": return `${tr("点击「核对这份领取操作」，核对并确认领取场地", "Click “Review this claim” to confirm claiming site")} ${a.siteId || "—"}${tr(" 与起步包。", " and starter materials.")}`;
   case "wait_build_settlement": return tr("等待世界结算建厂作业后点击「读取当前资源与作业」，切勿重复提交建厂。", "Read current resources and jobs after world construction settlement; do not resubmit construction.");
   case "review_build_authority": return `${tr("点击「核对建厂权限与真实报价」，先准备冶炼厂", "Click “Review build authority and quote” to stage build authority for smelter")} ${a.factoryId}${tr(" 的建厂权限。", ".")}`;
   case "review_build_quote": return `${tr("点击「核对建厂权限与真实报价」，获取冶炼厂", "Click “Review build authority and quote” to fetch the live build quote for")} ${a.factoryId}${tr(" 的真实建厂报价。", ".")}`;
   case "prepare_transfer_authority": return `${tr("核对已预选原料", "Verify preselected input")} ${materialName(a.effectiveTransferKind)} ${tr("与数量，点击「核对补料操作」先准备补料权限。", "and amount, then click “Review material transfer” to stage transfer authority.")}`;
   case "review_material_transfer": return `${tr("确认原料", "Confirm input")} ${materialName(a.effectiveTransferKind)} ${tr("与数量，点击「核对补料操作」生成送入工厂承诺。", "and amount, then click “Review material transfer” to stage the supply transfer.")}`;
   case "review_schedule_authority": return `${tr("点击「核对单批权限与完整报价」，先授予冶炼厂", "Click “Review one-batch authority and full quote” to authorize 8 electricity production allowance on")} ${a.factoryId}${tr(" 单批生产权限。", ".")}`;
   case "wait_first_batch_settlement": return tr("点击「读取当前资源与作业」查看世界是否已结算首批铁锭；结果未结算前不视为完成首产。", "Click “Read current resources and jobs” to check world settlement; do not treat admission as settled output.");
   case "review_first_batch_quote": return tr("点击「核对单批权限与完整报价」，核对铁锭 1 批的真实投入与电力承诺。", "Click “Review one-batch authority and full quote” to inspect the authenticated 1-batch iron-ingot quote.");
   case "choose_post_settlement_step": return tr("可在「下一步」自主选择再生产一批或先看约束暂不生产，也可在此自然停手。", "Choose “I choose one more batch” or “Inspect constraints before producing” below, or stop here safely.");
   default: return tr("点击「读取当前资源与作业」同步最新世界状态。", "Click “Read current resources and jobs” to sync current world state.");
  }
 };
 return <section class="stack first-session-pane" aria-label={tr("第一座工厂与一次 Agent 代办", "First factory and one Agent delegation")}>
  <h3>{tr("你的第一座工厂", "Your first factory")}</h3>
  <ol class="first-session-steps" data-testid="first-session-progress-rail" aria-label={tr("首座工厂四步进度", "First factory 4-step progress")}>
   {[0, 1, 2, 3].map((idx) => {
    const step = () => progressSteps()[idx];
    return (
     <li class="first-session-steps__item" data-step-state={step().state} aria-current={step().state === "current" ? "step" : undefined}>
      <span aria-hidden="true">{step().state === "done" ? "✓" : step().state === "current" ? "●" : "○"}</span>
      <span>{step().label}</span>
     </li>
    );
   })}
  </ol>
  <p>{tr("原料是生产投入，电力是每次行动的成本；授权规定 Agent 能操作哪些对象。请求确认、世界作业受理与产品结算分别核对。", "Materials are production inputs; electricity pays for actions. Authority determines which objects the Agent may operate. Request confirmation, job admission and product settlement are checked separately.")}</p>
  <div
   class="first-session-workspace"
   data-testid="first-session-workspace-anchor"
   data-workspace-stage={workspace().anchor.stage}
   data-preparation-mode={workspace().anchor.preparationMode ? "true" : "false"}
  >
   <div class="first-session-workspace__header">
    <strong data-testid="first-session-anchor-target">{anchorHeading()}</strong>
    <span class="first-session-workspace__badge" data-testid="first-session-anchor-badge">{anchorStageBadge()}</span>
   </div>
   <Show when={facts() && !setupOnly()}>
    <div class="first-session-workspace__grid" data-testid="first-session-ledger-strip">
     <div class="first-session-workspace__cell">
      <strong>{tr("当前电力", "Current electricity")}:</strong> {facts()?.electricity ?? "—"}
      <Show when={!facts()?.claim && slot()?.construction_electricity !== undefined}>
       <br /><span>{tr("候选建厂需电", "Candidate build electricity")}: {slot()?.construction_electricity}</span>
      </Show>
     </div>
     <div class="first-session-workspace__cell">
      <strong>{tr("我持有的材料", "Materials I hold")}:</strong> {readable(facts()?.agentMaterials)}
     </div>
     <div class="first-session-workspace__cell">
      <strong>{tr("工厂可用材料", "Factory input stock")}:</strong>{" "}
      {facts()?.factory ? readable(facts()?.inputMaterials) : tr("建厂结算后开放输入仓", "Opens after smelter settles")}
      <Show when={facts()?.factory && workspace().supply.unstockedHeldKinds.length > 0}>
       <br /><span data-testid="first-session-supply-gap">{tr("待送入厂内", "Held, not in factory yet")}: {readableKinds(workspace().supply.unstockedHeldKinds)}</span>
      </Show>
     </div>
     <div class="first-session-workspace__cell" data-testid="first-session-rights-summary">
      <strong>{tr("当前对象权限", "Target authority")}:</strong> {stageAuthoritySummary()}
     </div>
    </div>
   </Show>
   <div class="first-session-workspace__focus" aria-live="polite">
    <div id="first-session-primary-blocker" data-testid="first-session-primary-blocker">
     <strong>{workspace().blockerKind === "none" ? tr("当前状态", "Current status") : tr("当前主要阻塞", "Current blocker")}:</strong>{" "}
     {primaryBlockerCopy()}
    </div>
    <div data-testid="first-session-next-commitment">
     <strong>{tr("下一项承诺 / 操作", "Next commitment / action")}:</strong>{" "}
     {nextCommitmentCopy()}
    </div>
   </div>
  </div>
  <button type="button" disabled={readBtnDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={readBtnDisabled() ? "first-session-primary-blocker" : undefined} onClick={() => { setDraft(null); void act(async () => {}, { reconcileOriginals: true }); }}>{tr("读取当前资源与作业", "Read current resources and jobs")}</button>
  <Show when={props.formalOnly && !state()?.ready && !setupOnly()}><p>{tr("核对当前任务和执行身份。此入口只支持查询和明确授权。", "Review the task and executor. Only inspection and explicit authorization are available here.")}</p></Show>
  <Show when={!state()?.ready && !setupOnly() && !props.formalOnly}><p>{tr("先在上方核对任务并登记执行身份。你可以不用模型 Key，自己领取、授权、建厂、补料并提交首批生产。", "Verify the task and register the executor above. You can claim, authorize, build, supply and submit your first batch without a model key.")}</p></Show>
  <Show when={facts()}>
   <Show when={setupOnly()}>
    <p>{tr("领取和结算记录来自世界。当前电力和材料余额尚未核实。", "Claim and settlement records come from the world. Current electricity and material balances remain unverified.")}</p>
    <Show when={facts()?.claim}>
     {(claim) => <>
      <h4>{tr("已领取起步包", "Starter claimed")}</h4>
      <p>{readable(claim().materials)}<br />{tr("场地", "Site")} {claim().site_id} · {tr("工厂编号", "Factory ID")} {claim().factory_id}</p>
      <Show when={facts()?.first} fallback={<p>{tr("尚未查到首批结算记录。", "No first-batch settlement found yet.")}</p>}>
       {(first) => <p role="status">
        {tr("首批产品已由世界结算", "First product settled by the world")} · {readable(first().produce)}<br />
        {tr("副产物", "Byproducts")} {readable(first().byproducts)}<br />
        {tr("消耗", "Consumed")} {readable(first().consume)} · {first().power_required} {tr("电力", "electricity")}<br />
        {tr("配方", "Recipe")} {first().recipe_id} · {tr("作业", "Job")} {first().job_id}
       </p>}
      </Show>
     </>}
    </Show>
   </Show>
   <For each={facts()?.openPreviews ?? []}>{(pending, idx) => {
    const statusId = () => `first-session-open-preview-${idx()}`;
    const endDisabled = () => actionDisabled() || pending.hasOriginal || pending.mode === "direct";
    return <div class="stack">
    <p id={statusId()} role="status">{rejectedCleanup(pending) ? (previewExpired(pending)
     ? tr("先前请求已拒绝或过期，原件保留。原核对期限现已结束，你可以明确发起新的核对；原许可与模型预算保持原状。", "The prior request was rejected or expired and is retained. Its original Context deadline has now passed. You can explicitly request a new check; the action permission and model budget remain unchanged.")
     : tr("先前请求已拒绝或过期，但原核对尚在有效期内。请等待原期限后刷新；不能把被拒绝的结束请求当作已释放。", "The prior request was rejected or expired, but the original check remains active. Wait until its original deadline and refresh; a rejected cleanup does not release it."))
     : pending.hasOriginal ? tr("这次操作已有原件等待核对，请只读查询结果。", "This operation has an original awaiting verification. Look up its result.") : tr("这次条件核对仍占用当前决策。若需要补料、修改授权或报价已过期，可以明确结束后再重新核对。", "This condition check still holds the current decision. If supplies or authority need to change, or the quote expired, explicitly end it before checking again.")}</p>
    <button type="button" disabled={endDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={endDisabled() ? joinIds("first-session-primary-blocker", statusId()) : undefined} onClick={() => void act(async () => {
     await driver().endPreview({ confirmedFence: fence(), contextOperationId: pending.contextOperationId, permitId: pending.permitId }); setPreview(null); setConsent(false);
    })}>{tr("结束这次条件核对", "End this condition check")}</button>
    <Show when={rejectedCleanup(pending) && previewExpired(pending) && pending.mode === "direct"}>
     <p>{tr("现在可重新选择并明确确认这次玩家操作。它会创建新的许可；上一次失败原件仍保留，Agent 的单批许可不会重置。", "You may now select and explicitly confirm a new player operation. It receives a new permission; the previous failed original is retained, and the Agent's one-batch permission is unchanged.")}</p>
    </Show>
    <Show when={rejectedCleanup(pending) && previewExpired(pending) && pending.mode !== "direct" && pending.selection?.kind}>
     <button type="button" disabled={actionDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={actionDisabled() ? joinIds("first-session-primary-blocker", statusId()) : undefined} onClick={() => void act(() => quote(pending.selection.kind))}>{tr("明确重新核对当前条件", "Explicitly check current conditions again")}</button>
    </Show>
   </div>;
   }}</For>
   <Show when={!facts()?.claim}>
    <p>{tr("公共起步方案提供有限的材料、电力与场地。每个账号只能领取一次；可在详情中核对领取记录。", "The public starter provides finite materials, electricity and sites. Each account may claim once; review the claim record in the details.")}</p>
    <Show when={hasStarterBlockerNotice()}><p id="first-session-starter-blocker" role="status">{guidance(facts()?.starter.blocker || (!offers().length ? "ordinary_starter_supply_unavailable" : "ordinary_starter_not_eligible"))}</p></Show>
    <label class="field">{tr("公开供应", "Published offer")}<select value={offerId()} onChange={(event) => { const id = event.currentTarget.value; setOfferId(id); setSlotId(validSlots(facts().starter.offers[id])[0] || ""); setDraft(null); }}><For each={offers()}>{(item, index) => <option value={item.offer.offer_id}>{tr("冶炼厂起步包", "Smelter starter")} {index() + 1}</option>}</For></select></label>
    <label class="field">{tr("可用场地", "Available site")}<select value={slotId()} onChange={(event) => { setSlotId(event.currentTarget.value); setDraft(null); }}><For each={validSlots(offer())}>{(id, index) => <option value={id}>{tr("场地", "Site")} {index() + 1}</option>}</For></select></label>
    <p>{readable(offer()?.offer.materials)}<br />{tr("建造电力", "Construction electricity")}: {slot()?.construction_electricity ?? "—"}</p>
    <Show when={hasOfferBlockerNotice()}><p id="first-session-offer-blocker" role="status">{guidance(offer()?.blocker)}</p></Show>
    <Show when={setupOnly()} fallback={
    <button type="button" disabled={claimBtnDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={claimBtnDisabled() ? joinIds("first-session-primary-blocker", hasStarterBlockerNotice() && "first-session-starter-blocker", hasOfferBlockerNotice() && "first-session-offer-blocker") : undefined} onClick={() => void act(async () => {
     if (!facts().hasGrant(offerId(), "WorldRule", 1)) grant(offerId(), "WorldRule", 1); else await claimDraft();
    })}>{facts()?.hasGrant(offerId(), "WorldRule", 1) ? tr("核对这份领取操作", "Review this claim") : tr("准备领取权限", "Review claim authority")}</button>
    }>
     <Show when={state()?.formalNative && (claimGrant() || (facts()?.starter.eligible && slot() && !offer()?.blocker))}>
      <button type="button" disabled={setupClaimGrantDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={setupClaimGrantDisabled() ? "first-session-primary-blocker" : undefined} onClick={() => grant(offerId(), "WorldRule", 1)}>
       {claimGrant() ? tr("核对撤销领取权限", "Review claim authority revocation") : tr("准备领取权限", "Review claim authority")}
      </button>
     </Show>
    </Show>
   </Show>
   <Show when={facts()?.claim && !setupOnly()}>
    <p>{tr("起步材料、电力与场地已领取。", "Starter materials, electricity and site claimed.")}</p>
    <Show when={!facts()?.factory}>
     <Show when={facts()?.pendingBuild} fallback={<p>{tr("建厂会使用你持有的材料。先核对当前建厂条件与完整投入，拿到报价后，再由你确认提交建造。", "Construction uses the materials you hold. Review current conditions and full inputs, then confirm whether to build.")}</p>}><p id="first-session-pending-build-status" role="status">{tr("建造作业已受理，等待世界结算；不要重复建厂。", "Construction is admitted and awaiting world settlement. Do not submit another build.")}</p></Show>
     <button type="button" disabled={buildBtnDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={buildBtnDisabled() ? joinIds("first-session-primary-blocker", facts()?.pendingBuild && "first-session-pending-build-status") : undefined} onClick={() => void act(async () => {
      const claim = facts().claim; const available = facts().starter.offers?.[claim.offer_id]?.offer.slots?.[claim.slot_id];
      if (!facts().hasGrant(claim.factory_id, "BuildFactory", Math.max(1, available?.construction_electricity ?? 1))) grant(claim.factory_id, "BuildFactory", Math.max(1, available?.construction_electricity ?? 1));
      else await quote("build");
     })}>{tr("核对建厂权限与真实报价", "Review build authority and quote")}</button>
    </Show>
    <Show when={facts()?.factory}>
     <Show when={!facts()?.first || choice()}>
      <Show when={!facts()?.first}><p>{tr("你持有的材料需要送到工厂，才能用于生产。补料后核对单批报价；报价会列出完整投入，包含维护消耗。", "Materials you hold need to reach the factory before production. After supplying them, review the one-batch quote, including maintenance inputs.")}</p></Show>
      <label class="field">{tr("补料种类", "Material to supply")}<select value={transferKind()} onChange={(event) => {
       const kind = event.currentTarget.value;
       setTransferKind(kind);
       if (kind && (facts()?.agentMaterials?.[kind] ?? 0) > 0) setAmount(String(facts().agentMaterials[kind]));
       setDraft(null);
      }}><option value="">—</option><For each={Object.keys(facts()?.claim.materials ?? {}).filter((kind) => (facts()?.agentMaterials[kind] ?? 0) > 0)}>{(kind) => <option value={kind}>{materialName(kind)} ({facts()?.agentMaterials[kind]})</option>}</For></select></label>
      <label class="field">{tr("补料数量", "Supply amount")}<input type="number" min="1" max={transferKind() ? String(transferMax()) : undefined} step="1" value={amount()} aria-invalid={transferAmountError() ? "true" : undefined} aria-describedby={transferAmountError() ? "first-session-transfer-amount-error" : undefined} onInput={(event) => { setAmount(event.currentTarget.value); setDraft(null); }} /></label>
      <Show when={transferAmountError()}><p id="first-session-transfer-amount-error" class="first-session-field-error" data-testid="first-session-transfer-amount-error" aria-live="polite">{transferAmountError()}</p></Show>
      <button type="button" disabled={transferBtnDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={transferBtnDisabled() ? joinIds("first-session-primary-blocker", !facts()?.canTransfer && "first-session-location-blocker", transferAmountError() && "first-session-transfer-amount-error") : undefined} onClick={transferDraft}>{tr("核对补料操作", "Review material transfer")}</button>
      <Show when={!facts()?.canTransfer}><p id="first-session-location-blocker">{tr("当前地点或场地权限未匹配；不能按本地补料提交。请刷新并核对世界位置事实。", "Current location or site authority does not match. Local transfer is unavailable; refresh the world location facts.")}</p></Show>
     </Show>
     <Show when={facts()?.first}>
      <p role="status">{tr("首批产品已由世界结算", "First product settled by the world")}: {readable(facts()?.first.produce)} · {tr("副产物", "Byproducts")}: {readable(facts()?.first.byproducts)}<br />{tr("消耗", "Consumed")}: {readable(facts()?.first.consume)} · {facts()?.first.power_required} {tr("电力", "electricity")}</p>
      <h4>{tr("现在由你决定", "Now choose for yourself")}</h4>
      <p>{tr("查看剩余投入、电力和授权，再决定是否继续。", "Inspect remaining inputs, electricity and authority, then decide whether to continue.")}</p>
      <label class="field">{tr("下一步", "Next choice")}<select value={choice()} onChange={(event) => { setChoice(event.currentTarget.value); setPreview(null); setConsent(false); }}><option value="">—</option><option value="produce">{tr("我选择再生产一批", "I choose one more batch")}</option><option value="inspect">{tr("先看约束，暂不生产", "Inspect constraints before producing")}</option></select></label>
      <Show when={choice() === "inspect"}><p>{tr("核对上方两处材料账本、电力和权限余量。原件待确认时只查回执；材料不足时自行决定补哪种、多少。", "Inspect both material ledgers, electricity and authority remaining. Look up unresolved originals. If materials are short, choose which inputs and amounts to supply.")}</p></Show>
     </Show>
     <Show when={!facts()?.first || choice() === "produce"}>
      <button type="button" disabled={scheduleBtnDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={scheduleBtnDisabled() ? "first-session-primary-blocker" : undefined} onClick={() => void act(async () => {
       if (!facts().hasGrant(facts().claim.factory_id, "ScheduleRecipe", 8)) grant(facts().claim.factory_id, "ScheduleRecipe", 8);
       else await quote("schedule");
      })}>{tr("核对单批权限与完整报价", "Review one-batch authority and full quote")}</button>
     </Show>
    </Show>
   </Show>
   <Show when={(!setupOnly() || draft()?.type === "grant") && draft()}>
    <h4 ref={(el) => { draftHeadingRef = el; }} tabIndex="-1" data-testid="first-session-draft-heading">{tr("确认这次玩家操作", "Confirm this player operation")}</h4>
    <Show when={draft()?.type === "grant"} fallback={<p>{draft()?.value.selection.action.type === "TransferMaterial"
     ? `${tr("送入工厂", "Supply factory")}: ${materialName(draft()?.value.selection.action.data.kind)} × ${draft()?.value.selection.action.data.amount}`
     : tr("领取当前选择的公共起步材料、电力和场地。", "Claim the selected public starter materials, electricity and site.")}</p>}>
     <Show when={draft()?.value.operation.operation === "install"} fallback={<p>{tr("旧权限额度不足或已过期。先明确撤销该授权；如仍决定继续，再单独确认新的范围和额度。", "The previous allowance is insufficient or expired. Explicitly revoke it first; if you still choose to continue, separately confirm a new scope and allowance.")}</p>}>
      <p>{({ WorldRule: tr("领取所选起步包", "Claim the selected starter"), BuildFactory: tr("建造这座冶炼厂", "Build this smelter"), ScheduleRecipe: tr("操作这座冶炼厂的生产", "Operate this smelter"), TransferMaterial: tr("把所选材料送入工厂", "Supply the selected material to the factory") })[draft()?.value.operation.action_kinds?.[0]]}<br />{tr("授权对象", "Target object")}: {draft()?.value.operation.object_id} · {tr("授权电力额度", "Authorized electricity allowance")}: {draft()?.value.operation.limit_units}</p>
     </Show>
     <p>{tr("这是世界业务授权，和浏览器执行签名身份不同。原生授权限制对象、动作、电力及期限；首批的精确配方、单批和一次提交由本浏览器许可进一步限制。", "This is world action authority, separate from the browser executor signer. Native grants limit object, action, electricity and validity; this browser further limits the first recipe, batch and single original submission.")}</p>
    </Show>
    <label id="first-session-draft-consent-hint"><input type="checkbox" checked={consent()} disabled={setupOnly() ? busy() || unknownOriginalBlocked() || draft()?.type !== "grant" : actionDisabled()} onChange={(event) => setConsent(event.currentTarget.checked)} />{tr("我确认上述具体对象、范围和操作", "I confirm this exact object, scope and action")}</label>
    <div class="first-session-pane__actions">
     <button type="button" disabled={draftSubmitDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={draftSubmitDisabled() ? joinIds("first-session-primary-blocker", !consent() && "first-session-draft-consent-hint") : undefined} onClick={() => void executeDraft()}>{tr("提交这次玩家操作", "Submit this player operation")}</button>
     <button type="button" data-testid="first-session-draft-cancel" disabled={busy()} aria-busy={busy() ? "true" : undefined} aria-describedby={busy() ? "first-session-primary-blocker" : undefined} onClick={cancelDraft}>{tr("取消", "Cancel")}</button>
    </div>
   </Show>
   <Show when={!setupOnly() && preview()}>
    <h4 ref={(el) => { previewHeadingRef = el; }} tabIndex="-1" data-testid="first-session-preview-heading">{tr("正式报价", "Authenticated quote")}</h4>
    <p>{preview()?.selection.kind === "first_production" ? tr("这座冶炼厂：铁锭 1 批", "This smelter: one iron-ingot batch") : tr("建造这座冶炼厂", "Build this smelter")}<br />{tr("完整投入上限", "Full input limit")}: {readable(preview()?.selection.maxConsume)} · {tr("电力上限", "Electricity limit")}: {preview()?.selection.maxElectricity}</p>
    <Show when={preview()?.selection.kind === "first_production"} fallback={<p>{tr("本次仅提交这座冶炼厂的建造请求；建厂结算完成只代表设施就位，不代表已产出铁锭。", "This submits construction for this smelter only; settled construction readies the facility and does not settle iron-ingot output.")}</p>}><p>{tr("本次仅铁锭配方 1 批。原件一旦保存就消耗这次许可；等待、未知或拒绝都不会改造另一批。世界回执确认后继续看产品结算。", "This permits one iron-ingot batch. Saving the original spends this permission. Pending, unknown or rejected results never create another batch. Check product settlement after the request receipt.")}</p></Show>
    <Show when={firstBatch() && driver()?.modelSession}>
     <Show when={canDelegate()} fallback={<p>{tr("可以自己提交首批。若想委托 Agent，请先配置并检查模型连接。", "You can submit this batch yourself. To delegate, configure and check a model connection first.")}</p>}>
      <label>{tr("本批执行方式", "Batch execution")}<select value={delegateBatch() ? "agent" : "player"} disabled={actionDisabled()} onChange={(event) => changeExecution(event.currentTarget.value === "agent")}>
       <option value="player">{tr("自己提交", "Submit myself")}</option>
       <option value="agent">{deviceModel() ? tr("委托 Agent（设备资源）", "Delegate to Agent (device resources)") : tr("委托 Agent（模型计费）", "Delegate to Agent (paid model)")}</option>
      </select></label>
     </Show>
    </Show>
    <label id="first-session-preview-consent-hint"><input type="checkbox" checked={consent()} disabled={actionDisabled()} onChange={(event) => setConsent(event.currentTarget.checked)} />{delegateBatch() ? (deviceModel() ? tr("我确认这份报价及当前任务；仅使用已安装设备模型，消耗设备资源", "I confirm this quote and current task; use only installed on-device model resources") : tr("我确认这份报价及当前任务；模型代办会在我的供应商账号计费", "I confirm this quote and current task; model delegation charges my provider account")) : tr("我确认这份报价和这次玩家操作", "I confirm this quote and this player action")}</label>
    <div class="first-session-pane__actions">
     <button type="button" disabled={previewSubmitDisabled()} aria-busy={busy() ? "true" : undefined} aria-describedby={previewSubmitDisabled() ? joinIds("first-session-primary-blocker", !consent() && "first-session-preview-consent-hint") : undefined} onClick={() => void executePreview()}>{delegateBatch() ? tr("让 Agent 只代办这一批", "Let the Agent handle only this batch") : tr("由我提交这次操作", "Submit this action myself")}</button>
     <button type="button" data-testid="first-session-preview-cancel" disabled={busy()} aria-busy={busy() ? "true" : undefined} aria-describedby={busy() ? "first-session-primary-blocker" : undefined} onClick={cancelPreview}>{tr("取消", "Cancel")}</button>
    </div>
   </Show>
   <Show when={workspace().effectiveSubmissionState}><p role="status">{tr("请求结果", "Request result")}: {({ committed: tr("已确认", "Confirmed"), rejected: tr("已拒绝", "Rejected"), expired: tr("已过期", "Expired"), pending: tr("待确认", "Pending"), unknown: tr("未知，需查询原件", "Unknown; look up the original") })[workspace().effectiveSubmissionState] || tr("待核对", "Unverified")} · {state()?.agentDelegated ? tr("已调用模型的 Agent 代办", "Agent work after model invocation") : tr("玩家直接操作", "Direct player action")}<br />{tr("请求确认后，继续以上方世界事实核对建成或产出。", "After request confirmation, check the world facts above for construction or product settlement.")}</p></Show>
   <Show when={state()?.modelNote}><p>{tr("Agent 的判断（建议，结果以世界事实为准）", "Agent assessment (advice; world facts determine the result)")}: {state()?.modelNote}</p></Show>
  </Show>
  <Show when={error()}><p role="alert">{guidance(error())}</p></Show>
  <Show when={facts() || error()}><details><summary>{tr("查看身份、授权与原件凭据", "Inspect identity, authority and original evidence")}</summary><p>tick {facts()?.tick} · Agent {agentId()} · Task {fence()?.task_id}<br />{facts()?.claim?.offer_id || offerId()} · {facts()?.claim?.site_id || slot()?.site_id} · {facts()?.claim?.factory_id || slot()?.factory_id}<br />{facts()?.factory?.input_ledger} · job {facts()?.first?.job_id ?? "—"}<br />{state()?.originalOperationId || "—"}</p><pre class="json" style="white-space:pre-wrap;overflow-wrap:anywhere">{JSON.stringify({ operation: draft()?.value.operation || draft()?.value.selection.action || null, starter_blocker: facts()?.starter.blocker || null, offer_blocker: offer()?.blocker || null, error: error() || null }, null, 2)}</pre></details></Show>
 </section>;
}
