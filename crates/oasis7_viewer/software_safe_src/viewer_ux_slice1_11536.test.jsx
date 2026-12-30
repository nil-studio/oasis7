// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readExpandedCssSync } from "./test_support/read_expanded_css.js";
import {
  PixelWorldFocusMinimapCard,
  PixelWorldRadarSvg,
  PixelWorldTacticalRadar,
} from "./pixel_world_radar_minimap.jsx";
import { PixelWorldCanvasLegend } from "./pixel_world_visual_clarity.jsx";
import { PixelWorldCanvasRenderer, PixelWorldFocusHud } from "./pixel_world_canvas_renderer.jsx";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  sampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

const HUD_STORAGE_KEYS = [
  "oasis7.viewer.hud.radar_collapsed",
  "oasis7.viewer.hud.legend_collapsed",
  "oasis7.viewer.hud.decision_collapsed",
];

function clearHudCollapseStorage() {
  for (const key of HUD_STORAGE_KEYS) {
    window.localStorage.removeItem(key);
  }
}

function buildRadarFixtureState() {
  return {
    locale: "zh",
    world_tick: 42,
    world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 },
    locations: [
      { id: "loc-hub", label: "北极中央精炼城", marker_role: "primary_hub", pos: { x_cm: 3_000_000, y_cm: 1_800_000, z_cm: 0 } },
      { id: "loc-east", label: "东脊转运前哨", marker_role: "outpost", pos: { x_cm: 7_200_000, y_cm: 2_600_000, z_cm: 0 } },
    ],
    agents: [
      { id: "agent-0", label: "巡检先锋 0 号", location_id: "loc-hub", pos: { x_cm: 3_600_000, y_cm: 1_900_000, z_cm: 0 } },
      { id: "agent-1", label: "重装运输车 1 号", location_id: "loc-east", pos: { x_cm: 6_800_000, y_cm: 2_400_000, z_cm: 0 } },
    ],
    module_visual_entities: [
      { id: "mod-smelter", kind: "factory", factory_kind: "factory.smelter.mk1", label: "一型冶炼炉", pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 } },
    ],
    visual_hotspots: [
      { id: "hs-power", kind: "blocker", label: "微仓供电缺口", pos: { x_cm: 4_200_000, y_cm: 2_050_000, z_cm: 0 } },
    ],
    spatial_crises: [
      { id: "crisis-storm", kind: "solar_storm", label: "东脊磁暴前锋", active: true, pos: { x_cm: 7_600_000, y_cm: 2_100_000, z_cm: 0 } },
    ],
    site_beacons: [
      { id: "bcn-iron", kind: "buy", material_kind: "iron_ingot", label: "求购铁锭信标", status: "open", pos: { x_cm: 5_800_000, y_cm: 2_800_000, z_cm: 0 } },
    ],
    fragment_terrain: [
      { id: "frag-1", footprint_cm: 450_000, color: [125, 211, 252], pos: { x_cm: 2_600_000, y_cm: 1_500_000, z_cm: 0 } },
    ],
    links: [
      { id: "route-0", from: { x_cm: 3_000_000, y_cm: 1_800_000, z_cm: 0 }, to: { x_cm: 7_200_000, y_cm: 2_600_000, z_cm: 0 }, emphasis: 0.9 },
    ],
    selection: { kind: "agent", id: "agent-0" },
    commercial_surface: {
      active_agent_id: "agent-0",
      objective: { title: "恢复主干线补给", detail: "打通冶炼与东脊运输", progress_percent: 60 },
      next_action: { label: "调度巡检先锋 0 号", detail: "优先补齐供电缺口", execute_kind: "command", target_agent_id: "agent-0" },
      blocker: { kind: "power_shortage", label: "供电缺口" },
      player_leverage: { state: "ready", label: "agent_chat", summary: "可下达自然语言调度" },
      action_receipt: { present: true, state: "executing", confidence: "confirmed", title: "指令执行中", summary: "巡检车已出发", target_agent_id: "agent-0" },
      world_read: { tick: 42, agents: 2, routes: 1, fragments: 1, hotspots: 1 },
    },
  };
}

describe("Issue #11536 Slice UX-1 (V1-V6): stage radar a11y, safe-area HUD, mobile camera controls, Valid HTML drawers, and keyboard/motion ergonomics", () => {
  beforeEach(() => {
    clearHudCollapseStorage();
  });

  afterEach(() => {
    clearHudCollapseStorage();
    cleanup();
    cleanupMountedHost();
    vi.restoreAllMocks();
  });

  it("V1: exposes keyboard-focusable role=button radar SVG nodes across all 6 entity categories with focus readout and Enter/Space activation", () => {
    const selected = [];
    const panned = [];
    const hovered = [];
    const state = buildRadarFixtureState();

    const view = render(() => (
      <PixelWorldRadarSvg
        locale={() => "zh"}
        renderState={() => state}
        selection={() => state.selection}
        onSelect={(sel) => selected.push(sel)}
        onPanToRatio={(rx, ry) => panned.push([rx, ry])}
        onHoverNode={(info) => hovered.push(info)}
        testId="ux1-radar-svg"
      />
    ));

    const svg = screen.getByTestId("ux1-radar-svg");
    expect(svg).toHaveAttribute("role", "group");

    const nodes = Array.from(view.container.querySelectorAll(".pixel-world-radar-svg__node"));
    expect(nodes.length).toBe(8); // 1 module + 2 locations + 1 hotspot + 1 crisis + 1 beacon + 2 agents
    for (const node of nodes) {
      expect(node).toHaveAttribute("role", "button");
      expect(node).toHaveAttribute("tabindex", "0");
      expect(node.getAttribute("aria-label") || "").not.toBe("");
    }

    const locNode = view.container.querySelector('[data-radar-target="location:loc-east"]');
    fireEvent.focus(locNode);
    expect(hovered.at(-1)).toMatchObject({ label: "东脊转运前哨" });
    fireEvent.keyDown(locNode, { key: "Enter", shiftKey: true });
    expect(selected).toContainEqual({ kind: "location", id: "loc-east" });
    expect(panned.length).toBe(1);
    fireEvent.blur(locNode);
    expect(hovered.at(-1)).toBeNull();

    const hotspotNode = view.container.querySelector('[data-radar-hotspot="hs-power"]');
    fireEvent.keyDown(hotspotNode, { key: " " });
    expect(panned.length).toBe(2);

    const crisisNode = view.container.querySelector('[data-radar-target="spatial_crisis:crisis-storm"]');
    fireEvent.keyDown(crisisNode, { key: "Enter" });
    expect(selected).toContainEqual({ kind: "spatial_crisis", id: "crisis-storm" });

    const beaconNode = view.container.querySelector('[data-radar-target="site_beacon:bcn-iron"]');
    fireEvent.keyDown(beaconNode, { key: " " });
    expect(selected).toContainEqual({ kind: "site_beacon", id: "bcn-iron" });
  });

  it("V2, V4 & V6 CSS contracts: viewport-fit=cover, safe-area tokens, responsive mobile Mission Map, discoverable mobile camera pill with Fit & >=36px buttons, and reduced-motion rules", () => {
    const html = readFileSync(resolve(import.meta.dirname, "../viewer.html"), "utf8");
    const baseCss = readExpandedCssSync("viewer_base.css");
    const terminalCss = readExpandedCssSync("viewer_terminal_shell.css");

    // V2: viewport-fit=cover + --safe-* tokens + non-collapsing mobile Mission Map
    expect(html).toContain("viewport-fit=cover");
    expect(baseCss).toContain("--safe-top: env(safe-area-inset-top, 0px);");
    expect(baseCss).toContain("--safe-bottom: env(safe-area-inset-bottom, 0px);");
    expect(baseCss).not.toContain("inset: 366px 10px 98px 10px;");
    expect(baseCss).toMatch(/\.pixel-world-focus-minimap\s*\{[^}]*height:\s*min\(176px,\s*28dvh\);[^}]*min-height:\s*118px;/s);

    // V4: discoverable mobile camera controls, Fit button visible, >=36px touch targets, reset hidden only when unmodified
    expect(terminalCss).toMatch(/@media\s*\(max-width:\s*640px\)[\s\S]*?\.pixel-world-canvas__camera-controls\s*\{[^}]*display:\s*inline-flex;/);
    expect(terminalCss).toContain(".pixel-world-canvas__camera-controls .pixel-world-zoom-preset-btn:not(.pixel-world-zoom-preset-btn--fit)");
    expect(terminalCss).toContain("width: 36px; min-width: 36px; min-height: 36px;");
    expect(terminalCss).toContain('.pixel-world-host--focus:has(.pixel-world-focus-receipt) .pixel-world-canvas__camera-controls[data-camera-modified="true"] { bottom: calc(66px + var(--safe-bottom, 0px)); }');

    // V6: prefers-reduced-motion covers radar, camera controls, focus drawer, selection, hover readout, and hotspot tooltip
    expect(baseCss).toMatch(/@media\s*\(prefers-reduced-motion:\s*reduce\)[\s\S]*?\.pixel-world-tactical-radar[\s\S]*?\.pixel-world-canvas__camera-controls[\s\S]*?\[data-hotspot-tooltip\]/);
  });

  it("V3: wires wheel zoom & hover readout into PixelWorldFocusMinimapCard and auto-collapses duplicate Tactical Radar while Focus Minimap is active", () => {
    const zooms = [];
    const state = buildRadarFixtureState();
    const view = render(() => (
      <div>
        <PixelWorldFocusMinimapCard
          locale={() => "zh"}
          renderState={() => state}
          cameraState={() => ({ zoom: 1 })}
          onSetZoom={(z) => zooms.push(z)}
        />
        <PixelWorldTacticalRadar
          locale={() => "zh"}
          focusMode={() => true}
          autoCollapseInFocus={() => true}
          renderState={() => state}
          selection={() => state.selection}
        />
      </div>
    ));

    // Focus Minimap supports wheel zoom and hover/focus entity readout
    const focusRadar = screen.getByTestId("focus-minimap-radar");
    fireEvent.wheel(focusRadar, { deltaY: -100 });
    expect(zooms).toEqual([1.15]);

    const agentNode = focusRadar.querySelector('[data-radar-target="agent:agent-0"]');
    fireEvent.focus(agentNode);
    expect(screen.getByTestId("focus-minimap-hover-readout")).toHaveTextContent("巡检先锋 0 号");

    // Tactical Radar auto-collapses when Focus Minimap is active so two expanded SVGs don't fight, yet remains manually expandable
    const tacticalToggle = screen.getByTestId("pixel-world-tactical-radar-toggle");
    expect(tacticalToggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByTestId("tactical-radar-svg")).toBeNull();

    fireEvent.click(tacticalToggle);
    expect(tacticalToggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByTestId("tactical-radar-svg")).toBeInTheDocument();
    view.unmount();
  });

  it("V5: keeps Cinematic drawer close buttons outside <summary> and closes More controls popover on outside pointerdown or Escape with focus return", async () => {
    useTestRustRenderState();
    const { core } = await renderPixelWorldHost(sampleSnapshot(), "?test_api=1&connect=0&locale=zh", "zh");
    core.applySelection({ kind: "agent", id: "agent-0" });
    core.requestRender();

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "电影视图" })).toBeEnabled();
    });
    fireEvent.click(screen.getByRole("button", { name: "电影视图" }));

    await waitFor(() => {
      expect(document.querySelector("#viewer-focus-command-drawer")).not.toBeNull();
    });
    // When mounted inside player-fullscreen shell (where CSS hides .pixel-world-focus-minimap), Tactical Radar remains expanded
    const shellWrap = document.createElement("div");
    shellWrap.setAttribute("data-viewer-shell", "player-fullscreen");
    document.body.appendChild(shellWrap);
    shellWrap.appendChild(document.querySelector(".pixel-world-host"));
    core.requestRender();
    expect(screen.getByTestId("pixel-world-tactical-radar-toggle")).toHaveAttribute("aria-expanded", "true");

    // Neither Cinematic drawer nests a <button> inside <summary>
    for (const drawerSelector of ["#viewer-focus-command-drawer", "#viewer-focus-diagnostics-drawer"]) {
      const drawer = document.querySelector(drawerSelector);
      expect(drawer).not.toBeNull();
      const summary = drawer.querySelector("summary");
      expect(summary.querySelector("button")).toBeNull();
      expect(drawer.querySelector(".pixel-world-focus-drawer__close")).not.toBeNull();
    }

    // Standalone More controls menu uses flex container, closes on outside pointerdown, and restores focus on Escape
    cleanup();
    cleanupMountedHost();
    const hudState = buildRadarFixtureState();
    const hudView = render(() => (
      <div>
        <button type="button" data-testid="outside-target">外部区域</button>
        <PixelWorldFocusHud
          locale={() => "zh"}
          renderState={() => hudState}
          commandOpen={() => false}
          diagnosticsOpen={() => false}
          maximized={() => false}
          onExit={() => {}}
          onOpenCommand={() => {}}
          onOpenDiagnostics={() => {}}
          onToggleMaximized={() => {}}
        />
      </div>
    ));

    const moreDetails = hudView.container.querySelector(".pixel-world-focus-more-controls");
    const moreSummary = moreDetails.querySelector("summary");
    expect(moreDetails.querySelector(".pixel-world-focus-more-controls__menu")).not.toBeNull();

    moreDetails.setAttribute("open", "");
    fireEvent.pointerDown(screen.getByTestId("outside-target"));
    expect(moreDetails).not.toHaveAttribute("open");

    moreDetails.setAttribute("open", "");
    const firstItem = moreDetails.querySelector("button");
    firstItem.focus();
    fireEvent.keyDown(firstItem, { key: "Escape" });
    expect(moreDetails).not.toHaveAttribute("open");
    expect(document.activeElement).toBe(moreSummary);
  }, HEAVY_UI_TEST_TIMEOUT_MS);

  it("V6: cycles stage targets via [ and ] shortcuts on focused canvas and persists HUD collapse states across remounts", () => {
    const state = buildRadarFixtureState();
    const [selection, setSelection] = createSignal({ kind: "location", id: "loc-hub" });

    const canvasView = render(() => (
      <PixelWorldCanvasRenderer
        locale={() => "zh"}
        rendererStatus={() => "ready"}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
        cameraModified={() => false}
        renderState={() => state}
        renderInput={() => ({})}
        selection={selection}
        onSelect={(next) => setSelection(next)}
        onHover={() => {}}
        onZoomIn={() => {}}
        onZoomOut={() => {}}
        onResetCamera={() => {}}
        onFitWorld={() => {}}
      />
    ));

    const canvas = canvasView.container.querySelector("#pixel-world-embedded-runtime-canvas");
    expect(canvas).toHaveAttribute("aria-keyshortcuts", "+ = - _ 0 f F [ ] Escape");

    fireEvent.keyDown(canvas, { key: "]" });
    expect(selection()).toEqual({ kind: "location", id: "loc-east" });

    fireEvent.keyDown(canvas, { key: "[" });
    expect(selection()).toEqual({ kind: "location", id: "loc-hub" });
    canvasView.unmount();

    // Persist Legend & Radar collapse preferences across unmount/remount
    const firstMount = render(() => (
      <div>
        <PixelWorldCanvasLegend locale={() => "zh"} renderState={() => state} />
        <PixelWorldTacticalRadar locale={() => "zh"} renderState={() => state} selection={() => state.selection} />
      </div>
    ));

    fireEvent.click(screen.getByTestId("pixel-world-legend-toggle"));
    fireEvent.click(screen.getByTestId("pixel-world-tactical-radar-toggle"));
    expect(screen.getByTestId("pixel-world-legend-toggle")).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByTestId("pixel-world-tactical-radar-toggle")).toHaveAttribute("aria-expanded", "false");
    firstMount.unmount();

    const remounted = render(() => (
      <div>
        <PixelWorldCanvasLegend locale={() => "zh"} renderState={() => state} />
        <PixelWorldTacticalRadar locale={() => "zh"} renderState={() => state} selection={() => state.selection} />
      </div>
    ));
    expect(screen.getByTestId("pixel-world-legend-toggle")).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByTestId("pixel-world-tactical-radar-toggle")).toHaveAttribute("aria-expanded", "false");
    remounted.unmount();
  });
});
