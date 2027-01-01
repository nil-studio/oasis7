import { createEffect, createSignal, For, Show } from "solid-js";
import { KEYED_ACTION_STATES, createKeyedActionStore } from "./domain_models/keyed_action_store.js";
import * as core from "./domain_models/viewer_state_selectors.js";

const IN_FLIGHT_PROMPT_STAGES = ["pending", "queued", "registering", "authorizing", "signing", "sent"];

export function ReprioritizeActionForm(props) {
  const [open, setOpen] = createSignal(false);
  const [draft, setDraft] = createSignal("");
  const actionStore = createKeyedActionStore();
  const keyForAgent = (agentId) => `reprioritize::${String(agentId || "default")}`;
  const actionKey = () => keyForAgent(props.action?.targetAgentId);
  const submission = () => actionStore.getEntry(actionKey()).data;
  const localError = () => actionStore.getError(actionKey());
  const clearLocalError = () => {
    actionStore.clearLastError();
    if (
      [KEYED_ACTION_STATES.FAILED, KEYED_ACTION_STATES.EXPIRED].includes(
        actionStore.getStatus(actionKey()),
      )
    ) {
      actionStore.resetKey(actionKey());
    }
  };
  const recordFailure = (message, status = KEYED_ACTION_STATES.FAILED) => {
    actionStore.transition(actionKey(), status, {
      message,
      data: null,
      recordLastError: true,
    });
  };
  let textarea;
  let errorNode;
  const feedback = () => {
    props.observeState();
    return core.snapshotSemanticFeedback(core.state.lastPromptFeedback);
  };
  const currentGoal = () => {
    props.observeState();
    const agentId = props.action?.targetAgentId;
    const raw = core.state.snapshot?.model?.agent_prompt_profiles?.[agentId]?.short_term_goal_override;
    return typeof raw === "string" && raw.trim() ? raw.trim() : "";
  };
  const presets = () => [
    {
      label: props.tr(props.locale, "抢修供电缺口", "Restore depot power"),
      goal: props.tr(props.locale, "优先核查并补足当前微仓供电与备用电池缺口。", "Inspect and restore local depot power and backup battery reserves first."),
    },
    {
      label: props.tr(props.locale, "稳定精炼节拍", "Stabilize refining line"),
      goal: props.tr(props.locale, "清点就近原料库存，优先恢复阻塞的精炼批次节拍。", "Audit nearby feedstock and resume stalled refining batch cadence."),
    },
    {
      label: props.tr(props.locale, "转运产出回主仓", "Haul output to hub"),
      goal: props.tr(props.locale, "将已完工的关键工业产出安全转运至主中继仓交接。", "Haul completed critical output back to the primary relay hub."),
    },
  ];
  const matchingFeedback = () => {
    const pending = submission();
    const current = feedback();
    return pending && current?.id === pending.id && current.action === "prompt_apply"
      && current.agentId === pending.agentId ? current : null;
  };
  const inFlight = () => IN_FLIGHT_PROMPT_STAGES.includes(matchingFeedback()?.stage);
  const cancel = () => {
    setDraft("");
    actionStore.resetKey(actionKey());
    actionStore.clearLastError();
    setOpen(false);
  };
  let lastTargetAgentId;
  createEffect(() => {
    const nextAgentId = props.action?.targetAgentId;
    if (lastTargetAgentId !== undefined && nextAgentId !== lastTargetAgentId) {
      const prevKey = keyForAgent(lastTargetAgentId);
      setDraft("");
      actionStore.clearLastError();
      if (actionStore.getStatus(prevKey) !== KEYED_ACTION_STATES.PENDING) {
        actionStore.resetKey(prevKey);
      }
      setOpen(false);
    }
    lastTargetAgentId = nextAgentId;
  });
  createEffect(() => {
    const current = matchingFeedback();
    if (!current) return;
    const pending = submission();
    const receipt = current.response;
    const enhancedApplied = current.stage === "applied" && current.ok === true
      && pending.requestId != null && receipt?.request_id === pending.requestId
      && pending.authorityEpoch != null && receipt?.authority_epoch === pending.authorityEpoch
      && receipt.status === "applied" && receipt.operation === "apply" && receipt.preview === false;
    if (enhancedApplied) {
      cancel();
    } else if (["error", "stale", "rejected", "blocked"].includes(current.stage)) {
      recordFailure(
        current.reason || current.effect || props.tr(props.locale, "目标替换失败，请检查后重试。", "Goal replacement failed; review the error and retry."),
        current.stage === "stale" ? KEYED_ACTION_STATES.EXPIRED : KEYED_ACTION_STATES.FAILED,
      );
      queueMicrotask(() => errorNode?.focus());
    }
  });
  const submit = (event) => {
    event?.preventDefault?.();
    if (inFlight()) return;
    const shortTermGoal = draft().trim();
    if (!shortTermGoal) {
      recordFailure(props.tr(props.locale, "请输入替代短期目标。", "Enter a replacement short-term goal."));
      textarea?.focus();
      return;
    }
    const agentId = props.action.targetAgentId;
    const profile = core.selectAgentPromptProfile(agentId) || {};
    clearLocalError();
    const result = core.sendPromptControl("apply", {
      agentId,
      shortTermGoal,
      // Never inherit dirty Advanced Prompt Settings drafts into this narrow action.
      systemPrompt: profile.system_prompt_override || "",
      longTermGoal: profile.long_term_goal_override || "",
    });
    if (result?.ok === false) {
      recordFailure(result.reason);
      queueMicrotask(() => errorNode?.focus());
      return;
    }
    if (result?.feedback?.id != null) {
      actionStore.transition(actionKey(), KEYED_ACTION_STATES.PENDING, {
        message: "",
        data: {
          id: result.feedback.id,
          agentId,
          requestId: result.feedback.requestId,
          authorityEpoch: core.selectAuthorityEpoch(),
        },
      });
    }
  };
  const describedByIds = () => (localError() || inFlight()
    ? "viewer-reprioritize-help viewer-reprioritize-status"
    : "viewer-reprioritize-help");
  return <div class="toolbar reprioritize-action-host" data-testid="viewer-reprioritize-action" data-reprioritize-open={open() ? "true" : "false"}>
    <Show when={!open()} fallback={
      <form class="reprioritize-goal-form" onSubmit={submit} onKeyDown={(event) => {
        if (event.key === "Escape" && !inFlight()) {
          event.preventDefault();
          cancel();
        }
      }}>
        <div class="reprioritize-current-goal" data-testid="reprioritize-current-goal">
          <div class="reprioritize-current-goal__head">
            <span class="reprioritize-current-goal__label">{props.tr(props.locale, "当前生效短期目标", "Active short-term goal")}</span>
            <Show when={currentGoal() && draft().trim() !== currentGoal()}>
              <button
                type="button"
                class="reprioritize-current-goal__fill"
                data-testid="reprioritize-load-current"
                disabled={inFlight()}
                onClick={() => {
                  setDraft(currentGoal());
                  clearLocalError();
                  textarea?.focus();
                }}
              >
                {props.tr(props.locale, "载入微调", "Load to edit")}
              </button>
            </Show>
          </div>
          <div class="reprioritize-current-goal__value">
            {currentGoal() || props.tr(props.locale, "未设置覆盖（沿用默认策略）", "No override set (using default policy)")}
          </div>
        </div>
        <div class="reprioritize-preset-row" role="group" aria-label={props.tr(props.locale, "快捷战术目标模板", "Quick tactical goal presets")}>
          <For each={presets()}>
            {(preset) => (
              <button
                type="button"
                class={`reprioritize-preset-chip${draft().trim() === preset.goal ? " reprioritize-preset-chip--active" : ""}`}
                data-testid="reprioritize-preset-chip"
                disabled={inFlight()}
                onClick={() => {
                  setDraft(preset.goal);
                  clearLocalError();
                  textarea?.focus();
                }}
              >
                {preset.label}
              </button>
            )}
          </For>
        </div>
        <label class="reprioritize-goal-form__label" for="viewer-reprioritize-goal">{props.tr(props.locale, "替代短期目标", "Replacement short-term goal")}</label>
        <textarea
          class="reprioritize-goal-form__textarea"
          id="viewer-reprioritize-goal"
          ref={textarea}
          rows="3"
          value={draft()}
          aria-invalid={localError() ? "true" : undefined}
          aria-keyshortcuts="Control+Enter Meta+Enter"
          placeholder={props.tr(props.locale, "输入要立即下发给该行动体的新短期目标…", "Enter the new short-term goal for this Agent…")}
          aria-describedby={describedByIds()}
          onInput={(event) => { setDraft(event.currentTarget.value); clearLocalError(); }}
          onKeyDown={(event) => {
            if ((event.ctrlKey || event.metaKey) && event.key === "Enter" && !event.isComposing && event.keyCode !== 229) {
              event.preventDefault();
              if (!inFlight() && draft().trim()) submit(event);
            }
          }}
        />
        <div id="viewer-reprioritize-help" class="feedback-detail">{props.tr(props.locale, "这会替换短期目标，不保证行动体下一步必定执行。", "This replaces the short-term goal; it does not guarantee the Agent's next action.")}</div>
        <Show when={localError()}><div ref={errorNode} id="viewer-reprioritize-status" role="alert" tabindex="-1" class="feedback-detail reprioritize-goal-form__alert">{localError()}</div></Show>
        <Show when={!localError() && inFlight()}><div id="viewer-reprioritize-status" role="status" aria-live="polite" class="feedback-detail reprioritize-goal-form__pending">{props.tr(props.locale, "正在认证并提交新目标…", "Authenticating and submitting the new goal…")}</div></Show>
        <div class="toolbar reprioritize-goal-form__actions">
          <button type="button" class="button button--secondary" onClick={cancel} disabled={inFlight()}>{props.tr(props.locale, "取消", "Cancel")}</button>
          <button
            type="submit"
            class="button button--primary"
            aria-busy={inFlight() ? "true" : undefined}
            aria-describedby={localError() || inFlight() ? "viewer-reprioritize-status" : undefined}
            disabled={!draft().trim() || inFlight()}
          >
            {props.tr(props.locale, "应用新目标", "Apply new goal")}
          </button>
        </div>
      </form>
    }>
      <button data-testid="viewer-available-action-reprioritize" aria-label={props.action.label} onClick={() => { setOpen(true); queueMicrotask(() => textarea?.focus()); }}>{props.action.label}</button>
    </Show>
  </div>;
}
