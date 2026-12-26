import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { fireEvent, render, screen, within } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { tr } from "./viewer_i18n.js";
import * as core from "./legacy_core.js";
import {
  GameplayQuoteSimulatorsSection,
  hasActiveIndustrialQuoteState,
  hasActiveStrategicQuoteState,
} from "./gameplay_quote_panels.jsx";
import {
  SafeAlternativePanel,
  hasActiveSafeAlternativeState,
} from "./safe_alternative_panel.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";

describe("Round 39 product-grounded stale & redundant feature convergence", () => {
  it("groups 10 manual preflight quote forms into 2 domain disclosures that stay closed when idle and auto-open when a quote or request is active", () => {
    const idleState = {
      auth: { boundAgentId: "agent-0" },
      logicalTime: 24,
      refineQuotePreflight: null,
      refineQuoteRequest: { status: "idle" },
      powerSaleQuote: null,
      powerSaleQuoteRequest: { status: "idle" },
      powerSurvivalQuote: null,
      powerSurvivalQuoteRequest: { status: "idle" },
      scheduleRecipeQuote: null,
      scheduleRecipeQuoteRequest: { status: "idle" },
      transferMaterialQuote: null,
      transferMaterialQuoteRequest: { status: "idle" },
      fragmentRefillPreview: null,
      fragmentRefillPreviewRequest: { status: "idle" },
      productValidationQuote: null,
      productValidationQuoteRequest: { status: "idle" },
      marketQuoteDecision: null,
      marketQuoteDecisionRequest: { status: "idle" },
      warDeclarationQuote: null,
      warDeclarationQuoteRequest: { status: "idle" },
      governanceVoteQuote: null,
      governanceVoteQuoteRequest: { status: "idle" },
    };

    expect(hasActiveIndustrialQuoteState(idleState)).toBe(false);
    expect(hasActiveStrategicQuoteState(idleState)).toBe(false);

    const mockCore = {
      state: idleState,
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

    const view = render(() => (
      <GameplayQuoteSimulatorsSection core={mockCore} locale="zh" tr={tr} />
    ));

    const industrial = screen.getByTestId("gameplay-industrial-quotes-disclosure");
    const strategic = screen.getByTestId("gameplay-strategic-quotes-disclosure");
    expect(industrial.open).toBe(false);
    expect(strategic.open).toBe(false);
    expect(within(industrial).getByTestId("refine-quote-request-form")).toBeInTheDocument();
    expect(within(strategic).getByTestId("war-declaration-quote-panel")).toBeInTheDocument();
    view.unmount();

    const activeState = {
      ...idleState,
      refineQuotePreflight: { compound_mass_g: 40, electricity_cost: 8 },
      warDeclarationQuoteRequest: { status: "error", error: "unavailable" },
    };
    expect(hasActiveIndustrialQuoteState(activeState)).toBe(true);
    expect(hasActiveStrategicQuoteState(activeState)).toBe(true);

    const activeView = render(() => (
      <GameplayQuoteSimulatorsSection
        core={{ ...mockCore, state: activeState }}
        locale="en"
        tr={tr}
      />
    ));
    expect(screen.getByTestId("gameplay-industrial-quotes-disclosure").open).toBe(true);
    expect(screen.getByTestId("gameplay-strategic-quotes-disclosure").open).toBe(true);
    activeView.unmount();
  });

  it("defers idle SafeAlternativePanel below primary chat & tactical loadout while auto-opening and surfacing it when active", () => {
    const prevSnapshot = core.state.snapshot;
    const prevSelected = { ...core.state.selected };
    const prevAuth = { ...core.state.auth };
    const prevSafeAlt = core.state.safeAlternative;
    try {
      core.state.snapshot = {
        ...core.state.snapshot,
        model: {
          ...(core.state.snapshot?.model || {}),
          agents: {
            "agent-0": {
              id: "agent-0",
              name: "旗舰巡检官 0 号",
              location_id: "loc-hub",
              pos: { x_cm: 4720000, y_cm: 2220000 },
              power: 68,
            },
          },
          locations: {
            "loc-hub": {
              id: "loc-hub",
              name: "北极中央精炼城",
              pos: { x_cm: 4720000, y_cm: 2220000 },
            },
          },
        },
      };
      core.state.selected = { kind: "agent", id: "agent-0" };
      core.state.auth = {
        ...core.state.auth,
        available: true,
        playerId: "player-r39",
        boundAgentId: "agent-0",
        registrationStatus: "registered",
        runtimeStatus: "registered",
      };
      core.state.safeAlternative = { record: null, error: "", status: "ready" };
      expect(hasActiveSafeAlternativeState(core)).toBe(false);

      const [locale] = createSignal("zh");
      const rs = () => ({
        selection: { kind: "agent", id: "agent-0" },
        agents: [{ id: "agent-0", label: "旗舰巡检官 0 号", pos: { x_cm: 4720000, y_cm: 2220000 } }],
        locations: [{ id: "loc-hub", label: "北极中央精炼城", pos: { x_cm: 4720000, y_cm: 2220000 } }],
        commercial_surface: {
          active_agent_id: "agent-0",
          blocker: { label: "东脊风暴与限流" },
        },
      });

      const idleView = render(() => (
        <div id="viewer-focus-command-drawer">
          <PixelWorldFocusCommandSurface locale={locale} renderState={rs} />
        </div>
      ));

      const chatCard = idleView.container.querySelector(".focus-command-chat-card");
      const safeAlt = idleView.container.querySelector(".safe-alternative-panel");
      expect(chatCard).toBeTruthy();
      expect(safeAlt).toBeTruthy();
      expect(safeAlt).toHaveAttribute("data-safe-alt-active", "false");
      expect(safeAlt.open).toBe(false);
      expect(chatCard.contains(safeAlt)).toBe(false);
      expect(Boolean(chatCard.compareDocumentPosition(safeAlt) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
      idleView.unmount();

      const activeCore = {
        state: {
          logicalTime: 10,
          safeAlternative: {
            status: "awaiting_confirmation",
            record: {
              request_id: "req-1",
              state: "awaiting_confirmation",
              original: { goal: "补给微仓", waypoints: [{ x_cm: 100, y_cm: 200, z_cm: 0 }] },
              candidates: [],
            },
          },
        },
        safeAlternative: { command: vi.fn(), recover: vi.fn() },
      };
      expect(hasActiveSafeAlternativeState(activeCore)).toBe(true);
      const activeAltView = render(() => <SafeAlternativePanel core={activeCore} locale="zh" />);
      const activeDetails = activeAltView.container.querySelector(".safe-alternative-panel");
      expect(activeDetails).toHaveAttribute("data-safe-alt-active", "true");
      expect(activeDetails.open).toBe(true);
      activeAltView.unmount();
    } finally {
      core.state.snapshot = prevSnapshot;
      core.state.selected = prevSelected;
      core.state.auth = prevAuth;
      core.state.safeAlternative = prevSafeAlt;
    }
  });

  it("purges leaked __AW_TEST__ copy, orders Command chat before tactical loadout, folds bottom raw diagnostics, and quiets unmodified camera Reset 0", () => {
    const interactionJsx = readFileSync(
      resolve(process.cwd(), "software_safe_src/viewer_interaction_panel.jsx"),
      "utf8",
    );
    const detailsJsx = readFileSync(
      resolve(process.cwd(), "software_safe_src/viewer_details_panel.jsx"),
      "utf8",
    );
    const appJsx = readFileSync(
      resolve(process.cwd(), "software_safe_src/viewer_app.jsx"),
      "utf8",
    );
    const panelsCss = readFileSync(
      resolve(process.cwd(), "viewer_terminal_shell_panels.css"),
      "utf8",
    );

    expect(interactionJsx).not.toContain("__AW_TEST__");
    const chatPanelIdx = interactionJsx.indexOf('class="command-surface__chat-panel"');
    const loadoutCardIdx = interactionJsx.indexOf("<AgentTacticalLoadoutCard agentId={agentId}");
    expect(chatPanelIdx).toBeGreaterThan(-1);
    expect(loadoutCardIdx).toBeGreaterThan(chatPanelIdx);

    expect(detailsJsx).toContain('data-testid="details-world-scale-disclosure"');
    expect(appJsx).toContain("GameplayQuoteSimulatorsSection");
    expect(appJsx).toContain('data-testid="gameplay-intent-state-disclosure"');
    expect(appJsx).toContain('data-testid="gameplay-micro-depots-disclosure"');
    expect(appJsx).toContain('data-testid="gameplay-unexposed-lanes-disclosure"');

    const actionsIdx = appJsx.indexOf("Available Gameplay Actions");
    const simulatorsIdx = appJsx.indexOf("<GameplayQuoteSimulatorsSection");
    expect(actionsIdx).toBeGreaterThan(-1);
    expect(simulatorsIdx).toBeGreaterThan(actionsIdx);

    expect(panelsCss).toContain('.pixel-world-canvas__camera-controls[data-camera-modified="false"] .pixel-world-canvas__camera-reset');
    expect(panelsCss).toContain("#viewer-details-panel > .panel__header.panel__header--stack.command-route-chrome");
    expect(appJsx).toContain('if (hash === "#viewer-gameplay-details") { setSummarySection("gameplay"); return; }');
  });

  it("preserves SafeAlternativePanel typed draft across unmount/remount promotion when safeAlternative becomes active", () => {
    const sharedCore = {
      state: { logicalTime: 10, safeAlternative: { status: "ready", record: null, error: "" } },
      safeAlternative: { command: vi.fn(), recover: vi.fn() },
    };
    const deferred = render(() => <SafeAlternativePanel core={sharedCore} locale="zh" />);
    const goalInput = deferred.container.querySelector("input");
    const waypointsArea = deferred.container.querySelector("textarea");
    fireEvent.input(goalInput, { target: { value: "直达东脊微仓" } });
    fireEvent.input(waypointsArea, { target: { value: '[{"x_cm":120,"y_cm":240,"z_cm":0}]' } });
    deferred.unmount();

    sharedCore.state.safeAlternative = { status: "rejected", record: null, error: "waypoints unsupported" };
    const promoted = render(() => <SafeAlternativePanel core={sharedCore} locale="zh" />);
    expect(promoted.container.querySelector(".safe-alternative-panel").open).toBe(true);
    expect(promoted.container.querySelector("input").value).toBe("直达东脊微仓");
    expect(promoted.container.querySelector("textarea").value).toBe('[{"x_cm":120,"y_cm":240,"z_cm":0}]');
    promoted.unmount();
  });
});
