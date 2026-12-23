import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { AgentChatOwnerControls } from "./agent_chat_owner_controls.jsx";
import {
  formatReadableAgencyActionLabel,
  resolveHarvestUnpackView,
  resolveOutcomeDispatchView,
  shouldRenderHarvestAboveSafety,
} from "./outcome_dispatch_model.js";

function makeFixture(yielded) {
  return {
    dilemma_inbox: {
      window_completeness: "complete_since_ack",
      cards: yielded ? [{
        card_id: "card-1",
        escalation_cause: {
          priority_class: "prior_outcome_unknown",
          policy_id: "pol-1",
          summary: "Prior outcome unknown; reconcile before resume.",
        },
        options: [{ option_id: "rec", kind: "reconcile_original_request", label: "Reconcile", allowed: true, action_ref: "standing_policy:reconcile:pol-1:req-1" }],
      }] : [],
    },
    harvest_unpack_header: {
      display_priority: yielded ? "deferred_behind_safety_reconciliation" : "top_harvest_first",
      yielded_to_safety_reconciliation: yielded,
      window_completeness: "complete_since_ack",
      last_acknowledged_seq: 4,
      net_outcome_stacks: [{ kind: "iron_ingot", amount: 3 }],
      revealed_subsurface_count: 1,
      relief_beacon_ack_count: 0,
      headline: { zh_cn: "离线已结算 1 条回执", en_us: "Settled 1 receipt since ack" },
    },
    latest_outcome_dispatch: {
      receipt_id: "recipe_receipt:77",
      primary_causal_pivot: "guardrail_saved_asset",
      net_outcome_stacks: [{ kind: "iron_ingot", amount: 3 }],
      headline: { zh_cn: "已结算：iron_ingot +3", en_us: "Settled: iron_ingot +3" },
      causal_pivot_line: { zh_cn: "关键转折：硬护栏及时停机", en_us: "Causal pivot: hard guardrail halted" },
      policy_credit: { summary: { zh_cn: "已保住电量 +20", en_us: "+20 electricity preserved" } },
      posture_tradeoff: { summary: { zh_cn: "预期回压代价交换", en_us: "Expected backpressure tradeoff" } },
    },
  };
}

describe("OutcomeDispatchSurface and harvest precedence", () => {
  it("renders HarvestUnpackHeader above dilemma surface when top_harvest_first", () => {
    const core = { state: { snapshot: { player_gameplay: makeFixture(false) } } };
    const { container } = render(() => <AgentChatOwnerControls core={core} agentId="agent-1" locale="en" />);
    const header = container.querySelector("[data-harvest-unpack-header]");
    expect(header.getAttribute("data-harvest-priority")).toBe("top_harvest_first");
    expect(header.getAttribute("data-harvest-yielded")).toBe("0");
    expect(container.querySelector("[data-outcome-policy-credit]").textContent).toContain("+20 electricity");
    expect(container.querySelector("[data-outcome-posture-tradeoff]").textContent).toContain("backpressure");
  });

  it("defers HarvestUnpackHeader strictly below StandingPolicyDilemmaSurface when safety reconciliation is active", () => {
    const gp = makeFixture(true);
    const core = { state: { snapshot: { player_gameplay: gp } } };
    expect(shouldRenderHarvestAboveSafety(resolveHarvestUnpackView(gp, "en"))).toBe(false);
    expect(resolveOutcomeDispatchView(gp, "en").receiptId).toBe("recipe_receipt:77");
    const { container } = render(() => <AgentChatOwnerControls core={core} agentId="agent-1" locale="en" />);
    const dilemma = container.querySelector("[data-dilemma-inbox-surface]");
    const header = container.querySelector("[data-harvest-unpack-header]");
    expect(Boolean(dilemma && header)).toBe(true);
    expect(dilemma.compareDocumentPosition(header) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("humanizes raw machine action identifiers into readable labels", () => {
    expect(formatReadableAgencyActionLabel("Queue build_factory_smelter_mk1", "en")).toBe("Queue Smelter Mk1 Construction");
    expect(formatReadableAgencyActionLabel("m4_factory_miner_mk1", "en")).toBe("Build Miner Mk1 Facility");
    expect(formatReadableAgencyActionLabel("ClearByproductToSink", "zh-CN")).toBe("清理副产物至处置槽");
    expect(formatReadableAgencyActionLabel("BackfillSlagSubgrade", "en")).toBe("Backfill Slag Subgrade");
    expect(formatReadableAgencyActionLabel("Build smelter mk1", "en")).toBe("Build smelter mk1");
  });
});
