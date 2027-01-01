import { Show } from "solid-js";

const SITE_ARCHETYPE_LABELS = Object.freeze({
  corridor_terminal_hub_site: ["干线终端枢纽选址", "Corridor terminal hub"],
  resource_adjacent_frontier_site: ["矿脉邻近前哨选址", "Resource-adjacent frontier"],
  shielded_basin_industrial_site: ["屏蔽盆地工业选址", "Shielded basin site"],
  relay_junction_logistics_site: ["中继交汇物流选址", "Relay junction hub"],
});

const PRESSURE_BAND_LABELS = Object.freeze({
  low: ["低", "low"],
  moderate: ["中", "moderate"],
  medium: ["中", "medium"],
  high: ["高", "high"],
  critical: ["严峻", "critical"],
  severe: ["严峻", "severe"],
});

function formatSiteArchetype(raw, isZh) {
  const key = String(raw || "").trim();
  const known = SITE_ARCHETYPE_LABELS[key.toLowerCase()];
  if (known) return isZh ? known[0] : known[1];
  return isZh ? key : key.replace(/_/g, " ");
}

function formatPressureBand(raw, isZh) {
  const key = String(raw || "").trim();
  const known = PRESSURE_BAND_LABELS[key.toLowerCase()];
  if (known) return isZh ? known[0] : known[1];
  return isZh ? key : key.replace(/_/g, " ");
}

export function Phase4Wave1IndustrialFrontierCard(props) {
  const zh = () => String(typeof props.locale === "function" ? props.locale() : props.locale || "en").toLowerCase().startsWith("zh");
  return (
    <Show when={props.surface}>
      {(v) => (
        <section class="card" data-testid="phase4-wave1-industrial-frontier-card">
          <div class="badge-row">
            <span class="badge badge--accent">{zh() ? "空间选址 · 合研蓝图 · 边疆科考" : "Site Tradeoff · Co-R&D Blueprint · Frontier Survey"}</span>
            <Show when={v().blueprint}>
              {(bp) => <span class="badge badge--good" data-testid="phase4-wave1-blueprint-badge">{`${zh() ? "蓝图" : "Blueprint"} #${bp().edition_serial} (-${bp().efficiency_discount_bps} bps)`}</span>}
            </Show>
          </div>
          <Show when={v().siteTradeoff}>
            {(st) => <div class="feedback-detail" data-testid="phase4-wave1-site-tradeoff">{zh() ? `厂区 ${st().factory_id} → ${st().chosen_site_id} (${formatSiteArchetype(st().chosen_archetype, true)}) · 缓解压力：${formatPressureBand(st().mitigation_pressure_band, true)}` : `Factory ${st().factory_id} → ${st().chosen_site_id} (${formatSiteArchetype(st().chosen_archetype, false)}) · Mitigation: ${formatPressureBand(st().mitigation_pressure_band, false)}`}</div>}
          </Show>
          <Show when={v().frontierNote}>
            {(fn) => <div class="feedback-summary" data-testid="phase4-wave1-frontier-note">{zh() ? fn().text_zh : fn().text_en}</div>}
          </Show>
        </section>
      )}
    </Show>
  );
}
