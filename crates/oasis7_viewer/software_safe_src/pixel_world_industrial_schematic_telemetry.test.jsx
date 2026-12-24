import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { resolveDeconflictedPillSlot } from "./pixel_world_bilingual_labels.js";
import {
  computeRoverTelemetryMetrics,
  drawIndustrialExtractionAndPowerFlows,
  drawRoverOnboardMicroTelemetry,
} from "./pixel_world_industrial_telemetry.js";
import {
  classifyResourceCategory,
  formatHumanizedModuleDomain,
} from "./command_schematic_telemetry.jsx";
import {
  AgentTacticalLoadoutCard,
  FacilityTacticalCard,
  FocusLocationTacticalCard,
} from "./viewer_command_tactical_cards.jsx";

function createRecordingContext() {
  const rects = [];
  const arcs = [];
  return {
    rects,
    arcs,
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    fillRect(x, y, w, h) {
      rects.push({ x, y, w, h, fillStyle: this.fillStyle });
    },
    strokeRect() {},
    beginPath() {},
    closePath() {},
    moveTo() {},
    lineTo() {},
    arc(x, y, r, s, e, ccw) {
      arcs.push({ x, y, r, s, e, ccw });
    },
    fill() {},
    stroke() {},
    createRadialGradient() {
      return { addColorStop() {} };
    },
  };
}

describe("Round 25 industrial flow telemetry, rover micro-gauges, SVG schematics, and bilingual parity", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("renders mineral extraction particles, facility power pulses, and active smelter ember plumes on Canvas2D", () => {
    const ctx = createRecordingContext();
    const renderState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 6_000_000 },
      locations: [
        { id: "loc-0", pos: { x_cm: 2_500_000, y_cm: 2_000_000, z_cm: 0 } },
      ],
      fragment_terrain: [
        {
          id: "frag-fe",
          location_id: "loc-0",
          dominant_compound: "iron_nickel_alloy",
          pos: { x_cm: 1_500_000, y_cm: 1_400_000, z_cm: 0 },
        },
      ],
      module_visual_entities: [
        {
          id: "smelter-1",
          kind: "factory",
          factory_kind: "factory.smelter.mk1",
          active_smelter_hearth: true,
          location_id: "loc-0",
          pos: { x_cm: 3_600_000, y_cm: 1_500_000, z_cm: 0 },
        },
        {
          id: "power-1",
          kind: "radiation_power",
          module_id: "runtime_power",
          location_id: "loc-0",
          pos: { x_cm: 2_600_000, y_cm: 3_300_000, z_cm: 0 },
        },
      ],
    };

    const stats = drawIndustrialExtractionAndPowerFlows(ctx, renderState, 960, 540, { zoom: 1, pan_x_px: 0, pan_y_px: 0 }, 900);
    expect(stats).toEqual({ mineralStreams: 1, facilityPulses: 2, smelterPlumes: 1 });
    expect(ctx.rects.length).toBeGreaterThanOrEqual(11);
    expect(ctx.arcs.length).toBeGreaterThanOrEqual(1);
  });

  it("computes rover battery/cargo micro-telemetry and draws forward LiDAR scan fan + dual chassis bar", () => {
    const nominal = computeRoverTelemetryMetrics({
      id: "agent-0",
      resources: { electricity: 42, repair_kit: 4, iron_ingot: 12, rare_earth_oxide: 6 },
    });
    expect(nominal.elec).toBe(42);
    expect(nominal.lowPower).toBe(false);
    expect(nominal.cargoUnits).toBe(22);
    expect(nominal.cargoTicks).toBe(3);

    const low = computeRoverTelemetryMetrics({
      id: "agent-2",
      resources: { electricity: 9, rare_earth_oxide: 30 },
    });
    expect(low.lowPower).toBe(true);
    expect(low.cargoTicks).toBe(4);

    const ctx = createRecordingContext();
    const renderState = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 6_000_000 },
      locations: [{ id: "loc-0", pos: { x_cm: 2_000_000, y_cm: 2_000_000, z_cm: 0 } }],
    };
    const drawn = drawRoverOnboardMicroTelemetry(
      ctx,
      { id: "agent-0", location_id: "loc-0", resources: { electricity: 42, iron_ingot: 18 } },
      { x: 420, y: 260 },
      "command",
      renderState,
      960,
      540,
      { zoom: 1, pan_x_px: 0, pan_y_px: 0 },
      true,
    );
    expect(drawn?.cargoTicks).toBe(3);
    expect(ctx.arcs.length).toBe(2);
    expect(ctx.rects.some((r) => r.fillStyle === "#38bdf8")).toBe(true);
  });

  it("de-conflicts dense right-drawer-seam pill clusters using leftward escape slots", () => {
    const rightSafeLimit = 958;
    const placed = [
      { left: 790, top: 210, right: 956, bottom: 230 },
      { left: 790, top: 231, right: 956, bottom: 251 },
      { left: 790, top: 189, right: 956, bottom: 209 },
      { left: 790, top: 252, right: 956, bottom: 272 },
      { left: 790, top: 168, right: 956, bottom: 188 },
    ];
    const slot = resolveDeconflictedPillSlot(880, 210, 86, 19, placed, 1440, 900, rightSafeLimit);
    const overlapsExisting = placed.slice(0, -1).some(
      (p) => slot.rect.left < p.right && slot.rect.right > p.left && slot.rect.top < p.bottom && slot.rect.bottom > p.top,
    );
    expect(overlapsExisting).toBe(false);
  });

  it("renders interactive SVG schematics, rover cockpit power meter, and English unpaid/module parity without snake_case leaks", () => {
    expect(formatHumanizedModuleDomain("runtime_power", false)).toBe("Power Grid");
    expect(formatHumanizedModuleDomain("runtime_factory", true)).toBe("冶炼制造系统");
    expect(classifyResourceCategory("electricity").category).toBe("energy");
    expect(classifyResourceCategory("repair_kit").category).toBe("maintenance");
    expect(classifyResourceCategory("rare_earth_oxide").category).toBe("rare");

    const prevSnapshot = core.state.snapshot;
    const prevAuth = core.state.auth;
    const selectedTargets = [];
    vi.spyOn(core, "isAgentVisibleToCurrentSession").mockReturnValue(true);
    vi.spyOn(core, "applySelection").mockImplementation((t) => selectedTargets.push(t));

    try {
      core.state.auth = { ...prevAuth, boundAgentId: "agent-0" };
      core.state.snapshot = {
        model: {
          agents: {
            "agent-0": {
              id: "agent-0",
              name: "Relay Inspector 0",
              location_id: "loc-0",
              pos: { x_cm: 3_520_000, y_cm: 1_580_000, z_cm: 0 },
              resources: { electricity: 11, repair_kit: 4, iron_ingot: 12, rare_earth_oxide: 6 },
            },
          },
          locations: {
            "loc-0": {
              id: "loc-0",
              name: "North Refinery Depot",
              pos: { x_cm: 2_550_000, y_cm: 1_850_000, z_cm: 0 },
              profile: { radius_cm: 850_000 },
              resources: { iron_ingot: 48, water_ice: 32 },
            },
            "loc-2": {
              id: "loc-2",
              name: "East Ridge Outpost",
              pos: { x_cm: 7_420_000, y_cm: 2_380_000, z_cm: 0 },
              profile: { radius_cm: 650_000 },
              resources: { rare_earth_oxide: 18 },
            },
          },
          module_visual_entities: {
            "mod-power-3": {
              id: "mod-power-3",
              entity_id: "mod-power-3",
              module_id: "runtime_power",
              kind: "radiation_power",
              label: "East Ridge Power Array",
              location_id: "loc-2",
              pos: { x_cm: 6_420_000, y_cm: 1_320_000, z_cm: 0 },
            },
          },
        },
        player_gameplay: {
          micro_depot_facilities: [
            {
              facility_id: "depot-north",
              location_id: "loc-0",
              status: "active",
              throughput_remaining_units: 13,
              throughput_limit_units_per_epoch: 16,
              upkeep_paid: true,
            },
            {
              facility_id: "depot-east",
              location_id: "loc-2",
              status: "degraded",
              throughput_remaining_units: 3,
              throughput_limit_units_per_epoch: 16,
              upkeep_paid: false,
            },
          ],
        },
      };

      const [locale] = createSignal("en");
      const view = render(() => (
        <div>
          <AgentTacticalLoadoutCard agentId={() => "agent-0"} locale={locale} />
          <FacilityTacticalCard
            module={() => core.state.snapshot?.model?.module_visual_entities?.["mod-power-3"]}
            locale={locale}
            renderState={() => ({
              fragment_terrain: [
                {
                  id: "frag-re",
                  dominant_compound: "rare_earth_oxide",
                  pos: { x_cm: 7_550_000, y_cm: 720_000, z_cm: 0 },
                },
              ],
            })}
          />
          <FocusLocationTacticalCard
            locationObj={() => core.state.snapshot?.model?.locations?.["loc-2"]}
            locale={locale}
          />
        </div>
      ));

      const cockpit = view.getByTestId("rover-cockpit-telemetry");
      expect(cockpit.textContent).toContain("Command Rover");
      expect(cockpit.textContent).toContain("33 u · 4 stacks");
      const powerMeter = view.getByTestId("rover-power-meter");
      expect(powerMeter.getAttribute("data-low-power")).toBe("true");
      expect(powerMeter.textContent).toContain("Power 11");

      const facCard = view.getByTestId("command-facility-tactical-card");
      expect(facCard.textContent).toContain("Radiation Power · Power Grid");
      expect(facCard.textContent).not.toContain("runtime_power");
      expect(facCard.textContent).toContain("Vein: Rare-Earth ·");
      expect(facCard.textContent).not.toContain("Vein: Rare-earth vein");
      expect(facCard.textContent).toContain("Degraded 3/16 (19%) · unpaid");
      expect(within(facCard).getByTestId("facility-conduit-mini-diagram")).toBeTruthy();

      fireEvent.click(within(facCard).getByTestId("schematic-facility-hub-loc-2"));
      expect(selectedTargets.at(-1)).toEqual({ kind: "location", id: "loc-2" });

      const locCard = view.getByTestId("focus-location-tactical-card");
      expect(locCard.textContent).toContain("Degraded · 3/16 (19%) · unpaid");
      const schematic = within(locCard).getByTestId("station-schematic-mini-diagram");
      fireEvent.click(within(schematic).getByTestId("schematic-node-facility-mod-power-3"));
      expect(selectedTargets.at(-1)).toEqual({ kind: "module_visual", id: "mod-power-3" });
      fireEvent.click(within(schematic).getByTestId("schematic-node-hub-loc-0"));
      expect(selectedTargets.at(-1)).toEqual({ kind: "location", id: "loc-0" });
    } finally {
      cleanup();
      core.state.snapshot = prevSnapshot;
      core.state.auth = prevAuth;
    }
  });
});
