import { isZhLocale as isLocaleZh, tr } from "./viewer_i18n.js";

const CJK_RE = /[\u3400-\u9fff]/;

export function containsCjkText(value) {
  return CJK_RE.test(String(value || ""));
}

export function matchesViewerLocaleScript(locale, value) {
  const trimmed = String(value || "").trim();
  if (!trimmed) return false;
  return isLocaleZh(locale) ? containsCjkText(trimmed) : !containsCjkText(trimmed);
}

function normalizeToken(value) {
  return String(value || "")
    .trim()
    .toLowerCase()
    .replace(/[\s_.-]+/g, "");
}

const GOAL_BY_ID = {
  "first_session_loop.configure_llm_access": {
    title: ["执行玩法前请先配置模型访问", "Configure LLM access before gameplay execution"],
    objective: [
      "当前世界需要激活可用的模型提供方后，才能执行玩法控制。",
      "This world requires an active LLM provider before gameplay controls are allowed.",
    ],
  },
  "first_session_loop.recover_runtime_sync": {
    title: ["恢复已确认运行时同步", "Recover committed runtime sync"],
    objective: [
      "重试首轮世界反馈循环前，请先恢复已确认的运行时数据流。",
      "Repair the committed runtime feed before retrying the first world-feedback loop.",
    ],
  },
  "first_session_loop.create_first_world_feedback": {
    title: ["创造第一条可见世界反馈", "Create the first visible world feedback"],
    objective: [
      "推进世界一步，确认你的操作产生了可见的状态或事件变化。",
      "Advance the world once and confirm that your action produces a visible state or event delta.",
    ],
  },
  "post_onboarding.recover_capability": {
    title: ["恢复可持续能力", "Recover sustainable capability"],
    objective: [
      "优先恢复受阻产线或能力链，而不是重复一次性操作。",
      "Recover the blocked line or capability chain instead of repeating one-off actions.",
    ],
  },
  "post_onboarding.stabilize_first_line_after_output": {
    title: ["将首次产出巩固为韧性产线", "Harden your first output into resilient production"],
    objective: [
      "仅有一次可见产出还不够；保持首条产线持续运转，直到能从中断中恢复为可重复能力。",
      "One visible output is not enough. Keep the first line alive until it survives interruption and resumes as a repeatable capability.",
    ],
  },
  "post_onboarding.choose_first_expansion_tradeoff": {
    title: ["选择首次扩张取舍", "Choose the first expansion tradeoff"],
    objective: [
      "首条产线已足够稳定；决定下一笔投入优先换取更高产能、更强原料韧性，还是更广物流覆盖。",
      "The first line is stable enough to grow. Pick whether the next investment should buy more throughput, stronger resilience, or wider logistics reach.",
    ],
  },
  "post_onboarding.choose_midloop_path": {
    title: ["选择中期专业化路线", "Choose your mid-loop path"],
    objective: [
      "第一项可持续工业能力已上线；将其扩展为稳定的区域组织协同势能。",
      "Your first sustainable industrial capability is online. Expand it into stable organizational momentum.",
    ],
  },
  "post_onboarding.stabilize_first_line": {
    title: ["稳定第一条生产线", "Stabilize your first line"],
    objective: [
      "保持第一条生产线持续运转，直到稳定产出或暴露明确的受阻原因。",
      "Keep the first production line moving until it yields stable output or exposes a clear blocker.",
    ],
  },
  "post_onboarding.start_factory_run": {
    title: ["启动首次工厂生产", "Start your first factory run"],
    objective: [
      "将已建成的工厂投入运转，转化为可重复的工业能力。",
      "Turn the factory you built into a running, repeatable capability.",
    ],
  },
  "post_onboarding.turn_material_flow_into_output": {
    title: ["将物料流转化为实际产出", "Turn material flow into output"],
    objective: [
      "不要停留在单次采集；把资源流推进为可见的工业产出。",
      "Do not stop at one-off harvesting; push the resource flow into visible output.",
    ],
  },
  "post_onboarding.establish_first_capability": {
    title: ["建立第一项可持续工业能力", "Establish your first sustainable capability"],
    objective: [
      "首局引导循环已完成；建立第一项可持续工业成果，而非重复新手引导。",
      "The first-session action loop is complete. Create your first sustainable industrial result instead of repeating the tutorial.",
    ],
  },
};

const GOAL_BY_KIND = {
  createfirstworldfeedback: GOAL_BY_ID["first_session_loop.create_first_world_feedback"],
  establishfirstcapability: GOAL_BY_ID["post_onboarding.establish_first_capability"],
  turnmaterialflowintooutput: GOAL_BY_ID["post_onboarding.turn_material_flow_into_output"],
  startfactoryrun: GOAL_BY_ID["post_onboarding.start_factory_run"],
  stabilizefirstline: GOAL_BY_ID["post_onboarding.stabilize_first_line"],
  recovercapability: GOAL_BY_ID["post_onboarding.recover_capability"],
  choosefirstexpansiontradeoff: GOAL_BY_ID["post_onboarding.choose_first_expansion_tradeoff"],
  choosemidlooppath: GOAL_BY_ID["post_onboarding.choose_midloop_path"],
};

const KNOWN_PROSE_ZH = new Map([
  ["claim your first agent slot", "认领第一个 Agent 席位"],
  ["recover world snapshot", "恢复世界快照"],
  ["gameplay is blocked until runtime live is running with an initialized llm provider.", "玩法已阻塞，需先以已初始化的模型提供方启动运行时服务。"],
  ["enable --llm and configure a reachable provider before retrying play, step, or gameplay actions.", "请启用 --llm 并配置可达的模型提供方后，再重试推进或执行玩法动作。"],
  ["gameplay requires runtime live server running with --llm", "执行玩法需要运行时服务启用 --llm 模式"],
  ["gameplay requires runtime live server running with --llm.", "执行玩法需要运行时服务启用 --llm 模式。"],
  ["committed runtime sync is unavailable; refresh the snapshot or repair runtime bootstrap first", "已确认运行时同步不可用；请先刷新快照或修复运行时引导流程"],
  ["the first-session loop is blocked because the viewer cannot read a committed runtime world yet.", "首轮循环受阻：观察器暂未读取到已确认的运行时世界快照。"],
  ["you are still in the initial action loop; the first feedback has not been confirmed yet.", "当前仍处于初始动作循环，第一条世界反馈尚未确认。"],
  ["request a snapshot, advance 1 step, then inspect the new delta and events.", "先刷新一次快照并推进 1 步，再查看新的世界变化与事件。"],
  ["stage progress: the first line already produced output, but the current stoppage still blocks resilient production.", "阶段进度：首条产线已有产出，但当前停机仍阻碍持续韧性生产。"],
  ["stage progress: you are in the management phase, but the primary line is blocked.", "阶段进度：已进入经营阶段，但主生产线当前受阻。"],
  ["stage progress: the first line already recovered once; keep it producing until the first expansion tradeoff is justified.", "阶段进度：首条产线已完成一次恢复；继续稳定产出以解锁首次扩张取舍。"],
  ["advance again and decide whether the next gain should come from more throughput, stronger inputs, or wider logistics reach.", "继续推进，并决定下一步优先提升产能吞吐、上游原料保障还是物流覆盖。"],
  ["stage progress: the first line produced output, but it still needs one clean recovery beat before expansion becomes the right call.", "阶段进度：首条产线已有产出，但在扩张前还需验证一次顺畅的停机恢复节拍。"],
  ["keep advancing until the line recovers from the next stoppage and proves it can resume without manual babysitting.", "继续推进，验证产线能否在下次中断后自主恢复运转。"],
  ["stage progress: the first output exists; now harden the line until it survives its first real stoppage or exposes a repeatable recovery loop.", "阶段进度：首次产出已达成；继续巩固产线直至能经受中断或建立可重复恢复循环。"],
  ["advance 1-2 more times and watch whether the line stays stable, stalls, or recovers into repeatable output.", "再推进 1–2 步，观察产线是保持稳定、发生停滞还是恢复为可持续产出。"],
  ["stage progress: bootstrap is complete and the first expansion tradeoff is now unlocked.", "阶段进度：冷启动阶段已完成，首次扩张取舍已解锁。"],
  ["advance again and commit to one tradeoff: add capacity, protect upstream inputs, or widen distribution coverage.", "继续推进并选定一项扩张方向：扩充产能、稳固上游原料或扩大配送覆盖。"],
  ["tradeoffs unlocked: throughput expansion / input resilience / logistics reach", "已解锁扩张方向：产能扩充 / 原料韧性 / 物流覆盖"],
  ["stage progress: your stable production and subsequent completed work now support wider mid-loop choices.", "阶段进度：稳定生产与已完成的后续作业已支撑开启中期专业化选择。"],
  ["keep advancing through a local specialization that strengthens a useful regional service or supply route.", "继续推进区域专业化路线，强化关键区域服务或补给通道。"],
  ["branches unlocked: local conversion specialist / regional service specialist / regional supply specialization", "已解锁专业化分支：本地转化专精 / 区域服务专精 / 区域补给专精"],
  ["stage progress: the first line is running; now watch for output and stoppage reasons.", "阶段进度：首条产线正在运转；关注后续产出与潜在停机原因。"],
  ["advance 1-2 more times and watch for output, recovery, or blocker feedback.", "再推进 1–2 步，关注产出、恢复或阻塞回执。"],
  ["stage progress: the factory is ready; one visible production push remains.", "阶段进度：工厂已就绪，还差一次可见的生产推进。"],
  ["keep advancing until the factory starts a recipe, yields output, or returns a blocker.", "继续推进，直到工厂启动配方生产、产出成品或返回阻塞原因。"],
  ["stage progress: base resources are moving; now convert them into the first sustainable capability.", "阶段进度：基础资源已开始流转，接下来将其转化为第一项可持续能力。"],
  ["keep harvesting, refining, building, or starting the first recipe until stable output appears.", "持续采集、冶炼、建造或启动首个配方，直到出现稳定产出。"],
  ["stage progress: you have moved from 'can operate' into the start of 'can manage'.", "阶段进度：已从“能够操作”迈入“开始经营”阶段。"],
  ["advance 2-3 more times and prioritize the first output, the first stable line, or one clear recovery signal.", "再推进 2–3 步，优先达成首次产出、首条稳定产线或一次明确的恢复信号。"],
  ["restore energy first, then advance again to verify recovery.", "请先恢复供电，再推进世界以确认产线恢复。"],
  ["replenish upstream materials, then advance again to confirm the line resumes.", "请先补充上游原料，再推进世界以确认产线恢复运转。"],
  ["repair the transport path or re-route the ledger flow before stepping again.", "再次推进前，请先修复运输路径或重新规划物料流向。"],
  ["inspect the blocker details, recover the line, then advance again to confirm progress.", "请先查看阻塞详情并恢复产线，再推进世界确认进展。"],
  ["use claim_first_agent if it is available; otherwise request a fresh snapshot and repair runtime bootstrap only if the claim action is missing.", "若“认领第一个 Agent”可用请直接提交认领；仅在缺少认领入口时刷新快照或检查运行时引导流程。"],
  ["the latest goal-affecting command is accepted and waiting for committed world progress", "最新一条目标相关指令已受理，正在等待已确认的世界推进结果"],
  ["the latest goal-affecting request was rejected before execution", "最新一条目标相关请求在执行前被拒绝"],
  ["latest command did not create forward progress", "最近一条指令尚未产生正向推进结果"],
  ["claim starter oc before using llm/agent chat for this agent", "为该 Agent 发送对话前，请先领取初始 OC"],
  ["reprioritize requires an llm-capable agent with prompt-control support", "重设短期目标需要支持提示词控制的模型驱动 Agent"],
]);

const ACTION_LABELS = {
  request_snapshot: ["刷新玩法快照", "Refresh gameplay snapshot"],
  advance_step: ["推进 1 步", "Advance 1 step"],
  resume_play: ["恢复实时推进", "Resume live play"],
  pause_play: ["暂停实时推进", "Pause live play"],
  chat_first_agent: ["向首个可用 Agent 发送对话或指令", "Send one chat/command to the first available agent"],
  reprioritize: ["调整该 Agent 的短期目标", "Replace this Agent's short-term goal"],
  claim_first_agent: ["认领第一个 Agent", "Claim first Agent"],
  claim_starter_oc: ["领取初始 OC", "Claim starter OC"],
  release_agent_claim: ["释放 Agent 认领控制权", "Release Agent claim"],
  build_factory_smelter_mk1: ["排队建造一型冶炼炉", "Queue Smelter MK1 construction"],
  build_factory_assembler_mk1: ["排队建造一型装配机", "Queue Assembler MK1 construction"],
  build_factory_miner_mk1: ["排队建造一型采矿机", "Queue Miner MK1 construction"],
  build_factory_radiation_power_mk1: ["排队建造一型辐射电站", "Queue Radiation Power Plant MK1 construction"],
  build_factory_thermal_power_mk1: ["排队建造一型碳热电站", "Queue Carbon Thermal Power Plant MK1 construction"],
  schedule_recipe_smelter_iron_ingot: ["排产铁锭冶炼批次", "Queue iron ingot run"],
  schedule_recipe_smelter_copper_wire: ["排产铜线冶炼批次", "Queue copper wire run"],
  schedule_recipe_smelter_polymer_resin: ["排产聚合物树脂冶炼批次", "Queue polymer resin run"],
  schedule_recipe_smelter_alloy_plate: ["排产合金板冶炼批次", "Queue alloy plate run"],
  schedule_recipe_assembler_gear: ["排产齿轮装配批次", "Queue gear run"],
  schedule_recipe_assembler_control_chip: ["排产控制芯片装配批次", "Queue control chip run"],
  schedule_recipe_assembler_motor_mk1: ["排产一型电机装配批次", "Queue motor MK1 run"],
  schedule_recipe_assembler_logistics_drone: ["排产物流无人机装配批次", "Queue logistics drone run"],
  schedule_recipe_assembler_sensor_pack: ["排产传感器组件装配批次", "Queue sensor pack run"],
  schedule_recipe_assembler_module_rack: ["排产模块机架装配批次", "Queue module rack run"],
  schedule_recipe_assembler_factory_core: ["排产工厂核心装配批次", "Queue factory core run"],
  schedule_miner_extract_iron_ore: ["排产一型采矿机开采铁矿石", "Queue Miner MK1 iron ore extraction"],
  schedule_miner_extract_copper_ore: ["排产一型采矿机开采铜矿石", "Queue Miner MK1 copper ore extraction"],
  schedule_miner_extract_carbon_fuel: ["排产一型采矿机开采碳燃料", "Queue Miner MK1 carbon fuel extraction"],
};

export function localizeGameplayProseText(value, locale) {
  const raw = typeof value === "string" ? value.trim() : "";
  if (!raw) return value ?? null;
  if (matchesViewerLocaleScript(locale, raw)) return raw;
  if (!isLocaleZh(locale)) return raw;

  const exact = KNOWN_PROSE_ZH.get(raw.toLowerCase());
  if (exact) return exact;

  const factoryMatch = raw.match(/^factory=([A-Za-z0-9_.:-]+)$/i);
  if (factoryMatch) return `受阻设施：${factoryMatch[1]}`;

  const blockedByMatch = raw.match(/^current goal is blocked by ([A-Za-z0-9_.:-]+)$/i);
  if (blockedByMatch) return `当前目标因 ${blockedByMatch[1]} 受阻`;

  const emptyWorldMatch = raw.match(/^runtime exposed an empty new-user world with no ([a-z/]+); claim the first agent to start the onboarding flow$/i);
  if (emptyWorldMatch) return `运行时返回了缺少 ${emptyWorldMatch[1]} 的新用户空世界；请先认领第一个 Agent 开启引导流程`;

  const missingSnapMatch = raw.match(/^runtime snapshot is missing ([a-z/]+); refresh snapshot or repair runtime bootstrap first$/i);
  if (missingSnapMatch) return `运行时快照缺少 ${missingSnapMatch[1]}；请先刷新快照或修复运行时引导流程`;

  const elecMatch = raw.match(/^insufficient electricity:\s*need\s+(-?\d+),\s*have\s+(-?\d+)$/i);
  if (elecMatch) return `电力不足：需要 ${elecMatch[1]}，当前可用 ${elecMatch[2]}`;

  const ownerElecMatch = raw.match(/^insufficient factory-owner electricity:\s*need\s+(-?\d+),\s*have\s+(-?\d+);\s*replenish electricity before scheduling this run$/i);
  if (ownerElecMatch) return `工厂归属 Agent 电力不足：需要 ${ownerElecMatch[1]}，当前可用 ${ownerElecMatch[2]}；排产前请先补充电力`;

  const ledgerShortageMatch = raw.match(/^insufficient\s+([A-Za-z0-9_.-]+)\s+in\s+([A-Za-z0-9_:.-]+)\s+ledger:\s*need\s+(-?\d+),\s*have\s+(-?\d+);/i);
  if (ledgerShortageMatch) {
    return `账本 ${ledgerShortageMatch[2]} 中 ${ledgerShortageMatch[1]} 不足：需要 ${ledgerShortageMatch[3]}，当前可用 ${ledgerShortageMatch[4]}；排产前请先补充原料`;
  }

  const noSlotMatch = raw.match(/^factory\s+([A-Za-z0-9_.:-]+)\s+has no free execution slot;\s*wait for a committed recipe completion\s*\(active_jobs=(\d+)\s+recipe_slots=(\d+)\)$/i);
  if (noSlotMatch) {
    return `设施 ${noSlotMatch[1]} 当前无空闲执行槽位；请等待在途配方完成（运行中 ${noSlotMatch[2]} / 槽位上限 ${noSlotMatch[3]}）`;
  }

  const missingFactoryMatch = raw.match(/^factory\s+([A-Za-z0-9_.:-]+)\s+is not present in the committed world;\s*wait for the factory snapshot$/i);
  if (missingFactoryMatch) {
    return `设施 ${missingFactoryMatch[1]} 尚未写入已确认世界快照；请等待工厂同步`;
  }

  return raw;
}

function extractBalancedOuterAdvisory(rawLabel, enBaseLabel) {
  const trimmed = String(rawLabel || "").trim();
  if (!trimmed.endsWith(")")) return null;
  if (enBaseLabel && trimmed.toLowerCase().startsWith(`${enBaseLabel.toLowerCase()} (`)) {
    return trimmed.slice(enBaseLabel.length + 2, -1).trim() || null;
  }
  let depth = 0;
  for (let i = trimmed.length - 1; i >= 0; i -= 1) {
    const ch = trimmed[i];
    if (ch === ")") depth += 1;
    else if (ch === "(") {
      depth -= 1;
      if (depth === 0) {
        return i > 0 ? (trimmed.slice(i + 1, -1).trim() || null) : null;
      }
    }
  }
  return null;
}

function localizeActionAdvisory(advisory, locale) {
  const trimmed = String(advisory || "").trim();
  if (!trimmed || !isLocaleZh(locale)) return trimmed;
  const dataEstMatch = trimmed.match(/^Data estimate only\s*\(simulator advisory;\s*non-authoritative\):\s*(.+)$/i);
  if (dataEstMatch) {
    return `数据消耗预估（模拟器参考，非权威）：${dataEstMatch[1].trim()}`;
  }
  return localizeGameplayProseText(trimmed, locale);
}

export function localizeGameplayActionCopy(action, locale) {
  if (!action || typeof action !== "object") return action;
  const actionId = String(action.actionId || action.action_id || "").trim();
  const rawLabel = typeof action.label === "string" ? action.label.trim() : "";
  let label = action.label || null;

  if (rawLabel && matchesViewerLocaleScript(locale, rawLabel)) {
    label = rawLabel;
  } else if (rawLabel.toLowerCase() === "advance 1 step to create the first world feedback") {
    label = tr(locale, "推进 1 步以创造第一条世界反馈", "Advance 1 step to create the first world feedback");
  } else if (ACTION_LABELS[actionId]) {
    const [zhLabel, enLabel] = ACTION_LABELS[actionId];
    const advisory = isLocaleZh(locale) ? extractBalancedOuterAdvisory(rawLabel, enLabel) : null;
    const base = tr(locale, zhLabel, enLabel);
    label = advisory ? `${base}（${localizeActionAdvisory(advisory, locale)}）` : base;
  } else if (actionId.startsWith("m4_site_escrow_beacon:") && isLocaleZh(locale)) {
    const beaconMatch = rawLabel.match(/^post escrow beacon at\s+(.+)$/i);
    label = beaconMatch ? `在 ${beaconMatch[1]} 部署托管信标` : (rawLabel || actionId);
  } else if (!isLocaleZh(locale) && containsCjkText(rawLabel) && actionId) {
    label = actionId;
  }

  const disabledReason = action.disabledReason
    ? localizeGameplayProseText(action.disabledReason, locale)
    : action.disabledReason;

  return {
    ...action,
    label,
    disabledReason,
  };
}

export function localizeGameplaySnapshotProjection(summary, locale) {
  if (!summary || typeof summary !== "object") return summary;
  const goalEntry = (summary.goalId && GOAL_BY_ID[summary.goalId])
    || (summary.blockerKind === "llm_required" && normalizeToken(summary.goalKind) === "createfirstworldfeedback"
      ? GOAL_BY_ID["first_session_loop.configure_llm_access"]
      : null)
    || (summary.blockerKind === "runtime_sync_unavailable" && normalizeToken(summary.goalKind) === "createfirstworldfeedback"
      ? GOAL_BY_ID["first_session_loop.recover_runtime_sync"]
      : null)
    || GOAL_BY_KIND[normalizeToken(summary.goalKind)]
    || null;

  const resolveGoalField = (published, pair) => {
    const trimmed = typeof published === "string" ? published.trim() : "";
    if (trimmed && matchesViewerLocaleScript(locale, trimmed)) return trimmed;
    if (isLocaleZh(locale) && trimmed) {
      const exact = KNOWN_PROSE_ZH.get(trimmed.toLowerCase());
      if (exact) return exact;
    }
    if (pair) return tr(locale, pair[0], pair[1]);
    return published ?? null;
  };

  const goalTitle = resolveGoalField(summary.goalTitle, goalEntry?.title);
  const objective = resolveGoalField(summary.objective, goalEntry?.objective);
  const progressDetail = localizeGameplayProseText(summary.progressDetail, locale);
  const blockerDetail = localizeGameplayProseText(summary.blockerDetail, locale);
  const blockerSupplementalDetail = localizeGameplayProseText(summary.blockerSupplementalDetail, locale);
  const narrativeBlockerDetail = localizeGameplayProseText(summary.narrativeBlockerDetail, locale);
  const nextStepHint = localizeGameplayProseText(summary.nextStepHint, locale);
  const narrativeNextStep = localizeGameplayProseText(summary.narrativeNextStep, locale);
  const branchHint = localizeGameplayProseText(summary.branchHint, locale);
  const executionCauseDetail = localizeGameplayProseText(summary.executionCauseDetail, locale);
  const resumeNextStep = localizeGameplayProseText(summary.resumeNextStep, locale);
  const resumeAnchor = (() => {
    const raw = typeof summary.resumeAnchor === "string" ? summary.resumeAnchor.trim() : "";
    if (!raw || matchesViewerLocaleScript(locale, raw)) return summary.resumeAnchor;
    if (isLocaleZh(locale) && summary.goalId && goalTitle && raw.endsWith(`(${summary.goalId})`)) {
      return `${goalTitle} (${summary.goalId})`;
    }
    return summary.resumeAnchor;
  })();

  const availableActions = Array.isArray(summary.availableActions)
    ? summary.availableActions.map((action) => localizeGameplayActionCopy(action, locale))
    : summary.availableActions;
  const recommendedAction = summary.recommendedAction
    ? (Array.isArray(availableActions)
      && availableActions.find(
        (action) =>
          action.actionId === summary.recommendedAction.actionId
          && action.executeKind === summary.recommendedAction.executeKind,
      )) || localizeGameplayActionCopy(summary.recommendedAction, locale)
    : null;
  const recentFeedback = summary.recentFeedback
    ? {
      ...summary.recentFeedback,
      effect: localizeGameplayProseText(summary.recentFeedback.effect, locale),
      reason: localizeGameplayProseText(summary.recentFeedback.reason, locale),
      hint: localizeGameplayProseText(summary.recentFeedback.hint, locale),
    }
    : null;

  const controlProof = summary.controlProof && isLocaleZh(locale)
    ? {
      ...summary.controlProof,
      consequence: summary.executionCauseLabel && executionCauseDetail
        ? `${summary.executionCauseLabel}：${executionCauseDetail}`
        : localizeGameplayProseText(summary.controlProof.consequence, locale),
      recovery: recommendedAction?.label || localizeGameplayProseText(summary.controlProof.recovery, locale),
      nextMove: narrativeNextStep || localizeGameplayProseText(summary.controlProof.nextMove, locale),
    }
    : summary.controlProof;

  return {
    ...summary,
    goalTitle,
    objective,
    progressDetail,
    blockerDetail,
    blockerSupplementalDetail,
    narrativeBlockerDetail,
    nextStepHint,
    narrativeNextStep,
    branchHint,
    executionCauseDetail,
    resumeNextStep,
    resumeAnchor,
    controlProof,
    availableActions,
    recommendedAction,
    recentFeedback,
  };
}
