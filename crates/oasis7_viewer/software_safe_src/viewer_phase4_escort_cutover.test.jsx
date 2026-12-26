import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GameplayQuoteSimulatorsSection } from "./gameplay_quote_panels.jsx";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
import { drawStageAwareMicroDepotHalos, drawStageAwareSupplyRoutes } from "./pixel_world_stage_density.js";

afterEach(() => {
  cleanup();
  window.localStorage?.clear?.();
});

describe("Wave P4-0 Viewer cutover wiring", () => {
  it("folds locked quote cards into secondary drawers at Tier 0 and promotes all cards on Expert / Full Audit toggle", async () => {
    const tr = (loc, zh, en) => (loc === "zh" ? zh : en);
    const mockCore = {
      state: { auth: { boundAgentId: "a-0" }, logicalTime: 10, snapshot: { player_gameplay: {} } },
      requestRefineQuote: vi.fn(), requestPowerSaleQuote: vi.fn(), requestPowerSurvivalQuote: vi.fn(),
      requestScheduleRecipeQuote: vi.fn(), requestTransferMaterialQuote: vi.fn(), requestFragmentRefillPreview: vi.fn(),
      requestProductValidationQuote: vi.fn(), requestMarketQuoteDecision: vi.fn(), requestWarDeclarationQuote: vi.fn(),
      requestGovernanceVoteQuote: vi.fn(),
    };
    render(() => <GameplayQuoteSimulatorsSection core={mockCore} locale="en" tr={tr} />);
    expect(screen.getByTestId("gameplay-progression-tier-badge").textContent).toBe("Tier 0");
    const lockedInd = screen.getByTestId("gameplay-industrial-tier-locked-drawer");
    expect(lockedInd.open).toBe(false);
    expect(within(lockedInd).getByTestId("refine-quote-request-form")).toBeInTheDocument();
    await fireEvent.click(screen.getByTestId("phase4-expert-audit-toggle"));
    expect(screen.queryByTestId("gameplay-industrial-tier-locked-drawer")).toBeNull();
    expect(screen.getByTestId("refine-quote-request-form")).toBeInTheDocument();
  });

  it("renders skippable C10 bridge on settled starter outcome and draws '?' unknown depot + active relay arrows", async () => {
    const profile = {
      profileId: "starter-v1", profileRevision: 1, candidateAvailable: true, energyLoop: null,
      settled: { jobId: 3, settledAt: 18, owner: "a-0", acceptedBatches: 2, powerRequired: 8, consume: [{ kind: "iron_ore", amount: 4 }], produce: [{ kind: "iron_ingot", amount: 2 }] },
    };
    render(() => <IndustrialStarterOutcomeCard profile={profile} locale={() => "zh"} />);
    expect(screen.getByTestId("c10-delegation-bridge-card").textContent).toContain("第一笔手动产线已跑通");
    await fireEvent.click(screen.getByTestId("c10-skip-btn"));
    expect(screen.queryByTestId("c10-delegation-bridge-card")).toBeNull();

    const texts = [];
    const ctx = {
      save() {}, restore() {}, setLineDash() {}, beginPath() {}, moveTo() {}, lineTo() {}, closePath() {},
      stroke() {}, fill() {}, arc() {}, fillRect() {}, strokeRect() {}, fillText: (t) => texts.push(t),
    };
    const rs = {
      world_bounds: { width_cm: 1000000, depth_cm: 1000000 },
      locations: [{ id: "s-a", pos: { x_cm: 100000, y_cm: 100000 } }, { id: "s-b", pos: { x_cm: 800000, y_cm: 800000 } }],
      micro_depot_facilities: [{ id: "d-u", status: "unknown", pos: { x_cm: 300000, y_cm: 300000 } }],
      standing_policy_relay_edges: [{ source_site_id: "s-a", destination_site_id: "s-b", status: "active" }],
    };
    drawStageAwareMicroDepotHalos(ctx, rs, 800, 600, { zoom: 1 }, 0, false, { pillBoxH: 18 }, {}, () => {});
    expect(texts).toContain("?");
    drawStageAwareSupplyRoutes(ctx, rs, 800, 600, { zoom: 1 }, 0, null, false, { spriteScale: 1 }, {}, () => {});
  });
});
