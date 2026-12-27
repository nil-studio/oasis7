import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import {
  Phase4Wave1IndustrialFrontierCard,
  normalizePhase4Wave1Surface,
} from "./phase4_wave1_industrial_frontier_card.jsx";

describe("Phase4Wave1IndustrialFrontierCard", () => {
  it("stays empty when LegacyDisabled and renders bilingual site, blueprint, and redacted note when active", () => {
    expect(normalizePhase4Wave1Surface({}, {})).toBeNull();
    const surface = normalizePhase4Wave1Surface({}, {
      phase4_wave1_surface: {
        site_tradeoff: {
          factory_id: "fac-1",
          chosen_site_id: "site-hub",
          chosen_archetype: "corridor_terminal_hub_site",
          mitigation_pressure_band: "low",
        },
        blueprint: { lineage_id: "lin-1", efficiency_discount_bps: 750, edition_serial: 1 },
        frontier_note: {
          chunk: "(1,0,0)",
          audience: "public_safety_baseline_only",
          text_zh: "星区安全基线 · 区块 (1,0,0) 已登记辐射/热扰动等级 H2-RAD-WARN",
          text_en: "Sector Safety Baseline · Chunk (1,0,0) registered hazard tier H2-RAD-WARN",
        },
      },
    });
    const { getByTestId } = render(() => (
      <Phase4Wave1IndustrialFrontierCard surface={surface} locale="zh-CN" />
    ));
    expect(getByTestId("phase4-wave1-blueprint-badge").textContent).toContain("-750 bps");
    expect(getByTestId("phase4-wave1-site-tradeoff").textContent).toContain("site-hub");
    expect(getByTestId("phase4-wave1-frontier-note").textContent).toContain("H2-RAD-WARN");
  });
});
