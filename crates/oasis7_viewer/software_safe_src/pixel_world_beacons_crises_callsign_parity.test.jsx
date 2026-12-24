import { fireEvent, render } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import {
  collectBeaconAndCrisisHitRegions,
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
  drawSiteExchangeBeacons,
  drawSpatialCrisisOverlays,
  resolveOwnerRoverCallsign,
  syncGameplayBeaconsCrisesCallsign,
} from "./pixel_world_beacons_crises.js";
import { drawTacticalAgentUnit } from "./pixel_world_tactical_units.js";
import { PixelWorldRadarSvg, formatPixelWorldHoverLabel } from "./pixel_world_radar_minimap.jsx";
import { pixelWorldVisualState } from "./pixel_world_visual_clarity.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";

function makeCanvasRecorder() {
  const ops = [];
  const ctx = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    font: "",
    textAlign: "left",
    textBaseline: "middle",
    save: () => ops.push(["save"]),
    restore: () => ops.push(["restore"]),
    setLineDash: (d) => ops.push(["dash", d]),
    beginPath: () => ops.push(["beginPath"]),
    closePath: () => ops.push(["closePath"]),
    moveTo: (x, y) => ops.push(["moveTo", Math.round(x), Math.round(y)]),
    lineTo: (x, y) => ops.push(["lineTo", Math.round(x), Math.round(y)]),
    arc: (x, y, r) => ops.push(["arc", Math.round(x), Math.round(y), Math.round(r)]),
    fill: () => ops.push(["fill", ctx.fillStyle]),
    stroke: () => ops.push(["stroke", ctx.strokeStyle]),
    fillRect: (x, y, w, h) => ops.push(["fillRect", Math.round(x), Math.round(y), Math.round(w), Math.round(h), ctx.fillStyle]),
    strokeRect: (x, y, w, h) => ops.push(["strokeRect", Math.round(x), Math.round(y), Math.round(w), Math.round(h)]),
    fillText: (t, x, y) => ops.push(["fillText", t, Math.round(x), Math.round(y)]),
    createRadialGradient: () => ({ addColorStop: () => {} }),
    measureText: (t) => ({ width: String(t).length * 7 }),
  };
  return { ctx, ops };
}

describe("Round 21 site exchange beacons, forecast/active spatial crises, and owner-private callsign pennant & editor parity", () => {
  it("renders trade exchange beacons, forecast vs active spatial crises, hit regions, and owner-only rover callsign pennants", () => {
    syncGameplayBeaconsCrisesCallsign({
      ownerAgentId: "agent-0",
      ownerCustomCallsign: "北极铁砧·01",
      siteBeacons: [],
      spatialCrises: [],
    });

    expect(resolveOwnerRoverCallsign("agent-0")).toBe("北极铁砧·01");
    expect(resolveOwnerRoverCallsign("agent-other")).toBe("");

    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [{ id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_220_000, z_cm: 0 } }],
      agents: [
        { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-1", pos: { x_cm: 3_880_000, y_cm: 1_620_000, z_cm: 0 }, resources: { electricity: 42 } },
        { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5_380_000, y_cm: 2_420_000, z_cm: 0 }, resources: {} },
      ],
      spatial_crises: [
        {
          id: "c-forecast",
          kind: "solar_storm",
          phase: "forecast",
          severity: 3,
          remaining_lead_ticks: 3,
          expected_active_duration_ticks: 6,
          label: "东脊走廊太阳风前锋",
          pos: { x_cm: 7_350_000, y_cm: 2_460_000, z_cm: 0 },
        },
        {
          id: "c-active",
          kind: "radiation_storm",
          phase: "active",
          severity: 4,
          remaining_lead_ticks: 0,
          current_tick_inflicts_loss: true,
          pos: { x_cm: 3_500_000, y_cm: 2_200_000, z_cm: 0 },
        },
      ],
      site_beacons: [
        {
          id: "b-buy",
          location_id: "loc-1",
          side: "buy",
          material_kind: "alloy_plate",
          remaining_qty: 8,
          unit_price_electricity_or_oc: 3,
          settlement_currency: "electricity",
          remaining_ttl_ticks: 18,
          co_located_fulfillable: true,
          pos: { x_cm: 6_680_000, y_cm: 2_620_000, z_cm: 0 },
        },
      ],
    };

    expect(describeSiteBeaconSummary(rs.site_beacons[0], true).chip).toBe("◈ 求购 合金板 ×8");
    expect(describeSpatialCrisisSummary(rs.spatial_crises[0], true).chip).toBe("⏱ 预警 T-3");
    expect(describeSpatialCrisisSummary(rs.spatial_crises[1], true).chip).toBe("⚡ 危机生效");

    const pills = [];
    const pillFn = (_c, text) => pills.push(text);
    const rec = makeCanvasRecorder();
    drawSpatialCrisisOverlays(rec.ctx, rs, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, null, true, 500, pillFn, null);
    drawSiteExchangeBeacons(rec.ctx, rs, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, null, true, 500, pillFn, null);
    expect(pills.some((t) => t.includes("⏱ 预警 T-3"))).toBe(true);
    expect(pills.some((t) => t.includes("◈ 求购 合金板 ×8"))).toBe(true);

    const regions = collectBeaconAndCrisisHitRegions(rs, 1440, 900, { zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    expect(regions.some((r) => r.kind === "site_beacon" && r.id === "b-buy")).toBe(true);
    expect(regions.some((r) => r.kind === "spatial_crisis" && r.id === "c-forecast")).toBe(true);

    const roverPills = [];
    drawTacticalAgentUnit(
      rec.ctx,
      rs.agents[0],
      { x: 400, y: 260 },
      0,
      rs,
      true,
      false,
      true,
      400,
      "中继巡检员 0 号",
      (_c, t) => roverPills.push(t),
      null,
    );
    expect(roverPills).toContain("「北极铁砧·01」");

    const otherPills = [];
    drawTacticalAgentUnit(
      rec.ctx,
      rs.agents[1],
      { x: 520, y: 310 },
      1,
      rs,
      false,
      false,
      true,
      400,
      "重装货运机 1 号",
      (_c, t) => otherPills.push(t),
      null,
    );
    expect(otherPills).not.toContain("「北极铁砧·01」");
  });

  it("surfaces site_beacon and spatial_crisis markers on PixelWorldRadarSvg and formatPixelWorldHoverLabel", () => {
    syncGameplayBeaconsCrisesCallsign({
      ownerAgentId: "agent-0",
      ownerCustomCallsign: "北极铁砧·01",
      siteBeacons: [],
      spatialCrises: [],
    });
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [{ id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_220_000, z_cm: 0 } }],
      agents: [{ id: "agent-0", name: "中继巡检员 0 号", pos: { x_cm: 3_880_000, y_cm: 1_620_000, z_cm: 0 } }],
      links: [],
      spatial_crises: [
        { id: "c-1", kind: "solar_storm", phase: "forecast", severity: 3, remaining_lead_ticks: 3, label: "东脊走廊太阳风前锋", pos: { x_cm: 7_350_000, y_cm: 2_460_000, z_cm: 0 } },
      ],
      site_beacons: [
        { id: "b-1", site_id: "loc-1", side: "buy", material_kind: "alloy_plate", remaining_qty: 8, unit_price_electricity_or_oc: 3, co_located_fulfillable: true, label: "南麓路基合金求购信标", pos: { x_cm: 6_680_000, y_cm: 2_620_000, z_cm: 0 } },
      ],
    };
    const vs = pixelWorldVisualState(rs);
    expect(vs.siteBeacons.length).toBe(1);
    expect(vs.spatialCrises.length).toBe(1);

    const bHover = formatPixelWorldHoverLabel(vs, { kind: "site_beacon", id: "b-1" }, "zh");
    expect(bHover?.kindBadge).toBe("信标挂单");
    expect(bHover?.statusChip).toContain("◈ 求购 合金板 ×8");
    expect(bHover?.spatial).toContain("同址可交割");

    const cHover = formatPixelWorldHoverLabel(vs, { kind: "spatial_crisis", id: "c-1" }, "zh");
    expect(cHover?.kindBadge).toBe("空间危机");
    expect(cHover?.statusChip).toContain("⏱ 预警 T-3");

    const aHover = formatPixelWorldHoverLabel(vs, { kind: "agent", id: "agent-0" }, "zh");
    expect(aHover?.name).toContain("北极铁砧·01");

    let radarHover = null;
    const onSelect = vi.fn();
    const { container } = render(() => (
      <PixelWorldRadarSvg
        locale={() => "zh"}
        renderState={() => rs}
        selection={() => null}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
        onHoverNode={(info) => { radarHover = info; }}
        onSelect={onSelect}
        testId="radar-r21"
      />
    ));
    const bNode = container.querySelector('[data-radar-target="site_beacon:b-1"]');
    const cNode = container.querySelector('[data-radar-target="spatial_crisis:c-1"]');
    expect(bNode).toBeTruthy();
    expect(cNode).toBeTruthy();

    fireEvent.mouseOver(cNode);
    expect(radarHover?.badge).toContain("⏱ 预警 T-3");
    fireEvent.click(bNode);
    expect(onSelect).toHaveBeenCalledWith({ kind: "site_beacon", id: "b-1" });
    syncGameplayBeaconsCrisesCallsign({});
  });

  it("mounts AgentCallsignEditor inside Cinematic Focus drawer for the bound owner agent", async () => {
    const prevSnap = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    const sendSpy = vi.spyOn(core, "sendAgencyControl").mockResolvedValue({ ok: true, status: "ok" });
    try {
      core.state.auth = { ...core.state.auth, available: true, playerId: "p-1", boundAgentId: "agent-0" };
      core.state.snapshot = {
        time: 19,
        model: {
          locations: { "loc-0": { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000 } } },
          agents: { "agent-0": { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0" } },
          agent_player_bindings: { "agent-0": "p-1" },
        },
        player_gameplay: {
          agent_service_record: {
            agent_id: "agent-0",
            canonical_label: "中继巡检员 0 号",
            visible_custom_callsign: "北极铁砧·01",
            badges: [{ kind: "first_ingot_founder", value: 1 }],
          },
        },
      };

      const view = render(() => (
        <PixelWorldFocusCommandSurface
          locale={() => "zh-CN"}
          selection={() => ({ kind: "agent", id: "agent-0" })}
          renderState={() => ({
            locations: [{ id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000 } }],
            agents: [{ id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0" }],
            links: [],
            fragment_terrain: [],
            module_visual_entities: [],
            visual_hotspots: [],
          })}
        />
      ));
      const editor = view.container.querySelector("[data-callsign-editor]");
      expect(editor).toBeTruthy();
      const input = editor.querySelector("[data-callsign-input]");
      expect(input.value).toBe("北极铁砧·01");
      fireEvent.input(input, { target: { value: "极光先锋·07" } });
      fireEvent.click(editor.querySelector("[data-callsign-save]"));
      expect(sendSpy).toHaveBeenCalledWith(
        "agent-0",
        { operation: "set_agent_custom_callsign", custom_callsign: "极光先锋·07" },
        null,
        { awaitAck: true },
      );
      view.unmount();
    } finally {
      sendSpy.mockRestore();
      core.state.snapshot = prevSnap;
      core.state.auth = prevAuth;
      syncGameplayBeaconsCrisesCallsign({});
    }
  });
});
