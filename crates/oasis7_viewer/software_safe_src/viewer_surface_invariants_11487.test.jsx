import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./pixel_world_host.jsx", () => ({
  PixelWorldHost: (props) => {
    const loc = () => String((typeof props.locale === "function" ? props.locale() : props.locale) || "en");
    const isZh = () => loc().toLowerCase().startsWith("zh");
    return (
      <div data-testid="pixel-world-host">
        <span>{isZh() ? "像素世界画布宿主" : "Pixel World Stage Host"}</span>
        <div id="viewer-focus-command-drawer">
          <label for="agent-chat-message">{isZh() ? "焦点指令输入" : "Focus Command Input"}</label>
          <textarea
            id="agent-chat-message"
            placeholder={isZh() ? "输入行动体指令" : "Enter Agent instruction"}
          />
        </div>
      </div>
    );
  },
}));

import {
  clearActiveCleanup,
  installMainTestLifecycleHooks,
  renderViewerApp,
  sampleSnapshot,
} from "./test_support/main_test_harness.jsx";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";
import { HarvestUnpackHeader, OutcomeDispatchCard } from "./outcome_dispatch_surface.jsx";
import {
  resolveHarvestUnpackView,
  resolveOutcomeDispatchView,
} from "./outcome_dispatch_model.js";
import { PixelWorldHostDiagnostics } from "./pixel_world_host_diagnostics.jsx";
import { ReprioritizeActionForm } from "./reprioritize_action_form.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";
import { tr } from "./viewer_i18n.js";

installMainTestLifecycleHooks();

function buildRichBilingualSnapshot(isZh) {
  const base = sampleSnapshot();
  return {
    ...base,
    time: 28,
    model: {
      ...base.model,
      agents: {
        ...base.model.agents,
        "agent-0": {
          ...(base.model.agents?.["agent-0"] || {}),
          id: "agent-0",
          name: isZh ? "旗舰巡检官 0 号" : "Flagship Inspector 0",
          location_id: "loc-0",
          pos: { x_cm: 3_200_000, y_cm: 1_600_000, z_cm: 0 },
          resources: { electricity: 48, repair_kit: 4, iron_ingot: 12 },
        },
      },
      locations: {
        ...base.model.locations,
        "loc-0": {
          ...(base.model.locations?.["loc-0"] || {}),
          id: "loc-0",
          name: isZh ? "北极精炼中枢" : "North Refinery Hub",
          pos: { x_cm: 3_100_000, y_cm: 1_850_000, z_cm: 0 },
          subsurface_pocket_revealed: true,
        },
        "loc-1": {
          ...(base.model.locations?.["loc-1"] || {}),
          id: "loc-1",
          name: isZh ? "南麓转运站" : "South Transit Depot",
          pos: { x_cm: 6_100_000, y_cm: 2_220_000, z_cm: 0 },
        },
      },
    },
    player_gameplay: {
      ...(base.player_gameplay || {}),
      sensor_pack_remaining_service_units: 6,
      regional_charter: {
        charter_id: "charter-alloy-01",
        material_kind: "alloy_plate",
        target_qty: 20,
        delivered_qty: 8,
        remaining_ticks: 40,
      },
      micro_depot_facilities: [
        {
          facility_id: "depot-north-01",
          location_id: "loc-0",
          status: "active",
          throughput_remaining_units: 12,
          throughput_limit_units_per_epoch: 16,
          upkeep_paid: true,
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
          label: isZh ? "南麓合金求购信标" : "South Depot Alloy Demand Beacon",
          pos: { x_cm: 6_680_000, y_cm: 2_620_000, z_cm: 0 },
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
      subsurface_site_masks: {
        "loc-1": { unrevealed_subsurface_layer: true },
      },
      subsurface_pocket_reveals: [
        {
          site_id: "loc-0",
          reward_tier: "rich_ore_pocket",
          delivered_to_container: [{ kind: "rare_earth_oxide", amount: 8 }],
          held_in_output_buffer: [{ kind: "sulfide_ore", amount: 2 }],
        },
      ],
    },
  };
}

describe("Viewer Defense Line 3 bilingual & A11y surface invariants (#11487 Slice GATE-3)", () => {
  afterEach(() => {
    cleanup();
    clearActiveCleanup();
  });

  it("1. Main Workbench (viewer_app.jsx), Targets/Beacons/Crises, and Runtime World Diagnostics satisfy surface invariants in en-US and zh-CN across disclosure toggles", async () => {
    for (const localeTag of ["en-US", "zh-CN"]) {
      const isZh = localeTag.startsWith("zh");
      const { container, core, cleanup: unmountApp } = await renderViewerApp({
        snapshot: buildRichBilingualSnapshot(isZh),
        setupCore: (c) => {
          c.setViewerLocale(isZh ? "zh" : "en");
        },
      });

      // Protected contracts must remain intact
      expect(container.querySelector("#viewer-stage-panel")).toBeTruthy();
      expect(container.querySelector("#viewer-targets-panel")).toBeTruthy();
      expect(container.querySelector("#viewer-details-panel")).toBeTruthy();
      expect(container.querySelector("#viewer-diagnostics-panel")).toBeTruthy();
      expect(container.querySelector("#viewer-focus-command-drawer #agent-chat-message")).toBeTruthy();
      if (!isZh) {
        expect(within(container.querySelector("#viewer-details-panel")).getByText("state=hidden_by_default")).toBeInTheDocument();
      }

      // Default collapsed diagnostics mount
      assertSurfaceInvariants(container, { locale: localeTag });

      // Expand diagnostics overlay via SecondaryViewerNavigation ("More" / "更多") and re-verify
      const moreButton = screen.getByRole("button", { name: isZh ? "更多" : "More" });
      expect(moreButton).toHaveAttribute("aria-controls", "viewer-diagnostics-panel");
      expect(moreButton).toHaveAttribute("aria-expanded", "false");
      fireEvent.click(moreButton);
      expect(moreButton).toHaveAttribute("aria-expanded", "true");
      assertSurfaceInvariants(container, { locale: localeTag });

      // Toggle callsign editor in TargetsPanel if rendered for bound agent
      const callsignToggle = container.querySelector('[data-testid="targets-toggle-callsign-editor"]');
      if (callsignToggle) {
        fireEvent.click(callsignToggle);
        assertSurfaceInvariants(container, { locale: localeTag });
      }

      // Select beacon & spatial crisis targets and verify TargetsPanel + details update cleanly
      core.applySelection({ kind: "site_beacon", id: "bcn-south-alloy-buy" });
      assertSurfaceInvariants(container, { locale: localeTag });
      core.applySelection({ kind: "spatial_crisis", id: "crisis-east-solar-01" });
      assertSurfaceInvariants(container, { locale: localeTag });

      unmountApp();
    }
  });

  it("2. Beacon & Spatial Crisis Inspector Card (BeaconCrisisInspectorCard + InlineHelpTip aria-controls) satisfies bilingual surface invariants", async () => {
    for (const localeTag of ["en-US", "zh-CN"]) {
      const isZh = localeTag.startsWith("zh");
      const richSnap = buildRichBilingualSnapshot(isZh);
      const { core, cleanup: unmountApp } = await renderViewerApp({
        snapshot: richSnap,
        setupCore: (c) => c.setViewerLocale(isZh ? "zh" : "en"),
      });

      // Import after renderViewerApp()'s vi.resetModules() so the inspector shares the live core instance
      const { BeaconCrisisInspectorCard } = await import("./beacon_crisis_inspector_card.jsx");
      const { syncGameplayBeaconsCrisesCallsign } = await import("./pixel_world_beacons_crises.js");
      syncGameplayBeaconsCrisesCallsign({
        siteBeacons: richSnap.player_gameplay.readable_site_beacons,
        spatialCrises: richSnap.player_gameplay.visible_spatial_crises,
      });
      const inspectorRenderState = {
        readable_site_beacons: richSnap.player_gameplay.readable_site_beacons,
        visible_spatial_crises: richSnap.player_gameplay.visible_spatial_crises,
      };

      core.applySelection({ kind: "site_beacon", id: "bcn-south-alloy-buy" });
      const beaconMount = render(() => (
        <BeaconCrisisInspectorCard
          locale={() => localeTag}
          selectedKind={() => "site_beacon"}
          selectedId={() => "bcn-south-alloy-buy"}
          renderState={() => inspectorRenderState}
        />
      ));
      expect(beaconMount.container.textContent).toContain(
        isZh ? "南麓合金求购信标" : "South Depot Alloy Demand Beacon",
      );
      assertSurfaceInvariants(beaconMount.container, { locale: localeTag });

      const beaconHelpButtons = Array.from(beaconMount.container.querySelectorAll(".inline-help-tip__button"));
      expect(beaconHelpButtons.length).toBeGreaterThan(0);
      for (const btn of beaconHelpButtons) {
        fireEvent.click(btn);
        assertSurfaceInvariants(beaconMount.container, { locale: localeTag });
        fireEvent.click(btn);
        assertSurfaceInvariants(beaconMount.container, { locale: localeTag });
      }
      beaconMount.unmount();

      core.applySelection({ kind: "spatial_crisis", id: "crisis-east-solar-01" });
      const crisisMount = render(() => (
        <BeaconCrisisInspectorCard
          locale={() => localeTag}
          selectedKind={() => "spatial_crisis"}
          selectedId={() => "crisis-east-solar-01"}
          renderState={() => inspectorRenderState}
        />
      ));
      expect(crisisMount.container.textContent).toContain(isZh ? "太阳风风暴" : "Solar Storm");
      assertSurfaceInvariants(crisisMount.container, { locale: localeTag });

      const crisisHelpButtons = Array.from(crisisMount.container.querySelectorAll(".inline-help-tip__button"));
      expect(crisisHelpButtons.length).toBeGreaterThan(0);
      for (const btn of crisisHelpButtons) {
        fireEvent.click(btn);
        assertSurfaceInvariants(crisisMount.container, { locale: localeTag });
        fireEvent.click(btn);
        assertSurfaceInvariants(crisisMount.container, { locale: localeTag });
      }
      crisisMount.unmount();

      unmountApp();
    }
  });

  it("3. Strategy Dilemma, Subsurface Discovery, Outcome Dispatch & Reprioritize Forms satisfy bilingual surface invariants", () => {
    for (const localeTag of ["en-US", "zh-CN"]) {
      const isZh = localeTag.startsWith("zh");
      const gpData = {
        sensor_pack_remaining_service_units: 5,
        regional_charter: {
          charter_id: "charter-rare-01",
          material_kind: "rare_earth_oxide",
          target_qty: 16,
          delivered_qty: 6,
          remaining_ticks: 24,
        },
        available_actions: [
          { action_id: "clear_byproduct_to_sink:factory.smelter.mk1:slag:2", disabled_reason: null },
        ],
        standing_policies: [
          {
            policy_id: "pol-paused",
            revision: 4,
            bound_grant_id: "grant-healthy",
            status: { status: "paused_by_owner" },
            target_scope: { object_id: "site-smelter", allowed_action_kinds: ["TransferMaterial"] },
          },
        ],
        delegation_authorizations: [
          {
            remaining_units: 80,
            grant: {
              grant_id: "grant-healthy",
              object_id: "site-smelter",
              action_kinds: ["TransferMaterial"],
              revision: 1,
              valid_from_tick: 0,
              valid_until_tick: 500,
              limit_units: 100,
              revoked: false,
            },
          },
        ],
        dilemma_inbox: {
          window_completeness: "complete",
          total_pending_dilemmas: 3,
          total_suppressed_count: 1,
          cards: [
            {
              card_id: "c1",
              escalation_cause: {
                priority_class: "prior_outcome_unknown",
                policy_id: "pol-1",
                blocking_request_id: "req-7",
                summary: isZh ? "前序提交结果待确认" : "Prior commit outcome requires reconciliation",
              },
              settled_progress_summary: { settled_output_stacks: [] },
              verified_options: [
                {
                  kind: "reconcile_original_request",
                  label: isZh ? "核对原请求" : "Reconcile request",
                  action_ref: "standing_policy:reconcile:pol-1:req-7",
                  creates_new_request_identity: false,
                  allowed: true,
                },
              ],
            },
          ],
          suppressed_fleet_dilemma_digest: [
            {
              agent_id: "agent-2",
              display_callsign_or_id: "R2",
              priority_class: "guardrail_breached",
              count: 1,
              near_idle_reclaim: true,
            },
          ],
        },
        starter_cognitive_folding: {
          owner_electricity: 42,
          foreground_materials: [
            { kind: "smelter_slag", label: isZh ? "冶炼矿渣" : "Smelter Slag", amount: 3, is_byproduct: true },
          ],
          secondary_drawer_default_collapsed: false,
          secondary_metrics: [
            {
              metric_id: "liquid_oc",
              label: isZh ? "流动 OC" : "Liquid OC",
              current_value: 0,
              attention_elevation: true,
              elevation_reason: isZh ? "保护期提示" : "Grace period",
            },
          ],
          pipeline_summary: {
            stages: [
              {
                stage: "output_ready",
                count: 1,
                entries: [
                  {
                    bucket: "settled_recipe_output",
                    summary: isZh ? "铁锭 ×2" : "Iron Ingot ×2",
                    receipt_id: "recipe_receipt:4",
                  },
                ],
              },
            ],
          },
        },
        subsurface_site_masks: {
          "loc-1": { unrevealed_subsurface_layer: true },
        },
        subsurface_pocket_reveals: [
          {
            site_id: "loc-0",
            reward_tier: "rich_ore_pocket",
            delivered_to_container: [{ kind: "iron_ore", amount: 6 }],
            held_in_output_buffer: [{ kind: "iron_ore", amount: 2 }],
          },
        ],
        harvest_unpack_header: {
          display_priority: "top_harvest_first",
          yielded_to_safety_reconciliation: false,
          last_acknowledged_seq: 3,
          revealed_subsurface_count: 1,
          headline: { zh_cn: "深层矿袋已揭晓", en_us: "Subsurface pocket revealed" },
        },
        latest_outcome_dispatch: {
          receipt_id: "subsurface_reveal:loc-0",
          primary_causal_pivot: "subsurface_pocket_revealed",
          headline: { zh_cn: "已结算：铁矿 +8", en_us: "Settled: Iron Ore +8" },
          causal_pivot_line: { zh_cn: "关键转折：深层矿袋揭晓", en_us: "Causal pivot: subsurface revealed" },
        },
      };

      const fakeCore = {
        state: {
          logicalTime: 22,
          snapshot: {
            model: {
              locations: {
                "loc-0": { id: "loc-0", name: isZh ? "北极矿场" : "North Mine" },
                "loc-1": { id: "loc-1", name: isZh ? "南麓勘探点" : "South Survey Site" },
              },
              module_visual_entities: {
                "miner-0": { entity_id: "miner-0", module_id: "runtime_factory", location_id: "loc-1" },
              },
            },
            player_gameplay: gpData,
          },
        },
        sendAgencyControl: vi.fn().mockResolvedValue({ ok: true }),
        sendControl: vi.fn(),
        sendGameplayAction: vi.fn().mockReturnValue({ ok: true }),
      };

      const action = {
        actionId: "reprioritize",
        label: isZh ? "重排该 Agent 的短期目标" : "Replace this Agent's short-term goal",
        targetAgentId: "agent-0",
      };

      const mounted = render(() => (
        <div>
          <StandingPolicyDilemmaSurface core={fakeCore} agentId="agent-0" locale={localeTag} />
          <SubsurfaceDiscoverySurface core={fakeCore} agentId="agent-0" locale={localeTag} />
          <HarvestUnpackHeader view={resolveHarvestUnpackView(gpData, localeTag)} locale={localeTag} />
          <OutcomeDispatchCard view={resolveOutcomeDispatchView(gpData, localeTag)} locale={localeTag} />
          <ReprioritizeActionForm action={action} locale={isZh ? "zh" : "en"} tr={tr} observeState={() => 0} />
        </div>
      ));

      assertSurfaceInvariants(mounted.container, { locale: localeTag });

      // Expand ReprioritizeActionForm inline editor and InlineHelpTip disclosures
      fireEvent.click(within(mounted.container).getByTestId("viewer-available-action-reprioritize"));
      const helpButtons = Array.from(mounted.container.querySelectorAll(".inline-help-tip__button"));
      for (const btn of helpButtons) {
        fireEvent.click(btn);
      }
      assertSurfaceInvariants(mounted.container, { locale: localeTag });

      mounted.unmount();
    }
  });

  it("4. PixelWorldHostDiagnostics & partial/degenerate telemetry satisfy bilingual surface invariants across DTO disclosure toggles", () => {
    for (const localeTag of ["en-US", "zh-CN"]) {
      const [dtoOpen, setDtoOpen] = createSignal(false);
      const mounted = render(() => (
        <PixelWorldHostDiagnostics
          locale={() => (localeTag.startsWith("zh") ? "zh" : "en")}
          renderState={() => ({ world_tick: 12, agents: [{ id: "a-1" }], visual_hotspots: [] })}
          visualState={() => ({
            locations: [],
            fragmentTerrain: [],
            agents: [{ id: "a-1" }],
            links: [],
            worldBounds: { width_cm: 1000, depth_cm: 1000 },
          })}
          rendererStatus={() => "ready"}
          runtimeSource={() => "wasm_bindgen_runtime"}
          rendererBackend={() => "webgl2"}
          cameraState={() => ({ zoom: Number.NaN, pan_x_px: undefined, pan_y_px: Number.POSITIVE_INFINITY })}
          stageSize={() => ({ width: 0, height: 0 })}
          hoverSelection={() => null}
          rendererFatal={() => null}
          rendererNeedsReload={() => false}
          rendererReloadLabel={() => (localeTag.startsWith("zh") ? "重新加载" : "Reload")}
          focusMode={() => false}
          maximized={() => false}
          diagnosticsDrawerOpen={() => true}
          setPersistentDiagnosticsDrawerOpen={() => {}}
          focusController={{ closeDiagnosticsDrawer: () => {} }}
          requestReadyMode={() => {}}
          simulateFatal={() => {}}
          renderDtoOpen={dtoOpen}
          setRenderDtoOpen={setDtoOpen}
        />
      ));

      assertSurfaceInvariants(mounted.container, { locale: localeTag });
      setDtoOpen(true);
      assertSurfaceInvariants(mounted.container, { locale: localeTag });
      mounted.unmount();
    }
  });
});
