import { cleanup, render, screen, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { boundedFirstProductionSelection } from "./browser_game_permit.js";
import { FirstSessionSmelterFocusCard } from "./first_session_smelter_focus_card.jsx";
import { ControlProofPanel } from "./control_proof_panel.jsx";
import { GameplayQuoteSimulatorsSection } from "./gameplay_quote_panels.jsx";
import { RefineQuotePreflightPanel } from "./refine_quote_preflight_card.jsx";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";
import {
  AttractionAndProgressionProofSections,
  CapabilityEconomicsDisclosureSection,
  isPublishedProofSlot,
} from "./viewer_summary_diagnostics_sections.jsx";
import { WorldStageHero } from "./viewer_world_stage_hero.jsx";
import * as selectors from "./domain_models/viewer_state_selectors.js";

afterEach(cleanup);

const tr = (locale, zh, en) => (String(locale || "en").startsWith("zh") ? zh : en);

describe("Round-6 Slice UX-17 Workspace, Proof, Quote & Stage Copy Convergence (#11722)", () => {
  it("W1: folds Smelter Focus Card operation ID & Agent note into default-collapsed smelter-focus-audit-details", () => {
    const selection = boundedFirstProductionSelection(
      {
        factory: "factory-0",
        recipe: "recipe.smelter.iron_ingot",
        batches: 1,
        maxElectricity: 8,
        maxConsume: [{ kind: "iron_ore", amount: 4 }],
      },
      "agent-0",
    );
    const settledFirst = {
      agent_id: "agent-0",
      owner_binding: "owner-0",
      factory_id: "factory-0",
      site_id: "site-0",
      recipe_id: "recipe.smelter.iron_ingot",
      job_id: 42,
      settled_at: 18,
      accepted_batches: 1,
      produce: [{ kind: "iron_ingot", amount: 3 }],
      byproducts: [{ kind: "slag", amount: 1 }],
      power_required: 8,
    };
    render(() => (
      <FirstSessionSmelterFocusCard
        locale="en"
        module={{ id: "factory-0", kind: "factory" }}
        source={{
          facts: {
            claim: {
              ...settledFirst,
              first_production: settledFirst,
            },
            factory: {
              factory_id: "factory-0",
              site_id: "site-0",
              builder_agent_id: "agent-0",
              input_ledger: "site:site-0",
            },
            first: settledFirst,
            electricity: 16,
            inputMaterials: { iron_ore: 4, carbon_fuel: 1, maintenance_part: 1 },
            agentMaterials: {},
            grants: [],
            allGrants: [],
            openPreviews: [],
            actionOriginals: [
              {
                selection,
                mode: "agent",
                operationId: "preview:permit-42:action",
                state: "committed",
                modelInvoked: true,
                jobId: 42,
              },
            ],
            tick: 20,
          },
          state: {
            ready: true,
            phase: "settled",
            agentDelegated: true,
            originalOperationId: "preview:permit-42:action",
            modelNote: "Scheduled 1 iron-ingot batch on factory-0.",
            fence: { agent_id: "agent-0", owner_binding: "owner-0", task_id: "t1", task_revision: "1" },
          },
        }}
      />
    ));
    const card = screen.getByTestId("first-session-smelter-focus-card");
    const auditDetails = within(card).getByTestId("smelter-focus-audit-details");
    expect(auditDetails.tagName).toBe("DETAILS");
    expect(auditDetails.open).toBe(false);
    expect(auditDetails).toHaveTextContent("Original preview:permit-42:action");
    expect(auditDetails).toHaveTextContent("Scheduled 1 iron-ingot batch on factory-0.");
  });

  it("W2: collapses empty Unavailable audit groups in ControlProofPanel into a single 1-line summary", () => {
    const partialProof = {
      intent: "Deliver ore",
      intentId: "intent-1",
      agentId: "agent-0",
      state: "accepted",
      agency: {
        status: "available",
        causal_receipt: {
          receipt_id: "rcpt-1",
          commit_id: "commit-1",
          intent_id: "intent-1",
          action_id: 3,
          action_kind: "move_agent",
          domain_event_refs: [10],
          disposition: "applied",
          actual_consequence: [{ type: "agent_moved" }],
        },
      },
    };
    render(() => <ControlProofPanel proof={partialProof} locale="en" tr={tr} />);
    const panel = screen.getByTestId("control-proof-panel");
    expect(within(panel).queryByTestId("control-proof-prediction")).toBeNull();
    expect(within(panel).queryByTestId("control-proof-boundary")).toBeNull();
    expect(within(panel).queryByTestId("control-proof-memory")).toBeNull();
    const summary = within(panel).getByTestId("control-proof-unpublished-summary");
    expect(summary).toHaveTextContent("Unpublished audit fields collapsed");
    expect(summary).toHaveTextContent("Prediction & refs");
    expect(summary).toHaveTextContent("Current authorization");
    expect(summary).toHaveTextContent("Referenced memory");
  });

  it("W3: renders shared 1-line read-only banners in quote simulator drawers and eliminates duplicate RefineQuotePreflightPanel disclaimers", () => {
    const mockCore = {
      state: {
        auth: { boundAgentId: "agent-0" },
        logicalTime: 5,
      },
      requestRefineQuote: vi.fn(),
      requestPowerSaleQuote: vi.fn(),
      requestPowerSurvivalQuote: vi.fn(),
      requestScheduleRecipeQuote: vi.fn(),
      requestTransferMaterialQuote: vi.fn(),
      requestFragmentRefillPreview: vi.fn(),
      requestProductValidationQuote: vi.fn(),
      requestMarketQuoteDecision: vi.fn(),
      requestWarDeclarationQuote: vi.fn(),
      requestGovernanceVoteQuote: vi.fn(),
    };
    render(() => <GameplayQuoteSimulatorsSection core={mockCore} locale="zh" tr={tr} />);
    expect(screen.getByTestId("gameplay-industrial-readonly-banner")).toHaveTextContent("已签名只读预估");
    expect(screen.getByTestId("gameplay-strategic-readonly-banner")).toHaveTextContent("已签名只读预估");

    cleanup();
    const quote = {
      owner_agent_id: "agent-0",
      compound_mass_g: 40,
      electricity_cost: 12,
      electricity_after: 88,
      hardware_output: 20,
      target_id: "factory_build_hardware",
      target_gap_before: 20,
      target_gap_after: 0,
      target_linkage: "enables_factory_build_hardware_goal",
      recommended_refine_amount: 40,
      value_classification: "enough_to_advance",
    };
    render(() => <RefineQuotePreflightPanel quote={quote} requestRefineQuote={vi.fn()} locale="en" tr={tr} />);
    const panel = screen.getByTestId("refine-quote-panel");
    expect(panel.querySelectorAll(".panel__meta-copy")).toHaveLength(1);
  });

  it("W4: condenses SafeAlternativePanel echoed request into 1 strip and folds secondary candidate fields behind default-collapsed details", () => {
    const record = {
      request_id: "req-1",
      state: "awaiting_confirmation",
      original: { goal: "depot", waypoints: [{ x_cm: 100, y_cm: 200, z_cm: 0 }], arrival_tick: 15 },
      candidates: [
        {
          candidate_id: "cand-1",
          goal: "Direct hop",
          to: { x_cm: 100, y_cm: 200, z_cm: 0 },
          scope: { agent_id: "agent-0", from: { x_cm: 0, y_cm: 0, z_cm: 0 }, to: { x_cm: 100, y_cm: 200, z_cm: 0 }, maximum_effects: 1 },
          cost_upper_bound: 2,
          risk: "position_change",
          consequences: "Moves immediately",
          retractability: "Before execute",
          recommendation: "Nearest safe point",
          required_authority: "current_agent_owner",
        },
      ],
    };
    render(() => (
      <SafeAlternativePanel
        locale="en"
        core={{
          state: { safeAlternative: { record, status: record.state }, logicalTime: 1 },
          safeAlternative: { command: vi.fn(), recover: vi.fn() },
        }}
      />
    ));
    const strip = screen.getByTestId("safe-alt-request-summary");
    expect(strip).toHaveTextContent("Original goal: depot");
    expect(strip).toHaveTextContent("Requested arrival tick: 15");
    expect(screen.getByTestId("safe-alt-candidate-grid").querySelectorAll("p")).toHaveLength(4);
    const details = screen.getByTestId("safe-alt-candidate-details");
    expect(details.open).toBe(false);
    expect(details).toHaveTextContent("Nearest safe point");
  });

  it("W5: renders published MetricCards (including explicit unavailable agency capabilities) and collapses unverified/waiting slots into gameplay-proof-pending-slots", () => {
    expect(isPublishedProofSlot("unavailable")).toBe(true);
    expect(isPublishedProofSlot("available")).toBe(true);
    expect(isPublishedProofSlot("unverified")).toBe(false);
    expect(isPublishedProofSlot("waiting for handoff")).toBe(false);

    const gameplay = {
      agencyMoves: {
        interrupt: "unavailable",
        reprioritize: "Switch from stalled smelter to ore line",
        correction: "unverified",
        handoff: "waiting for handoff",
      },
      economicSurface: {
        input: "Iron ore × 12",
        output: "Iron ingot × 6",
        unlockedValue: "not published",
        repairAction: "not published",
        nextValue: "not published",
      },
    };
    render(() => (
      <div>
        <AttractionAndProgressionProofSections gameplay={gameplay} locale="en" />
        <CapabilityEconomicsDisclosureSection gameplay={gameplay} locale="en" />
      </div>
    ));
    const agency = screen.getByTestId("gameplay-proof-agency");
    expect(agency.querySelectorAll(".metric")).toHaveLength(2);
    expect(agency).toHaveTextContent("unavailable");
    expect(within(agency).getByTestId("gameplay-proof-pending-slots")).toHaveTextContent("Awaiting runtime publication (2):");
    const econ = screen.getByTestId("gameplay-proof-economics");
    expect(econ.querySelectorAll(".metric")).toHaveLength(2);
    expect(within(econ).getByTestId("gameplay-proof-pending-slots")).toHaveTextContent("Awaiting runtime publication (3):");
  });

  it("W6: shortens guest identity detail in WorldStageHero and moves ephemeral-key explanation into InlineHelpTip lines", () => {
    const prevAvailable = selectors.state.auth.available;
    selectors.state.auth.available = false;
    let capturedHelpLines = [];
    try {
      render(() => (
        <WorldStageHero
          observeViewerStateRevision={() => {}}
          CalloutCard={(p) => <div>{p.children}</div>}
          EmptyEntityRecoveryCard={() => <div />}
          InlineHelpTip={(p) => {
            capturedHelpLines = p.lines || [];
            return <div data-testid="mock-scale-tip" />;
          }}
          ViewerEntryMenu={() => <div />}
          connectionStatusLabel={() => "connected"}
          gameplayProgressLabel={() => "Progress Pending"}
          renderGameplayAction={() => {}}
        />
      ));
      const identityCard = screen.getByTestId("viewer-identity-card");
      expect(identityCard).toHaveTextContent("No player session is active yet.");
      expect(identityCard).not.toHaveTextContent("ephemeral player key on demand");
      expect(capturedHelpLines.join(" ")).toContain("ephemeral player key on demand");
    } finally {
      selectors.state.auth.available = prevAvailable;
    }
  });
});
