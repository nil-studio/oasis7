import { fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";

describe("StandingPolicyDilemmaSurface", () => {
  it("enforces sole ReconcileOriginalRequest CTA on prior_outcome_unknown, preserves chat input focus, and expands folding stages", async () => {
    const sendAgencyControl = vi.fn().mockResolvedValue({});
    const [gp, setGp] = createSignal({
      standing_policies: [{ policy_id: "pol-1", revision: 2 }],
      dilemma_inbox: {
        window_completeness: "snapshot_fallback_with_gap",
        cards: [{
          card_id: "c1",
          escalation_cause: { priority_class: "prior_outcome_unknown", policy_id: "pol-1", blocking_request_id: "req-7", summary: "Unknown commit outcome" },
          settled_progress_summary: { settled_output_stacks: [] },
          verified_options: [
            { kind: "reconcile_original_request", label: "Reconcile", action_ref: "standing_policy:reconcile:pol-1:req-7", creates_new_request_identity: false, allowed: true },
            { kind: "adjust_guardrail_once", label: "Illegal Retry", action_ref: "standing_policy:resume:pol-1", creates_new_request_identity: true, allowed: true },
          ],
        }],
      },
      starter_cognitive_folding: {
        owner_electricity: 42,
        foreground_materials: [{ kind: "smelter_slag", label: "Smelter Slag", amount: 3, is_byproduct: true }],
        secondary_drawer_default_collapsed: false,
        secondary_metrics: [{ metric_id: "liquid_oc", label: "Liquid OC", current_value: 0, attention_elevation: true, elevation_reason: "Grace period" }],
        pipeline_summary: { stages: [{ stage: "output_ready", count: 1, entries: [{ bucket: "settled_recipe_output", summary: "2 iron_ingot", receipt_id: "recipe_receipt:4" }] }] },
      },
    });
    const core = { get state() { return { snapshot: { player_gameplay: gp() } }; }, sendAgencyControl };
    const { container } = render(() => <>
      <StandingPolicyDilemmaSurface core={core} agentId="agent-1" locale="en" />
      <textarea id="agent-chat-message" />
    </>);
    const chatInput = container.querySelector("#agent-chat-message");
    chatInput.focus();
    expect(document.activeElement).toBe(chatInput);
    expect(container.querySelector("[data-dilemma-window-gap='1']")).not.toBeNull();
    const btns = container.querySelectorAll("[data-dilemma-option]");
    expect(btns.length).toBe(1);
    expect(btns[0].getAttribute("data-dilemma-reconcile-only")).toBe("1");
    await fireEvent.click(btns[0]);
    expect(sendAgencyControl).toHaveBeenCalledWith("agent-1", { operation: "reconcile_original_request", policy_id: "pol-1", request_id: "req-7" });
    setGp({ ...gp(), starter_cognitive_folding: { ...gp().starter_cognitive_folding, owner_electricity: 39 } });
    expect(document.activeElement).toBe(chatInput);
    expect(container.querySelector("[data-byproduct-material='1']")).not.toBeNull();
    expect(container.querySelector("details[data-starter-secondary-drawer]").open).toBe(true);
    await fireEvent.click(container.querySelector("[data-pipeline-stage='output_ready']"));
    expect(container.textContent).toContain("recipe_receipt:4");
  });
});
