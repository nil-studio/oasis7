import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  classifyAgentChassisRole,
  computeOffscreenTargetWayfinders,
  drawTacticalAgentUnit,
  resolveAgentOperationalHealth,
} from "./pixel_world_tactical_units.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import {
  PixelWorldTacticalRadar,
  formatPixelWorldHoverLabel,
} from "./pixel_world_radar_minimap.jsx";
import { pixelWorldVisualState } from "./pixel_world_visual_clarity.jsx";
import { formatNetMaterialStacks } from "./outcome_dispatch_model.js";
import { WorldFeedPanel } from "./world_feed_panel.jsx";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  sampleSnapshot as hostSampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

function createRecordingCanvasContext() {
  const texts = [];
  const rects = [];
  return {
    texts,
    rects,
    font: "",
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    textAlign: "left",
    textBaseline: "middle",
    clearRect() {},
    fillRect(x, y, w, h) {
      rects.push({ x, y, w, h, fillStyle: this.fillStyle });
    },
    strokeRect() {},
    beginPath() {},
    moveTo() {},
    lineTo() {},
    stroke() {},
    arc() {},
    fill() {},
    closePath() {},
    save() {},
    restore() {},
    setLineDash() {},
    fillText(text, x, y) {
      texts.push({ text: String(text), x, y });
    },
    measureText(txt) {
      return { width: String(txt).length * 7 };
    },
    setTransform() {},
  };
}

describe("Round 17 tactical rover/hauler/scout units, interactive off-screen wayfinders, radar hotspot hover/jump, and Phase-2 flywheel UI integration", () => {
  afterEach(() => {
    cleanup();
    cleanupMountedHost();
    document.body.classList.remove("pixel-world-focus-active");
    document.body.innerHTML = "";
  });

  it("differentiates rover/hauler/scout chassis roles, renders readiness bars, and pans camera when clicking an off-screen wayfinder", () => {
    const renderState = {
      locale: "zh",
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      commercial_surface: { active_agent_id: "agent-0" },
      micro_depot_facilities: [
        { location_id: "loc-1", status: "degraded", throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false },
      ],
      locations: [
        { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 } },
        { id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 } },
        { id: "loc-2", name: "东脊采掘前哨", pos: { x_cm: 9_400_000, y_cm: 1_550_000, z_cm: 0 } },
      ],
      agents: [
        { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 4_150_000, y_cm: 1_620_000, z_cm: 0 }, resources: { electricity: 42, iron_ingot: 12 } },
        { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5_380_000, y_cm: 2_380_000, z_cm: 0 }, resources: { alloy_plate: 18 } },
        { id: "agent-2", name: "勘探先驱 2 号", location_id: "loc-2", pos: { x_cm: 9_200_000, y_cm: 1_820_000, z_cm: 0 }, resources: { rare_earth_oxide: 8 } },
      ],
      module_visual_entities: [],
      visual_hotspots: [],
    };

    expect(classifyAgentChassisRole(renderState.agents[0], renderState)).toBe("command");
    expect(classifyAgentChassisRole(renderState.agents[1], renderState)).toBe("hauler");
    expect(classifyAgentChassisRole(renderState.agents[2], renderState)).toBe("scout");

    const cmdHealth = resolveAgentOperationalHealth(renderState.agents[0], renderState);
    const haulerHealth = resolveAgentOperationalHealth(renderState.agents[1], renderState);
    expect(cmdHealth.isActiveCommand).toBe(true);
    expect(cmdHealth.bars).toBe(3);
    expect(haulerHealth.atDegradedDepot).toBe(true);

    const ctx = createRecordingCanvasContext();
    drawTacticalAgentUnit(
      ctx, renderState.agents[0], { x: 300, y: 260 }, 0, renderState, true, false, true, 400, "中继巡检员 0 号",
      (c, txt, x, y) => c.fillText(txt, x, y), () => {},
    );
    drawTacticalAgentUnit(
      ctx, renderState.agents[1], { x: 460, y: 310 }, 1, renderState, false, false, true, 400, "重装货运机 1 号",
      (c, txt, x, y) => c.fillText(txt, x, y), () => {},
    );
    expect(ctx.texts.some((t) => t.text === "中继巡检员 0 号")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "★")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "重装货运机 1 号")).toBe(true);
    expect(ctx.texts.some((t) => t.text === "⚠")).toBe(true);

    // Zoom & pan left so loc-2 (94 km) is pushed off-screen right, then click its wayfinder beacon
    const events = [];
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 960, height: 540 });
    canvas.getContext = () => createRecordingCanvasContext();

    const bridge = createPixelWorldBevyBridge({ onEvent: (ev) => events.push(ev) });
    bridge.mount(canvas, renderState);
    bridge.zoomIn();
    bridge.zoomIn();
    bridge.zoomIn();
    bridge.panToRatio(0.22, 0.45);

    const camBefore = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    const beacons = computeOffscreenTargetWayfinders(renderState, 960, 540, camBefore, true);
    const eastBeacon = beacons.find((b) => b.id === "location:loc-2");
    expect(eastBeacon).toBeDefined();
    expect(eastBeacon.text).toContain("▶");

    canvas.dispatchEvent(new MouseEvent("click", { clientX: eastBeacon.x, clientY: eastBeacon.y, bubbles: true }));
    expect(events.some((e) => e.type === "select_entity" && e.selection?.kind === "location" && e.selection?.id === "loc-2")).toBe(true);
    const camAfter = events.filter((e) => e.type === "camera_state_changed").at(-1).camera;
    expect(camAfter.pan_x_px).not.toBe(camBefore.pan_x_px);
    bridge.unmount();
  });

  it("enriches stage hover labels with operational status chips and supports Tactical Radar hotspot hover & click-to-pan", () => {
    const renderState = {
      locale: "zh",
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      commercial_surface: { active_agent_id: "agent-0" },
      micro_depot_facilities: [
        { location_id: "loc-1", status: "degraded", throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false },
      ],
      locations: [
        { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 } },
        { id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 } },
      ],
      agents: [
        { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 4_150_000, y_cm: 1_620_000, z_cm: 0 }, resources: { electricity: 42 } },
        { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5_380_000, y_cm: 2_380_000, z_cm: 0 }, resources: { alloy_plate: 18, carbon_fuel: 9 } },
      ],
      module_visual_entities: [
        { id: "smelter-alpha", label: "电弧精炼炉 Mk1", kind: "factory", location_id: "loc-0", active_smelter_hearth: true, pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 } },
      ],
      visual_hotspots: [
        { id: "hs-blocker-1", kind: "blocker", label: "北极微仓备用电池低于 20%", pos: { x_cm: 3_820_000, y_cm: 2_080_000, z_cm: 0 } },
      ],
    };
    const visual = pixelWorldVisualState(renderState);

    const haulerHover = formatPixelWorldHoverLabel(visual, { kind: "agent", id: "agent-1" }, "zh");
    expect(haulerHover.statusChip).toBe("⚠ 驻留降级微仓");
    expect(haulerHover.statusTone).toBe("warn");
    expect(haulerHover.spatial).toContain("合金板 ×18");

    const activeHover = formatPixelWorldHoverLabel(visual, { kind: "agent", id: "agent-0" }, "zh");
    expect(activeHover.statusChip).toBe("★ 当前调度");
    expect(activeHover.statusTone).toBe("good");

    const smelterHover = formatPixelWorldHoverLabel(visual, { kind: "module_visual", id: "smelter-alpha" }, "zh");
    expect(smelterHover.statusChip).toBe("🔥 热态冶炼");
    expect(smelterHover.spatial).toContain("供能: 北极精炼微仓");

    const panSpy = vi.fn();
    render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh"}
        renderState={() => renderState}
        selection={() => null}
        cameraState={() => ({ zoom: 1.25, pan_x_px: 40, pan_y_px: 10 })}
        onPanToRatio={panSpy}
      />
    ));

    const hsNode = document.querySelector('[data-radar-hotspot="hs-blocker-1"]');
    expect(hsNode).not.toBeNull();
    fireEvent.mouseOver(hsNode);
    expect(screen.getByTestId("tactical-radar-hover-readout")).toHaveTextContent("北极微仓备用电池低于 20%");

    fireEvent.click(hsNode);
    expect(panSpy).toHaveBeenCalledTimes(1);
    const [rx, ry] = panSpy.mock.calls[0];
    expect(rx).toBeCloseTo(0.382, 2);
    expect(ry).toBeCloseTo(0.416, 2);
  });

  it("localizes Chinese net material stacks, triggers stage pan from WorldFeedPanel & AsyncReliefEchoList, and surfaces veteran medals + cliffhanger in Cinematic Focus drawer", async () => {
    const stacks = [
      { kind: "iron_ingot", amount: 18 },
      { kind: "water_ice", amount: 12 },
      { kind: "rare_earth_oxide", amount: 6 },
    ];
    expect(formatNetMaterialStacks(stacks, "zh-CN")).toBe("精炼铁锭 +18 · 水冰 +12 · 稀土氧化物 +6");
    expect(formatNetMaterialStacks(stacks, "en")).toBe("iron_ingot +18 · water_ice +12 · rare_earth_oxide +6");

    const stagePanSpy = vi.fn();
    const feedView = render(() => (
      <WorldFeedPanel
        locale="zh"
        tr={(_l, zh) => zh}
        feed={{
          status: "ready",
          worldId: "oasis-north-7",
          reorgEpoch: 3,
          events: [
            { event_seq: "42", kind: "module_visual_entity_upserted", module_visual_entity_id: "smelter-alpha", summary: "精炼炉稳压运行" },
          ],
        }}
        reliefEchoes={[
          {
            settlementId: "relief-701",
            siteOrLocationId: "loc-0",
            crisisContextTag: "低电稳压援护",
            cumulativeUniqueAssistedCount: 3,
            summaryLine: "北极精炼微仓信标完成过境补能。",
          },
        ]}
        resolveModuleVisualEntity={() => ({ id: "smelter-alpha", label: "电弧精炼炉 Mk1", kind: "factory" })}
        onPanStageToEntity={stagePanSpy}
      />
    ));

    const panButtons = feedView.container.querySelectorAll("[data-world-feed-pan-stage]");
    expect(panButtons.length).toBe(2);
    fireEvent.click(panButtons[0]);
    expect(stagePanSpy).toHaveBeenCalledWith({ kind: "module_visual", id: "smelter-alpha" });
    fireEvent.click(panButtons[1]);
    expect(stagePanSpy).toHaveBeenCalledWith({ kind: "location", id: "loc-0" });
    feedView.unmount();

    // Verify Cinematic Focus command drawer surfaces veteran AgentServiceRecordBadges & NextDispatchCliffhangerBar
    useTestRustRenderState();
    const snap = hostSampleSnapshot();
    snap.player_gameplay = {
      ...(snap.player_gameplay || {}),
      agent_service_record: {
        agent_id: "agent-0",
        canonical_label: "行动体 0",
        visible_custom_callsign: "北极铁砧·01",
        badges: [
          { kind: "first_ingot_founder", value: 1 },
          { kind: "zero_loss_courier_streak", value: 4 },
        ],
      },
      next_dispatch_cliffhanger: {
        milestone_id: "ms-1",
        milestone_kind: "corridor",
        completed_units: 14,
        target_units: 16,
        progress_bps: 8750,
        remaining_ticks_or_units: 2,
        headline: { zh_cn: "东脊稀土干线满负荷复通 · 仅差 2 单位", en_us: "2 units left" },
      },
    };
    const mounted = await renderPixelWorldHost(snap, "?test_api=1&connect=0&locale=zh", "zh");
    mounted.core.applySelection({ kind: "agent", id: "agent-0" });

    await waitFor(() => {
      expect(screen.getByText("Recover sustainable capability")).toBeInTheDocument();
    });
    screen.getByRole("button", { name: "电影视图" }).click();
    await waitFor(() => {
      expect(document.querySelector(".pixel-world-host")).toHaveAttribute("data-world-focus", "true");
    });
    screen.getByRole("button", { name: "命令与目标" }).click();

    const focusDrawer = document.querySelector(".pixel-world-focus-drawer--command");
    await waitFor(() => {
      expect(focusDrawer.querySelector("[data-service-record-badges]")).not.toBeNull();
      expect(focusDrawer.querySelector("[data-next-dispatch-cliffhanger]")).not.toBeNull();
    });
    expect(focusDrawer.textContent).toContain("北极铁砧·01");
    expect(focusDrawer.textContent).toContain("首锭奠基");
    expect(focusDrawer.textContent).toContain("87%");
  }, HEAVY_UI_TEST_TIMEOUT_MS);
});
