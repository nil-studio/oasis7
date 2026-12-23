import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const core = vi.hoisted(() => ({
  state: {},
  sendGameplayAction: vi.fn(),
  sendPromptControl: vi.fn(),
  snapshotSemanticFeedback: (value) => (value ? { ...value } : null),
}));

vi.mock("./legacy_core.js", () => core);

import { ControlProofPanel } from "./control_proof_panel.jsx";
import { DirectorSurface } from "./director_surface.jsx";
import { ReprioritizeActionForm } from "./reprioritize_action_form.jsx";
import { LiveControlStatus } from "./viewer_live_control_status.jsx";

const tr = (locale, zh, en) => (String(locale).startsWith("zh") ? zh : en);

describe("Round 9 LiveControlStatus, ReprioritizeActionForm, ControlProofPanel & DirectorSurface ergonomics", () => {
  beforeEach(() => {
    core.sendPromptControl.mockReset();
    core.state = {
      viewerProtocol: { authorityEpoch: "epoch-r9" },
      lastPromptFeedback: null,
      snapshot: {
        model: {
          agent_prompt_profiles: {
            "agent-0": {
              system_prompt_override: "keep-system",
              short_term_goal_override: "核查北极精炼微仓电池水位。",
              long_term_goal_override: "keep-long",
            },
          },
        },
      },
    };
  });

  afterEach(() => {
    cleanup();
  });

  it("renders LiveControlStatus as a CSS-positioned status-toned capsule with progressive in-flight note disclosure", () => {
    const [locale] = createSignal("zh");
    const [state, setState] = createSignal({
      controlProfile: "live",
      liveControlState: null,
      liveControlPendingRequestId: null,
    });
    render(() => <LiveControlStatus locale={locale} tr={tr} state={state()} />);
    const hud = screen.getByRole("status", { name: "Viewer 决策调度" });
    expect(hud).toHaveAttribute("data-viewer-overlay", "control-state");
    expect(hud).toHaveAttribute("data-live-control-tone", "unconfirmed");
    expect(hud.getAttribute("style")).toBeNull();
    expect(hud.querySelector("details.live-control-hud__details")).not.toBeNull();
    expect(hud.textContent).toContain("Viewer 调度状态未确认");
    expect(hud.textContent).toContain("世界作业与已在途的请求仍可能继续。");

    setState({
      controlProfile: "live",
      liveControlState: { verified: true, paused: true },
      liveControlPendingRequestId: 7,
    });
    expect(hud).toHaveAttribute("data-live-control-tone", "paused");
    expect(hud.textContent).toContain("Viewer 新决策已暂停");
    expect(hud.textContent).toContain("等待 Viewer 确认");

    setState({
      controlProfile: "live",
      liveControlState: { verified: true, paused: false },
      liveControlPendingRequestId: null,
    });
    expect(hud).toHaveAttribute("data-live-control-tone", "enabled");
    expect(hud.textContent).toContain("Viewer 新决策已启用");
  });

  it("exposes active short-term goal preview, load-to-edit action, and tactical goal preset chips in ReprioritizeActionForm", () => {
    core.sendPromptControl.mockReturnValue({
      ok: true,
      feedback: { id: 21, requestId: 88, stage: "sent" },
    });
    const action = {
      actionId: "reprioritize_short_goal",
      label: "重排短期目标",
      executeKind: "reprioritize",
      targetAgentId: "agent-0",
    };
    render(() => <ReprioritizeActionForm action={action} locale="zh" tr={tr} observeState={() => 0} />);
    const host = screen.getByTestId("viewer-reprioritize-action");
    expect(host).toHaveAttribute("data-reprioritize-open", "false");

    fireEvent.click(screen.getByTestId("viewer-available-action-reprioritize"));
    expect(host).toHaveAttribute("data-reprioritize-open", "true");

    const preview = screen.getByTestId("reprioritize-current-goal");
    expect(preview.textContent).toContain("核查北极精炼微仓电池水位。");

    fireEvent.click(screen.getByTestId("reprioritize-load-current"));
    const input = screen.getByLabelText("替代短期目标");
    expect(input.value).toBe("核查北极精炼微仓电池水位。");

    const chips = screen.getAllByTestId("reprioritize-preset-chip");
    expect(chips).toHaveLength(3);
    fireEvent.click(chips[0]);
    expect(input.value).toContain("优先核查并补足当前微仓供电与备用电池缺口。");

    fireEvent.click(screen.getByRole("button", { name: "应用新目标" }));
    expect(core.sendPromptControl).toHaveBeenCalledWith("apply", {
      agentId: "agent-0",
      shortTermGoal: "优先核查并补足当前微仓供电与备用电池缺口。",
      systemPrompt: "keep-system",
      longTermGoal: "keep-long",
    });
  });

  it("collapses empty secondary audit grids and localizes default unavailable reason in ControlProofPanel while auto-opening when evidence exists", () => {
    const emptyProof = {
      intent: "抢修北极精炼微仓供电回路",
      intentId: "intent-empty-1",
      agentId: "agent-0",
      primaryNextStep: "inspect_depot_power",
      agency: {},
    };
    const view = render(() => <ControlProofPanel proof={emptyProof} locale="zh" tr={tr} />);
    const panel = screen.getByTestId("control-proof-panel");
    expect(panel).toHaveAttribute("data-proof-status", "unavailable");
    expect(panel.textContent).toContain("正在等待运行时提交权威回执。");
    expect(panel.textContent).not.toContain("waiting for a committed runtime receipt");
    const details = within(panel).getByTestId("control-proof-audit-details");
    expect(details.open).toBe(false);
    view.unmount();

    const populatedProof = {
      ...emptyProof,
      agency: {
        memory_corrections: [
          {
            agent_id: "agent-0",
            correction_id: "corr-1",
            status: "accepted",
            reason: "owner_correction",
            memory_revision: 2,
          },
        ],
      },
    };
    render(() => <ControlProofPanel proof={populatedProof} locale="zh" tr={tr} />);
    const openDetails = screen.getByTestId("control-proof-audit-details");
    expect(openDetails.open).toBe(true);
  });

  it("localizes DirectorSurface Chinese badges and readable selection and dismisses via Escape key", () => {
    const exitSpy = vi.fn();
    let listener = null;
    let mode = "director";
    const controller = {
      subscribe: (fn) => {
        listener = fn;
        return () => { listener = null; };
      },
      getState: () => ({
        mode,
        status: "active",
        capability: { issuer: "runtime-authority", expiresAtUnixMs: 1_760_000_000_000 },
      }),
      exit: () => {
        exitSpy();
        mode = "player";
        listener?.();
      },
    };
    const directorCore = {
      state: {
        worldId: "world-oasis7-alpha",
        logicalTime: 12,
        eventSeq: 28,
        selectedKind: "agent",
        selectedId: "agent-0",
        recentEvents: [{ id: 1 }, { id: 2 }],
        snapshot: {
          time: 12,
          model: {
            agents: { "agent-0": { id: "agent-0", name: "中继巡检员 0 号" } },
            locations: { "loc-0": { id: "loc-0", name: "北极精炼微仓" } },
          },
        },
      },
    };
    const stage = document.createElement("section");
    stage.id = "viewer-stage-panel";
    stage.tabIndex = -1;
    document.body.appendChild(stage);

    render(() => <DirectorSurface locale={() => "zh"} controller={controller} core={directorCore} />);
    const surface = document.getElementById("viewer-director-panel");
    expect(surface).not.toBeNull();
    expect(surface.textContent).toContain("服务器已核验");
    expect(surface.textContent).toContain("行动体 · 中继巡检员 0 号 (agent-0)");
    expect(surface.textContent).toContain("行动体 1");
    expect(surface.textContent).toContain("地点 1");
    expect(surface.textContent).toContain("近期事件 2");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(exitSpy).toHaveBeenCalledTimes(1);
    expect(document.getElementById("viewer-director-panel")).toBeNull();
    stage.remove();
  });
});
