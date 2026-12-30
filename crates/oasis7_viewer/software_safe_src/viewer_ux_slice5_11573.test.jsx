import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createBrowserModelStore } from "./browser_model_store.js";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { BrowserByokSurface } from "./browser_byok_surface.jsx";
import { AgentClaimPanel } from "./viewer_agent_claim_panel.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { DeviceControlPanel } from "./viewer_device_control_panel.jsx";
import { InteractionAdvancedPanels, localizeAssetPolicyToken } from "./viewer_interaction_advanced_panels.jsx";
import { ViewerEntryMenu } from "./viewer_hosted_login_gate.jsx";
import { formatLocalizedTargetResources, formatReadableCardResources } from "./target_resource_format.js";
import * as core from "./domain_models/viewer_state_selectors.js";

afterEach(cleanup);

describe("Viewer UI/UE & Accessibility Convergence Slice UX-5 (I7–I12, Issue #11573)", () => {
  it("I7: trims pasted trailing newlines in BrowserModelStore while still rejecting embedded newlines", async () => {
    const records = new Map();
    const storage = { getItem: (k) => records.get(k) ?? null, setItem: (k, v) => records.set(k, v) };
    const locks = { request: (_n, _o, fn) => Promise.resolve().then(fn) };
    const store = createBrowserModelStore({ accountId: "acct-i7", storage, locks });

    const saved = await store.save("  sk-live-pasted-key\r\n", 0);
    expect(await store.credential(saved.revision)).toBe("sk-live-pasted-key");
    await expect(store.save("sk-embedded\nnewline", saved.revision)).rejects.toMatchObject({ code: "invalid_key" });
  });

  it("I7: supports key visibility toggle, probe prerequisite hint, and two-step forget confirmation in BrowserModelConnectionPanel", async () => {
    let snap = { revision: 0, hasKey: false, checked: false, callsReserved: 0, tokensReserved: 0 };
    const api = {
      snapshot: () => snap,
      subscribe: () => () => {},
      dispose: vi.fn(),
      save: vi.fn(async (k) => { snap = { ...snap, revision: 1, hasKey: true, lastSaved: k }; }),
      probe: vi.fn(async () => {}),
      stop: vi.fn(async () => {}),
      forget: vi.fn(async () => { snap = { ...snap, hasKey: false }; }),
      logout: vi.fn(async () => {}),
    };
    const onStop = vi.fn();
    const view = render(() => (
      <BrowserModelConnectionPanel accountId="owner" executionReady={true} locale="en" createSession={() => api} onStop={onStop} />
    ));

    const input = view.getByLabelText("Inference API key");
    expect(input.getAttribute("type")).toBe("password");
    const toggleBtn = view.getByTestId("byok-toggle-key-visibility");
    fireEvent.click(toggleBtn);
    expect(input.getAttribute("type")).toBe("text");
    expect(view.getByTestId("byok-probe-hint").textContent).toContain("Save an API key above first");

    fireEvent.input(input, { target: { value: "  sk-trimmed-secret  " } });
    fireEvent.click(view.getByLabelText(/I agree to save/));
    fireEvent.submit(view.container.querySelector("form"));
    await waitFor(() => expect(api.save).toHaveBeenCalledWith("sk-trimmed-secret", 0));
    await waitFor(() => expect(view.getByRole("button", { name: "Disconnect and forget" }).disabled).toBe(false));
    expect(input.getAttribute("type")).toBe("password");

    fireEvent.click(view.getByRole("button", { name: "Disconnect and forget" }));
    expect(api.forget).not.toHaveBeenCalled();
    fireEvent.click(view.getByTestId("byok-cancel-forget-connection"));
    expect(view.getByRole("button", { name: "Disconnect and forget" })).toBeTruthy();

    fireEvent.click(view.getByRole("button", { name: "Disconnect and forget" }));
    fireEvent.click(view.getByTestId("byok-confirm-forget-connection"));
    await waitFor(() => expect(api.forget).toHaveBeenCalledTimes(1));
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it("I7: collapses raw diagnostic codes and fence tuples, disables stopped entry button, and gates Forget local key in BrowserByokSurface", async () => {
    const fence = { world_id: "w1", owner_binding: "own", agent_id: "ag1", task_id: "tk1", active_goal_reference: { goal_ref: "g1" } };
    const forget = vi.fn(async () => {});
    const session = {
      snapshot: () => ({ phase: "inspected", ready: true, fence, goal: "Refine 10 iron ingots" }),
      subscribe: () => () => {},
      dispose: vi.fn(),
      stop: vi.fn(),
      forget,
      prepare: vi.fn(async () => { throw Object.assign(new Error(), { code: "legacy_migration_required" }); }),
      modelSession: { subscribe: () => () => {}, snapshot: () => ({ hasKey: false, checked: false }) },
    };
    const view = render(() => (
      <BrowserByokSurface
        protocolLoader={async () => ({})}
        createOwnerEntry={() => ({ inspect: async () => ({ state: "ready", agentId: "ag1", taskId: "tk1" }), dispose: vi.fn() })}
        config={{ servicePublicKey: "key", byokEnabled: true }}
        accountId="acct"
        agentId="ag1"
        ownerSigner={{ publicKey: "own", sign: vi.fn() }}
        locale="en"
        createSession={() => session}
      />
    ));

    await view.findByTestId("byok-fence-diagnostics");
    expect(view.getByTestId("byok-fence-diagnostics").hasAttribute("open")).toBe(false);
    expect(view.getByTestId("byok-start-agent-hint").textContent).toContain("Save an API key");

    fireEvent.click(view.getByRole("button", { name: "Forget local key" }));
    expect(forget).not.toHaveBeenCalled();
    fireEvent.click(view.getByTestId("byok-confirm-forget-local-key"));
    await waitFor(() => expect(forget).toHaveBeenCalledTimes(1));

    fireEvent.click(view.getByLabelText(/Confirm the existing task/));
    fireEvent.click(view.getByRole("button", { name: "Check task and register executor" }));
    await waitFor(() => expect(view.getByTestId("byok-alert-diagnostics")).toBeTruthy());
    expect(view.getByTestId("byok-alert-guidance").textContent).not.toContain("code=");
    expect(view.getByTestId("byok-alert-diagnostics").textContent).toContain("legacy_migration_required");

    const stopBtn = view.getByRole("button", { name: "Stop entry preparation" });
    fireEvent.click(stopBtn);
    expect(stopBtn.disabled).toBe(true);
  });

  it("I8: renders visible disabled reason and aria-describedby on AgentClaimPanel when claim data is absent", () => {
    const SimpleCard = (p) => <section><h2>{p.title}</h2>{p.children}</section>;
    const view = render(() => (
      <AgentClaimPanel CalloutCard={SimpleCard} locale="en" gameplay={{ agentClaim: null }} renderGameplayAction={vi.fn()} />
    ));
    const reasonEl = view.getByTestId("agent-claim-disabled-reason");
    expect(reasonEl.textContent).toContain("has no Agent claim data");
    const claimBtn = view.getByRole("button", { name: "Claim Agent" });
    expect(claimBtn.disabled).toBe(true);
    expect(claimBtn.getAttribute("aria-describedby")).toBe("agent-claim-disabled-reason");
  });

  it("I9: gates standing-policy revocation behind confirmation, explains in-flight lock, and uses role=alert on errors", async () => {
    const sendAgencyControl = vi.fn().mockResolvedValue({ ok: true });
    const [gp] = createSignal({
      standing_policies: [
        {
          policy_id: "pol-active-revoke",
          revision: 2,
          status: { status: "paused_by_owner" },
        },
        {
          policy_id: "pol-pending-lock",
          revision: 3,
          status: { status: "paused_by_owner" },
          last_submitted_request: { disposition: { state: "outcome_unknown" } },
        },
      ],
      starter_cognitive_folding: {
        owner_electricity: 20,
        secondary_drawer_default_collapsed: true,
        pipeline_summary: {
          stages: [{ stage: "awaiting_settlement", count: 1, entries: [{ bucket: "b1", summary: "Job 1", blocker_code: "thermal_throttled" }] }],
        },
      },
    });
    const fakeCore = {
      get state() {
        return {
          logicalTime: 5,
          snapshot: { player_gameplay: gp() },
          lastAgencyControlResponse: { status: "error", error: { message: "Policy revision mismatch" } },
        };
      },
      sendAgencyControl,
    };
    const view = render(() => <StandingPolicyDilemmaSurface core={fakeCore} agentId="agent-1" locale="en" />);

    expect(view.getByTestId("policy-locked-reason-pol-pending-lock").textContent).toContain("reconcile the original request");
    const errEl = view.container.querySelector("[data-dilemma-error]");
    expect(errEl?.getAttribute("role")).toBe("alert");

    const stageBtn = view.container.querySelector("[data-pipeline-stage='awaiting_settlement']");
    expect(stageBtn?.textContent).toContain("awaiting settlement");
    fireEvent.click(stageBtn);
    expect(view.container.textContent).toContain("thermal throttled");

    const revokeBtn = view.container.querySelector("[data-revoke-standing-policy='pol-active-revoke']");
    fireEvent.click(revokeBtn);
    expect(sendAgencyControl).not.toHaveBeenCalled();
    fireEvent.click(view.container.querySelector("[data-confirm-revoke-standing-policy='pol-active-revoke']"));
    await waitFor(() => expect(sendAgencyControl).toHaveBeenCalledWith(
      "agent-1",
      { operation: "revoke_standing_policy", policy_id: "pol-active-revoke", expected_policy_revision: 2 },
      null,
      { awaitAck: true },
    ));
  });

  it("I10: formats market quotes and handover previews cleanly and copies generated device handover code", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(globalThis.navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    let current = false;
    const run = vi.fn(async (cmd) => {
      if (cmd.kind === "status") {
        return { current, installed: current, agent: "A", world: "W", pending: false, control: { logical_tick: "10", generation: "1", proof_until_tick: "30" } };
      }
      if (cmd.kind === "target") {
        return { handover_id: "ho-42", device_fingerprint: "fp-abcdef1234567890fedcba" };
      }
      if (cmd.kind === "scope") {
        return { task_id: "task-1", factories: ["smelter-1"] };
      }
      if (cmd.kind === "preview" && cmd.choice.kind === "single") {
        return {
          kind: "single",
          world: "W",
          genesis: "G",
          request: { change: { grant: { task_id: "task-1", max_batches: "2", valid_until_tick: "30", approval: { single: true } } } },
        };
      }
      if (cmd.kind === "preview" && cmd.choice.kind === "produce") {
        return {
          kind: "produce",
          world: "W",
          genesis: "G",
          request: { factory_id: "smelter-1" },
          summary: {
            power: "6",
            duration: 2,
            consume: [{ kind: "iron_ore", amount: 2 }],
            produce: [{ kind: "iron_ingot", amount: 1 }],
            market: [{
              kind: "iron_ore",
              requested_amount: 4,
              local_available_amount: 1,
              world_available_amount: 20,
              local_deficit_amount: 3,
              transit_loss_bps: 250,
              governance_tax_bps: 100,
              effective_cost_index_ppm: 1_150_000,
            }],
          },
        };
      }
      throw new Error(`unexpected ${cmd.kind}`);
    });

    const view = render(() => <DeviceControlPanel accountId="acct" open={async () => ({ close: vi.fn(), run })} t={(_zh, en) => en} />);
    const prepBtn = await view.findByRole("button", { name: "Prepare this device" });
    fireEvent.click(prepBtn);
    const copyBtn = await view.findByTestId("device-copy-handover-code");
    Object.defineProperty(globalThis.navigator, "clipboard", {
      value: undefined,
      configurable: true,
    });
    fireEvent.click(copyBtn);
    expect(copyBtn.textContent).toBe("Copy code");
    expect(view.getByRole("status").textContent).toContain("select and copy the handover code manually");

    Object.defineProperty(globalThis.navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    fireEvent.click(copyBtn);
    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(copyBtn.textContent).toBe("Code copied"));

    fireEvent.click(view.getByRole("button", { name: "Inspect original task and factories" }));
    const codeArea = await view.findByLabelText("Target device code");
    fireEvent.input(codeArea, { target: { value: JSON.stringify({ handover_id: "ho-42", device_fingerprint: "fp-abcdef1234567890fedcba" }) } });
    fireEvent.click(view.getByRole("button", { name: "Review one-time approval" }));
    const handoverPreview = await view.findByTestId("device-handover-preview");
    expect(handoverPreview.textContent).toContain("Handover: ho-42");
    expect(handoverPreview.textContent).not.toContain("{");

    fireEvent.click(view.getByRole("button", { name: "Cancel" }));
    current = true;
    fireEvent.click(view.getByRole("button", { name: "Refresh" }));
    await waitFor(() => expect(view.getByRole("button", { name: "Inspect original task and factories" })).toBeEnabled());
    fireEvent.click(view.getByRole("button", { name: "Inspect original task and factories" }));
    const quoteBtn = await view.findByRole("button", { name: "Quote one batch of iron ingots" });
    fireEvent.click(quoteBtn);
    const marketEl = await view.findByTestId("device-market-quote");
    expect(marketEl.textContent).toContain("Iron ore · Req 4 · Local 1 · World 20 · Deficit 3 · Transit 2.50% · Tax 1.00% · Cost idx 1.15x");
    expect(marketEl.textContent).not.toContain("[{");
  });

  it("I11: humanizes asset policy tokens, toggles strong-auth approval code visibility, and gates prompt rollback behind confirmation", () => {
    expect(localizeAssetPolicyToken("preview_only", "en")).toBe("Preview only");
    expect(localizeAssetPolicyToken("blocked", "en")).toBe("Blocked");
    expect(localizeAssetPolicyToken("blocked", "zh")).toBe("受限");

    const prevMode = core.state.hostedAccess;
    const prevRollback = core.state.promptDraft.rollbackTargetVersion;
    const sendSpy = vi.spyOn(core, "sendPromptControl").mockImplementation(() => {});
    try {
      core.state.hostedAccess = { deployment_mode: "hosted_public_join" };
      core.state.promptDraft.rollbackTargetVersion = 2;
      const [tickRev, setTickRev] = createSignal(0);
      const [curVer, setCurVer] = createSignal(3);
      const PanelSection = (p) => <section><h3>{p.title}</h3>{p.children}</section>;
      const view = render(() => (
        <InteractionAdvancedPanels
          locale={() => "en"}
          PanelSection={PanelSection}
          FeedbackCard={() => null}
          promptVersionState={() => {
            tickRev();
            return { currentVersion: curVer(), nextRollbackTargetVersion: 2, restoredFromVersion: null };
          }}
          promptOverridesVisible={() => true}
          promptSettingsSummary={() => "Expanded"}
          canControlSelectedAgent={() => true}
          promptSettingsButtonLabel={() => "Hide Prompt Overrides"}
          promptControlsEnabled={() => true}
          promptControlDisabledReason={() => ""}
          authSurface={() => ({ capabilities: { prompt_control: { enabled: true } } })}
          promptFeedback={() => null}
          promptFeedbackDisplay={() => null}
          promptRecoveryRequired={() => false}
          mainTokenTransferCapability={() => ({ enabled: false, code: "blocked" })}
          assetLaneStatusText={() => localizeAssetPolicyToken("blocked", "en")}
          mainTokenTransferPolicy={() => ({ required_auth: "strong_auth", availability: "preview_only" })}
          assetLaneDetail={() => "Blocked"}
        />
      ));

      const codeInput = view.container.querySelector("#strong-auth-approval-code");
      expect(codeInput?.getAttribute("type")).toBe("password");
      fireEvent.click(view.getByTestId("toggle-strong-auth-code-visibility"));
      expect(codeInput?.getAttribute("type")).toBe("text");

      const rollbackBtn = view.getByRole("button", { name: "Rollback Prompt" });
      expect(rollbackBtn.disabled).toBe(false);
      fireEvent.click(rollbackBtn);
      expect(sendSpy).not.toHaveBeenCalled();
      // Unrelated world snapshot revision tick must NOT cancel open confirmation
      setTickRev((n) => n + 1);
      expect(view.getByTestId("prompt-confirm-rollback")).toBeTruthy();
      fireEvent.click(view.getByTestId("prompt-confirm-rollback"));
      expect(sendSpy).toHaveBeenCalledWith("rollback", { toVersion: 2 });

      // Changing prompt version resets open confirmation
      fireEvent.click(view.getByRole("button", { name: "Rollback Prompt" }));
      expect(view.queryByTestId("prompt-confirm-rollback")).toBeTruthy();
      setCurVer(4);
      expect(view.queryByTestId("prompt-confirm-rollback")).toBeNull();
    } finally {
      core.state.hostedAccess = prevMode;
      core.state.promptDraft.rollbackTargetVersion = prevRollback;
      sendSpy.mockRestore();
    }
  });

  it("I12: dismisses ViewerEntryMenu on Escape and outside pointerdown, and formats structured resource records without JSON.stringify", () => {
    expect(formatLocalizedTargetResources({ iron_ingot: { amount: 12 }, electricity: { available: 45, capacity: 100 } }, "zh"))
      .toBe("精炼铁锭 ×12 · 电力 45/100");
    const enFormatted = formatReadableCardResources({ iron_ingot: { amount: 12 }, electricity: { available: 45, capacity: 100 } }, "en");
    expect(enFormatted).toContain("×12");
    expect(enFormatted).toContain("45/100");
    expect(enFormatted).not.toContain("{");

    const view = render(() => (
      <div>
        <button type="button" data-testid="outside-target">Outside</button>
        <ViewerEntryMenu
          observeViewerStateRevision={() => 0}
          buildViewerEntryUrls={() => ({ softwareSafeUrl: "/viewer.html" })}
        />
      </div>
    ));
    const details = view.container.querySelector("details.entry-menu");
    const summary = details.querySelector("summary");
    details.open = true;
    fireEvent.keyDown(details, { key: "Escape" });
    expect(details.open).toBe(false);
    expect(document.activeElement).toBe(summary);

    details.open = true;
    fireEvent.pointerDown(view.getByTestId("outside-target"));
    expect(details.open).toBe(false);
  });
});
