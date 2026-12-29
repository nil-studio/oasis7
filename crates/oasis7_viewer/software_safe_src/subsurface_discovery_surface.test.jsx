import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { OutcomeDispatchCard, HarvestUnpackHeader } from "./outcome_dispatch_surface.jsx";
import { assertSurfaceInvariants } from "./test_support/surface_invariants.js";
import {
  resolveHarvestUnpackView,
  resolveOutcomeDispatchView,
  resolveSubsurfaceDiscoverySummary,
} from "./outcome_dispatch_model.js";
import {
  SETTLED_LANDMARK_STAMP_BITS,
  deriveSettledLandmarkStampBits,
  describeSettledLandmarkStamps,
} from "./pixel_world_settled_landmark_stamps.js";

const BANNED_EMOTION_TERMS = ["感激", "忠诚", "委屈", "抱歉", "开心", "grateful", "loyal", "sorry"];

describe("Subsurface discovery projection and settled landmark stamp parity", () => {
  it("keeps unrevealed site masks neutral with zero hidden oracle leakage", () => {
    const gp = {
      subsurface_site_masks: {
        "site.beta": { unrevealed_subsurface_layer: true },
      },
    };
    const summary = resolveSubsurfaceDiscoverySummary(gp, "zh-CN");
    expect(summary.revealedCount).toBe(0);
    expect(summary.maskedSiteIds).toEqual(["site.beta"]);
    expect(summary.items).toEqual([]);
  });

  it("maps revealed rich_ore_pocket and ancient_salvage_cache to settled stamp bit and neutral bilingual text", () => {
    const gp = {
      subsurface_pocket_reveals: [
        {
          site_id: "site.alpha",
          reward_tier: "rich_ore_pocket",
          delivered_to_container: [{ kind: "iron_ore", amount: 6 }],
          held_in_output_buffer: [{ kind: "iron_ore", amount: 2 }],
        },
        {
          site_id: "site.gamma",
          reward_tier: "ancient_salvage_cache",
          delivered_to_container: [{ kind: "hardware_part", amount: 2 }],
          held_in_output_buffer: [],
        },
      ],
    };
    for (const locale of ["zh-CN", "en-US"]) {
      const summary = resolveSubsurfaceDiscoverySummary(gp, locale);
      expect(summary.revealedCount).toBe(2);
      expect(summary.items.every((i) => i.hasStamp)).toBe(true);
      const joined = summary.items.map((i) => i.label).join(" ").toLowerCase();
      for (const banned of BANNED_EMOTION_TERMS) {
        expect(joined).not.toContain(banned);
      }
    }
    const bits = deriveSettledLandmarkStampBits({
      revealed_discovery: { reward_tier: "rich_ore_pocket" },
    });
    expect(bits & SETTLED_LANDMARK_STAMP_BITS.subsurface_pocket_revealed).toBeTruthy();
    const descZh = describeSettledLandmarkStamps(bits, "zh-CN");
    expect(descZh[0].text).toContain("富矿袋已揭晓");
    const descEn = describeSettledLandmarkStamps(bits, "en-US");
    expect(descEn[0].text).toContain("Rich pocket revealed");
  });

  it("renders SubsurfacePocketRevealed causal pivot and revealed_subsurface_count", () => {
    const gp = {
      harvest_unpack_header: {
        display_priority: "top_harvest_first",
        yielded_to_safety_reconciliation: false,
        last_acknowledged_seq: 3,
        revealed_subsurface_count: 1,
        headline: { zh_cn: "深层矿袋已揭晓", en_us: "Subsurface pocket revealed" },
      },
      latest_outcome_dispatch: {
        receipt_id: "subsurface_reveal:site.alpha",
        primary_causal_pivot: "subsurface_pocket_revealed",
        headline: { zh_cn: "已结算：iron_ore +8", en_us: "Settled: iron_ore +8" },
        causal_pivot_line: { zh_cn: "关键转折：深层矿袋揭晓", en_us: "Causal pivot: subsurface revealed" },
      },
    };
    const { container } = render(() => (
      <div>
        <HarvestUnpackHeader view={resolveHarvestUnpackView(gp, "zh-CN")} locale="zh-CN" />
        <OutcomeDispatchCard view={resolveOutcomeDispatchView(gp, "zh-CN")} locale="zh-CN" />
      </div>
    ));
    expect(container.querySelector("[data-outcome-dispatch-card]").getAttribute("data-outcome-pivot"))
      .toBe("subsurface_pocket_revealed");
    expect(container.querySelector("[data-harvest-unpack-header]").textContent).toContain("深层揭晓 1");
    assertSurfaceInvariants(container, { locale: "zh-CN" });
  });

  it("dispatches survey_subsurface_pocket through core.sendAgencyControl", async () => {
    const { buildSubsurfaceSurveyCommand, dispatchSubsurfaceSurvey } = await import("./outcome_dispatch_model.js");
    const calls = [];
    const mockCore = { sendAgencyControl: async (...args) => { calls.push(args); return { ok: true }; } };
    const res = await dispatchSubsurfaceSurvey(mockCore, "a1", "site.alpha", "f.miner", { requestId: "req-1", awaitAck: true });
    expect(res.ok).toBe(true);
    expect(buildSubsurfaceSurveyCommand(" site.alpha ", " f.miner ")).toEqual({
      operation: "survey_subsurface_pocket", site_id: "site.alpha", target_factory_id: "f.miner",
    });
    expect(calls[0][0]).toBe("a1");
    expect(calls[0][1].operation).toBe("survey_subsurface_pocket");
  });

  it("hides infinite durability on legacy props and renders finite wear + charter chip", async () => {
    const { SubsurfaceDiscoverySurface } = await import("./subsurface_discovery_surface.jsx");
    const legacy = render(() => (
      <SubsurfaceDiscoverySurface
        locale="en-US"
        sensorPackRemainingUnits={0xffffffff}
        core={{ state: { snapshot: { player_gameplay: { subsurface_site_masks: { "site.b": { unrevealed_subsurface_layer: true } } } } } }}
      />
    ));
    expect(legacy.container.querySelector("[data-subsurface-sensor-durability]")).toBeNull();
    expect(legacy.container.querySelector("[data-regional-charter-chip]")).toBeNull();
    assertSurfaceInvariants(legacy.container, { locale: "en-US" });

    const active = render(() => (
      <SubsurfaceDiscoverySurface
        locale="en-US"
        sensorPackRemainingUnits={3}
        regionalCharter={{ charter_id: "c1", material_kind: "alloy_plate", delivered_qty: 2, target_qty: 6, expires_at_tick: 120 }}
        onFulfillCharter={() => {}}
        core={{ state: { snapshot: { player_gameplay: {} } } }}
      />
    ));
    expect(active.container.querySelector("[data-subsurface-sensor-durability]").textContent).toContain("3");
    expect(active.container.querySelector("[data-regional-charter-chip]").textContent).toContain("alloy_plate 2/6");
    expect(active.container.querySelector("[data-regional-charter-fulfill-btn]")).not.toBeNull();
    assertSurfaceInvariants(active.container, { locale: "en-US" });
  });
});
