import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FactoryCapabilityBackpressureCard } from "./factory_capability_backpressure_card.jsx";
import { createViewerFeedbackModule, deriveFactoryCapabilityBackpressureView } from "./viewer_feedback_module.js";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";

describe("FactoryCapabilityBackpressureCard", () => {
  afterEach(() => {
    cleanup();
  });

  it("derives structured localized view through buildGameplaySummary and dispatches dual clearance actions in zh and en", () => {
    const onAction = vi.fn();
    const reg = {
      mounted_slots: {
        s1: {
          slot_id: "s1",
          kind: "logistics_drone",
          remaining_service_units: 2,
          status: { state: "active" },
          host_target: { target_kind: "site", site_id: "site-assembler" },
        },
        s2: {
          slot_id: "s2",
          kind: "logistics_drone",
          remaining_service_units: 0,
          status: { state: "retired" },
          host_target: { target_kind: "site", site_id: "site-assembler" },
        },
        s3: {
          slot_id: "s3",
          kind: "module_rack",
          remaining_service_units: 4294967295,
          status: { state: "active" },
          host_target: { target_kind: "factory", factory_id: "factory.assembler.mk1" },
        },
      },
      output_container_specs: {
        "factory.assembler.mk1": { max_distinct_slots: 4, per_kind_capacity: { slag: 12 } },
      },
    };
    const state = {
      uiLocale: "zh",
      auth: {},
      snapshot: {
        model: { agents: { a0: {} }, locations: { l0: {} } },
        runtime_snapshot: {
          state: {
            module_states: {
              "m4.capability_backpressure.v1": Array.from(new TextEncoder().encode(JSON.stringify(reg))),
            },
            factories: {
              "factory.assembler.mk1": {
                factory_id: "factory.assembler.mk1",
                site_id: "site-assembler",
                output_ledger: "site:site-assembler",
                spec: { recipe_slots: 1 },
              },
            },
            material_ledgers: { "site:site-assembler": { slag: 12 } },
          },
        },
        player_gameplay: {
          available_actions: [
            {
              action_id: "clear_byproduct_to_sink:factory.assembler.mk1:slag:12",
              label: "[BACKPRESSURE] Clear slag × 12",
              protocol_action: "gameplay_action.submit",
              target_agent_id: "a0",
            },
            {
              action_id: "build_factory_assembler_mk1_slag_backfill",
              label: "Backfill 8 slag & build Assembler MK1",
              protocol_action: "gameplay_action.submit",
              target_agent_id: "a0",
            },
          ],
        },
      },
    };
    const summary = createViewerFeedbackModule({
      clone: (v) => structuredClone(v),
      feedbackBadgeClass: () => "badge",
      hostedActionPolicy: () => ({ allowed: true }),
      isAgentVisibleToCurrentSession: () => true,
      isLocaleZh: (l) => String(l).startsWith("zh"),
      localeText: (_l, zh) => zh,
      state,
    }).buildGameplaySummary("zh");

    const { container, getByTestId, unmount } = render(() => (
      <FactoryCapabilityBackpressureCard
        view={summary.factoryCapabilityBackpressure}
        actions={summary.availableActions}
        locale="zh"
        onAction={onAction}
      />
    ));

    expect(getByTestId("viewer-factory-capability-backpressure-card")).toHaveAttribute(
      "aria-label",
      "终端能力挂载与副产背压出清",
    );
    for (const tok of [
      "1 → 2",
      "物流无人机 · 剩余次数 2 · 生效中",
      "物流无人机 · 剩余次数 0 · 已退役",
      "炉渣: 12/12 [已满]",
      "炉渣 × 12 · 耗电 6",
      "炉渣 × 8 → 抵扣 2 结构框架",
    ]) {
      expect(container.textContent).toContain(tok);
    }
    expect(container.textContent).not.toContain("已退役 Retired");
    expect(container.textContent).not.toContain("service_units=");
    expect(container.textContent).not.toContain("Electricity=");

    fireEvent.click(getByTestId("capability-btn-clear-sink"));
    fireEvent.click(getByTestId("capability-btn-slag-backfill"));
    expect(onAction.mock.calls.map((c) => c[0].actionId)).toEqual([
      "clear_byproduct_to_sink:factory.assembler.mk1:slag:12",
      "build_factory_assembler_mk1_slag_backfill",
    ]);
    unmount();

    const enView = render(() => (
      <FactoryCapabilityBackpressureCard
        view={summary.factoryCapabilityBackpressure}
        actions={summary.availableActions}
        locale="en"
        onAction={onAction}
      />
    ));
    assertSurfaceInvariants(enView.container, { locale: "en-US" });
    for (const tok of [
      "Output Container Full",
      "Logistics drone · Uses left 2 · Active",
      "Logistics drone · Uses left 0 · Retired",
      "Slag: 12/12 [Full]",
      "Slag × 12 · Power 6",
      "Slag × 8 → -2 structural frames",
    ]) {
      expect(enView.container.textContent).toContain(tok);
    }
    enView.unmount();

    const slotFull = deriveFactoryCapabilityBackpressureView(
      {
        runtime_snapshot: {
          state: {
            module_states: {
              "m4.capability_backpressure.v1": JSON.stringify({
                output_container_specs: {
                  "factory.smelter.mk1": {
                    max_distinct_slots: 4,
                    per_kind_capacity: { iron_ingot: 24, copper_wire: 24, polymer_resin: 16, alloy_plate: 16 },
                  },
                },
              }),
            },
            factories: {
              "factory.smelter.mk1": {
                factory_id: "factory.smelter.mk1",
                site_id: "site-smelter",
                input_ledger: "site:site-smelter",
                output_ledger: "site:site-smelter",
                spec: { tags: ["smelter"], recipe_slots: 2 },
              },
            },
            material_ledgers: { "site:site-smelter": { iron_ingot: 1, copper_wire: 1, polymer_resin: 1 } },
            pending_recipe_jobs: {
              j1: {
                factory_id: "factory.smelter.mk1",
                output_ledger: "site:site-smelter",
                produce: [{ kind: "alloy_plate", amount: 1 }],
                byproducts: [],
              },
            },
          },
        },
      },
      {},
    );
    expect(slotFull).toMatchObject({ distinct_slots_used: 4, is_backpressured: true });
  });

  it("stays hidden when no capability or backpressure signals are published", () => {
    const { container } = render(() => (
      <FactoryCapabilityBackpressureCard actions={[{ actionId: "advance_step", label: "Step" }]} locale="en" />
    ));
    expect(container.querySelector("[data-testid='viewer-factory-capability-backpressure-card']")).toBeNull();
  });
});
