import fs from "node:fs";
import path from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BrowserCanonicalEntry } from "./browser_canonical_entry.jsx";
import { BrowserDeviceModelPanel } from "./browser_device_model_panel.jsx";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";
import { boundedFirstProductionSelection } from "./browser_game_permit.js";
import { PixelWorldEvolutionExplorer } from "./pixel_world_world_view_evolution.jsx";

afterEach(cleanup);

const viewerRoot = path.resolve(import.meta.dirname, "..");

describe("Round-10 Slice UX-28 (#11938): V43-V48 shell, entry, device-model, first-session focus & evolution explorer convergence", () => {
  it("V43 & V44: enforces >= 44px coarse-pointer touch targets on reprioritize, callsign editor, and focus controls within CSS line budgets", () => {
    const layoutCss = fs.readFileSync(path.join(viewerRoot, "viewer_base_layout.css"), "utf8");
    const componentsCss = fs.readFileSync(path.join(viewerRoot, "viewer_base_components.css"), "utf8");

    expect(layoutCss.split("\n").length).toBeLessThanOrEqual(1181);
    expect(layoutCss).toContain(".dilemma-stage-pill { min-height: 44px;");
    expect(layoutCss).toMatch(/\.reprioritize-current-goal__fill,\s*\.reprioritize-preset-chip\s*\{\s*min-height:\s*44px;/);

    expect(componentsCss.split("\n").length).toBeLessThanOrEqual(1171);
    expect(componentsCss).toContain(".agent-callsign-editor input[data-callsign-input]");
    expect(componentsCss).toContain(".agent-callsign-editor .route-handoff-btn");
    expect(componentsCss).toContain(".pixel-world-focus-more-controls > summary { min-height: 44px; height: auto; }");
  });

  it("V45: marks verify button aria-busy and announces localized pending status during BrowserCanonicalEntry verification", async () => {
    let resolveSession;
    const accountClient = {
      session: vi.fn(() => new Promise((resolve) => { resolveSession = resolve; })),
    };
    render(() => (
      <BrowserCanonicalEntry
        locale="zh-CN"
        accountClient={accountClient}
        config={{ world: { world_id: "w-1", genesis_digest: "g-1" } }}
      />
    ));

    const verifyBtn = screen.getByRole("button", { name: "核对登录与玩家身份" });
    expect(verifyBtn).toBeDisabled();
    expect(verifyBtn).toHaveAttribute("aria-busy", "true");
    expect(screen.getByRole("status")).toHaveTextContent("正在核对登录与玩家身份…");

    resolveSession({ api_version: 2, ok: true, authentication: { state: "expired" } });
    await waitFor(() => expect(verifyBtn).not.toHaveAttribute("aria-busy"));
    expect(screen.getByRole("status")).toHaveTextContent("请先在账号面板完成登录。");
  });

  it("V46: exposes aria-busy and live pending status during BrowserDeviceModelPanel capability and probe checks", async () => {
    let finishAvailability;
    let finishProbe;
    const session = {
      subscribe: () => () => {},
      snapshot: () => ({ revision: 1, source: "device", phase: "idle", checked: false }),
      availability: vi.fn(() => new Promise((resolve) => { finishAvailability = resolve; })),
      probe: vi.fn(() => new Promise((resolve) => { finishProbe = resolve; })),
    };

    const view = render(() => (
      <BrowserDeviceModelPanel session={() => session} executionReady={true} locale="zh-CN" />
    ));

    const capBtn = view.getByRole("button", { name: "检查设备能力" });
    fireEvent.click(capBtn);

    expect(capBtn).toHaveAttribute("aria-busy", "true");
    expect(view.container.querySelector("details.model-connection-panel")).toHaveAttribute("aria-busy", "true");
    expect(view.getByRole("status")).toHaveTextContent("正在检查设备模型…");

    finishAvailability("available");
    await waitFor(() => expect(capBtn).not.toHaveAttribute("aria-busy"));

    fireEvent.click(view.getByRole("checkbox", { name: /同意最多两次本地工具检查/ }));
    const probeBtn = view.getByRole("button", { name: "检查本地模型连接" });
    fireEvent.click(probeBtn);
    expect(probeBtn).toHaveAttribute("aria-busy", "true");
    expect(view.getByRole("status")).toHaveTextContent("正在检查设备模型…");

    finishProbe({ source: "device" });
    await waitFor(() => expect(probeBtn).not.toHaveAttribute("aria-busy"));
  });

  it("V47: restores keyboard focus to opener button on draft/quote cancel (even if focus moves while preview is pending) and exposes single role=alert on transfer amount error", async () => {
    const fence = { agent_id: "agent", task_id: "task", task_revision: "1", active_goal_reference: { goal_ref: "goal" } };
    const selection = boundedFirstProductionSelection({
      factory: "factory",
      recipe: "recipe.smelter.iron_ingot",
      batches: 1,
      maxElectricity: 8,
      maxConsume: [{ kind: "iron_ore", amount: 4 }, { kind: "carbon_fuel", amount: 1 }, { kind: "maintenance_part", amount: 1 }],
    }, "agent");
    const claim = {
      agent_id: "agent", owner_binding: "owner", offer_id: "offer", slot_id: "slot", site_id: "site",
      factory_id: "factory", location_id: "location", profile_id: "ordinary-industrial-starter-v1",
      profile_revision: 1, recipe_id: "recipe.smelter.iron_ingot",
      materials: { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 },
    };
    const observation = {
      owner: {
        logical_tick: 5,
        view: {
          canonical_agent_owner: { agent_id: "agent" },
          native_delegation_source_id: "source",
          native_delegation_authorizations: ["ScheduleRecipe", "BuildFactory", "TransferMaterial"].map((action) => ({
            grant: {
              grant_id: action,
              source_id: "source",
              agent_id: "agent",
              object_id: action === "TransferMaterial" ? "agent:agent->site:site:iron_ore" : "factory",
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
            claim,
            offers: {
              offer: {
                offer: { offer_id: "offer", materials: claim.materials, slots: { slot: { factory_id: "factory", site_id: "site", construction_electricity: 8 } } },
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
            material_ledgers: { "agent:agent": { iron_ore: 4 }, "site:site": { iron_ore: 4, carbon_fuel: 1, maintenance_part: 1 } },
            factories: { factory: { factory_id: "factory", site_id: "site", builder_agent_id: "agent", site_location_id: "location", input_ledger: "site:site" } },
            agent_location_authorities: { agent: { active: true, agent_id: "agent", location_id: "location" } },
            factory_site_authorities: { site: { active: true, chunk_ready: true, site_id: "site", location_id: "location", owner_agent_id: "agent" } },
            location_anchors: { location: { active: true, location_id: "location" } },
          },
        },
      },
    };
    const [state] = createSignal({ ready: true, phase: "ready", fence });
    let resolveDelayedPreview;
    const driver = {
      modelSource: "byok",
      firstSessionView: vi.fn(async () => observation),
      operationId: vi.fn((domain) => domain),
      nextPreviewPermitId: vi.fn(async () => "preview-id"),
      endPreview: vi.fn(async () => {}),
      preview: vi.fn(() => new Promise((resolve) => { resolveDelayedPreview = resolve; })),
      nativeGrant: vi.fn(async () => {}),
      directAction: vi.fn(async () => {}),
      starterClaim: vi.fn(async () => ({})),
      modelSession: { snapshot: () => ({ checked: true, hasKey: true }) },
      start: vi.fn(async () => {}),
    };

    render(() => <BrowserFirstSessionPane locale="en" driver={() => driver} state={state} />);

    const transferBtn = await screen.findByRole("button", { name: "Review material transfer" });
    const amountInput = screen.getByLabelText("Supply amount");
    fireEvent.input(amountInput, { target: { value: "0" } });

    const fieldError = await screen.findByTestId("first-session-transfer-amount-error");
    expect(fieldError).toHaveAttribute("role", "alert");
    expect(screen.getAllByRole("alert")).toHaveLength(1);

    fireEvent.input(amountInput, { target: { value: "2" } });
    transferBtn.focus();
    fireEvent.click(transferBtn);

    const draftHeading = await screen.findByTestId("first-session-draft-heading");
    await waitFor(() => expect(document.activeElement).toBe(draftHeading));

    fireEvent.click(screen.getByTestId("first-session-draft-cancel"));
    await waitFor(() => expect(document.activeElement).toBe(transferBtn));

    const quoteBtn = screen.getByRole("button", { name: "Review one-batch authority and full quote" });
    quoteBtn.focus();
    fireEvent.click(quoteBtn);

    // Move focus to another enabled control while the asynchronous quote preview is still pending.
    await waitFor(() => expect(driver.preview).toHaveBeenCalledTimes(1));
    amountInput.focus();
    expect(document.activeElement).toBe(amountInput);
    resolveDelayedPreview({ permitId: "preview-id", confirmedFence: fence, contextOperationId: "preview:fixture", selection });

    const previewHeading = await screen.findByTestId("first-session-preview-heading");
    await waitFor(() => expect(document.activeElement).toBe(previewHeading));
    const previewCancelBtn = screen.getByTestId("first-session-preview-cancel");
    await waitFor(() => expect(previewCancelBtn).toBeEnabled());

    fireEvent.click(previewCancelBtn);
    await waitFor(() => expect(document.activeElement).toBe(quoteBtn));
  });

  it("V48: exposes aria-pressed/data-selected on PixelWorldEvolutionExplorer items and renders full-width Chinese colon", () => {
    const [selection, setSelection] = createSignal({ kind: "world_event", id: "ev-1" });
    const viewData = {
      world_id: "w-1",
      reorg_epoch: 0,
      source_cut: "cut-1",
      aggregates: [{ aggregate_id: "agg-1", label: "北区工业带", member_count: 3, provenance: { freshness: "current" } }],
      events: [{
        event_id: "ev-1",
        label: "首批铁锭出炉",
        freshness: "current",
        logical_time: 128,
        source_class: "runtime_journal_payload",
        source_cut: "cut-1",
        identity: { world_id: "w-1", reorg_epoch: 0 },
        position: { x_cm: "100", y_cm: "200", z_cm: "0" },
      }],
    };

    render(() => (
      <PixelWorldEvolutionExplorer
        view={viewData}
        selection={selection()}
        onSelect={setSelection}
        text={(zh) => zh}
        freshnessLabel={() => "最新"}
      />
    ));

    const aggBtn = screen.getByRole("button", { name: "北区工业带" });
    const evBtn = screen.getByRole("button", { name: "首批铁锭出炉" });

    expect(aggBtn).toHaveAttribute("aria-pressed", "false");
    expect(evBtn).toHaveAttribute("aria-pressed", "true");
    expect(evBtn).toHaveAttribute("data-selected", "true");
    expect(screen.getByText("逻辑时间：128")).toBeInTheDocument();

    fireEvent.click(aggBtn);
    expect(aggBtn).toHaveAttribute("aria-pressed", "true");
    expect(evBtn).toHaveAttribute("aria-pressed", "false");
  });
});
