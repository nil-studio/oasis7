import { describe, expect, it } from "vitest";
import { buildWarDeclarationQuoteDisplayModel } from "./war_declaration_quote_display_model.js";

const tr = (locale, zh, en) => locale === "zh" ? zh : en;

describe("war declaration quote display model", () => {
  it("maps stable protocol codes without exposing raw enum values", () => {
    const view = buildWarDeclarationQuoteDisplayModel({
      settlement_path: "core_fallback", conflict_status: "pending_conflict", projected_outcome: "defender_wins",
      settlement_risk_code: "loss_resource_and_reputation", recommended_war_action: "gather_resources",
      alternative_action: "wait", mobilization_affordable: false,
    }, "zh", tr);

    expect(view).toMatchObject({ conflictStatus: "已有宣战正在等待处理", recommendedAction: "先收集动员资源", affordability: "动员资源不足" });
    expect(JSON.stringify(view)).not.toMatch(/pending_conflict|gather_resources/);
  });

  it("maps checkpoint_logistics_v1 outcomes, actions, and supply runway metrics", () => {
    const view = buildWarDeclarationQuoteDisplayModel({
      settlement_path: "checkpoint_logistics_v1", conflict_status: "none", projected_outcome: "defender_holds_status_quo",
      settlement_risk_code: "loss_resource_and_reputation", recommended_war_action: "stage_checkpoint_supply",
      alternative_action: "negotiate", mobilization_affordable: true,
      estimated_supply_runway_windows: 0, defender_estimated_supply_runway_windows: 2,
      route_loss_sensitivity_bps: 1200, defender_hold_threshold: 15,
    }, "en", tr);

    expect(view).toMatchObject({
      settlementPath: "Checkpoint logistics settlement quote",
      projectedOutcome: "Defender projected to hold status quo",
      recommendedAction: "Stage physical checkpoint supply first",
      supplyRunwayWindows: 0,
      defenderSupplyRunwayWindows: 2,
      routeLossSensitivityBps: 1200,
      defenderHoldThreshold: 15,
    });
  });
});
