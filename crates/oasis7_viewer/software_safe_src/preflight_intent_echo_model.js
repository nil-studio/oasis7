// Pure read-only model helpers for PreFlightIntentEchoV1 preview & risk posture pills.
// Mirrors oasis7_world_projection::preflight_intent_echo without mutating state or submitting.

export const RISK_POSTURE_OPTIONS = Object.freeze([
  Object.freeze({ code: "halt_on_risk", zhLabel: "遇险即停", enLabel: "Halt on Risk" }),
  Object.freeze({ code: "balanced", zhLabel: "平衡推进", enLabel: "Balanced" }),
  Object.freeze({ code: "sprint_to_cap", zhLabel: "满载冲刺", enLabel: "Sprint to Cap" }),
]);

const MICRO_CONTROL_NEEDLES = [
  "走到坐标",
  "坐标",
  "走过去",
  "一步步",
  "手动移动",
  "手动搬",
  "路径点",
  "槽位",
  "跳过配方",
  "step by step",
  "per-tick",
  "waypoint",
  "coordinate",
  "poke slot",
  "container slot",
  "direct inventory",
  "bypass recipe",
  "walk to",
  "move to (",
  "goto (",
];

function containsAsciiTerm(lower, term) {
  const escaped = term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?<![a-z0-9])${escaped}(?![a-z0-9])`).test(lower);
}

function inferSupportedAgencyClass(text, lower) {
  if (
    text.includes("铁锭") || text.includes("冶炼") ||
    containsAsciiTerm(lower, "iron_ingot") || containsAsciiTerm(lower, "iron ingot") ||
    containsAsciiTerm(lower, "smelt") || containsAsciiTerm(lower, "refine")
  ) return "refine_iron_ingot";
  if (
    text.includes("铁矿") || text.includes("采矿") || text.includes("挖矿") ||
    containsAsciiTerm(lower, "ore") || containsAsciiTerm(lower, "mine")
  ) return "mine_ore";
  if (
    text.includes("电厂") || text.includes("发电") ||
    containsAsciiTerm(lower, "power_plant") || containsAsciiTerm(lower, "power plant") ||
    containsAsciiTerm(lower, "electricity")
  ) return "build_power_plant";
  if (
    text.includes("矿渣") || text.includes("炉渣") || text.includes("副产") ||
    containsAsciiTerm(lower, "slag") || containsAsciiTerm(lower, "byproduct")
  ) return "clear_byproduct";
  return "standing_delegation";
}

export function pickLocalizedEchoText(field, locale) {
  if (!field) return "";
  if (typeof field === "string") return field;
  const zh = String(locale || "en").startsWith("zh");
  return String((zh ? field.zh_cn || field.en_us : field.en_us || field.zh_cn) || "");
}

export function detectFineGrainActionTranslation(rawGoalText) {
  const trimmed = String(rawGoalText || "").trim();
  if (!trimmed) return null;
  const lower = trimmed.toLowerCase();
  const matchedPhrase = MICRO_CONTROL_NEEDLES.find(
    (needle) => trimmed.includes(needle) || lower.includes(needle),
  );
  if (!matchedPhrase) return null;
  const supportedAgencyClass = inferSupportedAgencyClass(trimmed, lower);
  return {
    matched_phrase: matchedPhrase,
    supported_agency_class: supportedAgencyClass,
    explanation: {
      zh_cn: `已将细粒度指令「${matchedPhrase}」折算为受支持的间接目标类型 \`${supportedAgencyClass}\`。`,
      en_us: `Translated fine-grain instruction "${matchedPhrase}" into supported agency class \`${supportedAgencyClass}\`.`,
    },
  };
}

export function isEchoStale(echo, liveWorldRevision) {
  if (!echo || echo.stale_if_world_revision_past == null || liveWorldRevision == null) {
    return false;
  }
  const live = Number(liveWorldRevision);
  const cutoff = Number(echo.stale_if_world_revision_past);
  return Number.isFinite(live) && Number.isFinite(cutoff) && live > cutoff;
}

export function deriveLiveWorldRevision(core, explicitRevision = null) {
  let maxRev = null;
  const consider = (value) => {
    if (value == null || value === "") return;
    const num = Number(value);
    if (Number.isFinite(num) && (maxRev == null || num > maxRev)) maxRev = num;
  };
  consider(explicitRevision);
  for (const feed of [core?.state?.worldFeed, core?.worldFeed]) {
    consider(feed?.latestEventSeq);
    if (Array.isArray(feed?.events)) {
      for (const ev of feed.events) consider(ev?.event_seq);
    }
  }
  consider(core?.state?.snapshot?.player_gameplay?.dilemma_inbox?.latest_known_event_seq);
  return maxRev;
}

export function resolvePreFlightEchoView(playerGameplay, options = {}) {
  const {
    posture = "balanced",
    draftText = "",
    liveWorldRevision = null,
    locale = "en",
  } = options;
  const presets = playerGameplay?.preflight_intent_echo_presets;
  const baseEcho = (presets && presets[posture]) || playerGameplay?.preflight_intent_echo || null;
  if (!baseEcho) return null;
  const zh = String(locale || "en").startsWith("zh");
  const trimmedDraft = String(draftText || "").trim();
  const translation = trimmedDraft
    ? detectFineGrainActionTranslation(trimmedDraft)
    : baseEcho.fine_grain_action_translation || null;
  const primaryGoalLine = translation
    ? (zh
      ? `目标：${trimmedDraft || pickLocalizedEchoText(baseEcho.primary_goal_line, locale)}（已内联折算为 \`${translation.supported_agency_class}\`）`
      : `Goal: ${trimmedDraft || pickLocalizedEchoText(baseEcho.primary_goal_line, locale)} (translated inline to \`${translation.supported_agency_class}\`)`)
    : trimmedDraft
      ? (zh ? `首要目标：${trimmedDraft}` : `Primary goal: ${trimmedDraft}`)
      : pickLocalizedEchoText(baseEcho.primary_goal_line, locale);
  const stale = isEchoStale(baseEcho, liveWorldRevision);
  return {
    posture: baseEcho.risk_posture || posture,
    draftPhaseLabel: zh
      ? "出征前复诵草稿 · 草稿 ≠ 已提交 ≠ 已生效"
      : "Draft Preview · draft != submitted != applied",
    isStale: stale,
    staleBadgeLabel: stale
      ? (zh
        ? `草稿基准已过期（rev ${baseEcho.evaluated_at_world_revision} < ${liveWorldRevision}），提交前须重新校验`
        : `Stale preview (rev ${baseEcho.evaluated_at_world_revision} < ${liveWorldRevision}); re-check before submit`)
      : "",
    primaryGoalLine,
    guardrailCeilingLine: pickLocalizedEchoText(baseEcho.guardrail_ceiling_line, locale),
    postureDispositionLine: pickLocalizedEchoText(baseEcho.posture_disposition_line, locale),
    translationNote: translation ? pickLocalizedEchoText(translation.explanation, locale) : "",
    resolvedGuardrails: baseEcho.resolved_guardrails || null,
    evaluatedAtWorldRevision: baseEcho.evaluated_at_world_revision,
    staleIfWorldRevisionPast: baseEcho.stale_if_world_revision_past,
    mutatesWorldState: false,
  };
}
