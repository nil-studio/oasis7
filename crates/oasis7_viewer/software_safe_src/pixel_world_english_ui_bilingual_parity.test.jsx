// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { HarvestUnpackHeader } from "./outcome_dispatch_surface.jsx";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  formatBilingualResourceToken,
  formatCallsignDisplay,
  formatEnglishCrisisKindLabel,
  formatEnglishFacilityKindLabel,
  formatEnglishMaterialLabel,
  humanizeStackSummaryForUi,
  measureVisualTextUnits,
  resolveDeconflictedPillSlot,
  truncateCanvasPillText,
} from "./pixel_world_bilingual_labels.js";
import { syncGameplayBeaconsCrisesCallsign } from "./pixel_world_beacons_crises.js";
import { HEAVY_UI_TEST_TIMEOUT_MS } from "./pixel_world_host_test_support.jsx";
import { formatLocalizedTargetResources } from "./viewer_targets_panel.jsx";

afterEach(() => {
  cleanup();
  syncGameplayBeaconsCrisesCallsign({ siteBeacons: [], spatialCrises: [] });
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("Round 23 English UI & Bilingual Parity", () => {
  it("preserves full English route, beacon, and wayfinder pills up to 44 visual units while keeping 22-CJK parity", () => {
    expect(truncateCanvasPillText("! Degraded · 19% · 30.2 km")).toBe("! Degraded · 19% · 30.2 km");
    expect(truncateCanvasPillText("◈ ASK Rare-Earth Oxide ×12")).toBe("◈ ASK Rare-Earth Oxide ×12");
    expect(truncateCanvasPillText("East Ridge M… · 47.4 km ▶")).toBe("East Ridge M… · 47.4 km ▶");
    expect(measureVisualTextUnits("南麓路基合金求购信标")).toBe(20);

    const longCjk = "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸子丑寅卯辰巳";
    const truncatedCjk = truncateCanvasPillText(longCjk, 44);
    expect(measureVisualTextUnits(truncatedCjk)).toBeLessThanOrEqual(45);
    expect(truncatedCjk.endsWith("…")).toBe(true);

    const longEn = "Ultra Extended Autonomous Subsurface Refinery Corridor Relay Station Alpha";
    const truncatedEn = truncateCanvasPillText(longEn, 44);
    expect(truncatedEn.length).toBeLessThanOrEqual(44);
    expect(truncatedEn.endsWith("…")).toBe(true);
  });

  it("de-conflicts stacked wide English Canvas2D pill bounding boxes with zero overlap", () => {
    const placed = [];
    const first = resolveDeconflictedPillSlot(620, 240, 176, 20, placed, 1440, 900, 980);
    const second = resolveDeconflictedPillSlot(622, 242, 182, 20, placed, 1440, 900, 980);
    const third = resolveDeconflictedPillSlot(618, 241, 168, 20, placed, 1440, 900, 980);
    const fourth = resolveDeconflictedPillSlot(621, 243, 174, 20, placed, 1440, 900, 980);

    const overlaps = (a, b) =>
      Math.min(a.right, b.right) > Math.max(a.left, b.left)
      && Math.min(a.bottom, b.bottom) > Math.max(a.top, b.top);

    expect(overlaps(first.rect, second.rect)).toBe(false);
    expect(overlaps(first.rect, third.rect)).toBe(false);
    expect(overlaps(second.rect, third.rect)).toBe(false);
    expect(overlaps(third.rect, fourth.rect)).toBe(false);
    expect(fourth.rect.right).toBeLessThanOrEqual(978);
  });

  it("formats callsigns, materials, crisis kinds, facilities, and stack summaries cleanly in English and Chinese", () => {
    expect(formatCallsignDisplay("North Anvil-01", false)).toBe('"North Anvil-01"');
    expect(formatCallsignDisplay("North Anvil-01", true)).toBe("「North Anvil-01」");
    expect(formatEnglishMaterialLabel("rare_earth_oxide")).toBe("Rare-Earth Oxide");
    expect(formatEnglishCrisisKindLabel("solar_storm")).toBe("Solar Storm");
    expect(formatEnglishFacilityKindLabel("radiation_power")).toBe("Radiation Power");
    expect(formatBilingualResourceToken("repair_kit", 4, false)).toBe("Repair Kit ×4");
    expect(formatBilingualResourceToken("repair_kit", 4, true)).toBe("维修组件 ×4");
    expect(humanizeStackSummaryForUi("iron_ingot +18 · rare_earth_oxide:6", false)).toBe(
      "Iron Ingot +18 · Rare-Earth Oxide ×6",
    );
    expect(
      formatLocalizedTargetResources(
        { electricity: 42, repair_kit: 4 },
        "en",
        () => "electricity:42 · repair_kit:4",
      ),
    ).toBe("electricity:42 · repair_kit:4");
  });

  it(
    "renders full English UI (locale=en) TargetsPanel Trade Beacons & Spatial Crises, Alerts triage, search filtering, and humanized Command Drawer Cargo & Subsurface chips",
    async () => {
      vi.resetModules();
      window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&hosted_bootstrap=0&locale=en");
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
          playerId: "local-test-player-r23",
          publicKey: "oc:pk:r23-session",
          privateKey: "r23-private",
          source: "local_test_api_ephemeral",
          registrationStatus: "registered",
          runtimeStatus: "registered",
          boundAgentId: "agent-0",
        };
        core.injectSnapshot({
          time: 19,
          config: { space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } },
          model: {
            agents: {
              "agent-0": {
                id: "agent-0",
                name: "Relay Inspector 0",
                location_id: "loc-0",
                pos: { x_cm: 3_880_000, y_cm: 1_620_000, z_cm: 0 },
                resources: { electricity: 42, repair_kit: 4, iron_ingot: 12 },
              },
            },
            locations: {
              "loc-0": {
                id: "loc-0",
                name: "North Refinery Depot",
                pos: { x_cm: 3_100_000, y_cm: 1_850_000, z_cm: 0 },
                subsurface_pocket_revealed: true,
              },
              "loc-1": {
                id: "loc-1",
                name: "South Transit Hub",
                pos: { x_cm: 6_100_000, y_cm: 2_220_000, z_cm: 0 },
              },
            },
            module_visual_entities: {
              "mod-power-1": {
                entity_id: "mod-power-1",
                module_id: "runtime_factory",
                kind: "radiation_power",
                label: "Radiation Power Array Mk1",
                location_id: "loc-1",
                pos: { x_cm: 6_840_000, y_cm: 1_440_000, z_cm: 0 },
              },
            },
            agent_player_bindings: { "agent-0": "local-test-player-r23" },
            agent_player_public_key_bindings: { "agent-0": "oc:pk:r23-session" },
          },
          player_gameplay: {
            micro_depot_facilities: [
              {
                facility_id: "depot-north-01",
                location_id: "loc-0",
                status: "active",
                throughput_remaining_units: 13,
                throughput_limit_units_per_epoch: 16,
                upkeep_paid: true,
              },
              {
                facility_id: "depot-south-02",
                location_id: "loc-1",
                status: "degraded",
                throughput_remaining_units: 3,
                throughput_limit_units_per_epoch: 16,
                upkeep_paid: false,
              },
            ],
            readable_site_beacons: [
              {
                beacon_id: "bcn-south-alloy-buy",
                site_id: "loc-1",
                location_id: "loc-1",
                is_micro_depot: true,
                side: "buy",
                material_kind: "alloy_plate",
                remaining_qty: 8,
                unit_price_electricity_or_oc: 3,
                settlement_currency: "electricity",
                remaining_ttl_ticks: 18,
                co_located_fulfillable: true,
                label: "South Hub Alloy Demand Beacon",
                pos: { x_cm: 6_680_000, y_cm: 2_620_000, z_cm: 0 },
              },
              {
                beacon_id: "bcn-north-rare-sell",
                site_id: "loc-0",
                location_id: "loc-0",
                is_micro_depot: true,
                side: "sell",
                material_kind: "rare_earth_oxide",
                remaining_qty: 12,
                unit_price_electricity_or_oc: 5,
                settlement_currency: "electricity",
                remaining_ttl_ticks: 24,
                co_located_fulfillable: false,
                label: "North Refinery Rare-Earth Surplus",
                pos: { x_cm: 2_380_000, y_cm: 1_880_000, z_cm: 0 },
              },
            ],
            visible_spatial_crises: [
              {
                crisis_id: "crisis-east-solar-01",
                kind: "solar_storm",
                phase: "forecast",
                severity: 3,
                remaining_lead_ticks: 3,
                expected_active_duration_ticks: 6,
                location_id: "loc-1",
                pos: { x_cm: 7_350_000, y_cm: 2_460_000, z_cm: 0 },
              },
            ],
            subsurface_pocket_reveals: [
              {
                site_id: "loc-0",
                reward_tier: "rich_ore_pocket",
                delivered_to_container: [
                  { kind: "rare_earth_oxide", amount: 8 },
                  { kind: "sulfide_ore", amount: 6 },
                ],
                held_in_output_buffer: [],
              },
            ],
            standing_policy_profile: {
              agent_id: "agent-0",
              risk_posture: "balanced",
              reserve_power_floor_pct: 20,
              storm_shelter_hold: true,
              overload_auto_shutdown: true,
            },
          },
        });

        const targetsPanel = document.getElementById("viewer-targets-panel");
        expect(targetsPanel).toBeTruthy();

        const beaconTab = within(targetsPanel).getByTestId("viewer-targets-tab-beacon");
        expect(beaconTab.textContent).toContain("Beacons (2)");

        const section = within(targetsPanel).getByTestId("targets-beacons-crises-section");
        expect(section.textContent).toContain("Spatial Crises");
        expect(section.textContent).toContain("Solar Storm");
        expect(section.textContent).toContain("Trade Beacons");
        expect(section.textContent).toContain("BID Alloy Plate ×8");
        expect(section.textContent).toContain("ASK Rare-Earth Oxide ×12");

        // Agent resources inside English TargetsPanel are humanized without snake_case leaks
        expect(targetsPanel.textContent).toContain("Electricity ×42 · Repair Kit ×4 · Iron Ingot ×12");
        expect(targetsPanel.textContent).toContain("Radiation Power");

        fireEvent.click(beaconTab);
        const buyBeaconBtn = within(targetsPanel).getByTestId("viewer-select-beacon-bcn-south-alloy-buy");
        fireEvent.click(buyBeaconBtn);
        expect({ kind: core.state.selectedKind, id: core.state.selectedId }).toEqual({ kind: "site_beacon", id: "bcn-south-alloy-buy" });

        const alertsTab = within(targetsPanel).getByTestId("viewer-targets-tab-alerts");
        fireEvent.click(alertsTab);
        const crisisBtn = within(targetsPanel).getByTestId("viewer-select-crisis-crisis-east-solar-01");
        fireEvent.click(crisisBtn);
        expect({ kind: core.state.selectedKind, id: core.state.selectedId }).toEqual({ kind: "spatial_crisis", id: "crisis-east-solar-01" });

        // Select bound agent-0 and inspect Command panel humanized Cargo & Subsurface chips
        core.applySelection({ kind: "agent", id: "agent-0" });
        const detailsPanel = document.getElementById("viewer-details-panel");
        expect(detailsPanel.textContent).toContain("Cargo");
        expect(detailsPanel.textContent).toContain("Electricity ×42");
        expect(detailsPanel.textContent).toContain("Repair Kit ×4");
        expect(detailsPanel.textContent).not.toContain("repair_kit:4");
        const extraHost = document.createElement("div");
        const subView = render(
          () => (
            <div>
              <SubsurfaceDiscoverySurface core={core} locale="en" />
              <HarvestUnpackHeader
                locale="en"
                view={{
                  displayPriority: "top_harvest_first",
                  yieldedToSafetyReconciliation: false,
                  windowCompleteness: "complete",
                  revealedSubsurfaceCount: 1,
                  reliefBeaconAckCount: 1,
                  headline: "Corridor return harvest unpacked",
                  stacksSummary: "iron_ingot +18 · water_ice +12 · rare_earth_oxide +6",
                }}
              />
            </div>
          ),
          { container: extraHost },
        );
        expect(subView.container.textContent).toContain("Rare-Earth Oxide +8");
        expect(subView.container.textContent).toContain("Sulfide Ore +6");
        expect(subView.container.textContent).toContain("Iron Ingot +18 · Water Ice +12 · Rare-Earth Oxide +6");
        expect(subView.container.textContent).not.toContain("rare_earth_oxide");
      } finally {
        dispose?.();
      }
    },
    HEAVY_UI_TEST_TIMEOUT_MS,
  );
});
