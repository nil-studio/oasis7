import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { CanonicalAgentGoal } from "./canonical_agent_goal.jsx";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";

// Both controls use the authenticated owner read while retaining independent
// signed commands. Ordinary chat never implicitly confirms an alternative.
export function AgentChatOwnerControls(props) {
  return <>
    <StandingPolicyDilemmaSurface core={props.core} agentId={props.agentId} locale={props.locale} />
    <SafeAlternativePanel core={props.core} locale={props.locale} />
    <CanonicalAgentGoal state={props.core.state} agentId={props.agentId} locale={props.locale} />
  </>;
}
