import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import {
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
  syncGameplayBeaconsCrisesCallsign,
} from "./pixel_world_beacons_crises.js";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import { PixelWorldCanvasRenderer } from "./pixel_world_host.jsx";
import {
  PixelWorldRadarSvg,
  PixelWorldTacticalRadar,
} from "./pixel_world_radar_minimap.jsx";
import {
  computeRadarViewportFovLabel,
  computeUnifiedActiveAlertCount,
  filterNonRedundantVisualHotspots,
  formatNonRedundantCinemaSlateLabel,
  isSelectionStaleAgainstWorld,
  isTerminalSiteBeacon,
  isTerminalSpatialCrisis,
} from "./pixel_world_redundancy_hygiene.js";
import { PixelWorldCanvasLegend } from "./pixel_world_visual_clarity.jsx";

describe("Round 34: De-Redundancy & Anti-Staleness Hygiene across Normal View, Cinematic View, Canvas2D & Radar", () => {
  beforeEach(() => {
    syncGameplayBeaconsCrisesCallsign({ siteBeacons: [], spatialCrises: [] });
  });

  afterEach(() => {
    cleanup();
    document.body.classList.remove("pixel-world-focus-active", "pixel-world-focus-maximized");
    syncGameplayBeaconsCrisesCallsign({ siteBeacons: [], spatialCrises: [] });
    core.clearSelection?.();
  });

  it("purges expired/depleted site_beacons and resolved spatial_crises from live overlays and entityCollections", () => {
    expect(isTerminalSiteBeacon({ id: "b1", status: "expired", remaining_ttl_ticks: 10 })).toBe(true);
    expect(isTerminalSiteBeacon({ id: "b2", status: "active", remaining_ttl_ticks: 0 })).toBe(true);
    expect(isTerminalSiteBeacon({ id: "b3", status: "active", remaining_qty: 0 })).toBe(true);
    expect(isTerminalSiteBeacon({ id: "b4", status: "active", remaining_ttl_ticks: 12, remaining_qty: 8 })).toBe(false);

    expect(isTerminalSpatialCrisis({ id: "c1", phase: "resolved" })).toBe(true);
    expect(isTerminalSpatialCrisis({ id: "c2", status: "closed" })).toBe(true);
    expect(isTerminalSpatialCrisis({ id: "c3", phase: "active" })).toBe(false);

    const rs = {
      site_beacons: [
        { id: "bcn-live", side: "buy", material_kind: "alloy_plate", remaining_qty: 12, remaining_ttl_ticks: 9, pos: { x_cm: 5_200_000, y_cm: 2_600_000, z_cm: 0 } },
        { id: "bcn-dead-ttl", side: "sell", material_kind: "water_ice", remaining_qty: 4, remaining_ttl_ticks: 0, pos: { x_cm: 3_400_000, y_cm: 2_400_000, z_cm: 0 } },
        { id: "bcn-dead-status", status: "expired", side: "buy", material_kind: "iron_ingot", remaining_qty: 6, pos: { x_cm: 2_200_000, y_cm: 1_900_000, z_cm: 0 } },
      ],
      spatial_crises: [
        { id: "crs-live", kind: "solar_storm", phase: "active", pos: { x_cm: 7_400_000, y_cm: 2_100_000, z_cm: 0 } },
        { id: "crs-old", kind: "dust_squall", phase: "resolved", pos: { x_cm: 2_900_000, y_cm: 2_700_000, z_cm: 0 } },
      ],
    };

    expect(resolveEffectiveSiteBeacons(rs).map((b) => b.id)).toEqual(["bcn-live"]);
    expect(resolveEffectiveSpatialCrises(rs).map((c) => c.id)).toEqual(["crs-live"]);

    core.state.snapshot = {
      model: { locations: {}, agents: {} },
      player_gameplay: {
        readable_site_beacons: rs.site_beacons,
        visible_spatial_crises: rs.spatial_crises,
      },
    };
    expect(core.entityCollections().siteBeacons.map((b) => b.id)).toEqual(["bcn-live"]);
    expect(core.entityCollections().spatialCrises.map((c) => c.id)).toEqual(["crs-live"]);
  });

  it("deduplicates co-located legacy visual_hotspots against authoritative spatial_crises & site_beacons while keeping standalone hotspots intact", () => {
    const standaloneOnly = {
      visual_hotspots: [
        { id: "hs-standalone", kind: "blocker", label: "Standalone Alert", pos: { x_cm: 4_000_000, y_cm: 2_000_000, z_cm: 0 } },
      ],
      spatial_crises: [],
      site_beacons: [],
    };
    expect(filterNonRedundantVisualHotspots(standaloneOnly).map((h) => h.id)).toEqual(["hs-standalone"]);
    expect(computeUnifiedActiveAlertCount(standaloneOnly)).toBe(1);

    const mixedScene = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [{ id: "loc-1", name: "East Basin", pos: { x_cm: 6_250_000, y_cm: 2_200_000, z_cm: 0 } }],
      agents: [{ id: "agent-0", name: "Vanguard 0", pos: { x_cm: 4_200_000, y_cm: 2_280_000, z_cm: 0 } }],
      visual_hotspots: [
        { id: "hs-dup-crisis", kind: "blocker", label: "Duplicate Storm Echo", pos: { x_cm: 5_740_000, y_cm: 2_330_000, z_cm: 0 } },
        { id: "hs-dup-beacon", kind: "goal", label: "Duplicate Beacon Echo", pos: { x_cm: 5_300_000, y_cm: 2_640_000, z_cm: 0 } },
        { id: "hs-far-blocker", kind: "blocker", label: "Far West Fault", pos: { x_cm: 1_500_000, y_cm: 1_400_000, z_cm: 0 } },
      ],
      spatial_crises: [
        { id: "crisis-east", kind: "radiation_storm", phase: "active", label: "East Basin Thermal Storm", pos: { x_cm: 5_720_000, y_cm: 2_310_000, z_cm: 0 } },
      ],
      site_beacons: [
        { id: "bcn-alloy", side: "buy", material_kind: "alloy_plate", remaining_qty: 16, remaining_ttl_ticks: 12, pos: { x_cm: 5_280_000, y_cm: 2_620_000, z_cm: 0 } },
      ],
    };

    expect(filterNonRedundantVisualHotspots(mixedScene).map((h) => h.id)).toEqual(["hs-far-blocker"]);
    expect(computeUnifiedActiveAlertCount(mixedScene)).toBe(2);

    const radarView = render(() => (
      <PixelWorldRadarSvg
        locale={() => "en"}
        renderState={() => mixedScene}
        cameraState={() => ({ zoom: 1.4, pan_x_px: 0, pan_y_px: 0 })}
      />
    ));
    expect(radarView.container.querySelector('[data-radar-hotspot="hs-dup-crisis"]')).toBeNull();
    expect(radarView.container.querySelector('[data-radar-hotspot="hs-dup-beacon"]')).toBeNull();
    expect(radarView.container.querySelector('[data-radar-hotspot="hs-far-blocker"]')).not.toBeNull();
    expect(screen.getByTestId("radar-viewport-fov-label")).toHaveTextContent("FOV 71 km");

    const legendView = render(() => <PixelWorldCanvasLegend locale={() => "zh"} renderState={() => mixedScene} />);
    expect(legendView.getByTestId("legend-count-goal")).toHaveTextContent("0");
    expect(legendView.getByTestId("legend-count-blocker")).toHaveTextContent("2");
  });

  it("replaces duplicate zoom/stage readouts in Radar FOV, Normal View Radar footer, and Bilingual Cinema Slate", () => {
    const bounds = { width_cm: 10_000_000, depth_cm: 5_000_000 };
    expect(computeRadarViewportFovLabel({ zoom: 1.4 }, bounds, false)).toBe("FOV 71 km");
    expect(computeRadarViewportFovLabel({ zoom: 2.49 }, bounds, true)).toBe("视域 40 km");

    const rs = {
      world_bounds: bounds,
      locations: [{ id: "loc-0", name: "曙光开拓前哨", pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 } }],
      agents: [{ id: "agent-0", name: "开拓者 0 号", pos: { x_cm: 5_460_000, y_cm: 1_880_000, z_cm: 0 } }],
      links: [],
      fragment_terrain: [{ id: "frag-2", dominant_compound: "water_ice", pos: { x_cm: 5_600_000, y_cm: 2_620_000, z_cm: 0 } }],
      spatial_crises: [],
      site_beacons: [],
    };

    const slateZh = formatNonRedundantCinemaSlateLabel(
      rs,
      false,
      true,
      { kind: "agent", id: "agent-0", entity: rs.agents[0] },
      { kind: "fragment", id: "frag-2" },
    );
    expect(slateZh).toBe("● 电影画幅 · 开拓者 0 号 → 水冰富矿");
    expect(slateZh).not.toContain("开拓初期");

    const slateEn = formatNonRedundantCinemaSlateLabel(
      { ...rs, agents: [{ id: "agent-0", name: "Pioneer Rover 0" }] },
      true,
      false,
      { kind: "agent", id: "agent-0", entity: { id: "agent-0", name: "Pioneer Rover 0" } },
      { kind: "fragment", id: "frag-2" },
    );
    expect(slateEn).toBe("● PURE THEATER · Pioneer Rover 0 → Water Ice Vein");
    expect(slateEn).not.toContain("PIONEER");

    const normalRadar = render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh"}
        focusMode={() => false}
        renderState={() => rs}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
      />
    ));
    const visibleMetaSpans = Array.from(normalRadar.container.querySelectorAll(".pixel-world-tactical-radar__meta > span:not(.sr-only)")).map((el) => el.textContent);
    expect(visibleMetaSpans.some((t) => t?.includes("1 矿脉"))).toBe(true);
    expect(visibleMetaSpans.some((t) => t?.includes("1 地点"))).toBe(false);
    expect(visibleMetaSpans.some((t) => t?.includes("1 行动体"))).toBe(false);
  });

  it("exposes 1-click × Clear Selection button, Escape dismissal, stale-selection pruning, and clean Focus Command Drawer role badges", async () => {
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      locations: [{ id: "loc-0", name: "曙光开拓前哨", marker_role: "primary_hub", pos: { x_cm: 4_800_000, y_cm: 2_200_000, z_cm: 0 }, resources: { electricity: 36 } }],
      agents: [{ id: "agent-0", name: "开拓者 0 号", location_id: "loc-0", pos: { x_cm: 5_460_000, y_cm: 1_880_000, z_cm: 0 } }],
      module_visual_entities: [],
      site_beacons: [],
      spatial_crises: [],
      selection: { kind: "location", id: "loc-0" },
    };

    expect(isSelectionStaleAgainstWorld({ kind: "location", id: "loc-0" }, rs)).toBe(false);
    expect(isSelectionStaleAgainstWorld({ kind: "site_beacon", id: "bcn-expired" }, rs)).toBe(true);

    const onClearSelection = vi.fn();
    render(() => (
      <PixelWorldCanvasRenderer
        locale={() => "zh"}
        rendererStatus={() => "ready"}
        rendererProjection={() => true}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
        renderState={() => rs}
        selection={() => rs.selection}
        onSelect={vi.fn()}
        onHover={vi.fn()}
        onClearSelection={onClearSelection}
      />
    ));

    const clearBtn = screen.getByTestId("pixel-world-selection-clear");
    expect(clearBtn).toHaveTextContent("×");
    fireEvent.click(clearBtn);
    expect(onClearSelection).toHaveBeenCalledTimes(1);

    core.state.uiLocale = "zh";
    core.state.snapshot = {
      model: {
        locations: { "loc-0": rs.locations[0] },
        agents: { "agent-0": rs.agents[0] },
      },
      player_gameplay: {
        micro_depot_facilities: [
          { facility_id: "dep-0", location_id: "loc-0", status: "active", service_radius_cm: 860_000, throughput_remaining_units: 15, throughput_limit_units_per_epoch: 16, upkeep_paid: true },
        ],
      },
    };
    core.applySelection({ kind: "location", id: "loc-0" });

    const drawerView = render(() => (
      <PixelWorldFocusCommandSurface
        locale={() => "zh"}
        selection={() => ({ kind: "location", id: "loc-0" })}
        renderState={() => rs}
      />
    ));
    await waitFor(() => expect(drawerView.getByTestId("focus-command-location-surface")).toBeTruthy());
    const locSurface = drawerView.getByTestId("focus-command-location-surface");
    expect(locSurface).toHaveTextContent("曙光开拓前哨");
    expect(locSurface).toHaveTextContent("核心枢纽");
    expect(locSurface).not.toHaveTextContent("loc-0");
    expect(locSurface).toHaveTextContent("8.6 km");
  });
});
