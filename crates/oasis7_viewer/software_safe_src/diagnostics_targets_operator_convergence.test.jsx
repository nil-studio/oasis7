import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { AgentContextLite } from "./agent_context_lite.jsx";
import { PixelWorldHostDiagnostics } from "./pixel_world_host_diagnostics.jsx";
import { TargetListWindow } from "./target_list_window.jsx";
import { RuntimeTransportAndExecutionLanes } from "./viewer_summary_diagnostics_sections.jsx";
import { TargetsPanel } from "./viewer_targets_panel.jsx";
import { WorldDiagnosticsSection } from "./viewer_world_diagnostics_section.jsx";

describe("Round 40 Targets, Command deferred stack, and Runtime Diagnostics convergence", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("silences single-page TargetListWindow match counts while preserving multi-page pagination controls", () => {
    const [items, setItems] = createSignal([{ id: "agent-0", name: "Rover 0" }]);
    const { container } = render(() => (
      <TargetListWindow
        kind="agent"
        locale="zh"
        items={items()}
        filterKey=""
        scopeKey="scope-1"
      >
        {(entry) => <div data-testid={`item-${entry().id}`}>{entry().name}</div>}
      </TargetListWindow>
    ));

    const toolbar = container.querySelector('[aria-label="行动体分页"]');
    expect(toolbar).not.toBeNull();
    expect(toolbar.classList.contains("sr-only")).toBe(true);
    expect(toolbar.textContent).toContain("获准匹配目标: 1–1 / 1");
    expect(container.querySelector('[aria-label="下一页行动体"]')).toBeNull();

    setItems(Array.from({ length: 55 }, (_, i) => ({ id: `agent-${i}`, name: `Rover ${i}` })));
    expect(toolbar.classList.contains("sr-only")).toBe(false);
    expect(toolbar.textContent).toContain("获准匹配目标: 1–50 / 55");
    expect(container.querySelector('[aria-label="下一页行动体"]')).not.toBeNull();
  });

  it("deduplicates current-session bound detail, quiets unselected non-current subtitles, and hides duplicate single-category headings in TargetsPanel", () => {
    const prevSnap = core.state.snapshot;
    const prevAuth = { ...core.state.auth };
    const prevKind = core.state.selectedKind;
    const prevId = core.state.selectedId;

    try {
      core.setViewerLocale("zh");
      core.state.auth = {
        ...core.state.auth,
        available: true,
        playerId: "p-1",
        boundAgentId: "agent-0",
      };
      core.state.selectedKind = "agent";
      core.state.selectedId = "agent-0";
      core.state.snapshot = {
        time: 18,
        model: {
          agents: {
            "agent-0": { id: "agent-0", name: "旗舰巡检官 0 号", location_id: "loc-0", pos: { x_cm: 0, y_cm: 0 }, resources: {} },
            "agent-1": { id: "agent-1", name: "协同货运车 1 号", location_id: "loc-0", pos: { x_cm: 100, y_cm: 0 }, resources: {} },
          },
          locations: {
            "loc-0": { id: "loc-0", name: "北极中央精炼城", pos: { x_cm: 0, y_cm: 0 }, resources: {} },
          },
          agent_player_bindings: { "agent-0": "p-1", "agent-1": "p-1" },
        },
      };

      const view = render(() => (
        <TargetsPanel
          observeViewerStateRevision={() => 1}
          describeAgentSessionStatus={(agentId) =>
            agentId === "agent-0"
              ? {
                  kind: "current",
                  isCurrentSessionAgent: true,
                  badge: "我的 Agent",
                  badgeClass: "badge badge--good",
                  detail: "当前会话绑定，可执行聊天和指挥。",
                  binding: { playerId: "p-1" },
                }
              : {
                  kind: "player",
                  isCurrentSessionAgent: false,
                  badge: "同玩家待切会话",
                  badgeClass: "badge",
                  detail: "属于当前玩家，但尚未与当前会话绑定。",
                  binding: { playerId: "p-1" },
                }
          }
          renderResourceSummary={() => "-"}
          renderGameplayAction={() => {}}
          StarterOcOnboardingPanel={() => null}
        />
      ));

      expect(view.container.textContent).not.toContain("当前会话绑定，可执行聊天和指挥。");
      const secondaryMeta = [...view.container.querySelectorAll(".list-item__meta")].find((el) =>
        el.textContent?.includes("属于当前玩家，但尚未与当前会话绑定。"),
      );
      expect(secondaryMeta).toBeTruthy();
      expect(secondaryMeta.classList.contains("sr-only")).toBe(true);

      const agentsHeading = [...view.container.querySelectorAll(".panel__title--spaced")].find(
        (el) => el.textContent?.trim() === "行动体",
      );
      expect(agentsHeading?.classList.contains("sr-only")).toBe(false);

      fireEvent.click(within(view.container).getByTestId("viewer-targets-tab-agent"));
      const filteredAgentsHeading = [...view.container.querySelectorAll(".panel__title--spaced")].find(
        (el) => el.textContent?.trim() === "行动体",
      );
      expect(filteredAgentsHeading?.classList.contains("sr-only")).toBe(true);
    } finally {
      core.state.snapshot = prevSnap;
      core.state.auth = prevAuth;
      core.state.selectedKind = prevKind;
      core.state.selectedId = prevId;
    }
  });

  it("compacts partial AgentContextLite in live Command view without hiding caution freshness or standalone fixture layout", () => {
    const partialModel = {
      kind: "agent",
      identity: { id: "agent-0", name: "旗舰巡检官 0 号" },
      location: { id: "loc-0", name: "北极中央精炼城" },
      state: { kind: "unavailable", label: "不可用" },
      freshness: { kind: "unavailable", label: "不可用" },
      activity: {
        kind: "published",
        surface: {
          status: "executing",
          operation: "调拨维修组件支援东脊前哨",
          target_label: "东脊采掘前哨",
        },
      },
      objective: { state: "unavailable" },
      nextMove: { state: "unavailable" },
      blocker: { state: "unavailable" },
      playerLeverage: { state: "unavailable" },
      intent: { kind: "unavailable" },
    };

    const { container } = render(() => (
      <AgentContextLite
        model={partialModel}
        locale="zh"
        compactWhenPartial={true}
      />
    ));

    expect(container.querySelector('[data-agent-context-group="identity"]')?.classList.contains("sr-only")).toBe(true);
    expect(container.querySelector(".agent-context-lite__state-row")?.classList.contains("sr-only")).toBe(true);
    expect(container.querySelector('[data-agent-context-group="truth"]')?.classList.contains("sr-only")).toBe(false);
    expect(container.querySelector('[data-agent-context-group="decision"]')?.classList.contains("sr-only")).toBe(true);
    expect(container.querySelector('[data-agent-context-group="intent"]')?.classList.contains("sr-only")).toBe(true);

    cleanup();
    const stalePartialModel = {
      ...partialModel,
      freshness: { kind: "stale", label: "Snapshot stale" },
    };
    const staleRender = render(() => (
      <AgentContextLite
        model={stalePartialModel}
        locale="en"
        compactWhenPartial={true}
      />
    ));
    expect(staleRender.container.querySelector(".agent-context-lite__state-row")?.classList.contains("sr-only")).toBe(false);
    const stateBadges = staleRender.container.querySelectorAll(".agent-context-lite__state-row .badge");
    expect(stateBadges[0]?.classList.contains("sr-only")).toBe(true);
    expect(stateBadges[1]?.classList.contains("sr-only")).toBe(false);

    cleanup();
    const standaloneRender = render(() => (
      <AgentContextLite
        model={partialModel}
        locale="en"
      />
    ));
    expect(standaloneRender.container.querySelector('[data-agent-context-group="identity"]')?.classList.contains("sr-only")).toBe(false);
    expect(standaloneRender.container.querySelector('[data-agent-context-group="decision"]')?.classList.contains("sr-only")).toBe(false);
    expect(standaloneRender.container.querySelector('[data-agent-context-group="intent"]')?.classList.contains("sr-only")).toBe(false);
  });

  it("promotes Recent Events ahead of folded Session Ladder/Matrix/Feedback disclosures, fixes selected-agent Execution Lanes copy, and aligns Cinematic Stage drawer", () => {
    const transportState = {
      wsUrl: "ws://127.0.0.1:5011/",
      renderer: "WebGL",
      viewerReason: "live",
      controlProfile: "player_control",
      selectedKind: "agent",
      selectedId: "agent-0",
    };

    const lanesView = render(() => (
      <RuntimeTransportAndExecutionLanes
        locale={() => "zh"}
        state={transportState}
        selectedDebugContext={() => null}
      />
    ));
    const lanesDisclosure = lanesView.container.querySelector('[data-testid="diagnostics-execution-lanes-disclosure"]');
    expect(lanesDisclosure).not.toBeNull();
    expect(lanesDisclosure.open).toBe(false);
    expect(lanesDisclosure.textContent).toContain("当前行动体未上报独立执行通道探测元数据。");
    expect(lanesDisclosure.textContent).not.toContain("先选中一个行动体");

    cleanup();
    const errorLanesView = render(() => (
      <RuntimeTransportAndExecutionLanes
        locale={() => "en"}
        state={transportState}
        selectedDebugContext={() => ({ provider_mode: "hosted_llm", provider_check_error: "timeout" })}
      />
    ));
    expect(
      errorLanesView.container.querySelector('[data-testid="diagnostics-execution-lanes-disclosure"]')?.open,
    ).toBe(true);

    cleanup();
    core.state.recentEvents = [
      { id: 42, time: 18, kind: { AgentMoved: { agent_id: "agent-0", to: "loc-1" } } },
    ];
    const authSurface = () => ({
      currentTier: "player_session",
      source: "hosted_player_session_issue",
      deploymentHint: "hosted_public_join",
      currentTierReason: "unlocked",
      reconnect: "reconnect_sync",
      tiers: [
        { id: "guest_session", label: "guest_session", status: "superseded", reason: "superseded" },
        { id: "player_session", label: "player_session", status: "active_hosted_session", reason: "active" },
      ],
      capabilities: {
        prompt_control: { enabled: true, code: "enabled" },
        agent_chat: { enabled: true, code: "enabled" },
        main_token_transfer: { enabled: false, code: null },
      },
    });

    render(() => (
      <WorldDiagnosticsSection
        locale={() => "zh"}
        authSurface={authSurface}
        hostedRecoveryHint={() => null}
        showRebindNotice={() => false}
        hostedActionMatrixView={() => [{ key: "chat", label: "聊天", enabled: true, badgeText: "已启用", reason: "ok" }]}
        tierBadgeClass={() => "badge"}
        promptFeedback={() => null}
        promptFeedbackDisplay={() => null}
        chatFeedback={() => null}
        chatFeedbackDisplay={() => null}
      />
    ));

    const recentPayload = screen.getByTestId("recent-event-payload-disclosure");
    const idleFeedback = screen.getByTestId("diagnostics-idle-feedback-disclosure");
    const sessionLadder = screen.getByTestId("diagnostics-session-ladder-disclosure");
    const hostedMatrix = screen.getByTestId("diagnostics-hosted-matrix-disclosure");
    expect(idleFeedback.open).toBe(false);
    expect(sessionLadder.open).toBe(false);
    expect(hostedMatrix.open).toBe(false);
    expect(recentPayload.compareDocumentPosition(idleFeedback) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(recentPayload.compareDocumentPosition(sessionLadder) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(recentPayload.compareDocumentPosition(hostedMatrix) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    cleanup();
    const focusDiag = render(() => (
      <PixelWorldHostDiagnostics
        locale={() => "zh"}
        renderState={() => ({ world_tick: 88, agents: [{ id: "agent-0", position_source: "location_derived" }] })}
        visualState={() => ({
          locations: [{ id: "loc-0" }, { id: "loc-1" }],
          agents: [{ id: "agent-0", position_source: "location_derived" }],
          links: [{ id: "l-0" }],
          fragmentTerrain: [],
          worldBounds: { min_x: 0, max_x: 100 },
        })}
        rendererStatus={() => "ready"}
        runtimeSource={() => "wasm_bindgen_runtime"}
        cameraState={() => null}
        hoverSelection={() => null}
        rendererFatal={() => null}
        rendererNeedsReload={() => false}
        rendererReloadLabel={() => "重载"}
        focusMode={() => true}
        maximized={() => true}
        diagnosticsDrawerOpen={() => true}
        setPersistentDiagnosticsDrawerOpen={() => {}}
        focusController={{ closeDiagnosticsDrawer: () => {} }}
        requestReadyMode={() => {}}
        simulateFatal={() => {}}
        renderDtoOpen={() => false}
        setRenderDtoOpen={() => {}}
      />
    ));

    const drawer = focusDiag.container.querySelector("#viewer-focus-diagnostics-drawer");
    expect(drawer).not.toBeNull();
    expect(drawer.textContent).toContain("世界与舞台状态");
    expect(drawer.textContent).toContain("站点 2 · 行动体 1 · 干线 1");
    expect(drawer.textContent).toContain("渲染状态：运行就绪");
    const srBadges = drawer.querySelectorAll(".badge.sr-only");
    expect(srBadges.length).toBe(2);

    const cssPath = resolve(import.meta.dirname, "../viewer_terminal_shell_panels.css");
    const appPath = resolve(import.meta.dirname, "./viewer_app.jsx");
    const cssText = readFileSync(cssPath, "utf8");
    const appText = readFileSync(appPath, "utf8");
    expect(cssText).toContain('.list-item .agent-activity[data-agent-activity-state="unavailable"]');
    expect(appText.indexOf("<WorldDiagnosticsSection")).toBeLessThan(
      appText.indexOf('data-testid="diagnostics-director-disclosure"'),
    );
  });
});
