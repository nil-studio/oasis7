import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CanonicalAgentGoal } from "./canonical_agent_goal.jsx";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  sampleSnapshot as hostSampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

describe("Round 7 Targets & Command readability, / quick filter, and focused canvas keyboard camera shortcuts", () => {
  let appDispose = null;

  afterEach(() => {
    appDispose?.();
    appDispose = null;
    cleanup();
    cleanupMountedHost();
    document.body.innerHTML = "";
  });

  it("formats Targets cards with readable location names, suppresses boundPlayer noise, and jumps to My Agent across category/filter states", async () => {
    vi.resetModules();
    window.history.replaceState({}, "", "/software_safe.html?test_api=1&connect=0&hosted_bootstrap=0&locale=zh");
    const core = await import("./legacy_core.js");
    const { mountViewerApp } = await import("./viewer_app.jsx");
    await core.initializeSoftwareSafeCore();
    const root = document.createElement("div");
    document.body.appendChild(root);
    appDispose = mountViewerApp(root);

    core.state.auth = {
      ...core.state.auth,
      available: true,
      playerId: "local-test-player-r7",
      publicKey: "oc:pk:r7-session",
      privateKey: "r7-private",
      source: "local_test_api_ephemeral",
      registrationStatus: "registered",
      runtimeStatus: "registered",
      boundAgentId: "agent-0",
    };
    core.injectSnapshot({
      time: 18,
      config: { space: { width_cm: 10_000_000, depth_cm: 5_000_000, height_cm: 1_000_000 } },
      model: {
        agents: {
          "agent-0": {
            id: "agent-0",
            name: "中继巡检员 0 号",
            location_id: "loc-0",
            pos: { x_cm: 2_400_000, y_cm: 1_800_000, z_cm: 0 },
            resources: { electricity: 42, iron: 12 },
          },
        },
        locations: {
          "loc-0": {
            id: "loc-0",
            name: "北极精炼微仓",
            pos: { x_cm: 2_400_000, y_cm: 1_800_000, z_cm: 0 },
            profile: { radius_cm: 45_000 },
            resources: { iron: 120 },
          },
        },
        agent_player_bindings: { "agent-0": "local-test-player-r7" },
        agent_player_public_key_bindings: { "agent-0": "oc:pk:r7-session" },
      },
    }, { returnState: false });

    const targetsPanel = document.getElementById("viewer-targets-panel");
    const detailsPanel = document.getElementById("viewer-details-panel");
    const agentCard = within(targetsPanel).getByTestId("viewer-playthrough-select-agent");
    const locationCard = within(targetsPanel).getByTestId("viewer-select-location-loc-0");

    expect(agentCard).not.toHaveTextContent("boundPlayer=");
    expect(agentCard).not.toHaveTextContent("地点=loc-0");
    expect(agentCard).toHaveTextContent("地点: 北极精炼微仓");
    expect(locationCard).not.toHaveTextContent("id=loc-0");
    expect(locationCard).toHaveTextContent("loc-0");
    expect(locationCard).toHaveTextContent("半径: 450 m");

    // Primary Command surface uses localized session badges and tucks raw developer tokens into diagnostics
    const authReadyBadges = within(detailsPanel).getByTestId("command-auth-ready-badges");
    expect(authReadyBadges).toHaveTextContent("玩家会话已就绪");
    expect(authReadyBadges).toHaveTextContent("本地测试会话");
    expect(authReadyBadges).not.toHaveTextContent("player=");
    expect(authReadyBadges).not.toHaveTextContent("source=");
    expect(detailsPanel.querySelector(".command-surface__target-row")).not.toHaveTextContent("agent=agent-0");

    const worldScaleBadges = within(detailsPanel).getByTestId("viewer-world-scale-summary-badges");
    expect(worldScaleBadges).toHaveTextContent("行动体 1");
    expect(worldScaleBadges).toHaveTextContent("地点 1");
    expect(worldScaleBadges).not.toHaveTextContent("promptProfiles=");
    expect(within(detailsPanel).getByText("snapshot.config.space")).toBeInTheDocument();

    // Select Location, switch to Locations tab, type an unmatched filter, then click "定位我的 Agent"
    fireEvent.click(locationCard);
    fireEvent.click(within(targetsPanel).getByTestId("viewer-targets-tab-location"));
    const searchInput = within(targetsPanel).getByLabelText("筛选目标");
    fireEvent.input(searchInput, { target: { value: "微仓" } });

    const myAgentBtn = within(targetsPanel).getByTestId("viewer-targets-select-my-agent");
    expect(myAgentBtn).toHaveAttribute("aria-pressed", "false");
    expect(myAgentBtn).toHaveTextContent("定位我的 Agent");

    fireEvent.click(myAgentBtn);
    await waitFor(() => {
      expect(core.state.selectedKind).toBe("agent");
      expect(core.state.selectedId).toBe("agent-0");
    });
    expect(myAgentBtn).toHaveAttribute("aria-pressed", "true");
    expect(myAgentBtn).toHaveTextContent("已锁定我的 Agent");
    expect(within(targetsPanel).getByTestId("viewer-targets-tab-all")).toHaveAttribute("aria-pressed", "true");

    // Global "/" shortcut opens Targets drawer and focuses #entity-search, but ignores editable fields
    window.location.hash = "#viewer-stage-panel";
    const chatTextarea = detailsPanel.querySelector("#agent-chat-message");
    chatTextarea.focus();
    fireEvent.keyDown(chatTextarea, { key: "/" });
    expect(window.location.hash).toBe("#viewer-stage-panel");

    document.body.focus();
    fireEvent.keyDown(window, { key: "/" });
    expect(window.location.hash).toBe("#viewer-targets-panel");
    expect(document.activeElement).toBe(searchInput);
  }, HEAVY_UI_TEST_TIMEOUT_MS);

  it("renders CanonicalAgentGoal with active/blocked badge framing and pending status", () => {
    const state = {
      auth: { playerId: "p1", publicKey: "k1", boundAgentId: "agent-0" },
      worldFeed: { worldId: "w1", reorgEpoch: 1 },
      viewerProtocol: { capabilities: ["canonical_agent_chat_v1"] },
      canonicalAgentOwnerView: {
        agent_id: "agent-0",
        player_id: "p1",
        public_key: "k1",
        world_id: "w1",
        reorg_epoch: 1,
        current_intent_id: "goal-9",
        goal: { intent_id: "goal-9", status: "blocked", message: "补给微仓燃料棒" },
      },
      lastChatFeedback: { agentId: "agent-0", stage: "pending", canonicalRequest: {}, accepted: false },
    };
    const view = render(() => <CanonicalAgentGoal state={state} agentId="agent-0" locale="zh" />);
    const card = view.container.querySelector("[data-canonical-agent-goal]");
    expect(card).toHaveClass("canonical-agent-goal-card");
    expect(card).toHaveAttribute("data-goal-status", "blocked");
    expect(card).toHaveTextContent("受阻");
    expect(card).toHaveTextContent("当前目标: 补给微仓燃料棒");
    expect(view.container.querySelector("[data-canonical-agent-goal-pending]")).toHaveTextContent("目标已提交，等待世界确认。");
  });

  it("supports keyboard +, -, and 0 camera controls when the world canvas is focused without hijacking modifier shortcuts", async () => {
    useTestRustRenderState();
    await renderPixelWorldHost(hostSampleSnapshot(), "?test_api=1&connect=0&locale=zh", "zh");

    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-camera-controls")).toBeInTheDocument();
    });

    const canvas = document.getElementById("pixel-world-embedded-runtime-canvas");
    const readout = screen.getByTestId("pixel-world-camera-zoom-readout");
    expect(canvas).toHaveAttribute("aria-keyshortcuts", "ArrowUp ArrowDown ArrowLeft ArrowRight w a s d + = - _ 0 f F [ ] Escape");
    expect(readout).toHaveTextContent("100%");

    canvas.focus();
    // Browser zoom Ctrl++ must NOT be hijacked
    const ctrlZoom = new KeyboardEvent("keydown", { key: "+", ctrlKey: true, bubbles: true, cancelable: true });
    canvas.dispatchEvent(ctrlZoom);
    expect(ctrlZoom.defaultPrevented).toBe(false);
    expect(readout).toHaveTextContent("100%");

    // Plain + and = zoom in
    fireEvent.keyDown(canvas, { key: "+" });
    await waitFor(() => expect(readout).toHaveTextContent("112%"));
    fireEvent.keyDown(canvas, { key: "=" });
    await waitFor(() => expect(readout).toHaveTextContent("125%"));

    // Plain - zooms out
    fireEvent.keyDown(canvas, { key: "-" });
    await waitFor(() => expect(readout).toHaveTextContent("112%"));

    // Plain 0 resets camera back to 100%
    fireEvent.keyDown(canvas, { key: "0" });
    await waitFor(() => expect(readout).toHaveTextContent("100%"));
  }, HEAVY_UI_TEST_TIMEOUT_MS);
});
