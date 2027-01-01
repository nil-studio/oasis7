import { For, Show } from "solid-js";
import { BoundedProgress } from "./surfaces/bounded_progress.jsx";

// Read-only NextDispatchCliffhangerViewV1 progress bar rendered strictly inside
// the 70%..=95% committed progress window (logical ticks/units only).
export function NextDispatchCliffhangerBar(props) {
  const zh = () => String(props.locale || "en").startsWith("zh");
  return (
    <Show when={props.view}>
      {(c) => (
        <section
          class="card cliffhanger-bar"
          data-next-dispatch-cliffhanger
          data-cliffhanger-progress-bps={String(c().progressBps)}
        >
          <div class="badge-row">
            <span class="badge badge--accent">
              {zh() ? "下一步预告" : "Next Move Preview"}
            </span>
            <span class="badge" data-cliffhanger-pct>{`${c().progressPct}%`}</span>
            <span class="badge" data-cliffhanger-units>
              {`${c().completedUnits} / ${c().targetUnits}`}
            </span>
          </div>
          <BoundedProgress max={10000} value={c().progressBps} ariaLabel={zh() ? "下一步触发进度" : "Next move progress"} />
          <p data-cliffhanger-headline role="status" aria-live="polite">
            {c().headline || (zh()
              ? `${c().milestoneSummary} · 距触发还差 ${c().remainingTicksOrUnits}`
              : `${c().milestoneSummary} · ${c().remainingTicksOrUnits} remaining`)}
          </p>
        </section>
      )}
    </Show>
  );
}

// Privacy-scoped bilingual AsyncReliefEchoV1 badge list for WorldFeedPanel.
export function AsyncReliefEchoList(props) {
  const zh = () => String(props.locale || "en").startsWith("zh");
  return (
    <Show when={Array.isArray(props.echoes) && props.echoes.length > 0}>
      <section class="world-feed__relief-echoes" data-async-relief-echo-list role="region" aria-label={zh() ? "异步救援回响" : "Async relief echoes"}>
        <span class="sr-only" role="status" aria-live="polite">
          {zh()
            ? `异步救援回响 ${props.echoes.length} 条`
            : `${props.echoes.length} async relief ${props.echoes.length === 1 ? "echo" : "echoes"}`}
        </span>
        <For each={props.echoes}>
          {(echo) => {
            const siteLabel = () => props.resolveSiteLabel?.(echo.siteOrLocationId) || "";
            return (
              <article
                class="event-card world-feed__relief-echo"
                data-async-relief-echo={echo.settlementId}
                data-relief-crisis-tag={echo.crisisContextTag || undefined}
              >
                <div class="badge-row">
                  <span class="badge badge--good">
                    {zh() ? "异步救援回响" : "Async Relief Echo"}
                  </span>
                  <Show when={echo.crisisContextTag}>
                    <span class="badge badge--warn" data-relief-context-badge>
                      {echo.crisisContextTag}
                    </span>
                  </Show>
                  <span class="badge badge--accent" data-relief-assisted-count>
                    {zh()
                      ? `累计独立协助 ${echo.cumulativeUniqueAssistedCount}`
                      : `Unique assisted ${echo.cumulativeUniqueAssistedCount}`}
                  </span>
                </div>
                <p data-relief-summary>{echo.summaryLine}</p>
                <Show when={echo.siteOrLocationId && typeof props.onPanToSite === "function"}>
                  <button
                    type="button"
                    class="world-feed__module-locate world-feed__pan-stage"
                    data-world-feed-pan-stage={`location:${echo.siteOrLocationId}`}
                    onClick={() => props.onPanToSite(echo.siteOrLocationId)}
                  >
                    {siteLabel()
                      ? (zh() ? `⊕ 居中: ${siteLabel()}` : `⊕ Center: ${siteLabel()}`)
                      : (zh() ? "⊕ 视野居中" : "⊕ Center View")}
                  </button>
                </Show>
              </article>
            );
          }}
        </For>
      </section>
    </Show>
  );
}
