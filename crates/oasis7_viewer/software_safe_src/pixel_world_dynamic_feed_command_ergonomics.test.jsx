// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { PixelWorldTacticalRadar } from "./pixel_world_radar_minimap.jsx";
import { WorldFeedPanel } from "./world_feed_panel.jsx";
import { WorldFeedSurface } from "./world_feed_integration.jsx";
import { PixelWorldHotspotTooltip } from "./pixel_world_hotspot.jsx";
import { hotspotTooltipSafeBand } from "./pixel_world_tooltip_placement.js";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function createSpyCanvas(canvas, rect = { left: 0, top: 0, width: 960, height: 540 }) {
  const calls = { fillText: [], arc: [], setLineDash: [] };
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
    arc: vi.fn((...args) => calls.arc.push(args)),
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

function sampleDynamicWorldState() {
  return {
    locale: "zh",
    world_tick: 12,
    world_bounds: { width_cm: 10000000, depth_cm: 5000000, height_cm: 1000000 },
    locations: [
      { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 2500000, y_cm: 1500000, z_cm: 0 }, marker_role: "primary_hub", active_smelter_hearth: true },
      { id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6100000, y_cm: 2200000, z_cm: 0 }, slag_subgrade_backfilled: true },
    ],
    agents: [
      { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 4150000, y_cm: 1620000, z_cm: 0 } },
      { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5450000, y_cm: 2450000, z_cm: 0 } },
    ],
    module_visual_entities: [
      { id: "smelter-alpha", kind: "factory", factory_kind: "factory.smelter.mk1", label: "电弧精炼炉 Mk1", active_smelter_hearth: true, pos: { x_cm: 4700000, y_cm: 1450000, z_cm: 0 } },
    ],
    fragment_terrain: [
      { id: "frag-1", footprint_cm: 500000, color: [125, 211, 252], pos: { x_cm: 2800000, y_cm: 1500000, z_cm: 0 } },
    ],
    links: [
      {
        id: "route-hub-relay",
        status: "active",
        source_location_id: "loc-0",
        target_location_id: "loc-1",
        agent_id: "agent-0",
        from: { x_cm: 2500000, y_cm: 1500000, z_cm: 0 },
        to: { x_cm: 6100000, y_cm: 2200000, z_cm: 0 },
      },
    ],
    visual_hotspots: [
      { id: "hs-1", kind: "blocker", label: "北极微仓备用电池低于 20%", pos: { x_cm: 3820000, y_cm: 2080000, z_cm: 0 } },
    ],
    selection: { kind: "agent", id: "agent-0" },
  };
}

describe("Round 12 Pixel World dynamic logistics, World Feed filters/locate, and Cinematic Command switcher", () => {
  it("draws route haul distance, auto-derived landmark stamps, smelter thermal halo, and centers camera on dblclick", () => {
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    const { calls } = createSpyCanvas(canvas);
    const events = [];
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => events.push(ev),
    });
    bridge.mount(canvas);
    bridge.update(sampleDynamicWorldState());

    const texts = calls.fillText.map((entry) => entry.text);
    // Distance between (25km, 15km) and (61km, 22km) is sqrt(36^2 + 7^2) = 36.7 km
    expect(texts).toContain("36.7 km");
    // Auto-derived landmark glyphs from location flags when settled_landmark_stamps is omitted
    expect(texts).toContain("⌂");
    expect(texts).toContain("▦");
    // Assignment tether [3, 4] + route dashes [7, 5]
    expect(calls.setLineDash).toContainEqual([3, 4]);
    expect(calls.arc.length).toBeGreaterThanOrEqual(2);

    // Double-click loc-0 at (25%, 30%) -> x = 960*(0.08 + 0.25*0.84) = 278.4, y = 540*(0.12 + 0.30*0.72) = 181.44
    events.length = 0;
    canvas.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, clientX: 250, clientY: 170 }));
    const selectEv = events.find((ev) => ev.type === "select_entity");
    const camEv = events.find((ev) => ev.type === "camera_state_changed");
    expect(selectEv?.selection).toEqual({ kind: "location", id: "loc-0" });
    expect(camEv?.camera.pan_x_px).toBeGreaterThan(180);
    expect(camEv?.camera.pan_y_px).toBeGreaterThan(70);
    bridge.unmount();
  });

  it("plots module facilities, hotspot blips, and camera viewport reticle on PixelWorldTacticalRadar", () => {
    const selected = [];
    const state = sampleDynamicWorldState();
    render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh"}
        renderState={() => state}
        selection={() => state.selection}
        cameraState={() => ({ zoom: 1.6, pan_x_px: 120, pan_y_px: -40 })}
        onSelect={(target) => selected.push(target)}
      />
    ));

    expect(screen.getByTestId("tactical-radar-hotspot-count")).toHaveTextContent("1 热点");
    expect(screen.getByTestId("radar-camera-viewport")).toBeInTheDocument();
    const modNode = document.querySelector('[data-radar-target="module_visual:smelter-alpha"]');
    const hsNode = document.querySelector('[data-radar-hotspot="hs-1"]');
    expect(modNode).not.toBeNull();
    expect(hsNode).not.toBeNull();
    fireEvent.click(modNode);
    expect(selected).toContainEqual({ kind: "module_visual", id: "smelter-alpha" });
  });

  it("localizes WorldFeedPanel in zh, filters crisis vs ops events, shows logical Tick pills, and locates world_anchor targets", () => {
    const tr = (loc, zh, en) => (String(loc).startsWith("zh") ? zh : en);
    const focusSpy = vi.fn(() => ({ kind: "location", id: "loc-0" }));
    const mockCore = {
      state: {
        worldFeed: {
          status: "ready",
          worldId: "oasis-north-7",
          reorgEpoch: 3,
          events: [
            {
              event_seq: 18,
              kind: "module_visual_entity_upserted",
              summary: "电弧精炼炉 Mk1 已投产",
              module_visual_entity_id: "smelter-alpha",
            },
            {
              event_seq: 20,
              kind: "major_world_event",
              summary: "北极精炼微仓备用电池跌破 20%",
              major_event: {
                category: "crisis",
                subtype: "power_shortage",
                severity: 4,
                lifecycle: "active",
                freshness: "current",
                logical_time: 12,
                world_anchor: { scope: "world", entity_id: "loc-0" },
              },
            },
          ],
        },
      },
      entityCollections: () => ({
        locations: [{ id: "loc-0", name: "北极精炼微仓" }],
        agents: [],
        moduleVisualEntities: [{ id: "smelter-alpha", label: "电弧精炼炉 Mk1" }],
      }),
      focusModuleFromEvent: vi.fn(),
      applySelection: focusSpy,
    };

    const { container } = render(() => (
      <WorldFeedSurface core={mockCore} locale={() => "zh"} tr={tr} />
    ));

    expect(container.querySelector(".panel__title")).toHaveTextContent("世界动态");
    expect(container.querySelector(".world-feed__status-row")).toHaveTextContent("世界 oasis-north-7");
    expect(container.querySelector(".world-feed__status-row")).toHaveTextContent("纪元 3");
    expect(container.querySelector('[data-world-feed-event-tick="12"]')).toHaveTextContent("世界 Tick 12");

    // Preserve singular role="status" contract inside WorldFeedPanel
    expect(screen.getAllByRole("status")).toHaveLength(1);

    const entityLocateBtn = container.querySelector('[data-world-feed-entity-locate="location:loc-0"]');
    expect(entityLocateBtn).toHaveTextContent("定位目标: 北极精炼微仓");
    fireEvent.click(entityLocateBtn);
    expect(focusSpy).toHaveBeenCalledWith({ kind: "location", id: "loc-0" });

    // Filter pills
    const crisisFilter = container.querySelector('[data-world-feed-filter="crisis"]');
    const opsFilter = container.querySelector('[data-world-feed-filter="ops"]');
    const allFilter = container.querySelector('[data-world-feed-filter="all"]');
    fireEvent.click(crisisFilter);
    expect(crisisFilter).toHaveAttribute("aria-pressed", "true");
    expect(container.querySelectorAll("[data-world-feed-event]")).toHaveLength(1);
    expect(container.querySelector('[data-world-feed-event="20"]')).not.toBeNull();

    fireEvent.click(opsFilter);
    expect(container.querySelectorAll("[data-world-feed-event]")).toHaveLength(1);
    expect(container.querySelector('[data-world-feed-event="18"]')).not.toBeNull();

    fireEvent.click(allFilter);
    expect(container.querySelectorAll("[data-world-feed-event]")).toHaveLength(2);

    cleanup();
    // Verify English preserves "World Feed" and world=/epoch=
    const enView = render(() => (
      <WorldFeedPanel
        locale="en"
        tr={tr}
        feed={{ status: "ready", worldId: "w1", reorgEpoch: 2, events: [] }}
      />
    ));
    expect(enView.container.querySelector(".panel__title")).toHaveTextContent("World Feed");
    expect(enView.container.querySelector(".world-feed__status-row")).toHaveTextContent("world=w1");
    expect(enView.container.querySelector(".world-feed__status-row")).toHaveTextContent("epoch=2");
  });

  it("renders Tactical Hotspot Inspector Card with spatial coordinates and avoids top-right HUD bands", () => {
    render(() => (
      <PixelWorldHotspotTooltip
        locale="zh"
        hotspot={{
          id: "hs-blocker-1",
          kind: "blocker",
          label: "北极微仓备用电池低于 20%",
          pos: { x_cm: 3820000, y_cm: 2080000, z_cm: 0 },
        }}
      />
    ));

    const tooltip = document.querySelector("[data-hotspot-tooltip]");
    expect(tooltip).toHaveClass("pixel-world-canvas__hotspot-tooltip--blocker");
    expect(tooltip).toHaveTextContent("阻塞: 北极微仓备用电池低于 20%");
    expect(screen.getByTestId("hotspot-tooltip-coords")).toHaveTextContent("38.2 km, 20.8 km");

    // Top-right Cinematic controls (12..54) + collapsed World Feed (72..196) -> places inspector below 196
    const band = hotspotTooltipSafeBand(
      { top: 72, bottom: 196 },
      { top: 610, bottom: 880 },
      900,
      240,
      [{ top: 12, bottom: 54 }],
    );
    expect(band.top).toBeGreaterThanOrEqual(196);
    expect(band.top + band.maxHeight).toBeLessThanOrEqual(610);
  });

  it("supports 1-click Cinematic Agent Switcher, spatial location card, and readable Message Flow in PixelWorldFocusCommandSurface", () => {
    let activeId = "agent-0";
    const snapshot = {
      model: {
        locations: {
          "loc-0": { id: "loc-0", name: "北极精炼微仓" },
          "loc-1": { id: "loc-1", name: "南麓转运枢纽" },
        },
        agents: {
          "agent-0": { id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 4150000, y_cm: 1620000, z_cm: 0 } },
          "agent-1": { id: "agent-1", name: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5450000, y_cm: 2450000, z_cm: 0 } },
        },
      },
    };
    const prevSnapshot = core.state.snapshot;
    const prevHistory = core.state.chatHistory;
    const prevAuth = core.state.auth;
    try {
      core.state.snapshot = snapshot;
      core.state.auth = { ...prevAuth, playerId: "p-1" };
      core.state.chatHistory = [
        {
          id: "c-1",
          source: "agent",
          agentId: "agent-0",
          targetAgentId: "agent-0",
          speaker: "agent-0",
          locationId: "loc-0",
          tick: 12,
          message: "已接通备用电池旁路。",
        },
      ];
      vi.spyOn(core, "selectedAgentId").mockImplementation(() => activeId);
      vi.spyOn(core, "isAgentVisibleToCurrentSession").mockReturnValue(true);
      vi.spyOn(core, "entityCollections").mockReturnValue({
        agents: Object.values(snapshot.model.agents),
        locations: Object.values(snapshot.model.locations),
        moduleVisualEntities: [],
      });
      vi.spyOn(core, "applySelection").mockImplementation(({ id }) => {
        activeId = id;
        return { kind: "agent", id };
      });
      vi.spyOn(core, "buildAuthSurfaceModel").mockReturnValue({
        capabilities: { agent_chat: { enabled: true, reason: null } },
      });
      vi.spyOn(core, "selectedAgentBindingInfo").mockReturnValue({ playerId: "p-1" });
      vi.spyOn(core, "buildGameplaySummary").mockReturnValue({
        blockerKind: "power_shortage",
        executionStateLabel: "已受理",
      });

      const { container } = render(() => <PixelWorldFocusCommandSurface locale={() => "zh"} />);

      const switcher = screen.getByTestId("focus-command-agent-switcher");
      expect(switcher).toHaveTextContent("中继巡检员 0 号");
      expect(switcher).toHaveTextContent("重装货运机 1 号");

      const spatialChip = screen.getByTestId("focus-command-spatial-chip");
      expect(spatialChip).toHaveTextContent("北极精炼微仓");
      expect(spatialChip).toHaveTextContent("41.5 km, 16.2 km");

      // Only one [data-chat-send="1"] button remains (in the composer toolbar, no redundant tray duplicate)
      expect(container.querySelectorAll('[data-chat-send="1"]')).toHaveLength(1);

      // Readable Message Flow instead of raw agent-0 / loc-0 / tick=12
      const flowText = container.querySelector(".event-list")?.textContent || "";
      expect(flowText).toContain("中继巡检员 0 号 已发言");
      expect(flowText).toContain("中继巡检员 0 号 · 北极精炼微仓 · 世界 Tick 12");

      // Click second agent pill to switch active command target in 1 click
      const secondPill = container.querySelector('[data-focus-agent-pill="agent-1"]');
      fireEvent.click(secondPill);
      expect(core.applySelection).toHaveBeenCalledWith({ kind: "agent", id: "agent-1" });
      expect(secondPill).toHaveAttribute("aria-pressed", "true");
      expect(screen.getByTestId("focus-command-spatial-chip")).toHaveTextContent("南麓转运枢纽");
      expect(screen.getByTestId("focus-command-spatial-chip")).toHaveTextContent("54.5 km, 24.5 km");
    } finally {
      core.state.snapshot = prevSnapshot;
      core.state.chatHistory = prevHistory;
      core.state.auth = prevAuth;
    }
  });
});
