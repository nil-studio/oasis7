import { Show } from "solid-js";
import { authenticatedCanonicalGoal } from "./viewer_canonical_goal_module.js";

export function CanonicalAgentGoal(props) {
  const goal = () => authenticatedCanonicalGoal(props.state, props.agentId);
  const pending = () => props.state.lastChatFeedback?.agentId === props.agentId
    && props.state.lastChatFeedback?.stage === "pending" && props.state.lastChatFeedback?.canonicalRequest;
  const zh = () => String(props.locale || "en").startsWith("zh");
  return <>
    <Show when={goal()}>
      {(current) => (
        <div
          class="canonical-agent-goal-card"
          data-canonical-agent-goal=""
          data-goal-status={current().status || "accepted"}
        >
          <span class={current().status === "blocked" ? "badge badge--warn" : "badge badge--good"}>
            {current().status === "blocked"
              ? (zh() ? "受阻" : "Blocked")
              : (zh() ? "已生效" : "Active")}
          </span>
          <span class="canonical-agent-goal-card__copy">
            {zh() ? "当前目标" : "Current goal"}: {current().message}
          </span>
        </div>
      )}
    </Show>
    <Show when={pending()}>
      <p class="canonical-agent-goal-pending" data-canonical-agent-goal-pending="" role="status">
        {zh() ? "目标已提交，等待世界确认。" : "Goal submitted; waiting for world confirmation."}
      </p>
    </Show>
  </>;
}
