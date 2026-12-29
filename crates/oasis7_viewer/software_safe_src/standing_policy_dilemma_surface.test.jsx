import { fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";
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

  it("preserves exact grant scope, scopes factory clearance to target factory, resumes paused policies, and keeps focus", async () => {
    const sendAgencyControl = vi.fn().mockResolvedValue({ ok: true }), sendControl = vi.fn(), sendGameplayAction = vi.fn().mockReturnValue({ ok: true });
    const [gp, setGp] = createSignal({
      available_actions: [{ action_id: "clear_byproduct_to_sink:factory.smelter.mk1:slag:2", disabled_reason: null }, { action_id: "clear_byproduct_to_sink:factory.assembler.mk1:scrap:1", disabled_reason: null }],
      standing_policies: [{ policy_id: "pol-paused", revision: 4, bound_grant_id: "grant-healthy", status: { status: "paused_by_owner" }, target_scope: { object_id: "site-smelter", allowed_action_kinds: ["TransferMaterial"] } }],
      delegation_authorizations: [
        { remaining_units: 0, grant: { grant_id: "grant-move", object_id: "site-smelter", action_kinds: ["MoveAgent"], revision: 3, valid_from_tick: 0, valid_until_tick: 100, limit_units: 40, revoked: false } },
        { remaining_units: 80, grant: { grant_id: "grant-healthy", object_id: "site-smelter", action_kinds: ["TransferMaterial"], revision: 1, valid_from_tick: 0, valid_until_tick: 500, limit_units: 100, revoked: false } },
      ],
      primary_intent: { intent_id: "intent-9", request_digest: "dig-9", status: "blocked" },
      dilemma_inbox: { window_completeness: "snapshot_fallback_with_gap", cards: [
        { card_id: "c1", escalation_cause: { priority_class: "prior_outcome_unknown", policy_id: "pol-1", blocking_request_id: "req-7", summary: "Unknown commit outcome" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [{ kind: "reconcile_original_request", label: "Reconcile", action_ref: "standing_policy:reconcile:pol-1:req-7", creates_new_request_identity: false, allowed: true }, { kind: "adjust_guardrail_once", label: "Illegal Retry", action_ref: "standing_policy:resume:pol-1", creates_new_request_identity: true, allowed: true }] },
        { card_id: "c2", escalation_cause: { priority_class: "grant_or_budget_exhausted", intent_id: "intent-9", target_object_id: "site-smelter", summary: "Move grant exhausted" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [{ option_id: "renew_grant:grant-move", kind: "renew_or_expand_grant", label: "Renew", action_ref: "agency_control:install_delegation:site-smelter", creates_new_request_identity: true, allowed: true }, { kind: "clear_output_or_repair_factory", label: "Clear Assembler", action_ref: "gameplay:clear_or_repair:factory.assembler.mk1", creates_new_request_identity: true, allowed: true }, { kind: "hold_and_keep_settled_output", label: "Hold Factory", action_ref: "gameplay:hold_factory:fac-idle", creates_new_request_identity: false, allowed: true }] },
      ] },
      starter_cognitive_folding: { owner_electricity: 42, foreground_materials: [{ kind: "smelter_slag", label: "Smelter Slag", amount: 3, is_byproduct: true }], secondary_drawer_default_collapsed: false, secondary_metrics: [{ metric_id: "liquid_oc", label: "Liquid OC", current_value: 0, attention_elevation: true, elevation_reason: "Grace period" }], pipeline_summary: { stages: [{ stage: "output_ready", count: 1, entries: [{ bucket: "settled_recipe_output", summary: "2 iron_ingot", receipt_id: "recipe_receipt:4" }] }] } },
    });
    const core = { get state() { return { logicalTime: 10, snapshot: { player_gameplay: gp() } }; }, sendAgencyControl, sendControl, sendGameplayAction };
    const { container } = render(() => <><StandingPolicyDilemmaSurface core={core} agentId="agent-1" locale="en" /><textarea id="agent-chat-message" /></>);
    const chatInput = container.querySelector("#agent-chat-message"); chatInput.focus();
    expect(container.querySelectorAll("[data-dilemma-card='c1'] [data-dilemma-option]").length).toBe(1);
    await fireEvent.click(container.querySelector("[data-dilemma-card='c2'] [data-dilemma-option='renew_or_expand_grant']")); await Promise.resolve();
    expect(sendAgencyControl.mock.calls[0][1]).toEqual({ operation: "revoke_delegation", grant_id: "grant-move", expected_revision: 3 });
    expect(sendAgencyControl.mock.calls[1][1]).toMatchObject({ operation: "install_delegation", object_id: "site-smelter", action_kinds: ["MoveAgent"] });
    await fireEvent.click(container.querySelector("[data-dilemma-card='c2'] [data-dilemma-option='clear_output_or_repair_factory']"));
    expect(sendGameplayAction).toHaveBeenCalledWith(expect.objectContaining({ action_id: "clear_byproduct_to_sink:factory.assembler.mk1:scrap:1" }));
    sendGameplayAction.mockClear();
    setGp({ ...gp(), dilemma_inbox: { ...gp().dilemma_inbox, cards: [{ card_id: "c3", escalation_cause: { priority_class: "output_container_or_durability_blocked", trigger_kind: "durability_exhausted", target_object_id: "factory.assembler.mk1", summary: "Assembler worn" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [{ kind: "clear_output_or_repair_factory", label: "Repair Assembler", action_ref: "gameplay:clear_or_repair:factory.assembler.mk1", creates_new_request_identity: true, allowed: true }] }] } });
    await fireEvent.click(container.querySelector("[data-dilemma-card='c3'] [data-dilemma-option='clear_output_or_repair_factory']"));
    expect(sendGameplayAction).not.toHaveBeenCalled();
    expect(container.querySelector("[data-dilemma-error]")?.textContent).toContain("factory.assembler.mk1");
    sendAgencyControl.mockClear();
    await fireEvent.click(container.querySelector("[data-resume-standing-policy='pol-paused']"));
    expect(sendAgencyControl).toHaveBeenCalledWith("agent-1", { operation: "resume_standing_policy", policy_id: "pol-paused", expected_policy_revision: 4, blocker_cleared_ack: true }, null, { awaitAck: true });
    setGp({ ...gp(), starter_cognitive_folding: { ...gp().starter_cognitive_folding, owner_electricity: 39 } });
    expect(document.activeElement).toBe(chatInput);
  });

  it("renders suppressed fleet dilemma digest footer only when present and highlights near_idle_reclaim without exceeding 2 cards", () => {
    const [gp, setGp] = createSignal({
      dilemma_inbox: {
        window_completeness: "complete",
        total_pending_dilemmas: 1,
        cards: [{ card_id: "c1", escalation_cause: { priority_class: "guardrail_breached", summary: "Card 1" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [] }],
      },
    });
    const core = { get state() { return { logicalTime: 10, snapshot: { player_gameplay: gp() } }; } };
    const { container } = render(() => <StandingPolicyDilemmaSurface core={core} agentId="agent-1" locale="en" />);
    expect(container.querySelector("[data-fleet-dilemma-digest]")).toBeNull();
    setGp({
      dilemma_inbox: {
        window_completeness: "complete",
        total_pending_dilemmas: 4,
        total_suppressed_count: 2,
        cards: [
          { card_id: "c1", escalation_cause: { priority_class: "prior_outcome_unknown", summary: "Card 1" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [] },
          { card_id: "c2", escalation_cause: { priority_class: "guardrail_breached", summary: "Card 2" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [] },
          { card_id: "c3", escalation_cause: { priority_class: "guardrail_breached", summary: "Card 3" }, settled_progress_summary: { settled_output_stacks: [] }, verified_options: [] },
        ],
        suppressed_fleet_dilemma_digest: [
          { agent_id: "agent-2", display_callsign_or_id: "R2", priority_class: "guardrail_breached", count: 1, near_idle_reclaim: true },
          { agent_id: "agent-3", display_callsign_or_id: "R3", priority_class: "guardrail_breached", count: 1, near_idle_reclaim: false },
        ],
      },
    });
    expect(container.querySelectorAll("[data-dilemma-card]").length).toBe(2);
    expect(container.querySelector("[data-fleet-suppressed-count]")?.getAttribute("data-fleet-suppressed-count")).toBe("2");
    expect(container.querySelector("[data-fleet-digest-item='agent-2']")?.getAttribute("data-near-idle-reclaim")).toBe("1");
    expect(container.querySelector("[data-fleet-digest-item='agent-3']")?.getAttribute("data-near-idle-reclaim")).toBe("0");
    assertSurfaceInvariants(container, { locale: "en-US" });
  });
});
