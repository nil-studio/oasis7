// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { PixelWorldFocusMinimapCard, PixelWorldZoomTierControls } from "./pixel_world_radar_minimap.jsx";
import { PixelWorldCanvasLegend, PixelWorldSparseSceneGuidance } from "./pixel_world_visual_clarity.jsx";
import { PixelWorldFocusHud } from "./pixel_world_canvas_renderer.jsx";
import { PixelWorldWorldViewExplorer } from "./pixel_world_world_view_explorer.jsx";
import { PixelWorldHotspot } from "./pixel_world_hotspot.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";

const __dirname = dirname(fileURLToPath(import.meta.url));
const VIEWER_ROOT = resolve(__dirname, "..");

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function buildMinimapState() {
  return {
    agents: [{ id: "agent-1", label: "Rover Alpha", pos: { x_cm: 12000, y_cm: 18000 } }],
    locations: [{ id: "loc-1", label: "Outpost One", pos: { x_cm: 10000, y_cm: 15000 } }],
    links: [{ id: "link-1", kind: "supply" }],
    fragment_terrain: [{ id: "frag-1", location_id: "loc-1", dominant_compound: "iron" }],
    module_visual_entities: [],
    visual_hotspots: [],
    commercial_surface: {
      active_agent_id: "agent-1",
      objective: { title: "Survey Ridge", detail: "Inspect outcrop", progress_percent: 40 },
      next_action: { label: "Scan North", detail: "Move to ridge" },
      world_read: { tick: 42 },
      blocker: null,
    },
  };
}

describe("Issue #11623 Slice UX-7 (V13-V18): stage minimap copy, zoom/explorer aria-pressed, legend/HUD semantics, hotspot IDREFs, and 44px touch targets", () => {
  it("V13 & V14: humanizes English focus minimap summary inside role=group and exposes aria-pressed on 0.5x/2x/3x zoom preset buttons", () => {
    const [zoom, setZoom] = createSignal(0.52);
    const view = render(() => (
      <div>
        <PixelWorldFocusMinimapCard
          locale={() => "en"}
          renderState={buildMinimapState}
          cameraState={() => ({ zoom: zoom() })}
        />
        <PixelWorldZoomTierControls
          locale={() => "en"}
          cameraState={() => ({ zoom: zoom() })}
          renderState={buildMinimapState}
          onSetZoom={(next) => setZoom(next)}
        />
      </div>
    ));

    const summaryGroup = screen.getByRole("group", { name: "World summary" });
    expect(summaryGroup).toHaveTextContent("Agents 1");
    expect(summaryGroup).toHaveTextContent("Locations 1");
    expect(summaryGroup).toHaveTextContent("Routes 1");
    expect(summaryGroup).toHaveTextContent("Veins 1");
    expect(summaryGroup.textContent).not.toMatch(/agents=|targets=|routes=|fragments=/);

    const macroBtn = screen.getByTestId("pixel-world-zoom-preset-macro");
    const closeupBtn = screen.getByTestId("pixel-world-zoom-preset-closeup");
    const blueprintBtn = screen.getByTestId("pixel-world-zoom-preset-blueprint");
    expect(macroBtn).toHaveAttribute("aria-pressed", "true");
    expect(closeupBtn).toHaveAttribute("aria-pressed", "false");
    expect(blueprintBtn).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(closeupBtn);
    expect(macroBtn).toHaveAttribute("aria-pressed", "false");
    expect(closeupBtn).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(blueprintBtn);
    expect(closeupBtn).toHaveAttribute("aria-pressed", "false");
    expect(blueprintBtn).toHaveAttribute("aria-pressed", "true");

    assertSurfaceInvariants(view.container, { locale: "en" });
  });

  it("V15: renders native <button> legend filters with aria-hidden on collapsed/zero items and links Focus HUD drawers via guarded aria-controls", () => {
    const commandDrawer = document.createElement("details");
    commandDrawer.id = "viewer-focus-command-drawer";
    const diagDrawer = document.createElement("details");
    diagDrawer.id = "viewer-focus-diagnostics-drawer";
    document.body.append(commandDrawer, diagDrawer);

    try {
      const view = render(() => (
        <div>
          <PixelWorldCanvasLegend locale={() => "en"} renderState={buildMinimapState} />
          <PixelWorldSparseSceneGuidance locale={() => "en"} renderState={() => ({ locations: [], agents: [], links: [], fragment_terrain: [] })} />
          <PixelWorldFocusHud
            locale={() => "en"}
            renderState={buildMinimapState}
            commandOpen={() => false}
            diagnosticsOpen={() => false}
            maximized={() => false}
            onOpenCommand={() => {}}
            onOpenDiagnostics={() => {}}
            onToggleMaximized={() => {}}
            onExit={() => {}}
          />
        </div>
      ));

      const legendGroup = screen.getByRole("group", { name: "World legend" });
      const agentFilterBtn = legendGroup.querySelector('[data-legend-filter="agent"]');
      const facilityFilterBtn = legendGroup.querySelector('[data-legend-filter="facility"]');
      expect(agentFilterBtn?.tagName).toBe("BUTTON");
      expect(agentFilterBtn).not.toHaveAttribute("aria-hidden");
      expect(facilityFilterBtn?.tagName).toBe("BUTTON");
      expect(facilityFilterBtn).toHaveClass("sr-only");
      expect(facilityFilterBtn).toHaveAttribute("aria-hidden", "true");

      const hudGroup = screen.getByRole("group", { name: "Cinematic controls" });
      const cmdBtn = screen.getByRole("button", { name: "Command & Target" });
      const diagBtn = hudGroup.querySelector(".pixel-world-focus-more-controls__menu button");
      expect(cmdBtn).toHaveAttribute("aria-controls", "viewer-focus-command-drawer");
      expect(diagBtn).toHaveAttribute("aria-controls", "viewer-focus-diagnostics-drawer");

      assertSurfaceInvariants(view.container, { locale: "en" });
    } finally {
      commandDrawer.remove();
      diagDrawer.remove();
    }
  });

  it("V16: exposes aria-pressed on Spatial Explorer entity buttons and toggles Follow off on second click", () => {
    const onFollow = vi.fn();
    const [selected, setSelected] = createSignal(null);
    const entityA = {
      entity_id: "agent-a",
      kind: "agent",
      label: "Scout A",
      position: { x_cm: "100", y_cm: "200", z_cm: "0" },
      provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-1" },
    };

    render(() => (
      <PixelWorldWorldViewExplorer
        locale="en"
        selection={selected()}
        state={{ view: { source_cut: "cut-1", entities: [entityA], completeness: "complete" } }}
        onSelect={(ref) => setSelected(ref)}
        onFollow={onFollow}
      />
    ));

    const entityBtn = screen.getByRole("button", { name: "Scout A" });
    expect(entityBtn).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(entityBtn);
    expect(entityBtn).toHaveAttribute("aria-pressed", "true");

    const followBtn = screen.getByRole("button", { name: "Follow" });
    expect(followBtn).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(followBtn);
    expect(followBtn).toHaveAttribute("aria-pressed", "true");
    expect(onFollow).toHaveBeenLastCalledWith({ kind: "agent", id: "agent-a" });

    fireEvent.click(followBtn);
    expect(followBtn).toHaveAttribute("aria-pressed", "false");
    expect(onFollow).toHaveBeenLastCalledWith(null);
  });

  it("V17 & V18: omits dangling hotspot aria-describedby when tooltip is closed, humanizes Focus Command Surface tokens, and enforces 44px coarse-pointer touch targets", () => {
    const [open, setOpen] = createSignal(false);
    const hotspotView = render(() => (
      <PixelWorldHotspot
        locale="en"
        hotspot={{ id: "hs-1", kind: "blocker", label: "Collapsed tunnel" }}
        explanationOpen={open()}
        style={{ left: "30%", top: "40%" }}
      />
    ));

    const marker = hotspotView.container.querySelector("button.pixel-world-hotspot");
    expect(marker).toHaveAttribute("title", "Blocker: Collapsed tunnel");
    expect(marker).not.toHaveAttribute("aria-describedby");

    setOpen(true);
    expect(marker).toHaveAttribute("aria-describedby", "pixel-world-hotspot-tooltip-hs-1");
    hotspotView.unmount();

    const prevSnap = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    const prevSel = { kind: core.state.selectedKind, id: core.state.selectedId };
    const prevHist = core.state.chatHistory;
    try {
      core.state.auth = { ...core.state.auth, available: true, playerId: "player-9", boundAgentId: "agent-1" };
      core.state.selectedKind = "agent";
      core.state.selectedId = "agent-1";
      core.state.snapshot = {
        model: {
          agents: { "agent-1": { id: "agent-1", name: "Rover Alpha", location_id: "loc-1" } },
          locations: { "loc-1": { id: "loc-1", name: "Outpost One" } },
        },
        player_gameplay: {},
      };
      core.state.chatHistory = [
        { id: "m1", source: "error", agentId: "agent-1", speaker: "runtime", code: "rate_limited", tick: 19, message: "Slow down" },
      ];

      const cmdView = render(() => (
        <div id="viewer-focus-command-drawer">
          <PixelWorldFocusCommandSurface locale={() => "en"} renderState={buildMinimapState} />
        </div>
      ));
      expect(cmdView.container.textContent).toContain("Code: rate_limited");
      expect(cmdView.container.textContent).toContain("Tick 19");
      expect(cmdView.container.innerHTML).not.toContain("boundPlayer=");
      expect(cmdView.container.textContent).not.toContain("code=rate_limited");
      expect(cmdView.container.textContent).not.toContain("tick=19");
    } finally {
      core.state.snapshot = prevSnap;
      Object.assign(core.state.auth, prevAuth);
      core.state.selectedKind = prevSel.kind;
      core.state.selectedId = prevSel.id;
      core.state.chatHistory = prevHist;
    }

    const panelsCss = readFileSync(resolve(VIEWER_ROOT, "viewer_terminal_shell_panels.css"), "utf8");
    expect(panelsCss).toContain("@media (pointer: coarse), (max-width: 640px) and (hover: none)");
    expect(panelsCss).toContain("width: 44px; min-width: 44px; min-height: 44px;");
    expect(panelsCss.split("\n").filter((l, i, arr) => i < arr.length - 1 || l.length > 0).length).toBeLessThanOrEqual(1186);
  });
});
