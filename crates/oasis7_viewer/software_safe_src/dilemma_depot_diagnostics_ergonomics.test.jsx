import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";

import * as core from "./legacy_core.js";
import { MicroDepotFacilitiesPanel } from "./micro_depot_facilities_panel.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { WorldDiagnosticsSection } from "./viewer_world_diagnostics_section.jsx";

const tr = (locale, zh, en) => (String(locale || "").toLowerCase().startsWith("zh") ? zh : en);

describe("Round 10 StandingPolicyDilemmaSurface, MicroDepotFacilitiesPanel & WorldDiagnosticsSection ergonomics", () => {
  afterEach(() => {
    cleanup();
  });

  it("localizes StandingPolicyDilemmaSurface priority/resource/pipeline tokens in Chinese and tracks active pipeline stage aria-pressed", () => {
    const fakeCore = {
      state: {
        logicalTime: 12,
        snapshot: {
          player_gameplay: {
            standing_policies: [
              {
                policy_id: "pol-smelter-auto",
                revision: 4,
                bound_grant_id: "grant-healthy",
                status: { status: "paused_by_owner" },
              },
            ],
            dilemma_inbox: {
              window_completeness: "complete",
              cards: [
                {
                  card_id: "c-zh-1",
                  escalation_cause: {
                    priority_class: "grant_or_budget_exhausted",
                    policy_id: "pol-relay-supply",
                    summary: "自动转运委托电力配额已耗尽。",
                  },
                  settled_progress_summary: {
                    settled_output_stacks: [{ kind: "iron_ingot", amount: 4 }],
                  },
                  verified_options: [
                    {
                      kind: "renew_or_expand_grant",
                      label: "续期电力委托配额",
                      action_ref: "agency_control:install_delegation:site-smelter",
                      allowed: true,
                    },
                  ],
                },
              ],
            },
            starter_cognitive_folding: {
              owner_electricity: 42,
              foreground_materials: [{ kind: "smelter_slag", label: "冶炼炉渣", amount: 3, is_byproduct: true }],
              secondary_drawer_default_collapsed: false,
              secondary_metrics: [
                {
                  metric_id: "upkeep_runway",
                  label: "维护费续航周期",
                  current_value: 2,
                  limit_or_cap: 12,
                  attention_elevation: true,
                  elevation_reason: "低于安全预警线",
                },
              ],
              pipeline_summary: {
                stages: [
                  { stage: "queued", count: 2, entries: [] },
                  {
                    stage: "output_ready",
                    count: 1,
                    entries: [{ bucket: "settled_recipe_output", summary: "4× 精炼铁锭已入库", receipt_id: "rcpt-402" }],
                  },
                ],
              },
            },
          },
        },
      },
    };

    const { container } = render(() => <StandingPolicyDilemmaSurface core={fakeCore} agentId="agent-0" locale="zh" />);
    const surface = container.querySelector("[data-dilemma-inbox-surface]");
    expect(surface).not.toBeNull();
    expect(surface.textContent).toContain("委托配额耗尽");
    expect(surface.textContent).not.toContain("grant_or_budget_exhausted");
    expect(surface.textContent).toContain("策略 pol-relay-supply");
    expect(surface.textContent).toContain("精炼铁锭×4");
    expect(surface.textContent).toContain("含预警项");

    const stageBtn = container.querySelector('[data-pipeline-stage="output_ready"]');
    expect(stageBtn).toHaveAttribute("aria-pressed", "false");
    expect(stageBtn.textContent).toContain("产出就绪");
    fireEvent.click(stageBtn);
    expect(stageBtn).toHaveAttribute("aria-pressed", "true");
    expect(container.querySelector('[data-pipeline-stage-entries="output_ready"]').textContent).toContain("回执 rcpt-402");
  });

  it("renders epoch throughput progressbars, readable m/km service radius, and localized location/resource/action labels in MicroDepotFacilitiesPanel", () => {
    render(() => (
      <MicroDepotFacilitiesPanel
        locale={() => "zh"}
        tr={tr}
        locations={{ "loc-0": { id: "loc-0", name: "北极精炼微仓" } }}
        facilities={[
          {
            facilityId: "depot-north-01",
            ownerClaimId: "claim-north-01",
            status: "active",
            locationId: "loc-0",
            serviceRadiusCm: 250000,
            inventoryRevision: 7,
            availableUnitsByKind: { data: 6, repair_kit: 2 },
            throughputEpoch: 11,
            throughputRemainingUnits: 12,
            throughputLimitUnitsPerEpoch: 16,
            supportedResourceKinds: ["data", "repair_kit"],
            upkeepPaid: true,
            availableActions: ["service_micro_depot_repair"],
          },
        ]}
      />
    ));

    const panel = screen.getByTestId("micro-depot-facilities-panel");
    expect(panel).toHaveAttribute("data-locale", "zh");
    expect(panel.textContent).toContain("区域微仓（Micro Depot）");
    expect(panel.textContent).toContain("运行中");
    expect(panel.textContent).toContain("北极精炼微仓 (loc-0)");
    expect(panel.textContent).toContain("2.5 km");
    expect(panel.textContent).toContain("数据单元 ×6 · 维修组件 ×2");
    expect(panel.textContent).toContain("周期 #11 · 维护费：已付");
    expect(panel.textContent).toContain("微仓检修服务");

    const bar = within(panel).getByRole("progressbar", { name: "周期吞吐余量" });
    expect(bar).toHaveAttribute("aria-valuenow", "75");
    expect(within(panel).queryByRole("button")).toBeNull();
  });

  it("de-noises WorldDiagnosticsSection in Chinese with primary session summary, localized Session Ladder, non-null mainToken fallback, and collapsible event payloads", () => {
    core.state.auth = {
      available: true,
      registrationStatus: "registered",
      playerId: "player-one",
      publicKey: "0123456789abcdef0123456789abcdef",
      sessionEpoch: 3,
      runtimeStatus: "ready",
      boundAgentId: "agent-0",
      pendingRequestedAgentId: null,
      pendingForceRebind: false,
    };
    core.state.snapshot = {
      model: {
        agents: { "agent-0": { id: "agent-0", name: "中继巡检员 0 号" } },
      },
    };
    core.state.recentEvents = [
      { id: 14, time: 12, kind: { AgentMoved: { agent_id: "agent-0", to: "loc-0" } } },
    ];

    const authSurface = () => ({
      currentTier: "player_session",
      source: "hosted_player_session_issue",
      deploymentHint: "hosted_public_join",
      currentTierReason: "player interaction is unlocked through hosted-issued player_id",
      reconnect: "reconnect_sync",
      tiers: [
        { id: "guest_session", label: "guest_session", status: "superseded", reason: "guest session has already been superseded" },
        { id: "player_session", label: "player_session", status: "active_hosted_session", reason: "player interaction is unlocked through hosted-issued player_id" },
        { id: "strong_auth", label: "strong_auth", status: "separate_upgrade_plane", reason: "strong auth remains a separate upgrade plane" },
      ],
      capabilities: {
        prompt_control: { enabled: false, code: "prompt_protocol_negotiating" },
        agent_chat: { enabled: true, code: "enabled" },
        main_token_transfer: { enabled: false, code: null },
      },
    });

    const { container } = render(() => (
      <WorldDiagnosticsSection
        locale={() => "zh"}
        authSurface={authSurface}
        hostedRecoveryHint={() => null}
        showRebindNotice={() => false}
        hostedActionMatrixView={() => []}
        tierBadgeClass={() => "badge"}
        promptFeedback={() => null}
        promptFeedbackDisplay={() => null}
        chatFeedback={() => null}
        chatFeedbackDisplay={() => null}
      />
    ));

    expect(container.textContent).toContain("认证状态：已注册");
    expect(container.textContent).toContain("绑定行动体：中继巡检员 0 号 (agent-0)");
    expect(container.textContent).toContain("访客只读会话");
    expect(container.textContent).toContain("玩家控制会话");
    expect(container.textContent).toContain("强认证升级通道");
    expect(container.textContent).toContain("主代币转账：未启用");
    cleanup();
    const enabledSurface = () => ({
      ...authSurface(),
      capabilities: {
        ...authSurface().capabilities,
        main_token_transfer: { enabled: true, code: null },
      },
    });
    const enabledView = render(() => (
      <WorldDiagnosticsSection
        locale={() => "zh"}
        authSurface={enabledSurface}
        hostedRecoveryHint={() => null}
        showRebindNotice={() => false}
        hostedActionMatrixView={() => []}
        tierBadgeClass={() => "badge"}
        promptFeedback={() => null}
        promptFeedbackDisplay={() => null}
        chatFeedback={() => null}
        chatFeedbackDisplay={() => null}
      />
    ));
    expect(enabledView.container.textContent).toContain("主代币转账：已启用");
    enabledView.unmount();
    render(() => (
      <WorldDiagnosticsSection
        locale={() => "zh"}
        authSurface={authSurface}
        hostedRecoveryHint={() => null}
        showRebindNotice={() => false}
        hostedActionMatrixView={() => []}
        tierBadgeClass={() => "badge"}
        promptFeedback={() => null}
        promptFeedbackDisplay={() => null}
        chatFeedback={() => null}
        chatFeedbackDisplay={() => null}
      />
    ));
    expect(container.textContent).not.toContain("mainToken=null");
    expect(container.textContent).toContain("空闲");
    expect(container.textContent).toContain("共 1 条");
    expect(container.textContent).toContain("世界 Tick 12");

    const payloadDisclosure = screen.getByTestId("recent-event-payload-disclosure");
    expect(payloadDisclosure.tagName).toBe("DETAILS");
    expect(payloadDisclosure.open).toBe(false);
  });
});
