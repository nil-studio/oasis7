import { PreFlightIntentEchoCard } from "./preflight_intent_echo_card.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { CanonicalAgentGoal } from "./canonical_agent_goal.jsx";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";

// Both controls use the authenticated owner read while retaining independent
// signed commands. Ordinary chat never implicitly confirms an alternative.
export function AgentChatOwnerControls(props) {
  return <>
    <PreFlightIntentEchoCard core={props.core} locale={props.locale} draftText={props.draftText} liveWorldRevision={props.liveWorldRevision} />
    <StandingPolicyDilemmaSurface core={props.core} agentId={props.agentId} locale={props.locale} />
    <SafeAlternativePanel core={props.core} locale={props.locale} />
    <CanonicalAgentGoal state={props.core.state} agentId={props.agentId} locale={props.locale} />
  </>;
}
