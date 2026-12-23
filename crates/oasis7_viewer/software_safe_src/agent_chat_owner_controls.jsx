import { createSignal } from "solid-js";
import { PreFlightIntentEchoCard } from "./preflight_intent_echo_card.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { CanonicalAgentGoal } from "./canonical_agent_goal.jsx";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";

// Both controls use the authenticated owner read while retaining independent
// signed commands. Ordinary chat never implicitly confirms an alternative.
export function AgentChatOwnerControls(props) {
  const [posture, setPosture] = createSignal("balanced");
  const [candidateGuardrails, setCandidateGuardrails] = createSignal(null);
  const handlePostureChange = (next) => {
    setPosture(next.posture);
    setCandidateGuardrails(next.guardrails || null);
    if (typeof props.onPostureChange === "function") props.onPostureChange(next);
  };
  return <>
    <PreFlightIntentEchoCard core={props.core} locale={props.locale} draftText={props.draftText} liveWorldRevision={props.liveWorldRevision} posture={posture()} onPostureChange={handlePostureChange} />
    <StandingPolicyDilemmaSurface core={props.core} agentId={props.agentId} locale={props.locale} candidateGuardrails={candidateGuardrails()} />
    <SafeAlternativePanel core={props.core} locale={props.locale} />
    <CanonicalAgentGoal state={props.core.state} agentId={props.agentId} locale={props.locale} />
  </>;
}
