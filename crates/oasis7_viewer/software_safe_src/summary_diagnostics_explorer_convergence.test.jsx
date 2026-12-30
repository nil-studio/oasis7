import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fireEvent, render, screen, within } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { tr } from "./viewer_i18n.js";
import * as core from "./legacy_core.js";
import { ControlProofPanel } from "./control_proof_panel.jsx";
import {
  AttractionAndProgressionProofSections,
  CapabilityEconomicsDisclosureSection,
  RuntimeTransportAndExecutionLanes,
  isPublishedProofSlot,
  summarizeRendererLabel,
} from "./viewer_summary_diagnostics_sections.jsx";
import { WorldDiagnosticsSection } from "./viewer_world_diagnostics_section.jsx";
import { PixelWorldWorldViewExplorer } from "./pixel_world_world_view_explorer.jsx";

describe("Round 37 World Summary, Runtime Diagnostics & Spatial Explorer convergence", () => {
  it("collapses unpublished Gameplay Proof & Capability Economics walls while auto-opening sections with live runtime evidence", () => {
    expect(isPublishedProofSlot("等待玩家导致的世界变化")).toBe(false);
    expect(isPublishedProofSlot("waiting for new option")).toBe(false);
    expect(isPublishedProofSlot("unverified")).toBe(false);
    expect(isPublishedProofSlot("not published")).toBe(false);
    expect(isPublishedProofSlot("Switch from stalled smelter build to material recovery")).toBe(true);

    const unpublishedGameplay = {
      attractionProof: {
        verdict: "progression_pass_but_attraction_weak",
        whatICaused: "等待玩家导致的世界变化",
        newOption: "等待新选择",
        whyContinue: "等待下一分支",
        waitingCost: "等待 / 未验证：尚未发布等待成本",
        recovery: "等待恢复路径",
      },
      agencyMoves: {
        interrupt: "未验证",
        reprioritize: "未验证",
        correction: "等待替代意图",
        handoff: "等待新旧意图交接",
      },
      progressionProof: {
        firstWinGoal: "待发布",
        playerAction: "待提交",
        worldChange: "待回执",
        antiGrind: "等待 leverage_class / anti-grind truth",
      },
      matureWorldContinuation: {
        dependencyStatus: "unverified",
        recoveryPath: "恢复可行性未知：缺少当前权威证据",
        recoveryOptionComparisons: [],
      },
      economicSurface: {
        input: "待发布",
        output: "待发布",
        unlockedValue: "待发布",
        repairAction: "待发布",
        nextValue: "待发布",
      },
    };

    const view = render(() => (
      <div>
        <ControlProofPanel proof={{ intent: null, intentId: null, agency: {} }} locale="zh" tr={tr} />
        <AttractionAndProgressionProofSections gameplay={unpublishedGameplay} locale="zh" />
        <CapabilityEconomicsDisclosureSection gameplay={unpublishedGameplay} locale="zh" />
      </div>
    ));

    expect(screen.getByTestId("control-proof-primary-details").open).toBe(false);
    expect(screen.getByTestId("gameplay-proof-attraction").open).toBe(false);
    expect(screen.getByTestId("gameplay-proof-agency").open).toBe(false);
    expect(screen.getByTestId("gameplay-proof-first-win").open).toBe(false);
    expect(screen.getByTestId("gameplay-proof-continuation").open).toBe(false);
    expect(screen.getByTestId("gameplay-proof-economics").open).toBe(false);
    expect(view.container.textContent).toContain("推进达标 · 首局反馈偏弱");
    expect(view.container.textContent).not.toContain("TASK-GAME-076");
    view.unmount();

    const publishedGameplay = {
      ...unpublishedGameplay,
      agencyMoves: {
        ...unpublishedGameplay.agencyMoves,
        reprioritize: "从停滞熔炉切换至原料抢修回路",
      },
      economicSurface: {
        ...unpublishedGameplay.economicSurface,
        input: "铁矿石 ×12 · 电力 18",
        output: "铁锭 ×6",
      },
    };
    render(() => (
      <div>
        <ControlProofPanel proof={{ intent: "发运合金板", intentId: "intent-9", agentId: "agent-0", agency: {} }} locale="en" tr={tr} />
        <AttractionAndProgressionProofSections gameplay={publishedGameplay} locale="en" />
        <CapabilityEconomicsDisclosureSection gameplay={publishedGameplay} locale="en" />
      </div>
    ));

    expect(screen.getByTestId("control-proof-primary-details").open).toBe(true);
    expect(screen.getByTestId("gameplay-proof-attraction").open).toBe(false);
    expect(screen.getByTestId("gameplay-proof-agency").open).toBe(true);
    expect(within(screen.getByTestId("gameplay-proof-agency")).getByText("1/4 published")).toBeInTheDocument();
    expect(screen.getByTestId("gameplay-proof-economics").open).toBe(true);
    expect(within(screen.getByTestId("gameplay-proof-economics")).getByText("2/5 published")).toBeInTheDocument();
  });

  it("summarizes verbose ANGLE/GPU strings, localizes runtime guest/unbound telemetry, and folds Execution Lanes raw JSON", () => {
    expect(
      summarizeRendererLabel(
        "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)",
        "zh",
      ),
    ).toBe("WebGL (SwiftShader)");

    const mockState = {
      wsUrl: "ws://127.0.0.1:5011/",
      viewerReason: "direct_viewer_entry",
      renderer: "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)",
      controlProfile: "playback",
    };
    const debugCtx = {
      provider_mode: "openclaw_local_http",
      execution_mode: "real_llm",
      environment_class: "hosted_staging",
      observation_schema_version: "obs_v2",
      action_schema_version: "act_v2",
      agent_profile: "industrial_operator_v1",
      fallback_reason: null,
      provider_check_status: "healthy",
      provider_check_source: "runtime_live",
      provider_check_fallback_reason: null,
    };

    const view = render(() => (
      <RuntimeTransportAndExecutionLanes
        locale={() => "zh"}
        state={mockState}
        selectedDebugContext={() => debugCtx}
      />
    ));

    expect(view.container.textContent).toContain("连接：ws://127.0.0.1:5011/");
    expect(view.container.textContent).toContain("渲染：WebGL (SwiftShader)");
    expect(view.container.textContent).toContain("控制模式：回放只读");
    expect(view.container.textContent).toContain("无降级回退");
    expect(screen.getByTestId("diagnostics-transport-raw").open).toBe(false);
    expect(screen.getByTestId("execution-lane-raw-disclosure").open).toBe(false);
    view.unmount();

    core.state.auth.available = false;
    core.state.auth.boundAgentId = null;
    core.state.auth.runtimeStatus = "guest";
    core.state.auth.sessionEpoch = null;
    core.state.auth.playerId = null;

    const diagZh = render(() => (
      <WorldDiagnosticsSection
        locale={() => "zh"}
        authSurface={() => core.buildAuthSurfaceModel()}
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
    expect(diagZh.container.textContent).toContain("绑定行动体：未绑定");
    expect(diagZh.container.textContent).toContain("运行时：访客只读");
    expect(diagZh.container.textContent).not.toContain("纪元 -");
    expect(screen.getByTestId("diagnostics-auth-telemetry").open).toBe(false);
    diagZh.unmount();
  });

  it("unifies 行动体 terminology, surfaces Object Inspection above the entity list, filters by category pills, and folds raw cm coordinates", () => {
    const onSelect = vi.fn();
    const viewData = {
      source_cut: "cut-7",
      world_bounds: { width_cm: "6400000", depth_cm: "4800000" },
      completeness: "complete",
      entities: [
        {
          kind: "agent",
          entity_id: "agent-0",
          label: "旗舰巡检官 0 号",
          position: { x_cm: "3150000", y_cm: "2240000", z_cm: "0" },
          provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-7" },
        },
        {
          kind: "location",
          entity_id: "loc-0",
          label: "北极中央枢纽",
          position: { x_cm: "3100000", y_cm: "2200000", z_cm: "0" },
          provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-7" },
        },
        {
          kind: "factory",
          entity_id: "mod-smelter-1",
          label: "电弧精炼炉一号阵列",
          position: { x_cm: "3140000", y_cm: "2235000", z_cm: "0" },
          provenance: { geometry_source: "location_derived", freshness: "current", valid_at_source_cut: "cut-7" },
        },
      ],
      relations: [],
    };

    const view = render(() => (
      <PixelWorldWorldViewExplorer
        locale="zh"
        state={{ view: viewData }}
        onSelect={onSelect}
      />
    ));

    expect(view.container.textContent).not.toContain("智能体");
    expect(screen.getByTestId("exploration-kind-breakdown")).toHaveTextContent("1 行动体 · 1 地点 · 1 设施");
    expect(view.container.textContent).toContain("31.5, 22.4 km");

    // Click entity -> Object Inspection appears ABOVE the entity <ul>
    fireEvent.click(screen.getByRole("button", { name: "旗舰巡检官 0 号" }));
    const inspector = screen.getByRole("region", { name: "对象检查" });
    const list = screen.getByRole("list", { name: "获准对象与重叠候选" });
    expect(
      Boolean(inspector.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING),
    ).toBe(true);
    expect(screen.getByTestId("inspector-raw-cm-disclosure").open).toBe(false);
    expect(inspector).toHaveTextContent("世界位置: X 31.5 km · Y 22.4 km");

    // Filter by Facilities
    const facilityPill = screen.getByTestId("exploration-kind-filter-factory");
    fireEvent.click(facilityPill);
    expect(facilityPill).toHaveAttribute("aria-pressed", "true");
    expect(within(list).getAllByRole("listitem")).toHaveLength(1);
    expect(within(list).getByRole("button", { name: "电弧精炼炉一号阵列" })).toBeInTheDocument();

    // Verify CSS positioning & sticky scroll-margin guard
    const panelsCss = readFileSync(resolve(import.meta.dirname, "../viewer_terminal_shell_panels.css"), "utf8");
    expect(panelsCss).toMatch(/\[data-viewer-overlay="world-hud"\]\s*>\s*\.pixel-world-exploration-disclosure\s*\{\s*top:\s*120px;/);
    expect(panelsCss).toMatch(/#viewer-gameplay-details,\s*#viewer-diagnostics-panel\s*\{\s*scroll-margin-top:\s*56px;/);
  });

  it("localizes Chinese attraction, progression, and recovery assessment display strings and pluralizes English published entities", async () => {
    const { pixelWorldSparseScenePresentation } = await import("./pixel_world_presentation.js");
    expect(pixelWorldSparseScenePresentation({ agents: 1, locations: 1 }, "en").entities)
      .toBe("Published entities: 1 agent · 1 location");
    expect(pixelWorldSparseScenePresentation({ agents: 2, locations: 0 }, "en").entities)
      .toBe("Published entities: 2 agents · 0 locations");
    expect(pixelWorldSparseScenePresentation({ agents: 1, locations: 1 }, "zh").entities)
      .toBe("已发布实体：1 个 Agent · 1 个地点");

    const liveSmokeGameplay = {
      attractionProof: {
        verdict: "progression_pass_but_attraction_weak",
        whatICaused: "等待玩家导致的世界变化",
        newOption: "throughput_only",
        whyContinue: "Advance 1-2 more times and watch whether the line stays stable, stalls, or recovers into repeatable output.",
        waitingCost: "repeat=1 · grind_only",
        recovery: "Repair: unknown · Select an owned Agent to inspect personal capability. / Rebuild: unknown · Select an owned Agent to inspect personal capability.",
      },
      agencyMoves: {
        interrupt: "available",
        reprioritize: "unavailable",
        correction: null,
        handoff: null,
      },
      progressionProof: {
        firstWinGoal: null,
        playerAction: null,
        worldChange: null,
        antiGrind: "throughput_only · repeat=1 · grind_only",
        leverageVerdict: "throughput_only",
      },
      matureWorldContinuation: {
        dependencyStatus: "unverified",
        recoveryAssessments: [
          { kind: "repair", status: "unknown", reasonCode: "spectator_has_no_personal_capability" },
          { kind: "rebuild", status: "blocked", reasonCode: "canonical_recipe_admission_rejected" },
        ],
        recoveryOptions: "Repair: unknown · Select an owned Agent to inspect personal capability. / Rebuild: blocked · Current rules or resources block this recipe run.",
        recoveryPath: "Repair: unknown · Select an owned Agent to inspect personal capability. / Rebuild: blocked · Current rules or resources block this recipe run.",
        recoveryOptionComparisons: [],
      },
    };

    const view = render(() => (
      <AttractionAndProgressionProofSections gameplay={liveSmokeGameplay} locale="zh" />
    ));

    const text = view.container.textContent;
    expect(text).toContain("只从权威玩法快照派生首局吸引力证据");
    expect(text).toContain("反刷杠杆");
    expect(text).toContain("仅产能扩充");
    expect(text).toContain("再推进 1–2 步，观察产线是保持稳定、发生停滞还是恢复为可持续产出。");
    expect(text).toContain("重复 1 次 · 纯重复刷取");
    expect(text).toContain("修复：待确认 · 请先选中归属你的 Agent 以核查个人恢复能力。");
    expect(text).toContain("重建：受阻 · 当前规则或资源条件阻碍该配方排产。");
    expect(text).not.toContain("canonical player_gameplay");
    expect(text).not.toContain("Select an owned Agent to inspect personal capability.");
    expect(text).not.toContain("Advance 1-2 more times");
  });
});
