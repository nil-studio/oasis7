import { fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { PreFlightIntentEchoCard } from "./preflight_intent_echo_card.jsx";
import {
  deriveLiveWorldRevision,
  detectFineGrainActionTranslation,
  isEchoStale,
  resolvePreFlightEchoView,
} from "./preflight_intent_echo_model.js";
import { AgentChatOwnerControls } from "./agent_chat_owner_controls.jsx";

function makeEcho(posture, maxBatch, floor, rev = 10) {
  return {
    evaluated_at_world_revision: rev,
    stale_if_world_revision_past: rev,
    caller_is_authorized_owner: true,
    risk_posture: posture,
    resolved_guardrails: {
      electricity_floor: floor,
      max_batch_per_job: maxBatch,
      max_transit_loss_bps: posture === "halt_on_risk" ? 0 : posture === "balanced" ? 500 : 1500,
      min_durability_ppm: posture === "halt_on_risk" ? 500000 : posture === "balanced" ? 200000 : 50000,
    },
    primary_goal_line: { zh_cn: "目标：mine_ore", en_us: "Goal: mine_ore" },
    guardrail_ceiling_line: {
      zh_cn: `边界：保留电量 >= ${floor}，单批 <= ${maxBatch}`,
      en_us: `Ceiling: electricity >= ${floor}, max batch <= ${maxBatch}`,
    },
    posture_disposition_line: {
      zh_cn: `倾向：${posture}`,
      en_us: `Posture: ${posture}`,
    },
    readiness: { phase: "draft_preview_only", mutates_world_state: false },
  };
}

describe("PreFlightIntentEchoCard", () => {
  it("toggles posture pills without submitting, renders inline translation, marks draft/stale, and keeps IME focus", async () => {
    const sendAgentChat = vi.fn();
    const sendAgencyControl = vi.fn();
    const sendGameplayAction = vi.fn();
    const onPostureChange = vi.fn();
    const [draft, setDraft] = createSignal("");
    const [rev, setRev] = createSignal(10);
    const gp = {
      preflight_intent_echo: makeEcho("balanced", 4, 15, 10),
      preflight_intent_echo_presets: {
        halt_on_risk: makeEcho("halt_on_risk", 2, 30, 10),
        balanced: makeEcho("balanced", 4, 15, 10),
        sprint_to_cap: makeEcho("sprint_to_cap", 16, 5, 10),
      },
    };
    const core = {
      get state() {
        return { snapshot: { player_gameplay: gp }, chatDraft: { message: draft() } };
      },
      sendAgentChat,
      sendAgencyControl,
      sendGameplayAction,
    };
    const { container } = render(() => (
      <>
        <PreFlightIntentEchoCard
          core={core}
          locale="en"
          draftText={draft()}
          liveWorldRevision={rev()}
          onPostureChange={onPostureChange}
        />
        <textarea id="agent-chat-message" />
      </>
    ));
    const input = container.querySelector("#agent-chat-message");
    input.focus();

    expect(container.querySelector("[data-preflight-draft-badge]").textContent).toContain("draft != submitted != applied");
    expect(container.querySelector("[data-preflight-guardrail-ceiling]").textContent).toContain("max batch <= 4");
    expect(container.querySelector("[data-preflight-stale-badge]")).toBeNull();

    await fireEvent.click(container.querySelector("[data-preflight-posture-pill='sprint_to_cap']"));
    expect(container.querySelector("[data-preflight-guardrail-ceiling]").textContent).toContain("max batch <= 16");
    expect(onPostureChange).toHaveBeenCalledWith(expect.objectContaining({ posture: "sprint_to_cap" }));
    expect(document.activeElement).toBe(input);

    setDraft("walk to (3, 4) and smelt iron_ingot");
    expect(container.querySelector("[data-preflight-translation-hint]").textContent).toContain("refine_iron_ingot");
    expect(container.querySelector("[data-preflight-primary-goal]").textContent).toContain("refine_iron_ingot");

    setRev(12);
    expect(container.querySelector("[data-preflight-stale-badge]").textContent).toContain("Stale preview");
    expect(container.querySelector("[data-preflight-intent-echo]").getAttribute("data-preflight-stale")).toBe("1");

    expect(sendAgentChat).not.toHaveBeenCalled();
    expect(sendAgencyControl).not.toHaveBeenCalled();
    expect(sendGameplayAction).not.toHaveBeenCalled();
  });

  it("reflects ordinary draft goal text, derives live revision from worldFeed.events, and passes posture guardrails on resume", async () => {
    const sendAgencyControl = vi.fn().mockResolvedValue({ ok: true });
    const gp = {
      standing_policies: [{ policy_id: "pol-1", revision: 2, bound_grant_id: "g-1", status: { status: "paused_by_owner" }, guardrails: { electricity_floor: 10, max_batch_per_job: 4, max_transit_loss_bps: 500, min_durability_ppm: 200000 } }],
      delegation_authorizations: [{ remaining_units: 50, grant: { grant_id: "g-1", valid_from_tick: 0, valid_until_tick: 500, revoked: false } }],
      preflight_intent_echo: makeEcho("balanced", 4, 15, 10),
      preflight_intent_echo_presets: {
        halt_on_risk: makeEcho("halt_on_risk", 2, 30, 10),
        balanced: makeEcho("balanced", 4, 15, 10),
        sprint_to_cap: makeEcho("sprint_to_cap", 16, 5, 10),
      },
    };
    const core = {
      state: { logicalTime: 10, worldFeed: { events: [{ event_seq: 9 }, { event_seq: 14 }] }, snapshot: { player_gameplay: gp }, chatDraft: { message: "build a solar station" } },
      sendAgencyControl,
    };
    const ordinary = resolvePreFlightEchoView(gp, { draftText: "build a solar station", liveWorldRevision: deriveLiveWorldRevision(core), locale: "en" });
    expect(ordinary.primaryGoalLine).toBe("Primary goal: build a solar station");
    expect(ordinary.translationNote).toBe("");
    expect(ordinary.isStale).toBe(true);
    expect(deriveLiveWorldRevision(core)).toBe(14);
    expect(detectFineGrainActionTranslation("走到坐标 (10,2) 挖矿").supported_agency_class).toBe("mine_ore");
    expect(detectFineGrainActionTranslation("build a solar station")).toBeNull();
    expect(isEchoStale({ stale_if_world_revision_past: 5 }, 5)).toBe(false);
    expect(isEchoStale({ stale_if_world_revision_past: 5 }, 6)).toBe(true);
    expect(resolvePreFlightEchoView({}, { locale: "zh-CN" })).toBeNull();

    const { container } = render(() => <AgentChatOwnerControls core={core} agentId="agent-1" locale="en" draftText="build a solar station" />);
    await fireEvent.click(container.querySelector("[data-preflight-posture-pill='halt_on_risk']"));
    expect(sendAgencyControl).not.toHaveBeenCalled();
    await fireEvent.click(container.querySelector("[data-resume-standing-policy='pol-1']"));
    expect(sendAgencyControl).toHaveBeenCalledWith(
      "agent-1",
      expect.objectContaining({
        operation: "resume_standing_policy",
        policy_id: "pol-1",
        updated_guardrails: expect.objectContaining({ max_batch_per_job: 2, electricity_floor: 30 }),
      }),
      null,
      { awaitAck: true },
    );
  });

  it("forwards candidateGuardrails when renewing an expired grant and resuming a policy", async () => {
    const sendAgencyControl = vi.fn().mockResolvedValue({ ok: true, response: { data: { authorization: { grant: { revision: 2 } } } } });
    const gp = {
      standing_policies: [{ policy_id: "pol-exp", revision: 3, bound_grant_id: "g-exp", status: { status: "paused_by_owner" }, target_scope: { object_id: "site-1", allowed_action_kinds: ["ScheduleRecipe"] }, guardrails: { electricity_floor: 10, max_batch_per_job: 4, max_transit_loss_bps: 500, min_durability_ppm: 200000 } }],
      delegation_authorizations: [{ remaining_units: 0, grant: { grant_id: "g-exp", object_id: "site-1", action_kinds: ["ScheduleRecipe"], revision: 1, valid_from_tick: 0, valid_until_tick: 5, limit_units: 10, revoked: false } }],
      preflight_intent_echo: makeEcho("balanced", 4, 15, 10),
      preflight_intent_echo_presets: {
        halt_on_risk: makeEcho("halt_on_risk", 2, 30, 10),
        balanced: makeEcho("balanced", 4, 15, 10),
        sprint_to_cap: makeEcho("sprint_to_cap", 16, 5, 10),
      },
    };
    const core = { state: { logicalTime: 20, snapshot: { player_gameplay: gp }, chatDraft: { message: "" } }, sendAgencyControl };
    const { container } = render(() => <AgentChatOwnerControls core={core} agentId="agent-1" locale="en" draftText="" />);
    await fireEvent.click(container.querySelector("[data-preflight-posture-pill='sprint_to_cap']"));
    await fireEvent.click(container.querySelector("[data-resume-standing-policy='pol-exp']"));
    await Promise.resolve();
    expect(sendAgencyControl).toHaveBeenCalledWith(
      "agent-1",
      expect.objectContaining({
        operation: "resume_standing_policy",
        policy_id: "pol-exp",
        updated_guardrails: expect.objectContaining({ max_batch_per_job: 16, electricity_floor: 5 }),
      }),
      null,
      { awaitAck: true },
    );
  });
});
