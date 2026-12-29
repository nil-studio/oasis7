import { Show, createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { BeaconCrisisInspectorCard } from "./beacon_crisis_inspector_card.jsx";
import {
  computeStormExposedAgents,
  drawSelectedBeaconFulfillmentRing,
  drawStormExposureTethers,
  drawSupplyConvoyPackets,
} from "./pixel_world_convoy_exposure.js";
import { syncGameplayBeaconsCrisesCallsign } from "./pixel_world_beacons_crises.js";
import { pixelWorldSelectedEntityLabel } from "./pixel_world_identity.js";
import { formatPixelWorldEntitySpatialTag } from "./pixel_world_radar_minimap.jsx";
import { PixelWorldCanvasLegend, pixelWorldVisualState } from "./pixel_world_visual_clarity.jsx";

function createMockCanvas2d() {
  const fillRects = [];
  const strokeRects = [];
  const arcs = [];
  const dashes = [];
  const pills = [];
  const ctx = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    globalAlpha: 1,
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    stroke: vi.fn(),
    fill: vi.fn(),
    setLineDash: vi.fn((d) => dashes.push(d)),
    fillRect: vi.fn((x, y, w, h) => fillRects.push({ x, y, w, h, fillStyle: ctx.fillStyle })),
    strokeRect: vi.fn((x, y, w, h) => strokeRects.push({ x, y, w, h, strokeStyle: ctx.strokeStyle })),
    arc: vi.fn((x, y, r) => arcs.push({ x, y, r, strokeStyle: ctx.strokeStyle })),
    createRadialGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
  };
  const drawPill = vi.fn((_, text, x, y, opts) => pills.push({ text, x, y, opts }));
  return { ctx, fillRects, strokeRects, arcs, dashes, pills, drawPill };
}

function buildRound22RenderState() {
  return {
    locale: "zh",
    world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 },
    locations: [
      { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000, z_cm: 0 } },
      { id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_220_000, z_cm: 0 } },
      { id: "loc-2", name: "东脊采掘前哨", pos: { x_cm: 8_350_000, y_cm: 1_580_000, z_cm: 0 } },
    ],
    agents: [
      { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 3_880_000, y_cm: 1_620_000, z_cm: 0 } },
      { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5_380_000, y_cm: 2_420_000, z_cm: 0 } },
      { id: "agent-2", name: "勘探先驱 2 号", location_id: "loc-2", pos: { x_cm: 7_850_000, y_cm: 1_880_000, z_cm: 0 } },
    ],
    micro_depot_facilities: [
      { id: "depot-0", location_id: "loc-0", status: "active", throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
      { id: "depot-1", location_id: "loc-1", status: "degraded", throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false },
    ],
    module_visual_entities: [],
    fragment_terrain: [],
    visual_hotspots: [
      { id: "hs-1", kind: "blocker", label: "辐射告警", pos: { x_cm: 3_520_000, y_cm: 2_220_000, z_cm: 0 } },
    ],
    links: [
      {
        id: "route-healthy",
        kind: "supply_route",
        status: "active",
        source_location_id: "loc-0",
        target_location_id: "loc-0",
        from: { x_cm: 2_100_000, y_cm: 1_400_000, z_cm: 0 },
        to: { x_cm: 4_800_000, y_cm: 1_900_000, z_cm: 0 },
      },
      {
        id: "route-throttled",
        kind: "logistics_route",
        status: "degraded",
        source_location_id: "loc-1",
        target_location_id: "loc-2",
        from: { x_cm: 6_100_000, y_cm: 2_220_000, z_cm: 0 },
        to: { x_cm: 8_350_000, y_cm: 1_580_000, z_cm: 0 },
      },
      {
        id: "route-blocked",
        kind: "logistics_route",
        status: "blocked",
        from: { x_cm: 1_500_000, y_cm: 3_500_000, z_cm: 0 },
        to: { x_cm: 4_500_000, y_cm: 3_900_000, z_cm: 0 },
      },
    ],
    site_beacons: [
      {
        id: "bcn-south-alloy-buy",
        beacon_id: "bcn-south-alloy-buy",
        site_id: "loc-1",
        location_id: "loc-1",
        side: "buy",
        material_kind: "alloy_plate",
        remaining_qty: 8,
        unit_price_electricity_or_oc: 3,
        settlement_currency: "electricity",
        remaining_ttl_ticks: 18,
        co_located_fulfillable: true,
        label: "南麓路基合金求购信标",
        pos: { x_cm: 6_680_000, y_cm: 2_620_000, z_cm: 0 },
      },
    ],
    spatial_crises: [
      {
        id: "crisis-east-solar-01",
        crisis_id: "crisis-east-solar-01",
        kind: "solar_storm",
        phase: "forecast",
        severity: 3,
        remaining_lead_ticks: 3,
        expected_active_duration_ticks: 6,
        location_id: "loc-2",
        label: "东脊走廊太阳风前锋",
        pos: { x_cm: 7_350_000, y_cm: 2_460_000, z_cm: 0 },
      },
    ],
    selection: { kind: "site_beacon", id: "bcn-south-alloy-buy" },
  };
}

describe("Round 22 supply convoy cargo canisters, storm-front exposure vectors & beacon/crisis tactical inspector", () => {
  beforeEach(() => {
    syncGameplayBeaconsCrisesCallsign({ siteBeacons: [], spatialCrises: [] });
  });

  afterEach(() => {
    cleanup();
    syncGameplayBeaconsCrisesCallsign({ siteBeacons: [], spatialCrises: [] });
  });

  it("renders emerald 3-canister convoy flow on healthy corridors, 1 amber canister on throttled corridors, storm exposure tethers, and beacon fulfillment ring", () => {
    const rs = buildRound22RenderState();
    const cam = { zoom: 1, pan_x_px: 0, pan_y_px: 0 };
    const { ctx, fillRects, strokeRects, arcs, pills, drawPill } = createMockCanvas2d();

    const exposures = computeStormExposedAgents(rs);
    expect(exposures).toHaveLength(1);
    expect(exposures[0].agent.id).toBe("agent-2");
    expect(exposures[0].distLabel).toBe("7.7 km");

    drawSupplyConvoyPackets(ctx, rs, 1280, 760, cam, 900);
    // 3 emerald cargo canister pods + 1 amber throttled cargo canister pod = 4 main pods stroked
    expect(strokeRects).toHaveLength(4);
    expect(fillRects.some((r) => r.fillStyle === "#10b981")).toBe(true);
    expect(fillRects.some((r) => r.fillStyle === "#fb923c")).toBe(true);

    drawStormExposureTethers(ctx, rs, 1280, 760, cam, null, true, 900, drawPill);
    expect(pills.some((p) => p.text.includes("⚡ 锋面 7.7 km"))).toBe(true);

    drawSelectedBeaconFulfillmentRing(ctx, rs, 1280, 760, cam, null, 900);
    expect(arcs.length).toBeGreaterThanOrEqual(2);
  });

  it("resolves readable labels, spatial tags, core.select projection, and conditional ◈ 供需信标 legend spotlight for site_beacon & spatial_crisis", () => {
    const rs = buildRound22RenderState();
    const vs = pixelWorldVisualState(rs);

    expect(pixelWorldSelectedEntityLabel(vs, { kind: "site_beacon", id: "bcn-south-alloy-buy" }, true)).toBe("南麓路基合金求购信标");
    expect(pixelWorldSelectedEntityLabel(vs, { kind: "spatial_crisis", id: "crisis-east-solar-01" }, true)).toBe("东脊走廊太阳风前锋");

    expect(formatPixelWorldEntitySpatialTag(vs, { kind: "site_beacon", id: "bcn-south-alloy-buy" }, true)).toBe("◈ 求购 合金板 ×8 · 66.8 km, 26.2 km");
    expect(formatPixelWorldEntitySpatialTag(vs, { kind: "spatial_crisis", id: "crisis-east-solar-01" }, true)).toBe("⏱ 预警 T-3 · 73.5 km, 24.6 km");

    core.state.snapshot = {
      model: {
        agents: { "agent-1": rs.agents[1], "agent-2": rs.agents[2] },
        locations: { "loc-1": rs.locations[1], "loc-2": rs.locations[2] },
      },
      player_gameplay: {
        readable_site_beacons: rs.site_beacons,
        visible_spatial_crises: rs.spatial_crises,
      },
    };

    expect(core.select({ kind: "site_beacon", id: "bcn-south-alloy-buy" })).toEqual({
      ok: true,
      kind: "site_beacon",
      id: "bcn-south-alloy-buy",
    });
    expect(core.state.selectedKind).toBe("site_beacon");

    expect(core.select("spatial_crisis:crisis-east-solar-01")).toEqual({
      ok: true,
      kind: "spatial_crisis",
      id: "crisis-east-solar-01",
    });
    expect(core.state.selectedKind).toBe("spatial_crisis");

    const view = render(() => <PixelWorldCanvasLegend locale={() => "zh"} renderState={() => rs} />);
    expect(screen.getByTestId("legend-count-beacon")).toHaveTextContent("1");
    expect(screen.getByTestId("legend-count-blocker")).toHaveTextContent("2");
    const beaconFilter = view.container.querySelector('[data-legend-filter="beacon"]');
    expect(beaconFilter).not.toBeNull();
  });

  it("renders BeaconCrisisInspectorCard for site_beacon & spatial_crisis and prefills fulfillment / storm-hold agent drafts", () => {
    const rs = buildRound22RenderState();
    core.state.uiLocale = "zh";
    core.state.auth = { ...(core.state.auth || {}), playerId: "player-cmd-01", boundAgentId: "agent-1" };
    core.state.snapshot = {
      model: {
        agents: {
          "agent-1": rs.agents[1],
          "agent-2": rs.agents[2],
        },
        locations: {
          "loc-1": rs.locations[1],
          "loc-2": rs.locations[2],
        },
        agent_player_bindings: {
          "agent-1": "player-cmd-01",
          "agent-2": "player-cmd-01",
        },
      },
      player_gameplay: {
        readable_site_beacons: rs.site_beacons,
        visible_spatial_crises: rs.spatial_crises,
      },
    };

    const selectedTargets = [];
    const prefilled = [];
    core.applySelection({ kind: "site_beacon", id: "bcn-south-alloy-buy" });

    const beaconView = render(() => (
      <BeaconCrisisInspectorCard
        locale={() => "zh"}
        renderState={() => rs}
        onSelectTarget={(t) => selectedTargets.push(t)}
        onDraftPrefilled={(msg, posture) => prefilled.push({ msg, posture })}
      />
    ));

    expect(beaconView.container.textContent).toContain("南麓路基合金求购信标");
    expect(beaconView.container.textContent).toContain("合金板 ×8");
    expect(beaconView.container.textContent).toContain("单价 3⚡ · 总计 24⚡");
    expect(beaconView.container.textContent).toContain("重装货运机 1 号");

    fireEvent.click(screen.getByTestId("beacon-draft-fulfillment-btn"));
    expect(selectedTargets.at(-1)).toEqual({ kind: "agent", id: "agent-1" });
    expect(core.state.chatDraft.message).toContain("南麓路基合金求购信标");
    expect(core.state.chatDraft.message).toContain("合金板 ×8");
    cleanup();

    core.applySelection({ kind: "spatial_crisis", id: "crisis-east-solar-01" });
    const crisisView = render(() => (
      <BeaconCrisisInspectorCard
        locale={() => "zh"}
        renderState={() => rs}
        onSelectTarget={(t) => selectedTargets.push(t)}
        onDraftPrefilled={(msg, posture) => prefilled.push({ msg, posture })}
      />
    ));

    expect(crisisView.container.textContent).toContain("东脊走廊太阳风前锋");
    expect(crisisView.container.textContent).toContain("勘探先驱 2 号");
    fireEvent.click(screen.getByTestId("crisis-draft-evac-btn"));
    expect(selectedTargets.at(-1)).toEqual({ kind: "agent", id: "agent-2" });
    expect(core.state.chatDraft.riskPosture).toBe("halt_on_risk");
    expect(prefilled.at(-1)?.posture).toBe("halt_on_risk");
  });

  it("keeps chat-composer focus handoff alive across BeaconCrisisInspectorCard unmount on selection switch while aborting if target drifts away", () => {
    vi.useFakeTimers();
    try {
      const rs = buildRound22RenderState();
      core.state.uiLocale = "zh";
      core.state.auth = { ...(core.state.auth || {}), playerId: "player-cmd-01", boundAgentId: "agent-1" };
      core.state.snapshot = {
        model: {
          agents: { "agent-1": rs.agents[1] },
          locations: { "loc-1": rs.locations[1] },
          agent_player_bindings: { "agent-1": "player-cmd-01" },
        },
        player_gameplay: { readable_site_beacons: rs.site_beacons, visible_spatial_crises: [] },
      };
      core.applySelection({ kind: "site_beacon", id: "bcn-south-alloy-buy" });
      const [activeKind, setActiveKind] = createSignal("site_beacon");

      const host = render(() => (
        <Show
          when={activeKind() !== "agent"}
          fallback={(
            <div id="viewer-details-panel">
              <textarea id="agent-chat-message" />
            </div>
          )}
        >
          <BeaconCrisisInspectorCard
            locale={() => "zh"}
            renderState={() => rs}
            onSelectTarget={(t) => {
              core.applySelection(t, { preserveInteractionDrafts: true });
              setActiveKind(t.kind);
            }}
          />
        </Show>
      ));

      fireEvent.click(screen.getByTestId("beacon-draft-fulfillment-btn"));
      // Inspector card unmounted synchronously, composer mounted in its place
      expect(host.container.querySelector('[data-testid="beacon-draft-fulfillment-btn"]')).toBeNull();
      const composer = host.container.querySelector("#viewer-details-panel #agent-chat-message");
      expect(composer).not.toBeNull();
      expect(document.activeElement).not.toBe(composer);

      vi.advanceTimersByTime(35);
      expect(document.activeElement).toBe(composer);
    } finally {
      vi.useRealTimers();
    }
  });
});
