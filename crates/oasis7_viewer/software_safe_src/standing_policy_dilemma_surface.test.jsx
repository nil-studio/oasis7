import { fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { createViewerLiveControlAndAuthProofModule } from "./viewer_live_control_and_auth_proof_module.js";
import { generateEphemeralEd25519Keypair, importSigningIdentity, setSigningIdentityLookup } from "./viewer_auth_crypto.js";

describe("StandingPolicyDilemmaSurface & sendAgencyControl", () => {
  it("exports sendAgencyControl from production legacy_core and signs current worldFeed reorgEpoch", async () => {
    const legacyCore = await import("./legacy_core.js");
    expect(typeof legacyCore.sendAgencyControl).toBe("function");
    const kp = await generateEphemeralEd25519Keypair(), id = await importSigningIdentity(kp.publicKey, kp.privateKey);
    setSigningIdentityLookup(() => id, () => 1);
    const sent = [], ws = { readyState: WebSocket.OPEN }, state = { auth: { available: true, playerId: "p1", publicKey: kp.publicKey, boundAgentId: "agent-1" }, worldFeed: { status: "ready", stale: false, worldId: "w-live", reorgEpoch: "7" } };
    const mod = createViewerLiveControlAndAuthProofModule({ state, getSocket: () => ws, nextRequestId: () => 9, nextAuthNonce: () => 4, sendJson: (f) => sent.push(f), render: () => {}, clone: (x) => x, ensureHostedPlayerAuthAvailable: async () => {}, ensureRegisteredPlayerSession: async () => {} });
    const res = await mod.sendAgencyControl("agent-1", { operation: "reconcile_original_request", policy_id: "pol-1", request_id: "req-7" });
    expect(res.ok).toBe(true); expect(sent[0].reorg_epoch).toBe(7); expect(sent[0].world_id).toBe("w-live"); expect(sent[0].request_id).not.toBe("sp-9");
  });

  it("revokes overlapping grants before install, confirms ack before resume, interrupts intents with digest, and preserves focus", async () => {
    const sendAgencyControl = vi.fn().mockResolvedValue({ ok: true }), sendAgentChat = vi.fn().mockReturnValueOnce({ ok: false, reason: "chat busy" }).mockReturnValueOnce({ ok: true });
    const [gp, setGp] = createSignal({
      standing_policies: [{ policy_id: "pol-1", revision: 2, target_scope: { object_id: "site-smelter", allowed_action_kinds: ["ScheduleRecipe"] } }],
      delegation_authorizations: [{ grant: { grant_id: "grant-old", object_id: "site-smelter", action_kinds: ["ScheduleRecipe"], revision: 3, revoked: false } }],
      primary_intent: { intent_id: "intent-9", request_digest: "dig-9" },
      dilemma_inbox: { window_completeness: "snapshot_fallback_with_gap", cards: [
        { card_id: "c1", escalation_cause: { priority_class: "prior_outcome_unknown", policy_id: "pol-1", blocking_request_id: "req-7", summary: "Unknown commit outcome" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [
          { kind: "reconcile_original_request", label: "Reconcile", action_ref: "standing_policy:reconcile:pol-1:req-7", creates_new_request_identity: false, allowed: true },
          { kind: "adjust_guardrail_once", label: "Illegal Retry", action_ref: "standing_policy:resume:pol-1", creates_new_request_identity: true, allowed: true },
        ] },
        { card_id: "c2", escalation_cause: { priority_class: "grant_or_budget_exhausted", policy_id: "pol-1", intent_id: "intent-9", target_object_id: "site-smelter", summary: "Grant exhausted" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [
          { kind: "renew_or_rebind_grant", label: "Renew", action_ref: "standing_policy:renew_grant:pol-1", creates_new_request_identity: true, allowed: true },
          { kind: "pause_policy_or_hold", label: "Interrupt", action_ref: "agency_control:interrupt_intent:intent-9", creates_new_request_identity: true, allowed: true },
          { kind: "clear_output_or_repair_factory", label: "Clear", action_ref: "gameplay:clear_or_repair:fac-9", creates_new_request_identity: true, allowed: true },
        ] },
      ] },
      starter_cognitive_folding: { owner_electricity: 42, foreground_materials: [{ kind: "smelter_slag", label: "Smelter Slag", amount: 3, is_byproduct: true }], secondary_drawer_default_collapsed: false, secondary_metrics: [{ metric_id: "liquid_oc", label: "Liquid OC", current_value: 0, attention_elevation: true, elevation_reason: "Grace period" }], pipeline_summary: { stages: [{ stage: "output_ready", count: 1, entries: [{ bucket: "settled_recipe_output", summary: "2 iron_ingot", receipt_id: "recipe_receipt:4" }] }] } },
    });
    const core = { get state() { return { snapshot: { player_gameplay: gp() } }; }, sendAgencyControl, sendAgentChat };
    const { container } = render(() => <><StandingPolicyDilemmaSurface core={core} agentId="agent-1" locale="en" /><textarea id="agent-chat-message" /></>);
    const chatInput = container.querySelector("#agent-chat-message"); chatInput.focus();
    const c1Btns = container.querySelectorAll("[data-dilemma-card='c1'] [data-dilemma-option]"); expect(c1Btns.length).toBe(1);
    await fireEvent.click(c1Btns[0]);
    expect(sendAgencyControl).toHaveBeenCalledWith("agent-1", { operation: "reconcile_original_request", policy_id: "pol-1", request_id: "req-7" }, null, { awaitAck: true });
    sendAgencyControl.mockClear(); sendAgencyControl.mockResolvedValueOnce({ ok: true }).mockResolvedValueOnce({ ok: false, reason: "install denied" });
    await fireEvent.click(container.querySelector("[data-dilemma-card='c2'] [data-dilemma-option='renew_or_rebind_grant']"));
    await Promise.resolve();
    expect(sendAgencyControl).toHaveBeenCalledTimes(2);
    expect(sendAgencyControl.mock.calls[0][1]).toEqual({ operation: "revoke_delegation", grant_id: "grant-old", expected_revision: 3 });
    expect(sendAgencyControl.mock.calls[1][1].operation).toBe("install_delegation");
    sendAgencyControl.mockClear(); sendAgencyControl.mockResolvedValue({ ok: true });
    await fireEvent.click(container.querySelector("[data-dilemma-card='c2'] [data-dilemma-option='pause_policy_or_hold']"));
    expect(sendAgencyControl.mock.calls[0][1]).toMatchObject({ operation: "interrupt_pending_intent", intent_id: "intent-9", request_digest: "dig-9" });
    await fireEvent.click(container.querySelector("[data-dilemma-card='c2'] [data-dilemma-option='clear_output_or_repair_factory']"));
    expect(sendAgentChat).toHaveBeenCalledWith("agent-1", "Transfer output to clear container or maintain durability on fac-9");
    expect(container.querySelector("[data-dilemma-error]")?.textContent).toContain("chat busy");
    setGp({ ...gp(), starter_cognitive_folding: { ...gp().starter_cognitive_folding, owner_electricity: 39 } });
    expect(document.activeElement).toBe(chatInput);
    await fireEvent.click(container.querySelector("[data-pipeline-stage='output_ready']"));
    expect(container.textContent).toContain("recipe_receipt:4");
  });
});
