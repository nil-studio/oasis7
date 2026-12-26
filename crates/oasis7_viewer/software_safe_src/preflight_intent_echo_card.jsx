import { InlineHelpTip } from "./viewer_ui_cards.jsx";
import { getPhase4MidgameHelpUnit } from "./viewer_phase4_playability_escort.js";
import { For, Show, createSignal } from "solid-js";
import { RISK_POSTURE_OPTIONS, deriveLiveWorldRevision, resolvePreFlightEchoView } from "./preflight_intent_echo_model.js";

// Read-only non-modal 3-line Pre-Flight Intent Echo card with posture pill toggles.
// Switching posture pills updates local candidate draft guardrails only (never auto-submits
// and preserves #agent-chat-message focus / IME composition).
export function PreFlightIntentEchoCard(props) {
  const [localPosture, setLocalPosture] = createSignal("balanced");
  const posture = () => props.posture || localPosture();
  const zh = () => String(props.locale || "en").startsWith("zh");
  const gp = () => props.core?.state?.snapshot?.player_gameplay;
  const draftText = () => props.draftText ?? props.core?.state?.chatDraft?.message ?? "";
  const liveRevision = () => deriveLiveWorldRevision(props.core, props.liveWorldRevision);
  const view = () => resolvePreFlightEchoView(gp(), {
    posture: posture(),
    draftText: draftText(),
    liveWorldRevision: liveRevision(),
    locale: props.locale,
  });
  const selectPosture = (code) => {
    setLocalPosture(code);
    const next = resolvePreFlightEchoView(gp(), {
      posture: code,
      draftText: draftText(),
      liveWorldRevision: liveRevision(),
      locale: props.locale,
    });
    if (next && typeof props.onPostureChange === "function") {
      props.onPostureChange({ posture: code, guardrails: next.resolvedGuardrails });
    }
  };
  return (
    <Show when={view()}>
      {(echo) => (
        <section
          class="card preflight-intent-echo-card"
          data-preflight-intent-echo
          data-preflight-posture={echo().posture}
          data-preflight-phase="draft_preview_only"
          data-preflight-stale={echo().isStale ? "1" : "0"}
          aria-live="polite"
        >
          <div class="badge-row">
            <span class="badge" data-preflight-draft-badge>{echo().draftPhaseLabel}</span>
            {(() => { const h = getPhase4MidgameHelpUnit("H07", props.locale); return <InlineHelpTip id={h.id} locale={props.locale} label={h.label} title={h.title} lines={h.lines} />; })()}
            <Show when={echo().isStale}>
              <span class="badge badge--warn" data-preflight-stale-badge role="status">
                {echo().staleBadgeLabel}
              </span>
            </Show>
          </div>
          <div class="toolbar" role="group" aria-label={zh() ? "风险倾向档位" : "Risk posture presets"} data-preflight-posture-pills>
            <For each={RISK_POSTURE_OPTIONS}>
              {(opt) => (
                <button
                  type="button"
                  class={echo().posture === opt.code ? "badge badge--good" : "badge"}
                  aria-pressed={echo().posture === opt.code ? "true" : "false"}
                  data-preflight-posture-pill={opt.code}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => selectPosture(opt.code)}
                >
                  {zh() ? opt.zhLabel : opt.enLabel}
                </button>
              )}
            </For>
          </div>
          <p data-preflight-primary-goal>{echo().primaryGoalLine}</p>
          <Show when={echo().translationNote}>
            <p class="badge badge--warn" data-preflight-translation-hint>{echo().translationNote}</p>
          </Show>
          <p data-preflight-guardrail-ceiling>{echo().guardrailCeilingLine}</p>
          <p data-preflight-posture-disposition>{echo().postureDispositionLine}</p>
        </section>
      )}
    </Show>
  );
}
