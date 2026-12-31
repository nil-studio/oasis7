import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { RefineQuotePreflightPanel } from "./refine_quote_preflight_card.jsx";
import { ProductValidationQuotePanel } from "./product_validation_quote_card.jsx";
import { TransferMaterialQuotePanel } from "./transfer_material_quote_card.jsx";
import { PowerSurvivalQuotePanel } from "./power_survival_quote_card.jsx";
import { PowerSaleQuotePanel } from "./power_sale_quote_card.jsx";
import { ScheduleRecipeQuotePanel } from "./schedule_recipe_quote_card.jsx";
import { MarketQuoteDecisionPanel } from "./market_quote_decision_card.jsx";
import { GovernanceVoteQuotePanel } from "./governance_vote_quote_card.jsx";
import { WarDeclarationQuotePanel } from "./war_declaration_quote_card.jsx";
import { FragmentRefillPreviewPanel } from "./fragment_refill_preview_card.jsx";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { BrowserByokSurface } from "./browser_byok_surface.jsx";
import { PixelWorldHostDiagnostics } from "./pixel_world_host_diagnostics.jsx";
import { BeaconCrisisInspectorCard } from "./beacon_crisis_inspector_card.jsx";

afterEach(() => {
  cleanup();
  document.body.innerHTML = "";
});

const tr = (loc, zh, en) => (String(loc || "").startsWith("zh") ? zh : en);

describe("Slice UX-14 (Issue #11690): I19-I24 Quote Calculators, BYOK/Model Connection, Diagnostics & Beacon/Crisis Inspector", () => {
  it("I19: validates positive-integer refine mass locally, hides old quote throughout local preparation, and preserves stale warning on failed refresh until replacement arrives", async () => {
    let resolveQuoteReq;
    const requestRefineQuote = vi.fn(
      () => new Promise((resolve) => {
        resolveQuoteReq = resolve;
      }),
    );
    const [remote, setRemote] = createSignal({ status: "received" });
    const [quote, setQuote] = createSignal({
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
    });

    render(() => (
      <RefineQuotePreflightPanel
        quote={quote()}
        requestState={remote()}
        requestRefineQuote={requestRefineQuote}
        locale="en"
        tr={tr}
      />
    ));

    const input = screen.getByRole("spinbutton", { name: "Refine amount (g)" });
    // Edit input after quote arrival -> marks quote stale & suppresses "Quote received"
    fireEvent.input(input, { target: { value: "0" } });
    expect(screen.getByTestId("refine-quote-stale")).toHaveTextContent(/quote is stale/i);
    expect(screen.queryByText(/Quote received/i)).toBeNull();

    // Submit invalid 0 -> local validation error without network call
    fireEvent.submit(screen.getByTestId("refine-quote-request-form"));
    expect(requestRefineQuote).not.toHaveBeenCalled();
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent(/Enter a positive whole-number amount in grams/i);
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(input).toHaveAttribute("aria-describedby", alert.id);

    // Typing valid 50 g clears error while keeping 40 g quote marked stale
    fireEvent.input(input, { target: { value: "50" } });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(input).not.toHaveAttribute("aria-invalid");
    expect(screen.getByTestId("refine-quote-stale")).toBeInTheDocument();

    // Submit 50 g: during local preparation (before remote pending), old 40 g card is hidden & button is aria-busy
    fireEvent.submit(screen.getByTestId("refine-quote-request-form"));
    await waitFor(() => {
      const submitBtn = screen.getByRole("button", { name: "Requesting quote…" });
      expect(submitBtn).toBeDisabled();
      expect(submitBtn).toHaveAttribute("aria-busy", "true");
      expect(screen.queryByTestId("refine-quote-preflight")).toBeNull();
    });

    // Simulate signing failure before send -> 40 g card reappears STILL marked stale alongside error alert
    resolveQuoteReq({ ok: false, reason: "signing_failed" });
    await waitFor(() => {
      expect(screen.getByRole("alert")).toBeInTheDocument();
      expect(screen.getByTestId("refine-quote-preflight")).toBeInTheDocument();
      expect(screen.getByTestId("refine-quote-stale")).toHaveTextContent(/quote is stale/i);
    });

    // Remote pending state also hides old quote card; replacement 50 g quote clears stale warning
    setRemote({ status: "pending" });
    expect(screen.queryByTestId("refine-quote-preflight")).toBeNull();
    setQuote({ ...quote(), compound_mass_g: 50 });
    setRemote({ status: "received" });
    expect(screen.getByTestId("refine-quote-preflight")).toBeInTheDocument();
    expect(screen.queryByTestId("refine-quote-stale")).toBeNull();
  });

  it("I20: rejects whitespace-only API keys without false key-cleared banner, links input error ARIA, clears on input, and re-masks on Escape", () => {
    let snap = { revision: 0, hasKey: false, checking: false, checked: false, callsReserved: 0, tokensReserved: 0 };
    const api = {
      snapshot: () => snap,
      subscribe: () => () => {},
      dispose: vi.fn(),
      save: vi.fn(async () => { snap = { ...snap, revision: 1, hasKey: true }; }),
      probe: vi.fn(async () => {}),
      stop: vi.fn(async () => {}),
      forget: vi.fn(async () => {}),
      logout: vi.fn(async () => {}),
    };

    render(() => (
      <BrowserModelConnectionPanel
        accountId="owner"
        executionReady={true}
        locale="en"
        createSession={() => api}
      />
    ));

    const input = screen.getByLabelText("Inference API key");
    const toggleBtn = screen.getByTestId("byok-toggle-key-visibility");
    fireEvent.click(toggleBtn);
    expect(input).toHaveAttribute("type", "text");
    fireEvent.keyDown(input, { key: "Escape" });
    expect(input).toHaveAttribute("type", "password");

    fireEvent.input(input, { target: { value: "   " } });
    fireEvent.click(screen.getByLabelText(/I agree to save/));
    fireEvent.submit(input.closest("form"));
    expect(api.save).not.toHaveBeenCalled();
    expect(screen.queryByTestId("byok-key-cleared-note")).toBeNull();
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("Enter a non-empty API key before saving.");
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(input).toHaveAttribute("aria-describedby", alert.id);

    fireEvent.input(input, { target: { value: "sk-live" } });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(input).not.toHaveAttribute("aria-invalid");
  });

  it("I21: clears stale BYOK error banner on manual/device source switch, supports manual alert dismiss, and marks entry lookup button aria-busy", async () => {
    let resolveInspect2;
    let inspectCalls = 0;
    const ownerEntry = {
      inspect: vi.fn(() => {
        inspectCalls += 1;
        if (inspectCalls === 1) {
          return Promise.resolve({ state: "formal_task_offer", formalTask: true });
        }
        return new Promise((resolve) => {
          resolveInspect2 = resolve;
        });
      }),
      createTask: vi.fn(async () => ({ state: "ready", agentId: "agent-0", taskId: "task-0" })),
      dispose: vi.fn(),
    };
    let sessionListener = null;
    let sessionSnap = { phase: "unprepared", code: null };
    const gameSession = {
      snapshot: () => sessionSnap,
      subscribe: (fn) => {
        sessionListener = fn;
        return () => {};
      },
      prepare: vi.fn(async () => {}),
      stop: vi.fn(),
      dispose: vi.fn(),
    };

    render(() => (
      <BrowserByokSurface
        locale="en"
        config={{ byokEnabled: true }}
        accountId="acc-1"
        ownerSigner={{ publicKey: "aa".repeat(32), sign: vi.fn(async () => new Uint8Array(64)) }}
        protocolLoader={async () => ({})}
        createOwnerEntry={() => ownerEntry}
        createSession={() => gameSession}
        createModelStore={() => ({ clear: vi.fn() })}
      />
    ));

    const createTaskBtn = await screen.findByRole("button", { name: "Create task for this Agent" });
    const lookupBtn = await screen.findByRole("button", { name: "Look up account entry originals" });
    fireEvent.click(lookupBtn);
    await waitFor(() => {
      expect(lookupBtn).toHaveAttribute("aria-busy", "true");
      expect(createTaskBtn).toHaveAttribute("aria-busy", "true");
    });

    resolveInspect2({ state: "ready", agentId: "agent-0", taskId: "task-0" });
    const aiSelect = await screen.findByRole("combobox", { name: "AI connection" });
    sessionSnap = { phase: "unprepared", code: "device_model_failed" };
    sessionListener?.();
    const alert = await screen.findByTestId("byok-surface-alert");
    expect(alert).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("byok-alert-dismiss"));
    expect(screen.queryByTestId("byok-surface-alert")).toBeNull();

    sessionSnap = { phase: "unprepared", code: "device_model_failed" };
    sessionListener?.();
    expect(await screen.findByTestId("byok-surface-alert")).toBeInTheDocument();
    sessionSnap = { phase: "unprepared", code: null };
    fireEvent.change(aiSelect, { target: { value: "manual" } });
    await waitFor(() => expect(screen.queryByTestId("byok-surface-alert")).toBeNull());
  });

  it("I22: sets aria-busy='true' across all 10 quote panels while pending and localizes #war-quote-refresh in-flight label", () => {
    const pendingState = { status: "pending" };
    const { container } = render(() => (
      <div>
        <RefineQuotePreflightPanel requestState={pendingState} requestRefineQuote={vi.fn()} locale="en" tr={tr} />
        <ProductValidationQuotePanel requestState={pendingState} requestProductValidationQuote={vi.fn()} locale="en" tr={tr} />
        <TransferMaterialQuotePanel requestState={pendingState} requestTransferMaterialQuote={vi.fn()} locale="en" tr={tr} />
        <PowerSurvivalQuotePanel requestState={pendingState} requestPowerSurvivalQuote={vi.fn()} locale="en" tr={tr} />
        <PowerSaleQuotePanel requestState={pendingState} requestPowerSaleQuote={vi.fn()} locale="en" tr={tr} />
        <ScheduleRecipeQuotePanel requestState={pendingState} requestScheduleRecipeQuote={vi.fn()} locale="en" tr={tr} />
        <MarketQuoteDecisionPanel requestState={pendingState} requestMarketQuoteDecision={vi.fn()} locale="en" tr={tr} />
        <GovernanceVoteQuotePanel requestState={pendingState} requestGovernanceVoteQuote={vi.fn()} locale="en" tr={tr} />
        <WarDeclarationQuotePanel requestState={pendingState} requestWarDeclarationQuote={vi.fn()} logicalTime={1} locale="en" tr={tr} />
        <FragmentRefillPreviewPanel requestState={pendingState} requestFragmentRefillPreview={vi.fn()} locale="en" tr={tr} />
      </div>
    ));

    const submitButtons = [...container.querySelectorAll('button[type="submit"]')];
    expect(submitButtons).toHaveLength(10);
    for (const btn of submitButtons) {
      expect(btn).toBeDisabled();
      expect(btn).toHaveAttribute("aria-busy", "true");
    }
    expect(container.querySelector("#war-quote-refresh")).toHaveTextContent("Requesting war quote…");
  });

  it("I23: guards Simulate Renderer Fatal behind two-step confirmation and copies Render DTO JSON to clipboard", async () => {
    const simulateFatal = vi.fn();
    const [dtoOpen, setDtoOpen] = createSignal(true);
    const writeText = vi.fn(async () => {});
    const prevClipboard = navigator.clipboard;
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    try {
      render(() => (
        <PixelWorldHostDiagnostics
          locale={() => "en"}
          renderState={() => ({ world_tick: 77, locations: [] })}
          visualState={() => ({ locations: [], fragmentTerrain: [], agents: [], links: [], worldBounds: true })}
          rendererStatus={() => "ready"}
          runtimeSource={() => "wasm_bindgen_runtime"}
          rendererBackend={() => "webgl2"}
          cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
          hoverSelection={() => null}
          rendererFatal={() => null}
          rendererNeedsReload={() => false}
          rendererReloadLabel={() => "Reload"}
          focusMode={() => false}
          maximized={() => false}
          requestReadyMode={vi.fn()}
          simulateFatal={simulateFatal}
          renderDtoOpen={dtoOpen}
          setRenderDtoOpen={setDtoOpen}
        />
      ));

      fireEvent.click(screen.getByTestId("pixel-world-arm-simulate-fatal"));
      expect(simulateFatal).not.toHaveBeenCalled();
      fireEvent.click(screen.getByTestId("pixel-world-cancel-simulate-fatal"));
      expect(screen.queryByTestId("pixel-world-confirm-simulate-fatal")).toBeNull();

      fireEvent.click(screen.getByTestId("pixel-world-arm-simulate-fatal"));
      fireEvent.click(screen.getByTestId("pixel-world-confirm-simulate-fatal"));
      expect(simulateFatal).toHaveBeenCalledTimes(1);

      fireEvent.click(screen.getByTestId("pixel-world-copy-render-dto"));
      await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringContaining('"world_tick": 77')));
      expect(screen.getByTestId("pixel-world-copy-render-dto-status")).toHaveTextContent("Copied to clipboard");
    } finally {
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: prevClipboard,
      });
    }
  });

  it("I24: withholds controllable rover label and executable draft CTAs when no agent in snapshot belongs to current session", () => {
    const prevSnap = core.state.snapshot;
    const prevAuth = { ...(core.state.auth || {}) };
    try {
      core.state.uiLocale = "en";
      core.state.auth = { ...prevAuth, playerId: "observer-session", boundAgentId: "" };
      const rs = {
        site_beacons: [
          {
            id: "bcn-1",
            site_id: "loc-1",
            location_id: "loc-1",
            side: "buy",
            material_kind: "alloy_plate",
            remaining_qty: 4,
            unit_price_electricity_or_oc: 2,
            pos: { x_cm: 1_000_000, y_cm: 1_000_000, z_cm: 0 },
          },
        ],
        spatial_crises: [
          {
            id: "crs-1",
            kind: "solar_storm",
            phase: "forecast",
            severity: 3,
            remaining_lead_ticks: 4,
            pos: { x_cm: 1_200_000, y_cm: 1_000_000, z_cm: 0 },
          },
        ],
      };
      core.state.snapshot = {
        model: {
          agents: {
            "agent-foreign": { id: "agent-foreign", name: "Foreign Hauler", pos: { x_cm: 1_100_000, y_cm: 1_000_000, z_cm: 0 } },
          },
          locations: {
            "loc-1": { id: "loc-1", name: "South Hub", pos: { x_cm: 1_000_000, y_cm: 1_000_000, z_cm: 0 } },
          },
          agent_player_bindings: {
            "agent-foreign": "other-player-99",
          },
        },
        player_gameplay: {
          readable_site_beacons: rs.site_beacons,
          visible_spatial_crises: rs.spatial_crises,
        },
      };

      core.applySelection({ kind: "site_beacon", id: "bcn-1" });
      const beaconView = render(() => <BeaconCrisisInspectorCard locale={() => "en"} renderState={() => rs} />);
      expect(beaconView.container.textContent).not.toContain("Nearest controllable rover");
      expect(beaconView.container.textContent).toContain("Nearest observed rover (read-only");
      expect(screen.queryByTestId("beacon-draft-fulfillment-btn")).toBeNull();
      expect(screen.getByTestId("beacon-readonly-rover-hint")).toBeInTheDocument();
      cleanup();

      core.applySelection({ kind: "spatial_crisis", id: "crs-1" });
      render(() => <BeaconCrisisInspectorCard locale={() => "en"} renderState={() => rs} />);
      expect(screen.queryByTestId("crisis-draft-evac-btn")).toBeNull();
      expect(screen.getByTestId("crisis-readonly-rover-hint")).toBeInTheDocument();
    } finally {
      core.state.snapshot = prevSnap;
      core.state.auth = prevAuth;
    }
  });
});
