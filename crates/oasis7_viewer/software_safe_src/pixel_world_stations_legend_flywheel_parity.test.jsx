import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import {
  computeOffscreenTargetWayfinders,
  formatAgentChassisRoleLabel,
  isLayerDimmedBySpotlight,
  resolveCorridorEndpointHealth,
  resolveLocationDepotRecord,
} from "./pixel_world_tactical_units.js";
import { PixelWorldCanvasLegend } from "./pixel_world_visual_clarity.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { TargetsPanel } from "./viewer_targets_panel.jsx";

function createRecordingCanvasContext() {
  const filledTexts = [];
  const alphas = [];
  let currentAlpha = 1;
  const ctx = {
    font: "",
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineDashOffset: 0,
    textAlign: "left",
    textBaseline: "middle",
    get globalAlpha() {
      return currentAlpha;
    },
    set globalAlpha(val) {
      currentAlpha = val;
      alphas.push(val);
    },
    save: vi.fn(),
    restore: vi.fn(),
    setTransform: vi.fn(),
    clearRect: vi.fn(),
    fillRect: vi.fn(),
    strokeRect: vi.fn(),
    beginPath: vi.fn(),
    closePath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    arc: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
    setLineDash: vi.fn(),
    measureText: (txt) => ({ width: String(txt || "").length * 7.5 }),
    fillText: (txt, x, y) => {
      filledTexts.push({ text: String(txt), x, y, alpha: currentAlpha });
    },
  };
  return { ctx, filledTexts, alphas };
}

function buildRound18RenderState() {
  return {
    locale: "zh",
    world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
    locations: [
      {
        id: "loc-0",
        name: "北极精炼微仓",
        label: "北极精炼微仓",
        marker_role: "primary_hub",
        slag_subgrade_backfilled: true,
        pos: { x_cm: 3_200_000, y_cm: 1_850_000 },
      },
      {
        id: "loc-1",
        name: "南麓转运枢纽",
        label: "南麓转运枢纽",
        marker_role: "logic_anchor",
        slag_subgrade_backfilled: true,
        pos: { x_cm: 6_100_000, y_cm: 2_200_000 },
      },
      {
        id: "loc-2",
        name: "东脊采掘前哨",
        label: "东脊采掘前哨",
        marker_role: "logic_anchor",
        pos: { x_cm: 9_600_000, y_cm: 2_050_000 },
      },
    ],
    agents: [
      {
        id: "agent-0",
        name: "中继巡检员 0 号",
        location_id: "loc-0",
        pos: { x_cm: 3_920_000, y_cm: 1_600_000 },
        resources: { electricity: 42, repair_kit: 4 },
      },
      {
        id: "agent-1",
        name: "重装货运机 1 号",
        location_id: "loc-1",
        pos: { x_cm: 5_380_000, y_cm: 2_380_000 },
        resources: { alloy_plate: 18 },
      },
    ],
    micro_depot_facilities: [
      {
        id: "depot-0",
        location_id: "loc-0",
        status: "active",
        throughput_remaining_units: 13,
        throughput_limit_units_per_epoch: 16,
        upkeep_paid: true,
        pos: { x_cm: 3_200_000, y_cm: 1_850_000 },
      },
      {
        id: "depot-1",
        location_id: "loc-1",
        status: "degraded",
        throughput_remaining_units: 3,
        throughput_limit_units_per_epoch: 16,
        upkeep_paid: false,
        pos: { x_cm: 6_100_000, y_cm: 2_200_000 },
      },
    ],
    module_visual_entities: [
      {
        id: "smelter-alpha",
        kind: "factory",
        factory_kind: "factory.smelter.mk1",
        label: "电弧精炼炉 Mk1",
        active_smelter_hearth: true,
        pos: { x_cm: 4_550_000, y_cm: 1_420_000 },
      },
    ],
    fragment_terrain: [
      { id: "frag-1", location_id: "loc-0", dominant_compound: "iron_nickel_alloy", pos: { x_cm: 2_450_000, y_cm: 1_420_000 } },
      { id: "frag-2", location_id: "loc-1", dominant_compound: "sulfide_ore", pos: { x_cm: 5_850_000, y_cm: 2_780_000 } },
    ],
    links: [
      {
        id: "route-hub-relay",
        kind: "supply_route",
        status: "active",
        source_location_id: "loc-0",
        target_location_id: "loc-1",
        agent_id: "agent-0",
        from: { x_cm: 3_200_000, y_cm: 1_850_000 },
        to: { x_cm: 6_100_000, y_cm: 2_200_000 },
      },
    ],
    visual_hotspots: [
      { id: "hs-blocker-1", kind: "blocker", label: "北极微仓低电告警", pos: { x_cm: 3_520_000, y_cm: 2_140_000 } },
      { id: "hs-goal-1", kind: "goal", label: "南麓转运枢纽扩容交付点", pos: { x_cm: 6_320_000, y_cm: 2_040_000 } },
    ],
    selection: { kind: "agent", id: "agent-0" },
    commercial_surface: { active_agent_id: "agent-0" },
  };
}

describe("Round 18 architectural micro-depot hubs, slag corridors, interactive legend spotlight, and flywheel/targets parity", () => {
  afterEach(() => {
    cleanup();
  });

  it("renders architectural station garrison/hazard pips, degraded corridor percentage callouts, and legend spotlight dimming on Canvas2D", () => {
    const rs = buildRound18RenderState();
    const northDepot = resolveLocationDepotRecord(rs.locations[0], rs);
    const southDepot = resolveLocationDepotRecord(rs.locations[1], rs);
    expect(northDepot.pct).toBe(81);
    expect(northDepot.degraded).toBe(false);
    expect(southDepot.pct).toBe(19);
    expect(southDepot.degraded).toBe(true);

    const corridorHealth = resolveCorridorEndpointHealth(rs.links[0], rs);
    expect(corridorHealth.endpointDegraded).toBe(true);
    expect(corridorHealth.worstPct).toBe(19);
    expect(corridorHealth.slagSubgrade).toBe(true);

    // Off-screen wayfinders de-conflict vertically against nearby on-screen hotspots
    const beacons = computeOffscreenTargetWayfinders(rs, 1200, 760, { zoom: 1.35, pan_x_px: 120, pan_y_px: 0 }, true);
    expect(beacons.some((b) => b.id === "location:loc-2")).toBe(true);

    const canvas = document.createElement("canvas");
    canvas.width = 1280;
    canvas.height = 800;
    Object.defineProperty(canvas, "clientWidth", { value: 1280 });
    Object.defineProperty(canvas, "clientHeight", { value: 800 });
    const { ctx, filledTexts, alphas } = createRecordingCanvasContext();
    canvas.getContext = vi.fn(() => ctx);

    const bridge = createPixelWorldBevyBridge();
    bridge.mount(canvas, rs);

    // Garrison pip ×1 on healthy primary station, ⚠ hazard pip on degraded station, and ⚠ 限流 19% corridor callout
    expect(filledTexts.some((t) => t.text === "×1")).toBe(true);
    expect(filledTexts.some((t) => t.text === "⚠")).toBe(true);
    expect(filledTexts.some((t) => t.text.includes("⚠ 限流 · 19%"))).toBe(true);

    // Activate legend spotlight for "facility" and verify non-facility layers dim to 0.22
    filledTexts.length = 0;
    alphas.length = 0;
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-legend-filter", { detail: { layer: "facility" } }));
    expect(isLayerDimmedBySpotlight("facility", "agent")).toBe(true);
    expect(isLayerDimmedBySpotlight("facility", "facility")).toBe(false);
    expect(alphas.includes(0.22)).toBe(true);
    const smelterLabel = filledTexts.find((t) => t.text === "电弧精炼炉 Mk1");
    const roverLabel = filledTexts.find((t) => t.text === "中继巡检员 0 号");
    expect(smelterLabel?.alpha).toBe(1);
    expect(roverLabel?.alpha).toBe(0.22);

    bridge.unmount();
  });

  it("exposes 7 interactive legend pills with live entity counts and dispatches spotlight filter & reset events", () => {
    const rs = buildRound18RenderState();
    const events = [];
    const onFilter = (ev) => events.push(ev.detail?.layer ?? null);
    window.addEventListener("oasis7:pixel-world-legend-filter", onFilter);
    try {
      const view = render(() => <PixelWorldCanvasLegend locale={() => "zh"} renderState={() => rs} />);
      const items = view.container.querySelectorAll(".pixel-world-canvas__legend-item");
      expect(items).toHaveLength(7);
      expect(screen.getByTestId("legend-count-location")).toHaveTextContent("3");
      expect(screen.getByTestId("legend-count-agent")).toHaveTextContent("2");
      expect(screen.getByTestId("legend-count-facility")).toHaveTextContent("1");
      expect(screen.getByTestId("legend-count-resource")).toHaveTextContent("2");

      const blockerChip = view.container.querySelector('[data-legend-filter="blocker"]');
      fireEvent.click(blockerChip);
      expect(blockerChip).toHaveAttribute("aria-pressed", "true");
      expect(events.at(-1)).toBe("blocker");

      const resetBtn = screen.getByTestId("pixel-world-legend-reset");
      fireEvent.click(resetBtn);
      expect(blockerChip).toHaveAttribute("aria-pressed", "false");
      expect(events.at(-1)).toBeNull();
    } finally {
      window.removeEventListener("oasis7:pixel-world-legend-filter", onFilter);
    }
  });

  it("surfaces Phase-2 flywheel cards in Cinematic Focus drawer and chassis roles + micro-depot meters + 1-click stage pan in TargetsPanel", () => {
    expect(formatAgentChassisRoleLabel("command", true, true)).toBe("★ 指挥履带车");
    expect(formatAgentChassisRoleLabel("hauler", true, false)).toBe("重装货运车");
    expect(formatAgentChassisRoleLabel("scout", true, false)).toBe("勘探侦察车");

    const prevSnap = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    const prevKind = core.state.selectedKind;
    const prevId = core.state.selectedId;
    const pannedTargets = [];
    const onPan = (ev) => pannedTargets.push(ev.detail);
    window.addEventListener("oasis7:pixel-world-pan-to-entity", onPan);

    try {
      core.state.auth = { ...core.state.auth, available: true, playerId: "p-1", boundAgentId: "agent-0" };
      core.state.selectedKind = "agent";
      core.state.selectedId = "agent-0";
      core.state.snapshot = {
        time: 18,
        model: {
          locations: {
            "loc-0": { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_200_000, y_cm: 1_850_000 }, resources: { iron_ingot: 48 } },
            "loc-1": { id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_200_000 }, resources: { alloy_plate: 24 } },
          },
          agents: {
            "agent-0": { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 3_920_000, y_cm: 1_600_000 }, resources: { electricity: 42 } },
            "agent-1": { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5_380_000, y_cm: 2_380_000 }, resources: { alloy_plate: 18 } },
            "agent-2": { id: "agent-2", name: "勘探先驱 2 号", location_id: "loc-0", pos: { x_cm: 7_850_000, y_cm: 1_860_000 }, resources: { rare_earth_oxide: 8 } },
          },
          agent_player_bindings: { "agent-0": "p-1", "agent-1": "p-1", "agent-2": "p-1" },
        },
        player_gameplay: {
          micro_depot_facilities: [
            { facility_id: "d-0", location_id: "loc-0", status: "active", throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
            { facility_id: "d-1", location_id: "loc-1", status: "degraded", throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false },
          ],
          harvest_unpack_header: {
            display_priority: "top_harvest_first",
            yielded_to_safety_reconciliation: false,
            window_completeness: "complete_since_ack",
            last_acknowledged_seq: 15,
            net_outcome_stacks: [{ kind: "iron_ingot", amount: 18 }],
            headline: { zh_cn: "离线期间已结算 3 批精炼产出", en_us: "Settled 3 refinery batches" },
          },
          latest_outcome_dispatch: {
            receipt_id: "recipe_receipt:108",
            primary_causal_pivot: "guardrail_saved_asset",
            net_outcome_stacks: [{ kind: "alloy_plate", amount: 6 }],
            headline: { zh_cn: "电弧精炼炉 Mk1 稳压产出", en_us: "Arc Smelter stabilized" },
            causal_pivot_line: { zh_cn: "硬护栏自动切换保温档", en_us: "Guardrail hold" },
          },
        },
      };

      const focusView = render(() => (
        <PixelWorldFocusCommandSurface
          locale={() => "zh-CN"}
          selection={() => ({ kind: "agent", id: "agent-0" })}
          renderState={() => buildRound18RenderState()}
        />
      ));
      const flywheelBox = within(focusView.container).getByTestId("focus-command-flywheel-cards");
      expect(flywheelBox.querySelector("[data-harvest-unpack-header]")).toBeTruthy();
      expect(flywheelBox.querySelector("[data-outcome-dispatch-card]")).toBeTruthy();
      expect(flywheelBox).toHaveTextContent("精炼铁锭 +18");
      expect(flywheelBox).toHaveTextContent("合金板 +6");

      fireEvent.click(within(focusView.container).getByTestId("command-agent-pan-stage"));
      expect(pannedTargets.at(-1)).toEqual({ kind: "agent", id: "agent-0" });
      cleanup();

      core.setViewerLocale("zh");
      const targetsView = render(() => (
        <TargetsPanel
          observeViewerStateRevision={() => 1}
          describeAgentSessionStatus={() => ({ kind: "bound_current", badge: "我的 Agent", badgeClass: "badge badge--good", detail: "已绑定", binding: {} })}
          renderResourceSummary={() => "-"}
          renderGameplayAction={() => {}}
          StarterOcOnboardingPanel={() => null}
        />
      ));

      const depotStrip = within(targetsView.container).getByTestId("targets-depot-overview-strip");
      expect(depotStrip).toHaveTextContent("北极精炼微仓");
      expect(depotStrip).toHaveTextContent("81%");
      expect(depotStrip).toHaveTextContent("⚠ 南麓转运枢纽");
      expect(depotStrip).toHaveTextContent("19% · 欠费");

      const chassisPills = targetsView.container.querySelectorAll('[data-testid="target-agent-chassis-role"]');
      expect(chassisPills.length).toBe(3);
      const pillTexts = [...chassisPills].map((n) => n.textContent);
      expect(pillTexts).toContain("★ 指挥履带车");
      expect(pillTexts).toContain("重装货运车");
      expect(pillTexts).toContain("勘探侦察车");

      const depotBars = targetsView.container.querySelectorAll('[data-testid="target-location-depot-bar"]');
      expect(depotBars.length).toBe(2);

      fireEvent.click(within(targetsView.container).getByTestId("viewer-targets-pan-locked"));
      expect(pannedTargets.at(-1)).toEqual({ kind: "agent", id: "agent-0" });

      fireEvent.click(within(targetsView.container).getByTestId("targets-depot-quick-loc-1"));
      expect(pannedTargets.at(-1)).toEqual({ kind: "location", id: "loc-1" });
    } finally {
      window.removeEventListener("oasis7:pixel-world-pan-to-entity", onPan);
      core.state.snapshot = prevSnap;
      core.state.auth = prevAuth;
      core.state.selectedKind = prevKind;
      core.state.selectedId = prevId;
    }
  });
});
