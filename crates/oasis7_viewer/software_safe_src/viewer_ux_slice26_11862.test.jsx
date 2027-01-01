import { createSignal } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { FirstSessionSmelterFocusCard } from "./first_session_smelter_focus_card.jsx";
import { AgentContextLite } from "./agent_context_lite.jsx";
import { AgentActivitySurface, describeAgentActivity } from "./agent_activity_surface.jsx";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
import { normalizeIndustrialStarterProfile } from "./industrial_starter_outcome.js";
import { WorldFeedPanel } from "./world_feed_panel.jsx";

afterEach(() => {
  cleanup();
});

describe("Viewer UX Slice 26 (#11862: I37-I42)", () => {
  it("I37: FirstSessionSmelterFocusCard wires aria-busy, busy status live region, and consent aria-describedby on next-batch actions", () => {
    const [busy, setBusy] = createSignal(true);
    const fence = {
      agent_id: "agent-0",
      owner_binding: "owner-0",
      task_id: "task-0",
      task_revision: "1",
      active_goal_reference: { goal_ref: "goal-0" },
    };
    const baseClaim = {
      agent_id: "agent-0",
      owner_binding: "owner-0",
      offer_id: "offer-0",
      slot_id: "slot-0",
      site_id: "site-0",
      factory_id: "factory-0",
      location_id: "loc-0",
      profile_id: "ordinary-industrial-starter-v1",
      profile_revision: 1,
      recipe_id: "recipe.smelter.iron_ingot",
      materials: { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 },
    };
    const settledFirst = {
      ...baseClaim,
      job_id: 42,
      settled_at: 18,
      output_ledger: "site:site-0",
      accepted_batches: 1,
      consume: [{ kind: "iron_ore", amount: 4 }, { kind: "carbon_fuel", amount: 1 }, { kind: "maintenance_part", amount: 1 }],
      produce: [{ kind: "iron_ingot", amount: 3 }],
      byproducts: [{ kind: "slag", amount: 1 }],
      power_required: 8,
    };
    const claim = {
      ...baseClaim,
      first_production: settledFirst,
    };
    const source = () => ({
      busy: busy(),
      canRefreshReadOnly: true,
      refreshReadOnly: () => {},
      confirmStagedNextBatchDirect: () => {},
      dismissStagedNextBatchLocally: () => {},
      endConditionCheck: () => {},
      state: { ready: true, phase: "ready", fence },
      workspace: {
        blockerKind: "awaiting_quote_confirmation",
        authority: {
          schedule: { state: "active", remainingUnits: 8, limitUnits: 8, requiredUnits: 8 },
        },
        supply: {},
      },
      preview: {
        contextOperationId: "preview:permit-next",
        selection: {
          kind: "first_production",
          factory: "factory-0",
          recipe: "recipe.smelter.iron_ingot",
          batches: 1,
          maxElectricity: 8,
          maxConsume: [{ kind: "iron_ore", amount: 4 }],
        },
        quote: {
          quote: {
            preview: {
              consume: [{ kind: "iron_ore", amount: 4 }],
              power_required: 8,
              produce: [{ kind: "iron_ingot", amount: 3 }],
              byproducts: [],
            },
          },
        },
      },
      facts: {
        claim,
        factory: {
          factory_id: "factory-0",
          site_id: "site-0",
          builder_agent_id: "agent-0",
          site_location_id: "loc-0",
          input_ledger: "site:site-0",
        },
        first: settledFirst,
        electricity: 20,
        inputMaterials: { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 },
        agentMaterials: {},
        grants: [],
        allGrants: [],
        openPreviews: [{
          permitId: "permit-next",
          mode: "preview",
          contextOperationId: "preview:permit-next",
          context: { valid_until_tick: 100 },
          hasOriginal: false,
          selection: { kind: "schedule", selection: { factory: "factory-0", recipe: "recipe.smelter.iron_ingot", batches: 1 } },
        }],
        actionOriginals: [],
        tick: 20,
      },
    });

    const view = render(() => (
      <FirstSessionSmelterFocusCard
        locale="zh-CN"
        module={{ id: "factory-0", kind: "factory" }}
        source={source}
      />
    ));

    expect(view.getByTestId("smelter-focus-busy-status")).toHaveAttribute("role", "status");
    const submitBtn = view.getByTestId("smelter-focus-submit-next-batch");
    const stopBtn = view.getByTestId("smelter-focus-stop-from-quote");
    const refreshBtn = view.getByTestId("smelter-focus-readonly-refresh");
    expect(submitBtn).toHaveAttribute("aria-busy", "true");
    expect(stopBtn).toHaveAttribute("aria-busy", "true");
    expect(refreshBtn).toHaveAttribute("aria-busy", "true");

    const hintId = submitBtn.getAttribute("aria-describedby");
    expect(hintId).toBeTruthy();
    expect(document.getElementById(hintId)?.textContent).toContain("确认下一批投入与电力上限");

    setBusy(false);
    expect(view.queryByTestId("smelter-focus-busy-status")).toBeNull();
    const checkbox = within(view.getByTestId("smelter-focus-next-confirm-box")).getByRole("checkbox");
    fireEvent.click(checkbox);
    expect(submitBtn.getAttribute("aria-describedby")).toBeNull();
  });

  it("I38: multiple mounted AgentContextLite instances generate unique section heading IDs without DOM ID collisions", () => {
    const sampleModel = {
      kind: "agent",
      identity: { id: "agent-0", name: "Rover-0" },
      state: { kind: "executing", label: "Executing" },
      freshness: { kind: "current", label: "Current" },
      activity: { kind: "unavailable", surface: null },
      intent: { kind: "unavailable" },
    };

    const view = render(() => (
      <div>
        <AgentContextLite model={sampleModel} locale="zh-CN" />
        <AgentContextLite model={{ ...sampleModel, identity: { id: "agent-1", name: "Rover-1" } }} locale="zh-CN" />
      </div>
    ));

    const groups = [...view.container.querySelectorAll("[role='group'][aria-labelledby]")];
    expect(groups).toHaveLength(8);
    const labelIds = groups.map((g) => g.getAttribute("aria-labelledby"));
    expect(new Set(labelIds).size).toBe(8);
    for (const id of labelIds) {
      expect(view.container.querySelectorAll(`#${CSS.escape(id)}`)).toHaveLength(1);
    }
  });

  it("I39: AgentActivitySurface exposes polite live status and localizes Chinese operations/reasons while keeping English contract intact", () => {
    const zhDesc = describeAgentActivity({
      status: "blocked",
      operation: "resource_recovery",
      target: "Factory Alpha",
      reason: "insufficient_electricity",
    }, "zh-CN");
    expect(zhDesc.operation).toBe("资源恢复");
    expect(zhDesc.reason).toBe("电力不足");

    const enDesc = describeAgentActivity({
      status: "executing",
      operation: "recipe",
      target: "Factory Alpha",
      reason: null,
    }, "en");
    expect(enDesc.label).toBe("Executing Recipe");

    const view = render(() => (
      <AgentActivitySurface
        locale="zh-CN"
        activity={{
          status: "blocked",
          operation: "recipe",
          target: "Factory Alpha",
          reason: "insufficient electricity",
        }}
      />
    ));
    const surface = view.container.querySelector(".agent-activity");
    expect(surface).toHaveAttribute("role", "status");
    expect(surface).toHaveAttribute("aria-live", "polite");
    expect(surface.textContent).toContain("配方");
    expect(surface.textContent).toContain("电力不足");
  });

  it("I40: SubsurfaceDiscoverySurface localizes regional charter material and stack summaries in Chinese while preserving English tokens", () => {
    const gp = {
      subsurface_pocket_reveals: [
        {
          site_id: "site.alpha",
          reward_tier: "rich_ore_pocket",
          delivered_to_container: [{ kind: "iron_ore", amount: 6 }],
          held_in_output_buffer: [{ kind: "hardware_part", amount: 2 }],
        },
      ],
    };

    const zhView = render(() => (
      <SubsurfaceDiscoverySurface
        locale="zh-CN"
        regionalCharter={{ charter_id: "c1", material_kind: "alloy_plate", delivered_qty: 2, target_qty: 6, expires_at_tick: 120 }}
        core={{ state: { snapshot: { player_gameplay: gp, model: { locations: {} } } } }}
      />
    ));
    expect(zhView.container.querySelector("[data-regional-charter-chip]").textContent).toContain("合金板 2/6");
    expect(zhView.container.querySelector("[data-subsurface-delivered]").textContent).toContain("铁矿石");
    expect(zhView.container.querySelector("[data-subsurface-held]").textContent).toContain("五金构件");
    expect(zhView.container.textContent).not.toMatch(/\b(alloy_plate|iron_ore|hardware_part)\b/);
  });

  it("I41: IndustrialStarterOutcomeCard localizes revision, job, tick, and factory-owner electricity balance in Chinese", () => {
    const profile = normalizeIndustrialStarterProfile(
      {
        profile_id: "starter-industrial-smelter-to-assembler-v1",
        profile_revision: 2,
        status: "candidate_available",
        progression_effect: "open_assembler_candidate_only",
        next_action: "build_factory_assembler_mk1",
        evidence_class: "durable-milestone-backed",
        settled_outcome: {
          settlement_job_id: 9,
          settled_at: 33,
          settlement: {
            requester_agent_id: "starter-agent-0",
            accepted_batches: 1,
            consume: [{ kind: "iron_ore", amount: 4 }],
            produce: [{ kind: "iron_ingot", amount: 3 }],
            power_required: 8,
          },
        },
      },
      {
        first_product_settled: true,
        owner_electricity_balance: 68,
        active_power_plant_count: 1,
        stalled_power_plant_count: 0,
        active_miner_count: 1,
        gross_generation_per_tick: 12,
        active_recipe_power_demand_per_tick: 3,
        net_electricity_per_tick: 9,
        positive_net_self_sustaining: true,
        candidates: [],
      },
    );

    const view = render(() => <IndustrialStarterOutcomeCard profile={profile} locale={() => "zh-CN"} />);
    expect(view.container.textContent).toContain("版本 2");
    expect(view.container.textContent).toContain("作业 9 · 步 33");
    expect(view.container.textContent).toContain("工厂归属方电力余额 68");
    expect(view.container.textContent).not.toContain("owner Electricity");
    expect(view.container.textContent).not.toMatch(/\b(revision\s+2|job\s+9|tick\s+33)\b/);
  });

  it("I42: WorldFeedPanel removes raw world_feed/v1 wire token, sets role=alert on gap/unavailable notices, and localizes unknown Chinese event kind fallback", () => {
    const enLoading = render(() => (
      <WorldFeedPanel
        feed={() => ({ status: "loading", events: [] })}
        locale={() => "en"}
        tr={(_loc, _zh, en) => en}
      />
    ));
    expect(enLoading.container.textContent).toContain("Waiting for the world activity stream…");
    expect(enLoading.container.textContent).not.toContain("world_feed/v1");
    enLoading.unmount();

    const zhGap = render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "gap",
          gapReason: "cursor_gap",
          snapshotReloadRequired: true,
          events: [{ event_seq: 5, kind: "unmapped_custom_signal", summary: "未知环境脉冲", receipt_ref: null }],
        })}
        locale={() => "zh-CN"}
        tr={(_loc, zh) => zh}
      />
    ));
    const alertNode = zhGap.getByRole("alert");
    expect(alertNode.textContent).toContain("事件游标断档");
    expect(zhGap.container.textContent).toContain("世界更新");
    expect(zhGap.container.textContent).not.toContain("Unmapped Custom Signal");
  });
});
