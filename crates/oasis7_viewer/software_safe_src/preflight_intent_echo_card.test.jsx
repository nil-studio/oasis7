import { fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { PreFlightIntentEchoCard } from "./preflight_intent_echo_card.jsx";
import {
  detectFineGrainActionTranslation,
  isEchoStale,
  resolvePreFlightEchoView,
} from "./preflight_intent_echo_model.js";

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

  it("handles fine-grain Chinese/English hints and stale checks purely", () => {
    expect(detectFineGrainActionTranslation("走到坐标 (10,2) 挖矿").supported_agency_class).toBe("mine_ore");
    expect(detectFineGrainActionTranslation("build a solar station")).toBeNull();
    expect(isEchoStale({ stale_if_world_revision_past: 5 }, 5)).toBe(false);
    expect(isEchoStale({ stale_if_world_revision_past: 5 }, 6)).toBe(true);
    expect(resolvePreFlightEchoView({}, { locale: "zh-CN" })).toBeNull();
  });
});
