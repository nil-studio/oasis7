import { tr } from "./viewer_i18n.js";
import { For, Show } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import {
  classifyAgentChassisRole,
  formatAgentChassisRoleLabel,
} from "./pixel_world_tactical_units.js";

function truncateSvgLabel(text, maxZh = 7, maxEn = 15, isZh = true) {
  const s = String(text || "").trim();
  const limit = isZh ? maxZh : maxEn;
  return s.length > limit ? `${s.slice(0, limit)}…` : s;
}

export function classifyResourceCategory(kind) {
  const k = String(kind || "").trim().toLowerCase();
  if (k === "electricity" || k === "power" || k === "carbon_fuel") {
    return { category: "energy", glyph: "⚡" };
  }
  if (k === "repair_kit" || k === "data") {
    return { category: "maintenance", glyph: "🔧" };
  }
  if (k.includes("rare_earth") || k.includes("uranium") || k.includes("thorium")) {
    return { category: "rare", glyph: "❖" };
  }
  if (k.includes("ingot") || k.includes("alloy") || k.includes("wire") || k === "iron") {
    return { category: "refined", glyph: "▣" };
  }
  return { category: "raw", glyph: "◈" };
}

const MODULE_DOMAIN_LABELS = {
  runtime_factory: ["冶炼制造系统", "Foundry System"],
  runtime_power: ["能源并网系统", "Power Grid"],
  runtime_relay: ["信标通信系统", "Relay Network"],
  runtime_depot: ["微仓储运系统", "Depot System"],
  runtime_module: ["标准工业模块", "Industrial Module"],
};

export function formatHumanizedModuleDomain(moduleId, isZh) {
  const raw = String(moduleId || "runtime_module").trim();
  const pair = MODULE_DOMAIN_LABELS[raw.toLowerCase()];
  if (pair) return isZh ? pair[0] : pair[1];
  if (isZh) return raw;
  return raw
    .replace(/[_-]+/g, " ")
    .replace(/\b[a-z]/g, (ch) => ch.toUpperCase());
}

export function RoverCockpitTelemetryStrip(props) {
  const zh = () => core.isLocaleZh(props.locale?.());
  const agent = () => (typeof props.agent === "function" ? props.agent() : props.agent);
  const powerUnits = () => {
    const res = agent()?.resources || {};
    return Math.max(0, Number(res.electricity ?? res.power ?? 0) || 0);
  };
  const lowPower = () => powerUnits() > 0 && powerUnits() < 15;
  const litPowerSegs = () => {
    const u = powerUnits();
    if (u <= 0) return 0;
    return Math.max(1, Math.min(10, Math.round((u / 50) * 10)));
  };
  const payloadSummary = () => {
    const res = agent()?.resources || {};
    let total = 0;
    let stacks = 0;
    for (const [, count] of Object.entries(res)) {
      const n = Number(count);
      if (Number.isFinite(n) && n > 0) {
        total += n;
        stacks += 1;
      }
    }
    return { total, stacks };
  };
  const roleLabel = () => {
    const ag = agent();
    if (!ag) return "";
    const activeId = core.state.auth?.boundAgentId || null;
    const role = classifyAgentChassisRole(ag, { commercial_surface: { active_agent_id: activeId } });
    return formatAgentChassisRoleLabel(role, zh(), Boolean(ag.id && ag.id === activeId));
  };

  return (
    <Show when={agent()}>
      <div class="rover-cockpit-telemetry" data-testid="rover-cockpit-telemetry">
        <div class="rover-cockpit-telemetry__meta">
          <span class="rover-cockpit-telemetry__role">{roleLabel()}</span>
          <span class="rover-cockpit-telemetry__payload">
            {tr(
              props.locale?.(),
              `总载 ${payloadSummary().total} · ${payloadSummary().stacks} 类`,
              `${payloadSummary().total} u · ${payloadSummary().stacks} stacks`,
            )}
          </span>
        </div>
        <div class="rover-power-meter" data-testid="rover-power-meter" data-low-power={lowPower() ? "true" : "false"}>
          <span class="rover-power-meter__label">
            {tr(props.locale?.(), `⚡ 电力 ${powerUnits()}`, `⚡ Power ${powerUnits()}`)}
          </span>
          <div class="rover-power-meter__segs" aria-hidden="true">
            <For each={[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]}>
              {(idx) => (
                <span
                  class={`rover-power-meter__seg${idx < litPowerSegs() ? (lowPower() ? " rover-power-meter__seg--warn" : " rover-power-meter__seg--lit") : ""}`}
                />
              )}
            </For>
          </div>
        </div>
      </div>
    </Show>
  );
}

export function StationSchematicMiniDiagram(props) {
  const zh = () => core.isLocaleZh(props.locale?.());
  const interactive = () => typeof props.onSelectTarget === "function";
  const hubLabel = () => truncateSvgLabel(props.hubName?.() || "Hub", 6, 14, zh());
  const depot = () => props.depot?.() || null;
  const facilities = () => (props.facilities?.() || []).slice(0, 2);
  const neighbors = () => (props.neighbors?.() || []).slice(0, 2);
  const circ = 2 * Math.PI * 16;
  const dashFill = () => {
    const pct = depot()?.pct;
    if (pct === null || pct === undefined) return `${circ * 0.75} ${circ}`;
    const filled = (Math.max(6, Math.min(100, pct)) / 100) * circ;
    return `${filled.toFixed(1)} ${circ.toFixed(1)}`;
  };

  return (
    <div class="tactical-schematic-wrap" data-testid="station-schematic-mini-diagram">
      <svg class="tactical-schematic-svg" viewBox="0 0 304 88" role="group" aria-label={tr(props.locale?.(), "站点拓扑连接示意图", "Station topology schematic")}>
        <rect x="1" y="1" width="302" height="86" rx="8" fill="rgba(5, 13, 20, 0.9)" stroke="rgba(94, 234, 212, 0.24)" stroke-width="1" />
        <line x1="152" y1="8" x2="152" y2="80" stroke="rgba(125, 211, 252, 0.08)" stroke-dasharray="2 3" />

        {/* Left Facility Conduits & Clickable Nodes */}
        <For each={facilities()}>
          {(fac, idx) => {
            const ny = () => (facilities().length === 1 ? 44 : (idx() === 0 ? 25 : 63));
            const color = () => (fac.isSmelter ? "#fbbf24" : "#38bdf8");
            const selectFacility = () => props.onSelectTarget?.({ kind: "module_visual", id: fac.id });
            return (
              <g
                class="tactical-schematic-node"
                data-testid={`schematic-node-facility-${fac.id}`}
                role={interactive() ? "button" : undefined}
                tabindex={interactive() ? "0" : undefined}
                aria-label={interactive() ? tr(props.locale?.(), `查看设施 ${fac.label || fac.id}`, `Inspect facility ${fac.label || fac.id}`) : undefined}
                onClick={selectFacility}
                onKeyDown={(event) => {
                  if (interactive() && (event.key === "Enter" || event.key === " ")) {
                    event.preventDefault();
                    selectFacility();
                  }
                }}
              >
                <path d={`M 96 ${ny()} C 116 ${ny()}, 120 44, 134 44`} fill="none" stroke={color()} stroke-width="1.3" stroke-dasharray="3 2.5" opacity="0.78" />
                <rect x="8" y={ny() - 12} width="88" height="24" rx="5" fill="rgba(12, 24, 36, 0.94)" stroke={color()} stroke-width="1" />
                <text x="52" y={ny() - 1.5} text-anchor="middle" fill="#f1f5f9" font-size="8.5" font-weight="700">
                  {truncateSvgLabel(fac.label, 6, 13, zh())}
                </text>
                <text x="52" y={ny() + 8} text-anchor="middle" fill="#94a3b8" font-size="7.2">
                  {[fac.statusTag, fac.distance].filter(Boolean).join(" · ")}
                </text>
              </g>
            );
          }}
        </For>

        {/* Right Neighbor Hub Corridors & Clickable Nodes */}
        <For each={neighbors()}>
          {(nb, idx) => {
            const ny = () => (neighbors().length === 1 ? 44 : (idx() === 0 ? 25 : 63));
            const color = () => (nb.degraded ? "#fb923c" : "#34d399");
            const selectNeighbor = () => props.onSelectTarget?.({ kind: "location", id: nb.id });
            return (
              <g
                class="tactical-schematic-node"
                data-testid={`schematic-node-hub-${nb.id}`}
                role={interactive() ? "button" : undefined}
                tabindex={interactive() ? "0" : undefined}
                aria-label={interactive() ? tr(props.locale?.(), `查看邻近站点 ${nb.label || nb.id}`, `Inspect neighbor hub ${nb.label || nb.id}`) : undefined}
                onClick={selectNeighbor}
                onKeyDown={(event) => {
                  if (interactive() && (event.key === "Enter" || event.key === " ")) {
                    event.preventDefault();
                    selectNeighbor();
                  }
                }}
              >
                <path d={`M 170 44 C 184 44, 188 ${ny()}, 208 ${ny()}`} fill="none" stroke={color()} stroke-width="1.4" stroke-dasharray={nb.degraded ? "3 2.5" : undefined} opacity="0.82" />
                <rect x="208" y={ny() - 12} width="88" height="24" rx="5" fill="rgba(10, 24, 28, 0.94)" stroke={color()} stroke-width="1" />
                <text x="252" y={ny() - 1.5} text-anchor="middle" fill="#f1f5f9" font-size="8.5" font-weight="700">
                  {truncateSvgLabel(nb.label, 6, 13, zh())}
                </text>
                <text x="252" y={ny() + 8} text-anchor="middle" fill={nb.degraded ? "#fdba74" : "#a7f3d0"} font-size="7.2">
                  {[nb.distance, nb.depotNote].filter(Boolean).join(" · ")}
                </text>
              </g>
            );
          }}
        </For>

        {/* Center Locked Station Hub Core + Circular Depot Gauge */}
        <circle cx="152" cy="39" r="16" fill="rgba(8, 28, 30, 0.96)" stroke="rgba(148, 163, 184, 0.22)" stroke-width="2.6" />
        <circle
          cx="152"
          cy="39"
          r="16"
          fill="none"
          stroke={depot()?.degraded ? "#fb923c" : "#34d399"}
          stroke-width="2.6"
          stroke-dasharray={dashFill()}
          transform="rotate(-90 152 39)"
        />
        <text x="152" y="42" text-anchor="middle" fill="#ecfdf5" font-size="8.8" font-weight="800">
          {depot()?.pct !== null && depot()?.pct !== undefined ? `${depot().pct}%` : "▣"}
        </text>
        <text x="152" y="72" text-anchor="middle" fill="#e2e8f0" font-size="8.5" font-weight="700">
          {hubLabel()}
        </text>
      </svg>
    </div>
  );
}

export function FacilityConduitMiniDiagram(props) {
  const zh = () => core.isLocaleZh(props.locale?.());
  const info = () => (typeof props.info === "function" ? props.info() : props.info);
  const accent = () => (info()?.isSmelter ? "#fbbf24" : "#38bdf8");
  const hubStroke = () => (info()?.depot?.degraded ? "#fb923c" : "#34d399");
  const canSelectHub = () => Boolean(info()?.hubId && typeof props.onSelectTarget === "function");

  return (
    <Show when={info()}>
      <div class="tactical-schematic-wrap" data-testid="facility-conduit-mini-diagram">
        <svg class="tactical-schematic-svg" viewBox="0 0 304 62" role="group" aria-label={tr(props.locale?.(), "设施供能与站点管线图", "Facility conduit schematic")}>
          <rect x="1" y="1" width="302" height="60" rx="8" fill="rgba(5, 13, 20, 0.9)" stroke="rgba(125, 211, 252, 0.24)" stroke-width="1" />

          {/* Left Source Node */}
          <rect x="8" y="13" width="82" height="36" rx="5" fill="rgba(15, 23, 36, 0.92)" stroke="rgba(167, 139, 250, 0.56)" stroke-width="1" />
          <text x="49" y="28" text-anchor="middle" fill="#e9d5ff" font-size="8" font-weight="700">
            {info().nearestVeinShort || tr(props.locale?.(), "扇区源场", "Sector Source")}
          </text>
          <text x="49" y="40" text-anchor="middle" fill="#94a3b8" font-size="7.2">
            {info().nearestVeinDist || tr(props.locale?.(), "原位采集", "Ambient Flux")}
          </text>

          <line x1="90" y1="31" x2="110" y2="31" stroke="rgba(167, 139, 250, 0.72)" stroke-width="1.4" stroke-dasharray="3 2" />

          {/* Center Facility Node */}
          <rect x="110" y="11" width="84" height="40" rx="6" fill="rgba(12, 27, 40, 0.96)" stroke={accent()} stroke-width="1.3" />
          <text x="152" y="27" text-anchor="middle" fill="#f8fafc" font-size="8.4" font-weight="700">
            {truncateSvgLabel(info().label, 6, 13, zh())}
          </text>
          <text x="152" y="40" text-anchor="middle" fill={info().isSmelter ? "#fde68a" : "#bae6fd"} font-size="7.3" font-weight="600">
            {info().domainShort}
          </text>

          <line x1="194" y1="31" x2="214" y2="31" stroke={accent()} stroke-width="1.6" stroke-dasharray="3.5 2" />

          {/* Right Associated Hub Node */}
          <g
            class={info().hubId ? "tactical-schematic-node" : undefined}
            data-testid={info().hubId ? `schematic-facility-hub-${info().hubId}` : undefined}
            role={canSelectHub() ? "button" : undefined}
            tabindex={canSelectHub() ? "0" : undefined}
            aria-label={canSelectHub() ? tr(props.locale?.(), `查看关联站点 ${info().hubLabel || info().hubId}`, `Inspect associated hub ${info().hubLabel || info().hubId}`) : undefined}
            onClick={() => info().hubId && props.onSelectTarget?.({ kind: "location", id: info().hubId })}
            onKeyDown={(event) => {
              if (canSelectHub() && (event.key === "Enter" || event.key === " ")) {
                event.preventDefault();
                props.onSelectTarget?.({ kind: "location", id: info().hubId });
              }
            }}
          >
            <rect x="214" y="13" width="82" height="36" rx="5" fill="rgba(10, 24, 28, 0.94)" stroke={hubStroke()} stroke-width="1.1" />
            <text x="255" y="28" text-anchor="middle" fill="#f1f5f9" font-size="8.2" font-weight="700">
              {truncateSvgLabel(info().hubLabel, 6, 13, zh())}
            </text>
            <text x="255" y="40" text-anchor="middle" fill={info().depot?.degraded ? "#fdba74" : "#a7f3d0"} font-size="7.2" font-weight="600">
              {info().depot?.pct !== null && info().depot?.pct !== undefined
                ? `${info().depot.pct}%${info().depot.unpaid ? tr(props.locale?.(), "·欠费", "·unpaid") : ""}`
                : (info().hubDistance || "-")}
            </text>
          </g>
        </svg>
      </div>
    </Show>
  );
}
