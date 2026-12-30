import { fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import * as core from "./domain_models/viewer_state_selectors.js";
import { PixelWorldHotspot, PixelWorldHotspotTooltip, pixelWorldHotspotTooltipId } from "./pixel_world_hotspot.jsx";
import { canvasClientPoint } from "./pixel_world_hotspot_probe.js";
import { projectWorldEntityPoint } from "./pixel_world_hotspot_projection.js";
import { applyPixelWorldMarkerClearance } from "./pixel_world_marker_clearance.js";
import { hotspotTooltipSafeBand } from "./pixel_world_tooltip_placement.js";
import {
  PixelWorldCanvasAgentHitTargets,
  PixelWorldCanvasLegend,
  PixelWorldHostVisualLayer,
} from "./pixel_world_visual_clarity.jsx";
import { PixelWorldWorldViewExplorer } from "./pixel_world_world_view_explorer.jsx";
import { createViewerSelectionProjectionModule } from "./viewer_selection_projection_module.js";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";

describe("Slice UX-11 (#11637): Spatial Picking, Co-located Click Cycling, Hotspot Escape Persistence, Layer Filter Isolation & Explorer Control (P1-P6)", () => {
  it("P1 & P3: aligns DOM hit targets with live runtime camera telemetry, cycles repeated pointer clicks (including 2-agent co-located pairs) while preserving direct keyboard/distinct-button selection, and syncs controlled legend resets", () => {
    const [selection, setSelection] = createSignal(null);
    const [controlledLegend, setControlledLegend] = createSignal(null);
    const sharedPos = { x_cm: 5000, y_cm: 4000, z_cm: 0 };
    const worldBounds = { width_cm: 10000, depth_cm: 8000 };
    const renderState = () => ({
      world_bounds: worldBounds,
      agents: [
        { id: "agent-a", label: "Scout A", pos: sharedPos },
        { id: "agent-b", label: "Scout B", pos: sharedPos },
      ],
      locations: [{ id: "loc-1", label: "Central Hub", pos: sharedPos }],
      module_visual_entities: [{ id: "mod-1", kind: "factory", label: "Smelter 1", pos: sharedPos }],
      links: [],
      fragment_terrain: [],
    });

    // Update camera via production core.updatePixelWorldRuntimeMeta WITHOUT passing cameraState prop
    core.updatePixelWorldRuntimeMeta({ camera: { zoom: 2, pan_x_px: 60, pan_y_px: -30 } });

    const parentClicks = vi.fn();
    const view = render(() => (
      <div onClick={parentClicks}>
        <div style={{ width: "960px", height: "540px" }}>
          <PixelWorldHostVisualLayer
            enabled={() => true}
            locale={() => "en"}
            renderState={renderState}
            selection={selection}
            onHover={() => {}}
            onSelect={(sel) => setSelection(sel)}
          />
        </div>
        <PixelWorldCanvasLegend
          locale={() => "en"}
          renderState={renderState}
          activeFilter={controlledLegend}
          onChangeFilter={setControlledLegend}
        />
      </div>
    ));
    assertSurfaceInvariants(view.container);

    // Verify live core.state.pixelWorldCamera projected position matches projectWorldEntityPoint
    const expected = projectWorldEntityPoint(sharedPos, worldBounds, { zoom: 2, pan_x_px: 60, pan_y_px: -30 }, { width: 960, height: 540 });
    const topButton = view.container.querySelector('[data-module-id="mod-1"]');
    expect(parseFloat(topButton.style.left)).toBeCloseTo(parseFloat(expected.style.left), 3);
    expect(parseFloat(topButton.style.top)).toBeCloseTo(parseFloat(expected.style.top), 3);

    // Repeated pointer clicks on the SAME overlapping marker cycle through every co-located entity & stopPropagation
    fireEvent.click(topButton);
    expect(selection()).toEqual({ kind: "module_visual", id: "mod-1" });
    fireEvent.click(topButton);
    expect(selection()).toEqual({ kind: "agent", id: "agent-a" });
    fireEvent.click(topButton);
    expect(selection()).toEqual({ kind: "agent", id: "agent-b" });
    fireEvent.click(topButton);
    expect(selection()).toEqual({ kind: "location", id: "loc-1" });
    // Shift+Click on the same marker cycles backward
    fireEvent.click(topButton, { shiftKey: true });
    expect(selection()).toEqual({ kind: "agent", id: "agent-b" });
    expect(parentClicks).not.toHaveBeenCalled();

    // Tabbing to a focused marker (topButton / mod-1) while agent-b is selected and pressing Enter selects mod-1 directly (never cycles to loc-1!)
    topButton.focus();
    fireEvent.keyDown(topButton, { key: "Enter" });
    fireEvent.click(topButton);
    expect(selection()).toEqual({ kind: "module_visual", id: "mod-1" });

    // Clicking a different button (agent-b) while mod-1 is selected also selects agent-b directly (never cycles from mod-1 to agent-a!)
    const agentBBtn = view.container.querySelector('[data-agent-id="agent-b"]');
    fireEvent.click(agentBBtn);
    expect(selection()).toEqual({ kind: "agent", id: "agent-b" });

    // P3: Clicking "facility" legend filter disables & hides agent and location DOM hit targets
    fireEvent.click(view.container.querySelector('[data-legend-filter="facility"]'));
    const agentBtn = view.container.querySelector('[data-agent-id="agent-a"]');
    const locBtn = view.container.querySelector('[data-location-id="loc-1"]');
    expect(agentBtn).toBeDisabled();
    expect(agentBtn).toHaveAttribute("tabindex", "-1");
    expect(locBtn).toBeDisabled();
    expect(topButton).not.toBeDisabled();

    // Controlled Focus HUD reset: setControlledLegend(null) WITHOUT dispatching window event restores all layers!
    setControlledLegend(null);
    expect(agentBtn).not.toBeDisabled();
    expect(locBtn).not.toBeDisabled();

    // 2-agent-only co-located pair (spread by [-18, -18] and [18, -18] decorative offsets) still cycles cleanly by anchorX/anchorY!
    const [pairSel, setPairSel] = createSignal(null);
    const unmountedHitView = render(() => (
      <div style={{ width: "960px", height: "540px" }}>
        <PixelWorldCanvasAgentHitTargets
          locale={() => "en"}
          renderState={() => ({
            world_bounds: worldBounds,
            agents: [
              { id: "agent-a", label: "Scout A", pos: sharedPos },
              { id: "agent-b", label: "Scout B", pos: sharedPos },
            ],
            module_visual_entities: [],
          })}
          selection={pairSel}
          onHover={() => {}}
          onSelect={(sel) => setPairSel(sel)}
        />
      </div>
    ));
    const pairBtnA = unmountedHitView.container.querySelector('[data-agent-id="agent-a"]');
    fireEvent.click(pairBtnA);
    expect(pairSel()).toEqual({ kind: "agent", id: "agent-a" });
    fireEvent.click(pairBtnA);
    expect(pairSel()).toEqual({ kind: "agent", id: "agent-b" });

    // Panning camera far offscreen via core.updatePixelWorldRuntimeMeta disables offscreen hit targets
    core.updatePixelWorldRuntimeMeta({ camera: { zoom: 3, pan_x_px: 2500, pan_y_px: 2500 } });
    expect(pairBtnA).toBeDisabled();
    core.updatePixelWorldRuntimeMeta({ camera: null });

    unmountedHitView.unmount();
    view.unmount();
  });

  it("P2: keeps Escape-dismissed hotspot tooltips closed across pointer micro-movement, prevents punctuation ID collisions, and filters newly mounted hotspots under active legend filter", () => {
    // Clean slug IDs stay unchanged while punctuation variants never collide
    expect(pixelWorldHotspotTooltipId({ id: "hs-1" })).toBe("pixel-world-hotspot-tooltip-hs-1");
    expect(pixelWorldHotspotTooltipId({ id: "hs:alpha" })).not.toBe(pixelWorldHotspotTooltipId({ id: "hs/alpha" }));

    const onHover = vi.fn();
    const onHoverIntent = vi.fn();
    const [open, setOpen] = createSignal(false);
    const [controlledLegend, setControlledLegend] = createSignal(null);
    const [showDynamicHotspot, setShowDynamicHotspot] = createSignal(false);
    const hs = { id: "hs:alpha", kind: "goal", label: "North Ridge" };
    const lateHs = { id: "hs:late-blocker", kind: "blocker", label: "Late Storm" };

    const view = render(() => (
      <div>
        <PixelWorldCanvasLegend
          locale={() => "en"}
          renderState={() => ({ agents: [{ id: "a-1" }], locations: [] })}
          activeFilter={controlledLegend}
          onChangeFilter={setControlledLegend}
        />
        <PixelWorldHotspot
          locale="en"
          hotspot={hs}
          style={{ left: "40%", top: "40%", width: "44px", height: "44px" }}
          explanationOpen={open()}
          onHover={(sel) => {
            onHover(sel);
            if (sel) setOpen(true);
          }}
          onHotspotHoverIntent={onHoverIntent}
          onHotspotClear={() => setOpen(false)}
        />
        {showDynamicHotspot() && (
          <PixelWorldHotspot
            locale="en"
            hotspot={lateHs}
            style={{ left: "60%", top: "60%", width: "44px", height: "44px" }}
          />
        )}
        {open() && <PixelWorldHotspotTooltip locale="en" hotspot={hs} onClose={() => setOpen(false)} />}
      </div>
    ));
    assertSurfaceInvariants(view.container);

    const btn = view.container.querySelector('[data-hotspot-kind="goal"]');
    fireEvent.mouseEnter(btn);
    expect(open()).toBe(true);
    expect(btn.getAttribute("aria-describedby")).toBe(pixelWorldHotspotTooltipId(hs));

    // Pressing Escape dismisses tooltip; subsequent mouseMove inside the button must NOT reopen it
    fireEvent.keyDown(btn, { key: "Escape" });
    expect(open()).toBe(false);
    onHoverIntent.mockClear();
    fireEvent.mouseMove(btn);
    expect(open()).toBe(false);
    expect(onHoverIntent).not.toHaveBeenCalled();

    // Leaving and re-entering clears dismissedHover cleanly
    fireEvent.mouseLeave(btn);
    fireEvent.mouseEnter(btn);
    expect(open()).toBe(true);

    // Activate "agent" legend filter, THEN mount a brand-new blocker hotspot without activeLegendFilter prop
    fireEvent.click(view.container.querySelector('[data-legend-filter="agent"]'));
    expect(btn).toBeDisabled();
    setShowDynamicHotspot(true);
    const lateBtn = view.container.querySelector('[data-hotspot-kind="blocker"]');
    expect(lateBtn).toBeDisabled();
    expect(lateBtn).toHaveAttribute("tabindex", "-1");

    // Controlled reset (setControlledLegend(null) without dispatching event) un-filters both hotspots
    setControlledLegend(null);
    expect(btn).not.toBeDisabled();
    expect(lateBtn).not.toBeDisabled();

    view.unmount();
  });

  it("P3 & P4: triggers immediate requery on Explorer search clear & Escape, focuses first entity on ArrowDown, clears ghost highlight on external deselection, and auto-reveals filtered layer on Locate", () => {
    const onQuery = vi.fn();
    const onLocate = vi.fn();
    const onChangeFilter = vi.fn();
    const [extSelection, setExtSelection] = createSignal({ kind: "agent", id: "agent-1" });
    const explorerState = {
      loading: false,
      view: {
        world_id: "world-alpha",
        source_cut: "cut-1",
        completeness: "complete",
        entities: [
          {
            entity_id: "agent-1",
            kind: "agent",
            label: "Rover One",
            position: { x_cm: "200", y_cm: "300", z_cm: "0" },
            provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-1" },
          },
        ],
      },
    };

    const view = render(() => (
      <div>
        <PixelWorldCanvasLegend
          locale={() => "en"}
          renderState={() => ({
            agents: [{ id: "agent-1" }],
            locations: [{ id: "loc-1" }],
            module_visual_entities: [{ id: "fac-1" }],
          })}
          onChangeFilter={onChangeFilter}
        />
        <PixelWorldWorldViewExplorer
          locale="en"
          state={explorerState}
          selection={extSelection()}
          onQuery={onQuery}
          onLocate={onLocate}
        />
      </div>
    ));
    assertSurfaceInvariants(view.container);

    // Filter legend to "facility" first
    fireEvent.click(view.container.querySelector('[data-legend-filter="facility"]'));
    expect(onChangeFilter).toHaveBeenLastCalledWith("facility");

    // Clicking Locate on agent-1 in Spatial Explorer automatically clears conflicting "facility" legend filter
    fireEvent.click(screen.getByRole("button", { name: "Locate" }));
    expect(onLocate).toHaveBeenCalledTimes(1);
    expect(onChangeFilter).toHaveBeenLastCalledWith(null);

    // Search clear button triggers immediate empty requery
    const searchInput = screen.getByPlaceholderText("Filter by name or ID…");
    fireEvent.input(searchInput, { target: { value: "rover" } });
    fireEvent.click(view.getByTestId("exploration-search-clear"));
    expect(onQuery).toHaveBeenLastCalledWith({ search: "" });

    // Escape in search input clears & requeries; ArrowDown focuses first entity button
    fireEvent.input(searchInput, { target: { value: " ridge " } });
    fireEvent.keyDown(searchInput, { key: "Escape" });
    expect(searchInput.value).toBe("");
    expect(onQuery).toHaveBeenCalledTimes(2);

    const entityBtn = screen.getByRole("button", { name: "Rover One" });
    fireEvent.keyDown(searchInput, { key: "ArrowDown" });
    expect(document.activeElement).toBe(entityBtn);
    expect(entityBtn).toHaveAttribute("aria-pressed", "true");

    // External canvas deselection (selection -> null) clears ghost aria-pressed highlight
    setExtSelection(null);
    expect(entityBtn).toHaveAttribute("aria-pressed", "false");

    view.unmount();
  });

  it("P5 & P6: reconciles despawned selections while preserving dirty drafts, separates distinct-cluster entities & hotspots while avoiding same-cluster cascade drift, filters 2D tooltip bands, and scales probe CSS coordinates", () => {
    const state = {
      snapshot: {
        model: {
          agents: { "agent-1": { id: "agent-1" } },
          locations: {},
          module_visual_entities: {},
          agent_prompt_profiles: {},
        },
      },
      auth: { boundAgentId: "agent-1", playerId: "p-1" },
      selectedKind: null,
      selectedId: null,
      selectedObject: null,
      promptDraft: { agentId: null, dirty: false },
      chatDraft: { agentId: null, message: "", dirty: false },
    };
    const renderSpy = vi.fn();
    const mod = createViewerSelectionProjectionModule({
      state,
      STARTER_AGENT_ID: "agent-0",
      LOCAL_TEST_PLAYER_ID_PREFIX: "local-",
      isTestApiEnabled: () => false,
      isAgentControlLost: () => false,
      render: renderSpy,
    });

    mod.applySelection({ kind: "agent", id: "agent-1" });
    state.chatDraft = { agentId: "agent-1", message: "hold sector", dirty: true };

    // Deselecting preserves dirty draft by default unless forceResetDrafts: true
    mod.clearSelection();
    expect(state.selectedId).toBeNull();
    expect(state.chatDraft.message).toBe("hold sector");

    // Re-select then remove agent-1 from snapshot -> reconcileSelection clears stale ghost selection
    mod.applySelection({ kind: "agent", id: "agent-1" }, { preserveInteractionDrafts: true });
    delete state.snapshot.model.agents["agent-1"];
    const reconciled = mod.reconcileSelection();
    expect(reconciled).toEqual({ cleared: true, previous: { kind: "agent", id: "agent-1" } });
    expect(state.selectedKind).toBeNull();
    expect(state.selectedObject).toBeNull();

    // P6a: Same-cluster entities avoid cascade drift, while distinct-cluster entities whose offset buttons coincide AND overlapping hotspots separate cleanly!
    const root = document.createElement("div");
    const m1 = document.createElement("button");
    m1.className = "pixel-world-entity";
    m1.dataset.clusterAnchor = "222,222";
    const m2 = document.createElement("button");
    m2.className = "pixel-world-entity";
    m2.dataset.clusterAnchor = "222,222";
    const mOtherCluster = document.createElement("button");
    mOtherCluster.className = "pixel-world-entity";
    mOtherCluster.dataset.clusterAnchor = "260,222"; // 38px > 24px away, yet button rect coincides at (200, 200)
    const h1 = document.createElement("button");
    h1.className = "pixel-world-hotspot";
    const h2 = document.createElement("button");
    h2.className = "pixel-world-hotspot";
    root.append(m1, m2, mOtherCluster, h1, h2);
    document.body.appendChild(root);
    root.getBoundingClientRect = () => ({ left: 0, top: 0, right: 800, bottom: 600, width: 800, height: 600 });
    m1.getBoundingClientRect = () => ({ left: 200, top: 200, right: 244, bottom: 244, width: 44, height: 44 });
    m2.getBoundingClientRect = () => ({ left: 200, top: 200, right: 244, bottom: 244, width: 44, height: 44 });
    mOtherCluster.getBoundingClientRect = () => ({ left: 200, top: 200, right: 244, bottom: 244, width: 44, height: 44 });
    h1.getBoundingClientRect = () => ({ left: 400, top: 200, right: 444, bottom: 244, width: 44, height: 44 });
    h2.getBoundingClientRect = () => ({ left: 400, top: 200, right: 444, bottom: 244, width: 44, height: 44 });
    applyPixelWorldMarkerClearance(root);
    expect(m1.dataset.clearanceOffset).toBe("0,0");
    expect(m2.dataset.clearanceOffset).toBe("0,0");
    expect(mOtherCluster.dataset.clearanceOffset).not.toBe("0,0");
    expect(h1.dataset.clearanceOffset).toBe("0,0");
    expect(h2.dataset.clearanceOffset).not.toBe("0,0");
    root.remove();

    // P6b: 2D horizontalSpan ignores side obstacle at left=[500..760] when tooltip spans left=[20..340]
    const sideExplorerRect = { left: 500, right: 760, top: 40, bottom: 480 };
    const band = hotspotTooltipSafeBand(null, null, 600, 60, [sideExplorerRect], { left: 20, right: 340 });
    expect(band.top).toBe(10);
    expect(band.maxHeight).toBe(580);

    // P6c: Probe scales logical 960x540 canvas coordinates into 480x270 CSS box
    const fakeCanvas = {
      width: 960,
      height: 540,
      dataset: { logicalWidth: "960", logicalHeight: "540" },
      getBoundingClientRect: () => ({ left: 10, top: 20, width: 480, height: 270 }),
    };
    expect(canvasClientPoint(fakeCanvas, { canvas_x: 300, canvas_y: 200 })).toEqual({
      clientX: 160,
      clientY: 120,
    });
  });
});
