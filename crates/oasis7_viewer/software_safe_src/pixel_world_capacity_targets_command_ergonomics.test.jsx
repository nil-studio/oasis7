// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { PixelWorldTacticalRadar } from "./pixel_world_radar_minimap.jsx";
import { formatLocalizedTargetResources, formatReadableCardResources } from "./viewer_targets_panel.jsx";
import { HEAVY_UI_TEST_TIMEOUT_MS } from "./pixel_world_host_test_support.jsx";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

function createSpyCanvas(canvas, rect = { left: 0, top: 0, width: 960, height: 540 }) {
  const calls = { fillText: [], arc: [], fillRect: [] };
  const ctx = {
    save: vi.fn(),
    restore: vi.fn(),
    setTransform: vi.fn(),
    clearRect: vi.fn(),
    fillRect: vi.fn((...args) => calls.fillRect.push(args)),
    strokeRect: vi.fn(),
    beginPath: vi.fn(),
    closePath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    stroke: vi.fn(),
    fill: vi.fn(),
    arc: vi.fn((...args) => calls.arc.push(args)),
    setLineDash: vi.fn(),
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

describe("Round 13 Pixel World depot capacity gauges, mineral tags, radar click-to-pan, and Targets/Command station hub", () => {
  it("renders micro-depot capacity gauges, mineral compound badges, degraded route alerts, and supports panToRatio", () => {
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
      world_bounds: { width_cm: 10000000, depth_cm: 5000000, height_cm: 1000000 },
      locations: [
        { id: "loc-0", name: "北极精炼微仓", pos: { x_cm: 3500000, y_cm: 1850000, z_cm: 0 } },
        { id: "loc-1", name: "南麓转运枢纽", pos: { x_cm: 6100000, y_cm: 2200000, z_cm: 0 } },
      ],
      agents: [],
      micro_depot_facilities: [
        { id: "d1", status: "active", service_radius_cm: 850000, throughput_remaining_units: 13, throughput_limit_units_per_epoch: 16, upkeep_paid: true, pos: { x_cm: 3500000, y_cm: 1850000, z_cm: 0 } },
        { id: "d2", status: "degraded", service_radius_cm: 650000, throughput_remaining_units: 3, throughput_limit_units_per_epoch: 16, upkeep_paid: false, pos: { x_cm: 6100000, y_cm: 2200000, z_cm: 0 } },
      ],
      fragment_terrain: [
        { id: "f1", dominant_compound: "iron_nickel_alloy", footprint_cm: 520000, pos: { x_cm: 2780000, y_cm: 1420000, z_cm: 0 } },
        { id: "f2", dominant_compound: "water_ice", footprint_cm: 440000, pos: { x_cm: 4250000, y_cm: 1180000, z_cm: 0 } },
      ],
      links: [
        {
          id: "r-deg",
          status: "degraded",
          from: { x_cm: 3500000, y_cm: 1850000, z_cm: 0 },
          to: { x_cm: 6100000, y_cm: 2200000, z_cm: 0 },
        },
      ],
    });

    const labels = calls.fillText.map((entry) => entry.text);
    expect(labels).toContain("储运 81%");
    expect(labels).toContain("⚠ 储运 19%·欠费");
    expect(labels).toContain("铁镍矿");
    expect(labels).toContain("水冰");
    expect(labels.some((text) => text.startsWith("⚠ 限流 ·"))).toBe(true);

    events.length = 0;
    bridge.panToRatio(0.25, 0.3);
    const camEv = events.find((ev) => ev.type === "camera_state_changed");
    expect(camEv?.camera.pan_x_px).toBe(230);
    expect(camEv?.camera.pan_y_px).toBe(100);
    bridge.unmount();
  });

  it("pans camera on PixelWorldTacticalRadar backdrop click without firing on node clicks", () => {
    const panned = [];
    const selected = [];
    render(() => (
      <PixelWorldTacticalRadar
        locale={() => "zh"}
        renderState={() => ({
          world_bounds: { width_cm: 10000000, depth_cm: 5000000 },
          locations: [{ id: "loc-0", pos: { x_cm: 5000000, y_cm: 2500000 } }],
          agents: [],
          links: [{ id: "r1", status: "degraded", from: { x_cm: 1000000, y_cm: 1000000 }, to: { x_cm: 5000000, y_cm: 2500000 } }],
        })}
        onPanToRatio={(rx, ry) => panned.push([rx, ry])}
        onSelect={(target) => selected.push(target)}
      />
    ));

    const svg = screen.getByTestId("tactical-radar-svg");
    svg.getBoundingClientRect = () => ({ left: 0, top: 0, width: 200, height: 106, right: 200, bottom: 106 });

    // Clicking a node stops propagation and only triggers onSelect
    const locNode = svg.querySelector('[data-radar-target="location:loc-0"]');
    fireEvent.click(locNode);
    expect(selected).toEqual([{ kind: "location", id: "loc-0" }]);
    expect(panned).toHaveLength(0);

    // Clicking SVG backdrop pans to normalized ratio
    fireEvent.click(svg, { clientX: 56, clientY: 32.5 });
    expect(panned).toHaveLength(1);
    expect(panned[0][0]).toBeCloseTo((56 - 12) / 176, 3);
    expect(panned[0][1]).toBeCloseTo((32.5 - 12) / 82, 3);
  });

  it("formats localized Chinese resources while preserving English fallback renderer and unwrapping runtime amounts containers", () => {
    const fallback = (res) => Object.entries(res || {}).map(([k, v]) => `${k}:${v}`).join(" · ") || "-";
    expect(formatLocalizedTargetResources({ electricity: 42, repair_kit: 4 }, "zh", fallback)).toBe("电力 ×42 · 维修组件 ×4");
    expect(formatLocalizedTargetResources({}, "zh", fallback)).toBe("暂无库存");
    expect(formatLocalizedTargetResources({ amounts: {} }, "zh", fallback)).toBe("暂无库存");
    expect(formatLocalizedTargetResources({ amounts: { electricity: 42, repair_kit: 4 } }, "zh", fallback)).toBe("电力 ×42 · 维修组件 ×4");
    expect(formatLocalizedTargetResources({ electricity: 42, repair_kit: 4 }, "en", fallback)).toBe("electricity:42 · repair_kit:4");
    expect(formatReadableCardResources({ amounts: {} }, "en", fallback)).toBe("No resources reported");
    expect(formatReadableCardResources({ amounts: { electricity: 42, repair_kit: 4 } }, "en", fallback)).toBe("Electricity ×42 · Repair Kit ×4");
  });

  it("upgrades Targets facilities tab/spatial pills and Command location station hub + inline agent switcher", async () => {
    vi.resetModules();
    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&hosted_bootstrap=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { mountViewerApp } = await import("./viewer_app.jsx");
    await core.initializeSoftwareSafeCore();
    const root = document.createElement("div");
    document.body.appendChild(root);
    const dispose = mountViewerApp(root);

    try {
      core.state.auth = {
        ...core.state.auth,
        available: true,
        playerId: "local-test-player-r13",
        publicKey: "oc:pk:r13-session",
        privateKey: "r13-private",
        source: "local_test_api_ephemeral",
        registrationStatus: "registered",
        runtimeStatus: "registered",
        boundAgentId: "agent-0",
      };
      core.injectSnapshot({
        time: 14,
        config: { space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } },
        model: {
          agents: {
            "agent-0": {
              id: "agent-0",
              name: "中继巡检员 0 号",
              location_id: "loc-0",
              pos: { x_cm: 4_150_000, y_cm: 1_620_000, z_cm: 0 },
              resources: { electricity: 42, repair_kit: 4 },
            },
            "agent-1": {
              id: "agent-1",
              name: "重装货运机 1 号",
              location_id: "loc-1",
              pos: { x_cm: 5_450_000, y_cm: 2_450_000, z_cm: 0 },
              resources: { alloy_plate: 18 },
            },
          },
          locations: {
            "loc-0": {
              id: "loc-0",
              name: "北极精炼微仓",
              pos: { x_cm: 3_500_000, y_cm: 1_850_000, z_cm: 0 },
              profile: { radius_cm: 45_000 },
              resources: { iron_ingot: 48, water_ice: 32 },
              active_smelter_hearth: true,
            },
            "loc-1": {
              id: "loc-1",
              name: "南麓转运枢纽",
              pos: { x_cm: 6_100_000, y_cm: 2_200_000, z_cm: 0 },
              profile: { radius_cm: 36_000 },
              resources: {},
            },
          },
          module_visual_entities: {
            "smelter-alpha": {
              entity_id: "smelter-alpha",
              module_id: "runtime_factory",
              kind: "factory",
              label: "电弧精炼炉 Mk1",
              anchor: { type: "absolute", data: { pos: { x_cm: 4_700_000, y_cm: 1_450_000, z_cm: 0 } } },
            },
          },
          agent_player_bindings: {
            "agent-0": "local-test-player-r13",
            "agent-1": "local-test-player-r13",
          },
          agent_player_public_key_bindings: {
            "agent-0": "oc:pk:r13-session",
            "agent-1": "oc:pk:r13-session",
          },
        },
        player_gameplay: {
          micro_depot_facilities: [
            {
              facility_id: "depot-north-01",
              status: "active",
              location_id: "loc-0",
              service_radius_cm: 850_000,
              throughput_remaining_units: 13,
              throughput_limit_units_per_epoch: 16,
              upkeep_paid: true,
            },
          ],
        },
      }, { returnState: false });

      const targetsPanel = document.getElementById("viewer-targets-panel");
      const detailsPanel = document.getElementById("viewer-details-panel");

      // Facilities tab & spatial coordinates + localized resources in Targets
      const facilityTab = within(targetsPanel).getByTestId("viewer-targets-tab-facility");
      expect(facilityTab).toHaveTextContent("设施 (1)");
      const agentCard = within(targetsPanel).getByTestId("viewer-playthrough-select-agent");
      expect(agentCard).toHaveTextContent("41.5 km, 16.2 km");
      expect(agentCard).toHaveTextContent("电力 ×42 · 维修组件 ×4");

      const locCard = within(targetsPanel).getByTestId("viewer-select-location-loc-0");
      expect(locCard).toHaveTextContent("35 km, 18.5 km");
      expect(locCard).toHaveTextContent("驻留 1 行动体");
      expect(locCard).toHaveTextContent("微仓储运 13/16");
      expect(locCard).toHaveTextContent("⌂ 热态炉口");

      // Click Location -> inspect Command Location Tactical Station Card + inline Agent Switcher
      fireEvent.click(locCard);
      const locHub = await waitFor(() => within(detailsPanel).getByTestId("command-location-tactical-card"));
      expect(locHub).toHaveTextContent("35 km, 18.5 km");
      expect(locHub).toHaveTextContent("运行中 · 周期吞吐 13/16 (81%)");
      expect(locHub).toHaveTextContent("精炼铁锭 ×48 · 水冰 ×32");
      expect(within(detailsPanel).getByTestId("details-command-agent-switcher")).toHaveTextContent("中继巡检员 0 号");

      // 1-click stationed agent handoff switches straight to commanding agent-0
      fireEvent.click(within(locHub).getByTestId("command-location-jump-agent-agent-0"));
      await waitFor(() => {
        expect(core.state.selectedKind).toBe("agent");
        expect(core.state.selectedId).toBe("agent-0");
      });

      // Click facility in Targets -> verify localized Chinese Module Details
      fireEvent.click(facilityTab);
      fireEvent.click(within(targetsPanel).getByTestId("viewer-select-module-smelter-alpha"));
      await waitFor(() => expect(detailsPanel.querySelector("[data-viewer-module-details='true']")).toBeTruthy());
      const modDetails = detailsPanel.querySelector("[data-viewer-module-details='true']");
      expect(modDetails).toHaveTextContent("所属模块 runtime_factory");
      expect(modDetails).toHaveTextContent("工业厂房 (factory)");
    } finally {
      dispose();
    }
  }, HEAVY_UI_TEST_TIMEOUT_MS);
});
