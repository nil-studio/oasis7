import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import * as core from "./domain_models/viewer_state_selectors.js";
import { tr } from "./viewer_i18n.js";
import { FacilityConduitMiniDiagram, StationSchematicMiniDiagram } from "./command_schematic_telemetry.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { MicroDepotFacilitiesPanel } from "./micro_depot_facilities_panel.jsx";
import { Phase4Wave1IndustrialFrontierCard } from "./phase4_wave1_industrial_frontier_card.jsx";
import { normalizePhase4Wave1Surface } from "./phase4_wave1_surface.js";
import {
  AttractionAndProgressionProofSections,
  RuntimeTransportAndExecutionLanes,
} from "./viewer_summary_diagnostics_sections.jsx";
import { TargetListWindow } from "./target_list_window.jsx";
import { TargetsPanel } from "./viewer_targets_panel.jsx";
import { AsyncReliefEchoList, NextDispatchCliffhangerBar } from "./cliffhanger_relief_surface.jsx";
import { HarvestUnpackHeader, OutcomeDispatchCard } from "./outcome_dispatch_surface.jsx";
import { ReprioritizeActionForm } from "./reprioritize_action_form.jsx";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Viewer UX Slice 23 (#11830: I31-I36)", () => {
  it("I31: command_schematic_telemetry exposes role=group SVGs and keyboard-activatable role=button <g> nodes", () => {
    const selected = [];
    const view = render(() => (
      <div>
        <StationSchematicMiniDiagram
          locale={() => "zh-CN"}
          hubName={() => "北极中央枢纽"}
          depot={() => ({ pct: 64, degraded: false })}
          facilities={() => [{ id: "fac-1", label: "一号冶炼厂", isSmelter: true, statusTag: "热态" }]}
          neighbors={() => [{ id: "loc-2", label: "东岭哨站", distance: "12km", degraded: true }]}
          onSelectTarget={(ref) => selected.push(ref)}
        />
        <FacilityConduitMiniDiagram
          locale={() => "en"}
          info={() => ({
            label: "Power Array",
            domainShort: "Power Grid",
            hubId: "loc-9",
            hubLabel: "South Hub",
            depot: { pct: 80, degraded: false, unpaid: false },
          })}
          onSelectTarget={(ref) => selected.push(ref)}
        />
      </div>
    ));

    const svgs = view.container.querySelectorAll("svg.tactical-schematic-svg");
    expect(svgs).toHaveLength(2);
    for (const svg of svgs) {
      expect(svg).toHaveAttribute("role", "group");
    }

    const facNode = view.getByTestId("schematic-node-facility-fac-1");
    expect(facNode).toHaveAttribute("role", "button");
    expect(facNode).toHaveAttribute("tabindex", "0");
    expect(facNode.getAttribute("aria-label")).toContain("查看设施 一号冶炼厂");
    fireEvent.keyDown(facNode, { key: "Enter" });
    expect(selected.at(-1)).toEqual({ kind: "module_visual", id: "fac-1" });

    const nbNode = view.getByTestId("schematic-node-hub-loc-2");
    expect(nbNode).toHaveAttribute("role", "button");
    expect(nbNode).toHaveAttribute("tabindex", "0");
    fireEvent.keyDown(nbNode, { key: " " });
    expect(selected.at(-1)).toEqual({ kind: "location", id: "loc-2" });

    const conduitHub = view.getByTestId("schematic-facility-hub-loc-9");
    expect(conduitHub).toHaveAttribute("role", "button");
    expect(conduitHub).toHaveAttribute("tabindex", "0");
    expect(conduitHub.getAttribute("aria-label")).toContain("Inspect associated hub South Hub");
    fireEvent.keyDown(conduitHub, { key: "Enter" });
    expect(selected.at(-1)).toEqual({ kind: "location", id: "loc-9" });
  });

  it("I32: standing_policy_dilemma_surface drops root aria-live, adds role=group on fleet digest footer, and formats Policy token", () => {
    const fakeCore = {
      state: {
        logicalTime: 12,
        snapshot: {
          player_gameplay: {
            dilemma_inbox: {
              window_completeness: "complete",
              total_suppressed_count: 1,
              cards: [
                {
                  card_id: "c-1",
                  escalation_cause: {
                    priority_class: "guardrail_breached",
                    policy_id: "pol-alpha",
                    summary: "Electricity floor reached",
                  },
                  settled_progress_summary: { settled_output_stacks: [] },
                  verified_options: [],
                },
              ],
              suppressed_fleet_dilemma_digest: [
                { agent_id: "agent-3", display_callsign_or_id: "Rover 3", count: 1, near_idle_reclaim: false },
              ],
            },
          },
        },
      },
    };

    const view = render(() => <StandingPolicyDilemmaSurface core={fakeCore} agentId="agent-1" locale="en" />);
    const root = view.container.querySelector("[data-dilemma-inbox-surface]");
    expect(root).not.toHaveAttribute("aria-live");
    expect(root.textContent).toContain("Policy pol-alpha");
    expect(root.textContent).not.toContain("policy=pol-alpha");

    const digest = view.container.querySelector("[data-fleet-dilemma-digest]");
    expect(digest).toHaveAttribute("role", "group");
    expect(digest).toHaveAttribute("aria-label", "Suppressed fleet dilemma digest");
  });

  it("I33: MicroDepotFacilitiesPanel sets role=group on action container, locks in-flight action button with aria-busy, and surfaces failure role=alert", async () => {
    let rejectRepair;
    const onSubmit = vi.fn(() => new Promise((_res, rej) => { rejectRepair = rej; }));

    const view = render(() => (
      <MicroDepotFacilitiesPanel
        locale={() => "zh-CN"}
        tr={tr}
        onSubmitGameplayAction={onSubmit}
        facilities={[
          {
            facilityId: "depot-north",
            status: "degraded",
            availableActions: ["service_micro_depot_repair", "replenish_micro_depot"],
          },
        ]}
      />
    ));

    const actionGroup = view.getByRole("group", { name: "可用微仓动作" });
    expect(actionGroup).toBeInTheDocument();

    const repairBtn = view.getByRole("button", { name: "微仓检修服务" });
    const replenishBtn = view.getByRole("button", { name: "微仓补货调度" });
    fireEvent.click(repairBtn);
    fireEvent.click(repairBtn);
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(repairBtn).toBeDisabled();
    expect(repairBtn).toHaveAttribute("aria-busy", "true");
    // Composite key isolation keeps sibling depot action enabled
    expect(replenishBtn).not.toBeDisabled();

    rejectRepair(new Error("微仓备件库存不足"));
    await waitFor(() => {
      expect(repairBtn).not.toBeDisabled();
      expect(repairBtn).not.toHaveAttribute("aria-busy");
      const errAlert = view.getByTestId("micro-depot-action-error-depot-north");
      expect(errAlert).toHaveAttribute("role", "alert");
      expect(errAlert.textContent).toContain("微仓备件库存不足");
    });
  });

  it("I34: Phase4Wave1IndustrialFrontierCard and RuntimeTransportAndExecutionLanes humanize raw enum/key=value tokens outside raw disclosure", () => {
    const surface = normalizePhase4Wave1Surface({}, {
      phase4_wave1_surface: {
        site_tradeoff: {
          factory_id: "fac-1",
          chosen_site_id: "site-hub",
          chosen_archetype: "corridor_terminal_hub_site",
          mitigation_pressure_band: "low",
        },
        blueprint: { lineage_id: "lin-1", efficiency_discount_bps: 750, edition_serial: 1 },
      },
    });
    const zhWave = render(() => <Phase4Wave1IndustrialFrontierCard surface={surface} locale="zh-CN" />);
    expect(zhWave.getByTestId("phase4-wave1-site-tradeoff").textContent).toContain("干线终端枢纽选址");
    expect(zhWave.getByTestId("phase4-wave1-site-tradeoff").textContent).toContain("缓解压力：低");
    expect(zhWave.getByTestId("phase4-wave1-site-tradeoff").textContent).not.toContain("corridor_terminal_hub_site");
    zhWave.unmount();

    const proofEn = render(() => (
      <AttractionAndProgressionProofSections
        locale="en"
        gameplay={{ attractionProof: { verdict: "progression_pass_but_attraction_weak" } }}
      />
    ));
    expect(proofEn.container.textContent).toContain("Progression pass · early loop weak");
    expect(proofEn.container.textContent).not.toContain("progression_pass_but_attraction_weak");
    proofEn.unmount();

    const lanesEn = render(() => (
      <RuntimeTransportAndExecutionLanes
        locale={() => "en"}
        state={{ wsUrl: "-", renderer: "Canvas2D", controlProfile: "live", viewerReason: "direct" }}
        selectedDebugContext={() => ({
          provider_mode: "openclaw_http",
          execution_mode: "real_llm",
          provider_check_status: "healthy",
          provider_reported_capabilities: ["chat", "act"],
          provider_check_error: "timeout_once",
        })}
      />
    ));
    const topBadges = lanesEn.container.querySelector(".badge-row");
    expect(topBadges.textContent).toContain("Connection: offline snapshot");
    expect(topBadges.textContent).toContain("Renderer: Canvas 2D");
    expect(topBadges.textContent).not.toContain("ws=offline");
    // Raw disclosure preserves exact raw ws= / renderer= tokens
    expect(lanesEn.getByTestId("diagnostics-transport-raw").textContent).toContain("ws=-");
    expect(lanesEn.getByTestId("diagnostics-execution-lanes-disclosure").textContent).toContain("Provider: openclaw_http");
    expect(lanesEn.getByTestId("diagnostics-execution-lanes-disclosure").textContent).toContain("Probe error: timeout_once");
  });

  it("I35: TargetListWindow exposes role=navigation pagination and TargetsPanel links disabled first-agent claim button via aria-describedby", () => {
    const items = Array.from({ length: 60 }, (_, idx) => ({ id: `ag-${idx}`, name: `Agent ${idx}` }));
    const winView = render(() => (
      <TargetListWindow items={items} filterKey="" scopeKey="s1" locale="zh-CN" kind="agent">
        {(entry) => <div>{entry().name}</div>}
      </TargetListWindow>
    ));
    const nav = winView.getByRole("navigation", { name: "行动体分页" });
    expect(nav).toBeInTheDocument();
    winView.unmount();

    const prevLocale = core.state.uiLocale;
    try {
      core.state.uiLocale = "zh-CN";
      vi.spyOn(core, "buildGameplaySummary").mockReturnValue({
        availableActions: [
          {
            actionId: "claim_first_agent",
            executeKind: "claim_first_agent",
            label: "认领第一个 Agent",
            disabledReason: "正在等待链上归属确认同步。",
          },
        ],
      });
      const [rev] = createSignal(0);
      const panelView = render(() => (
        <TargetsPanel
          observeViewerStateRevision={rev}
          StarterOcOnboardingPanel={() => <div data-testid="stub-onboarding" />}
          renderGameplayAction={() => {}}
          describeAgentSessionStatus={() => ({ kind: "unbound", badge: "-", badgeClass: "badge", binding: {} })}
          renderResourceSummary={() => "-"}
        />
      ));
      const claimBtn = panelView.getByRole("button", { name: "认领第一个 Agent" });
      expect(claimBtn).toBeDisabled();
      expect(claimBtn).toHaveAttribute("aria-describedby", "targets-first-agent-claim-summary");
      expect(document.getElementById("targets-first-agent-claim-summary")?.textContent).toContain("正在等待链上归属确认同步");
    } finally {
      core.state.uiLocale = prevLocale;
    }
  });

  it("I36: cliffhanger/outcome surfaces scope aria-live to headlines and ReprioritizeActionForm marks in-flight submit with aria-busy + aria-describedby", () => {
    const cardsView = render(() => (
      <div>
        <NextDispatchCliffhangerBar
          locale="en"
          view={{ progressBps: 8000, progressPct: 80, completedUnits: 8, targetUnits: 10, headline: "2 ticks left" }}
        />
        <AsyncReliefEchoList
          locale="en"
          echoes={[{ settlementId: "s-1", cumulativeUniqueAssistedCount: 2, summaryLine: "Escrow delivered", siteOrLocationId: "loc-1" }]}
          onPanToSite={() => {}}
        />
        <HarvestUnpackHeader
          locale="en"
          view={{ displayPriority: "top_harvest_first", yieldedToSafetyReconciliation: false, headline: "Harvest settled" }}
        />
        <OutcomeDispatchCard
          locale="en"
          view={{ primaryCausalPivot: "steady", headline: "Batch completed", causalPivotLine: "Nominal" }}
        />
      </div>
    ));

    for (const sel of [
      "[data-next-dispatch-cliffhanger]",
      "[data-async-relief-echo-list]",
      "[data-harvest-unpack-header]",
      "[data-outcome-dispatch-card]",
    ]) {
      expect(cardsView.container.querySelector(sel)).not.toHaveAttribute("aria-live");
    }
    expect(cardsView.container.querySelector("[data-cliffhanger-headline]")).toHaveAttribute("role", "status");
    expect(cardsView.container.querySelector("[data-harvest-headline]")).toHaveAttribute("role", "status");
    expect(cardsView.container.querySelector("[data-outcome-headline]")).toHaveAttribute("role", "status");
    expect(cardsView.container.querySelector("[data-async-relief-echo-list]")).toHaveAttribute("role", "region");
    cardsView.unmount();

    const [rev, setRev] = createSignal(0);
    vi.spyOn(core, "selectAgentPromptProfile").mockReturnValue({});
    vi.spyOn(core, "selectAuthorityEpoch").mockReturnValue(3);
    vi.spyOn(core, "sendPromptControl").mockImplementation(() => {
      core.state.lastPromptFeedback = {
        id: "pf-99",
        action: "prompt_apply",
        agentId: "agent-0",
        requestId: "req-99",
        stage: "sent",
      };
      return { ok: true, feedback: { id: "pf-99", requestId: "req-99" } };
    });

    const formView = render(() => (
      <ReprioritizeActionForm
        action={{ actionId: "reprioritize", label: "Reprioritize Goal", targetAgentId: "agent-0" }}
        locale="en"
        tr={tr}
        observeState={rev}
      />
    ));
    fireEvent.click(formView.getByTestId("viewer-available-action-reprioritize"));
    const textarea = formView.container.querySelector("#viewer-reprioritize-goal");
    fireEvent.input(textarea, { target: { value: "Restore local power reserves" } });
    const submitBtn = formView.getByRole("button", { name: "Apply new goal" });
    fireEvent.click(submitBtn);
    setRev((n) => n + 1);

    expect(submitBtn).toBeDisabled();
    expect(submitBtn).toHaveAttribute("aria-busy", "true");
    expect(submitBtn).toHaveAttribute("aria-describedby", "viewer-reprioritize-status");
    expect(document.getElementById("viewer-reprioritize-status")).toHaveAttribute("role", "status");
  });
});
