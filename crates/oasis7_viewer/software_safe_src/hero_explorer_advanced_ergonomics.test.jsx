import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as core from "./legacy_core.js";
import { PixelWorldWorldViewExplorer } from "./pixel_world_world_view_explorer.jsx";
import { readExpandedCss } from "./test_support/read_expanded_css.js";
import { InteractionAdvancedPanels } from "./viewer_interaction_advanced_panels.jsx";
import {
  installViewerRouteController,
  jumpToWorldSummarySection,
} from "./viewer_navigation.jsx";
import { CalloutCard, InlineHelpTip, PanelSection, FeedbackCard } from "./viewer_ui_cards.jsx";
import { WorldStageHero } from "./viewer_world_stage_hero.jsx";

describe("Round 8 World Summary, Spatial Explorer & Advanced Prompt ergonomics", () => {
  afterEach(() => {
    cleanup();
    window.location.hash = "";
    document.body.innerHTML = "";
  });

  it("isolates occluded stage HUD overlays when World Summary is open and supports Gameplay / Diagnostics quick-jump navigation", async () => {
    const css = await readExpandedCss("viewer_terminal_shell.css");
    expect(css).toMatch(
      /body:has\(#viewer-gameplay-details\[open\]\)\s*\[data-viewer-overlay="feed"\][\s\S]*?visibility:\s*hidden/i,
    );
    expect(css).toMatch(
      /body:has\(#viewer-diagnostics-panel\[open\]\)\s*\[data-viewer-overlay="cinematic-entry"\][\s\S]*?visibility:\s*hidden/i,
    );

    const overlay = document.createElement("div");
    overlay.setAttribute("data-viewer-overlay", "world-summary");
    overlay.innerHTML = `
      <div class="world-summary-overlay__toolbar"></div>
      <details id="viewer-gameplay-details"><summary>Gameplay</summary></details>
      <details id="viewer-diagnostics-panel"><summary>Diagnostics</summary></details>
    `;
    document.body.appendChild(overlay);
    const gameplay = document.getElementById("viewer-gameplay-details");
    const diagnostics = document.getElementById("viewer-diagnostics-panel");

    jumpToWorldSummarySection("diagnostics");
    expect(gameplay.open).toBe(true);
    expect(diagnostics.open).toBe(true);
    expect(window.location.hash).toBe("#viewer-diagnostics-panel");
    expect(document.activeElement).toBe(diagnostics.querySelector("summary"));

    overlay.scrollTop = 240;
    jumpToWorldSummarySection("gameplay");
    expect(gameplay.open).toBe(true);
    expect(overlay.scrollTop).toBe(0);
    expect(window.location.hash).toBe("#viewer-gameplay-details");
    expect(document.activeElement).toBe(gameplay.querySelector("summary"));
  });

  it("supports header Close, Escape dismissal, search quick-clear, and km/m metric position in Spatial World Explorer", () => {
    const stopController = installViewerRouteController();
    try {
      const view = render(() => (
        <details class="pixel-world-exploration-disclosure" open>
          <summary>探索世界</summary>
          <div class="pixel-world-exploration-panel">
            <PixelWorldWorldViewExplorer
              locale="zh"
              state={{
                view: {
                  source_cut: "cut-12",
                  completeness: "complete",
                  world_bounds: { width_cm: "10000000", depth_cm: "5000000", height_cm: "1000000" },
                  entities: [
                    {
                      kind: "factory",
                      entity_id: "fac-1",
                      label: "一号电弧熔炼炉",
                      position: { x_cm: "3150000", y_cm: "2240000", z_cm: "0" },
                      provenance: { geometry_source: "location_derived", freshness: "current", valid_at_source_cut: "cut-12" },
                    },
                  ],
                  relations: [
                    {
                      relation_id: "r-1",
                      kind: "logistics_route",
                      label: "精炼矿石补给线",
                      status: "active",
                      freshness: "current",
                      valid_at_source_cut: "cut-12",
                      from: { kind: "factory", id: "fac-1" },
                      to: { kind: "factory", id: "fac-1" },
                    },
                  ],
                },
              }}
              onSelect={vi.fn()}
            />
          </div>
        </details>
      ));

      const disclosure = view.container.querySelector(".pixel-world-exploration-disclosure");
      const input = view.container.querySelector(".pixel-world-exploration form input");
      expect(view.queryByTestId("exploration-search-clear")).not.toBeInTheDocument();

      fireEvent.input(input, { target: { value: "熔炼" } });
      const clearBtn = view.getByTestId("exploration-search-clear");
      fireEvent.click(clearBtn);
      expect(input.value).toBe("");
      expect(document.activeElement).toBe(input);

      fireEvent.click(screen.getByRole("button", { name: "一号电弧熔炼炉", exact: true }));
      expect(view.getByTestId("inspector-metric-position")).toHaveTextContent(
        "世界位置: X 31.5 km · Y 22.4 km",
      );
      expect(view.container.querySelector(".pixel-world-entity-inspection")).toHaveTextContent(
        "显示坐标: 3150000, 2240000, 0 cm",
      );

      fireEvent.keyDown(window, { key: "Escape" });
      expect(disclosure.open).toBe(false);
      expect(document.activeElement).toBe(disclosure.querySelector("summary"));

      disclosure.open = true;
      fireEvent.click(view.getByTestId("exploration-disclosure-close"));
      expect(disclosure.open).toBe(false);
      expect(document.activeElement).toBe(disclosure.querySelector("summary"));
    } finally {
      stopController();
    }
  });

  it("localizes Chinese prompt & asset badges, preserves English state badge contract, and resets dirty prompt drafts without losing chat draft dirty state", () => {
    core.state.selectedKind = "agent";
    core.state.selectedId = "agent-0";
    core.state.snapshot = {
      model: {
        agents: { "agent-0": { id: "agent-0", name: "中继巡检员 0 号" } },
        locations: {},
        agent_prompt_profiles: {
          "agent-0": {
            agent_id: "agent-0",
            version: 2,
            updated_at_tick: 10,
            updated_by: "player-one",
            system_prompt_override: "保持工业微仓稳定供电。",
            short_term_goal_override: "核查电池水位。",
            long_term_goal_override: "建立稳定合金产线。",
          },
        },
      },
    };
    core.syncAgentInteractionDrafts(true);
    core.state.chatDraft = { agentId: "agent-0", message: "待发送聊天消息", dirty: true };

    const [locale, setLocale] = createSignal("zh");
    const [overridesOpen, setOverridesOpen] = createSignal(false);

    const view = render(() => (
      <InteractionAdvancedPanels
        locale={locale}
        PanelSection={PanelSection}
        FeedbackCard={FeedbackCard}
        promptVersionState={() => ({
          currentVersion: 2,
          nextRollbackTargetVersion: 1,
          restoredFromVersion: null,
          summary: "当前生效 prompt 版本是 v2。",
          detail: "回滚输入框默认指向下一次目标 v1。",
        })}
        promptOverridesVisible={overridesOpen}
        promptSettingsSummary={() => "高级提示词说明"}
        canControlSelectedAgent={() => true}
        promptSettingsButtonLabel={() => "展开提示词覆盖"}
        promptControlsEnabled={() => true}
        promptControlDisabledReason={() => ""}
        authSurface={() => ({ capabilities: { prompt_control: { enabled: true } } })}
        promptFeedback={() => null}
        promptFeedbackDisplay={() => null}
        promptRecoveryRequired={() => false}
        mainTokenTransferCapability={() => ({ enabled: false })}
        assetLaneStatusText={() => "仅预览"}
        mainTokenTransferPolicy={() => null}
        assetLaneDetail={() => "仅做预览"}
      />
    ));

    const advPanel = view.container.querySelector(".command-surface__advanced-panel");
    const assetPanel = view.container.querySelector(".command-surface__asset-panel");
    expect(within(advPanel).getByText("生效版本 v2")).toBeInTheDocument();
    expect(within(advPanel).getByText("回滚目标 v1")).toBeInTheDocument();
    expect(within(advPanel).getByText("默认收起")).toBeInTheDocument();
    expect(within(assetPanel).getByText("主代币转账: 仅预览")).toBeInTheDocument();
    expect(within(assetPanel).getByText("认证要求: 未配置")).toBeInTheDocument();
    expect(within(assetPanel).getByText("开放状态: 未配置")).toBeInTheDocument();

    setLocale("en");
    expect(within(advPanel).getByText("state=hidden_by_default")).toBeInTheDocument();

    setLocale("zh");
    setOverridesOpen(true);
    expect(view.queryByTestId("prompt-dirty-banner")).not.toBeInTheDocument();

    const shortTextarea = view.container.querySelector("#prompt-short");
    expect(shortTextarea.value).toBe("核查电池水位。");
    fireEvent.input(shortTextarea, { target: { value: "临时修改后的短期目标" } });
    expect(core.state.promptDraft.dirty).toBe(true);
    expect(view.getByTestId("prompt-dirty-banner")).toHaveTextContent("未应用草稿修改");

    fireEvent.click(view.getByTestId("prompt-reset-draft"));
    expect(core.state.promptDraft.dirty).toBe(false);
    expect(shortTextarea.value).toBe("核查电池水位。");
    expect(view.queryByTestId("prompt-dirty-banner")).not.toBeInTheDocument();
    expect(core.state.chatDraft.dirty).toBe(true);
    expect(core.state.chatDraft.message).toBe("待发送聊天消息");
  });

  it("binds WorldStageHero progressbar aria-valuenow and fill width to numeric progressPercent including 0%", () => {
    const [rev, setRev] = createSignal(0);
    core.state.uiLocale = "zh";
    core.state.selectedKind = "agent";
    core.state.selectedId = "agent-0";
    core.state.selectedObject = { id: "agent-0", name: "中继巡检员 0 号" };
    core.state.snapshot = {
      model: { agents: { "agent-0": { id: "agent-0", name: "中继巡检员 0 号" } }, locations: {} },
      player_gameplay: { goal_title: "恢复供电", stage_status: "in_progress", progress_percent: 45 },
    };

    const view = render(() => (
      <WorldStageHero
        observeViewerStateRevision={() => rev()}
        CalloutCard={CalloutCard}
        EmptyEntityRecoveryCard={() => null}
        InlineHelpTip={InlineHelpTip}
        ViewerEntryMenu={() => null}
        connectionStatusLabel={() => "在线"}
        gameplayProgressLabel={(pct) => `进度 ${pct}%`}
        renderGameplayAction={() => {}}
      />
    ));

    const bar = view.getByRole("progressbar", { name: "阶段进度" });
    expect(bar).toHaveAttribute("aria-valuenow", "45");
    expect(bar.querySelector(".gameplay-progress-meter__fill").style.width).toBe("45%");
    expect(view.container.querySelector(".stage-hero__selection")).toHaveTextContent("中继巡检员 0 号 · 行动体");

    core.state.snapshot = {
      ...core.state.snapshot,
      player_gameplay: { goal_title: "恢复供电", stage_status: "in_progress", progress_percent: 0 },
    };
    setRev((n) => n + 1);
    expect(bar).toHaveAttribute("aria-valuenow", "0");
    expect(bar.querySelector(".gameplay-progress-meter__fill").style.width).toBe("0%");
  });
});
