import { describe, expect, it } from "vitest";
import { createViewerFeedbackModule } from "./viewer_feedback_module.js";

function createModule(state) {
  return createViewerFeedbackModule({
    clone: (value) => (value == null ? value : JSON.parse(JSON.stringify(value))),
    feedbackBadgeClass: () => "feedback-badge",
    hostedActionPolicy: () => null,
    isAgentVisibleToCurrentSession: () => true,
    isLocaleZh: (locale) => String(locale || "").startsWith("zh"),
    localeText: (locale, zh, en) => (String(locale || "").startsWith("zh") ? zh : en),
    state,
  });
}

describe("bilingual gameplay snapshot projection (#11341)", () => {
  it("localizes canonical runtime English goals, hints, blockers, and industrial actions into Chinese while keeping English verbatim", () => {
    const state = {
      uiLocale: "zh",
      auth: { available: true, boundAgentId: "agent-0", registrationStatus: "registered" },
      snapshot: {
        model: {
          agents: { "agent-0": { id: "agent-0" } },
          locations: { "hub-0": { id: "hub-0" } },
        },
        player_gameplay: {
          stage_id: "post_onboarding",
          stage_status: "blocked",
          goal_id: "post_onboarding.recover_capability",
          goal_kind: "recover_capability",
          goal_title: "Recover sustainable capability",
          objective: "Recover the blocked line or capability chain instead of repeating one-off actions.",
          progress_detail: "Stage progress: you are in the management phase, but the primary line is blocked.",
          progress_percent: 68,
          blocker_kind: "material_shortage",
          blocker_detail: "factory=factory.smelter.mk1",
          next_step_hint: "Replenish upstream materials, then advance again to confirm the line resumes.",
          resume_anchor: "Recover sustainable capability (post_onboarding.recover_capability)",
          causality_kind: "world_constraint",
          causality_detail: "current goal is blocked by material_shortage",
          available_actions: [
            {
              action_id: "request_snapshot",
              label: "Refresh gameplay snapshot",
              protocol_action: "request_snapshot",
            },
            {
              action_id: "advance_step",
              label: "Advance 1 step",
              protocol_action: "live_control.step",
            },
            {
              action_id: "build_factory_smelter_mk1",
              label: "Queue Smelter MK1 construction",
              protocol_action: "gameplay_action.submit",
              target_agent_id: "agent-0",
            },
            {
              action_id: "schedule_recipe_smelter_iron_ingot",
              label: "Queue iron ingot run (Data estimate only (simulator advisory; non-authoritative): 2)",
              protocol_action: "gameplay_action.submit",
              target_agent_id: "agent-0",
            },
            {
              action_id: "chat_first_agent",
              label: "Send one chat/command to the first available agent",
              protocol_action: "agent_chat",
              target_agent_id: "agent-0",
              disabled_reason: "claim starter OC before using LLM/agent chat for this Agent",
            },
          ],
        },
      },
    };

    const mod = createModule(state);
    const zh = mod.buildGameplaySummary("zh");
    const en = mod.buildGameplaySummary("en");

    expect(zh.goalTitle).toBe("恢复可持续能力");
    expect(zh.objective).toBe("优先恢复受阻产线或能力链，而不是重复一次性操作。");
    expect(zh.progressDetail).toBe("阶段进度：已进入经营阶段，但主生产线当前受阻。");
    expect(zh.blockerDetail).toBe("受阻设施：factory.smelter.mk1");
    expect(zh.nextStepHint).toBe("请先补充上游原料，再推进世界以确认产线恢复运转。");
    expect(zh.executionCauseDetail).toBe("当前目标因 material_shortage 受阻");
    expect(zh.resumeAnchor).toBe("恢复可持续能力 (post_onboarding.recover_capability)");
    expect(zh.availableActions.map((a) => a.label)).toEqual([
      "刷新玩法快照",
      "推进 1 步",
      "排队建造一型冶炼炉",
      "排产铁锭冶炼批次（数据消耗预估（模拟器参考，非权威）：2）",
      "向首个可用 Agent 发送对话或指令",
    ]);
    expect(zh.availableActions[4].disabledReason).toBe("为该 Agent 发送对话前，请先领取初始 OC");

    // Recommended action priority remains locale-invariant
    expect(zh.recommendedAction?.actionId).toBe(en.recommendedAction?.actionId);

    // English mode retains exact canonical English strings with zero CJK characters
    expect(en.goalTitle).toBe("Recover sustainable capability");
    expect(en.nextStepHint).toBe("Replenish upstream materials, then advance again to confirm the line resumes.");
    expect(JSON.stringify(en)).not.toMatch(/[\u3400-\u9fff]/);
  });

  it("localizes sub-goals and industrial progression goals symmetrically across zh and en", () => {
    const cases = [
      ["first_session_loop.configure_llm_access", "create_first_world_feedback", "llm_required", "执行玩法前请先配置模型访问"],
      ["first_session_loop.recover_runtime_sync", "create_first_world_feedback", "runtime_sync_unavailable", "恢复已确认运行时同步"],
      ["post_onboarding.start_factory_run", "start_factory_run", null, "启动首次工厂生产"],
      ["post_onboarding.turn_material_flow_into_output", "turn_material_flow_into_output", null, "将物料流转化为实际产出"],
      ["post_onboarding.stabilize_first_line_after_output", "stabilize_first_line", null, "将首次产出巩固为韧性产线"],
    ];

    for (const [goalId, goalKind, blockerKind, expectedZh] of cases) {
      const state = {
        uiLocale: "zh",
        snapshot: {
          model: { agents: { "agent-0": { id: "agent-0" } }, locations: { "hub-0": { id: "hub-0" } } },
          player_gameplay: {
            goal_id: goalId,
            goal_kind: goalKind,
            blocker_kind: blockerKind,
            goal_title: "English default title",
            objective: "English default objective",
          },
        },
      };
      const mod = createModule(state);
      const zh = mod.buildGameplaySummary("zh");
      expect(zh.goalTitle).toBe(expectedZh);
      expect(zh.objective).toMatch(/[\u4e00-\u9fff]/);

      // CJK-published goal_title does not leak into English mode
      state.snapshot.player_gameplay.goal_title = expectedZh;
      state.snapshot.player_gameplay.objective = zh.objective;
      const en = mod.buildGameplaySummary("en");
      expect(en.goalTitle).not.toMatch(/[\u3400-\u9fff]/);
      expect(en.objective).not.toMatch(/[\u3400-\u9fff]/);
    }
  });

  it("formats structured { code, params } gameplay messages and typed numeric counts across zh and en (#11419)", async () => {
    const { SHARED_GAMEPLAY_I18N_CATALOG } = await import("./shared_gameplay_i18n_catalog.js");
    const {
      formatStructuredGameplayMessage,
      localizeGameplayActionCopy,
      localizeSharedBlockerLabel,
      localizeSharedCausalityLabel,
    } = await import("./viewer_gameplay_snapshot_i18n.js");

    for (const [actionId, [zhExpected, enExpected]] of Object.entries(SHARED_GAMEPLAY_I18N_CATALOG.actionLabelsById)) {
      expect(localizeGameplayActionCopy({ actionId, label: enExpected }, "zh").label).toBe(zhExpected);
      expect(localizeGameplayActionCopy({ actionId, label: zhExpected }, "en").label).toBe(enExpected);
    }
    expect(localizeSharedBlockerLabel("material_shortage", "zh")).toBe("物料不足");
    expect(localizeSharedBlockerLabel("material_shortage", "en")).toBe("Missing Material");
    expect(localizeSharedCausalityLabel("world_constraint", "zh")).toBe("世界约束");
    expect(localizeSharedCausalityLabel("world_constraint", "en")).toBe("World Constraint");

    expect(
      formatStructuredGameplayMessage("zh", {
        code: "commissioning_break_even_uses",
        params: { uses: 1 },
      }),
    ).toBe("预计完成 1 次服务调用后收回投产成本");
    expect(
      formatStructuredGameplayMessage("en", {
        code: "commissioning_break_even_uses",
        params: { uses: 1 },
      }),
    ).toBe("Projected commissioning break-even after 1 service use");
    expect(
      formatStructuredGameplayMessage("en", {
        projected_commissioning_service_uses: 4,
      }),
    ).toBe("Projected commissioning break-even after 4 service uses");

    expect(
      formatStructuredGameplayMessage("en", { wait_ticks: 1 }),
    ).toBe("Wait 1 tick before retrying");
    expect(
      formatStructuredGameplayMessage("en", { wait_ticks: 3 }),
    ).toBe("Wait 3 ticks before retrying");
    expect(
      formatStructuredGameplayMessage("zh", { wait_ticks: 3 }),
    ).toBe("预计还需等待 3 个世界时刻");

    const structuredActionZh = localizeGameplayActionCopy(
      {
        actionId: "schedule_recipe_smelter_iron_ingot",
        label: "Queue iron ingot run",
        estimated_data_cost: 12,
        disabled_reason_payload: {
          code: "electricity_shortage",
          params: { need: 15, have: 4 },
        },
      },
      "zh",
    );
    expect(structuredActionZh.label).toBe("排产铁锭冶炼批次（数据消耗预估（模拟器参考，非权威）：12）");
    expect(structuredActionZh.disabledReason).toBe("电力不足：需要 15，当前可用 4");

    const structuredActionEn = localizeGameplayActionCopy(
      {
        actionId: "schedule_recipe_smelter_iron_ingot",
        label: "排产铁锭冶炼批次",
        estimated_data_cost: 12,
        disabled_reason_payload: {
          code: "electricity_shortage",
          params: { need: 15, have: 4 },
        },
      },
      "en",
    );
    expect(structuredActionEn.label).toBe("Queue iron ingot run (Data estimate only (simulator advisory; non-authoritative): 12)");
    expect(structuredActionEn.disabledReason).toBe("Insufficient electricity: need 15, have 4");
  });
});
