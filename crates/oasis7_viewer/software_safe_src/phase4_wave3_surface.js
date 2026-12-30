const MAX_WAVE3_SURFACE_UTF8_BYTES = 716;
const FORBIDDEN_WAVE3_KEYS = [
  "private_key",
  "session_token",
  "system_prompt",
  "raw_prompt",
  "email",
  "available_liquid_oc",
  "restricted_starter_claim_oc",
  "held_oc",
  "contributions_by_principal",
  "verified_claims_by_principal",
];

function utf8ByteLength(value) {
  const json = JSON.stringify(value);
  return typeof TextEncoder !== "undefined" ? new TextEncoder().encode(json).length : json.length;
}

export function normalizePhase4Wave3Surface(_snapshot, gameplay) {
  const raw = gameplay?.phase4_wave3_surface ?? gameplay?.phase4Wave3Surface;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const serialized = JSON.stringify(raw);
  if (utf8ByteLength(raw) > MAX_WAVE3_SURFACE_UTF8_BYTES) return null;
  for (const key of FORBIDDEN_WAVE3_KEYS) {
    if (serialized.includes(`"${key}":`)) return null;
  }
  const plaques = Array.isArray(raw.featured_plaques)
    ? raw.featured_plaques
        .filter((p) => p && typeof p.label === "string" && typeof p.tag === "string")
        .slice(0, 4)
    : [];
  return {
    activeSeasonId: typeof raw.active_season_id === "string" ? raw.active_season_id : null,
    chapterThemeCode: typeof raw.chapter_theme_code === "string" ? raw.chapter_theme_code : null,
    chapterRemainingTicks: Number.isFinite(raw.chapter_remaining_ticks) ? Number(raw.chapter_remaining_ticks) : null,
    recordedMilestoneCount: Number(raw.recorded_milestone_count ?? 0),
    archivedMonumentCount: Number(raw.archived_monument_count ?? 0),
    activeBountyCount: Number(raw.active_bounty_count ?? 0),
    activeStormPoolCount: Number(raw.active_storm_pool_count ?? 0),
    viewerOrgTier: typeof raw.viewer_org_tier === "string" ? raw.viewer_org_tier : "none",
    activeSc32Pilot: typeof raw.active_sc32_pilot === "string" ? raw.active_sc32_pilot : null,
    featuredPlaques: plaques,
    truncated: Boolean(raw.truncated),
  };
}
