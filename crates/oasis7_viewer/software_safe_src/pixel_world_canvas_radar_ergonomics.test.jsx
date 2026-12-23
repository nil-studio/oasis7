// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import {
  PixelWorldFocusMinimapCard,
  PixelWorldTacticalRadar,
  formatPixelWorldEntitySpatialTag,
  formatPixelWorldHoverLabel,
} from "./pixel_world_radar_minimap.jsx";
import { PixelWorldCanvasLegend } from "./pixel_world_visual_clarity.jsx";
import { pixelWorldSparseScenePresentation } from "./pixel_world_presentation.js";
import { PixelWorldHostDiagnostics } from "./pixel_world_host_diagnostics.jsx";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function createRichCanvasSpy(canvas, rect = { left: 0, top: 0, width: 960, height: 540 }) {
  const calls = {
    fillText: [],
    arc: [],
    setLineDash: [],
    setTransform: [],
  };
  const ctx = {
    save: vi.fn(),
    restore: vi.fn(),
    setTransform: vi.fn((...args) => calls.setTransform.push(args)),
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

function sampleRichRenderState() {
  return {
    locale: "zh",
    world_tick: 12,
    world_bounds: { width_cm: 10000000, depth_cm: 5000000, height_cm: 1000000 },
    locations: [
      { id: "loc-0", name: "北极精炼微仓", label: "北极精炼微仓", pos: { x_cm: 3000000, y_cm: 1800000, z_cm: 0 } },
      { id: "loc-1", name: "南麓转运枢纽", label: "南麓转运枢纽", pos: { x_cm: 6500000, y_cm: 2400000, z_cm: 0 } },
    ],
    agents: [
      { id: "agent-0", name: "中继巡检员 0 号", label: "中继巡检员 0 号", location_id: "loc-0", pos: { x_cm: 4150000, y_cm: 1620000, z_cm: 0 } },
      { id: "agent-1", name: "重装货运机 1 号", label: "重装货运机 1 号", location_id: "loc-1", pos: { x_cm: 5400000, y_cm: 2200000, z_cm: 0 } },
    ],
    micro_depot_facilities: [
      { id: "depot-0", status: "active", service_radius_cm: 850000, pos: { x_cm: 3000000, y_cm: 1800000, z_cm: 0 } },
    ],
    module_visual_entities: [
      { id: "smelter-alpha", kind: "factory", factory_kind: "factory.smelter.mk1", label: "电弧精炼炉 Mk1", pos: { x_cm: 5000000, y_cm: 2500000, z_cm: 0 } },
    ],
    fragment_terrain: [
      { id: "frag-1", footprint_cm: 500000, color: [125, 211, 252], pos: { x_cm: 2800000, y_cm: 1500000, z_cm: 0 } },
      { id: "frag-2", footprint_cm: 460000, color: [234, 179, 8], pos: { x_cm: 6100000, y_cm: 2600000, z_cm: 0 } },
    ],
    links: [
      {
        id: "route-0",
        from: { x_cm: 3000000, y_cm: 1800000, z_cm: 0 },
        to: { x_cm: 6500000, y_cm: 2400000, z_cm: 0 },
        emphasis: 0.92,
      },
    ],
    visual_hotspots: [
      { id: "hs-1", kind: "blocker", label: "备用电池低于阈值", pos: { x_cm: 3700000, y_cm: 1950000, z_cm: 0 } },
    ],
    selection: { kind: "agent", id: "agent-0" },
    commercial_surface: {
      objective: { title: "恢复中继供电", detail: "先修复微仓电力缺口", progress_percent: 45 },
      next_action: { label: "调度巡检员补能", detail: "投入备用燃料棒" },
      active_agent_id: "agent-0",
      blocker: { label: "电力缺口" },
      action_receipt: { present: true, state: "executing", confidence: "confirmed", title: "已受理", summary: "派单完成", target_agent_id: "agent-0" },
      world_read: { tick: 12, agents: 2, routes: 1, fragments: 2, hotspots: 1 },
    },
  };
}

describe("Round 11 Pixel World tactical canvas content, radar minimap, and zh ergonomics", () => {
  it("renders HiDPI tactical terrain, depot coverage rings, supply routes, modules, and entity nameplates on Canvas2D", () => {
    const prevDpr = window.devicePixelRatio;
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: 2 });
    try {
      const canvas = document.createElement("canvas");
      canvas.width = 960;
      canvas.height = 540;
      const { calls } = createRichCanvasSpy(canvas);
      const selections = [];
      const bridge = createPixelWorldBevyBridge({
        onEvent: (ev) => { if (ev.type === "select_entity") selections.push(ev.selection); },
      });
      bridge.mount(canvas);
      bridge.update(sampleRichRenderState());

      expect(canvas.width).toBe(1920);
      expect(canvas.height).toBe(1080);
      expect(canvas.dataset.logicalWidth).toBe("960");
      expect(canvas.dataset.logicalHeight).toBe("540");
      expect(calls.setTransform.some(([sx, , , sy]) => sx === 2 && sy === 2)).toBe(true);
      expect(calls.arc.length).toBeGreaterThanOrEqual(1);
      expect(calls.setLineDash.some((dash) => Array.isArray(dash) && dash.length > 0)).toBe(true);

      const renderedLabels = calls.fillText.map((entry) => entry.text);
      expect(renderedLabels).toContain("北极精炼微仓");
      expect(renderedLabels).toContain("中继巡检员 0 号");
      expect(renderedLabels).toContain("电弧精炼炉 Mk1");

      // Click the centered module_visual at (50%, 50%) -> x = 960*(0.08 + 0.5*0.84) = 480, y = 540*(0.12 + 0.5*0.72) = 259.2
      canvas.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: 480, clientY: 270 }));
      expect(selections).toContainEqual({ kind: "module_visual", id: "smelter-alpha" });
      bridge.unmount();
    } finally {
      Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: prevDpr });
    }
  });

  it("renders interactive PixelWorldTacticalRadar with click-to-select nodes and collapse toggle", () => {
    const selected = [];
    const state = sampleRichRenderState();
    render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh"}
        renderState={() => state}
        selection={() => state.selection}
        onSelect={(target) => selected.push(target)}
      />
    ));

    const radar = screen.getByTestId("pixel-world-tactical-radar");
    expect(radar).toHaveTextContent("战术雷达");
    expect(radar).toHaveTextContent("2 地点");
    expect(radar).toHaveTextContent("2 行动体");
    expect(radar).toHaveTextContent("1 路线");
    expect(radar).toHaveTextContent("2 矿脉");

    const locNode = radar.querySelector('[data-radar-target="location:loc-1"]');
    expect(locNode).not.toBeNull();
    fireEvent.click(locNode);
    expect(selected).toContainEqual({ kind: "location", id: "loc-1" });

    const toggle = screen.getByTestId("pixel-world-tactical-radar-toggle");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByTestId("tactical-radar-svg")).toBeNull();
  });

  it("formats spatial co-location tags, hover readout labels, and localized Mission Map counters", () => {
    const rs = sampleRichRenderState();
    const visual = {
      locations: rs.locations,
      agents: rs.agents,
      moduleVisualEntities: rs.module_visual_entities,
      visualHotspots: rs.visual_hotspots,
    };
    expect(formatPixelWorldEntitySpatialTag(visual, { kind: "agent", id: "agent-0" }, true)).toBe(
      "北极精炼微仓 · 41.5 km, 16.2 km",
    );
    expect(formatPixelWorldHoverLabel(visual, { kind: "location", id: "loc-1" }, "zh")).toEqual({
      kindBadge: "地点",
      name: "南麓转运枢纽",
      spatial: "65 km, 24 km",
    });

    render(() => (
      <div>
        <PixelWorldFocusMinimapCard locale={() => "zh"} renderState={() => rs} />
        <PixelWorldCanvasLegend locale={() => "zh"} />
      </div>
    ));

    expect(screen.getByTestId("focus-minimap-radar")).toBeInTheDocument();
    const minimap = document.querySelector('[data-focus-minimap="true"]');
    expect(minimap).toHaveTextContent("行动体 2");
    expect(minimap).toHaveTextContent("地点 2");
    expect(minimap).toHaveTextContent("路线 1");
    expect(minimap).toHaveTextContent("矿脉 2");
    expect(minimap.textContent).not.toContain("agents=");

    const legendItems = document.querySelectorAll(".pixel-world-canvas__legend-item");
    expect(legendItems).toHaveLength(6);
    expect(document.querySelector(".pixel-world-canvas__legend")).toHaveTextContent("地点微仓");
    expect(document.querySelector(".pixel-world-canvas__legend")).toHaveTextContent("行动体");
  });

  it("formats sparse-scene Chinese bounds in km/m and localizes Chinese diagnostics badges while preserving English", () => {
    const zhSparse = pixelWorldSparseScenePresentation(
      { links: [], fragmentTerrain: [], worldBounds: { width_cm: 10000000, depth_cm: 5000000 } },
      "zh",
    );
    expect(zhSparse.bounds).toBe("已发布范围：100 km × 50 km");

    const enSparse = pixelWorldSparseScenePresentation(
      { links: [], fragmentTerrain: [], worldBounds: { width_cm: 10000000, depth_cm: 5000000 } },
      "en",
    );
    expect(enSparse.bounds).toBe("Published bounds: 10000000 × 5000000 cm");

    const rs = sampleRichRenderState();
    render(() => (
      <PixelWorldHostDiagnostics
        locale={() => "zh"}
        renderState={() => rs}
        visualState={() => ({ locations: rs.locations, agents: rs.agents, fragmentTerrain: rs.fragment_terrain, links: rs.links, visualHotspots: rs.visual_hotspots, derivedPositions: 0 })}
        rendererStatus={() => "ready"}
        runtimeSource={() => "wasm_bindgen_runtime"}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
        hoverSelection={() => ({ kind: "location", id: "loc-1" })}
        rendererFatal={() => null}
        rendererNeedsReload={() => false}
        rendererReloadLabel={() => "重新加载"}
        requestReadyMode={() => {}}
        simulateFatal={() => {}}
        focusMode={() => true}
        maximized={() => false}
        diagnosticsDrawerOpen={() => true}
        setPersistentDiagnosticsDrawerOpen={() => {}}
        focusController={{ closeDiagnosticsDrawer: () => {} }}
        renderDtoOpen={() => false}
        setRenderDtoOpen={() => {}}
      />
    ));

    const drawer = document.querySelector("#viewer-focus-diagnostics-drawer");
    expect(drawer).toHaveTextContent("世界 Tick 12");
    expect(drawer).toHaveTextContent("渲染状态：运行就绪");
    expect(drawer).toHaveTextContent("图形引擎：WASM 实时桥接");
    expect(drawer).toHaveTextContent("派生定位：0");
    expect(drawer.textContent).not.toContain("runtime=wasm_bindgen_runtime");
  });
});
