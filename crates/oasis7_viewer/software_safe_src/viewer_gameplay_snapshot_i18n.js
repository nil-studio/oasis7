import { SHARED_GAMEPLAY_I18N_CATALOG } from "./shared_gameplay_i18n_catalog.js";
import { formatLocaleNumber, isZhLocale as isLocaleZh, tr, trPlural } from "./viewer_i18n.js";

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

const GOAL_BY_ID = SHARED_GAMEPLAY_I18N_CATALOG.goalsById;
const GOAL_KIND_ALIASES = SHARED_GAMEPLAY_I18N_CATALOG.goalKindAliases;
const ACTION_LABELS = SHARED_GAMEPLAY_I18N_CATALOG.actionLabelsById;
const BLOCKER_LABELS = SHARED_GAMEPLAY_I18N_CATALOG.blockerLabels;
const CAUSALITY_LABELS = SHARED_GAMEPLAY_I18N_CATALOG.causalityLabels;

export function lookupSharedGoalCopy({ goalId = null, goalKind = null, blockerKind = null } = {}) {
  if (goalId && GOAL_BY_ID[goalId]) {
    return GOAL_BY_ID[goalId];
  }
  const normalizedKind = normalizeToken(goalKind);
  if (blockerKind === "llm_required" && normalizedKind === "createfirstworldfeedback") {
    return GOAL_BY_ID["first_session_loop.configure_llm_access"] || null;
  }
  if (blockerKind === "runtime_sync_unavailable" && normalizedKind === "createfirstworldfeedback") {
    return GOAL_BY_ID["first_session_loop.recover_runtime_sync"] || null;
  }
  const aliasedGoalId = GOAL_KIND_ALIASES[normalizedKind];
  return (aliasedGoalId && GOAL_BY_ID[aliasedGoalId]) || null;
}

export function localizeSharedBlockerLabel(blockerKind, locale) {
  const key = String(blockerKind || "").trim();
  if (!key) return null;
  const pair = BLOCKER_LABELS[key];
  return pair ? tr(locale, pair[0], pair[1]) : key;
}

export function localizeSharedCausalityLabel(causalityKind, locale) {
  const key = String(causalityKind || "").trim();
  if (!key) return null;
  const pair = CAUSALITY_LABELS[key];
  return pair ? tr(locale, pair[0], pair[1]) : null;
}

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

function readFiniteNumber(value) {
  if (value === null || value === undefined || value === "") return null;
  const numeric = typeof value === "number" ? value : Number(value);
  return Number.isFinite(numeric) ? numeric : null;
}

export function formatStructuredGameplayMessage(locale, payload, fallbackText = null) {
  if (payload && typeof payload === "object" && !Array.isArray(payload)) {
    const code = String(payload.code || payload.messageCode || payload.message_code || "").trim();
    const params = (payload.params && typeof payload.params === "object") ? payload.params : payload;

    switch (code) {
      case "electricity_shortage": {
        const need = formatLocaleNumber(locale, params.need);
        const have = formatLocaleNumber(locale, params.have);
        return tr(
          locale,
          `电力不足：需要 ${need}，当前可用 ${have}`,
          `Insufficient electricity: need ${need}, have ${have}`,
        );
      }
      case "factory_owner_electricity_shortage": {
        const need = formatLocaleNumber(locale, params.need);
        const have = formatLocaleNumber(locale, params.have);
        return tr(
          locale,
          `工厂归属 Agent 电力不足：需要 ${need}，当前可用 ${have}；排产前请先补充电力`,
          `Insufficient factory-owner electricity: need ${need}, have ${have}; replenish electricity before scheduling this run`,
        );
      }
      case "ledger_material_shortage": {
        const material = String(params.material ?? params.resource ?? "material").trim();
        const ledger = String(params.ledger ?? params.ledgerId ?? "default").trim();
        const need = formatLocaleNumber(locale, params.need);
        const have = formatLocaleNumber(locale, params.have);
        return tr(
          locale,
          `账本 ${ledger} 中 ${material} 不足：需要 ${need}，当前可用 ${have}；排产前请先补充原料`,
          `Insufficient ${material} in ${ledger} ledger: need ${need}, have ${have}; replenish materials before scheduling this run`,
        );
      }
      case "factory_no_free_slot": {
        const factoryId = String(params.factoryId ?? params.factory_id ?? "factory").trim();
        const activeJobs = formatLocaleNumber(locale, params.activeJobs ?? params.active_jobs ?? 0);
        const recipeSlots = formatLocaleNumber(locale, params.recipeSlots ?? params.recipe_slots ?? 0);
        return tr(
          locale,
          `设施 ${factoryId} 当前无空闲执行槽位；请等待在途配方完成（运行中 ${activeJobs} / 槽位上限 ${recipeSlots}）`,
          `Factory ${factoryId} has no free execution slot; wait for a committed recipe completion (active_jobs=${activeJobs} recipe_slots=${recipeSlots})`,
        );
      }
      case "data_cost_advisory": {
        const cost = formatLocaleNumber(locale, params.estimatedDataCost ?? params.estimated_data_cost ?? params.cost);
        return tr(
          locale,
          `数据消耗预估（模拟器参考，非权威）：${cost}`,
          `Data estimate only (simulator advisory; non-authoritative): ${cost}`,
        );
      }
      case "commissioning_break_even_uses": {
        const uses = readFiniteNumber(
          params.uses ?? params.projectedCommissioningServiceUses ?? params.projected_commissioning_service_uses ?? params.breakEvenUses ?? params.break_even_uses,
        );
        if (uses !== null) {
          return trPlural(locale, uses, {
            zh: "预计完成 # 次服务调用后收回投产成本",
            one: "Projected commissioning break-even after # service use",
            other: "Projected commissioning break-even after # service uses",
          });
        }
        break;
      }
      case "wait_ticks_remaining": {
        const ticks = readFiniteNumber(params.ticks ?? params.waitTicks ?? params.wait_ticks);
        if (ticks !== null) {
          return trPlural(locale, ticks, {
            zh: "预计还需等待 # 个世界时刻",
            one: "Wait # tick before retrying",
            other: "Wait # ticks before retrying",
          });
        }
        break;
      }
      case "goal_blocked_by": {
        const blockerKind = String(params.blockerKind ?? params.blocker_kind ?? "unknown").trim();
        return tr(
          locale,
          `当前目标因 ${blockerKind} 受阻`,
          `Current goal is blocked by ${blockerKind}`,
        );
      }
      default:
        break;
    }

    const breakEvenUses = readFiniteNumber(
      payload.projectedCommissioningServiceUses
        ?? payload.projected_commissioning_service_uses
        ?? payload.breakEvenUses
        ?? payload.break_even_uses,
    );
    if (breakEvenUses !== null) {
      return trPlural(locale, breakEvenUses, {
        zh: "预计完成 # 次服务调用后收回投产成本",
        one: "Projected commissioning break-even after # service use",
        other: "Projected commissioning break-even after # service uses",
      });
    }

    const estimatedDataCost = readFiniteNumber(payload.estimatedDataCost ?? payload.estimated_data_cost);
    if (estimatedDataCost !== null) {
      const formattedCost = formatLocaleNumber(locale, estimatedDataCost);
      return tr(
        locale,
        `数据消耗预估（模拟器参考，非权威）：${formattedCost}`,
        `Data estimate only (simulator advisory; non-authoritative): ${formattedCost}`,
      );
    }

    const waitTicks = readFiniteNumber(payload.waitTicks ?? payload.wait_ticks);
    if (waitTicks !== null) {
      return trPlural(locale, waitTicks, {
        zh: "预计还需等待 # 个世界时刻",
        one: "Wait # tick before retrying",
        other: "Wait # ticks before retrying",
      });
    }

    const candidateText = fallbackText ?? payload.message ?? payload.detail ?? payload.reason ?? null;
    return candidateText != null ? localizeGameplayProseText(candidateText, locale) : null;
  }

  const candidate = fallbackText ?? payload;
  return candidate != null ? localizeGameplayProseText(candidate, locale) : null;
}

export function localizeGameplayProseText(value, locale) {
  if (value && typeof value === "object") {
    return formatStructuredGameplayMessage(locale, value);
  }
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

  const structuredAdvisory = (action.advisory && typeof action.advisory === "object")
    ? formatStructuredGameplayMessage(locale, action.advisory)
    : readFiniteNumber(action.estimatedDataCost ?? action.estimated_data_cost) !== null
      ? formatStructuredGameplayMessage(locale, {
        code: "data_cost_advisory",
        params: { estimatedDataCost: action.estimatedDataCost ?? action.estimated_data_cost },
      })
      : null;

  if (rawLabel && matchesViewerLocaleScript(locale, rawLabel) && !structuredAdvisory) {
    label = rawLabel;
  } else if (rawLabel.toLowerCase() === "advance 1 step to create the first world feedback") {
    label = tr(locale, "推进 1 步以创造第一条世界反馈", "Advance 1 step to create the first world feedback");
  } else if (ACTION_LABELS[actionId]) {
    const [zhLabel, enLabel] = ACTION_LABELS[actionId];
    const base = tr(locale, zhLabel, enLabel);
    if (structuredAdvisory) {
      label = isLocaleZh(locale) ? `${base}（${structuredAdvisory}）` : `${base} (${structuredAdvisory})`;
    } else {
      const advisory = extractBalancedOuterAdvisory(rawLabel, enLabel);
      label = advisory
        ? (isLocaleZh(locale) ? `${base}（${localizeActionAdvisory(advisory, locale)}）` : `${base} (${advisory})`)
        : base;
    }
  } else if (actionId.startsWith("m4_site_escrow_beacon:") && isLocaleZh(locale)) {
    const beaconMatch = rawLabel.match(/^post escrow beacon at\s+(.+)$/i);
    label = beaconMatch ? `在 ${beaconMatch[1]} 部署托管信标` : (rawLabel || actionId);
  } else if (!isLocaleZh(locale) && containsCjkText(rawLabel) && actionId) {
    label = actionId;
  }

  const structuredDisabledPayload = action.disabledReasonPayload ?? action.disabled_reason_payload ?? null;
  const disabledReason = structuredDisabledPayload
    ? formatStructuredGameplayMessage(locale, structuredDisabledPayload, action.disabledReason ?? action.disabled_reason ?? null)
    : action.disabledReason
      ? formatStructuredGameplayMessage(locale, action.disabledReason)
      : action.disabledReason;

  return {
    ...action,
    label,
    disabledReason,
  };
}

export function localizeGameplaySnapshotProjection(summary, locale) {
  if (!summary || typeof summary !== "object") return summary;
  const goalEntry = lookupSharedGoalCopy({
    goalId: summary.goalId,
    goalKind: summary.goalKind,
    blockerKind: summary.blockerKind,
  });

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
  const progressDetail = formatStructuredGameplayMessage(locale, summary.progressDetailPayload ?? summary.progressDetail);
  const blockerDetail = formatStructuredGameplayMessage(locale, summary.blockerDetailPayload ?? summary.blockerDetail);
  const blockerSupplementalDetail = formatStructuredGameplayMessage(locale, summary.blockerSupplementalDetail);
  const narrativeBlockerDetail = formatStructuredGameplayMessage(locale, summary.narrativeBlockerDetail);
  const nextStepHint = formatStructuredGameplayMessage(locale, summary.nextStepHintPayload ?? summary.nextStepHint);
  const narrativeNextStep = formatStructuredGameplayMessage(locale, summary.narrativeNextStep);
  const branchHint = formatStructuredGameplayMessage(locale, summary.branchHint);
  const executionCauseDetail = formatStructuredGameplayMessage(locale, summary.executionCauseDetailPayload ?? summary.executionCauseDetail);
  const resumeNextStep = formatStructuredGameplayMessage(locale, summary.resumeNextStep);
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
      effect: formatStructuredGameplayMessage(locale, summary.recentFeedback.effect),
      reason: formatStructuredGameplayMessage(locale, summary.recentFeedback.reason),
      hint: formatStructuredGameplayMessage(locale, summary.recentFeedback.hint),
    }
    : null;

  const controlProof = summary.controlProof && isLocaleZh(locale)
    ? {
      ...summary.controlProof,
      consequence: summary.executionCauseLabel && executionCauseDetail
        ? `${summary.executionCauseLabel}：${executionCauseDetail}`
        : formatStructuredGameplayMessage(locale, summary.controlProof.consequence),
      recovery: recommendedAction?.label || formatStructuredGameplayMessage(locale, summary.controlProof.recovery),
      nextMove: narrativeNextStep || formatStructuredGameplayMessage(locale, summary.controlProof.nextMove),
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
