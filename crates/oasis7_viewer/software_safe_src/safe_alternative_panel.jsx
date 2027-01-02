import { tr } from "./viewer_i18n.js";
import {
  alternativeAuthorityLabel,
  alternativeBlockerLabel,
  alternativeOutcomeLabel,
  alternativePosition,
  alternativeRiskLabel,
  alternativeScopeLabel,
  alternativeStatusLabel,
} from "./safe_alternative_display.js";
import { ensureSafeAlternativeStyles } from "./safe_alternative_styles.js";
import { For, Show, createSignal, createUniqueId } from "solid-js";
import { createKeyedActionStore } from "./domain_models/keyed_action_store.js";
import {
  selectSafeAlternativeDraft,
  selectSafeAlternativeState,
  updateSafeAlternativeDraftIntent,
} from "./domain_models/viewer_state_selectors.js";


export function hasActiveSafeAlternativeState(coreObj) {
  const ui = coreObj?.state?.safeAlternative;
  if (!ui) return false;
  if (ui.record || ui.error || ui.outcome) return true;
  const st = String(ui.status || "").trim().toLowerCase();
  return (
    st === "pending"
    || st === "proposing"
    || st === "awaiting_confirmation"
    || st === "rejected"
    || st === "expired"
    || st === "unknown"
  );
}

const SAFE_ALT_ACTION_KEY = "safe_alternative::command";

const SAMPLE_WAYPOINTS_JSON = '[{"x_cm":120000,"y_cm":180000,"z_cm":0},{"x_cm":360000,"y_cm":240000,"z_cm":0}]';

export function SafeAlternativePanel(props) {
  ensureSafeAlternativeStyles();
  const uid = createUniqueId();
  const waypointsInputId = `safe-alt-waypoints-${uid}`;
  const statusId = `safe-alt-status-${uid}`;
  const compareHintId = `safe-alt-compare-hint-${uid}`;
  const executeHintId = `safe-alt-execute-hint-${uid}`;
  let declineCancelBtnRef = null;
  let abortCancelBtnRef = null;
  const [confirmCancel, setConfirmCancel] = createSignal(false);
  const openCancelConfirm = () => {
    setConfirmCancel(true);
    queueMicrotask(() => { if (abortCancelBtnRef?.isConnected) abortCancelBtnRef.focus(); });
  };
  const abortCancelConfirm = () => {
    setConfirmCancel(false);
    queueMicrotask(() => { if (declineCancelBtnRef?.isConnected) declineCancelBtnRef.focus(); });
  };
  const initialDraft = selectSafeAlternativeDraft(props.core);
  const [goal, setGoalSignal] = createSignal(String(initialDraft.goal || ""));
  const [waypoints, setWaypointsSignal] = createSignal(String(initialDraft.waypoints || ""));
  const [arrival, setArrivalSignal] = createSignal(String(initialDraft.arrival || ""));
  const actionStore = createKeyedActionStore();
  const setGoal = (v) => { const s = String(v ?? ""); updateSafeAlternativeDraftIntent({ goal: s }, props.core); setGoalSignal(s); };
  const setWaypoints = (v) => { const s = String(v ?? ""); updateSafeAlternativeDraftIntent({ waypoints: s }, props.core); setWaypointsSignal(s); if (actionStore.lastError()) actionStore.clearLastError(); };
  const setArrival = (v) => { const s = String(v ?? ""); updateSafeAlternativeDraftIntent({ arrival: s }, props.core); setArrivalSignal(s); };
  const error = () => actionStore.lastError();
  const hasError = () => Boolean(error() || ui()?.error);
  const locale = () => {
    const raw = typeof props.locale === "function" ? props.locale() : (props.locale ?? "en");
    return String(raw || "en").trim().toLowerCase().startsWith("zh") ? "zh" : "en";
  };
  const ui = () => selectSafeAlternativeState(props.core);
  const isBusy = () => actionStore.isBusy(SAFE_ALT_ACTION_KEY) || Boolean(ui()?.busy);
  const run = (fn) => {
    if (isBusy()) return;
    return actionStore.run(SAFE_ALT_ACTION_KEY, fn, {
      formatThrownError: (e) => (e instanceof Error ? e.message : String(e)),
    });
  };
  const op = (operation, data) => props.core.safeAlternative.command({ operation, data });
  const expiry = () => Number(props.core.state.logicalTime) + 100;
  const fillSampleWaypoints = () => setWaypoints(SAMPLE_WAYPOINTS_JSON);
  const appendWaypoint = () => {
    let list = [];
    const raw = waypoints().trim();
    if (raw) {
      try {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) list = parsed.slice(0, 8);
      } catch {
        list = [];
      }
    }
    if (list.length >= 8) return;
    const step = list.length + 1;
    setWaypoints(JSON.stringify([...list, { x_cm: step * 120000, y_cm: step * 180000, z_cm: 0 }]));
  };
  const propose = () => {
    let points;
    try {
      points = JSON.parse(waypoints());
    } catch {
      throw new Error(tr(
        locale(),
        "途经点坐标格式无效，请填写 1 到 8 个坐标对象组成的数组（可点击「填入示例」快速生成）。",
        "Invalid waypoint JSON format. Enter an array of 1 to 8 coordinate objects, or use Fill sample.",
      ));
    }
    if (!Array.isArray(points) || !points.length || points.length > 8) {
      throw new Error(tr(locale(), "请输入 1 到 8 个途经点坐标", "Enter 1 to 8 waypoint coordinates"));
    }
    return op("propose", {
      request_id: crypto.randomUUID(),
      original: {
        goal: goal(),
        waypoints: points,
        arrival_tick: arrival().trim() ? Number(arrival()) : null,
      },
      valid_until_tick: expiry(),
    });
  };
  const isActive = () => hasActiveSafeAlternativeState(props.core);
  return (
    <details class="safe-alternative-panel" data-safe-alt-active={isActive() ? "true" : "false"} open={isActive() ? true : undefined}>
      <summary>{tr(locale(), "安全移动替代", "Safe movement alternatives")}</summary>
      <div class="safe-alternative-panel__body">
        <p data-testid="safe-alt-compact-intro">
          {tr(
            locale(),
            "不支持途经点与定时到达；先对比直达替代方案，再独立确认并执行（预览无副作用）。",
            "Waypoints and arrival timing are unsupported; compare a direct move, then confirm and execute (preview has no world effect).",
          )}
        </p>
        <label>
          {tr(locale(), "原目标", "Original goal")}
          <input
            placeholder={tr(locale(), "输入本次移动意图或目标地点", "Describe the intended destination or move goal")}
            value={goal()}
            onInput={(e) => setGoal(e.currentTarget.value)}
          />
        </label>
        <div class="safe-alternative-panel__field">
          <div class="safe-alternative-panel__field-head">
            <label for={waypointsInputId}>{tr(locale(), "途经点坐标", "Waypoint coordinates")}</label>
            <div class="safe-alternative-panel__helper-bar">
              <button
                type="button"
                class="safe-alternative-panel__btn--helper"
                data-testid="safe-alt-fill-sample-waypoints"
                disabled={isBusy()}
                onClick={fillSampleWaypoints}
              >
                {tr(locale(), "填入示例", "Fill sample")}
              </button>
              <button
                type="button"
                class="safe-alternative-panel__btn--helper"
                data-testid="safe-alt-append-waypoint"
                disabled={isBusy()}
                onClick={appendWaypoint}
              >
                {tr(locale(), "追加坐标点", "Add waypoint")}
              </button>
            </div>
          </div>
          <textarea
            id={waypointsInputId}
            rows="2"
            placeholder={'[{"x_cm":0,"y_cm":0,"z_cm":0},{"x_cm":1,"y_cm":0,"z_cm":0}]'}
            value={waypoints()}
            aria-invalid={error() ? "true" : undefined}
            aria-describedby={error() ? statusId : undefined}
            onInput={(e) => setWaypoints(e.currentTarget.value)}
          />
        </div>
        <label>
          {tr(locale(), "期望到达步（可选）", "Requested arrival tick (optional)")}
          <input type="number" value={arrival()} onInput={(e) => setArrival(e.currentTarget.value)} />
        </label>
        <div class="safe-alternative-panel__actions safe-alternative-panel__actions--split">
          <button
            type="button"
            class="safe-alternative-panel__btn--primary"
            onClick={() => run(propose)}
            aria-busy={isBusy() ? "true" : undefined}
            aria-describedby={ui()?.status === "unknown" ? compareHintId : undefined}
            disabled={ui()?.status === "unknown" || isBusy()}
          >
            {tr(locale(), "比较替代方案", "Compare alternatives")}
          </button>
          <div class="safe-alternative-panel__recovery-group">
            <button type="button" aria-busy={isBusy() ? "true" : undefined} disabled={isBusy()} onClick={() => run(() => props.core.safeAlternative.recover())}>
              {tr(locale(), "恢复原命令", "Recover original command")}
            </button>
            <button type="button" aria-busy={isBusy() ? "true" : undefined} disabled={isBusy()} onClick={() => run(() => props.core.safeAlternative.recover(true))}>
              {tr(locale(), "重发原签名命令", "Retry exact original")}
            </button>
          </div>
        </div>
        <Show when={ui()?.status === "unknown"}>
          <p id={compareHintId} class="safe-alternative-panel__status" data-testid="safe-alt-unknown-lock-hint">
            {tr(locale(), "前序命令结果尚未确认，请先使用恢复按钮核对原单，避免重复发起提案。", "Prior command outcome is unconfirmed; recover or verify the original command first.")}
          </p>
        </Show>
        <p id={statusId} class="safe-alternative-panel__status" role={hasError() ? "alert" : "status"}>
          {ui()?.outcome && !error()
            ? `${alternativeOutcomeLabel(ui().outcome, locale())}${ui()?.error ? ` (${ui().error})` : ""}`
            : `${alternativeStatusLabel(ui()?.status, locale())} ${error() || ui()?.error || ""}`.trim()}
        </p>
        <Show when={ui()?.record}>
          {(record) => (
            <>
              <div class="safe-alternative-panel__request-strip" data-testid="safe-alt-request-summary">
                <span>{`${tr(locale(), "原目标：", "Original goal: ")}${record().original?.goal || "—"}`}</span>
                <span>{`${tr(locale(), "途经点：", "Waypoints: ")}${(record().original?.waypoints || []).map((pt) => alternativePosition(pt, locale())).join(" → ") || "—"}`}</span>
                <span>{`${tr(locale(), "期望到达步：", "Requested arrival tick: ")}${record().original?.arrival_tick ?? tr(locale(), "不限", "None")}`}</span>
                <span>{`${tr(locale(), "状态：", "State: ")}${alternativeStatusLabel(record().state, locale())}`}</span>
              </div>
              <Show when={record().blocker}>
                <p class="safe-alternative-panel__status" role="status">
                  {alternativeBlockerLabel(record().blocker, locale())}
                </p>
              </Show>
              <For each={record().candidates || []}>
                {(candidate) => (
                  <article>
                    <h4>{candidate.goal}</h4>
                    <div class="safe-alternative-panel__candidate-grid" data-testid="safe-alt-candidate-grid">
                      <p>{`${tr(locale(), "目标坐标：", "Target: ")}${alternativePosition(candidate.to, locale())}`}</p>
                      <p>{`${tr(locale(), "消耗上限：", "Cost upper bound: ")}${candidate.cost_upper_bound}`}</p>
                      <p>{`${tr(locale(), "风险提示：", "Risk: ")}${alternativeRiskLabel(candidate.risk, locale())}`}</p>
                      <p>{`${tr(locale(), "所需权限：", "Authority: ")}${alternativeAuthorityLabel(candidate.required_authority, locale())}`}</p>
                    </div>
                    <details class="safe-alternative-panel__candidate-details" data-testid="safe-alt-candidate-details">
                      <summary>{tr(locale(), "作用范围、撤回时机与依据", "Scope, withdrawal & rationale")}</summary>
                      <div class="safe-alternative-panel__candidate-details-body">
                        <p>{`${tr(locale(), "作用范围：", "Scope: ")}${alternativeScopeLabel(candidate.scope, locale())}`}</p>
                        <p>{`${tr(locale(), "预期后果：", "Consequences: ")}${candidate.consequences}`}</p>
                        <p>{`${tr(locale(), "可撤回时机：", "Withdrawal: ")}${candidate.retractability}`}</p>
                        <p>{`${tr(locale(), "推荐依据：", "Reason: ")}${candidate.recommendation}`}</p>
                      </div>
                    </details>
                    <div class="safe-alternative-panel__actions">
                      <button
                        type="button"
                        class="safe-alternative-panel__btn--primary"
                        aria-busy={isBusy() ? "true" : undefined}
                        disabled={record().state !== "awaiting_confirmation" || ui()?.status === "unknown" || isBusy()}
                        onClick={() =>
                          run(() =>
                            op("confirm", {
                              request_id: record().request_id,
                              generation: record().generation,
                              candidate_id: candidate.candidate_id,
                              candidate_digest: candidate.candidate_digest,
                              confirmation_id: crypto.randomUUID(),
                              valid_until_tick: record().valid_until_tick,
                            }),
                          )
                        }
                      >
                        {tr(locale(), "确认此候选方案", "Confirm this exact candidate")}
                      </button>
                    </div>
                  </article>
                )}
              </For>
              <Show when={record().authorization?.state !== "available" && ui()?.status !== "unknown"}>
                <p id={executeHintId} class="safe-alternative-panel__status" data-testid="safe-alt-execute-hint">
                  {tr(locale(), "先确认上方候选方案以解锁执行。", "Confirm a candidate above first to unlock execution.")}
                </p>
              </Show>
              <div class="safe-alternative-panel__actions">
                <button
                  type="button"
                  class="safe-alternative-panel__btn--primary"
                  aria-busy={isBusy() ? "true" : undefined}
                  aria-describedby={ui()?.status === "unknown" ? compareHintId : (record().authorization?.state !== "available" ? executeHintId : undefined)}
                  disabled={record().authorization?.state !== "available" || ui()?.status === "unknown" || isBusy()}
                  onClick={() =>
                    run(() =>
                      op("execute", {
                        request_id: record().request_id,
                        authorization_id: record().authorization.authorization_id,
                        execution_id: crypto.randomUUID(),
                      }),
                    )
                  }
                >
                  {tr(locale(), "执行已确认方案", "Execute confirmed choice")}
                </button>
                <button
                  type="button"
                  aria-busy={isBusy() ? "true" : undefined}
                  disabled={ui()?.status === "unknown" || isBusy()}
                  onClick={() => run(() => op("reevaluate", { request_id: record().request_id, valid_until_tick: expiry() }))}
                >
                  {tr(locale(), "重新评估", "Reevaluate explicitly")}
                </button>
                <button
                  type="button"
                  aria-busy={isBusy() ? "true" : undefined}
                  disabled={ui()?.status === "unknown" || isBusy()}
                  onClick={() => run(() => op("read", { request_id: record().request_id }))}
                >
                  {tr(locale(), "刷新当前状态", "Read current state")}
                </button>
                <Show
                  when={confirmCancel()}
                  fallback={
                    <button
                      ref={(el) => { declineCancelBtnRef = el; }}
                      type="button"
                      data-testid="safe-alt-decline-cancel"
                      disabled={ui()?.status === "unknown" || isBusy()}
                      onClick={openCancelConfirm}
                    >
                      {tr(locale(), "拒绝或取消", "Decline or cancel")}
                    </button>
                  }
                >
                  <button
                    type="button"
                    data-testid="safe-alt-confirm-cancel"
                    aria-busy={isBusy() ? "true" : undefined}
                    disabled={ui()?.status === "unknown" || isBusy()}
                    onClick={() => {
                      setConfirmCancel(false);
                      run(() => op("cancel", { request_id: record().request_id }));
                    }}
                  >
                    {tr(locale(), "确认取消提案", "Confirm cancel")}
                  </button>
                  <button
                    ref={(el) => { abortCancelBtnRef = el; }}
                    type="button"
                    data-testid="safe-alt-abort-cancel"
                    disabled={isBusy()}
                    onClick={abortCancelConfirm}
                  >
                    {tr(locale(), "保留提案", "Keep proposal")}
                  </button>
                </Show>
              </div>
              <Show when={record().outcome}>
                <p>{`${tr(locale(), "实际结果：", "Actual outcome: ")}${alternativeOutcomeLabel(record().outcome, locale())}`}</p>
              </Show>
            </>
          )}
        </Show>
      </div>
    </details>
  );
}
