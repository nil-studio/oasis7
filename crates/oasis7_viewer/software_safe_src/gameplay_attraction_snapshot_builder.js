import {
  BASE_MODEL,
  BASE_PLAYER_GAMEPLAY,
  TASK_GAME_076_SCENARIO_VERSION,
} from "./gameplay_attraction_fixture_data.js";

export function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

export function buildTaskGame076ScenarioSnapshot({ variant = "attraction_evidence", overrides = {} } = {}) {
  const snapshot = {
    time: 12,
    config: {
      space: {
        width_cm: 10_000_000,
        depth_cm: 5_000_000,
        height_cm: 1_000_000,
      },
    },
    model: clone(BASE_MODEL),
    player_gameplay: clone(BASE_PLAYER_GAMEPLAY),
    task_game_076_scenario: {
      version: TASK_GAME_076_SCENARIO_VERSION,
      variant,
      provenance: "viewer_fixture_only",
      provider_mode: "deterministic_mock",
    },
  };

  if (variant === "weak_blocked") {
    Object.assign(snapshot.player_gameplay, {
      can_interrupt: false,
      can_reprioritize: false,
      replacement_intent_summary: null,
      handoff_result: null,
      first_win_goal_id: null,
      player_action: null,
      world_change_due_to_player: null,
      player_leverage_verdict: null,
      leverage_class: null,
      repair_available: false,
      rebuild_available: false,
      pivot_available: false,
      recovery_path_kind: null,
      recovery_path_detail: null,
      available_actions: [],
    });
  }

  if (variant === "weak_high_progress") {
    Object.assign(snapshot.player_gameplay, {
      stage_status: "completed",
      execution_state: "completed",
      goal_title: "High progress but low attraction",
      objective: "Advance numeric production.",
      progress_percent: 92,
      progress_detail: "Progression pass is nearly complete.",
      last_world_change: null,
      resume_anchor: null,
      resume_next_step: null,
      blocker_kind: null,
      blocker_detail: null,
      causality_kind: null,
      causality_detail: null,
      next_step_hint: null,
      branch_hint: null,
      can_interrupt: false,
      can_reprioritize: false,
      replacement_intent_summary: null,
      handoff_result: null,
      first_win_goal_id: null,
      player_action: null,
      world_change_due_to_player: null,
      player_leverage_verdict: null,
      leverage_class: null,
      same_loop_repeat_count: 4,
      grind_only_flag: true,
      repair_available: null,
      rebuild_available: null,
      pivot_available: null,
      recovery_path_kind: null,
      recovery_path_detail: null,
      available_actions: [],
      recent_feedback: null,
    });
  }

  return {
    ...snapshot,
    ...clone(overrides),
    player_gameplay: {
      ...snapshot.player_gameplay,
      ...(overrides.player_gameplay ? clone(overrides.player_gameplay) : {}),
    },
    model: overrides.model ? clone(overrides.model) : snapshot.model,
  };
}
