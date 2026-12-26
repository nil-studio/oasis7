import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GameplayQuoteSimulatorsSection } from "./gameplay_quote_panels.jsx";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
import { drawStageAwareMicroDepotHalos, drawStageAwareSupplyRoutes } from "./pixel_world_stage_density.js";
import { resolveGameplayProgressionTier, resolvePhase4DiscreteCueSignals } from "./viewer_phase4_playability_escort.js";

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
    render(() => <>
      <IndustrialStarterOutcomeCard profile={profile} locale={() => "zh"} />
      <textarea id="agent-chat-message" />
    </>);
    expect(screen.getByTestId("c10-delegation-bridge-card").textContent).toContain("第一笔手动产线已跑通");
    await fireEvent.click(screen.getByTestId("c10-learn-btn"));
    expect(screen.getByTestId("c10-inline-delegation-guide").textContent).toContain("有损方针与三档姿态");
    expect(document.activeElement?.id).toBe("agent-chat-message");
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

    const prodState = {
      snapshot: {
        player_gameplay: {
          starter_industrial_feasibility: {
            profile_id: "starter-industrial-smelter-to-assembler-v1",
            profile_revision: 1,
            status: "candidate_available",
            next_action: "build_factory_assembler_mk1",
            progression_effect: "open_assembler_candidate_only",
            evidence_class: "durable-milestone-backed",
            settled_outcome: {
              settlement_job_id: 11,
              settled_at: 42,
              settlement: {
                requester_agent_id: "a-0",
                accepted_batches: 2,
                power_required: 8,
                consume: [{ kind: "iron_ore", amount: 4 }],
                produce: [{ kind: "iron_ingot", amount: 2 }],
              },
            },
          },
          subsurface_pocket_reveals: [{ site_id: "site-north", reward_tier: "rich_ore_pocket" }],
          visible_spatial_crises: [{ crisis_id: "crisis-9", phase: "forecast" }],
        },
      },
    };
    expect(resolvePhase4DiscreteCueSignals(prodState)).toEqual({
      s03Key: "s03:11",
      s04Key: "s04:site-north:1",
      s05Key: "s05:crisis-9",
    });
    expect(resolveGameplayProgressionTier(prodState)).toBe(2);
  });
});
