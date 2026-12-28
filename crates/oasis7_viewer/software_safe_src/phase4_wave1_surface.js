export function normalizePhase4Wave1Surface(_snapshot, gameplay) {
  const raw = gameplay?.phase4_wave1_surface ?? gameplay?.phase4Wave1Surface;
  if (!raw || typeof raw !== "object") return null;
  const siteTradeoff = raw.site_tradeoff && typeof raw.site_tradeoff === "object" ? raw.site_tradeoff : null;
  const blueprint = raw.blueprint && typeof raw.blueprint === "object" ? raw.blueprint : null;
  const frontierNote = raw.frontier_note && typeof raw.frontier_note === "object" ? raw.frontier_note : null;
  return siteTradeoff || blueprint || frontierNote ? { siteTradeoff, blueprint, frontierNote } : null;
}
