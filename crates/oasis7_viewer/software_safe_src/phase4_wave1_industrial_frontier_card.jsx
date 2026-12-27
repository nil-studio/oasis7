import { Show } from "solid-js";

export function normalizePhase4Wave1Surface(_snapshot, gameplay) {
  const raw = gameplay?.phase4_wave1_surface ?? gameplay?.phase4Wave1Surface;
  if (!raw || typeof raw !== "object") return null;
  const siteTradeoff = raw.site_tradeoff && typeof raw.site_tradeoff === "object" ? raw.site_tradeoff : null;
  const blueprint = raw.blueprint && typeof raw.blueprint === "object" ? raw.blueprint : null;
  const frontierNote = raw.frontier_note && typeof raw.frontier_note === "object" ? raw.frontier_note : null;
  if (!siteTradeoff && !blueprint && !frontierNote) return null;
  return { siteTradeoff, blueprint, frontierNote };
}

export function Phase4Wave1IndustrialFrontierCard(props) {
  const loc = () => (typeof props.locale === "function" ? props.locale() : props.locale || "en");
  const zh = () => String(loc()).toLowerCase().startsWith("zh");
  const s = () => props.surface;
  return (
    <Show when={s()}>
      {(v) => (
        <section class="card" data-testid="phase4-wave1-industrial-frontier-card">
          <div class="badge-row">
            <span class="badge badge--accent">
              {zh() ? "空间选址 · 合研蓝图 · 边疆科考" : "Site Tradeoff · Co-R&D Blueprint · Frontier Survey"}
            </span>
            <Show when={v().blueprint}>
              {(bp) => (
                <span class="badge badge--good" data-testid="phase4-wave1-blueprint-badge">
                  {zh()
                    ? `蓝图 #${bp().edition_serial} (-${bp().efficiency_discount_bps} bps)`
                    : `Blueprint #${bp().edition_serial} (-${bp().efficiency_discount_bps} bps)`}
                </span>
              )}
            </Show>
          </div>
          <Show when={v().siteTradeoff}>
            {(st) => (
              <div class="feedback-detail" data-testid="phase4-wave1-site-tradeoff">
                {zh()
                  ? `厂区 ${st().factory_id} → ${st().chosen_site_id} (${st().chosen_archetype}) · 缓解压力 ${st().mitigation_pressure_band}`
                  : `Factory ${st().factory_id} → ${st().chosen_site_id} (${st().chosen_archetype}) · Mitigation ${st().mitigation_pressure_band}`}
              </div>
            )}
          </Show>
          <Show when={v().frontierNote}>
            {(fn) => (
              <div class="feedback-summary" data-testid="phase4-wave1-frontier-note">
                {zh() ? fn().text_zh : fn().text_en}
              </div>
            )}
          </Show>
        </section>
      )}
    </Show>
  );
}
