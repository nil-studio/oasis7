import { fireEvent, render } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import {
  describeSubsurfaceHoverBadge,
  drawRoverFieldTelemetry,
  drawSubsurfaceStrataOverlay,
  resolveLocationSubsurfaceState,
  syncSubsurfaceStrataOverlay,
} from "./pixel_world_subsurface_strata.js";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";
import { PixelWorldRadarSvg, formatPixelWorldHoverLabel } from "./pixel_world_radar_minimap.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";

function makeCanvasRecorder() {
  const ops = [];
  const ctx = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    font: "",
    textAlign: "left",
    textBaseline: "middle",
    save: () => ops.push(["save"]),
    restore: () => ops.push(["restore"]),
    setLineDash: (d) => ops.push(["dash", d]),
    beginPath: () => ops.push(["beginPath"]),
    closePath: () => ops.push(["closePath"]),
    moveTo: (x, y) => ops.push(["moveTo", Math.round(x), Math.round(y)]),
    lineTo: (x, y) => ops.push(["lineTo", Math.round(x), Math.round(y)]),
    arc: (x, y, r) => ops.push(["arc", Math.round(x), Math.round(y), Math.round(r)]),
    fill: () => ops.push(["fill", ctx.fillStyle]),
    stroke: () => ops.push(["stroke", ctx.strokeStyle]),
    fillRect: (x, y, w, h) => ops.push(["fillRect", Math.round(x), Math.round(y), Math.round(w), Math.round(h), ctx.fillStyle]),
    strokeRect: (x, y, w, h) => ops.push(["strokeRect", Math.round(x), Math.round(y), Math.round(w), Math.round(h)]),
    createRadialGradient: () => ({ addColorStop: () => {} }),
    measureText: (t) => ({ width: String(t).length * 7 }),
  };
  return { ctx, ops };
}

describe("Round 20 subsurface crystalline geode chambers, neutral seismic scan rings, rover field wakes & survey dispatch parity", () => {
  it("renders crystalline geode chambers for revealed pockets, neutral seismic scan rings with zero oracle leakage for masked sites, and rover wakes", () => {
    syncSubsurfaceStrataOverlay({
      reveals: [{ siteId: "loc-geode", rewardTier: "rich_ore_pocket" }],
      maskedSiteIds: ["loc-masked"],
    });

    const revealedState = resolveLocationSubsurfaceState({ id: "loc-geode" }, {});
    expect(revealedState).toEqual({ mode: "revealed", tier: "rich_ore_pocket" });
    expect(describeSubsurfaceHoverBadge(revealedState, true)?.chip).toBe("⬡ 富矿袋已揭晓");

    const maskedState = resolveLocationSubsurfaceState({ id: "loc-masked" }, {});
    expect(maskedState).toEqual({ mode: "masked", tier: null });
    const maskedChipZh = describeSubsurfaceHoverBadge(maskedState, true)?.chip || "";
    expect(maskedChipZh).toBe("◎ 待勘探岩层");
    expect(maskedChipZh).not.toContain("富矿");
    expect(maskedChipZh).not.toContain("打捞");

    const pillLabels = [];
    const pillFn = (_c, text) => pillLabels.push(text);
    const recGeode = makeCanvasRecorder();
    drawSubsurfaceStrataOverlay(
      recGeode.ctx,
      { id: "loc-geode" },
      { x: 420, y: 310 },
      {},
      false,
      true,
      true,
      640,
      1440,
      pillFn,
    );
    expect(pillLabels).toContain("⬡ 富矿袋已揭晓");
    expect(recGeode.ops.some((op) => op[0] === "fillRect")).toBe(true);

    const recMasked = makeCanvasRecorder();
    drawSubsurfaceStrataOverlay(
      recMasked.ctx,
      { id: "loc-masked" },
      { x: 860, y: 280 },
      {},
      false,
      false,
      true,
      640,
      1440,
      pillFn,
    );
    expect(pillLabels).toContain("◎ 待勘探岩层");
    expect(recMasked.ops.some((op) => op[0] === "arc")).toBe(true);

    const recRover = makeCanvasRecorder();
    drawRoverFieldTelemetry(
      recRover.ctx,
      { id: "agent-2", location_id: "loc-masked" },
      { x: 780, y: 300 },
      2,
      "scout",
      { atDegradedDepot: false },
      {
        world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
        fragment_terrain: [{ id: "frag-re", pos: { x_cm: 8_200_000, y_cm: 1_500_000, z_cm: 0 } }],
      },
      1440,
      900,
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
      480,
    );
    expect(recRover.ops.some((op) => op[0] === "arc")).toBe(true);
    expect(recRover.ops.some((op) => op[0] === "fillRect")).toBe(true);
  });

  it("surfaces amethyst geode and neutral seismic markers on PixelWorldRadarSvg and formatPixelWorldHoverLabel", () => {
    syncSubsurfaceStrataOverlay({
      reveals: [{ siteId: "loc-0", rewardTier: "rich_ore_pocket" }],
      maskedSiteIds: ["loc-2"],
    });
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [
        { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000, z_cm: 0 }, subsurface_pocket_revealed: true },
        { id: "loc-2", name: "东脊采掘前哨", pos: { x_cm: 8_350_000, y_cm: 1_580_000, z_cm: 0 } },
      ],
      agents: [],
      links: [],
      micro_depot_facilities: [
        { id: "dep-0", location_id: "loc-0", throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
      ],
    };

    const hover0 = formatPixelWorldHoverLabel({ ...rs, microDepotFacilities: rs.micro_depot_facilities }, { kind: "location", id: "loc-0" }, "zh");
    expect(hover0?.statusChip).toContain("⬡ 富矿袋已揭晓");

    const hover2 = formatPixelWorldHoverLabel({ ...rs, microDepotFacilities: rs.micro_depot_facilities }, { kind: "location", id: "loc-2" }, "zh");
    expect(hover2?.statusChip).toBe("◎ 待勘探岩层");

    let latestRadarHover = null;
    const { container } = render(() => (
      <PixelWorldRadarSvg
        locale={() => "zh"}
        renderState={() => rs}
        selection={() => null}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
        onHoverNode={(info) => { latestRadarHover = info; }}
        testId="radar-r20"
      />
    ));

    const node0 = container.querySelector('[data-radar-target="location:loc-0"]');
    const node2 = container.querySelector('[data-radar-target="location:loc-2"]');
    expect(node0?.getAttribute("data-radar-subsurface")).toBe("revealed");
    expect(node2?.getAttribute("data-radar-subsurface")).toBe("masked");

    fireEvent.mouseOver(node2);
    expect(latestRadarHover?.badge).toBe("◎ 待勘探岩层");
    syncSubsurfaceStrataOverlay({ reveals: [], maskedSiteIds: [] });
  });

  it("renders SubsurfaceDiscoverySurface in both desktop and Cinematic Focus drawers and dispatches survey_subsurface_pocket", async () => {
    const sent = [];
    const mockCore = {
      state: {
        selectedId: "agent-0",
        snapshot: {
          model: {
            locations: {
              "loc-0": { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000, z_cm: 0 } },
              "loc-2": { id: "loc-2", name: "东脊采掘前哨", pos: { x_cm: 8_350_000, y_cm: 1_580_000, z_cm: 0 } },
            },
            agents: { "agent-0": { id: "agent-0", name: "中继巡检员 0 号" } },
            module_visual_entities: {
              "miner-east": { entity_id: "miner-east", factory_kind: "factory.miner.mk1", location_id: "loc-2" },
            },
          },
          player_gameplay: {
            subsurface_pocket_reveals: [
              {
                site_id: "loc-0",
                reward_tier: "rich_ore_pocket",
                delivered_to_container: [{ kind: "iron_ore", amount: 6 }],
                held_in_output_buffer: [{ kind: "rare_earth_oxide", amount: 2 }],
              },
            ],
            subsurface_site_masks: {
              "loc-2": { unrevealed_subsurface_layer: true },
            },
          },
        },
      },
      sendAgencyControl: vi.fn(async (...args) => {
        sent.push(args);
        return { ok: true };
      }),
      selectEntity: vi.fn(),
    };

    const { container, unmount } = render(() => (
      <SubsurfaceDiscoverySurface core={mockCore} agentId="agent-0" locale="zh-CN" />
    ));

    const card = container.querySelector("[data-subsurface-discovery-surface]");
    expect(card).toBeTruthy();
    expect(card.textContent).toContain("北极精炼微仓");
    expect(card.textContent).toContain("铁矿石 +6");
    expect(card.textContent).toContain("稀土氧化物 +2");
    expect(card.textContent).toContain("东脊采掘前哨");
    expect(card.textContent).toContain("◎ 待勘探深层岩层");

    const surveyBtn = card.querySelector('[data-subsurface-survey-btn="loc-2"]');
    expect(surveyBtn).toBeTruthy();
    fireEvent.click(surveyBtn);
    await new Promise((r) => setTimeout(r, 10));

    expect(sent.length).toBe(1);
    expect(sent[0][0]).toBe("agent-0");
    expect(sent[0][1]).toEqual({
      operation: "survey_subsurface_pocket",
      site_id: "loc-2",
      target_factory_id: "miner-east",
    });
    expect(card.querySelector('[data-subsurface-survey-receipt="loc-2"]')?.textContent).toContain("东脊采掘前哨");
    unmount();

    // Also verify Cinematic Focus drawer parity
    const prevSnapshot = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    try {
      core.state.auth = { ...core.state.auth, available: true, playerId: "p-1", boundAgentId: "agent-0" };
      core.state.snapshot = {
        ...mockCore.state.snapshot,
        model: {
          ...mockCore.state.snapshot.model,
          agent_player_bindings: { "agent-0": "p-1" },
        },
      };
      const focusRender = render(() => (
        <PixelWorldFocusCommandSurface
          locale={() => "zh"}
          renderState={() => ({
            locations: [{ id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3_100_000, y_cm: 1_850_000, z_cm: 0 } }],
            agents: [{ id: "agent-0", name: "中继巡检员 0 号", location_id: "loc-0" }],
            links: [],
            fragment_terrain: [],
            module_visual_entities: [],
            visual_hotspots: [],
          })}
          selection={() => ({ kind: "agent", id: "agent-0" })}
        />
      ));
      expect(focusRender.container.querySelector("[data-subsurface-discovery-surface]")).toBeTruthy();
      focusRender.unmount();
    } finally {
      core.state.snapshot = prevSnapshot;
      core.state.auth = prevAuth;
      syncSubsurfaceStrataOverlay({ reveals: [], maskedSiteIds: [] });
    }
  });
});
