import { cleanup, fireEvent, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";

describe("Targets & Command panel convergence, priority folding, chat-first ordering, and humanized telemetry", () => {
  let appDispose = null;

  afterEach(() => {
    appDispose?.();
    appDispose = null;
    cleanup();
    document.body.innerHTML = "";
  });

  async function mountWithLocale(locale = "zh") {
    vi.resetModules();
    window.history.replaceState({}, "", `/software_safe.html?test_api=1&connect=0&hosted_bootstrap=0&locale=${locale}`);
    const core = await import("./legacy_core.js");
    const { mountViewerApp } = await import("./viewer_app.jsx");
    await core.initializeSoftwareSafeCore();
    const root = document.createElement("div");
    document.body.appendChild(root);
    appDispose = mountViewerApp(root);
    core.state.auth = {
      ...core.state.auth,
      available: true,
      playerId: "local-test-player-r35",
      publicKey: "oc:pk:r35-session",
      privateKey: "r35-private",
      source: "local_test_api_ephemeral",
      registrationStatus: "registered",
      runtimeStatus: "registered",
      boundAgentId: "agent-0",
    };
    return core;
  }

  it("folds Targets callsign editor, priority-sorts & caps >4 micro-depots, silences raw IDs, and supports 1-click/dblclick Command handoff", async () => {
    const core = await mountWithLocale("zh");
    const locations = {};
    const microDepotFacilities = [];
    for (let i = 0; i < 6; i += 1) {
      const id = `loc-${i}`;
      const degraded = i === 4;
      locations[id] = {
        id,
        name: degraded ? "东脊采掘前哨" : `星网精炼站 ${i} 号`,
        marker_role: i === 0 ? "primary_hub" : "outpost",
        pos: { x_cm: (20 + i * 8) * 100_000, y_cm: 22 * 100_000, z_cm: 0 },
        resources: { iron_ingot: 40 + i * 10 },
      };
      microDepotFacilities.push({
        facility_id: `depot-${i}`,
        location_id: id,
        status: degraded ? "degraded" : "active",
        service_radius_cm: 680_000,
        throughput_limit_units_per_epoch: 16,
        throughput_remaining_units: degraded ? 3 : 14,
        upkeep_paid: !degraded,
      });
    }

    const agents = {};
    const bindings = {};
    const keyBindings = {};
    for (let i = 0; i < 6; i += 1) {
      const id = `agent-${i}`;
      agents[id] = {
        id,
        name: `旗舰巡检官 ${i} 号`,
        location_id: "loc-0",
        pos: { x_cm: 2_000_000, y_cm: 2_200_000, z_cm: 0 },
        resources: { electricity: 64, repair_kit: 4 },
      };
      bindings[id] = "local-test-player-r35";
      keyBindings[id] = "oc:pk:r35-session";
    }

    core.injectSnapshot({
      time: 92,
      config: { space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } },
      model: {
        agents,
        locations,
        agent_player_bindings: bindings,
        agent_player_public_key_bindings: keyBindings,
      },
      player_gameplay: {
        micro_depot_facilities: microDepotFacilities,
        visible_spatial_crises: [
          {
            crisis_id: "crs-1",
            label: "东脊太阳风暴前锋",
            phase: "telegraph",
            severity_tier: 3,
            remaining_ticks: 2,
            pos: { x_cm: 5_200_000, y_cm: 2_200_000, z_cm: 0 },
          },
        ],
        readable_site_beacons: [
          {
            beacon_id: "bcn-1",
            label: "南麓干线合金求购信标",
            side: "bid",
            material_kind: "alloy_plate",
            remaining_qty: 12,
            location_id: "loc-1",
            remaining_ttl_ticks: 8,
            pos: { x_cm: 2_800_000, y_cm: 2_200_000, z_cm: 0 },
          },
        ],
      },
    }, { returnState: false });

    const targetsPanel = document.getElementById("viewer-targets-panel");
    const detailsPanel = document.getElementById("viewer-details-panel");

    // 1. Target lock bar starts with callsign editor folded and omits duplicate "查看地图"
    const lockBar = targetsPanel.querySelector(".target-lock-bar");
    expect(within(lockBar).queryByText("查看地图")).toBeNull();
    expect(targetsPanel.querySelector("[data-callsign-editor]")).toBeNull();
    const callsignToggle = within(targetsPanel).getByTestId("targets-toggle-callsign-editor");
    fireEvent.click(callsignToggle);
    expect(targetsPanel.querySelector("[data-callsign-editor]")).not.toBeNull();

    // 2. Micro-depot strip sorts degraded/unpaid loc-4 first and caps >4 hubs in "all" tab
    const depotStrip = within(targetsPanel).getByTestId("targets-depot-overview-strip");
    const depotBtns = depotStrip.querySelectorAll(".targets-depot-overview__card");
    expect(depotBtns.length).toBe(4);
    expect(depotBtns[0]).toHaveAttribute("data-testid", "targets-depot-quick-loc-4");
    expect(depotBtns[0]).toHaveTextContent("19% · 欠费");

    const expandDepotsBtn = within(depotStrip).getByTestId("targets-depot-overview-expand");
    expect(expandDepotsBtn).toHaveTextContent("+2 正常站点");
    fireEvent.click(expandDepotsBtn);
    expect(depotStrip.querySelectorAll(".targets-depot-overview__card").length).toBe(6);

    // 3. Raw machine IDs are visually silenced via .sr-only while preserving accessible textContent
    const loc0Card = within(targetsPanel).getByTestId("viewer-select-location-loc-0");
    expect(loc0Card.querySelector(".entity-id.sr-only")).toHaveTextContent("loc-0");
    expect(loc0Card).toHaveTextContent("半径: 6.8 km");

    const crisisCard = within(targetsPanel).getByTestId("viewer-select-crisis-crs-1");
    expect(crisisCard.querySelector(".entity-id.sr-only")).toHaveTextContent("crs-1");

    // 4. Selected card shows inline quick-command button, and double-click focuses Command drawer
    const agent0Card = within(targetsPanel).getByTestId("viewer-playthrough-select-agent");
    expect(within(agent0Card).getByTestId("target-card-open-command")).toHaveTextContent("指令 →");
    window.location.hash = "#viewer-targets-panel";
    fireEvent.dblClick(loc0Card);
    await waitFor(() => {
      expect(core.state.selectedKind).toBe("location");
      expect(core.state.selectedId).toBe("loc-0");
      expect(window.location.hash).toBe("#viewer-details-panel");
    });

    // 5. Command quick-agent switcher caps 6 controllable agents to 4 pills + "+2" expand toggle
    const switcher = within(detailsPanel).getByTestId("details-command-agent-switcher");
    const expandAgents = within(switcher).getByTestId("details-agent-switcher-expand");
    expect(expandAgents).toHaveTextContent("+2");
    fireEvent.click(expandAgents);
    expect(switcher.querySelector('[data-details-agent-pill="agent-5"]')).not.toBeNull();
  });

  it("places chat composer above owner controls, silences unavailable continuity noise, and humanizes English Location telemetry", async () => {
    const core = await mountWithLocale("en");
    core.injectSnapshot({
      time: 64,
      config: { space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } },
      model: {
        agents: {
          "agent-0": {
            id: "agent-0",
            name: "Vanguard Hauler 0",
            location_id: "loc-0",
            pos: { x_cm: 3_900_000, y_cm: 2_450_000, z_cm: 0 },
            resources: { electricity: 68, alloy_plate: 28 },
          },
        },
        locations: {
          "loc-0": {
            id: "loc-0",
            name: "Basin Central Foundry",
            marker_role: "primary_hub",
            subsurface_pocket_revealed: true,
            pos: { x_cm: 3_900_000, y_cm: 2_450_000, z_cm: 0 },
            resources: { iron_ingot: 96, alloy_plate: 42, water_ice: 54 },
          },
        },
        agent_player_bindings: { "agent-0": "local-test-player-r35" },
        agent_player_public_key_bindings: { "agent-0": "oc:pk:r35-session" },
      },
      player_gameplay: {
        micro_depot_facilities: [
          {
            facility_id: "depot-0",
            location_id: "loc-0",
            status: "active",
            service_radius_cm: 680_000,
            throughput_limit_units_per_epoch: 16,
            throughput_remaining_units: 14,
            upkeep_paid: true,
          },
        ],
      },
    }, { returnState: false });

    const detailsPanel = document.getElementById("viewer-details-panel");

    // 1. Agent Command view: unpublished continuity is sr-only; chat textarea precedes owner controls
    const continuitySummary = detailsPanel.querySelector('[data-command-continuity="summary"]');
    expect(continuitySummary).not.toBeNull();
    expect(continuitySummary.classList.contains("sr-only")).toBe(true);
    const textarea = detailsPanel.querySelector("#agent-chat-message");
    const callsignDisclosure = detailsPanel.querySelector(".command-callsign-disclosure");
    expect(Boolean(textarea.compareDocumentPosition(callsignDisclosure) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    expect(callsignDisclosure).not.toBeNull();
    expect(callsignDisclosure.hasAttribute("open")).toBe(false);

    // 2. Switch to Location Command view and verify humanized English Station Telemetry
    core.applySelection({ kind: "location", id: "loc-0" });
    await waitFor(() => {
      expect(within(detailsPanel).getByTestId("command-location-tactical-card")).toBeInTheDocument();
    });

    const locCard = within(detailsPanel).getByTestId("command-location-tactical-card");
    expect(locCard).toHaveTextContent("6.8 km");
    expect(locCard).toHaveTextContent("Active · 14/16 (88%)");
    expect(locCard).toHaveTextContent("Iron Ingot ×96");
    expect(locCard).toHaveTextContent("Alloy Plate ×42");
    expect(locCard).not.toHaveTextContent("iron_ingot:96");
    expect(within(locCard).getByTestId("command-location-pan-stage")).toHaveTextContent("⊕ Center");

    const entityContext = within(detailsPanel).getByRole("region", { name: "Entity Context" });
    expect(entityContext).toHaveAttribute("data-agent-context-compact", "true");
  });
});
