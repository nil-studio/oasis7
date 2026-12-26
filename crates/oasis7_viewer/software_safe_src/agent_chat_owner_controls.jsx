import { Show, createSignal } from "solid-js";
import { tr } from "./viewer_i18n.js";
import { PreFlightIntentEchoCard } from "./preflight_intent_echo_card.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { CanonicalAgentGoal } from "./canonical_agent_goal.jsx";
import { SafeAlternativePanel, hasActiveSafeAlternativeState } from "./safe_alternative_panel.jsx";
import { HarvestUnpackHeader, OutcomeDispatchCard } from "./outcome_dispatch_surface.jsx";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";
import { resolveAgentServiceRecordView } from "./agent_service_record_model.js";
import { AgentCallsignEditor } from "./agent_service_record_badges.jsx";
import { NextDispatchCliffhangerBar } from "./cliffhanger_relief_surface.jsx";
import { resolveCliffhangerView } from "./cliffhanger_relief_model.js";
import {
  resolveHarvestUnpackView,
  resolveOutcomeDispatchView,
  shouldRenderHarvestAboveSafety,
} from "./outcome_dispatch_model.js";

export function AgentChatDeferredDossier(props) {
  const gp = () => props.core?.state?.snapshot?.player_gameplay;
  const safeAltActive = () => hasActiveSafeAlternativeState(props.core);
  return (
    <>
      <Show when={props.agentId && (!gp()?.agent_service_record?.agent_id || gp()?.agent_service_record?.agent_id === props.agentId)}>
        <Show
          when={props.compactCallsign}
          fallback={<AgentCallsignEditor core={props.core} agentId={props.agentId} currentCallsign={gp()?.agent_service_record?.visible_custom_callsign || ""} locale={props.locale} />}
        >
          <details class="diagnostic command-callsign-disclosure">
            <summary>
              {gp()?.agent_service_record?.visible_custom_callsign
                ? tr(props.locale, `★ 专属代号 · 「${gp().agent_service_record.visible_custom_callsign}」`, `★ Custom Callsign · "${gp().agent_service_record.visible_custom_callsign}"`)
                : tr(props.locale, "★ 设置行动体专属代号", "★ Set Custom Rover Callsign")}
            </summary>
            <AgentCallsignEditor core={props.core} agentId={props.agentId} currentCallsign={gp()?.agent_service_record?.visible_custom_callsign || ""} locale={props.locale} />
          </details>
        </Show>
      </Show>
      <SubsurfaceDiscoverySurface core={props.core} agentId={props.agentId} locale={props.locale} />
      <Show when={!safeAltActive()}>
        <SafeAlternativePanel core={props.core} locale={props.locale} />
      </Show>
    </>
  );
}

// Both controls use the authenticated owner read while retaining independent
// signed commands. Ordinary chat never implicitly confirms an alternative.
export function AgentChatOwnerControls(props) {
  const [posture, setPosture] = createSignal("balanced");
  const [candidateGuardrails, setCandidateGuardrails] = createSignal(null);
  const gp = () => props.core?.state?.snapshot?.player_gameplay;
  const harvestView = () => resolveHarvestUnpackView(gp(), props.locale);
  const dispatchView = () => resolveOutcomeDispatchView(gp(), props.locale);
  const serviceRecordView = () => resolveAgentServiceRecordView(gp(), props.locale);
  const cliffhangerView = () => resolveCliffhangerView(gp(), props.locale);
  const harvestFirst = () => shouldRenderHarvestAboveSafety(harvestView());
  const safeAltActive = () => hasActiveSafeAlternativeState(props.core);
  const handlePostureChange = (next) => {
    setPosture(next.posture);
    setCandidateGuardrails(next.guardrails || null);
    if (typeof props.onPostureChange === "function") props.onPostureChange(next);
  };
  return <>
    <Show when={harvestFirst()}><HarvestUnpackHeader view={harvestView()} locale={props.locale} /></Show>
    <Show when={!props.deferSecondary}><SubsurfaceDiscoverySurface core={props.core} agentId={props.agentId} locale={props.locale} /></Show>
    <PreFlightIntentEchoCard core={props.core} locale={props.locale} draftText={props.draftText} liveWorldRevision={props.liveWorldRevision} posture={posture()} onPostureChange={handlePostureChange} />
    <StandingPolicyDilemmaSurface core={props.core} agentId={props.agentId} locale={props.locale} candidateGuardrails={candidateGuardrails()} />
    <Show when={!harvestFirst()}><HarvestUnpackHeader view={harvestView()} locale={props.locale} /></Show>
    <OutcomeDispatchCard view={dispatchView()} serviceRecord={serviceRecordView()} locale={props.locale} />
    <Show when={!props.deferSecondary}>
      <Show when={props.agentId && (!gp()?.agent_service_record?.agent_id || gp()?.agent_service_record?.agent_id === props.agentId)}>
        <Show
          when={props.compactCallsign}
          fallback={<AgentCallsignEditor core={props.core} agentId={props.agentId} currentCallsign={gp()?.agent_service_record?.visible_custom_callsign || ""} locale={props.locale} />}
        >
          <details class="diagnostic command-callsign-disclosure">
            <summary>
              {gp()?.agent_service_record?.visible_custom_callsign
                ? tr(props.locale, `★ 专属代号 · 「${gp().agent_service_record.visible_custom_callsign}」`, `★ Custom Callsign · "${gp().agent_service_record.visible_custom_callsign}"`)
                : tr(props.locale, "★ 设置行动体专属代号", "★ Set Custom Rover Callsign")}
            </summary>
            <AgentCallsignEditor core={props.core} agentId={props.agentId} currentCallsign={gp()?.agent_service_record?.visible_custom_callsign || ""} locale={props.locale} />
          </details>
        </Show>
      </Show>
    </Show>
    <Show when={!props.deferSecondary || safeAltActive()}>
      <SafeAlternativePanel core={props.core} locale={props.locale} />
    </Show>
    <CanonicalAgentGoal state={props.core.state} agentId={props.agentId} locale={props.locale} />
    <NextDispatchCliffhangerBar view={cliffhangerView()} locale={props.locale} />
  </>;
}
