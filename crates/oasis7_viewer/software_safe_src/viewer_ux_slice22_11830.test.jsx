import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import * as core from "./domain_models/viewer_state_selectors.js";
import { WorldSummaryPanel } from "./viewer_app.jsx";
import { HostedLoginGate } from "./viewer_hosted_login_gate.jsx";
import { LocalGameGate } from "./viewer_local_gate.jsx";
import { DeviceControlPanel, formatMarketQuote } from "./viewer_device_control_panel.jsx";
import { PixelWorldHostDiagnostics } from "./pixel_world_host_diagnostics.jsx";
import {
  buildTestRustRenderState,
  renderPixelWorldHost,
  runtimeMock,
  sampleSnapshot,
} from "./pixel_world_host_test_support.jsx";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Viewer UX Slice 22 (#11830: V31-V36)", () => {
  it("V31: WorldSummaryPanel renders a single EmptyState in Player Access for hostedRecoveryHint and humanizes English badges", () => {
    const prevAuth = { ...core.state.auth };
    const prevAccess = core.state.hostedAccess;
    const prevLocale = core.state.uiLocale;
    const prevSnapshot = core.state.snapshot;
    try {
      core.state.uiLocale = "en";
      core.state.hostedAccess = { deployment_mode: "hosted_public_join" };
      core.state.auth = {
        ...core.state.auth,
        available: true,
        registrationStatus: "pending",
        playerId: "p-42",
        boundAgentId: "agent-0",
        rebindNotice: "",
      };
      vi.spyOn(core, "buildHostedRecoveryHint").mockReturnValue({
        title: "Recovery needed",
        detail: "Runtime registration still needs recovery.",
      });
      vi.spyOn(core, "buildGameplaySummary").mockReturnValue({
        stageStatus: "in_progress",
        progressPercent: 40,
        goalTitle: "Expand Foundry",
        objective: "Build first smelter",
        availableActions: [{ actionId: "advance_step", executeKind: "step", label: "Advance Step" }],
        entityCounts: { agents: 3, locations: 2 },
        recentFeedback: {
          stage: "rejected",
          action: "build_smelter",
          targetAgentId: "agent-0",
          requestId: "req-7",
          code: "insufficient_power",
          reason: "Power deficit",
        },
      });

      const view = render(() => <WorldSummaryPanel directorController={{ state: () => ({}) }} onRequestDirector={() => {}} />);
      const playerAccessHeading = screen.getByText("Player Access");
      const playerAccessSection = playerAccessHeading.closest(".panel__section")
        || playerAccessHeading.parentElement.parentElement.parentElement;
      const recoveryMatches = within(playerAccessSection).getAllByText("Runtime registration still needs recovery.");
      expect(recoveryMatches).toHaveLength(1);

      const gameplaySummary = view.container.querySelector("#viewer-gameplay-details");
      const text = gameplaySummary.textContent;
      expect(text).toContain("Auth: Pending");
      expect(text).toContain("Recent events:");
      expect(text).toContain("1 action");
      expect(text).toContain("Target: agent-0");
      expect(text).toContain("Request: req-7");
      expect(text).toContain("Code: insufficient_power");
      expect(text).toContain("Agents: 3");
      expect(text).toContain("Locations: 2");
      expect(playerAccessSection.textContent).toContain("Player: p-42");
      expect(playerAccessSection.textContent).toContain("Bound Agent: agent-0");
      expect(playerAccessSection.textContent).not.toMatch(/\b(auth=|tier=|player=|boundAgent=)/);
    } finally {
      core.state.auth = prevAuth;
      core.state.hostedAccess = prevAccess;
      core.state.uiLocale = prevLocale;
      core.state.snapshot = prevSnapshot;
    }
  });

  it("V32: HostedLoginGate and LocalGameGate announce blocking auth/entry errors with role=alert", async () => {
    const prevAuth = { ...core.state.auth };
    const prevAccess = core.state.hostedAccess;
    const prevLocale = core.state.uiLocale;
    try {
      core.state.uiLocale = "zh-CN";
      core.state.hostedAccess = { deployment_mode: "hosted_public_join" };
      core.state.auth = {
        ...core.state.auth,
        available: false,
        source: "hosted_account_cookie",
        error: "hosted authorization expired",
        rebindNotice: "",
      };
      vi.stubGlobal("fetch", vi.fn(async () => ({
        ok: true,
        status: 200,
        json: async () => ({ api_version: 2, ok: true, csrf_token: "t", passkey: { available: true } }),
      })));

      const gateView = render(() => <HostedLoginGate />);
      const gateNotice = await gateView.findByTestId("hosted-login-gate-notice");
      expect(gateNotice).toHaveAttribute("role", "alert");
      expect(gateNotice.textContent).toContain("托管授权已过期");
      gateView.unmount();

      vi.stubGlobal("fetch", vi.fn(async () => ({
        ok: false,
        status: 503,
        json: async () => ({ api_version: 2, ok: false }),
      })));
      const localView = render(() => (
        <LocalGameGate
          locale="zh"
          requestAdmission={async () => ({ phase: "world_full" })}
        />
      ));
      await waitFor(() => {
        const alertNode = localView.container.querySelector(".local-gate__body p[role='alert']");
        expect(alertNode).not.toBeNull();
        expect(alertNode.textContent).toContain("暂时无法核对入口");
      });
    } finally {
      core.state.auth = prevAuth;
      core.state.hostedAccess = prevAccess;
      core.state.uiLocale = prevLocale;
    }
  });

  it("V33: DeviceControlPanel upgrades error notices to role=alert and localizes formatMarketQuote extra fields in zh", async () => {
    const zhT = (zh, _en) => zh;
    const enT = (_zh, en) => en;
    const sampleRows = [
      {
        kind: "iron_ingot",
        side: "buy",
        amount: 4,
        fee: 2,
        settlement_tick: 88,
        status: "settled",
        venue: "northern_hub",
      },
    ];
    const zhQuote = formatMarketQuote(sampleRows, zhT);
    expect(zhQuote).toBe("采购 精炼铁锭 × 4 · 手续费: 2 · 结算时刻: 88 · 状态: 已结算 · 市场: northern_hub");
    expect(zhQuote).not.toMatch(/\b(fee|settlement tick|status|venue|side|amount)\b/i);

    const enQuote = formatMarketQuote(sampleRows, enT);
    expect(enQuote).toBe("Buy Iron ingot × 4 · fee: 2 · settlement tick: 88 · status: settled · venue: northern_hub");

    const run = vi.fn(async (cmd) => {
      if (cmd.kind === "status") {
        return {
          current: false,
          installed: false,
          agent: "A-1",
          world: "W-1",
          pending: false,
          control: { logical_tick: "10", generation: "1", proof_until_tick: "30" },
        };
      }
      if (cmd.kind === "scope") return { task_id: "task-1", factories: ["foundry"] };
      throw Object.assign(new Error("forbidden"), { status: 403, code: "csrf_failed" });
    });

    const view = render(() => (
      <DeviceControlPanel
        accountId="acct-1"
        open={async () => ({ close: vi.fn(), run, showMap: vi.fn(), hideMap: vi.fn() })}
        t={zhT}
      />
    ));

    const inspectBtn = await view.findByRole("button", { name: "查看原任务和工厂" });
    await waitFor(() => expect(inspectBtn).toBeEnabled());
    fireEvent.click(inspectBtn);

    const codeInput = await view.findByLabelText(/目标设备交接码/);
    fireEvent.input(codeInput, { target: { value: "bad-json" } });
    fireEvent.click(await view.findByRole("button", { name: "核对单次批准" }));

    const alertEl = await view.findByRole("alert");
    expect(alertEl.textContent).toContain("交接码格式无效");

    fireEvent.input(codeInput, { target: { value: '{"handover_id":"h1","device_fingerprint":"fp1"}' } });
    expect(view.queryByRole("alert")).toBeNull();

    fireEvent.click(await view.findByRole("button", { name: "核对预授权" }));
    const httpAlert = await view.findByRole("alert");
    expect(httpAlert.textContent).toContain("HTTP 403");
  });

  it("V34: PixelWorldHostDiagnostics surfaces copy failure alert, restores focus on two-step fatal confirmation, and localizes fatal message in focus drawer", async () => {
    vi.stubGlobal("navigator", {
      ...globalThis.navigator,
      clipboard: {
        writeText: vi.fn(async () => {
          throw new Error("clipboard denied");
        }),
      },
    });
    const origExecCommand = document.execCommand;
    document.execCommand = vi.fn(() => false);

    try {
      const view = render(() => (
        <PixelWorldHostDiagnostics
          locale={() => "zh-CN"}
          renderState={() => ({ world_tick: 19, agents: [] })}
          visualState={() => ({ locations: [], fragmentTerrain: [], agents: [], links: [], worldBounds: true })}
          rendererStatus={() => "unavailable"}
          runtimeSource={() => "surface_unavailable"}
          rendererBackend={() => "canvas2d"}
          cameraState={() => ({ zoom: 1, pan_x_px: 0, pan_y_px: 0 })}
          hoverSelection={() => null}
          rendererFatal={() => ({ code: "pixel_world_context_lost", message: "webgl context lost" })}
          rendererNeedsReload={() => true}
          rendererReloadLabel={() => "重新加载"}
          requestReadyMode={() => {}}
          simulateFatal={() => {}}
          focusMode={() => true}
          maximized={() => false}
          diagnosticsDrawerOpen={() => true}
          setPersistentDiagnosticsDrawerOpen={() => {}}
          focusController={{ noteDiagnosticsDrawerSummaryOpen: () => {}, closeDiagnosticsDrawer: () => {} }}
          renderDtoOpen={() => true}
          setRenderDtoOpen={() => {}}
        />
      ));

      const fatalBadge = view.getByTestId("focus-diagnostics-fatal-badge");
      expect(fatalBadge.textContent).toContain("世界图形上下文已丢失");

      const armBtn = view.getByTestId("pixel-world-arm-simulate-fatal");
      armBtn.focus();
      fireEvent.click(armBtn);
      const cancelBtn = await view.findByTestId("pixel-world-cancel-simulate-fatal");
      await waitFor(() => expect(document.activeElement).toBe(cancelBtn));

      fireEvent.click(cancelBtn);
      const restoredArmBtn = await view.findByTestId("pixel-world-arm-simulate-fatal");
      await waitFor(() => expect(document.activeElement).toBe(restoredArmBtn));

      fireEvent.click(view.getByTestId("pixel-world-copy-render-dto"));
      await waitFor(() => {
        const statusEl = view.getByTestId("pixel-world-copy-render-dto-status");
        expect(statusEl).toHaveAttribute("role", "alert");
        expect(statusEl.textContent).toContain("复制失败");
      });
    } finally {
      document.execCommand = origExecCommand;
    }
  });

  it("V35: PixelWorldCommercialHud omits aria-live on primary link, wires aria-describedby when disabled, and formats readable Tick/Agents readout", async () => {
    runtimeMock.deriveRenderState = vi.fn((input) => {
      const base = buildTestRustRenderState(input);
      return {
        ...base,
        commercial_surface: {
          ...base.commercial_surface,
          next_action: {
            label: "Claim Starter OC",
            detail: "Starter grant",
            target_agent_id: "agent-0",
            execute_kind: "claim_starter_oc",
          },
          world_read: { tick: 12, agents: 5, routes: 1, fragments: 1, hotspots: 0 },
        },
      };
    });
    const snap = sampleSnapshot();
    snap.player_gameplay.available_actions = [
      {
        action_id: "claim_starter_oc",
        target_agent_id: "agent-0",
        label: "Claim Starter OC",
        protocol_action: "gameplay_action.submit",
        disabled_reason: null,
      },
    ];
    await renderPixelWorldHost(snap, "?test_api=1&connect=0&locale=en", "en", {
      setupCore: (hostCore) => {
        hostCore.state.lastGameplayActionFeedback = {
          kind: "gameplay_action",
          action: "claim_starter_oc",
          targetAgentId: "agent-0",
          stage: "submitted",
        };
      },
    });

    await waitFor(() => {
      const primary = document.querySelector('[data-primary-action="true"]');
      expect(primary).not.toBeNull();
      expect(primary).not.toHaveAttribute("aria-live");
      expect(primary).toHaveAttribute("aria-disabled", "true");
      expect(primary).toHaveAttribute("aria-describedby", "pixel-world-primary-action-disabled-reason");
    });
    const reasonEl = screen.getByTestId("pixel-world-primary-action-disabled-reason");
    expect(reasonEl.textContent).toContain("Action submitted; waiting for world confirmation.");

    const readout = document.querySelector(".pixel-world-readout");
    expect(readout).toHaveTextContent("Tick 12");
    expect(readout).toHaveTextContent("Agents 5");
  });

  it("V36: local_gateway enforces >=44px button touch targets and toggles role=alert on error status", () => {
    const css = readFileSync(resolve(import.meta.dirname, "./local_gateway.css"), "utf8");
    expect(css).toMatch(/button\s*\{[^}]*min-height:\s*44px;/s);
    expect(css).toMatch(/#locale-toggle\s*\{[^}]*min-width:\s*44px;[^}]*min-height:\s*44px;/s);

    const js = readFileSync(resolve(import.meta.dirname, "./local_gateway.js"), "utf8");
    expect(js).toContain('statusNode.setAttribute("role", lastStatus.error ? "alert" : "status")');
  });
});
