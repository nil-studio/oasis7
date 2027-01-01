import { Show } from "solid-js";
import { AgentServiceRecordBadges } from "./agent_service_record_badges.jsx";
import { humanizeStackSummaryForUi } from "./pixel_world_bilingual_labels.js";

// Read-only HarvestUnpackHeaderV1 banner. Placed above routine summary cards
// only when display_priority === "top_harvest_first" and not yielded to safety
// reconciliation; otherwise strictly deferred below StandingPolicyDilemmaSurface.
export function HarvestUnpackHeader(props) {
  const zh = () => String(props.locale || "en").startsWith("zh");
  return (
    <Show when={props.view}>
      {(h) => (
        <section
          class="card harvest-unpack-header"
          data-harvest-unpack-header
          data-harvest-priority={h().displayPriority}
          data-harvest-yielded={h().yieldedToSafetyReconciliation ? "1" : "0"}
        >
          <div class="badge-row">
            <span class={h().yieldedToSafetyReconciliation ? "badge badge--warn" : "badge badge--good"}>
              {h().yieldedToSafetyReconciliation
                ? (zh() ? "安全对账优先 · 已折叠结算摘要" : "Safety First · Harvest Deferred")
                : (zh() ? "回归结算摘要" : "Return Harvest")}
            </span>
            <Show when={h().windowCompleteness === "snapshot_fallback_with_gap"}>
              <span class="badge badge--warn" data-harvest-window-gap="1">
                {zh() ? "部分窗口" : "Partial window"}
              </span>
            </Show>
            <Show when={h().revealedSubsurfaceCount > 0}>
              <span class="badge badge--accent">
                {zh() ? `深层揭晓 ${h().revealedSubsurfaceCount}` : `Subsurface ${h().revealedSubsurfaceCount}`}
              </span>
            </Show>
            <Show when={h().reliefBeaconAckCount > 0}>
              <span class="badge badge--good" data-harvest-relief-count>
                {zh() ? `信标援护 ${h().reliefBeaconAckCount}` : `Relief echoes ${h().reliefBeaconAckCount}`}
              </span>
            </Show>
          </div>
          <p data-harvest-headline role="status" aria-live="polite">{h().headline}</p>
          <Show when={h().stacksSummary}>
            <div class="feedback-detail" data-harvest-stacks>{humanizeStackSummaryForUi(h().stacksSummary, zh())}</div>
          </Show>
        </section>
      )}
    </Show>
  );
}

// Read-only OutcomeDispatchV1 3-tuple card (net outcome, unique primary causal pivot,
// plus optional policy credit badge and symmetric SprintToCap posture tradeoff note).
export function OutcomeDispatchCard(props) {
  const zh = () => String(props.locale || "en").startsWith("zh");
  return (
    <Show when={props.view}>
      {(d) => (
        <section
          class="card outcome-dispatch-card"
          data-outcome-dispatch-card
          data-outcome-pivot={d().primaryCausalPivot}
        >
          <div class="badge-row">
            <span class="badge">{zh() ? "行动结果简报" : "Outcome Dispatch"}</span>
            <Show when={d().policyCreditLine}>
              <span class="badge badge--good" data-outcome-policy-credit>{d().policyCreditLine}</span>
            </Show>
          </div>
          <p data-outcome-headline role="status" aria-live="polite">{d().headline}</p>
          <p data-outcome-causal-pivot>{d().causalPivotLine}</p>
          <Show when={d().stacksSummary}>
            <div class="feedback-detail" data-outcome-stacks>{humanizeStackSummaryForUi(d().stacksSummary, zh())}</div>
          </Show>
          <Show when={d().postureTradeoffLine}>
            <p class="badge badge--warn" data-outcome-posture-tradeoff>{d().postureTradeoffLine}</p>
          </Show>
          <Show when={props.serviceRecord}>
            <footer data-outcome-dispatch-signature>
              <AgentServiceRecordBadges view={props.serviceRecord} locale={props.locale} showSignature={true} />
            </footer>
          </Show>
        </section>
      )}
    </Show>
  );
}
