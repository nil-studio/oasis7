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
import { safeAlternativeStyles } from "./safe_alternative_styles.js";
import { For, Show, createSignal } from "solid-js";


export function hasActiveSafeAlternativeState(coreObj) {
  const ui = coreObj?.state?.safeAlternative;
  if (!ui) return false;
  if (ui.record || ui.error || ui.outcome || ui.busy) return true;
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

function ensureSafeAltDraft(coreObj) {
  const st = coreObj?.state;
  if (!st || typeof st !== "object") return { goal: "", waypoints: "", arrival: "" };
  if (!st.safeAlternativeDraft || typeof st.safeAlternativeDraft !== "object") {
    st.safeAlternativeDraft = { goal: "", waypoints: "", arrival: "" };
  }
  return st.safeAlternativeDraft;
}

export function SafeAlternativePanel(props) {
  const initialDraft = ensureSafeAltDraft(props.core);
  const [goal, setGoalSignal] = createSignal(String(initialDraft.goal || ""));
  const [waypoints, setWaypointsSignal] = createSignal(String(initialDraft.waypoints || ""));
  const [arrival, setArrivalSignal] = createSignal(String(initialDraft.arrival || ""));
  const setGoal = (v) => { const s = String(v ?? ""); ensureSafeAltDraft(props.core).goal = s; setGoalSignal(s); };
  const setWaypoints = (v) => { const s = String(v ?? ""); ensureSafeAltDraft(props.core).waypoints = s; setWaypointsSignal(s); };
  const setArrival = (v) => { const s = String(v ?? ""); ensureSafeAltDraft(props.core).arrival = s; setArrivalSignal(s); };
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const locale = () => {
    const raw = typeof props.locale === "function" ? props.locale() : (props.locale ?? "en");
    return String(raw || "en").trim().toLowerCase().startsWith("zh") ? "zh" : "en";
  };
  const ui = () => props.core.state.safeAlternative;
  const isBusy = () => busy() || Boolean(ui()?.busy);
  const run = async (fn) => {
    if (isBusy()) return;
    setBusy(true);
    try {
      setError("");
      await fn();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };
  const op = (operation, data) => props.core.safeAlternative.command({ operation, data });
  const expiry = () => Number(props.core.state.logicalTime) + 100;
  const propose = () => {
    const points = JSON.parse(waypoints());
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
      <style>{safeAlternativeStyles}</style>
      <summary>{tr(locale(), "安全移动替代", "Safe movement alternatives")}</summary>
      <div class="safe-alternative-panel__body">
        <p>
          {tr(
            locale(),
            "当前不支持途经点路线与指定到达时刻。请先对比直达移动替代方案，再独立确认并执行；预览与确认本身不会改变世界状态。",
            "Waypoint routes and arrival timing are unsupported. Compare a direct movement alternative before independently confirming and executing. Preview and confirmation have no world effect.",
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
        <label>
          {tr(locale(), "途经点坐标 (JSON)", "Waypoint coordinates")}
          <textarea
            rows="2"
            placeholder={'[{"x_cm":0,"y_cm":0,"z_cm":0},{"x_cm":1,"y_cm":0,"z_cm":0}]'}
            value={waypoints()}
            onInput={(e) => setWaypoints(e.currentTarget.value)}
          />
        </label>
        <label>
          {tr(locale(), "期望到达 Tick（可选）", "Requested arrival tick (optional)")}
          <input type="number" value={arrival()} onInput={(e) => setArrival(e.currentTarget.value)} />
        </label>
        <div class="safe-alternative-panel__actions">
          <button
            type="button"
            class="safe-alternative-panel__btn--primary"
            onClick={() => run(propose)}
            disabled={ui()?.status === "unknown" || isBusy()}
          >
            {tr(locale(), "比较替代方案", "Compare alternatives")}
          </button>
          <button type="button" disabled={isBusy()} onClick={() => run(() => props.core.safeAlternative.recover())}>
            {tr(locale(), "恢复原命令", "Recover original command")}
          </button>
          <button type="button" disabled={isBusy()} onClick={() => run(() => props.core.safeAlternative.recover(true))}>
            {tr(locale(), "重发原签名命令", "Retry exact original")}
          </button>
        </div>
        <p class="safe-alternative-panel__status" role="status">
          {ui()?.outcome && !error()
            ? `${alternativeOutcomeLabel(ui().outcome, locale())}${ui()?.error ? ` (${ui().error})` : ""}`
            : `${alternativeStatusLabel(ui()?.status, locale())} ${error() || ui()?.error || ""}`.trim()}
        </p>
        <Show when={ui()?.record}>
          {(record) => (
            <>
              <p>{`${tr(locale(), "原目标：", "Original goal: ")}${record().original?.goal || ""}`}</p>
              <p>
                {`${tr(locale(), "请求途经点：", "Requested waypoints: ")}${(record().original?.waypoints || [])
                  .map((pt) => alternativePosition(pt, locale()))
                  .join(" → ")}`}
              </p>
              <p>
                {`${tr(locale(), "期望到达 Tick：", "Requested arrival tick: ")}${
                  record().original?.arrival_tick ?? tr(locale(), "无时间约束", "No timing constraint")
                }`}
              </p>
              <p>{`${tr(locale(), "当前状态：", "State: ")}${alternativeStatusLabel(record().state, locale())}`}</p>
              <Show when={record().blocker}>
                <p class="safe-alternative-panel__status" role="status">
                  {alternativeBlockerLabel(record().blocker, locale())}
                </p>
              </Show>
              <For each={record().candidates || []}>
                {(candidate) => (
                  <article>
                    <h4>{candidate.goal}</h4>
                    <p>{`${tr(locale(), "目标坐标：", "Target: ")}${alternativePosition(candidate.to, locale())}`}</p>
                    <p>{`${tr(locale(), "作用范围：", "Scope: ")}${alternativeScopeLabel(candidate.scope, locale())}`}</p>
                    <p>{`${tr(locale(), "消耗上限：", "Cost upper bound: ")}${candidate.cost_upper_bound}`}</p>
                    <p>{`${tr(locale(), "风险提示：", "Risk: ")}${alternativeRiskLabel(candidate.risk, locale())}`}</p>
                    <p>{`${tr(locale(), "预期后果：", "Consequences: ")}${candidate.consequences}`}</p>
                    <p>{`${tr(locale(), "可撤回时机：", "Withdrawal: ")}${candidate.retractability}`}</p>
                    <p>{`${tr(locale(), "推荐依据：", "Reason: ")}${candidate.recommendation}`}</p>
                    <p>{`${tr(locale(), "所需权限：", "Authority: ")}${alternativeAuthorityLabel(candidate.required_authority, locale())}`}</p>
                    <div class="safe-alternative-panel__actions">
                      <button
                        type="button"
                        class="safe-alternative-panel__btn--primary"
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
              <div class="safe-alternative-panel__actions">
                <button
                  type="button"
                  class="safe-alternative-panel__btn--primary"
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
                  disabled={ui()?.status === "unknown" || isBusy()}
                  onClick={() => run(() => op("reevaluate", { request_id: record().request_id, valid_until_tick: expiry() }))}
                >
                  {tr(locale(), "重新评估", "Reevaluate explicitly")}
                </button>
                <button
                  type="button"
                  disabled={ui()?.status === "unknown" || isBusy()}
                  onClick={() => run(() => op("read", { request_id: record().request_id }))}
                >
                  {tr(locale(), "刷新当前状态", "Read current state")}
                </button>
                <button
                  type="button"
                  disabled={ui()?.status === "unknown" || isBusy()}
                  onClick={() => run(() => op("cancel", { request_id: record().request_id }))}
                >
                  {tr(locale(), "拒绝或取消", "Decline or cancel")}
                </button>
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
