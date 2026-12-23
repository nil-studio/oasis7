// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { computeTacticalScaleModel } from "./pixel_world_canvas_topology.js";
import { PixelWorldCanvasLegend } from "./pixel_world_visual_clarity.jsx";
import { describeAgentIntent, AGENT_INTENT_SUMMARIES } from "./agent_intent_display_model.js";
import {
  AgentTacticalLoadoutCard,
  FacilityTacticalCard,
} from "./viewer_command_tactical_cards.jsx";
import { bindFirstSnapshotAgentForTest, sampleSnapshot } from "./pixel_world_host_test_support.jsx";

let activeAppDispose = null;

afterEach(() => {
  activeAppDispose?.();
  activeAppDispose = null;
  cleanup();
  vi.restoreAllMocks();
});

function createSpyCanvas(canvas, rect = { left: 0, top: 0, width: 960, height: 540 }) {
  const calls = { fillText: [], setLineDash: [] };
  const ctx = {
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
    stroke: vi.fn(),
    fill: vi.fn(),
    arc: vi.fn(),
    setLineDash: vi.fn((dash) => calls.setLineDash.push(dash)),
    fillText: vi.fn((text, x, y) => calls.fillText.push({ text, x, y })),
    measureText: vi.fn((text) => ({ width: String(text).length * 7 })),
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    font: "",
    textAlign: "center",
    textBaseline: "middle",
  };
  canvas.getContext = vi.fn((kind) => (kind === "2d" ? ctx : null));
  canvas.getBoundingClientRect = () => ({
    ...rect,
    right: rect.left + rect.width,
    bottom: rect.top + rect.height,
  });
  return { ctx, calls };
}

describe("Round 14 Pixel World topology tethers, tactical scale ruler, center lock, and Command facility/agent live cards", () => {
  it("draws mineral extraction tethers, smelter power conduits, dynamic tactical scale ruler, and centers camera on selection", () => {
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    const { calls } = createSpyCanvas(canvas);
    const events = [];
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => events.push(ev),
    });
    bridge.mount(canvas);
    bridge.update({
      locale: "zh",
      world_tick: 14,
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 },
      locations: [
        { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 }, marker_role: "primary_hub" },
      ],
      agents: [
        { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 4_150_000, y_cm: 1_620_000, z_cm: 0 } },
      ],
      module_visual_entities: [
        {
          id: "smelter-alpha",
          kind: "factory",
          factory_kind: "factory.smelter.mk1",
          label: "电弧精炼炉 Mk1",
          active_smelter_hearth: true,
          pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 },
        },
      ],
      fragment_terrain: [
        {
          id: "frag-1",
          location_id: "loc-0",
          dominant_compound: "water_ice",
          footprint_cm: 440_000,
          color: [125, 211, 252],
          pos: { x_cm: 4_250_000, y_cm: 1_180_000, z_cm: 0 },
        },
      ],
      selection: { kind: "module_visual", id: "smelter-alpha" },
    });

    const texts = calls.fillText.map((entry) => entry.text);
    // Mineral extraction survey tether [2.5, 4.5] + smelter power conduit [5, 3]
    expect(calls.setLineDash).toContainEqual([2.5, 4.5]);
    expect(calls.setLineDash).toContainEqual([5, 3]);
    expect(texts.some((t) => String(t).startsWith("比例尺 "))).toBe(true);

    // Verify dynamic scale calibration shrinks distance step as zoom increases
    const baseScale = computeTacticalScaleModel({ width_cm: 10_000_000 }, 1440, { zoom: 1 }, true);
    const zoomedScale = computeTacticalScaleModel({ width_cm: 10_000_000 }, 1440, { zoom: 2.5 }, true);
    expect(baseScale.label).toMatch(/^比例尺 \d+ km$/);
    expect(zoomedScale.chosenMeters).toBeLessThan(baseScale.chosenMeters);

    // Center camera explicitly on selected facility
    events.length = 0;
    expect(bridge.centerOnSelection()).toBe(true);
    const camEv = events.find((ev) => ev.type === "camera_state_changed");
    expect(camEv).toBeTruthy();
    expect(camEv.camera.pan_y_px).toBeGreaterThan(40);
    bridge.unmount();
  });

  it("includes industrial Facility swatch in PixelWorldCanvasLegend across zh and en", () => {
    const zhLegend = render(() => <PixelWorldCanvasLegend locale={() => "zh"} />);
    expect(zhLegend.container.querySelector(".pixel-world-canvas__legend-item--facility")).toHaveTextContent("工业设施");
    cleanup();
    const enLegend = render(() => <PixelWorldCanvasLegend locale={() => "en"} />);
    expect(enLegend.container.querySelector(".pixel-world-canvas__legend-item--facility")).toHaveTextContent("Facility");
  });

  it("renders FacilityTacticalCard and AgentTacticalLoadoutCard with 1-click hub and agent handoffs", () => {
    const prevSnapshot = core.state.snapshot;
    try {
      core.state.snapshot = {
        model: {
          locations: {
            "loc-0": {
              id: "loc-0",
              name: "北极精炼微仓",
              pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 },
              resources: { iron_ingot: 48, electricity: 18 },
            },
          },
          agents: {
            "agent-0": {
              id: "agent-0",
              name: "中继巡检员 0 号",
              location_id: "loc-0",
              pos: { x_cm: 4_150_000, y_cm: 1_620_000, z_cm: 0 },
              resources: { electricity: 42, repair_kit: 4 },
            },
          },
        },
        player_gameplay: {
          micro_depot_facilities: [
            {
              facility_id: "depot-north-01",
              status: "active",
              location_id: "loc-0",
              throughput_remaining_units: 13,
              throughput_limit_units_per_epoch: 16,
              upkeep_paid: true,
            },
          ],
        },
      };
      vi.spyOn(core, "isAgentVisibleToCurrentSession").mockReturnValue(true);
      const selectSpy = vi.spyOn(core, "applySelection").mockImplementation((sel) => sel);

      render(() => (
        <div>
          <FacilityTacticalCard
            locale={() => "zh"}
            module={() => ({
              id: "smelter-alpha",
              module_id: "runtime_factory",
              kind: "factory",
              factory_kind: "factory.smelter.mk1",
              label: "电弧精炼炉 Mk1",
              active_smelter_hearth: true,
              anchor: { type: "absolute", data: { pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 } } },
            })}
          />
          <AgentTacticalLoadoutCard agentId={() => "agent-0"} locale={() => "zh"} />
        </div>
      ));

      const facCard = screen.getByTestId("command-facility-tactical-card");
      expect(facCard).toHaveTextContent("设施战术态势");
      expect(facCard).toHaveTextContent("热态冶炼中");
      expect(facCard).toHaveTextContent("47 km, 14.5 km");
      expect(facCard).toHaveTextContent("北极精炼微仓");
      expect(facCard).toHaveTextContent("距此 12.6 km");
      expect(facCard).toHaveTextContent("微仓储运 13/16 (81%)");

      fireEvent.click(screen.getByTestId("command-facility-jump-location"));
      expect(selectSpy).toHaveBeenCalledWith({ kind: "location", id: "loc-0" });

      fireEvent.click(screen.getByTestId("command-facility-jump-agent-agent-0"));
      expect(selectSpy).toHaveBeenCalledWith({ kind: "agent", id: "agent-0" });

      const agCard = screen.getByTestId("command-agent-tactical-card");
      expect(agCard).toHaveTextContent("行动体实时态势");
      expect(agCard).toHaveTextContent("41.5 km, 16.2 km");
      expect(agCard).toHaveTextContent("驻留: 北极精炼微仓 →");
      expect(agCard).toHaveTextContent("微仓 81%");
      expect(agCard).toHaveTextContent("电力 ×42");
      expect(agCard).toHaveTextContent("维修组件 ×4");
    } finally {
      core.state.snapshot = prevSnapshot;
    }
  });

  it("places Agent Chat ahead of deferred AgentContextLite in Command drawer and localizes allowlisted zh intent copy", async () => {
    // 1. Verify player-safe Chinese intent localization preserves fail-closed English allowlist
    const unavailableZh = describeAgentIntent(null, "zh");
    expect(unavailableZh.nextStep).toBe("请先刷新世界快照后再重试。");
    const unavailableEn = describeAgentIntent(null, "en");
    expect(unavailableEn.nextStep).toBe("Stop and refresh the world snapshot before retrying.");

    const blockedZh = describeAgentIntent({
      schema_version: 2,
      copy_schema_version: 1,
      intent_id: "intent-1",
      agent_id: "agent-0",
      world_id: "w-1",
      reorg_epoch: 0,
      logical_time: 5,
      event_seq: 9,
      updated_at: 5,
      status: "blocked",
      source_class: "runtime_projection",
      freshness: "current",
      control_state: "controllable",
      message: AGENT_INTENT_SUMMARIES.blocked,
      reason_code: "insufficient_power",
    }, "zh");
    expect(blockedZh.message).toBe("行动体指引暂时受阻，等待运行时复核。");
    expect(blockedZh.reasonSummary).toBe("需先恢复电力供应才可继续。");
    expect(blockedZh.nextStep).toBe("继续推进前请先复核运行时状态。");

    // 2. Verify DOM order inside #viewer-details-panel: Agent Chat precedes deferred AgentContextLite, and Facility card precedes Expand Raw Object Details
    vi.resetModules();
    window.history.replaceState({}, "", "/viewer.html?test_api=1&connect=0&locale=zh");
    document.body.innerHTML = "";
    const freshCore = await import("./legacy_core.js");
    const main = await import("./main.jsx");
    const root = document.createElement("div");
    root.id = "app";
    document.body.appendChild(root);
    await freshCore.initializeSoftwareSafeCore();
    freshCore.setViewerLocale("zh");
    const snap = sampleSnapshot();
    snap.model.module_visual_entities = {
      "smelter-alpha": {
        entity_id: "smelter-alpha",
        module_id: "runtime_factory",
        kind: "factory",
        label: "电弧精炼炉 Mk1",
        anchor: { type: "absolute", data: { pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 } } },
      },
    };
    freshCore.injectSnapshot(snap);
    bindFirstSnapshotAgentForTest(freshCore, snap);
    activeAppDispose = main.mountViewerApp(root);

    const detailsPanel = root.querySelector("#viewer-details-panel");
    await waitFor(() => expect(detailsPanel.querySelector(".command-surface__chat-panel")).toBeTruthy());
    const chatNode = detailsPanel.querySelector(".command-surface__chat-panel");
    const ctxNode = detailsPanel.querySelector(".agent-context-lite");
    expect(Boolean(chatNode.compareDocumentPosition(ctxNode) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);

    // Switch to module_visual and verify FacilityTacticalCard precedes Expand Raw Object Details
    freshCore.applySelection({ kind: "module_visual", id: "smelter-alpha" });
    await waitFor(() => expect(detailsPanel.querySelector("[data-testid='command-facility-tactical-card']")).toBeTruthy());
    const facNode = detailsPanel.querySelector("[data-testid='command-facility-tactical-card']");
    const rawDisclosure = [...detailsPanel.querySelectorAll("details.diagnostic")][0];
    expect(Boolean(facNode.compareDocumentPosition(rawDisclosure) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
  }, 60000);
});
