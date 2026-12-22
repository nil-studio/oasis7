import { readExpandedCss } from "./test_support/read_expanded_css.js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PixelWorldCanvasRenderer } from "./pixel_world_host.jsx";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  sampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

describe("HUD & overlay ergonomics", () => {
  afterEach(() => {
    cleanupMountedHost();
    cleanup();
  });

  it("exposes a quick-command button inside the selection pill only when selection is confirmed", () => {
    const onInspect = vi.fn();
    const baseState = () => ({
      world_bounds: { width_cm: 1000, depth_cm: 1000, height_cm: 100 },
      agents: [{ id: "agent-0", label: "Agent 0", pos: { x_cm: 200, y_cm: 200, z_cm: 0 } }],
      locations: [],
      fragment_terrain: [],
      links: [],
      module_visual_entities: [],
      selection: { kind: "agent", id: "agent-0" },
      visual_hotspots: [],
    });

    const view = render(() => (
      <PixelWorldCanvasRenderer
        locale={() => "zh"}
        rendererStatus={() => "ready"}
        renderState={baseState}
        selection={() => ({ kind: "agent", id: "agent-0" })}
        selectionStatus={() => null}
        hoveredEntity={() => null}
        visualOverlayEnabled={() => false}
        onSelect={() => {}}
        onHover={() => {}}
        onInspectSelection={onInspect}
      />
    ));

    const openBtn = view.getByTestId("pixel-world-selection-open-command");
    expect(openBtn).toHaveTextContent("指令 →");
    fireEvent.click(openBtn);
    expect(onInspect).toHaveBeenCalledTimes(1);
    expect(onInspect).toHaveBeenCalledWith({ kind: "agent", id: "agent-0" });
    view.unmount();

    const pendingView = render(() => (
      <PixelWorldCanvasRenderer
        locale={() => "zh"}
        rendererStatus={() => "ready"}
        renderState={baseState}
        selection={() => ({ kind: "agent", id: "agent-0" })}
        selectionStatus={() => "pending"}
        hoveredEntity={() => null}
        visualOverlayEnabled={() => false}
        onSelect={() => {}}
        onHover={() => {}}
        onInspectSelection={onInspect}
      />
    ));
    expect(pendingView.queryByTestId("pixel-world-selection-open-command")).toBeNull();
    pendingView.unmount();
  });

  it("routes the selection quick-command button to Command panel on stage and Command drawer in Cinematic View", async () => {
    useTestRustRenderState();
    await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=en&pixel_world_visual_fixture=selected_blocker",
    );

    const detailsPanel = document.createElement("section");
    detailsPanel.id = "viewer-details-panel";
    detailsPanel.tabIndex = -1;
    document.body.appendChild(detailsPanel);

    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-selection-open-command")).toBeInTheDocument();
    });

    fireEvent.click(screen.getByTestId("pixel-world-selection-open-command"));
    expect(window.location.hash).toBe("#viewer-details-panel");
    expect(document.activeElement).toBe(detailsPanel);

    const enterFocusBtn = document.querySelector(".pixel-world-focus-entry__button");
    expect(enterFocusBtn).toBeTruthy();
    fireEvent.click(enterFocusBtn);

    await waitFor(() => {
      expect(document.querySelector("#viewer-focus-command-drawer")).toBeInTheDocument();
    });
    expect(document.querySelector("#viewer-focus-command-drawer")).toHaveProperty("open", false);

    fireEvent.click(screen.getByTestId("pixel-world-selection-open-command"));
    expect(document.querySelector("#viewer-focus-command-drawer")).toHaveProperty("open", true);
    detailsPanel.remove();
  }, HEAVY_UI_TEST_TIMEOUT_MS);

  it("places Cinematic selection pill in its non-overlapping safe lane and aligns desktop readout with inline legend", async () => {
    const css = await readExpandedCss("viewer_terminal_shell.css");

    expect(css).toMatch(
      /@media\s*\(min-width:\s*641px\)[\s\S]*?\.pixel-world-host--focus\[data-viewer-overlay=["']world-hud["']\]\s+\.pixel-world-canvas__selection\s*\{[^}]*top:\s*106px;[^}]*right:\s*96px;/i,
    );
    expect(css).toMatch(
      /@media\s*\(min-width:\s*641px\)[\s\S]*?\[data-viewer-overlay=["']world-hud["']\]\.pixel-world-host:has\(\[data-renderer-projection=["']true["']\]\)\s*>\s*\.pixel-world-decision-area\s*\{[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)\s+auto;[^}]*grid-auto-flow:\s*row\s+dense;/i,
    );
    expect(css).toMatch(
      /\.world-summary-overlay__toolbar\s*\{[^}]*position:\s*sticky;[^}]*top:\s*0;/i,
    );
    expect(css).toMatch(
      /html\[data-viewer-active-route=["']targets["']\]\s+\.secondary-viewer-nav,[\s\S]*?visibility:\s*hidden;/i,
    );
  });
});
