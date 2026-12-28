import { cleanup, render, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import * as core from "./legacy_core.js";
import { tr } from "./viewer_i18n.js";
import { EmptyEntityRecoveryCard, ViewerEntryMenu } from "./viewer_hosted_login_gate.jsx";
import { StarterOcOnboardingPanel } from "./viewer_starter_oc_panels.jsx";
import { targetSyncProgressLines } from "./viewer_target_sync_progress.js";
import { CalloutCard, ClaimAgentChoiceCard, FeedbackCard, InlineHelpTip } from "./viewer_ui_cards.jsx";
import { WorldStageHero } from "./viewer_world_stage_hero.jsx";

describe("viewer zh primary path badge, machine chip, and jargon cleanup (#11342)", () => {
  afterEach(() => {
    cleanup();
  });

  it("localizes EmptyEntityRecoveryCard, ClaimAgentChoiceCard, and FeedbackCard badges in zh while preserving en contracts", () => {
    const emptyZh = render(() => (
      <EmptyEntityRecoveryCard
        CalloutCard={CalloutCard}
        locale="zh"
        gameplay={{
          blockerKind: "runtime_snapshot_empty_entities",
          entityCounts: { agents: 0, locations: 2 },
          availableActions: [],
        }}
      />
    ));
    expect(emptyZh.container.textContent).toContain("行动体 0");
    expect(emptyZh.container.textContent).toContain("地点 2");
    expect(emptyZh.container.textContent).not.toContain("agents=");
    expect(emptyZh.container.textContent).not.toContain("locations=");
    emptyZh.unmount();

    const claimData = {
      next_claim_quote: {
        slot_index: 2,
        owned_claim_count: 1,
        claim_cap: 3,
        total_upfront_amount: 120,
        blocked_reason: "cooldown",
      },
      owned_claims: [
        {
          target_agent_id: "agent-0",
          status: "release_ready",
          upkeep_paid_through_epoch: 10,
          release_ready_in_epochs: 0,
        },
      ],
    };

    const claimZh = render(() => (
      <ClaimAgentChoiceCard locale="zh" claim={claimData} availableActions={[]} />
    ));
    expect(claimZh.container.textContent).toContain("Agent 认领与占用选择");
    expect(claimZh.container.textContent).toContain("暂缓认领");
    expect(claimZh.container.textContent).toContain("已持有 1");
    expect(claimZh.container.textContent).toContain("首付总额");
    expect(claimZh.container.textContent).toContain("可释放");
    expect(claimZh.container.textContent).not.toContain("Claim-Agent Choice");
    expect(claimZh.container.textContent).not.toContain("owned=");
    expect(claimZh.container.textContent).not.toContain("暂缓 claim");
    claimZh.unmount();

    const fbZh = render(() => (
      <FeedbackCard
        locale="zh"
        feedbackStage="rejected"
        display={{
          badgeClass: "badge badge--warn",
          label: "请求已拒绝",
          code: "insufficient_oc_budget",
          summary: "OC 余额不足。",
        }}
      />
    ));
    expect(fbZh.container.textContent).toContain("状态码：insufficient_oc_budget");
    expect(fbZh.container.textContent).not.toContain("code=");
    fbZh.unmount();

    const fbEn = render(() => (
      <FeedbackCard
        locale="en"
        feedbackStage="rejected"
        display={{
          badgeClass: "badge badge--warn",
          label: "Request rejected",
          code: "insufficient_oc_budget",
          summary: "Insufficient OC balance.",
        }}
      />
    ));
    expect(fbEn.container.textContent).toContain("code=insufficient_oc_budget");
    fbEn.unmount();
  });

  it("removes mixed English jargon from StarterOcOnboardingPanel, targetSyncProgressLines, ViewerEntryMenu, and WorldStageHero in zh mode", () => {
    const onboardingZh = render(() => (
      <StarterOcOnboardingPanel
        locale="zh"
        gameplay={{ availableActions: [] }}
        waitingForFirstAgent={true}
      />
    ));
    expect(onboardingZh.container.textContent).toContain("已确认快照");
    expect(onboardingZh.container.textContent).not.toContain("committed 快照");
    onboardingZh.unmount();

    const linesZh = targetSyncProgressLines(
      {
        connectionStatus: "connecting",
        serverReady: false,
        snapshotReceived: false,
        snapshotRequested: false,
        authSyncInFlight: false,
        authRuntimeStatus: "pending",
        totalAgentCount: 0,
        visibleAgentCount: 0,
      },
      "zh",
      tr,
    );
    expect(linesZh.join("\n")).toContain("等待服务器握手响应");
    expect(linesZh.join("\n")).toContain("状态：待确认");
    expect(linesZh.join("\n")).not.toContain("hello");
    expect(linesZh.join("\n")).not.toContain("pending");

    const prevLocale = core.state.uiLocale;
    const prevAuth = { ...core.state.auth };
    const prevSelectedKind = core.state.selectedKind;
    const prevSelectedId = core.state.selectedId;
    try {
      core.state.uiLocale = "zh";
      core.state.selectedKind = null;
      core.state.selectedId = null;
      core.state.auth = {
        ...core.state.auth,
        available: true,
        playerId: "p-1",
        publicKey: "0123456789abcdef0123456789abcdef",
        registrationStatus: "bound",
        boundAgentId: "agent-0",
        source: "hosted_account_cookie",
      };

      const entryZh = render(() => (
        <ViewerEntryMenu
          observeViewerStateRevision={() => 0}
          buildViewerEntryUrls={() => ({ softwareSafeUrl: "/viewer.html?locale=zh" })}
        />
      ));
      const entryBadge = entryZh.container.querySelector(".badge");
      expect(entryBadge?.textContent).toBe("当前语言：简体中文");
      expect(entryBadge?.textContent).not.toContain("locale=");
      entryZh.unmount();

      const heroZh = render(() => (
        <WorldStageHero
          observeViewerStateRevision={() => 0}
          CalloutCard={CalloutCard}
          EmptyEntityRecoveryCard={() => null}
          InlineHelpTip={InlineHelpTip}
          ViewerEntryMenu={() => null}
          connectionStatusLabel={() => "已连接"}
          gameplayProgressLabel={() => "60%"}
          renderGameplayAction={() => {}}
        />
      ));
      const identityCard = within(heroZh.container).getByTestId("viewer-identity-card");
      expect(identityCard.textContent).toContain("玩家：p-1");
      expect(identityCard.textContent).toContain("会话：已绑定");
      expect(identityCard.textContent).toContain("来源：");
      expect(identityCard.textContent).not.toContain("player=");
      expect(identityCard.textContent).not.toContain("source=");
      expect(heroZh.container.textContent).not.toContain("Targets");
      heroZh.unmount();
    } finally {
      core.state.uiLocale = prevLocale;
      core.state.auth = prevAuth;
      core.state.selectedKind = prevSelectedKind;
      core.state.selectedId = prevSelectedId;
    }
  });
});
