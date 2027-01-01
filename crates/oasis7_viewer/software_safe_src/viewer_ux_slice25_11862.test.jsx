import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import * as core from "./domain_models/viewer_state_selectors.js";
import { WorldStageHero } from "./viewer_world_stage_hero.jsx";
import { BrowserByokSurface } from "./browser_byok_surface.jsx";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { BrowserFirstDelegation } from "./browser_first_delegation.jsx";
import { BrowserOrthogonalContinue } from "./browser_orthogonal_continue.jsx";
import { PixelWorldObjectiveProgressMeter } from "./pixel_world_objective_vitals.jsx";
import { PixelWorldTacticalRadar } from "./pixel_world_radar_minimap.jsx";
import { PixelWorldWorldViewExplorer } from "./pixel_world_world_view_explorer.jsx";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";
import * as orthogonalRecovery from "./browser_orthogonal_recovery.js";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Viewer UX Slice 25 (#11862: V37-V42)", () => {
  it("V37: WorldStageHero humanizes English identity metadata and recommendedAction executeKind badge", () => {
    const prevLocale = core.state.uiLocale;
    const prevAuth = { ...core.state.auth };
    const prevConn = core.state.connectionStatus;
    try {
      core.state.uiLocale = "en";
      core.state.connectionStatus = "connected";
      core.state.auth = {
        ...core.state.auth,
        available: true,
        playerId: "player-77",
        publicKey: "0123456789abcdef0123456789abcdef",
        registrationStatus: "registered",
        boundAgentId: "agent-0",
        source: "hosted_account_cookie",
      };
      vi.spyOn(core, "buildAuthSurfaceModel").mockReturnValue({
        source: "hosted_account_cookie",
        currentTier: "player_session",
      });
      vi.spyOn(core, "buildGameplaySummary").mockReturnValue({
        stageStatus: "in_progress",
        progressPercent: 55,
        goalTitle: "Bootstrap Foundry",
        recommendedAction: {
          actionId: "claim_starter_oc",
          executeKind: "claim_starter_oc",
          label: "Claim Starter Grant",
        },
      });

      const view = render(() => (
        <WorldStageHero
          observeViewerStateRevision={() => {}}
          CalloutCard={(p) => (
            <section data-testid="hero-callout">
              <span data-testid="hero-callout-badge">{p.badge}</span>
              {p.children}
            </section>
          )}
          EmptyEntityRecoveryCard={() => null}
          InlineHelpTip={() => null}
          ViewerEntryMenu={() => null}
          connectionStatusLabel={() => "Connected"}
          gameplayProgressLabel={() => "55%"}
          renderGameplayAction={() => {}}
        />
      ));

      const identityCard = view.getByTestId("viewer-identity-card");
      expect(identityCard.textContent).toContain("Player: player-77");
      expect(identityCard.textContent).toContain("Key: 0123456789ab...");
      expect(identityCard.textContent).toContain("Session: Registered");
      expect(identityCard.textContent).toContain("Agent: agent-0");
      expect(identityCard.textContent).toContain("Source: Hosted account session");
      expect(identityCard.textContent).not.toMatch(/\b(player=|pubkey=|session=|agent=|source=)/);

      const badge = view.getByTestId("hero-callout-badge");
      expect(badge.textContent).toBe("Starter Grant");
    } finally {
      core.state.uiLocale = prevLocale;
      core.state.auth = prevAuth;
      core.state.connectionStatus = prevConn;
    }
  });

  it("V38: BrowserByokSurface and BrowserModelConnectionPanel localize zh Task=, set aria-busy on preparing, and restore focus on two-step forget cancel", async () => {
    const modelListeners = new Set();
    const modelSnap = {
      hasKey: true,
      checked: true,
      revision: 1,
      callsReserved: 0,
      tokensReserved: 0,
      probeCallsReserved: 0,
      probeTokensReserved: 0,
    };
    const fakeModelSession = {
      snapshot: () => modelSnap,
      subscribe: (fn) => {
        modelListeners.add(fn);
        return () => modelListeners.delete(fn);
      },
      stop: async () => {},
      forget: async () => {},
      logout: async () => {},
      dispose: () => {},
    };

    const sessionPhase = "preparing";
    const fakeDriver = {
      modelSession: fakeModelSession,
      snapshot: () => ({ phase: sessionPhase, ready: true, code: null }),
      subscribe: () => () => {},
      prepare: async () => {},
      stop: () => {},
      recover: async () => {},
      forget: async () => {},
      dispose: () => {},
    };

    const view = render(() => (
      <BrowserByokSurface
        locale="zh-CN"
        accountId="acct-1"
        ownerSigner={{ publicKey: "aa11", sign: async () => "sig" }}
        config={{ byokEnabled: true, world: { world_id: "w-1" } }}
        protocolLoader={async () => ({})}
        createOwnerEntry={() => ({
          inspect: async () => ({ state: "ready", agentId: "agent-0", taskId: "task-9" }),
          dispose: () => {},
        })}
        createSession={() => fakeDriver}
      />
    ));

    await waitFor(() => {
      expect(view.container.textContent).toContain("实际绑定 Agent: agent-0 · 任务：task-9");
      expect(view.container.textContent).not.toContain("Task=");
    });

    const inspectTaskBtn = view.getByRole("button", { name: "只读核对当前任务" });
    expect(inspectTaskBtn).toHaveAttribute("aria-busy", "true");

    const armLocalForget = view.getByTestId("byok-arm-forget-local-key");
    armLocalForget.focus();
    fireEvent.click(armLocalForget);
    const cancelLocalForget = await view.findByTestId("byok-cancel-forget-local-key");
    await waitFor(() => expect(document.activeElement).toBe(cancelLocalForget));

    fireEvent.click(cancelLocalForget);
    const restoredLocalForget = await view.findByTestId("byok-arm-forget-local-key");
    await waitFor(() => expect(document.activeElement).toBe(restoredLocalForget));
    view.unmount();

    const connView = render(() => (
      <BrowserModelConnectionPanel
        locale="zh-CN"
        accountId="acct-1"
        executionReady={true}
        session={fakeModelSession}
      />
    ));
    const armConnForget = connView.getByTestId("byok-arm-forget-connection");
    armConnForget.focus();
    fireEvent.click(armConnForget);
    const cancelConnForget = await connView.findByTestId("byok-cancel-forget-connection");
    await waitFor(() => expect(document.activeElement).toBe(cancelConnForget));

    fireEvent.click(cancelConnForget);
    const restoredConnForget = await connView.findByTestId("byok-arm-forget-connection");
    await waitFor(() => expect(document.activeElement).toBe(restoredConnForget));
  });

  it("V39: BrowserFirstDelegation and BrowserOrthogonalContinue mark in-flight buttons aria-busy and announce failures via role=alert", async () => {
    let rejectInspect;
    vi.spyOn(orthogonalRecovery, "inspectBrowserResources").mockImplementation(
      () => new Promise((_, reject) => {
        rejectInspect = reject;
      }),
    );
    let rejectOutbox;
    vi.spyOn(orthogonalRecovery, "continueBrowserOutbox").mockImplementation(
      () => new Promise((_, reject) => {
        rejectOutbox = reject;
      }),
    );

    const delView = render(() => (
      <BrowserFirstDelegation
        tr={(zh) => zh}
        accountId="acct-1"
        ownerKey="pk-1"
        config={{ world: { world_id: "w-1" } }}
        approved={{ agentId: "agent-0" }}
        entry={{ verifyFirstDelegation: async () => true }}
      />
    ));

    const inspectBtn = delView.getByRole("button", { name: "读取签名资源快照" });
    fireEvent.click(inspectBtn);
    await waitFor(() => expect(inspectBtn).toHaveAttribute("aria-busy", "true"));

    rejectInspect(new Error("gateway unreachable"));
    const readAlert = await delView.findByRole("alert");
    expect(readAlert.textContent).toContain("无法核实资源");
    delView.unmount();

    const contView = render(() => <BrowserOrthogonalContinue locale={() => "zh-CN"} />);
    const resumeBtn = contView.getByRole("button", { name: "继续核对待发请求" });
    fireEvent.click(resumeBtn);
    await waitFor(() => expect(resumeBtn).toHaveAttribute("aria-busy", "true"));

    rejectOutbox(Object.assign(new Error("sign in needed"), { code: "sign_in_required" }));
    const contAlert = await contView.findByRole("alert");
    expect(contAlert.textContent).toContain("请用保存请求时的账号登录");
  });

  it("V40: PixelWorldObjectiveProgressMeter exposes accessible name and PixelWorldTacticalRadar wires aria-controls", () => {
    const meterView = render(() => (
      <PixelWorldObjectiveProgressMeter
        locale={() => "zh-CN"}
        objective={() => ({ progress_percent: 60 })}
      />
    ));
    const meter = meterView.getByTestId("pixel-world-objective-meter");
    expect(meter).toHaveAttribute("aria-label", "目标推进进度");
    meterView.unmount();

    const radarView = render(() => (
      <PixelWorldTacticalRadar
        locale={() => "en"}
        renderState={() => ({
          locations: [{ id: "loc-1", pos: { x_cm: 1000, y_cm: 1000 } }],
          agents: [{ id: "agent-0", pos: { x_cm: 2000, y_cm: 2000 } }],
          links: [],
          fragment_terrain: [],
        })}
        selection={() => null}
        cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
      />
    ));
    const toggle = radarView.getByTestId("pixel-world-tactical-radar-toggle");
    const targetId = toggle.getAttribute("aria-controls");
    expect(targetId).toBeTruthy();
    expect(document.getElementById(targetId)).not.toBeNull();
  });

  it("V41: PixelWorldWorldViewExplorer upgrades unavailable/failed statuses to role=alert and toggles route aria-pressed", () => {
    const sampleView = {
      world_id: "w-1",
      source_cut: "cut",
      completeness: "complete",
      world_bounds: { width_cm: 100000, depth_cm: 100000 },
      entities: [
        { kind: "agent", entity_id: "loc-a", label: "Alpha Hub", provenance: { freshness: "current", geometry_source: "authoritative", valid_at_source_cut: "cut" }, position: { x_cm: "1000", y_cm: "1000", z_cm: "0" } },
        { kind: "factory", entity_id: "loc-b", label: "Beta Hub", provenance: { freshness: "current", geometry_source: "authoritative", valid_at_source_cut: "cut" }, position: { x_cm: "5000", y_cm: "5000", z_cm: "0" } },
      ],
      relations: [
        {
          relation_id: "rel-1",
          kind: "logistics_route",
          source_class: "runtime_projection",
          label: "North Corridor",
          status: "active",
          freshness: "current",
          valid_at_source_cut: "cut",
          from: { kind: "agent", id: "loc-a" },
          to: { kind: "factory", id: "loc-b" },
        },
      ],
    };

    const view = render(() => (
      <PixelWorldWorldViewExplorer
        locale="zh-CN"
        queryStatus="unavailable"
        overviewStatus="failed"
        state={{ view: sampleView, error: true }}
      />
    ));

    const alerts = view.getAllByRole("alert");
    expect(alerts.length).toBeGreaterThanOrEqual(2);

    const routeBtn = view.getByRole("button", { name: "North Corridor" });
    expect(routeBtn).toHaveAttribute("aria-pressed", "false");
    expect(view.queryByRole("region", { name: "路线检查" })).toBeNull();

    fireEvent.click(routeBtn);
    expect(routeBtn).toHaveAttribute("aria-pressed", "true");
    expect(view.getByRole("region", { name: "路线检查" })).toBeInTheDocument();

    fireEvent.click(routeBtn);
    expect(routeBtn).toHaveAttribute("aria-pressed", "false");
    expect(view.queryByRole("region", { name: "路线检查" })).toBeNull();
  });

  it("V42: coarse-pointer CSS enforces >=44px touch targets on inline help & chat quick chips, and FocusCommandSurface announces chat feedback live role", () => {
    const baseCss = readFileSync(resolve(import.meta.dirname, "../viewer_base.css"), "utf8");
    const shellBaseCss = readFileSync(resolve(import.meta.dirname, "../viewer_terminal_shell_base.css"), "utf8");
    expect(baseCss).toMatch(/\.inline-help-tip__button\s*\{[^}]*min-height:\s*44px;/s);
    expect(shellBaseCss).toMatch(/\.chat-quick-prompt-chip[^{]*\{[^}]*min-height:\s*44px;/s);
    expect(shellBaseCss).toMatch(/\.chat-clear-draft-btn[^{]*\{[^}]*min-height:\s*44px;/s);

    const prevFeedback = core.state.lastChatFeedback;
    const prevSnapshot = core.state.snapshot;
    const prevSelKind = core.state.selectedKind;
    const prevSelId = core.state.selectedId;
    try {
      core.state.selectedKind = "agent";
      core.state.selectedId = "agent-0";
      core.state.snapshot = {
        model: {
          agents: { "agent-0": { id: "agent-0", name: "Rover-0" } },
          locations: {},
        },
        player_gameplay: {},
      };
      vi.spyOn(core, "isAgentVisibleToCurrentSession").mockReturnValue(true);
      vi.spyOn(core, "buildAuthSurfaceModel").mockReturnValue({
        capabilities: { agent_chat: { enabled: true, reason: "" } },
      });

      core.state.lastChatFeedback = {
        id: "fb-1",
        agentId: "agent-0",
        stage: "rejected",
        code: "rate_limited",
      };
      const rejectedView = render(() => (
        <PixelWorldFocusCommandSurface
          locale={() => "zh-CN"}
          selection={() => ({ kind: "agent", id: "agent-0" })}
          renderState={() => ({ agents: [{ id: "agent-0" }], locations: [] })}
        />
      ));
      expect(rejectedView.getByTestId("focus-chat-feedback-card")).toHaveAttribute("role", "alert");
      rejectedView.unmount();

      core.state.lastChatFeedback = {
        id: "fb-2",
        agentId: "agent-0",
        stage: "acked",
      };
      const ackedView = render(() => (
        <PixelWorldFocusCommandSurface
          locale={() => "zh-CN"}
          selection={() => ({ kind: "agent", id: "agent-0" })}
          renderState={() => ({ agents: [{ id: "agent-0" }], locations: [] })}
        />
      ));
      expect(ackedView.getByTestId("focus-chat-feedback-card")).toHaveAttribute("role", "status");
    } finally {
      core.state.lastChatFeedback = prevFeedback;
      core.state.snapshot = prevSnapshot;
      core.state.selectedKind = prevSelKind;
      core.state.selectedId = prevSelId;
    }
  });
});
