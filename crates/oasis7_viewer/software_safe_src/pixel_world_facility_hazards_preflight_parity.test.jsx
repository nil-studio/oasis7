import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import {
  classifyFacilityVisualRole,
  describeFacilityRoleChip,
  drawCrisisHazardZones,
} from "./pixel_world_facility_hazards.js";
import { drawIndustrialFacilityModule } from "./pixel_world_canvas_topology.js";
import {
  PixelWorldTacticalRadar,
  formatPixelWorldHoverLabel,
} from "./pixel_world_radar_minimap.jsx";
import { pixelWorldVisualState } from "./pixel_world_visual_clarity.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";

function createRecordingCtx() {
  const arcs = [];
  const rects = [];
  const texts = [];
  return {
    ctx: {
      font: "",
      fillStyle: "",
      strokeStyle: "",
      lineWidth: 1,
      textAlign: "left",
      textBaseline: "middle",
      save: vi.fn(),
      restore: vi.fn(),
      setLineDash: vi.fn(),
      beginPath: vi.fn(),
      closePath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      fill: vi.fn(),
      stroke: vi.fn(),
      arc: (x, y, r, a0, a1) => arcs.push({ x, y, r, a0, a1 }),
      fillRect: (x, y, w, h) => rects.push({ x, y, w, h }),
      strokeRect: vi.fn(),
      measureText: (txt) => ({ width: String(txt || "").length * 7 }),
      fillText: (txt, x, y) => texts.push({ text: String(txt), x, y }),
    },
    arcs,
    rects,
    texts,
  };
}

function buildRound19RenderState() {
  return {
    locale: "zh",
    world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
    locations: [
      { id: "loc-0", name: "北极精炼微仓", label: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000 } },
      { id: "loc-1", name: "南麓转运枢纽", label: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_220_000 } },
    ],
    agents: [
      { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 3_880_000, y_cm: 1_620_000 } },
    ],
    micro_depot_facilities: [
      { id: "d-0", location_id: "loc-0", status: "active", throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
      { id: "d-1", location_id: "loc-1", status: "degraded", throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false },
    ],
    module_visual_entities: [
      { id: "smelter-alpha", kind: "factory", factory_kind: "factory.smelter.mk1", label: "电弧精炼炉 Mk1", active_smelter_hearth: true, pos: { x_cm: 4_580_000, y_cm: 1_400_000 } },
      { id: "beacon-north", kind: "beacon", module_id: "relief_beacon_v1", label: "北极应急稳压信标", location_id: "loc-0", pos: { x_cm: 2_580_000, y_cm: 2_180_000 } },
      { id: "power-east", kind: "power", factory_kind: "factory.radiation_power.mk1", label: "辐射温差发电阵 Mk1", location_id: "loc-1", pos: { x_cm: 6_820_000, y_cm: 1_480_000 } },
    ],
    links: [
      {
        id: "route-hub-relay",
        kind: "supply_route",
        status: "active",
        source_location_id: "loc-0",
        target_location_id: "loc-1",
        from: { x_cm: 3_100_000, y_cm: 1_850_000 },
        to: { x_cm: 6_100_000, y_cm: 2_220_000 },
      },
    ],
    visual_hotspots: [
      { id: "hs-blocker-1", kind: "blocker", hazard_radius_cm: 460_000, label: "北极扇区辐射风暴预警", pos: { x_cm: 3_520_000, y_cm: 2_220_000 } },
    ],
    selection: { kind: "agent", id: "agent-0" },
    commercial_surface: { active_agent_id: "agent-0" },
  };
}

describe("Round 19 role-differentiated industrial facilities, crisis hazard halos, radar depot health parity, and Cinematic Focus pre-flight posture parity", () => {
  afterEach(() => {
    cleanup();
  });

  it("classifies smelter/beacon/power facilities, renders distinct Canvas2D silhouettes, and draws storm/crisis hazard sector rings", () => {
    const rs = buildRound19RenderState();
    const [smelter, beacon, power] = rs.module_visual_entities;
    expect(classifyFacilityVisualRole(smelter)).toBe("smelter");
    expect(classifyFacilityVisualRole(beacon)).toBe("beacon_relay");
    expect(classifyFacilityVisualRole(power)).toBe("power_array");

    expect(describeFacilityRoleChip(beacon, true)).toEqual({ role: "beacon_relay", chip: "📡 应急信标在线", tone: "good" });
    expect(describeFacilityRoleChip(power, true)).toEqual({ role: "power_array", chip: "⚡ 辐射供能稳压", tone: "accent" });

    const rec = createRecordingCtx();
    drawCrisisHazardZones(rec.ctx, rs, 1280, 800, { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, 800);
    // Hazard zone draws outer wash, inner core, dashed perimeter, and 4 rotating quadrant brackets (7 arcs)
    expect(rec.arcs.length).toBeGreaterThanOrEqual(7);

    const pillFn = (c, txt, x, y) => c.fillText(txt, x, y);
    drawIndustrialFacilityModule(rec.ctx, beacon, { x: 320, y: 340 }, 1, false, true, true, 500, beacon.label, pillFn, () => {}, 1280);
    drawIndustrialFacilityModule(rec.ctx, power, { x: 760, y: 240 }, 2, true, false, true, 500, power.label, pillFn, () => {}, 1280);
    expect(rec.texts.some((t) => t.text === "北极应急稳压信标")).toBe(true);
    expect(rec.texts.some((t) => t.text === "辐射温差发电阵 Mk1")).toBe(true);
  });

  it("reflects degraded micro-depot & corridor health on Tactical Radar, enriches facility/route hover chips, and pans on radar double-click", () => {
    const rs = buildRound19RenderState();
    const vs = pixelWorldVisualState(rs);

    const beaconHover = formatPixelWorldHoverLabel(vs, { kind: "module_visual", id: "beacon-north" }, "zh");
    expect(beaconHover.statusChip).toBe("📡 应急信标在线");
    const powerHover = formatPixelWorldHoverLabel(vs, { kind: "module_visual", id: "power-east" }, "zh");
    expect(powerHover.statusChip).toBe("⚡ 辐射供能稳压");
    const routeHover = formatPixelWorldHoverLabel(vs, { kind: "route", id: "route-hub-relay" }, "zh");
    expect(routeHover.spatial).toContain("⚠ 降级限流");

    const onSelect = vi.fn();
    const onPanToRatio = vi.fn();
    const view = render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh"}
        renderState={() => rs}
        selection={() => rs.selection}
        onSelect={onSelect}
        onPanToRatio={onPanToRatio}
      />
    ));

    const svg = screen.getByTestId("tactical-radar-svg");
    const loc1Node = svg.querySelector('[data-radar-target="location:loc-1"]');
    expect(loc1Node).toHaveAttribute("data-radar-degraded", "true");
    expect(loc1Node.querySelector("rect")).toHaveAttribute("fill", "#fb923c");

    const beaconNode = svg.querySelector('[data-radar-target="module_visual:beacon-north"]');
    expect(beaconNode).toHaveAttribute("data-radar-facility-role", "beacon_relay");
    const powerNode = svg.querySelector('[data-radar-target="module_visual:power-east"]');
    expect(powerNode).toHaveAttribute("data-radar-facility-role", "power_array");

    fireEvent.mouseOver(loc1Node);
    expect(screen.getByTestId("tactical-radar-hover-readout")).toHaveTextContent("⚠ 微仓 19%·欠费");
    expect(screen.getByTestId("tactical-radar-hover-readout")).toHaveTextContent("南麓转运枢纽");

    // Single click selects without panning (preserving Round 13 contract); double-click selects AND pans
    fireEvent.click(loc1Node);
    expect(onSelect).toHaveBeenCalledWith({ kind: "location", id: "loc-1" });
    expect(onPanToRatio).not.toHaveBeenCalled();

    fireEvent.dblClick(loc1Node);
    expect(onPanToRatio).toHaveBeenCalledTimes(1);
    expect(view.container).toBeTruthy();
  });

  it("mounts PreFlightIntentEchoCard and StandingPolicyDilemmaSurface inside Cinematic Focus drawer with posture guardrail forwarding", async () => {
    const prevSnap = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    const prevDraft = { ...core.state.chatDraft };
    const sendAgencyControl = vi.spyOn(core, "sendAgencyControl").mockResolvedValue({ ok: true });

    try {
      const makeEcho = (posture, floor, batch) => ({
        evaluated_at_world_revision: 19,
        stale_if_world_revision_past: 22,
        caller_is_authorized_owner: true,
        risk_posture: posture,
        resolved_guardrails: { electricity_floor: floor, max_batch_per_job: batch, max_transit_loss_bps: 500, min_durability_ppm: 200000 },
        primary_goal_line: { zh_cn: "首要目标：稳压精炼炉馈线", en_us: "Primary goal: stabilize smelter" },
        guardrail_ceiling_line: { zh_cn: `护栏边界：电量 >= ${floor} · 单批 <= ${batch}`, en_us: `Ceiling: >= ${floor}` },
        posture_disposition_line: { zh_cn: `倾向：${posture}`, en_us: `Posture: ${posture}` },
      });

      core.state.auth = { ...core.state.auth, available: true, playerId: "p-1", boundAgentId: "agent-0" };
      core.state.snapshot = {
        time: 19,
        model: {
          locations: { "loc-0": { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000 } } },
          agents: { "agent-0": { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 3_880_000, y_cm: 1_620_000 }, resources: { electricity: 42 } } },
          agent_player_bindings: { "agent-0": "p-1" },
        },
        player_gameplay: {
          preflight_intent_echo: makeEcho("balanced", 16, 6),
          preflight_intent_echo_presets: {
            halt_on_risk: makeEcho("halt_on_risk", 28, 2),
            balanced: makeEcho("balanced", 16, 6),
            sprint_to_cap: makeEcho("sprint_to_cap", 6, 16),
          },
          standing_policies: [
            { policy_id: "pol-focus-1", revision: 2, bound_grant_id: "g-1", status: { status: "paused_by_owner" }, guardrails: { electricity_floor: 16, max_batch_per_job: 6, max_transit_loss_bps: 500, min_durability_ppm: 200000 } },
          ],
          delegation_authorizations: [
            { remaining_units: 30, grant: { grant_id: "g-1", valid_from_tick: 0, valid_until_tick: 500, revoked: false } },
          ],
        },
      };

      const view = render(() => (
        <PixelWorldFocusCommandSurface
          locale={() => "zh-CN"}
          selection={() => ({ kind: "agent", id: "agent-0" })}
          renderState={() => buildRound19RenderState()}
        />
      ));

      const preflight = view.container.querySelector("[data-preflight-intent-echo]");
      expect(preflight).toBeTruthy();
      expect(preflight).toHaveTextContent("单批 <= 6");

      await fireEvent.click(within(preflight).getByText("满载冲刺"));
      expect(preflight.getAttribute("data-preflight-posture")).toBe("sprint_to_cap");
      expect(preflight).toHaveTextContent("单批 <= 16");
      expect(core.state.chatDraft.riskPosture).toBe("sprint_to_cap");

      const resumeBtn = view.container.querySelector("[data-resume-standing-policy='pol-focus-1']");
      expect(resumeBtn).toBeTruthy();
      await fireEvent.click(resumeBtn);
      expect(sendAgencyControl).toHaveBeenCalledWith(
        "agent-0",
        expect.objectContaining({
          operation: "resume_standing_policy",
          policy_id: "pol-focus-1",
          updated_guardrails: expect.objectContaining({ electricity_floor: 6, max_batch_per_job: 16 }),
        }),
        null,
        { awaitAck: true },
      );
    } finally {
      sendAgencyControl.mockRestore();
      core.state.snapshot = prevSnap;
      core.state.auth = prevAuth;
      core.state.chatDraft = prevDraft;
    }
  });
});
