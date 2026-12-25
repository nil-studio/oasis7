function normalizeGameplayToken(value) {
  return String(value || "")
    .trim()
    .toLowerCase()
    .replaceAll("_", "")
    .replaceAll("-", "")
    .replaceAll(".", "");
}

function containsCjk(value) {
  return /[\u3400-\u9fff]/.test(String(value || ""));
}

function textMatchesLocale(locale, value, localeText) {
  const trimmed = String(value || "").trim();
  if (!trimmed) {
    return false;
  }
  const isZh = localeText(locale, true, false) === true;
  return isZh ? containsCjk(trimmed) : !containsCjk(trimmed);
}

function resolveStructuredActionCopy(locale, localeText, recommendedAction, fallbackLabel) {
  if (textMatchesLocale(locale, fallbackLabel, localeText)) {
    return String(fallbackLabel).trim();
  }
  const actionToken = normalizeGameplayToken(
    recommendedAction?.actionId || recommendedAction?.protocolAction || fallbackLabel,
  );
  if (actionToken === "claimfirstagent") {
    return localeText(locale, "认领第一个 Agent", "Claim the first Agent");
  }
  if (actionToken === "claimstarteroc") {
    return localeText(locale, "领取第一笔启动 OC", "Claim starter OC");
  }
  if (actionToken === "buildfactorysmeltermk1" || actionToken.includes("smeltermk1")) {
    return localeText(locale, "排队建造一型冶炼炉", "Queue Smelter MK1 construction");
  }
  if (actionToken === "advancestep" || actionToken === "livecontrolstep") {
    return localeText(locale, "推进世界一步", "Advance 1 step");
  }
  if (actionToken === "requestsnapshot") {
    return localeText(locale, "刷新世界快照", "Refresh gameplay snapshot");
  }
  if (actionToken === "resumeplay" || actionToken === "livecontrolplay") {
    return localeText(locale, "继续运行世界", "Resume live play");
  }
  if (actionToken === "pauseplay" || actionToken === "livecontrolpause") {
    return localeText(locale, "暂停世界运行", "Pause live play");
  }
  const executeKind = normalizeGameplayToken(recommendedAction?.executeKind);
  if (executeKind === "step") {
    return localeText(locale, "推进世界一步", "Advance the world one step");
  }
  if (executeKind === "play") {
    return localeText(locale, "继续运行世界", "Keep the world running");
  }
  if (executeKind === "requestsnapshot") {
    return localeText(locale, "刷新世界快照", "Refresh world snapshot");
  }
  if (executeKind === "agentchat") {
    return localeText(locale, "向选中 Agent 发送消息", "Message the selected agent");
  }
  if (executeKind === "gameplayaction") {
    return localeText(locale, "提交推荐玩法动作", "Submit recommended gameplay action");
  }
  return null;
}

export function buildGameplayEconomicSurface({
  locale,
  localeText,
  gameplay,
  availableActions: _availableActions,
  recommendedAction,
  recentFeedback,
  blockerLabel,
  narrativeNextStep,
  lastWorldChange,
}) {
  const goalKind = normalizeGameplayToken(gameplay.goal_kind);
  const blockerKind = normalizeGameplayToken(gameplay.blocker_kind);
  const rawBlockerDetail = gameplay.blocker_detail || recentFeedback?.reason || null;
  const localizedBlockerDetail = textMatchesLocale(locale, rawBlockerDetail, localeText)
    ? String(rawBlockerDetail).trim()
    : null;
  const rawFallbackLabel = gameplay.fallback_action_label || recommendedAction?.label || null;
  const fallbackLabel = resolveStructuredActionCopy(
    locale,
    localeText,
    recommendedAction,
    rawFallbackLabel,
  );

  const input = (() => {
    if (blockerKind === "materialshortage") {
      return localeText(
        locale,
        localizedBlockerDetail
          ? `当前关键投入缺口是物料链：${localizedBlockerDetail}`
          : "当前关键投入缺口是物料链，先把原料重新接上。",
        localizedBlockerDetail
          ? `The gating input is the material chain: ${localizedBlockerDetail}`
          : "The gating input is the material chain; restore raw material flow first.",
      );
    }
    if (blockerKind === "powershortage") {
      return localeText(
        locale,
        localizedBlockerDetail
          ? `当前关键投入缺口是供电：${localizedBlockerDetail}`
          : "当前关键投入缺口是供电，先恢复能量再谈扩产。",
        localizedBlockerDetail
          ? `The gating input is power availability: ${localizedBlockerDetail}`
          : "The gating input is power availability; restore energy before expanding.",
      );
    }
    if (blockerKind === "governancegate") {
      return localeText(
        locale,
        localizedBlockerDetail
          ? `当前关键投入缺口是许可或治理前提：${localizedBlockerDetail}`
          : "当前关键投入缺口是许可或治理前提，先补齐访问资格。",
        localizedBlockerDetail
          ? `The gating input is permission/governance: ${localizedBlockerDetail}`
          : "The gating input is permission/governance; satisfy the access prerequisite first.",
      );
    }
    if (blockerKind === "runtimesnapshotemptyentities") {
      return localeText(
        locale,
        "当前处于新用户空世界引导阶段，先认领第一个 Agent。",
        localizedBlockerDetail
          ? `The gating input is initial world onboarding: ${localizedBlockerDetail}`
          : "This is an empty new-user world; claim the first Agent to begin.",
      );
    }
    if (goalKind === "createfirstworldfeedback") {
      return localeText(
        locale,
        "当前投入不是更多库存，而是 1 次已提交的世界推进加 1 次可读状态变化。",
        "The current input is not more inventory; it is one committed world step plus one readable delta.",
      );
    }
    if (goalKind === "startfactoryrun") {
      return localeText(
        locale,
        "当前投入是能持续一个完整周期的配方、原料和供电，而不是一次性点亮。",
        "The current input is a recipe, materials, and power that can survive one full cycle, not a one-off ignition.",
      );
    }
    if (goalKind === "turnmaterialflowintooutput") {
      return localeText(
        locale,
        "当前投入是把原料流真正推过产线，直到它变成首个制成品。",
        "The current input is pushing material flow all the way through the line until it becomes first finished output.",
      );
    }
    if (goalKind === "stabilizefirstline" || goalKind === "establishfirstcapability") {
      return localeText(
        locale,
        "当前投入是让第一条线能扛住一次中断并恢复，而不是只完成一次幸运产出。",
        "The current input is making the first line survive one interruption and recover, not just finishing one lucky output.",
      );
    }
    if (goalKind === "choosefirstexpansiontradeoff" || goalKind === "choosemidlooppath") {
      return localeText(
        locale,
        "当前投入是一条已证明可用的能力线，以及一个值得付出机会成本的新分支。",
        "The current input is one proven capability line plus a branch worth its opportunity cost.",
      );
    }
    const objectiveCandidate = [gameplay.objective, gameplay.progress_detail].find((candidate) =>
      textMatchesLocale(locale, candidate, localeText),
    );
    return objectiveCandidate
      || localeText(
        locale,
        "当前还没有发布更细的经济投入说明。",
        "No finer-grained economic input explanation is published yet.",
      );
  })();

  const outputCandidate = [lastWorldChange, recentFeedback?.effect, gameplay.progress_detail].find(
    (candidate) => textMatchesLocale(locale, candidate, localeText),
  );
  const output = outputCandidate
    || localeText(
      locale,
      "当前还没有新的世界级结果；先看阻塞与下一步。",
      "There is no new world-level result yet; read the blocker and next step first.",
    );

  const unlockedValue = (() => {
    if (goalKind === "createfirstworldfeedback") {
      return localeText(
        locale,
        "一旦看见第一条已提交的世界变化，你拿到的是“我的命令真的会改世界”的信任，而不是单纯一条日志。",
        "Once the first committed delta lands, you gain trust that your command truly changes the world, not just another log line.",
      );
    }
    if (goalKind === "recovercapability") {
      return localeText(
        locale,
        "修复后恢复的是已有能力位，而不是被迫从旁观状态重开一条完全新线。",
        "Repair restores an existing capability slot instead of forcing you to restart from a watch-only state.",
      );
    }
    if (goalKind === "startfactoryrun" || goalKind === "turnmaterialflowintooutput") {
      return localeText(
        locale,
        "这一拍的新用途，是把原料和站点从“摆着”变成“能稳定产出下一种东西”。",
        "The new use here is turning idle materials and a site into something that can reliably produce the next thing.",
      );
    }
    if (goalKind === "stabilizefirstline" || goalKind === "establishfirstcapability") {
      return localeText(
        locale,
        "这一拍的新用途，是把一次性成果升级成可重复调用的能力位与恢复弹性。",
        "The new use here is upgrading a one-off success into a reusable capability slot with recovery elasticity.",
      );
    }
    if (goalKind === "choosefirstexpansiontradeoff" || goalKind === "choosemidlooppath") {
      return localeText(
        locale,
        "这一拍的新用途，是给你一个真正不同的增长或专业化分支，而不是继续重复同一循环。",
        "The new use here is unlocking a genuinely different growth or specialization branch instead of repeating the same loop.",
      );
    }
    return localeText(
      locale,
      "当前系统正在把“继续推进”转化为新的可操作能力，而不是单纯累加库存数字。",
      "The system is trying to frame this step as new leverage, not just bigger stockpile numbers.",
    );
  })();

  // Retain the wire adapter name; this is observation/action guidance, not
  // a domain assessment or a promise that a repair is available.
  const repairAction = (() => {
    if (fallbackLabel) {
      return rawBlockerDetail
        ? localeText(
          locale,
          `${fallbackLabel}，然后检查提交结果及阻塞状态是否变化。`,
          `${fallbackLabel}, then inspect the committed result and whether the blocker changed.`,
        )
        : fallbackLabel;
    }
    const localizedNextStep = textMatchesLocale(locale, narrativeNextStep, localeText)
      ? narrativeNextStep
      : null;
    return localizedNextStep
      || localeText(
        locale,
        "请先读取下一步指引并检查当前状态。",
        "Read the next-step guidance and inspect the current state.",
      );
  })();

  const nextValue = (() => {
    if (textMatchesLocale(locale, gameplay.branch_hint, localeText)) {
      return gameplay.branch_hint;
    }
    if (goalKind === "recovercapability") {
      return localeText(
        locale,
        "完成这次修复后，停住的产线会重新变成可经营能力。",
        "Once this repair holds, the stalled line becomes an operable capability again.",
      );
    }
    if (goalKind === "stabilizefirstline" || goalKind === "establishfirstcapability") {
      return localeText(
        locale,
        "稳定性会把一次成功变成后续扩张、恢复或分工的前提。",
        "Stability turns one success into the prerequisite for expansion, recovery, or specialization.",
      );
    }
    if (goalKind === "choosefirstexpansiontradeoff" || goalKind === "choosemidlooppath") {
      return localeText(
        locale,
        "下一步会改变你拿到的能力类型，而不只是把同一种产出做得更多。",
        "The next move changes the kind of leverage you get, not just the amount of the same output.",
      );
    }
    if (goalKind === "createfirstworldfeedback") {
      return localeText(
        locale,
        "先确认第一条世界反馈，后面的工业选择才不再像盲按按钮。",
        "Confirm the first world feedback so later industrial choices stop feeling blind.",
      );
    }
    const localizedNextStep = textMatchesLocale(locale, narrativeNextStep, localeText)
      ? narrativeNextStep
      : null;
    return localizedNextStep
      || localeText(
        locale,
        "下一步应该带来新的用途、恢复弹性或更清晰的分支价值。",
        "The next move should create new use, recovery elasticity, or a clearer branch value.",
      );
  })();

  return {
    input,
    output,
    unlockedValue,
    repairAction,
    nextValue,
    blockerLabel: textMatchesLocale(locale, blockerLabel, localeText) ? blockerLabel : null,
  };
}
