import fs from "node:fs";
import path from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";
import { boundedFirstProductionSelection } from "./browser_game_permit.js";
import { modelConnectionStyles } from "./model_connection_styles.js";
import { WorldFeedPanel } from "./world_feed_panel.jsx";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";

afterEach(() => {
  cleanup();
  document.body.innerHTML = "";
});

const fence = {
  agent_id: "agent",
  task_id: "task",
  task_revision: "1",
  active_goal_reference: { goal_ref: "goal" },
};

const selection = boundedFirstProductionSelection(
  {
    factory: "factory",
    recipe: "recipe.smelter.iron_ingot",
    batches: 1,
    maxElectricity: 8,
    maxConsume: [
      { kind: "iron_ore", amount: 4 },
      { kind: "carbon_fuel", amount: 1 },
      { kind: "maintenance_part", amount: 1 },
    ],
  },
  "agent",
);

function buildFirstSessionFixture({ claimed = true, built = true, canTransfer = true, locale = "en" } = {}) {
  const claim = {
    agent_id: "agent",
    owner_binding: "owner",
    offer_id: "offer",
    slot_id: "slot",
    site_id: "site",
    factory_id: "factory",
    location_id: "location",
    profile_id: "ordinary-industrial-starter-v1",
    profile_revision: 1,
    recipe_id: "recipe.smelter.iron_ingot",
    materials: { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 },
  };
  const observation = {
    owner: {
      logical_tick: 5,
      view: {
        canonical_agent_owner: { agent_id: "agent" },
        native_delegation_source_id: "source",
        native_delegation_authorizations: ["ScheduleRecipe", "BuildFactory"].map((action) => ({
          grant: {
            grant_id: action,
            source_id: "source",
            agent_id: "agent",
            object_id: "factory",
            action_kinds: [action],
            revision: 1,
            valid_from_tick: 0,
            valid_until_tick: 100,
            limit_units: 8,
            revoked: false,
          },
          spent_units: 0,
          remaining_units: 8,
        })),
        ordinary_starter: {
          eligible: true,
          owner_binding: "owner",
          claim: claimed ? claim : null,
          offers: {
            offer: {
              offer: {
                offer_id: "offer",
                materials: claim.materials,
                slots: { slot: { factory_id: "factory", site_id: "site", construction_electricity: 8 } },
              },
              available_slots: ["slot"],
              blocker: null,
            },
          },
        },
      },
    },
    world: {
      view: {
        state: {
          agents: { agent: { state: { resources: { amounts: { electricity: 24 } } } } },
          material_ledgers: {
            "agent:agent": { iron_ore: 4 },
            "site:site": { iron_ore: 4, carbon_fuel: 1, maintenance_part: 1 },
          },
          factories: built
            ? {
                factory: {
                  factory_id: "factory",
                  site_id: "site",
                  builder_agent_id: "agent",
                  site_location_id: "location",
                  input_ledger: "site:site",
                },
              }
            : {},
          agent_location_authorities: {
            agent: { active: canTransfer, agent_id: "agent", location_id: canTransfer ? "location" : "other-loc" },
          },
          factory_site_authorities: {
            site: { active: true, chunk_ready: true, site_id: "site", location_id: "location", owner_agent_id: "agent" },
          },
          location_anchors: { location: { active: true, location_id: "location" } },
        },
      },
    },
  };
  const [state, setState] = createSignal({ ready: true, phase: "ready", fence });
  const preview = { permitId: "preview-id", confirmedFence: fence, contextOperationId: "preview:fixture", selection };
  const driver = {
    modelSource: "byok",
    firstSessionView: vi.fn(async () => observation),
    operationId: vi.fn((domain) => domain),
    nextPreviewPermitId: vi.fn(async () => "preview-id"),
    endPreview: vi.fn(async () => {}),
    preview: vi.fn(async () => preview),
    nativeGrant: vi.fn(async () => {}),
    directAction: vi.fn(async () => {}),
    starterClaim: vi.fn(async () => ({ type: "WorldRule", data: { actor_id: "agent", request_id: "claim", command: { kind: "ordinary_starter", data: {} } } })),
    modelSession: { snapshot: () => ({ checked: true, hasKey: true }) },
    start: vi.fn(async () => {}),
  };
  const view = render(() => <BrowserFirstSessionPane locale={locale} driver={() => driver} state={state} />);
  return { ...view, driver, observation, state, setState, preview };
}

describe("Slice UX-13 (Issue #11690): V19-V24 First-Factory Workspace, World Feed, Subsurface & 44px Pills", () => {
  it("V19 & V20: links disabled/busy workflow buttons to blocker/consent hints, announces focus banner politely, focuses staged headings, and cancels staged draft/preview", async () => {
    const f = buildFirstSessionFixture({ canTransfer: false });
    const transferBtn = await screen.findByRole("button", { name: "Review material transfer" });
    expect(transferBtn).toBeDisabled();
    expect(transferBtn.getAttribute("aria-describedby")).toContain("first-session-primary-blocker");
    expect(transferBtn.getAttribute("aria-describedby")).toContain("first-session-location-blocker");

    const focusBlock = f.container.querySelector(".first-session-workspace__focus");
    expect(focusBlock).toHaveAttribute("aria-live", "polite");

    cleanup();
    let resolvePreview;
    const f2 = buildFirstSessionFixture({ canTransfer: true });
    const scheduleBtn = await screen.findByRole("button", { name: "Review one-batch authority and full quote" });

    // Stage draft via Review material transfer -> focuses draft heading & Cancel clears draft + consent
    fireEvent.click(screen.getByRole("button", { name: "Review material transfer" }));
    const draftHeading = await screen.findByTestId("first-session-draft-heading");
    await waitFor(() => expect(document.activeElement).toBe(draftHeading));
    const draftSubmit = screen.getByRole("button", { name: "Submit this player operation" });
    expect(draftSubmit).toBeDisabled();
    expect(draftSubmit.getAttribute("aria-describedby")).toContain("first-session-draft-consent-hint");
    const draftCheckbox = screen.getByRole("checkbox", { name: "I confirm this exact object, scope and action" });
    fireEvent.click(draftCheckbox);
    expect(draftCheckbox).toBeChecked();
    fireEvent.click(screen.getByTestId("first-session-draft-cancel"));
    expect(screen.queryByTestId("first-session-draft-heading")).toBeNull();

    // Busy aria-busy during async quote fetch + staged preview focus & Cancel
    f2.driver.preview.mockImplementationOnce(
      () => new Promise((resolve) => {
        resolvePreview = resolve;
      }),
    );
    fireEvent.click(scheduleBtn);
    await waitFor(() => expect(scheduleBtn).toHaveAttribute("aria-busy", "true"));
    resolvePreview(f2.preview);
    const previewHeading = await screen.findByTestId("first-session-preview-heading");
    await waitFor(() => expect(document.activeElement).toBe(previewHeading));
    const previewCancel = screen.getByTestId("first-session-preview-cancel");
    await waitFor(() => expect(previewCancel).toBeEnabled());
    const previewSubmit = screen.getByRole("button", { name: "Submit this action myself" });
    expect(previewSubmit.getAttribute("aria-describedby")).toContain("first-session-preview-consent-hint");
    fireEvent.click(previewCancel);
    expect(screen.queryByTestId("first-session-preview-heading")).toBeNull();
  });

  it("V21: validates positive integer transfer amount against held stock max and injects 2.75rem touch/overflow styles", async () => {
    buildFirstSessionFixture({ canTransfer: true });
    const transferBtn = await screen.findByRole("button", { name: "Review material transfer" });
    const amountInput = screen.getByRole("spinbutton", { name: "Supply amount" });
    expect(amountInput).toHaveAttribute("max", "4");
    expect(transferBtn).toBeEnabled();

    fireEvent.input(amountInput, { target: { value: "9" } });
    expect(amountInput).toHaveAttribute("aria-invalid", "true");
    expect(amountInput).toHaveAttribute("aria-describedby", "first-session-transfer-amount-error");
    expect(screen.getByTestId("first-session-transfer-amount-error")).toHaveTextContent("Supply amount cannot exceed held stock (max 4).");
    expect(transferBtn).toBeDisabled();

    fireEvent.input(amountInput, { target: { value: "0" } });
    expect(screen.getByTestId("first-session-transfer-amount-error")).toHaveTextContent("Enter a whole number greater than 0.");
    expect(transferBtn).toBeDisabled();

    fireEvent.input(amountInput, { target: { value: "3" } });
    expect(amountInput).not.toHaveAttribute("aria-invalid");
    expect(screen.queryByTestId("first-session-transfer-amount-error")).toBeNull();
    expect(transferBtn).toBeEnabled();

    expect(modelConnectionStyles).toContain(".first-session-pane select, .first-session-pane input[type=number], .first-session-pane button");
    expect(modelConnectionStyles).toContain("min-height: 2.75rem");
    expect(modelConnectionStyles).toContain("overflow-wrap: anywhere");
  });

  it("V22: removes root aria-live on #viewer-world-feed, preserves filter bar & reset action when active filter has <2 events, and resets controls on worldId change", () => {
    const tr = (_loc, _zh, en) => en;
    const [feed, setFeed] = createSignal({
      status: "ready",
      worldId: "world-alpha",
      reorgEpoch: 1,
      events: [
        { event_seq: 1, kind: "resource_change", summary: "Ore +2", receipt_ref: null },
        { event_seq: 2, kind: "resource_transfer", summary: "Ingot +1", receipt_ref: null },
      ],
    });

    const { container } = render(() => <WorldFeedPanel feed={feed} locale={() => "en"} tr={tr} />);
    const rootDetails = container.querySelector("#viewer-world-feed");
    expect(rootDetails).not.toHaveAttribute("aria-live");
    expect(container.querySelector("[data-world-feed-summary-status]")).toHaveAttribute("aria-live", "polite");

    // Select crisis filter (0 matching events), then drop total events to 1 -> filter bar stays visible + reset pill works
    fireEvent.click(container.querySelector('[data-world-feed-filter="crisis"]'));
    fireEvent.click(screen.getByTestId("world-feed-order-toggle"));
    setFeed({
      status: "ready",
      worldId: "world-alpha",
      reorgEpoch: 1,
      events: [{ event_seq: 2, kind: "resource_transfer", summary: "Ingot +1", receipt_ref: null }],
    });
    expect(container.querySelector(".world-feed__filters")).not.toBeNull();
    const resetBtn = screen.getByTestId("world-feed-filter-reset");
    fireEvent.click(resetBtn);
    expect(container.querySelectorAll("[data-world-feed-event]")).toHaveLength(1);

    // Re-activate filter + newestFirst, then switch worldId -> resets to all & oldest-first
    setFeed({
      status: "ready",
      worldId: "world-alpha",
      reorgEpoch: 1,
      events: [
        { event_seq: 1, kind: "resource_change", summary: "Ore +2", receipt_ref: null },
        { event_seq: 2, kind: "resource_transfer", summary: "Ingot +1", receipt_ref: null },
      ],
    });
    fireEvent.click(container.querySelector('[data-world-feed-filter="crisis"]'));
    expect(container.querySelector('[data-world-feed-filter="crisis"]')).toHaveAttribute("aria-pressed", "true");
    setFeed({
      status: "ready",
      worldId: "world-beta",
      reorgEpoch: 1,
      events: [
        { event_seq: 10, kind: "resource_change", summary: "Beta ore", receipt_ref: null },
        { event_seq: 11, kind: "resource_transfer", summary: "Beta ingot", receipt_ref: null },
      ],
    });
    expect(container.querySelector('[data-world-feed-filter="all"]')).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("world-feed-order-toggle")).toHaveAttribute("aria-pressed", "false");
  });

  it("V23: ignores non-agent selectedId, scopes ARIA live/busy/describedby to survey button & receipt/error, and resets scope on world/agent switch", async () => {
    const calls = [];
    let resolveSurvey;
    const [coreState, setCoreState] = createSignal({
      worldId: "world-1",
      selectedKind: "location",
      selectedId: "loc-not-an-agent",
      snapshot: {
        model: {
          agents: { "agent-rover-1": { id: "agent-rover-1" }, "agent-rover-2": { id: "agent-rover-2" } },
          locations: { "site.alpha": { id: "site.alpha", name: "Alpha Ridge" } },
        },
        player_gameplay: {
          subsurface_site_masks: { "site.alpha": { unrevealed_subsurface_layer: true } },
        },
      },
    });
    const core = {
      get state() {
        return coreState();
      },
      sendAgencyControl: vi.fn((...args) => {
        calls.push(args);
        return new Promise((resolve) => {
          resolveSurvey = resolve;
        });
      }),
    };

    const { container } = render(() => <SubsurfaceDiscoverySurface locale="en-US" core={core} />);
    const section = container.querySelector("[data-subsurface-discovery-surface]");
    expect(section).not.toHaveAttribute("aria-live");

    const surveyBtn = container.querySelector('[data-subsurface-survey-btn="site.alpha"]');
    fireEvent.click(surveyBtn);
    await waitFor(() => expect(surveyBtn).toHaveAttribute("aria-busy", "true"));
    // Because selectedKind === "location", active agent falls back to first model agent ("agent-rover-1"), NOT "loc-not-an-agent"
    expect(calls[0][0]).toBe("agent-rover-1");

    resolveSurvey({ ok: true });
    await waitFor(() => expect(surveyBtn).not.toHaveAttribute("aria-busy"));
    const receiptEl = container.querySelector('[data-subsurface-survey-receipt="site.alpha"]');
    expect(receiptEl).toHaveAttribute("role", "status");
    expect(receiptEl).toHaveAttribute("aria-live", "polite");
    expect(surveyBtn).toHaveAttribute("aria-describedby", receiptEl.id);

    // Switch worldId -> resets surveyStore scope so button returns to dispatchable state
    setCoreState({
      ...coreState(),
      worldId: "world-2",
    });
    await waitFor(() => {
      expect(container.querySelector('[data-subsurface-survey-receipt="site.alpha"]')).toBeNull();
      expect(container.querySelector('[data-subsurface-survey-btn="site.alpha"]')).toBeEnabled();
    });
  });

  it("V24: enforces >= 44px coarse/mobile touch targets across collapse, subsurface, world-feed filter, and dilemma stage pills within <= 1200 line budgets", () => {
    const viewerDir = path.resolve(import.meta.dirname, "..");
    const checks = [
      ["viewer_terminal_shell_base.css", ".world-feed__collapse-btn, .subsurface-action-btn { min-height: 44px;"],
      ["viewer_terminal_shell_panels.css", ".world-feed__filter-pill { min-height: 44px;"],
      ["viewer_base_tokens.css", ".dilemma-stage-pill { min-height: 44px;"],
    ];
    for (const [filename, expectedRule] of checks) {
      const content = fs.readFileSync(path.join(viewerDir, filename), "utf8");
      const lineCount = content.split("\n").length - (content.endsWith("\n") ? 1 : 0);
      expect(content).toContain(expectedRule);
      expect(lineCount).toBeLessThanOrEqual(1200);
    }
  });
});
