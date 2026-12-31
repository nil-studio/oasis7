import { tr } from "./viewer_i18n.js";
import { createSignal, For, Show } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge } from "./viewer_ui_primitives.jsx";
import { AgentClaimChoiceCard } from "./agent_claim_choice_card.jsx";
import { createViewerAgentClaimDisplayModel } from "./viewer_agent_claim_display_model.js";
import {
  gameplayActionButtonBusyAttrs,
  gameplayActionButtonClass,
  gameplayActionDisplayLabel,
  gameplayActionPendingFor,
} from "./viewer_gameplay_action_helpers.js";

function uiLocale() {
  return core.state.uiLocale;
}

const {
  buildAgentClaimAction,
  buildAgentClaimTargets,
  publishedClaimChoiceCandidates,
  slot1ClaimChoiceQuote,
} = createViewerAgentClaimDisplayModel({ state: core.state, tr });

export function AgentClaimSessionBoundaryCard(props) {
  const { CalloutCard } = props;
  const locale = () => props.locale ?? uiLocale();
  const agentClaim = () => props.gameplay?.agentClaim || null;
  return (
    <CalloutCard
      title={tr(locale(), "当前账号尚未绑定 Agent", "Current Account Has No Bound Agent")}
      badge={tr(locale(), "只读观察", "observe")}
      badgeClass="badge badge--accent"
    >
      <div class="feedback-summary">
        {tr(
          locale(),
          "当前账号尚无绑定认领主体，可先只读观察世界对象。",
          "No bound claimer Agent on this account yet; observe world objects read-only first.",
        )}
      </div>
      <details class="diagnostic" data-testid="claim-boundary-rules-details">
        <summary>{tr(locale(), "认领入口边界说明", "Claim entry boundary rules")}</summary>
        <div class="feedback-detail">
          {tr(
            locale(),
            "认领入口必须来自当前会话绑定与正式首槽位报价，不能从世界里的第一个 Agent 推断。",
            "Claim entry must come from the current session binding and canonical slot-1 quote, not from the first Agent in the world.",
          )}
        </div>
      </details>
      <div class="badge-row">
        <Badge>{tr(locale(), `绑定行动体：${core.state.auth.boundAgentId || "未绑定"}`, `boundAgent=${core.state.auth.boundAgentId || "-"}`)}</Badge>
        <Badge>{tr(locale(), `认领主体：${agentClaim()?.claimer_agent_id || "未指定"}`, `claimer=${agentClaim()?.claimer_agent_id || "-"}`)}</Badge>
        <Badge>{tr(locale(), `已认领 ${agentClaim()?.owned_claim_count ?? 0}/${agentClaim()?.claim_cap ?? "-"}`, `owned=${agentClaim()?.owned_claim_count ?? 0}/${agentClaim()?.claim_cap ?? "-"}`)}</Badge>
      </div>
      <AgentClaimChoiceCard locale={locale} tr={tr} quote={() => agentClaim()?.next_claim_quote || agentClaim()?.nextClaimQuote} publishedCandidates={() => publishedClaimChoiceCandidates(core.state.snapshot, agentClaim())} choiceQuote={() => slot1ClaimChoiceQuote(agentClaim())} />
    </CalloutCard>
  );
}

export function AgentClaimPanel(props) {
  const { CalloutCard, renderGameplayAction } = props;
  const locale = () => props.locale ?? uiLocale();
  const [selectedTargetId, setSelectedTargetId] = createSignal("");
  const agentClaim = () => props.gameplay?.agentClaim || null;
  const quote = () => agentClaim()?.next_claim_quote || null;
  const targets = () => buildAgentClaimTargets(core.state.snapshot, agentClaim());
  const selectedTarget = () => {
    const current = selectedTargetId();
    if (current && targets().some((target) => target.id === current)) {
      return current;
    }
    return targets()[0]?.id || "";
  };
  const claimAction = () => buildAgentClaimAction(agentClaim(), selectedTarget(), locale());
  const disabledReason = () => {
    if (!agentClaim()) {
      return tr(locale(), "当前快照没有发布 Agent 认领数据。", "The current snapshot has no Agent claim data.");
    }
    if (!selectedTarget()) {
      return tr(locale(), "当前没有可认领的 Agent。", "There is no claimable agent right now.");
    }
    return claimAction()?.disabledReason || null;
  };

  return (
    <CalloutCard
      title={tr(locale(), "认领 Agent", "Agent Claim")}
      badge={quote() ? tr(locale(), `槽位 ${quote().slot_index}`, `slot=${quote().slot_index}`) : tr(locale(), "可认领", "claim")}
      badgeClass={disabledReason() ? "badge badge--warn" : "badge badge--good"}
    >
      <div class="feedback-summary">
        {agentClaim()?.objective
          || tr(locale(), "选择未被占用的 Agent 提交认领（首槽位可用新手认领额度抵扣前置费）。", "Pick an unclaimed Agent to claim (first slot-1 claim uses starter allowance for upfront costs).")}
      </div>
      <Show when={agentClaim()?.progress_detail}>
        {(detail) => <div class="feedback-detail">{detail()}</div>}
      </Show>
      <div class="badge-row">
        <Badge>{tr(locale(), `认领主体：${agentClaim()?.claimer_agent_id || "未指定"}`, `claimer=${agentClaim()?.claimer_agent_id || "-"}`)}</Badge>
        <Badge>{tr(locale(), `已认领 ${agentClaim()?.owned_claim_count ?? 0}/${agentClaim()?.claim_cap ?? "-"}`, `owned=${agentClaim()?.owned_claim_count ?? 0}/${agentClaim()?.claim_cap ?? "-"}`)}</Badge>
        <Badge>{tr(locale(), `可用认领余额：${quote()?.eligible_claim_balance ?? agentClaim()?.slot_1_eligible_claim_balance ?? "-"}`, `eligible=${quote()?.eligible_claim_balance ?? agentClaim()?.slot_1_eligible_claim_balance ?? "-"}`)}</Badge>
        <Badge>{tr(locale(), `前置费用：${quote()?.total_upfront_amount ?? "-"}`, `upfront=${quote()?.total_upfront_amount ?? "-"}`)}</Badge>
      </div>
      <AgentClaimChoiceCard locale={locale} tr={tr} quote={quote} publishedCandidates={() => publishedClaimChoiceCandidates(core.state.snapshot, agentClaim())} choiceQuote={() => slot1ClaimChoiceQuote(agentClaim())} />
      <div class="control-grid">
        <div class="field">
          <label for="agent-claim-target">
            {tr(locale(), "目标 Agent", "Target Agent")}
          </label>
          <select
            id="agent-claim-target"
            value={selectedTarget()}
            onInput={(event) => setSelectedTargetId(event.currentTarget.value)}
          >
            <For each={targets()}>
              {(target) => (
                <option value={target.id}>
                  {`${target.name}${target.isClaimer ? ` (${tr(locale(), "当前绑定", "current binding")})` : ""}`}
                </option>
              )}
            </For>
          </select>
        </div>
      </div>
      <Show when={disabledReason()}>
        {(reasonText) => (
          <div id="agent-claim-disabled-reason" class="feedback-detail" data-testid="agent-claim-disabled-reason" role="status">
            {reasonText()}
          </div>
        )}
      </Show>
      <div class="toolbar">
        <button
          class={gameplayActionButtonClass(claimAction())}
          aria-busy={gameplayActionButtonBusyAttrs(claimAction())}
          aria-describedby={disabledReason() ? "agent-claim-disabled-reason" : undefined}
          disabled={Boolean(disabledReason()) || gameplayActionPendingFor(claimAction())}
          onClick={() => {
            const action = claimAction();
            if (action) {
              renderGameplayAction(action);
            }
          }}
        >
          {gameplayActionDisplayLabel(claimAction(), locale(), tr(locale(), "认领 Agent", "Claim Agent"))}
        </button>
      </div>
    </CalloutCard>
  );
}
