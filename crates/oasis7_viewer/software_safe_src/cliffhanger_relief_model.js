// Pure read-only model helpers for NextDispatchCliffhangerViewV1 and AsyncReliefEchoV1.
// Mirrors oasis7_world_projection::cliffhanger_and_relief_echo without mutating world state.

export const CLIFFHANGER_MIN_PROGRESS_BPS = 7000;
export const CLIFFHANGER_MAX_PROGRESS_BPS = 9500;

export const ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS = [
  "taker_balance",
  "taker_electricity",
  "taker_route",
  "taker_intent",
  "custom_callsign",
  "provider_custom_callsign",
  "taker_custom_callsign",
  "taker_agent_id",
  "taker_material_ledger",
  "taker_private_state",
];

function pickLocalized(value, locale) {
  if (!value) return "";
  if (typeof value === "string") return value;
  const zh = String(locale || "en").startsWith("zh");
  return String(zh ? (value.zh_cn || value.en_us || "") : (value.en_us || value.zh_cn || ""));
}

export function sanitizeReliefEcho(value) {
  if (Array.isArray(value)) return value.map(sanitizeReliefEcho);
  if (!value || typeof value !== "object") return value;
  const out = {};
  for (const [k, v] of Object.entries(value)) {
    if (ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS.includes(k)) continue;
    out[k] = sanitizeReliefEcho(v);
  }
  return out;
}

export function resolveCliffhangerView(playerGameplay, locale) {
  const raw = playerGameplay?.next_dispatch_cliffhanger;
  if (!raw || typeof raw !== "object") return null;
  const bps = Number(raw.progress_bps);
  if (!Number.isFinite(bps) || bps < CLIFFHANGER_MIN_PROGRESS_BPS || bps > CLIFFHANGER_MAX_PROGRESS_BPS) {
    return null;
  }
  return {
    milestoneId: String(raw.milestone_id || ""),
    milestoneKind: String(raw.milestone_kind || ""),
    completedUnits: Number(raw.completed_units || 0),
    targetUnits: Number(raw.target_units || 0),
    progressBps: bps,
    progressPct: Math.floor(bps / 100),
    remainingTicksOrUnits: Number(raw.remaining_ticks_or_units || 0),
    milestoneSummary: pickLocalized(raw.milestone_summary, locale),
    headline: pickLocalized(raw.headline, locale),
  };
}

export function resolveAsyncReliefEchoes(playerGameplay, locale) {
  const rawList = playerGameplay?.async_relief_echoes;
  if (!Array.isArray(rawList) || rawList.length === 0) return [];
  return rawList
    .filter((item) => item && typeof item === "object")
    .map((item) => {
      const clean = sanitizeReliefEcho(item);
      return {
        settlementId: String(clean.settlement_id || ""),
        facilityOrBeaconId: String(clean.facility_or_beacon_id || ""),
        siteOrLocationId: String(clean.site_or_location_id || ""),
        reliefKind: String(clean.relief_kind || ""),
        settledAtTick: Number(clean.settled_at_tick || 0),
        crisisContextTag: clean.crisis_context_tag ? String(clean.crisis_context_tag) : null,
        cumulativeUniqueAssistedCount: Number(clean.cumulative_unique_assisted_count || 0),
        counterpartyPublicLabel: pickLocalized(clean.counterparty_public_label, locale),
        summaryLine: pickLocalized(clean.summary_line, locale),
        issuesLedgerReward: false,
      };
    });
}
