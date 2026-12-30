// @vitest-environment jsdom
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { StarterOcRequiredGate } from "./viewer_starter_oc_panels.jsx";
import { clearStarterOcClaimPending, markStarterOcClaimPending } from "./viewer_starter_oc_controller.js";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";
import { BrowserCanonicalEntry } from "./browser_canonical_entry.jsx";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { BrowserDeviceModelPanel } from "./browser_device_model_panel.jsx";
import { TargetListWindow } from "./target_list_window.jsx";
import { EmptyEntityRecoveryCard, ViewerEntryMenu } from "./viewer_hosted_login_gate.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { InteractionAdvancedPanels } from "./viewer_interaction_advanced_panels.jsx";
import { tr } from "./viewer_i18n.js";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("Issue #11536 Slice UX-2 (I1-I6): onboarding focus trap, safe-alternative helpers, 4-step progress rail, BYOK meters, style dedup, pagination & humanized copy", () => {
  it("I1: traps focus inside StarterOcRequiredGate, pauses auto-advance while hovered, exposes explicit Continue button, and restores previous focus on close", async () => {
    vi.useFakeTimers();
    const prevSnapshot = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    const prevLocale = core.state.uiLocale;
    const prevPending = core.state.starterOcOnboardingClaimPending;
    const prevDone = core.state.starterOcOnboardingCompletedAgentId;
    try {
      core.state.uiLocale = "zh";
      core.state.auth = { ...core.state.auth, available: true, boundAgentId: "agent-0", playerId: "p-1" };
      core.state.starterOcOnboardingCompletedAgentId = "";
      markStarterOcClaimPending({ actionId: "claim_starter_oc", targetAgentId: "agent-0" });

      const [credited, setCredited] = createSignal(false);
      const [rev, setRev] = createSignal(0);
      const syncSnapshot = () => {
        core.state.snapshot = {
          model: {
            agents: { "agent-0": { id: "agent-0", resources: { oc: credited() ? 10 : 0 } } },
            locations: { "loc-0": { id: "loc-0" } },
          },
          player_gameplay: {
            starter_oc_required: !credited(),
            available_actions: credited()
              ? [{ action_id: "first_agent_chat", label: "开始第一次 Agent 聊天", protocol_action: "agent_chat", execute_kind: "agent_chat", target_agent_id: "agent-0" }]
              : [{ action_id: "claim_starter_oc", label: "领取初始 OC", protocol_action: "gameplay_action.submit", execute_kind: "claim_starter_oc", target_agent_id: "agent-0" }],
          },
        };
        setRev((v) => v + 1);
      };
      syncSnapshot();

      const trigger = document.createElement("button");
      trigger.textContent = "前置焦点按钮";
      const outside = document.createElement("button");
      outside.textContent = "背景按钮";
      document.body.append(trigger, outside);
      trigger.focus();

      render(() => (
        <StarterOcRequiredGate
          observeViewerStateRevision={() => rev()}
          FeedbackCard={() => null}
          renderGameplayAction={() => {}}
        />
      ));

      vi.advanceTimersByTime(10);
      const dialog = screen.getByRole("dialog");
      expect(dialog).toHaveAttribute("tabindex", "-1");

      // Focus attempting to escape outside the modal is redirected back inside dialog
      outside.focus();
      expect(dialog.contains(document.activeElement)).toBe(true);

      // Transition to creditConfirmed, hover dialog to hold autoComplete past 1200ms, then click explicit Continue
      setCredited(true);
      syncSnapshot();

      const dialogInner = dialog.querySelector(".auth-gate__dialog");
      fireEvent.mouseEnter(dialogInner);
      vi.advanceTimersByTime(1800);
      expect(screen.queryByRole("dialog")).not.toBeNull();

      const continueBtn = screen.getByTestId("starter-oc-gate-continue");
      fireEvent.click(continueBtn);
      setRev((v) => v + 1);

      expect(screen.queryByRole("dialog")).toBeNull();
      expect(document.activeElement).toBe(trigger);
    } finally {
      core.state.snapshot = prevSnapshot;
      Object.assign(core.state.auth, prevAuth);
      core.state.uiLocale = prevLocale;
      clearStarterOcClaimPending();
      core.state.starterOcOnboardingClaimPending = prevPending;
      core.state.starterOcOnboardingCompletedAgentId = prevDone;
      document.body.innerHTML = "";
    }
  });

  it("I2 & I5: validates malformed JSON cleanly in SafeAlternativePanel, populates sample/appended waypoints, and deduplicates <head> styles across multiple instances", async () => {
    const command = vi.fn(async () => ({}));
    const recover = vi.fn(async () => ({}));
    const sharedCore = {
      state: { logicalTime: 12, safeAlternative: { status: "rejected", record: null, error: "" } },
      safeAlternative: { command, recover },
    };

    const view = render(() => (
      <div>
        <SafeAlternativePanel core={sharedCore} locale="zh" />
        <SafeAlternativePanel core={sharedCore} locale="en" />
      </div>
    ));

    // Only one scoped <style data-viewer-scoped-style="safe-alternative"> in document.head, zero inline <style> inside <details>
    expect(document.head.querySelectorAll('style[data-viewer-scoped-style="safe-alternative"]')).toHaveLength(1);
    expect(view.container.querySelectorAll("details.safe-alternative-panel > style")).toHaveLength(0);

    const zhPanel = view.container.querySelectorAll(".safe-alternative-panel")[0];
    const textarea = zhPanel.querySelector("textarea");
    fireEvent.input(textarea, { target: { value: "{bad-json" } });
    fireEvent.click(zhPanel.querySelector(".safe-alternative-panel__btn--primary"));

    await waitFor(() => {
      const statusText = zhPanel.querySelector(".safe-alternative-panel__status").textContent;
      expect(statusText).toContain("途经点坐标格式无效");
      expect(statusText).not.toContain("SyntaxError");
    });

    // 1-click Fill sample + Add waypoint helpers produce valid coordinate arrays and submit cleanly
    fireEvent.click(zhPanel.querySelector('[data-testid="safe-alt-fill-sample-waypoints"]'));
    expect(JSON.parse(textarea.value)).toHaveLength(2);
    fireEvent.click(zhPanel.querySelector('[data-testid="safe-alt-append-waypoint"]'));
    expect(JSON.parse(textarea.value)).toHaveLength(3);

    fireEvent.click(zhPanel.querySelector(".safe-alternative-panel__btn--primary"));
    await waitFor(() => expect(command).toHaveBeenCalledTimes(1));
  });

  it("I3: renders 4-step progress rail in BrowserFirstSessionPane and plain-language copy + Account Entry trigger in BrowserCanonicalEntry", async () => {
    const [factsPayload, setFactsPayload] = createSignal({
      tick: "10",
      state: {
        agents: { a1: { electricity: 20, materials: { iron_ore: 4 } } },
        factories: {},
        material_ledgers: {},
      },
      starter: { eligible: true, offers: {} },
    });
    const driver = {
      firstSessionView: vi.fn(async () => factsPayload()),
      operationId: () => "op-1",
    };

    const paneView = render(() => (
      <BrowserFirstSessionPane
        locale="zh"
        driver={() => driver}
        state={() => ({ ready: true, phase: "ready", fence: { agent_id: "a1", task_id: "t1" } })}
      />
    ));

    const rail = await screen.findByTestId("first-session-progress-rail");
    const items = Array.from(rail.querySelectorAll("li"));
    expect(items).toHaveLength(4);
    expect(items[0]).toHaveAttribute("data-step-state", "current");
    expect(items[0]).toHaveAttribute("aria-current", "step");
    expect(items[1]).toHaveAttribute("data-step-state", "upcoming");
    paneView.unmount();

    // BrowserCanonicalEntry removes raw participant:<id> jargon and opens entry-menu on click
    const menu = document.createElement("details");
    menu.className = "entry-menu";
    const summary = document.createElement("summary");
    summary.textContent = "入口";
    menu.appendChild(summary);
    document.body.appendChild(menu);

    const entryView = render(() => (
      <BrowserCanonicalEntry
        locale="zh"
        config={{ endpoint: "/v2", world: { world_id: "w1", genesis_digest: "g1" } }}
        accountClient={{ session: vi.fn(async () => ({ api_version: 2, ok: true, authentication: { state: "expired" } })) }}
      />
    ));

    await waitFor(() => expect(screen.getByTestId("canonical-entry-open-account-menu")).toBeInTheDocument());
    expect(entryView.container.textContent).not.toContain("participant:<id>");
    fireEvent.click(screen.getByTestId("canonical-entry-open-account-menu"));
    expect(menu.open).toBe(true);
    menu.remove();
  });

  it("I4 & I5: shows cleared-key security note, consent hint & BoundedProgress meters in BrowserModelConnectionPanel and collapses BrowserDeviceModelPanel when defaultOpen=false", async () => {
    const snap = { revision: 1, hasKey: false, checking: false, checked: false, callsReserved: 3, tokensReserved: 4096, probeCallsReserved: 1, probeTokensReserved: 256 };
    const api = {
      snapshot: () => snap,
      subscribe: () => () => {},
      dispose: vi.fn(),
      save: vi.fn(async () => { throw Object.assign(new Error("auth fail"), { code: "authentication_failed" }); }),
      probe: vi.fn(),
      stop: vi.fn(async () => {}),
      forget: vi.fn(async () => {}),
      logout: vi.fn(async () => {}),
    };

    const view = render(() => (
      <div>
        <BrowserModelConnectionPanel accountId="owner" executionReady={true} locale="en" createSession={() => api} />
        <BrowserDeviceModelPanel session={() => ({ subscribe: () => () => {}, snapshot: () => ({ revision: 1, source: "device", phase: "idle", checked: false }) })} executionReady={true} locale="zh" defaultOpen={false} />
      </div>
    ));

    // Only one scoped <style data-viewer-scoped-style="model-connection"> in document.head
    expect(document.head.querySelectorAll('style[data-viewer-scoped-style="model-connection"]')).toHaveLength(1);
    expect(view.container.querySelectorAll("details.model-connection-panel > style")).toHaveLength(0);

    // Consent hint visible while unchecked; BoundedProgress meters reflect probe & shared budgets
    expect(screen.getByTestId("byok-save-consent-hint")).toBeInTheDocument();
    expect(screen.getByTestId("byok-probe-calls-meter")).toHaveAttribute("data-progress-pct", "25");
    expect(screen.getByTestId("byok-shared-calls-meter")).toHaveAttribute("data-progress-pct", "38");

    fireEvent.input(view.getByLabelText("Inference API key"), { target: { value: "sk-test" } });
    fireEvent.click(view.getByLabelText(/I agree to save/));
    expect(screen.queryByTestId("byok-save-consent-hint")).toBeNull();
    fireEvent.submit(view.container.querySelector("form"));

    await waitFor(() => {
      expect(screen.getByTestId("byok-key-cleared-note")).toHaveTextContent(/cleared from the input field/i);
    });

    // BrowserDeviceModelPanel honors defaultOpen=false while surfacing status badge in summary
    const deviceDetails = view.container.querySelectorAll("details.model-connection-panel")[1];
    expect(deviceDetails.open).toBe(false);
    expect(screen.getByTestId("device-model-summary-badge")).toHaveTextContent("按需检查");
  });

  it("I5 & I6: paginates facility/crisis/beacon lists in TargetListWindow and humanizes English badges & grant expiry timestamps", () => {
    const facilities = Array.from({ length: 55 }, (_, i) => ({ id: `fac-${i}` }));
    const listView = render(() => (
      <TargetListWindow items={facilities} filterKey="" scopeKey="s1" locale="zh" kind="facility">
        {(item) => <div data-fac={item().id}>{item().id}</div>}
      </TargetListWindow>
    ));
    expect(listView.container.querySelectorAll("[data-fac]")).toHaveLength(50);
    expect(screen.getByLabelText("设施分页")).toHaveTextContent("1–50 / 55");
    fireEvent.click(screen.getByLabelText("下一页设施"));
    expect(listView.container.querySelectorAll("[data-fac]")).toHaveLength(5);
    listView.unmount();

    // Humanized English badges & formatted grant expiry
    const prevGrantId = core.state.strongAuth.lastGrantActionId;
    const prevGrantExp = core.state.strongAuth.lastGrantExpiresAtUnixMs;
    const prevLocale = core.state.uiLocale;
    try {
      core.state.uiLocale = "en";
      core.state.strongAuth.lastGrantActionId = "prompt_apply";
      core.state.strongAuth.lastGrantExpiresAtUnixMs = Date.UTC(2026, 11, 30, 8, 30, 0);

      const enSurface = render(() => (
        <div>
          <EmptyEntityRecoveryCard
            locale="en"
            gameplay={{ blockerKind: "runtime_snapshot_empty_entities", entityCounts: { agents: 0, locations: 2 } }}
            CalloutCard={(p) => <section><h3>{p.title}</h3>{p.children}</section>}
          />
          <ViewerEntryMenu
            observeViewerStateRevision={() => 0}
            buildViewerEntryUrls={() => ({ softwareSafeUrl: "/viewer.html?locale=en" })}
          />
          <StandingPolicyDilemmaSurface
            core={{
              state: {
                logicalTime: 5,
                snapshot: {
                  player_gameplay: {
                    standing_policies: [{ policy_id: "pol-1", revision: 1, status: { status: "paused_by_owner" } }],
                    starter_cognitive_folding: { owner_electricity: 42, foreground_materials: [], pipeline_summary: { stages: [] } },
                  },
                },
              },
            }}
            agentId="agent-0"
            locale="en"
          />
          <InteractionAdvancedPanels
            locale={() => "en"}
            PanelSection={(p) => <section>{p.children}</section>}
            FeedbackCard={() => null}
            canControlSelectedAgent={() => true}
            promptOverridesVisible={() => true}
            promptControlsEnabled={() => true}
            promptControlDisabledReason={() => ""}
            promptSettingsSummary={() => ""}
            promptSettingsButtonLabel={() => "Toggle"}
            promptVersionState={() => ({ currentVersion: 1, nextRollbackTargetVersion: 0 })}
            authSurface={() => ({ capabilities: { prompt_control: { enabled: true } } })}
            promptFeedback={() => null}
            promptFeedbackDisplay={() => ({})}
            promptRecoveryRequired={() => false}
            mainTokenTransferCapability={() => ({ enabled: false })}
            assetLaneStatusText={() => "idle"}
            mainTokenTransferPolicy={() => ({})}
            assetLaneDetail={() => ""}
          />
        </div>
      ));

      expect(enSurface.container.textContent).toContain("Agents: 0");
      expect(enSurface.container.textContent).toContain("Locations: 2");
      expect(enSurface.container.textContent).toContain("Language: English");
      expect(enSurface.container.textContent).toContain("Policy paused");
      expect(enSurface.container.textContent).toContain("Electricity: 42");
      expect(enSurface.container.textContent).not.toContain("agents=0");
      expect(enSurface.container.querySelector(".entry-menu .badge")?.textContent).toBe("Language: English");
      expect(enSurface.container.textContent).not.toContain("Electricity=42");
      expect(enSurface.container.textContent).toMatch(/Expires at:.*2026.*UTC/);
      expect(enSurface.container.textContent).not.toContain(String(Date.UTC(2026, 11, 30, 8, 30, 0)));
    } finally {
      core.state.strongAuth.lastGrantActionId = prevGrantId;
      core.state.strongAuth.lastGrantExpiresAtUnixMs = prevGrantExp;
      core.state.uiLocale = prevLocale;
    }
  });
});
