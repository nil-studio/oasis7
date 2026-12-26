import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createSignal } from "solid-js";
import { AgentContextLite } from "./agent_context_lite.jsx";
import { WorldFeedSurface } from "./world_feed_integration.jsx";

describe("World Feed & Command Advanced/Diagnostics convergence", () => {
  let appDispose = null;

  afterEach(() => {
    appDispose?.();
    appDispose = null;
    cleanup();
    document.body.innerHTML = "";
  });

  it("coalesces consecutive ambient spam, toggles newest-first ordering, wires bilingual sector supply pulse, and resolves crisis/site pan labels", () => {
    const translate = (loc, zh, en) => (String(loc || "").startsWith("zh") ? zh : en);
    const panned = [];
    const onPan = (ev) => panned.push(ev.detail);
    window.addEventListener("oasis7:pixel-world-pan-to-entity", onPan);

    try {
      const mockCore = {
        state: {
          worldFeed: {
            status: "ready",
            worldId: "oasis-metro-7",
            reorgEpoch: "3",
            events: [
              { event_seq: 158, kind: "snapshot_created", summary: "权威世界周期快照已归档", detail: "", receipt_ref: null },
              { event_seq: 159, kind: "snapshot_created", summary: "权威世界周期快照已归档", detail: "", receipt_ref: null },
              { event_seq: 160, kind: "snapshot_created", summary: "权威世界周期快照已归档", detail: "", receipt_ref: null },
              { event_seq: 162, kind: "resource_transfer", summary: "发运合金板 ×16", detail: "", receipt_ref: "rcpt-162" },
              {
                event_seq: 164,
                kind: "major_world_event",
                summary: "东脊太阳风暴触发限流",
                detail: "",
                receipt_ref: null,
                major_event: {
                  category: "crisis",
                  subtype: "solar_storm",
                  severity: 4,
                  lifecycle: "active",
                  freshness: "current",
                  logical_time: "164",
                  world_anchor: { scope: "world", entity_id: "crs-1" },
                },
              },
            ],
          },
          snapshot: {
            model: {
              locations: {
                "loc-2": { id: "loc-2", name: "东脊采掘前哨" },
              },
            },
            player_gameplay: {
              sector_supply_index: [
                {
                  region_id: "east_ridge",
                  material_kind: "alloy_plate",
                  open_supply_qty: 4,
                  open_demand_qty: 16,
                  has_active_storm_emergency: true,
                },
              ],
              corridor_depot_plaques: [
                { region_or_corridor_label: "北极干线", milestone_tier: 3 },
              ],
              async_relief_echoes: [
                {
                  settlement_id: "rel-1",
                  site_or_location_id: "loc-2",
                  crisis_context_tag: "东脊太阳风暴",
                  cumulative_unique_assisted_count: 5,
                  summary_line: { zh_cn: "盟友向东脊微仓补入合金板 ×12", en_us: "Allied relief delivered Alloy Plate ×12" },
                },
              ],
            },
          },
        },
        entityCollections: () => ({
          locations: [{ id: "loc-2", name: "东脊采掘前哨" }],
          agents: [],
          moduleVisualEntities: [],
          spatialCrises: [{ id: "crs-1", kind: "solar_storm", phase: "active", severity: 4, label: "东脊太阳风暴前锋" }],
          siteBeacons: [],
        }),
        applySelection: vi.fn((ref) => ref),
      };

      const zhView = render(() => (
        <WorldFeedSurface core={mockCore} locale={() => "zh"} tr={translate} />
      ));

      // 1. Consecutive identical snapshot ticks (#158..#160) coalesce into 1 row with ×3 badge
      const cards = zhView.container.querySelectorAll("[data-world-feed-event]");
      expect([...cards].map((n) => n.getAttribute("data-world-feed-event"))).toEqual(["160", "162", "164"]);
      expect(within(zhView.container).getByTestId("world-feed-coalesced-badge")).toHaveTextContent("×3 (#158–#160)");

      // Expand & re-fold repeated ticks
      const repeatsToggle = within(zhView.container).getByTestId("world-feed-repeats-toggle");
      expect(repeatsToggle).toHaveTextContent("展开合并 (+2)");
      fireEvent.click(repeatsToggle);
      expect(zhView.container.querySelectorAll("[data-world-feed-event]")).toHaveLength(5);
      fireEvent.click(repeatsToggle);
      expect(zhView.container.querySelectorAll("[data-world-feed-event]")).toHaveLength(3);

      // 2. Toggle newest-first ordering
      const orderToggle = within(zhView.container).getByTestId("world-feed-order-toggle");
      fireEvent.click(orderToggle);
      expect(
        [...zhView.container.querySelectorAll("[data-world-feed-event]")].map((n) => n.getAttribute("data-world-feed-event")),
      ).toEqual(["164", "162", "160"]);

      // 3. Crisis anchor locate + fallback pan without pos
      const crisisLocate = zhView.container.querySelector('[data-world-feed-entity-locate="spatial_crisis:crs-1"]');
      expect(crisisLocate).toHaveTextContent("定位目标: 东脊太阳风暴前锋");
      const crisisPan = zhView.container.querySelector('[data-world-feed-pan-stage="spatial_crisis:crs-1"]');
      fireEvent.click(crisisPan);
      expect(panned.at(-1)).toEqual({ kind: "spatial_crisis", id: "crs-1" });

      // 4. Sector supply pulse & relief echo site pan label
      const pulse = within(zhView.container).getByTestId("world-feed-sector-pulse");
      expect(pulse).toHaveTextContent("⚠ 东脊扇区 · 合金板 供4/需16");
      expect(pulse).toHaveTextContent("★ 走廊铭牌 北极干线 T3");
      expect(pulse).not.toHaveTextContent("east_ridge");
      expect(zhView.container.querySelector('[data-world-feed-pan-stage="location:loc-2"]')).toHaveTextContent("⊕ 居中: 东脊采掘前哨");

      cleanup();
      const enView = render(() => (
        <WorldFeedSurface core={mockCore} locale={() => "en"} tr={translate} />
      ));
      expect(within(enView.container).getByTestId("world-feed-sector-pulse")).toHaveTextContent("⚠ East Ridge · Alloy Plate S4/D16");
    } finally {
      window.removeEventListener("oasis7:pixel-world-pan-to-entity", onPan);
    }
  });

  it("keeps offline injected World Feed ready, compacts all-unavailable AgentContextLite, surfaces disclosure pills, and resolves module fallback anchors", async () => {
    vi.resetModules();
    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&hosted_bootstrap=0&locale=en");
    const core = await import("./legacy_core.js");
    const { mountViewerApp } = await import("./viewer_app.jsx");
    await core.initializeSoftwareSafeCore();
    const root = document.createElement("div");
    document.body.appendChild(root);
    appDispose = mountViewerApp(root);

    core.state.auth = {
      ...core.state.auth,
      available: true,
      playerId: "local-test-player-r36",
      publicKey: "",
      privateKey: "r36-private",
      source: "local_test_api_ephemeral",
      registrationStatus: "registered",
      runtimeStatus: "registered",
      boundAgentId: "agent-0",
    };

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
            resources: { electricity: 74, alloy_plate: 28 },
          },
        },
        locations: {
          "loc-0": {
            id: "loc-0",
            name: "Basin Central Foundry",
            pos: { x_cm: 3_900_000, y_cm: 2_450_000, z_cm: 0 },
          },
        },
        module_visual_entities: {
          "mod-solar-0": {
            entity_id: "mod-solar-0",
            module_id: "solar_array",
            kind: "power",
            label: "Central Solar Array",
            location_id: "loc-0",
            pos: { x_cm: 3_550_000, y_cm: 2_880_000, z_cm: 0 },
          },
        },
        agent_player_bindings: { "agent-0": "local-test-player-r36" },
      },
    }, { returnState: false });

    // 1. Offline injected World Feed with cursor stays "ready" after macrotask timer
    window.__AW_TEST__.injectWorldFeedForTest({
      schema_version: "world_feed/v1",
      world_id: "test-world-r36",
      reorg_epoch: 1,
      cursor: "wf1.88",
      status: "ready",
      gap_reason: null,
      unavailable_reason: null,
      snapshot_reload_required: false,
      events: [{ event_seq: 88, kind: "resource_change", summary: "Alloy batch staged", detail: "", receipt_ref: null }],
    });
    await new Promise((r) => setTimeout(r, 25));
    expect(core.state.worldFeed.status).toBe("ready");

    const detailsPanel = document.getElementById("viewer-details-panel");

    // 2. Disclosure summary pills & zero boundKey=- noise
    expect(within(detailsPanel).getByTestId("capability-diagnostics-summary-pill")).toHaveTextContent(/Chat Ready/);
    expect(within(detailsPanel).getByTestId("advanced-prompt-summary-pill")).toHaveTextContent("v0");
    expect(within(detailsPanel).getByTestId("asset-lane-summary-pill")).toBeInTheDocument();
    expect(detailsPanel.querySelector(".command-surface__diagnostic-strip")).not.toHaveTextContent("boundKey=-");

    // 3. All-unavailable AgentContextLite marks data-agent-context-all-unavailable="true"
    const agentContext = within(detailsPanel).getByRole("region", { name: "Agent Context" });
    expect(agentContext).toHaveAttribute("data-agent-context-all-unavailable", "true");
    expect(within(agentContext).getByTestId("agent-context-pending-pill")).toHaveTextContent("Runtime intent projection pending");

    // 4. Facility module without explicit .anchor resolves location_id + pos instead of "Anchor unavailable"
    core.applySelection({ kind: "module_visual", id: "mod-solar-0" });
    await waitFor(() => {
      expect(detailsPanel.querySelector("[data-viewer-module-details='true']")).not.toBeNull();
    });
    const modDetails = detailsPanel.querySelector("[data-viewer-module-details='true']");
    expect(modDetails).toHaveTextContent("Basin Central Foundry");
    expect(modDetails).toHaveTextContent("x=35.5 km");
    expect(modDetails).not.toHaveTextContent("Anchor unavailable");
  });

  it("preserves DOM node identity across reactive feed refreshes and keeps caution freshness visible in AgentContextLite", () => {
    const translate = (_loc, _zh, en) => en;
    const [rev, setRev] = createSignal(0);
    const ev1 = { event_seq: 10, kind: "resource_transfer", summary: "Alloy convoy staged", detail: "", receipt_ref: "rcpt-10" };
    const ev2 = { event_seq: 11, kind: "resource_change", summary: "Depot stock updated", detail: "", receipt_ref: null };
    const mockCore = {
      state: {
        worldFeed: { status: "ready", worldId: "w-1", reorgEpoch: "1", events: [ev1] },
        snapshot: { model: {}, player_gameplay: {} },
      },
      entityCollections: () => ({ locations: [], agents: [], moduleVisualEntities: [], spatialCrises: [], siteBeacons: [] }),
    };
    const feedView = render(() => (
      <WorldFeedSurface core={mockCore} locale={() => "en"} tr={translate} observeState={() => rev()} />
    ));
    const linkBefore = feedView.container.querySelector('[data-world-feed-receipt-ref="rcpt-10"]');
    expect(linkBefore).not.toBeNull();
    linkBefore.focus();
    expect(document.activeElement).toBe(linkBefore);

    // Append new event and bump revision -> existing ev1 article & focused receipt link stay mounted
    mockCore.state.worldFeed = { ...mockCore.state.worldFeed, events: [ev1, ev2] };
    setRev(1);
    const linkAfter = feedView.container.querySelector('[data-world-feed-receipt-ref="rcpt-10"]');
    expect(linkAfter).toBe(linkBefore);
    expect(document.activeElement).toBe(linkBefore);
    cleanup();

    // Caution freshness (stale/reconnecting/gap/reorg) must NOT be collapsed as all-unavailable
    const staleView = render(() => (
      <AgentContextLite
        locale="en"
        model={{
          kind: "agent",
          identity: { id: "agent-0", name: "Atlas" },
          state: { kind: "unavailable", label: "Unavailable" },
          freshness: { kind: "stale", label: "Stale" },
          activity: { kind: "unavailable", surface: { status: "unavailable" } },
          objective: { state: "unavailable", value: null },
          nextMove: { state: "unavailable", value: null },
          blocker: { state: "unavailable", value: null },
          playerLeverage: { state: "unavailable", value: null },
          intent: { kind: "unavailable" },
          feedback: { kind: "none", state: "none" },
        }}
      />
    ));
    const region = within(staleView.container).getByRole("region", { name: "Agent Context" });
    expect(region).not.toHaveAttribute("data-agent-context-all-unavailable");
    expect(within(region).getByText("Stale")).toBeInTheDocument();
  });
});
