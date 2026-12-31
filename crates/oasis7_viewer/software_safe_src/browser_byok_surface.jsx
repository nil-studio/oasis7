import { browserGameDiagnostic } from "./browser_game_diagnostics.js";
import { createEffect, createSignal, onCleanup, Show, createUniqueId } from "solid-js";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { BrowserDeviceModelPanel } from "./browser_device_model_panel.jsx";
import { createBrowserModelStore } from "./browser_model_store.js";
import { createBrowserGameSession } from "./browser_game_session.js";
import { createBrowserOwnerEntry, goalContentBytes } from "./browser_owner_entry.js";
import { loadBrowserGameProtocol } from "./browser_game_protocol.js";
import { BrowserFirstDelegation } from "./browser_first_delegation.jsx";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";

export function BrowserByokSurface(props) {
  const uid = createUniqueId();
  const formalGoalHintId = `byok-formal-goal-hint-${uid}`;
  const prepareEntryHintId = `byok-prepare-entry-hint-${uid}`;
  const registerExecutorHintId = `byok-register-executor-hint-${uid}`;
  const startAgentHintId = `byok-start-agent-hint-${uid}`;
  const read = (value) => typeof value === "function" ? value() : value;
  const tr = (cn, en) => String(read(props.locale) || "en").startsWith("zh") ? cn : en;
  const [driver, setDriver] = createSignal(null), [state, setState] = createSignal(null);
  const [error, setError] = createSignal(null), [confirm, setConfirm] = createSignal(false), [runConsent, setRunConsent] = createSignal(false);
  const [entry, setEntry] = createSignal(null), [entryState, setEntryState] = createSignal(null);
  const [entryBusy, setEntryBusy] = createSignal(false), [goal, setGoal] = createSignal("");
  const [entryConsent, setEntryConsent] = createSignal(false), [projectionPending, setProjectionPending] = createSignal(false);
  const [sourceChoice, setSourceChoice] = createSignal(null);
  const [confirmForgetKey, setConfirmForgetKey] = createSignal(false);
  let contextKey, entryKey, entryIdentityKey, entryController, previousAccount, previousModelLogout, unsubscribe, alive = true, entryGeneration = 0;
  const config = () => read(props.config);
  const byokEnabled = () => config()?.byokEnabled === true;
  const modelSource = () => {
    const choice = sourceChoice();
    return choice && (choice !== "byok" || byokEnabled()) ? choice
      : props.firstSession || entryState()?.formalInspection || !byokEnabled() ? "manual" : "byok";
  };
  const chooseSource = (source) => {
    if (!["manual", "device", "byok"].includes(source) || (source === "byok" && !byokEnabled()) || source === modelSource()) return;
    // Stop before changing context. A new driver starts unprepared; only explicit lookup inspects retained originals.
    driver()?.stop();
    setConfirm(false); setRunConsent(false); setConfirmForgetKey(false); setError(null); setSourceChoice(source);
  };
  const goalBytes = () => new TextEncoder().encode(goal().trim()).byteLength;
  const entryLabel = () => ({
    formal_executor_setup: tr("目标已发布，可核对并登记本机执行身份", "Goal published. Review and register this browser executor"),
    formal_goal_offer: tr("给当前任务设定第一个目标", "Set the first goal for this task"),
    formal_goal_held: tr("目标发布已暂停，原件保留在本机", "Goal publication paused. Original retained locally"),
    formal_goal_rejected: tr("目标发布已被拒绝", "Goal publication rejected"),
    formal_goal_published: tr("目标已发布，尚未开始执行", "Goal published. Execution has not started"),
    formal_task_held: tr("创建已暂停，未发送的任务已保留在本机", "Creation paused. Your unsent task is saved on this device."), formal_task_rejected: tr("任务创建已被拒绝", "Task creation rejected"), formal_task_offer: tr("可为当前 Agent 创建任务", "You can create a task for this Agent"), formal_task_readonly: tr("任务已存在，仅可查看", "Existing task, view only"), needs_participant: tr("账号绑定待核对", "Account binding needs verification"), needs_task: tr("需要创建任务", "Task needs preparation"), needs_goal: tr("需要发布目标", "Goal needs publication"), ready: tr("账号任务已就绪", "Account task ready"), pending: browserGameDiagnostic(entryState()).category === "pending" ? tr("原件结果待确认", "Original result pending") : browserGameDiagnostic(entryState()).category === "history_unavailable" ? tr("原件历史暂不可核对", "Original history unavailable") : tr("原件结果尚未确认", "Original result unconfirmed"), unsent: tr("保留原件确定尚未发送", "Retained original has not been sent"), owner_mismatch: tr("玩家身份与原绑定不符", "Owner identity mismatch"), failed: tr("入口核对失败", "Entry inspection failed"), stopped: tr("入口准备已停止，请先只读核对原件", "Entry preparation stopped; inspect originals before continuing") })[entryState()?.state] || "—";
  const reason = (code) => {
    if (["device_model_unsupported", "device_model_not_ready", "device_model_unavailable", "device_model_failed", "device_context_limit"].includes(code)) return tr("设备模型未能完成任务。此适配器只检查英文输入输出；请核对模型能力、语言及本机资源，或明确改选手动/BYOK 后重新核对原件。不会自动回退。", "The on-device model could not complete this task. This adapter checks English input/output only. Review model support, language and device resources, or explicitly choose manual/BYOK and inspect originals. No automatic fallback.");
    if (["participant_registration_expired", "owner_operation_expired"].includes(code)) return tr("世界确认该原件已过期。保留原件并核对当前权限；不会自动替换或重发。", "The world confirmed that this original expired. Retain it and review current authority; it is not automatically replaced or resubmitted.");
    if (["participant_registration_rejected", "owner_operation_rejected"].includes(code)) return tr("世界拒绝了该登记或任务原件。请核对原账号玩家身份和任务权限；不会切换身份或替换原 Agent。", "The world rejected this registration or task original. Check the account's original owner identity and task authority; no identity or Agent is replaced.");
    if (code === "owner_goal_invalid") return tr("请输入不超过 8192 UTF-8 字节的任务目标。", "Enter a task goal of at most 8192 UTF-8 bytes.");
    if (["owner_mismatch", "participant_owner_mismatch"].includes(code)) return tr("本机玩家身份与账号原绑定不符。已停止；请恢复原身份后重试，不会替换原 Agent。", "This browser owner identity differs from the account binding. Restore the original identity; the existing Agent is not replaced.");
    if (code === "executor_takeover_confirmation_required" && entryState()?.formalInspection)
      return tr("任务已绑定其他执行身份。请回原设备核对，本机不能覆盖。", "This task already has an executor. Check the original device. This browser cannot replace it.");
    if (code === "executor_takeover_confirmation_required") return tr("当前已有其他执行方。核对任务后，勾选授权以明确切换到此浏览器。", "Another executor is bound. Review the task and explicitly confirm switching to this browser.");
    if (["operation_unknown", "operation_pending", "recovery_required", "participant_binding_required", "owner_operation_pending", "owner_response_unknown", "participant_registration_pending", "participant_response_unknown", "owner_original_conflict", "participant_original_conflict"].includes(code)) return tr("原件或绑定尚未确认。请只读核对；未知结果不能重发，也不能据最新快照判断未发生。", "An original operation or binding is unconfirmed. Use read-only lookup; do not resubmit or infer non-execution from a recent snapshot.");
    if (["task_fence_changed", "game_session_changed", "executor_not_bound", "task_unavailable"].includes(code)) return tr("任务、目标或执行权限已改变。已停止；重新核对实际任务与执行身份后再确认。", "Task, goal or executor authority changed. Stopped; review the actual task and executor again before confirming.");
    if (["page_paused", "stopped", "participant_stopped"].includes(code)) return tr("本页已暂停新决策。返回后先核对原件，再明确开始；已受理世界作业仍可能推进。", "New decisions are paused. Check originals before explicitly starting again; accepted world jobs may continue.");
    if (code === "legacy_migration_required") return tr("请部署方停用旧托管执行后再继续。结果未知的原件仍有可能已执行。", "Ask the deployment operator to disable hosted execution before continuing. An unknown original result may still mean the request was applied.");
    if (code === "legacy_state_unknown") return tr("无法确认旧托管执行已停用。请部署方核实后再开始浏览器运行。", "Hosted execution status is unknown. Ask the deployment operator to confirm it is disabled before starting a browser run.");
    if (code === "agent_busy") return tr("同一 Agent 已在另一个页面运行。本页不会自动接管。", "This Agent is running in another page. This page will not take over automatically.");
    if (String(code).includes("budget") || code === "run_time_limit") return tr("本轮预算或期限已到，不自动扩大或重置。", "This run's budget or deadline is exhausted; it is not automatically increased or reset.");
    return tr("游戏客户端操作未完成。请检查本机存储、登录、合法任务及当前部署支持；原件未知仍保持未知。", "The Game Client operation did not complete. Check browser storage, sign-in, the authorized task and deployment support; unknown originals stay unknown.");
  };
  const diagnosticMessage = (failure, operation) => {
    const detail = browserGameDiagnostic(failure, operation);
    const guidance = ({
      network: tr("网络请求未取得可验证结果；检查连接，写入结果仍可能未知。", "The network request produced no verified result. Check connectivity; a write outcome may still be unknown."),
      timeout: tr("请求期限已到；保留原件，仅核对已有结果。", "The request deadline elapsed. Retain originals and look up their results."),
      storage: tr("无法安全读取或保存本机原件。检查浏览器存储权限和空间。", "Local originals could not be read or saved safely. Check browser storage permissions and space."),
      proof: tr("客户端证明构建或校验失败。核对当前部署和原身份，不使用未验证响应。", "Client proof construction or validation failed. Check the deployment and original identity; unverified responses are not used."),
      permission: tr("登录或权限核对失败。恢复原登录身份并核对任务权限。", "Sign-in or authority verification failed. Restore the original identity and review task authority."),
      deployment: tr("当前部署或协议能力不可用。请部署方核对 Game Client 支持。", "Deployment or protocol capability is unavailable. Ask the operator to check Game Client support."),
      history_unavailable: tr("无法核对原件历史；这不代表未执行或被拒绝。保留原件，不自动重发。", "Original history cannot be verified. This does not mean non-execution or rejection. Retain the original; it is not automatically resubmitted."),
      pending: tr("原件结果待确认；仅只读核对，不自动重发。", "The original result is pending. Use read-only lookup; it is not automatically resubmitted."),
    })[detail.category] || reason(detail.code);
    const operationLabel = ({ entry_inspect: tr("核对账号入口", "Inspect account entry"), entry_lookup: tr("核对入口原件", "Look up entry originals"), entry_prepare: tr("准备账号入口", "Prepare account entry"), protocol_load: tr("加载客户端协议", "Load client protocol"), game_session: tr("浏览器执行会话", "Browser execution session"), executor_inspect: tr("核对当前任务", "Inspect current task"), executor_prepare: tr("登记执行身份", "Register executor"), executor_start: tr("启动 Agent", "Start Agent"), executor_recover: tr("核对执行原件", "Look up execution originals"), executor_forget: tr("忘记本机 Key", "Forget local key") })[operation] || tr("游戏客户端操作", "Game Client operation");
    return {
      guidance: `${detail.code === "operation_unknown" ? `${reason(detail.code)} ` : ""}${guidance}`,
      technical: `[${operationLabel}: ${detail.stage}; code=${detail.code}; category=${detail.category}${detail.httpStatus ? `; HTTP=${detail.httpStatus}` : ""}${detail.serverCode ? `; server=${detail.serverCode}` : ""}${detail.causeCode ? `; cause=${detail.causeCode}` : ""}]`,
    };
  };
  const showFailure = (failure, operation) => setError(diagnosticMessage(failure, operation));
  function refresh() {
    const previousPhase = state()?.phase;
    const value = driver()?.snapshot(); setState(value || null);
    if (value?.code && !["original_action_committed", "original_action_rejected", "original_action_expired"].includes(value.code)) showFailure(value, "game_session");
    else if (value?.code === null && previousPhase !== value?.phase && ["inspected", "ready"].includes(value?.phase)) setError(null);
  }
  const ownerKey = (owner) => owner?.identityId || owner?.publicKey || "";
  const trustKey = (trusted) => JSON.stringify(trusted || null);
  const installedSigner = (owner, captured) => ({ publicKeyHex: owner.publicKey,
    sign: async (bytes) => { if (!alive || captured !== entryKey) throw new Error("game_session_changed"); const signature = await owner.sign(bytes); if (!alive || captured !== entryKey) throw new Error("game_session_changed"); return signature; } });
  const acceptEntry = (value, captured, operation = "entry_inspect") => {
    if (!alive || captured !== entryKey) return;
    if (value?.formalTask || entryState()?.formalTask) {
      setEntryConsent(false);
      if (value?.formalGoal) {
        if (value.goal) setGoal(value.goal);
      } else {
        setGoal("");
      }
    }
    setEntryState(value);
    if (value?.state === "unsent" && value.goal) { setGoal(value.goal); setEntryConsent(false); }
    if (value?.code) showFailure(value, operation); else setError(null);
    if (value?.state === "ready" && value.agentId) setProjectionPending(props.onCanonicalAgent?.(value.agentId) === false);
  };
  function openEntry({ accountId, owner, trusted }, resetGoal = false) {
    entryKey = `${entryIdentityKey}:${++entryGeneration}`;
    entryController?.abort(); entry()?.dispose?.(); setEntry(null); setEntryState(null);
    setSourceChoice(null); setEntryConsent(false); if (resetGoal) setGoal(props.firstSession ? tr("了解材料、电力和授权，建成第一座冶炼厂，完成一批铁锭生产，再由我决定下一步。", "Understand materials, electricity and authority; build my first smelter, complete one iron-ingot batch, then let me choose the next step.") : ""); setProjectionPending(false); setError(null);
    if (!accountId || !owner || !trusted) { setEntryBusy(false); return; }
    const captured = entryKey, controller = new AbortController(); entryController = controller; setEntryBusy(true);
    void (async () => {
      let operation = "protocol_load";
      try {
        const codec = await (props.protocolLoader || loadBrowserGameProtocol)();
        if (!alive || captured !== entryKey) return;
        operation = "entry_inspect";
        const ownerEntry = (props.createOwnerEntry || createBrowserOwnerEntry)({ config: trusted, codec, accountId,
          ownerSigner: installedSigner(owner, captured), signal: controller.signal, isCurrent: () => alive && captured === entryKey });
        setEntry(ownerEntry);
        acceptEntry(await ownerEntry.inspect(), captured);
      } catch (failure) { if (alive && captured === entryKey) { setEntryState({ state: "failed" }); showFailure(operation === "protocol_load" ? { code: "game_protocol_unavailable" } : failure, operation); } }
      finally { if (alive && captured === entryKey) setEntryBusy(false); }
    })();
  }
  function stopEntry() {
    entryKey = `stopped:${++entryGeneration}`;
    entryController?.abort(); entry()?.dispose?.(); setEntry(null); setEntryBusy(false);
    setEntryConsent(false); setConfirm(false); setRunConsent(false); setConfirmForgetKey(false); setProjectionPending(false);
    driver()?.stop(); setEntryState({ state: "stopped" });
  }
  const resumeEntryReadOnly = () => openEntry({ accountId: read(props.accountId), owner: read(props.ownerSigner), trusted: config() });
  createEffect(() => {
    const accountId = read(props.accountId), owner = read(props.ownerSigner), trusted = config();
    const key = `${accountId || ""}:${ownerKey(owner)}:${trustKey(trusted)}`;
    if (key === entryIdentityKey) return;
    entryIdentityKey = key; openEntry({ accountId, owner, trusted }, true);
  });
  createEffect(() => {
    const accountId = read(props.accountId), selectedAgent = read(props.agentId), owner = read(props.ownerSigner), trusted = config();
    const canonicalAgent = entryState()?.state === "ready" || entryState()?.formalInspection ? entryState().agentId : null;
    // A Viewer target change invalidates the prior executor confirmation even
    // while the signed canonical participant remains this account's target.
    const source = modelSource();
    const key = `${entryState()?.state}:${entryKey}:${canonicalAgent || ""}:${selectedAgent || ""}:${source}`;
    if (key === contextKey) return;
    contextKey = key; unsubscribe?.(); setConfirm(false); setRunConsent(false); setConfirmForgetKey(false);
    const old = driver();
    if (old) old.dispose();
    if (previousAccount !== accountId) {
      const logout = previousModelLogout; previousModelLogout = null;
      if (logout) void Promise.resolve().then(logout).catch(() => { if (alive && contextKey === key) showFailure({ code: "storage_write_failed" }, "game_session"); });
    }
    previousAccount = accountId; setDriver(null); setState(null);
    if (!accountId || !canonicalAgent || !owner || !trusted) return;
    try {
      const captured = contextKey, capturedEntry = entryKey;
      const signer = installedSigner(owner, capturedEntry);
      const session = (props.createSession || createBrowserGameSession)({ config: trusted, formalOnly: entryState()?.formalInspection === true, modelSource: source, accountId, agentId: canonicalAgent, ownerSigner: signer, isCurrent: () => alive && captured === contextKey && capturedEntry === entryKey });
      // The first-session screen disposes this driver before it can know
      // whether re-verification is a logout, an account change or a refresh.
      const existingLogout = source !== "device" && session.modelSession?.logout;
      if (byokEnabled() || existingLogout) {
        // Preserve the previous model-session logout hook, even if this driver has no active paid route.
        // When manual/device is selected, forget any retained BYOK key via its account store.
        previousModelLogout = existingLogout
          ? () => session.modelSession.logout()
          : () => (props.createModelStore || createBrowserModelStore)({ accountId }).clear();
        props.onModelLogoutReady?.(previousModelLogout);
      }
      setDriver(session); unsubscribe = session.subscribe(refresh); refresh();
    } catch { showFailure({ code: "game_configuration_invalid" }, "game_session"); }
  });
  const createTask = async () => {
    if (entryBusy() || !entry() || !entryState()?.formalTask) return;
    const captured = entryKey, approved = entryState(); setEntryBusy(true); setError(null);
    try { acceptEntry(await entry().createTask({ approved, consent: true }), captured, "entry_prepare"); }
    catch (failure) {
      if (alive && captured === entryKey) { setEntryState({ state: "failed", formalTask: true }); showFailure(failure, "entry_prepare"); }
    } finally { if (alive && captured === entryKey) setEntryBusy(false); }
  };
  const publishFirstGoal = async () => {
    const approved = entryState();
    if (!approved?.formalGoal || !entryConsent() || entryBusy() || !entry() || !goal().trim() || goalContentBytes(goal()) > 4096) return;
    const captured = entryKey;
    setEntryBusy(true); setEntryConsent(false); setError(null);
    try { acceptEntry(await entry().publishFirstGoal({ approved, goal: goal().trim(), consent: true }), captured, "entry_prepare"); }
    catch (failure) {
      if (alive && captured === entryKey) {
        setEntryState({ state: "failed", formalTask: true }); showFailure(failure, "entry_prepare");
      }
    } finally { if (alive && captured === entryKey) setEntryBusy(false); }
  };
  const prepareEntry = async (continuation = false) => {
    if (!entryConsent() || entryBusy() || !entry() || goalBytes() > 8192) return;
    const captured = entryKey, ownerEntry = entry(); setEntryBusy(true); setEntryConsent(false); setError(null);
    try { acceptEntry(await (continuation ? ownerEntry.continueOriginal({ goal: goal().trim(), consent: true }) : ownerEntry.prepare({ goal: goal().trim(), consent: true })), captured, "entry_prepare"); }
    catch (failure) { if (alive && captured === entryKey) showFailure(failure, "entry_prepare"); }
    finally { if (alive && captured === entryKey) setEntryBusy(false); }
  };
  const modelReady = () => {
    state(); const model = driver()?.modelSession?.snapshot();
    return model?.checked === true && (modelSource() === "device"
      ? model.source === "device" && model.phase === "ready" && !model.stopped : model.hasKey === true);
  };
  const act = async (action, operation = "game_session") => {
    const captured = contextKey, current = driver(); setError(null); setRunConsent(false);
    let failure;
    try { await action(current); } catch (error) { failure = error; }
    finally { if (alive && captured === contextKey) { refresh(); if (failure) showFailure(failure, operation); } }
  };
  onCleanup(() => { alive = false; contextKey = null; entryKey = null; entryController?.abort(); entry()?.dispose?.(); unsubscribe?.(); driver()?.dispose(); });
  return <section class="stack" style="overflow-wrap:anywhere;min-width:0" aria-label={byokEnabled() ? tr("浏览器自带模型 Agent", "Browser BYOK Agent") : tr("浏览器游戏", "Browser game")}>
    <Show when={config()} fallback={<p role="status">{tr("此部署尚未启用浏览器 Game Client。不会收集本地模型 Key。", "This deployment has not enabled the browser Game Client. Model keys are not collected.")}</p>}>
      <Show when={read(props.accountId) && read(props.ownerSigner)} fallback={<p role="status">{tr("先登录并恢复本机玩家身份，才能准备游戏任务。", "Sign in and restore your browser owner identity before preparing a game task.")}</p>}>
        <p>{tr("先核对本账号的游戏权限。首次登记才创建玩家和 Agent；已有绑定由世界核对并复用，身份不符时停止。不会自动登记执行方或启动模型。", "Verify this account's game permissions. First registration creates the player and Agent; the world reuses an existing binding and rejects a different owner. This does not register an executor or start a model.")}</p>
        <p role="status">{tr("账号入口状态", "Account entry state")}: {entryBusy() ? tr("只读核对或处理原件中", "Checking entry or original operation") : entryLabel()}</p>
        <button type="button" disabled={(!entry() && !entryBusy()) || entryState()?.state === "stopped"} onClick={stopEntry}>{tr("停止入口准备", "Stop entry preparation")}</button>
        <Show when={entryState()?.state === "stopped"}><p role="status">{tr("已取消后续入口写入。已经发送的原件仍可能生效；重新打开后仅只读核对，不自动重发或继续准备。", "Further entry writes are cancelled. Already submitted originals may still commit. Reopen with read-only inspection; preparation is never automatically resumed or resubmitted.")}</p><button type="button" onClick={resumeEntryReadOnly}>{tr("重新打开并只读核对入口原件", "Reopen and inspect entry originals")}</button></Show>
        <Show when={entryState()?.agentId}><p>{tr("实际绑定 Agent", "Canonical Agent")}: {entryState()?.agentId} · Task={entryState()?.taskId || "—"}</p></Show>
        <Show when={projectionPending()}><p role="status">{tr("世界已确认实际 Agent，Viewer 投影仍待同步；以下操作使用上方正式绑定。", "The world confirmed the canonical Agent; the Viewer projection is still syncing. Operations below use the confirmed binding above.")}</p></Show>
        <Show when={entry() && entryState()?.state !== "ready"}>
          <Show when={entryState()?.formalTask}>
            <Show when={entryState().formalGoal}>
              <label>{tr("任务目标", "Task goal")}<textarea aria-label={tr("任务目标", "Task goal")} value={goal()}
                placeholder={tr("例如，在当前工厂准备第一批铁锭", "For example, prepare a first batch of iron ingots")}
                disabled={entryBusy() || Boolean(entryState()?.goal)} onInput={event => { setGoal(event.currentTarget.value); setEntryConsent(false); }} /></label>
              <p role="status">{tr("含格式的目标字节数", "Encoded goal bytes")} {goalContentBytes(goal())} / 4096</p>
              <label><input type="checkbox" checked={entryConsent()} disabled={entryBusy()} onChange={event => setEntryConsent(event.currentTarget.checked)} />
                {tr("我确认将目标正文保留在本机和主节点的私有存储中，仅公开目标引用。发布不会启动生产。", "Keep the goal text on this device and in private storage on the primary node. Publish only its reference. This does not start production.")}</label>
              <button type="button" aria-busy={entryBusy() ? "true" : undefined} aria-describedby={(!entryBusy() && (!entryConsent() || !goal().trim() || goalContentBytes(goal()) > 4096)) ? formalGoalHintId : undefined} disabled={entryBusy() || !entryConsent() || !goal().trim() || goalContentBytes(goal()) > 4096} onClick={() => void publishFirstGoal()}>
                {entryState().goal ? tr("继续发布原目标", "Continue with retained goal") : tr("发布任务目标", "Publish task goal")}
              </button>
              <Show when={!entryBusy() && (!entryConsent() || !goal().trim() || goalContentBytes(goal()) > 4096)}>
                <p id={formalGoalHintId} class="model-connection-panel__hint" data-testid="byok-formal-goal-hint">
                  {!goal().trim()
                    ? tr("请先填写上方任务目标，并勾选私有存储确认项。", "Enter a task goal above and check the private storage confirmation box first.")
                    : goalContentBytes(goal()) > 4096
                      ? tr("任务目标超出 4096 字节上限，请精简后再发布。", "Task goal exceeds the 4096-byte limit; shorten it before publishing.")
                      : tr("请先勾选上方私有存储确认项，再发布任务目标。", "Check the private storage confirmation box above to publish the task goal.")}
                </p>
              </Show>
            </Show>
            <Show when={!entryState().formalGoal && entryState()?.state === "formal_task_readonly"}>
              <p>{tr("正式地图暂未开放目标发布与生产。", "Goal publication and production are unavailable on this map.")}</p>
            </Show>
            <Show when={!entryState().formalGoal && (entryState()?.state === "formal_task_offer" || entryState()?.state === "unsent")}>
              <button type="button" aria-busy={entryBusy() ? "true" : undefined} disabled={entryBusy()} onClick={() => void createTask()}>{entryState()?.state === "unsent" ? tr("继续发送原任务", "Send retained task") : tr("为当前 Agent 创建任务", "Create task for this Agent")}</button>
            </Show>
          </Show>
          <Show when={entryState() && !entryState().formalTask}>
            <label>{tr("任务目标", "Task goal")}<textarea aria-label={tr("任务目标", "Task goal")} value={goal()} maxlength="8192" disabled={entryBusy() || Boolean(entryState()?.state === "unsent" && entryState()?.goal)} onInput={(event) => { setGoal(event.currentTarget.value); setEntryConsent(false); }} /></label>
            <p role="status">{tr("目标按 UTF-8 字节计量", "Goal size in UTF-8 bytes")}: {goalBytes()} / 8192</p>
            <label><input type="checkbox" checked={entryConsent()} disabled={entryBusy() || ["failed", "owner_mismatch", "pending"].includes(entryState()?.state)} onChange={(event) => setEntryConsent(event.currentTarget.checked)} />{tr("确认使用当前本机玩家身份登记或核对本账号原绑定，仅为缺失任务或目标使用上述目标；已有任务目标保持原状，原绑定不符时停止，不替换 Agent。", "Confirm registration or verification of this account's binding with the current browser owner identity and use this goal only for a missing Task or goal. Preserve an existing task goal. Stop on an owner mismatch; never replace the Agent.")}</label>
            <button type="button" aria-busy={entryBusy() ? "true" : undefined} aria-describedby={(entryState()?.state !== "unsent" && (entryBusy() || !entryConsent() || !goal().trim() || goalBytes() > 8192 || ["failed", "owner_mismatch", "pending"].includes(entryState()?.state))) ? prepareEntryHintId : undefined} disabled={entryBusy() || !entryConsent() || !goal().trim() || goalBytes() > 8192 || ["failed", "owner_mismatch", "pending", "unsent"].includes(entryState()?.state)} onClick={() => void prepareEntry()}>{tr("准备玩家、Agent 与任务", "Prepare player, Agent and Task")}</button>
            <Show when={entryState()?.state !== "unsent" && (entryBusy() || !entryConsent() || !goal().trim() || goalBytes() > 8192 || ["failed", "owner_mismatch", "pending"].includes(entryState()?.state))}>
              <p id={prepareEntryHintId} class="model-connection-panel__hint" data-testid="byok-prepare-entry-hint">
                {["failed", "owner_mismatch", "pending"].includes(entryState()?.state)
                  ? tr("当前入口存在未确认或冲突状态，请先只读核对账号入口原件。", "Entry has an unconfirmed or mismatched state; inspect account entry originals first.")
                  : !goal().trim()
                    ? tr("请先填写上方任务目标，并勾选身份与目标确认项。", "Enter a task goal above and check the identity confirmation box first.")
                    : goalBytes() > 8192
                      ? tr("任务目标超出 8192 字节上限，请精简后再继续。", "Task goal exceeds the 8192-byte limit; shorten it before continuing.")
                      : tr("请勾选上方身份与目标确认项后再准备入口。", "Check the identity and goal confirmation box above to enable preparation.")}
              </p>
            </Show>
            <Show when={entryState()?.state === "unsent"}>
              <p role="status">{tr("可靠本机记录证明此原件尚未进入发送边界。确认当前身份和目标后，可继续发送同一原件；只读核对不会发送。可能已发送的原件仍只能查询。", "A durable local record confirms this original has not reached the send boundary. Confirm the current identity and goal to continue with the same original. Read-only lookup never sends it; possibly sent originals remain lookup-only.")}</p>
              <button type="button" aria-busy={entryBusy() ? "true" : undefined} disabled={entryBusy() || !entryConsent() || !goal().trim() || goalBytes() > 8192} onClick={() => void prepareEntry(true)}>{tr("继续发送保留的原件", "Continue sending the retained original")}</button>
            </Show>
          </Show>
          <button type="button" aria-busy={entryBusy() ? "true" : undefined} disabled={entryBusy()} onClick={() => { const captured = entryKey; setEntryBusy(true); void entry().inspect().then((value) => acceptEntry(value, captured, "entry_lookup")).catch((failure) => { if (alive && captured === entryKey) { if (entryState()?.formalTask) setEntryState({ state: "failed", formalTask: true }); showFailure(failure, "entry_lookup"); } }).finally(() => { if (alive && captured === entryKey) setEntryBusy(false); }); }}>{tr("只读核对账号入口原件", "Look up account entry originals")}</button>
        </Show>
      </Show>
      <Show keyed when={props.firstSession && props.delegationPins && entryState()?.state === "ready" && entryState()}>
        {ready => <BrowserFirstDelegation tr={tr} accountId={read(props.accountId)} config={config()}
          ownerKey={read(props.ownerSigner).publicKey} entry={entry()} approved={ready} />}
      </Show>
      <Show keyed when={driver()}>
        <label>{tr("AI 接入方式", "AI connection")}
          <select value={modelSource()} onChange={event => chooseSource(event.currentTarget.value)}>
            <option value="manual">{tr("手动（无需 AI）", "Manual (no AI)")}</option>
            <option value="device">{tr("设备本地 AI", "On-device AI")}</option>
            <Show when={byokEnabled()}><option value="byok">{tr("自带模型 Key (BYOK)", "Bring your own key (BYOK)")}</option></Show>
          </select>
        </label>
        <p>{tr("切换先停止旧执行，本机保留原任务与请求。请只读核对原件并重新确认；不会自动重发或改用其他模型。", "Switching stops the previous executor. The task and originals are retained. Inspect originals and confirm again; no resubmission or automatic model fallback.")}</p>
        <p>{tr("实际执行入口：当前浏览器。模型 Key 不授予游戏权限；下面的执行身份登记仅复用上方已确认的玩家/Agent/Task，不创建新的 Agent。", "Execution location: this browser. A model key grants no game authority. Executor registration below reuses the confirmed player, Agent and Task above; it creates no Agent.")}</p>
        <Show when={state()?.fence}>
          {(fence) => (
            <div role="status" data-testid="byok-verified-task-summary">
              <Show when={state()?.goal}><p>{state()?.goal}</p></Show>
              <details class="diagnostic" data-testid="byok-fence-diagnostics">
                <summary>{tr("已核对任务围栏摘要", "Verified task fence summary")}</summary>
                <code>{`world=${fence().world_id} · owner=${fence().owner_binding} · Agent=${fence().agent_id} · Task=${fence().task_id} · goal=${fence().active_goal_reference?.goal_ref || "—"} · executor=${fence().executor_binding?.executor_public_key || "—"}`}</code>
              </details>
            </div>
          )}
        </Show>
        <button type="button" disabled={["running", "preparing"].includes(state()?.phase)} onClick={() => { setConfirm(false); void act((session) => session.prepare({ inspectOnly: true }), "executor_inspect"); }}>{tr("只读核对当前任务", "Inspect current task")}</button>
        <Show when={!entryState()?.formalInspection || entryState()?.state === "formal_executor_setup"}>
        <label><input type="checkbox" checked={confirm()} onChange={(event) => setConfirm(event.currentTarget.checked)} disabled={!state()?.fence || ["running", "preparing"].includes(state()?.phase)} />{entryState()?.formalInspection ? tr("确认任务并首次登记本机执行身份，不接管其他设备。", "Confirm this task and register this browser without replacing another executor.") : tr("确认核对既有任务并授权此浏览器执行身份；若已有其他执行方，明确同意切换。", "Confirm the existing task and authorize this browser executor; explicitly switch if another executor is bound.")}</label>
        <button type="button" aria-describedby={(!["running", "preparing"].includes(state()?.phase) && (!state()?.fence || !confirm())) ? registerExecutorHintId : undefined} disabled={!state()?.fence || !confirm() || ["running", "preparing"].includes(state()?.phase)} onClick={() => { const confirmedFence = state()?.fence; setConfirm(false); void act((session) => session.prepare({ takeover: !entryState()?.formalInspection, confirmedFence }), "executor_prepare"); }}>{tr("核对任务并登记执行身份", "Check task and register executor")}</button>
        <Show when={!["running", "preparing"].includes(state()?.phase) && (!state()?.fence || !confirm())}>
          <p id={registerExecutorHintId} class="model-connection-panel__hint" data-testid="byok-register-executor-hint">
            {!state()?.fence
              ? tr("请先点击「只读核对当前任务」获取已核对任务围栏，再确认登记执行身份。", "Click Inspect current task first to load the verified task fence before registering this browser executor.")
              : tr("请勾选上方执行身份确认项，再完成本机执行身份登记。", "Check the executor confirmation box above to register this browser executor.")}
          </p>
        </Show>
        </Show>
        <Show when={state()?.phase === "formal_bound"}>
          <p role="status">{tr("已核对本机执行身份。当前可查看正式起步方案，生产操作尚未开放。", "Browser executor verified. Starter details are available. Production is still disabled.")}</p>
        </Show>
        <Show when={props.firstSession}><BrowserFirstSessionPane formalOnly={entryState()?.formalInspection} locale={props.locale} driver={driver} state={state} /></Show>
        <Show when={modelSource() === "byok" && byokEnabled()}>
          <BrowserModelConnectionPanel locale={props.locale} accountId={props.accountId} executionReady={() => state()?.ready === true} session={() => driver()?.modelSession} onStop={() => driver()?.stop()} />
        </Show>
        <Show when={modelSource() === "device"}>
          <BrowserDeviceModelPanel locale={props.locale} executionReady={() => state()?.ready === true} session={() => driver()?.modelSession} onStop={() => driver()?.stop()} />
        </Show>
        <Show when={modelSource() !== "manual" && !props.firstSession && !entryState()?.formalInspection}>
        <label><input type="checkbox" checked={runConsent()} onChange={(event) => setRunConsent(event.currentTarget.checked)} disabled={!state()?.ready || state()?.phase === "running"} />{modelSource() === "device" ? tr("确认上述实际 Agent、任务和目标；仅使用已安装模型的设备资源。每轮最多 8 次、131072 UTF-8 字节预留、120 秒。", "Confirm the actual Agent, Task and goal. Use only installed on-device model resources: at most 8 calls, 131072 reserved UTF-8 bytes and 120 seconds per run.") : tr("确认上述实际 Agent、任务和目标；开始后供应商账户计费。检查与执行共享本站账号最多 8 次调用、131072 token；每次执行输出最多 512 token，本轮 120 秒。", "Confirm the actual Agent, Task and goal above. Starting charges your provider account. Checks and execution share an account limit of 8 calls and 131072 reserved tokens. Each execution call allows 512 output tokens; this run lasts 120 seconds.")}</label>
        <Show when={state()?.phase !== "running" && (!state()?.ready || !modelReady() || !runConsent())}>
          <p id={startAgentHintId} class="model-connection-panel__hint" data-testid="byok-start-agent-hint">
            {!state()?.ready
              ? tr("请先只读核对当前任务并完成本机执行身份登记。", "Inspect the current task and register this browser executor first.")
              : !modelReady()
                ? tr("请先在模型连接面板保存密钥并通过一次连接测试（或检查设备本地模型就绪）。", "Save an API key and pass one connectivity check (or verify on-device model readiness) first.")
                : tr("请勾选上方计费与预算确认项后再启动。", "Check the billing and run-limit confirmation box above to enable starting.")}
          </p>
        </Show>
        <div class="model-connection-panel__actions">
          <button type="button" aria-describedby={(state()?.phase !== "running" && (!state()?.ready || !modelReady() || !runConsent())) ? startAgentHintId : undefined} disabled={!runConsent() || !state()?.ready || !modelReady() || state()?.phase === "running"} onClick={() => void act((session) => session.start({ modelConfirmed: true }), "executor_start")}>{tr("确认开始 Agent", "Confirm Agent start")}</button>
        </div></Show>
        <div class="model-connection-panel__actions">
          <button type="button" onClick={() => driver()?.stop()}>{tr("停止新决策", "Stop new decisions")}</button>
          <button type="button" disabled={["unprepared", "stopped", "running", "preparing"].includes(state()?.phase)} onClick={() => void act((session) => session.recover(), "executor_recover")}>{tr("只读核对原件", "Look up original operations")}</button>
          <Show when={modelSource() === "byok" && byokEnabled()}>
            <Show
              when={confirmForgetKey()}
              fallback={<button type="button" onClick={() => setConfirmForgetKey(true)}>{tr("忘记本机 Key", "Forget local key")}</button>}
            >
              <button type="button" data-testid="byok-confirm-forget-local-key" onClick={() => { setConfirmForgetKey(false); void act((session) => session.forget(), "executor_forget"); }}>{tr("确认清除本机密钥", "Confirm forget key")}</button>
              <button type="button" data-testid="byok-cancel-forget-local-key" onClick={() => setConfirmForgetKey(false)}>{tr("取消", "Cancel")}</button>
            </Show>
          </Show>
        </div>
        <p role="status">{tr("运行状态", "Execution state")}: {state()?.phase || "—"}</p>
      </Show>
    </Show>
    <Show when={error()}>
      {(err) => (
        <div role="alert" data-testid="byok-surface-alert">
          <p data-testid="byok-alert-guidance">{err().guidance}</p>
          <small class="feedback-detail" data-testid="byok-alert-diagnostics">
            <code>{err().technical}</code>
          </small>
          <div class="model-connection-panel__actions">
            <button
              type="button"
              data-testid="byok-alert-dismiss"
              onClick={() => setError(null)}
            >
              {tr("关闭提示", "Dismiss alert")}
            </button>
          </div>
        </div>
      )}
    </Show>
  </section>;
}
