// Pure read-only view model for AgentServiceRecordViewV1 badges and
// owner_private custom callsign sanitization (zero stat, yield, or buff claims).

export const MAX_CUSTOM_CALLSIGN_SCALARS = 24;

function stripControlChars(raw) {
  let out = "";
  for (const ch of String(raw ?? "")) {
    const code = ch.codePointAt(0) ?? 0;
    if (code >= 0x20 && code !== 0x7f && !(code >= 0x80 && code <= 0x9f)) {
      out += ch;
    }
  }
  return out;
}

export function sanitizeCustomCallsign(raw) {
  const cleaned = stripControlChars(raw).trim();
  if (!cleaned) return null;
  const scalars = Array.from(cleaned);
  return scalars.slice(0, MAX_CUSTOM_CALLSIGN_SCALARS).join("").trim() || null;
}

export function formatServiceBadgeChips(serviceRecord, locale = "en") {
  const badges = Array.isArray(serviceRecord?.badges) ? serviceRecord.badges : [];
  const zh = String(locale || "en").startsWith("zh");
  const chips = [];
  for (const badge of badges) {
    if (!badge || typeof badge !== "object") continue;
    const kind = String(badge.kind || "");
    const value = Number(badge.value || 0);
    if (kind === "first_ingot_founder") {
      chips.push({ kind, label: zh ? "首锭奠基" : "First-Ingot Founder" });
    } else if (kind === "high_radiation_completions" && value > 0) {
      chips.push({
        kind,
        label: zh ? `高辐射完赛 x${value}` : `High-Rad Completions x${value}`,
      });
    } else if (kind === "low_battery_clutch_return" && value > 0) {
      chips.push({
        kind,
        label: zh ? `低电绝境归航 x${value}` : `Low-Battery Clutch x${value}`,
      });
    } else if (kind === "zero_loss_courier_streak" && value > 0) {
      chips.push({
        kind,
        label: zh ? `零损货运连胜 x${value}` : `Zero-Loss Courier x${value}`,
      });
    }
  }
  return chips;
}

export function resolveAgentServiceRecordView(source, locale = "en") {
  const raw = source && typeof source === "object" && "agent_service_record" in source
    ? source.agent_service_record
    : source;
  if (!raw || typeof raw !== "object") return null;
  const agentId = String(raw.agent_id || "").trim();
  const canonicalLabel = String(raw.canonical_label || (agentId ? `Agent ${agentId}` : "")).trim();
  const visibleCustomCallsign = raw.visible_custom_callsign
    ? sanitizeCustomCallsign(raw.visible_custom_callsign)
    : null;
  const badges = formatServiceBadgeChips(raw, locale);
  if (!canonicalLabel && !visibleCustomCallsign && badges.length === 0) return null;
  return {
    agentId,
    canonicalLabel,
    visibleCustomCallsign,
    displayLabel: visibleCustomCallsign || canonicalLabel || agentId,
    badges,
  };
}
