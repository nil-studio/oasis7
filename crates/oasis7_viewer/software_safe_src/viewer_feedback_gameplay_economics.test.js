import { describe, expect, it } from "vitest";
import { buildGameplayEconomicSurface } from "./viewer_feedback_gameplay_economics.js";
import { tr } from "./viewer_i18n.js";

describe("buildGameplayEconomicSurface bilingual symmetry", () => {
  it("does not splice untranslated English backend sentences into Chinese primary prose", () => {
    const surface = buildGameplayEconomicSurface({
      locale: "zh",
      localeText: tr,
      gameplay: {
        goal_kind: "start_factory_run",
        blocker_kind: "material_shortage",
        blocker_detail: "missing 8 iron_ore in hub-0 consumption ledger",
        fallback_action_label: "Advance 1 step",
      },
      availableActions: [],
      recommendedAction: {
        actionId: "advance_step",
        label: "Advance 1 step",
        executeKind: "step",
      },
      recentFeedback: null,
      blockerLabel: "Missing Material",
      narrativeNextStep: "Request a snapshot, advance 1 step, then inspect the new delta.",
      lastWorldChange: "tick advanced from 1 to 2",
    });

    expect(surface.input).toBe("当前关键投入缺口是物料链，先把原料重新接上。");
    expect(surface.repairAction).toBe("推进世界一步，然后检查提交结果及阻塞状态是否变化。");
    expect(surface.output).toBe("当前还没有新的世界级结果；先看阻塞与下一步。");
    expect(surface.blockerLabel).toBeNull();
  });

  it("preserves English backend details in English mode and filters out CJK leakage", () => {
    const enWithEnglishDetail = buildGameplayEconomicSurface({
      locale: "en",
      localeText: tr,
      gameplay: {
        goal_kind: "start_factory_run",
        blocker_kind: "material_shortage",
        blocker_detail: "missing 8 iron_ore in hub-0",
      },
      availableActions: [],
      recommendedAction: {
        actionId: "build_factory_smelter_mk1",
        label: "排队建造一型冶炼炉",
        executeKind: "gameplay_action",
      },
      recentFeedback: null,
      blockerLabel: "物料不足",
      narrativeNextStep: "先推进世界一步",
      lastWorldChange: "已推进 1 步",
    });

    expect(enWithEnglishDetail.input).toBe(
      "The gating input is the material chain: missing 8 iron_ore in hub-0",
    );
    expect(enWithEnglishDetail.repairAction).toBe(
      "Queue Smelter MK1 construction, then inspect the committed result and whether the blocker changed.",
    );
    expect(enWithEnglishDetail.output).toBe(
      "There is no new world-level result yet; read the blocker and next step first.",
    );
    expect(enWithEnglishDetail.blockerLabel).toBeNull();
  });
});
