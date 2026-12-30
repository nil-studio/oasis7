import { createSignal } from "solid-js";
import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { normalizePhase4Wave3Surface } from "./phase4_wave3_surface.js";
import { Phase4Wave3PeacetimeMonumentCard } from "./phase4_wave3_peacetime_monument_card.jsx";

describe("Phase4Wave3PeacetimeMonumentCard", () => {
  it("returns null when LegacyDisabled or leaked, and reactively renders chapter theme, non-P2W escrows & SC-32 pilot", () => {
    expect(normalizePhase4Wave3Surface({}, {})).toBeNull();
    expect(normalizePhase4Wave3Surface({}, { phase4_wave3_surface: { available_liquid_oc: "100" } })).toBeNull();
    const mk = (pools, truncated = false) =>
      normalizePhase4Wave3Surface({}, {
        phase4_wave3_surface: {
          active_season_id: "season-p4-1",
          chapter_theme_code: "belt_harmony",
          chapter_remaining_ticks: 65,
          recorded_milestone_count: 3,
          archived_monument_count: 1,
          active_bounty_count: 2,
          active_storm_pool_count: pools,
          viewer_org_tier: "t3_sector_watch",
          active_sc32_pilot: "inst.storm_insurance_pool.v1",
          featured_plaques: [{ label: "ag-alpha", tag: "storm_pool_relief" }],
          truncated,
        },
      });
    const [sig, setSig] = createSignal(mk(1));
    const { getByTestId } = render(() => <Phase4Wave3PeacetimeMonumentCard surface={sig()} locale="zh-CN" />);
    expect(getByTestId("phase4-wave3-chapter-badge").textContent).toBe("season-p4-1 · belt_harmony (65t)");
    expect(getByTestId("phase4-wave3-org-tier-badge").textContent).toBe("T3 星区守望团");
    expect(getByTestId("phase4-wave3-sc32-pilot-badge").textContent).toBe("inst.storm_insurance_pool.v1");
    expect(getByTestId("phase4-wave3-escrow-summary").textContent).toContain("风暴互助池 1");
    expect(getByTestId("phase4-wave3-plaque-list").textContent).toContain("ag-alpha: storm_pool_relief");
    setSig(mk(4, true));
    expect(getByTestId("phase4-wave3-escrow-summary").textContent).toContain("风暴互助池 4");
    expect(getByTestId("phase4-wave3-truncated-badge").textContent).toBe("摘要已裁剪");
  });
});
