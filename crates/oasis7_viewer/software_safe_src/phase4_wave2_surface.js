export const CHRONICLE_ALLOWED_KEYS_V1 = ["schema_version", "world_epoch_label", "rules_version", "tick_range", "milestone_kind", "landmark_glyph_flags", "opt_in_display_tag", "receipt_commitment_prefix"];
const CHRONICLE_FORBIDDEN_CANARIES_V1 = ["sk-", "bearer ", "private key", "session_token", "@"];
const MAX_CHRONICLE_CARD_BYTES = 16_384;
const escXml = (v) => String(v ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&apos;" })[c]);
const arr = (a, b, n) => (Array.isArray(a) ? a : Array.isArray(b) ? b : []).slice(0, n);
export function normalizePhase4Wave2Surface(_snapshot, gameplay) {
  const [raw, d] = [gameplay?.phase4_wave2_surface ?? gameplay?.phase4Wave2Surface, gameplay?.tactical_digest ?? gameplay?.tacticalDigest ?? null];
  if ((!raw || typeof raw !== "object") && (!d || typeof d !== "object")) return null;
  const [doctrines, corridor, mt, chronicleSeed] = [Array.isArray(raw?.doctrines) ? raw.doctrines.slice(0, 6) : [], raw?.corridor && typeof raw.corridor === "object" ? raw.corridor : null, raw?.merit_tracks && typeof raw.merit_tracks === "object" ? raw.merit_tracks : null, raw?.chronicle_seed && typeof raw.chronicle_seed === "object" ? raw.chronicle_seed : null];
  const meritTracks = mt ? { tenureGeneration: mt.tenure_generation ?? 1, corridorReliability: mt.corridor_reliability ?? null, frontierSurveyUtility: mt.frontier_survey_utility ?? null, crisisSteward: mt.crisis_steward ?? null } : null;
  const td = d && typeof d === "object" ? { unknownCount: Number(d.prior_outcome_unknown_count ?? d.prior_outcome_unknown?.length ?? 0), recentTriplets: arr(d.recent_triplets, d.recentTriplets, 8), pinnedDilemmas: arr(d.pinned_dilemmas, d.pinnedDilemmas, 2), activeCountdowns: arr(d.active_countdowns, d.activeCountdowns, 6) } : null;
  const tacticalDigest = td && (td.unknownCount > 0 || td.recentTriplets.length || td.pinnedDilemmas.length || td.activeCountdowns.length) ? td : null;
  return doctrines.length || corridor || meritTracks || chronicleSeed || tacticalDigest ? { doctrines, corridor, meritTracks, chronicleSeed, tacticalDigest } : null;
}
export function buildLocalChroniclePostcardExport(candidateSeed, optInDisplayTag) {
  if (!candidateSeed || typeof candidateSeed !== "object" || Array.isArray(candidateSeed)) throw new Error("chronicle_whitelist_violation:non_object");
  const merged = { ...candidateSeed };
  if (optInDisplayTag !== undefined && optInDisplayTag !== null && String(optInDisplayTag).trim() !== "") merged.opt_in_display_tag = String(optInDisplayTag).trim();
  for (const key of Object.keys(merged)) if (!CHRONICLE_ALLOWED_KEYS_V1.includes(key)) throw new Error(`chronicle_whitelist_violation:${key}`);
  const [range, [prefix, kind, epoch]] = [Array.isArray(merged.tick_range) ? merged.tick_range : [], [merged.receipt_commitment_prefix, merged.milestone_kind, merged.world_epoch_label].map((s) => (typeof s === "string" ? s.trim() : ""))];
  const [t0, t1] = [range[0], range[1]];
  const glyphsOk = Array.isArray(merged.landmark_glyph_flags) && merged.landmark_glyph_flags.every((g) => typeof g === "string");
  if (!Number.isInteger(merged.schema_version) || !Number.isInteger(merged.rules_version) || range.length !== 2 || !Number.isInteger(t0) || !Number.isInteger(t1) || t0 < 0 || t0 > t1 || !epoch || !kind || !prefix || prefix.length > 16 || !glyphsOk) throw new Error("chronicle_whitelist_violation:invalid_bounds");
  const jsonText = JSON.stringify(merged);
  for (const canary of CHRONICLE_FORBIDDEN_CANARIES_V1) if (jsonText.toLowerCase().includes(canary)) throw new Error(`chronicle_canary_detected:${canary}`);
  const tagLine = merged.opt_in_display_tag ? ` · ${escXml(merged.opt_in_display_tag)}` : "";
  const svgText = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 190"><rect width="420" height="190" rx="12" fill="#0f172a"/><text x="20" y="36" fill="#38bdf8" font-size="15" font-weight="bold">OASIS7 CHRONICLE · ${escXml(epoch)}${tagLine}</text><text x="20" y="72" fill="#f8fafc" font-size="18">${escXml(kind)}</text><text x="20" y="106" fill="#94a3b8" font-size="13">Ticks ${t0}–${t1} · Rules v${merged.rules_version} · Commit ${escXml(prefix)}</text><text x="20" y="140" fill="#64748b" font-size="11">实机导出受控记录 · 非实时世界入口 / Controlled Local Export · Non-Live</text><metadata>${escXml(jsonText)}</metadata></svg>`;
  const byteLen = new TextEncoder().encode(svgText).length;
  if (byteLen > MAX_CHRONICLE_CARD_BYTES || new TextEncoder().encode(jsonText).length > MAX_CHRONICLE_CARD_BYTES) throw new Error(`chronicle_budget_exceeded:${byteLen}`);
  return { card: merged, jsonText, svgText, byteLength: byteLen };
}
