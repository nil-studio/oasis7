import { For, Show } from "solid-js";
import * as core from "./legacy_core.js";
import {
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
} from "./pixel_world_beacons_crises.js";
import {
  isDepotDegraded,
  resolveCorridorEndpointHealth,
} from "./pixel_world_tactical_units.js";

function tr(locale, zh, en) {
  return core.isLocaleZh(locale) ? zh : en;
}

export function computePixelWorldVitalMetrics(renderState) {
  const rs = renderState || {};
  const rawPct = Number(rs?.commercial_surface?.objective?.progress_percent);
  const objectivePct = Number.isFinite(rawPct)
    ? Math.max(0, Math.min(100, Math.round(rawPct)))
    : null;

  let healthyRoutes = 0;
  let throttledRoutes = 0;
  let blockedRoutes = 0;
  for (const link of rs.links || []) {
    const st = String(link?.status || "active").toLowerCase();
    if (st === "blocked") {
      blockedRoutes += 1;
      continue;
    }
    const ep = resolveCorridorEndpointHealth(link, rs);
    if (st === "degraded" || ep?.endpointDegraded) {
      throttledRoutes += 1;
    } else {
      healthyRoutes += 1;
    }
  }

  let healthyDepots = 0;
  let degradedDepots = 0;
  for (const depot of rs.micro_depot_facilities || rs.microDepotFacilities || []) {
    if (isDepotDegraded(depot)) degradedDepots += 1;
    else healthyDepots += 1;
  }

  const beacons = resolveEffectiveSiteBeacons(rs);
  const crises = resolveEffectiveSpatialCrises(rs);

  return {
    objectivePct,
    healthyRoutes,
    throttledRoutes,
    blockedRoutes,
    healthyDepots,
    degradedDepots,
    beaconCount: beacons.length,
    coLocatedBeacons: beacons.filter((b) => Boolean(b?.co_located_fulfillable)).length,
    crisisCount: crises.length,
  };
}

// Pure read-only 10-segment luminous objective progress meter.
// Uses only <div>/<span> and avoids reserved diagnostics words so existing
// supporting-context HUD structural contracts remain 100% intact.
export function PixelWorldObjectiveProgressMeter(props) {
  const pct = () => {
    const obj = typeof props.objective === "function" ? props.objective() : props.objective;
    const raw = Number(obj?.progress_percent);
    return Number.isFinite(raw) ? Math.max(0, Math.min(100, Math.round(raw))) : null;
  };
  const litSegments = () => {
    const val = pct();
    if (val === null) return 0;
    return Math.max(val > 0 ? 1 : 0, Math.min(10, Math.round(val / 10)));
  };

  return (
    <Show when={pct() !== null}>
      <div
        class="pixel-world-objective-meter"
        data-testid="pixel-world-objective-meter"
        role="progressbar"
        aria-valuemin="0"
        aria-valuemax="100"
        aria-valuenow={pct()}
      >
        <div class="pixel-world-objective-meter__segments" aria-hidden="true">
          <For each={[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]}>
            {(idx) => (
              <span
                class={`pixel-world-objective-meter__seg${idx < litSegments() ? " pixel-world-objective-meter__seg--lit" : ""}`}
              />
            )}
          </For>
        </div>
        <span class="pixel-world-objective-meter__pct">
          {tr(props.locale?.(), `推进 ${pct()}%`, `${pct()}%`)}
        </span>
      </div>
    </Show>
  );
}

export function PixelWorldRadarVitalStrip(props) {
  const metrics = () => computePixelWorldVitalMetrics(
    typeof props.renderState === "function" ? props.renderState() : props.renderState,
  );
  const hasAny = () => {
    const m = metrics();
    return (m.healthyRoutes + m.throttledRoutes + m.blockedRoutes) > 0
      || (m.healthyDepots + m.degradedDepots) > 0
      || m.beaconCount > 0
      || m.crisisCount > 0;
  };

  return (
    <Show when={hasAny()}>
      <div class="pixel-world-radar-vitals" data-testid="pixel-world-radar-vitals">
        <Show when={(metrics().healthyRoutes + metrics().throttledRoutes + metrics().blockedRoutes) > 0}>
          <span
            class={`pixel-world-radar-vital-pill${metrics().blockedRoutes > 0 ? " pixel-world-radar-vital-pill--bad" : metrics().throttledRoutes > 0 ? " pixel-world-radar-vital-pill--warn" : " pixel-world-radar-vital-pill--good"}`}
          >
            {metrics().throttledRoutes > 0 || metrics().blockedRoutes > 0
              ? tr(
                props.locale?.(),
                `干线 ${metrics().healthyRoutes}畅 · ${metrics().throttledRoutes + metrics().blockedRoutes}限`,
                `Routes ${metrics().healthyRoutes} OK · ${metrics().throttledRoutes + metrics().blockedRoutes} Slow`,
              )
              : tr(
                props.locale?.(),
                `干线 ${metrics().healthyRoutes} 畅通`,
                `Routes ${metrics().healthyRoutes} OK`,
              )}
          </span>
        </Show>
        <Show when={(metrics().healthyDepots + metrics().degradedDepots) > 0}>
          <span
            class={`pixel-world-radar-vital-pill${metrics().degradedDepots > 0 ? " pixel-world-radar-vital-pill--warn" : " pixel-world-radar-vital-pill--good"}`}
          >
            {metrics().degradedDepots > 0
              ? tr(
                props.locale?.(),
                `微仓 ${metrics().healthyDepots}稳 · ${metrics().degradedDepots}警`,
                `Depots ${metrics().healthyDepots} OK · ${metrics().degradedDepots} Warn`,
              )
              : tr(
                props.locale?.(),
                `微仓 ${metrics().healthyDepots} 正常`,
                `Depots ${metrics().healthyDepots} OK`,
              )}
          </span>
        </Show>
        <Show when={metrics().beaconCount > 0}>
          <span class="pixel-world-radar-vital-pill pixel-world-radar-vital-pill--accent">
            {tr(props.locale?.(), `◈ ${metrics().beaconCount} 信标`, `◈ ${metrics().beaconCount} Beacons`)}
          </span>
        </Show>
        <Show when={metrics().crisisCount > 0}>
          <span class="pixel-world-radar-vital-pill pixel-world-radar-vital-pill--warn">
            {tr(props.locale?.(), `⚡ ${metrics().crisisCount} 锋面`, `⚡ ${metrics().crisisCount} Storm`)}
          </span>
        </Show>
      </div>
    </Show>
  );
}
