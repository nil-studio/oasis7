export function claimField(value, ...names) {
  if (!value || typeof value !== "object") return null;
  for (const name of names) {
    if (value[name] !== undefined && value[name] !== null) {
      return value[name];
    }
  }
  return null;
}
export function compactValue(value) {
  if (value === null || value === undefined || value === "") return "-";
  if (typeof value === "number") return Number.isFinite(value) ? String(value) : "-";
  if (typeof value === "boolean") return value ? "true" : "false";
  return String(value);
}
export const MAIN_TOKEN_OC_DECIMALS = 9;
export const MAIN_TOKEN_OC_ATOMIC_SCALE = 1_000_000_000n;
const LEGACY_UNSCALED_ATOMIC_HINT_THRESHOLD = 10_000_000n;

export function parseOcAtomicBigInt(value) {
  if (typeof value === "bigint") return value;
  if (typeof value === "number") {
    return Number.isFinite(value) && Number.isInteger(value) ? BigInt(value) : null;
  }
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (/^-?[0-9]+$/.test(trimmed)) {
      return BigInt(trimmed);
    }
  }
  return null;
}

export function formatOcAtomic(value, decimals = MAIN_TOKEN_OC_DECIMALS, symbol = "OC") {
  const atomic = parseOcAtomicBigInt(value);
  if (atomic === null) return compactValue(value);
  const resolvedDecimals = Number.isInteger(decimals) && decimals >= 0 ? decimals : MAIN_TOKEN_OC_DECIMALS;
  const negative = atomic < 0n;
  const abs = negative ? -atomic : atomic;
  let formatted;
  if (resolvedDecimals === 0) {
    formatted = `${negative ? "-" : ""}${abs.toString()}`;
  } else {
    const scale = resolvedDecimals === MAIN_TOKEN_OC_DECIMALS
      ? MAIN_TOKEN_OC_ATOMIC_SCALE
      : 10n ** BigInt(resolvedDecimals);
    const whole = abs / scale;
    const rem = abs % scale;
    const frac = rem === 0n ? "" : rem.toString().padStart(resolvedDecimals, "0").replace(/0+$/, "");
    formatted = `${negative ? "-" : ""}${whole.toString()}${frac ? `.${frac}` : ""}`;
  }
  return symbol ? `${formatted} ${symbol}` : formatted;
}

export function resolveOcDecimals(container, candidateFields = []) {
  const explicit = claimField(
    container,
    "decimals",
    "token_decimals",
    "main_token_decimals",
    "tokenDecimals",
    "mainTokenDecimals",
  );
  if (explicit !== null) {
    const parsed = Number(explicit);
    if (Number.isInteger(parsed) && parsed >= 0 && parsed <= 18) {
      return parsed;
    }
  }
  for (const fieldValue of candidateFields) {
    if (typeof fieldValue === "bigint") return MAIN_TOKEN_OC_DECIMALS;
    if (typeof fieldValue === "string" && /^-?[0-9]+$/.test(fieldValue.trim())) {
      return MAIN_TOKEN_OC_DECIMALS;
    }
    const atomic = parseOcAtomicBigInt(fieldValue);
    if (atomic !== null && (atomic >= LEGACY_UNSCALED_ATOMIC_HINT_THRESHOLD || atomic <= -LEGACY_UNSCALED_ATOMIC_HINT_THRESHOLD)) {
      return MAIN_TOKEN_OC_DECIMALS;
    }
  }
  return 0;
}

export function claimMoney(value, options = {}) {
  if (value === null || value === undefined || value === "") return compactValue(value);
  if (typeof value === "object") {
    const amount = claimField(value, "amount", "tokens", "balance", "value");
    const symbol = claimField(value, "symbol", "denom", "currency");
    if (amount !== null) {
      const decimals = options.decimals ?? resolveOcDecimals(value, [amount]);
      const resolvedSymbol = options.symbol !== undefined ? options.symbol : (symbol || (decimals > 0 ? "OC" : ""));
      return formatOcAtomic(amount, decimals, resolvedSymbol);
    }
    return compactValue(value);
  }
  const decimals = options.decimals ?? resolveOcDecimals(null, [value]);
  const symbol = options.symbol !== undefined ? options.symbol : (decimals > 0 ? "OC" : "");
  return formatOcAtomic(value, decimals, symbol);
}

function isClaimLocaleZh(locale) {
  const value = String(locale || "").trim().toLowerCase();
  return value === "zh" || value.startsWith("zh-") || value.startsWith("zh_");
}

export function claimQuoteRows(quote, locale = "en") {
  if (!quote || typeof quote !== "object") return [];
  const isZh = isClaimLocaleZh(locale);
  const L = (zh, en) => (isZh ? zh : en);
  const totalUpfront = claimField(quote, "total_upfront_amount", "total_upfront", "totalUpfront", "upfront_total", "upfrontTotal");
  const activationFee = claimField(quote, "activation_fee_amount", "activation_fee", "activationFee");
  const bond = claimField(quote, "claim_bond_amount", "bond", "locked_bond", "lockedBond");
  const upkeep = claimField(quote, "upkeep_per_epoch", "upkeepPerEpoch", "upkeep");
  const eligible = claimField(quote, "eligible_claim_balance", "eligible_balance", "eligibleBalance");
  const liquid = claimField(quote, "transferable_liquid_balance", "liquid_balance", "liquidBalance");
  const restricted = claimField(quote, "restricted_starter_claim_balance", "restricted_starter_balance", "restrictedStarterBalance");
  const autoStarter = claimField(quote, "auto_restricted_starter_claim_amount", "auto_starter_amount", "autoStarterAmount");
  const decimals = resolveOcDecimals(quote, [totalUpfront, activationFee, bond, upkeep, eligible, liquid, restricted, autoStarter]);
  const moneyOpts = { decimals, symbol: decimals > 0 ? "OC" : "" };
  return [
    [L("槽位", "Slot"), claimField(quote, "slot_index", "slot", "slot_id", "slotId", "claim_slot")],
    [L("声望等级", "Reputation tier"), claimField(quote, "reputation_tier", "reputationTier", "tier")],
    [L("已持有 / 上限", "Owned / cap"), [
      claimField(quote, "owned_claim_count", "owned", "owned_count", "ownedCount"),
      claimField(quote, "cap", "claim_cap", "claimCap"),
    ].filter((part) => part !== null && part !== undefined).join(" / ")],
    [L("首付总额", "Total upfront"), totalUpfront !== null ? claimMoney(totalUpfront, moneyOpts) : null],
    [L("激活费", "Activation fee"), activationFee !== null ? claimMoney(activationFee, moneyOpts) : null],
    [L("保证金", "Bond"), bond !== null ? claimMoney(bond, moneyOpts) : null],
    [L("每纪元维护费", "Upkeep / epoch"), upkeep !== null ? claimMoney(upkeep, moneyOpts) : null],
    [L("可用认领余额", "Eligible balance"), eligible !== null ? claimMoney(eligible, moneyOpts) : null],
    [L("流动余额", "Liquid balance"), liquid !== null ? claimMoney(liquid, moneyOpts) : null],
    [L("受限新手余额", "Restricted starter"), restricted !== null ? claimMoney(restricted, moneyOpts) : null],
    [L("自动抵扣新手额", "Auto starter"), autoStarter !== null ? claimMoney(autoStarter, moneyOpts) : null],
    [L("释放冷却", "Cooldown"), claimField(quote, "release_cooldown_epochs", "cooldown_epochs", "cooldownEpochs", "cooldown")],
    [L("宽限纪元", "Grace"), claimField(quote, "grace_epochs", "graceEpochs", "grace")],
    [L("闲置预警", "Idle warning"), claimField(quote, "idle_warning_epochs", "idleWarningEpochs")],
    [L("强制回收", "Forced reclaim"), claimField(quote, "forced_idle_reclaim_epochs", "forcedIdleReclaimEpochs")],
    [L("罚金基点", "Penalty bps"), claimField(quote, "forced_reclaim_penalty_bps", "forcedReclaimPenaltyBps")],
    [L("回收条款", "Reclaim terms"), claimField(quote, "reclaim_terms", "reclaimTerms", "reclaim")],
  ].filter(([, value]) => value !== null && value !== undefined && value !== "");
}
const PRIMARY_CLAIM_QUOTE_LABELS = new Set([
  "Total upfront",
  "Eligible balance",
  "Owned / cap",
  "首付总额",
  "可用认领余额",
  "已持有 / 上限",
]);
const TOTAL_CLAIM_QUOTE_LABELS = new Set(["Total upfront", "首付总额"]);
export function claimQuoteMetricClass(label) {
  return [
    "metric",
    PRIMARY_CLAIM_QUOTE_LABELS.has(label) ? "metric--claim-primary" : null,
    TOTAL_CLAIM_QUOTE_LABELS.has(label) ? "metric--claim-total" : null,
  ].filter(Boolean).join(" ");
}
export function claimTarget(claim) {
  return claimField(claim, "target_agent_id", "targetAgentId", "agent_id", "agentId", "target") || "agent";
}
export function claimStatusText(claim, locale = "en") {
  const status = claimField(claim, "status", "claim_status", "claimStatus") || "active";
  const paidThrough = claimField(claim, "upkeep_paid_through_epoch", "upkeepPaidThroughEpoch");
  const grace = claimField(claim, "grace_remaining_epochs", "graceRemainingEpochs", "grace_remaining", "graceRemaining");
  const releaseReadyIn = claimField(claim, "release_ready_in_epochs", "releaseReadyInEpochs");
  const releaseReadyAt = claimField(claim, "release_ready_at_epoch", "releaseReadyAtEpoch");
  const idleWarningIn = claimField(claim, "idle_warning_in_epochs", "idleWarningInEpochs");
  const reclaim = claimField(claim, "forced_reclaim_in_epochs", "forcedReclaimInEpochs", "forced_reclaim_epoch", "forcedReclaimEpoch", "forced_reclaim_at", "forcedReclaimAt");
  if (isClaimLocaleZh(locale)) {
    const statusMap = {
      active: "生效中",
      release_ready: "可释放",
      cooldown: "冷却中",
      grace: "宽限期",
      reclaimed: "已回收",
    };
    return [
      `状态：${statusMap[status] || status}`,
      paidThrough !== null ? `维护费已缴至纪元 ${paidThrough}` : null,
      releaseReadyIn !== null ? `距离可释放 ${releaseReadyIn} 纪元` : null,
      releaseReadyAt !== null ? `可释放纪元 ${releaseReadyAt}` : null,
      grace !== null ? `剩余宽限 ${grace} 纪元` : null,
      idleWarningIn !== null ? `距离闲置预警 ${idleWarningIn} 纪元` : null,
      reclaim !== null ? `距离强制回收 ${reclaim} 纪元` : null,
    ].filter(Boolean).join(" · ");
  }
  return [
    `status=${status}`,
    paidThrough !== null ? `upkeep paid through epoch ${paidThrough}` : null,
    releaseReadyIn !== null ? `release ready in ${releaseReadyIn}` : null,
    releaseReadyAt !== null ? `release ready at epoch ${releaseReadyAt}` : null,
    grace !== null ? `grace remaining ${grace}` : null,
    idleWarningIn !== null ? `idle warning in ${idleWarningIn}` : null,
    reclaim !== null ? `forced reclaim in ${reclaim}` : null,
  ].filter(Boolean).join(" · ");
}
export function claimOwnedDetail(claim, locale = "en") {
  const restrictedBond = claimField(claim, "claim_bond_locked_restricted_amount", "lockedBondRestricted");
  const liquidBond = claimField(claim, "claim_bond_locked_liquid_amount", "lockedBondLiquid");
  const restrictedSpent = claimField(claim, "upfront_restricted_spent_amount", "upfrontRestrictedSpent");
  const liquidSpent = claimField(claim, "upfront_liquid_spent_amount", "upfrontLiquidSpent");
  const decimals = resolveOcDecimals(claim, [restrictedBond, liquidBond, restrictedSpent, liquidSpent]);
  const moneyOpts = { decimals, symbol: decimals > 0 ? "OC" : "" };
  const fmt = (val) => (val === null || val === undefined ? "-" : claimMoney(val, moneyOpts));
  const isZh = isClaimLocaleZh(locale);
  return [
    claimField(claim, "idle_warning", "idleWarning"),
    claimField(claim, "locked_bond_split", "lockedBondSplit"),
    restrictedBond !== null || liquidBond !== null
      ? (isZh
        ? `保证金 受限=${fmt(restrictedBond)} 流动=${fmt(liquidBond)}`
        : `bond restricted=${fmt(restrictedBond)} liquid=${fmt(liquidBond)}`)
      : null,
    restrictedSpent !== null || liquidSpent !== null
      ? (isZh
        ? `首付 受限=${fmt(restrictedSpent)} 流动=${fmt(liquidSpent)}`
        : `upfront restricted=${fmt(restrictedSpent)} liquid=${fmt(liquidSpent)}`)
      : null,
  ].filter(Boolean).join(" · ");
}
export function releaseClaimActionState(actions) {
  let published = false;
  let disabledReason = null;
  const available = (actions || []).some((action) => {
    const raw = `${action.actionId || ""} ${action.label || ""} ${action.protocolAction || ""}`.toLowerCase();
    const isRelease = raw.includes("release_agent_claim") || raw.includes("release claim") || raw.includes("release_agent");
    if (!isRelease) {
      return false;
    }
    published = true;
    disabledReason = action.disabledReason || disabledReason;
    return !action.disabledReason;
  });
  return { available, published, disabledReason };
}
export function expansionBranchCards(gameplay, locale) {
  const goal = String(gameplay?.goalKind || "").toLowerCase();
  if (goal !== "choosefirstexpansiontradeoff" && goal !== "choosemidlooppath") {
    return [];
  }
  const actions = gameplay?.availableActions || [];
  const recommendations = Array.isArray(gameplay?.branchRecommendations)
    ? gameplay.branchRecommendations
    : [];
  if (recommendations.length === 0) {
    return gameplay?.branchHint ? [{ legacy: true }] : [];
  }
  return recommendations.map((recommendation) => {
    const action = actions.find((candidate) => candidate.actionId === recommendation.actionId) || null;
    const futureBeats = Array.isArray(recommendation.futureBeats) ? recommendation.futureBeats.map((beat) => String(beat || "").trim()) : [];
    const complete = [recommendation.routeLabel, recommendation.immediateGain, recommendation.riskOrLockin, recommendation.nextSessionHook]
      .every((value) => Boolean(String(value || "").trim())) && futureBeats.length === 2 && futureBeats.every(Boolean) && new Set(futureBeats).size === 2;
    return {
      ...recommendation,
      action,
      complete,
      futureBeats,
    };
  });
}
