import { fixtureRollbackQuote } from "./gameplay_attraction_fixture_rollback.js";
import { TASK_GAME_076_SCENARIO_VERSION } from "./gameplay_attraction_fixture_data.js";
import { buildTaskGame076ScenarioSnapshot } from "./gameplay_attraction_snapshot_builder.js";

export function defaultAttractionSamples() {
  return [
    buildTaskGame076ScenarioSnapshot({
      variant: "attraction_evidence",
      overrides: {
        task_game_076_scenario: {
          version: TASK_GAME_076_SCENARIO_VERSION,
          variant: "first_control_choice",
          provenance: "deterministic_provider_backed",
          provider_mode: "deterministic_provider_backed",
          content_profile: {
            effective_play_minutes: 6,
            player_operation_count: 4,
            passive_wait_minutes: 1,
            action_families: ["select_target", "refresh_snapshot", "advance_step", "choose_recovery"],
            content_units: ["identity", "goal", "blocker", "control_proof"],
            implemented_segments: ["diagnosis_focus"],
            local_demand_id: "local_order.edge_outpost_plate_shortfall",
            contribution_target_id: "corp_project.restore_factory_anchor",
            recovery_action_id: "recovery.replenish_iron_input",
          },
        },
        player_gameplay: {
          branch_hint: "Repair the smelter line now or pivot to a lower-input branch.",
          same_loop_repeat_count: 1,
          diagnosis_choices: [
            {
              id: "diagnosis.resource",
              label: "Diagnose resource shortfall",
              target: "factory-0 iron input",
              expected_benefit: "Reveal the fastest recovery path",
              risk: "low",
            },
            {
              id: "diagnosis.risk",
              label: "Diagnose risk exposure",
              target: "smelter stall risk",
              expected_benefit: "Reduce repeated waiting",
              risk: "medium",
            },
          ],
          selected_diagnosis: "diagnosis.resource",
        },
      },
    }),
    buildTaskGame076ScenarioSnapshot({
      variant: "attraction_evidence",
      overrides: {
        task_game_076_scenario: {
          version: TASK_GAME_076_SCENARIO_VERSION,
          variant: "first_visible_output",
          route_phase: "before_incident_recovery",
          provenance: "deterministic_provider_backed",
          provider_mode: "deterministic_provider_backed",
          content_profile: {
            effective_play_minutes: 7,
            player_operation_count: 5,
            passive_wait_minutes: 1,
            action_families: ["inspect_output", "claim_reward", "choose_branch"],
            content_units: ["input", "output", "new_use", "repair_choice"],
            implemented_segments: ["route_tradeoff", "micro_commission"],
            local_demand_id: "local_order.edge_outpost_plate_shortfall",
            contribution_target_id: "corp_project.restore_factory_anchor",
            recovery_action_id: "recovery.replenish_iron_input",
          },
        },
        player_gameplay: {
          stage_status: "completed",
          execution_state: "completed",
          progress_percent: 78,
          progress_detail: "Smelter recovery produced the first reusable alloy output.",
          last_world_change: "Recovered smelter produced alloy and unlocked a repair-or-expand choice.",
          world_change_due_to_player: "player recovery action converted the stalled smelter into reusable alloy output",
          player_leverage_verdict: "continue: alloy output opens repair, expand, or tradeoff paths",
          branch_hint: "Expand alloy output, repair material input, or specialize the line.",
          same_loop_repeat_count: 1,
          route_tradeoff: {
            mode: "stabilize",
            route_commitment_id: "route.stabilize_input_line",
            output_delta: 1,
            risk_delta: -2,
            stability_delta: 3,
            affected_future_beats: ["micro_commission", "incident_recovery", "return_package"],
            next_commission_modifier: "starter_batch requires 1 less recovery step",
            incident_risk_modifier: "input jam risk lowered; output pace slower",
            midrun_feedback: {
              timing: "before_incident_recovery",
              visible_metric_delta: "risk -2, stability +3, output +1",
              player_readable_state: "The line is slower, but the risk meter drops before the first local order.",
            },
            visible_consequence_text: "Stabilizing now lowers the next jam risk before you choose the repair path.",
            forecast_delta_text: "Forecast: +1 output, -2 risk, +3 stability.",
          },
          micro_commission: {
            status: "completed",
            requirement: "Convert recovered ore into starter alloy batch",
            steps: ["collect ore", "feed smelter", "confirm alloy output"],
            reward_id: "starter_batch.alloy_plate",
            output_item_id: "starter_batch.alloy_plate",
            output_display_name: "Starter Batch: Alloy Plate x3",
            batch_size: 3,
            assigned_local_demand_id: "local_order.edge_outpost_plate_shortfall",
            screenshot_caption: "Starter Batch: Alloy Plate x3 for Edge Outpost plate shortfall",
            delivery_status: "assigned_to_local_demand",
            result_card_action_id: "deliver_starter_batch_to_edge_outpost",
            local_demand_progress_preview: {
              before: 0,
              after: 3,
              target: 6,
              visible_result_text: "Edge Outpost plate shortfall moves from 0/6 to 3/6 after delivery.",
            },
          },
        },
      },
    }),
    buildTaskGame076ScenarioSnapshot({
      variant: "attraction_evidence",
      overrides: {
        task_game_076_scenario: {
          version: TASK_GAME_076_SCENARIO_VERSION,
          variant: "incident_recovery",
          route_phase: "repair_completed",
          provenance: "deterministic_provider_backed",
          provider_mode: "deterministic_provider_backed",
          content_profile: {
            effective_play_minutes: 5,
            player_operation_count: 3,
            passive_wait_minutes: 0,
            action_families: ["choose_repair", "inspect_risk", "confirm_recovery"],
            content_units: ["incident_cause", "repair_option", "residual_risk"],
            implemented_segments: ["incident_recovery"],
            local_demand_id: "local_order.edge_outpost_plate_shortfall",
            contribution_target_id: "corp_project.restore_factory_anchor",
            recovery_action_id: "recovery.root_cause_patch",
          },
        },
        player_gameplay: {
          stage_status: "blocked",
          execution_state: "blocked",
          progress_percent: 80,
          last_world_change: "Root-cause repair isolated the input jam and preserved the starter line.",
          world_change_due_to_player: "player picked root-cause repair instead of waiting through another stall",
          player_leverage_verdict: "continue: lower residual risk makes the next output reliable",
          branch_hint: "Finish the root-cause patch, then scan nearby demand.",
          leverage_class: "risk_reduction",
          same_loop_repeat_count: 1,
          incident_recovery: {
            incident_id: "incident.input_jam.factory_0",
            cause: "iron feed jam after the first alloy batch",
            repair_options: ["quick_patch", "root_cause_fix"],
            triggered_by_route: "route.stabilize_input_line",
            route_consequence_text: "Because you stabilized the input line, the jam stayed low-risk and root-cause repair preserves output reliability.",
            selected_repair: "root_cause_fix",
            residual_risk: "low",
            repaired_capability_delta: "stable_input_line +1",
            residual_risk_after_repair: "low",
            repair_tradeoff_costs: {
              quick_patch: {
                time_cost: 1,
                output_delta: 0,
                progress_preserved: true,
                risk_after: "medium",
                stability_delta: 0,
                visible_tradeoff_text: "Quick patch keeps output moving now but leaves medium jam risk.",
              },
              root_cause_fix: {
                time_cost: 2,
                output_delta: -1,
                risk_after: "low",
                stability_delta: 2,
                visible_tradeoff_text: "Root-cause fix costs one output tick now but drops future jam risk to low.",
              },
            },
          },
        },
      },
    }),
    buildTaskGame076ScenarioSnapshot({
      variant: "attraction_evidence",
      overrides: {
        task_game_076_scenario: {
          version: TASK_GAME_076_SCENARIO_VERSION,
          variant: "opportunity_scan",
          route_phase: "repair_completed",
          provenance: "deterministic_provider_backed",
          provider_mode: "deterministic_provider_backed",
          content_profile: {
            effective_play_minutes: 5,
            player_operation_count: 3,
            passive_wait_minutes: 0,
            action_families: ["scan_market", "compare_hook", "choose_immediate_action"],
            content_units: ["local_demand", "future_hook", "immediate_action"],
            implemented_segments: ["opportunity_scan"],
            local_demand_id: "local_order.edge_outpost_plate_shortfall",
            contribution_target_id: "corp_project.restore_factory_anchor",
            recovery_action_id: "recovery.root_cause_patch",
          },
        },
        player_gameplay: {
          progress_percent: 84,
          last_world_change: "Opportunity scan found a nearby outpost order for alloy plate.",
          world_change_due_to_player: "player converted factory recovery into a local order opportunity",
          player_leverage_verdict: "continue: local demand gives the starter batch a destination",
          branch_hint: "Deliver alloy plates locally or harden the repair path first.",
          leverage_class: "local_market_leverage",
          same_loop_repeat_count: 1,
          opportunity_scan: {
            direction: "local_market",
            hooks: ["edge_outpost_plate_shortfall", "repair_path_hardening"],
            immediate_action_id: "deliver_starter_batch_to_edge_outpost",
            generated_from: [
              "route.stabilize_input_line",
              "starter_batch.alloy_plate",
              "root_cause_fix",
            ],
            recommended_next_action_reason: "The stable repaired line makes the starter batch reliable enough for a local order.",
            discarded_hook_reason: "facility expansion deferred until the first local delivery proves demand.",
          },
        },
      },
    }),
    buildTaskGame076ScenarioSnapshot({
      variant: "attraction_evidence",
      overrides: {
        task_game_076_scenario: {
          version: TASK_GAME_076_SCENARIO_VERSION,
          variant: "return_package",
          route_phase: "completed",
          provenance: "deterministic_provider_backed",
          provider_mode: "deterministic_provider_backed",
          content_profile: {
            effective_play_minutes: 6,
            player_operation_count: 4,
            passive_wait_minutes: 1,
            action_families: ["review_leverage", "choose_return_goal", "share_replay"],
            content_units: ["return_hook", "independent_route", "share_replay", "next_session_goal"],
            implemented_segments: ["return_package"],
            local_demand_id: "local_order.edge_outpost_plate_shortfall",
            contribution_target_id: "corp_project.restore_factory_anchor",
            recovery_action_id: "recovery.root_cause_patch",
            next_session_goal: "deliver_starter_batch_to_edge_outpost",
          },
        },
        player_gameplay: {
          progress_percent: 86,
          last_world_change: "Small player route preserved recovery leverage without joining a major power.",
          world_change_due_to_player: "player chose a repair-first route that kept independent capability alive",
          player_leverage_verdict: "return: independent repair leverage can compound next session",
          branch_hint: "Return to expand independently, trade output, or harden the repair path.",
          leverage_class: "independent_repair_leverage",
          same_loop_repeat_count: 1,
          return_package: {
            earned_summary: "Recovered the first smelter, produced a starter alloy batch, and found a local order.",
            next_session_goal: "deliver_starter_batch_to_edge_outpost",
            first_action_on_return: "open local order and choose delivery or hardening",
            choice_memory: [
              "selected route.stabilize_input_line",
              "completed Starter Batch: Alloy Plate x3",
              "repaired with root_cause_fix",
            ],
            second_session_first_screen_memory:
              "Welcome back: your stabilized input line and Starter Batch are ready for Edge Outpost delivery.",
            unlocked_variant: "stable_line_local_delivery",
            why_this_goal: "Because you stabilized the input line and completed a starter batch, the next session can safely deliver to the edge outpost.",
            recovery_plan: null,
          },
        },
      },
    }),
    buildTaskGame076ScenarioSnapshot({
      variant: "attraction_evidence",
      overrides: {
        task_game_076_scenario: {
          version: TASK_GAME_076_SCENARIO_VERSION,
          variant: "local_order_contribution",
          route_phase: "completed",
          provenance: "deterministic_provider_backed",
          provider_mode: "deterministic_provider_backed",
          content_profile: {
            effective_play_minutes: 5,
            player_operation_count: 3,
            passive_wait_minutes: 0,
            action_families: ["accept_local_order", "assign_output", "confirm_contribution"],
            content_units: ["local_order", "contribution_target", "delivery_choice"],
            implemented_segments: ["micro_commission", "opportunity_scan"],
            local_demand_id: "local_order.edge_outpost_plate_shortfall",
            contribution_target_id: "corp_project.restore_factory_anchor",
            recovery_action_id: "recovery.root_cause_patch",
            next_session_goal: "complete_edge_outpost_plate_delivery",
          },
        },
        player_gameplay: {
          progress_percent: 88,
          last_world_change: "Starter batch was assigned to the edge outpost plate shortfall.",
          world_change_due_to_player: "player turned a small factory output into progress on a shared local project",
          player_leverage_verdict: "continue: local order contribution proves small-player value",
          branch_hint: "Complete the local delivery or reinvest output into a second batch.",
          leverage_class: "shared_project_contribution",
          same_loop_repeat_count: 1,
          local_demand_id: "local_order.edge_outpost_plate_shortfall",
          contribution_target_id: "corp_project.restore_factory_anchor",
          next_session_goal: "complete_edge_outpost_plate_delivery",
          local_demand_progress_after_delivery: {
            local_demand_id: "local_order.edge_outpost_plate_shortfall",
            contribution_target_id: "corp_project.restore_factory_anchor",
            before: 0,
            after: 3,
            target: 6,
            progress_delta: 3,
            visible_result_text: "Edge Outpost plate shortfall progressed 0/6 -> 3/6 after your Starter Batch delivery.",
          },
        },
      },
    }),
  ].map((snapshot) => {
    const phase = snapshot.task_game_076_scenario.route_phase;
    if (phase) {
      snapshot.player_gameplay.route_tradeoff = {
        mode: "stabilize",
        route_commitment_id: "route.stabilize_input_line",
        ...snapshot.player_gameplay.route_tradeoff,
        ...fixtureRollbackQuote("stabilize", phase),
      };
    }
    return snapshot;
  });
}

export function buildTaskGame076RouteSnapshot({ mode, phase = "completed" }) {
  if (!["accelerate", "stabilize"].includes(mode)) throw new RangeError(`Unknown fixture route: ${mode}`);
  const isAccelerate = mode === "accelerate";
  const snapshot = buildTaskGame076ScenarioSnapshot({
    variant: "attraction_evidence",
    overrides: {
      task_game_076_scenario: {
        version: TASK_GAME_076_SCENARIO_VERSION,
        variant: `route_branch_${mode}`,
        route_phase: phase,
        provenance: "deterministic_provider_backed",
        provider_mode: "deterministic_provider_backed",
        content_profile: {
          effective_play_minutes: 5,
          player_operation_count: 3,
          passive_wait_minutes: 0,
          action_families: ["choose_route", "resolve_route_consequence"],
          content_units: ["route_commitment", "route_consequence", "second_session_variant"],
          implemented_segments: ["route_tradeoff", "incident_recovery", "return_package"],
          local_demand_id: isAccelerate
            ? "local_order.fast_plate_surge"
            : "local_order.edge_outpost_plate_shortfall",
          contribution_target_id: "corp_project.restore_factory_anchor",
          recovery_action_id: isAccelerate ? "recovery.quick_patch" : "recovery.root_cause_patch",
          next_session_goal: isAccelerate
            ? "handle_fast_plate_surge_risk_order"
            : "deliver_starter_batch_to_edge_outpost",
        },
      },
      player_gameplay: {
        stage_status: "completed",
        execution_state: "completed",
        progress_percent: isAccelerate ? 82 : 86,
        last_world_change: isAccelerate
          ? "Accelerated route produced faster output but raised a follow-up jam risk."
          : "Stabilized route reduced jam risk and opened safer local delivery.",
        world_change_due_to_player: isAccelerate
          ? "player chose acceleration, trading reliability for a higher-yield local surge order"
          : "player chose stabilization, trading speed for a safer edge outpost delivery",
        player_leverage_verdict: isAccelerate
          ? "return: high-yield surge order is available, but next session starts with risk handling"
          : "return: stable starter batch can be delivered safely next session",
        branch_hint: isAccelerate
          ? "Return to handle a risky surge order or patch the jam first."
          : "Return to deliver safely or reinforce the stable line.",
        leverage_class: isAccelerate ? "risk_reward_leverage" : "stable_delivery_leverage",
        same_loop_repeat_count: 1,
        route_tradeoff: {
          mode,
          route_commitment_id: isAccelerate
            ? "route.accelerate_output"
            : "route.stabilize_input_line",
          output_delta: isAccelerate ? 3 : 1,
          risk_delta: isAccelerate ? 2 : -2,
          stability_delta: isAccelerate ? -1 : 3,
          ...fixtureRollbackQuote(mode, phase),
          affected_future_beats: ["micro_commission", "incident_recovery", "return_package"],
          next_commission_modifier: isAccelerate
            ? "starter_batch gains +1 output but needs quick patch readiness"
            : "starter_batch requires 1 less recovery step",
          incident_risk_modifier: isAccelerate
            ? "input jam risk raised; output arrives faster"
            : "input jam risk lowered; output pace slower",
          midrun_feedback: {
            timing: "before_incident_recovery",
            visible_metric_delta: isAccelerate
              ? "risk +2, stability -1, output +3"
              : "risk -2, stability +3, output +1",
            player_readable_state: isAccelerate
              ? "The output meter jumps, but the risk meter flashes before the next repair choice."
              : "The risk meter drops before the repair choice, but output grows more slowly.",
          },
          visible_consequence_text: isAccelerate
            ? "Acceleration makes the next order richer, but the jam risk is visible before you repair."
            : "Stabilization lowers the visible jam risk before you choose how to repair.",
          forecast_delta_text: isAccelerate
            ? "Forecast: +3 output, +2 risk, -1 stability."
            : "Forecast: +1 output, -2 risk, +3 stability.",
        },
        incident_recovery: {
          incident_id: "incident.input_jam.factory_0",
          cause: isAccelerate
            ? "accelerated smelter feed overheated the input lane"
            : "minor jam found after stabilizing the input lane",
          repair_options: isAccelerate ? ["quick_patch", "risk_accept"] : ["quick_patch", "root_cause_fix"],
          triggered_by_route: isAccelerate ? "route.accelerate_output" : "route.stabilize_input_line",
          route_consequence_text: isAccelerate
            ? "Because you accelerated output, the next incident is higher-yield but starts with elevated jam risk."
            : "Because you stabilized the input line, the incident is lower-risk and easier to preserve.",
          selected_repair: isAccelerate ? "quick_patch" : "root_cause_fix",
          residual_risk: isAccelerate ? "medium" : "low",
          repaired_capability_delta: isAccelerate ? "surge_output +1, residual_risk +1" : "stable_input_line +1",
          residual_risk_after_repair: isAccelerate ? "medium" : "low",
          repair_tradeoff_costs: {
            quick_patch: {
              time_cost: 1,
              output_delta: isAccelerate ? 1 : 0,
              progress_preserved: true,
              risk_after: "medium",
              stability_delta: isAccelerate ? -1 : 0,
              visible_tradeoff_text: "Quick patch preserves momentum but leaves medium jam risk.",
            },
            root_cause_fix: {
              time_cost: 2,
              output_delta: isAccelerate ? -1 : -1,
              risk_after: "low",
              stability_delta: isAccelerate ? 1 : 2,
              visible_tradeoff_text: "Root-cause fix spends an extra action to reduce future jam risk to low.",
            },
          },
        },
        return_package: {
          earned_summary: isAccelerate
            ? "Produced a faster starter batch and exposed a risky surge order."
            : "Recovered the first smelter, produced a stable starter batch, and found a local order.",
          next_session_goal: isAccelerate
            ? "handle_fast_plate_surge_risk_order"
            : "deliver_starter_batch_to_edge_outpost",
          first_action_on_return: isAccelerate
            ? "open surge order and choose quick patch or risk acceptance"
            : "open local order and choose delivery or hardening",
          choice_memory: [
            isAccelerate ? "selected route.accelerate_output" : "selected route.stabilize_input_line",
            isAccelerate ? "accepted higher jam risk" : "completed root-cause repair",
          ],
          second_session_first_screen_memory: isAccelerate
            ? "Welcome back: your accelerated output route opened a risky surge order."
            : "Welcome back: your stabilized input line is ready for safer Edge Outpost delivery.",
          unlocked_variant: isAccelerate ? "risky_surge_order" : "stable_line_local_delivery",
          why_this_goal: isAccelerate
            ? "Because you chose acceleration, the next session starts with a high-yield but risky local order."
            : "Because you stabilized the input line, the next session can safely deliver to the edge outpost.",
          recovery_plan: null,
        },
      },
    },
  });
  const gameplay = snapshot.player_gameplay;
  if (phase === "before_incident_recovery" || phase === "incident_recovery") {
    gameplay.stage_status = phase === "incident_recovery" ? "blocked" : "executing";
    gameplay.execution_state = gameplay.stage_status;
    gameplay.return_package = null;
    if (phase === "before_incident_recovery") gameplay.incident_recovery = null;
    else Object.assign(gameplay.incident_recovery, {
      selected_repair: null, residual_risk_after_repair: null, repaired_capability_delta: null,
    });
  }
  return snapshot;
}
