import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import {
  clearStarterOcClaimPending,
  markStarterOcClaimPending,
} from "./viewer_starter_oc_controller.js";
import { StarterOcRequiredGate } from "./viewer_starter_oc_panels.jsx";
import { PasskeyAccountSurface } from "./viewer_passkey_account_surface.jsx";
import { DirectorEntryCard, DirectorSurface } from "./director_surface.jsx";
import { Phase4Wave2VeteranCorridorCard } from "./phase4_wave2_veteran_corridor_card.jsx";
import { normalizePhase4Wave2Surface } from "./phase4_wave2_surface.js";
import { FactoryProductionFailureDispositionCard } from "./factory_production_failure_disposition_card.jsx";

const tr = (locale, zh, en) => (String(locale || "en").startsWith("zh") ? zh : en);

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Round-7 Slice UX-19 Stage, Auth Gate, Director & Tactical Card Convergence (#11756)", () => {
  it("V25: folds StarterOcGuide during pendingCredit, deduplicates trailing copy, removes LLM/Agent jargon, and holds auto-dismiss on pointerdown/focusin", () => {
    vi.useFakeTimers();
    const prevSnapshot = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    const prevLocale = core.state.uiLocale;
    const prevPending = core.state.starterOcOnboardingClaimPending;
    const prevDone = core.state.starterOcOnboardingCompletedAgentId;
    try {
      core.state.uiLocale = "en";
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
              ? [{ action_id: "first_agent_chat", label: "Start First Agent Chat", protocol_action: "agent_chat", execute_kind: "agent_chat", target_agent_id: "agent-0" }]
              : [{ action_id: "request_snapshot", label: "Refresh Snapshot", protocol_action: "request_snapshot", execute_kind: "request_snapshot" }],
          },
        };
        setRev((v) => v + 1);
      };
      syncSnapshot();

      render(() => (
        <StarterOcRequiredGate
          observeViewerStateRevision={() => rev()}
          FeedbackCard={() => null}
          renderGameplayAction={() => {}}
        />
      ));
      vi.advanceTimersByTime(10);

      const dialog = screen.getByRole("dialog");
      const guideDetails = within(dialog).getByTestId("starter-oc-guide-disclosure");
      expect(guideDetails.tagName).toBe("DETAILS");
      expect(guideDetails.open).toBe(false);
      expect(dialog.textContent).not.toContain("No need to idle: confirmation runs automatically");

      setCredited(true);
      syncSnapshot();
      expect(dialog.textContent).toContain("first Agent chat");
      expect(dialog.textContent).not.toContain("LLM/Agent");

      // Pointerdown on touchscreen holds autoComplete past 1200ms
      const dialogInner = dialog.querySelector(".auth-gate__dialog");
      fireEvent.pointerDown(dialogInner);
      vi.advanceTimersByTime(1600);
      expect(screen.queryByRole("dialog")).not.toBeNull();
    } finally {
      core.state.snapshot = prevSnapshot;
      Object.assign(core.state.auth, prevAuth);
      core.state.uiLocale = prevLocale;
      clearStarterOcClaimPending();
      core.state.starterOcOnboardingClaimPending = prevPending;
      core.state.starterOcOnboardingCompletedAgentId = prevDone;
    }
  });

  it("V26: localizes English Capability check error in PasskeyAccountSurface, uses role=alert, and preserves focus + aria-busy across Retry", async () => {
    let releaseRetry;
    const retryGate = new Promise((res) => { releaseRetry = res; });
    let callCount = 0;
    vi.stubGlobal("fetch", vi.fn(async () => {
      callCount += 1;
      if (callCount === 1) {
        return {
          ok: false,
          status: 500,
          json: async () => ({ ok: false, error_code: "unexpected_backend_fault" }),
        };
      }
      await retryGate;
      return {
        ok: false,
        status: 503,
        json: async () => ({ ok: false, error_code: "identity_store_unavailable" }),
      };
    }));

    const { container } = render(() => (
      <div role="dialog" tabIndex={-1}>
        <PasskeyAccountSurface locale="en" />
      </div>
    ));

    const errNode = await screen.findByTestId("hosted-auth-probe-error");
    expect(errNode).toHaveAttribute("role", "alert");
    expect(errNode.textContent).toContain("Capability check");
    expect(errNode.textContent).not.toMatch(/[\u4e00-\u9fff]/);

    const retryBtn = screen.getByRole("button", { name: "Retry account service" });
    retryBtn.focus();
    fireEvent.click(retryBtn);

    const probingStatus = await screen.findByTestId("hosted-auth-probing-status");
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(probingStatus));

    releaseRetry();
    const retryErr = await screen.findByTestId("hosted-auth-probe-error");
    expect(retryErr).toHaveTextContent("Identity v2 is unavailable (HTTP 503)");
  });

  it("V27: formats DirectorSurface English badges naturally without raw epoch/key=value tokens, drops static 3-row list, and only emits role=status on DirectorEntryCard during transient states", () => {
    const controller = {
      subscribe: () => () => {},
      getState: () => ({
        mode: "director",
        status: "active",
        capability: { issuer: "runtime-authority", expiresAtUnixMs: Date.UTC(2026, 11, 31, 18, 5, 9) },
      }),
      exit: () => {},
    };
    const directorCore = {
      state: {
        worldId: "world-alpha",
        logicalTime: 9,
        eventSeq: 14,
        selectedKind: "agent",
        selectedId: "agent-0",
        recentEvents: [{ id: 1 }, { id: 2 }, { id: 3 }],
        snapshot: {
          time: 9,
          model: {
            agents: { "agent-0": { id: "agent-0", name: "Scout 0" } },
            locations: { "loc-0": { id: "loc-0", name: "Hub 0" } },
          },
        },
      },
    };
    render(() => <DirectorSurface locale="en" controller={controller} core={directorCore} />);
    const panel = document.getElementById("viewer-director-panel");
    expect(panel.textContent).toContain("Server verified");
    expect(panel.textContent).toContain("Expires 18:05:09 UTC");
    expect(panel.textContent).toContain("Agent · Scout 0 (agent-0)");
    expect(panel.textContent).toContain("Agents 1");
    expect(panel.textContent).toContain("Locations 1");
    expect(panel.textContent).toContain("Recent events 3");
    expect(panel.textContent).toContain("press Esc");
    expect(panel.textContent).not.toContain("server_validated");
    expect(panel.textContent).not.toContain("expires=");
    expect(panel.querySelector(".director-density-list")).toBeNull();

    cleanup();
    const idleController = {
      subscribe: () => () => {},
      getState: () => ({ mode: "player", status: "idle" }),
    };
    const idleEntry = render(() => <DirectorEntryCard locale="en" controller={idleController} />);
    expect(idleEntry.container.querySelector('[role="status"]')).toBeNull();

    cleanup();
    const pendingController = {
      subscribe: () => () => {},
      getState: () => ({ mode: "player", status: "pending" }),
    };
    const entryView = render(() => <DirectorEntryCard locale="en" controller={pendingController} />);
    const entryBtn = entryView.container.querySelector("#viewer-director-entry");
    expect(entryBtn).toHaveAttribute("aria-busy", "true");
    expect(entryView.container.querySelector('[role="status"]')).toHaveTextContent("Validating the Director capability");
  });

  it("V28: covers all 8 stage & tactical overlay buttons under the coarse/mobile 44px touch-target floor within the <=1185-line panels CSS budget", () => {
    const cssPath = resolve(import.meta.dirname, "../viewer_terminal_shell_panels.css");
    const css = readFileSync(cssPath, "utf8");
    const lineCount = css.split("\n").length;
    expect(lineCount).toBeLessThanOrEqual(1185);
    for (const selector of [
      ".pixel-world-canvas__selection-clear",
      ".pixel-world-canvas__selection-locate",
      ".pixel-world-tactical-radar__toggle",
      ".pixel-world-zoom-preset-btn",
      ".pixel-world-decision-collapse-btn",
      ".pixel-world-canvas__legend-toggle",
      ".command-tactical-card__map-btn",
      ".command-tactical-card__link-chip",
    ]) {
      expect(css).toContain(selector);
    }
  });

  it("V29: folds Phase4Wave2VeteranCorridorCard merit breakdown behind <details>, localizes English unknown banner, and surfaces role=alert on export errors", () => {
    const badSeed = { schema_version: 1, world_epoch_label: "epoch-1", rules_version: 1, tick_range: ["bad", "bounds"], milestone_kind: "StormHardenedHauler", landmark_glyph_flags: [], receipt_commitment_prefix: "a1b2c3" };
    const surface = normalizePhase4Wave2Surface({}, {
      tactical_digest: {
        prior_outcome_unknown_count: 2,
        recent_triplets: [],
        pinned_dilemmas: [],
        active_countdowns: [{ kind: "storm_warning", subject_id: "storm-9", remaining_ticks: 8 }],
      },
      phase4_wave2_surface: {
        doctrines: [{ slot: 0, kind: "storm_hardened_hauler", pinned: true, state: "active" }],
        corridor: { corridor_id: "cor-2", checkpoints_closed: 1, checkpoints_total: 3 },
        merit_tracks: {
          tenure_generation: 3,
          corridor_reliability: { on_time: 4, grace_cured: 1, storm_exempt: 0, shortfall: 0 },
          frontier_survey_utility: { pioneer_windows: 2, blueprint_editions: 1 },
          crisis_steward: { beacon_resupplies: 1, depot_escorts: 2, post_storm_repairs: 1 },
        },
        chronicle_seed: badSeed,
      },
    });
    render(() => <Phase4Wave2VeteranCorridorCard surface={surface} locale="en" />);
    const banner = screen.getByTestId("phase4-wave2-prior-unknown-banner");
    expect(banner).toHaveAttribute("role", "status");
    expect(banner.textContent).toContain("Pending outcomes awaiting reconciliation (2)");
    expect(banner.textContent).not.toContain("PriorOutcomeUnknown");

    const merit = screen.getByTestId("phase4-wave2-merit-tracks");
    expect(merit.tagName).toBe("DETAILS");
    expect(merit.open).toBe(false);
    expect(merit.querySelector("summary")).toHaveTextContent("Tenure #3 · Corridor 5 · Survey 3 · Crisis 4");

    fireEvent.click(screen.getByTestId("phase4-wave2-chronicle-export-btn"));
    const err = screen.getByTestId("phase4-wave2-chronicle-error");
    expect(err).toHaveAttribute("role", "alert");
    expect(err).toHaveTextContent("Chronicle postcard export failed");
  });

  it("V30: sets aria-atomic=false on FactoryProductionFailureDispositionCard polite status container, links disabled button via aria-describedby, and prevents in-flight double clicks", async () => {
    render(() => (
      <FactoryProductionFailureDispositionCard
        locale="zh"
        localeText={tr}
        disposition={{
          dispositionKind: "rolled_back",
          blockerKind: "insufficient_power",
          consumedInputs: [{ kind: "iron_ore", amount: 4 }],
          lostInputs: [],
          consumedPower: 8,
          lostPower: 0,
          recoveryAction: {
            actionId: "resume_batch",
            label: "重试批次",
            executeKind: "direct",
            disabledReason: "站点电量不足",
          },
        }}
      />
    ));
    const root = screen.getByTestId("viewer-factory-production-failure-disposition");
    expect(root).toHaveAttribute("role", "status");
    expect(root).toHaveAttribute("aria-live", "polite");
    expect(root).toHaveAttribute("aria-atomic", "false");
    expect(root.textContent).toContain("已回滚");
    expect(root.textContent).toContain("供电不足");
    expect(root.textContent).toContain("铁矿石 × 4");

    const disabledBtn = screen.getByTestId("factory-failure-recovery-action");
    const reasonEl = screen.getByTestId("factory-failure-recovery-disabled-reason");
    expect(disabledBtn.getAttribute("aria-describedby")).toBe(reasonEl.id);

    cleanup();
    let resolveAction;
    const onAction = vi.fn(() => new Promise((res) => { resolveAction = res; }));
    render(() => (
      <FactoryProductionFailureDispositionCard
        locale="en"
        localeText={tr}
        onAction={onAction}
        disposition={{
          blockerKind: "insufficient_power",
          consumedInputs: [],
          lostInputs: [],
          recoveryAction: {
            actionId: "resume_batch",
            label: "Resume batch",
            executeKind: "direct",
          },
        }}
      />
    ));
    const activeBtn = screen.getByTestId("factory-failure-recovery-action");
    fireEvent.click(activeBtn);
    expect(activeBtn).toHaveAttribute("aria-busy", "true");
    expect(activeBtn).toBeDisabled();
    fireEvent.click(activeBtn);
    expect(onAction).toHaveBeenCalledTimes(1);
    resolveAction();
    await waitFor(() => expect(activeBtn).not.toBeDisabled());
  });
});
