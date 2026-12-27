import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { fireEvent, render, screen, within } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import * as core from "./legacy_core.js";
import { PixelWorldCanvasLegend } from "./pixel_world_visual_clarity.jsx";
import {
  PixelWorldFocusMinimapCard,
  PixelWorldFocusRail,
  PixelWorldTacticalRadar,
} from "./pixel_world_radar_minimap.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";

function buildSampleRenderState(overrides = {}) {
  return {
    world_id: "world-r38",
    tick: 164,
    selection: { kind: "agent", id: "agent-0" },
    locations: [
      { id: "loc-hub", label: "北极中央精炼城", marker_role: "primary_hub", pos: { x_cm: 4720000, y_cm: 2220000 } },
      { id: "loc-east", label: "东脊采掘前哨", marker_role: "outpost", pos: { x_cm: 8120000, y_cm: 1960000 } },
    ],
    agents: [
      { id: "agent-0", label: "旗舰巡检官 0 号", location_id: "loc-hub", pos: { x_cm: 4720000, y_cm: 2220000 } },
      { id: "agent-1", label: "东脊抢修车 6 号", location_id: "loc-east", pos: { x_cm: 8120000, y_cm: 1960000 } },
    ],
    module_visual_entities: [{ id: "mod-1", label: "一号高炉", pos: { x_cm: 4750000, y_cm: 2240000 } }],
    site_beacons: [{ id: "beacon-1", label: "求购合金板", status: "open" }],
    links: [{ id: "link-1", from_id: "loc-hub", to_id: "loc-east", congested: true }],
    spatial_crises: [{ id: "crisis-1", label: "东脊太阳风暴前锋", active: true }],
    fragment_terrain: [{ id: "frag-1", label: "富铁矿脉" }],
    visual_hotspots: [],
    commercial_surface: {
      active_agent_id: "agent-0",
      objective: {
        title: "统筹星网主城编队集结并处置东脊风暴限流区",
        detail: "旗舰编队驻留光环已激活",
        progress_percent: 90,
      },
      next_action: {
        label: "调度旗舰巡检官 0 号率编队支援东脊前哨",
        detail: "中央精炼城四车编队满载待命",
        execute_kind: "command",
        target_agent_id: "agent-0",
      },
      blocker: {
        kind: "route_congestion",
        label: "东脊风暴与限流",
      },
      player_leverage: {
        state: "ready",
        label: "agent_chat",
        summary: "战术雷达与主画布同步映射干线态势",
      },
      action_receipt: {
        present: true,
        state: "completed",
        confidence: "status_recorded",
        title: "已确认：星网全息编队阵列与风暴等压场同步",
        summary: "八大站点与全息战术雷达遥测一致。",
        target_agent_id: "agent-0",
      },
      world_read: {
        tick: 164,
        agents: 2,
      },
    },
    ...overrides,
  };
}

describe("Round 38 Normal View & Cinematic View redundancy streamlining", () => {
  it("visually prunes zero-count inactive legend items while preserving DOM counts and 1-click legend collapse", () => {
    const [locale, setLocale] = createSignal("zh");
    const renderState = () => buildSampleRenderState();
    const view = render(() => (
      <PixelWorldCanvasLegend locale={locale} renderState={renderState} />
    ));

    const goalCount = screen.getByTestId("legend-count-goal");
    expect(goalCount).toHaveTextContent("0");
    const goalItem = goalCount.closest(".pixel-world-canvas__legend-item");
    expect(goalItem).toHaveClass("sr-only");

    const blockerCount = screen.getByTestId("legend-count-blocker");
    expect(blockerCount).toHaveTextContent("1");
    expect(blockerCount.closest(".pixel-world-canvas__legend-item")).not.toHaveClass("sr-only");

    const toggleBtn = screen.getByTestId("pixel-world-legend-toggle");
    expect(toggleBtn).toHaveAttribute("aria-expanded", "true");
    expect(toggleBtn).toHaveTextContent("图例 ▾");

    fireEvent.click(toggleBtn);
    expect(toggleBtn).toHaveAttribute("aria-expanded", "false");
    expect(toggleBtn).toHaveTextContent("图例 ▸");
    expect(blockerCount.closest(".pixel-world-canvas__legend-item")).toHaveClass("sr-only");

    setLocale("en");
    expect(toggleBtn).toHaveTextContent("Legend ▸");
    fireEvent.click(toggleBtn);
    expect(toggleBtn).toHaveTextContent("Legend ▾");
    view.unmount();
  });

  it("deduplicates tactical radar location/route footer counts and active-vs-selected agent rows in Focus Rail & Mission Map", () => {
    const [locale] = createSignal("zh");
    const sameSelectionState = () => buildSampleRenderState({
      selection: { kind: "agent", id: "agent-0" },
    });

    const view = render(() => (
      <div>
        <PixelWorldTacticalRadar
          locale={locale}
          focusMode={() => true}
          renderState={sameSelectionState}
          selection={() => sameSelectionState().selection}
          cameraState={() => ({ zoom: 1, panX: 0, panY: 0 })}
        />
        <PixelWorldFocusRail locale={locale} renderState={sameSelectionState} />
        <PixelWorldFocusMinimapCard
          locale={locale}
          renderState={sameSelectionState}
          cameraState={() => ({ zoom: 1, panX: 0, panY: 0 })}
        />
      </div>
    ));

    const radarMeta = view.container.querySelector(".pixel-world-tactical-radar__meta");
    expect(radarMeta).toBeTruthy();
    expect(within(radarMeta).getByText("2 地点")).toHaveClass("sr-only");
    expect(within(radarMeta).getByText("1 路线")).toHaveClass("sr-only");
    expect(within(radarMeta).getByText("2 行动体")).not.toHaveClass("sr-only");
    expect(within(radarMeta).getByText("1 矿脉")).not.toHaveClass("sr-only");

    const railItems = Array.from(view.container.querySelectorAll(".pixel-world-focus-rail__item"));
    const selectedRailItem = railItems.find((node) => node.textContent?.includes("选中"));
    expect(selectedRailItem).toBeTruthy();
    expect(selectedRailItem).toHaveClass("sr-only");

    const minimapTarget = view.container.querySelector(".pixel-world-focus-minimap__node--target");
    const minimapAgent = view.container.querySelector(".pixel-world-focus-minimap__node--agent");
    const minimapSelected = view.container.querySelector(".pixel-world-focus-minimap__node--selected");
    expect(minimapTarget).toHaveClass("sr-only");
    expect(minimapAgent).toHaveClass("sr-only");
    expect(minimapSelected).toHaveClass("sr-only");
    view.unmount();

    const distinctSelectionState = () => buildSampleRenderState({
      selection: { kind: "location", id: "loc-east" },
    });
    const distinctView = render(() => (
      <div>
        <PixelWorldFocusRail locale={locale} renderState={distinctSelectionState} />
        <PixelWorldFocusMinimapCard
          locale={locale}
          renderState={distinctSelectionState}
          cameraState={() => ({ zoom: 1, panX: 0, panY: 0 })}
        />
      </div>
    ));
    const distinctSelectedRail = Array.from(
      distinctView.container.querySelectorAll(".pixel-world-focus-rail__item"),
    ).find((node) => node.textContent?.includes("选中"));
    expect(distinctSelectedRail).not.toHaveClass("sr-only");
    expect(
      distinctView.container.querySelector(".pixel-world-focus-minimap__node--selected"),
    ).not.toHaveClass("sr-only");
    distinctView.unmount();
  });

  it("places chat composer on Screen 1, syncs commercial_surface blocker label, and folds callsign editor in Cinematic Command drawer", () => {
    const prevSnapshot = core.state.snapshot;
    const prevSelected = { ...core.state.selected };
    const prevAuth = { ...core.state.auth };
    try {
      core.state.snapshot = {
        ...core.state.snapshot,
        player_gameplay: {
          agent_service_record: {
            agent_id: "agent-0",
            completed_dispatches: 2,
            visible_custom_callsign: "铁甲-01",
          },
        },
        model: {
          ...(core.state.snapshot?.model || {}),
          agents: {
            "agent-0": {
              id: "agent-0",
              name: "旗舰巡检官 0 号",
              location_id: "loc-hub",
              pos: { x_cm: 4720000, y_cm: 2220000 },
              power: 68,
              inventory: { power: 68, repair_kit: 6 },
            },
          },
          locations: {
            "loc-hub": {
              id: "loc-hub",
              name: "北极中央精炼城",
              pos: { x_cm: 4720000, y_cm: 2220000 },
            },
          },
        },
      };
      core.state.selected = { kind: "agent", id: "agent-0" };
      core.state.auth = {
        ...core.state.auth,
        available: true,
        playerId: "player-r38",
        boundAgentId: "agent-0",
        registrationStatus: "registered",
        runtimeStatus: "registered",
      };

      const rs = () => buildSampleRenderState();
      const view = render(() => (
        <div id="viewer-focus-command-drawer">
          <PixelWorldFocusCommandSurface locale={() => "zh"} renderState={rs} />
        </div>
      ));

      const blockerChip = view.container.querySelector(".pixel-world-focus-command-chip--blocker");
      expect(blockerChip).toHaveAttribute("data-blocker-present", "true");
      expect(blockerChip).toHaveTextContent("东脊风暴与限流");

      const spatialChip = screen.getByTestId("focus-command-spatial-chip");
      expect(spatialChip).toHaveClass("sr-only");
      expect(spatialChip).toHaveTextContent("北极中央精炼城");

      const callsignDisclosure = screen.getByTestId("focus-callsign-disclosure");
      expect(callsignDisclosure.open).toBe(false);

      const chatCard = view.container.querySelector(".focus-command-chat-card");
      const loadoutCard = view.container.querySelector("[data-testid='agent-tactical-loadout-card']");
      expect(chatCard).toBeTruthy();
      if (loadoutCard) {
        const positionMask = chatCard.compareDocumentPosition(loadoutCard);
        expect(Boolean(positionMask & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
      }
      view.unmount();
    } finally {
      core.state.snapshot = prevSnapshot;
      core.state.selected = prevSelected;
      core.state.auth = prevAuth;
    }
  });

  it("enforces CSS rules for single-line closed feed capsule, decision collapse, Cinematic duplicate button suppression, and Normal View locked-coord suppression", () => {
    const panelsCss = readFileSync(
      resolve(process.cwd(), "viewer_terminal_shell_panels.css"),
      "utf8",
    );
    const bridgeJs = readFileSync(
      resolve(process.cwd(), "software_safe_src/pixel_world_bevy_bridge.js"),
      "utf8",
    );
    const appJsx = readFileSync(
      resolve(process.cwd(), "software_safe_src/viewer_app.jsx"),
      "utf8",
    );

    expect(panelsCss).toContain('[data-viewer-shell="player-fullscreen"] [data-viewer-overlay="feed"]:not([open])');
    expect(panelsCss).toContain('#viewer-decision-area[data-decision-collapsed="true"]');
    expect(panelsCss).toMatch(/\.pixel-world-decision-collapse-btn\s*\{[^}]*pointer-events:\s*auto/);
    expect(panelsCss).toContain('[data-viewer-overlay="world-hud"].pixel-world-host--focus:has(#viewer-focus-command-drawer[open]) .pixel-world-canvas__selection .pixel-world-canvas__selection-action { display: none; }');
    expect(panelsCss).toContain('.pixel-world-host--focus:has(#viewer-focus-command-drawer[open])[data-viewer-overlay="world-hud"] .pixel-world-canvas__selection');
    expect(bridgeJs).toContain("!isFocusViewActive && Boolean(renderState?.selection) && !pointerPoint && !hoverSelection");
    expect(appJsx).toContain('data-testid="gameplay-current-goal-disclosure"');
  });
});
