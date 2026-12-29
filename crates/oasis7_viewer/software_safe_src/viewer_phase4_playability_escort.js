import { normalizeIndustrialStarterProfile } from "./industrial_starter_outcome.js";
import { createViewerUserPreferencesStore } from "./viewer_user_preferences_store.js";
import { removeSafeStorageItem } from "./runtime_primitives/safe_storage_primitive.js";

export const PHASE4_EXPERT_AUDIT_STORAGE_PREFIX = "oasis7.viewer.expert_full_audit";
export const PHASE4_SOUND_CUES_STORAGE_PREFIX = "oasis7.viewer.sound_cues";
export const MAX_AUDIO_CUES_PER_5S_WINDOW = 2;
export const AUDIO_RATE_LIMIT_WINDOW_MS = 5000;
export const DEFAULT_CUE_VOLUME_PCT = 25;

const KNOWN_ACTIVE_DEPOT_STATUSES = new Set(["active", "healthy", "nominal", "online", "ready"]);
const KNOWN_DEGRADED_DEPOT_STATUSES = new Set(["degraded", "offline", "retired", "disabled", "stalled"]);

function isQuoteActive(quote, requestState) {
  if (quote != null && typeof quote === "object" && Object.keys(quote).length > 0) {
    return true;
  }
  const st = String(requestState?.status || "idle").trim().toLowerCase();
  return Boolean(st && st !== "idle");
}

function clampVolumePct(raw) {
  const num = Number(raw);
  if (!Number.isFinite(num)) return DEFAULT_CUE_VOLUME_PCT;
  return Math.max(0, Math.min(100, Math.round(num)));
}

export function resolveGameplayProgressionTier(state) {
  const gp = state?.snapshot?.player_gameplay || state?.playerGameplay || {};
  const normalizedStarter = normalizeIndustrialStarterProfile(gp?.starter_industrial_feasibility, gp?.gameplay_capability?.energy_loop);
  const starterOutcome = normalizedStarter || state?.starterIndustrialOutcome || gp?.starter_industrial_outcome || null;
  const charter = gp?.regional_charter || null;
  const charterVerified = String(
    gp?.regional_charter_lane_status || charter?.lane_status || "",
  ).toLowerCase() === "verified_charter_contribution";
  const governanceEligible = Boolean(
    gp?.governance_eligible
    || gp?.charter_hall_unlocked
    || gp?.regional_milestone_achieved
    || charterVerified
    || (Array.isArray(gp?.governance_proposals) && gp.governance_proposals.length > 0),
  );
  if (governanceEligible) {
    return 3;
  }

  const relayEdges = resolveActiveStandingPolicyRelayEdges(gp);
  const controlledSitesCount = Number(
    gp?.controlled_site_count
    ?? (Array.isArray(gp?.controlled_site_ids) ? gp.controlled_site_ids.length : 0),
  );
  const controlledAgentsCount = Number(
    gp?.controlled_agent_count
    ?? (Array.isArray(gp?.controlled_agent_ids) ? gp.controlled_agent_ids.length : 0),
  );
  const hasCharterDemand = Boolean(charter && (charter.material_kind || charter.demanded_material));
  const hasBeaconsOrDepots = (Array.isArray(gp?.readable_site_beacons) && gp.readable_site_beacons.length > 0)
    || (Array.isArray(gp?.visible_spatial_crises) && gp.visible_spatial_crises.length > 0)
    || (Array.isArray(gp?.micro_depot_facilities) && gp.micro_depot_facilities.length > 0);
  if (
    controlledSitesCount >= 2
    || controlledAgentsCount >= 2
    || relayEdges.length > 0
    || hasCharterDemand
    || hasBeaconsOrDepots
  ) {
    return 2;
  }

  const firstSettled = Boolean(
    starterOutcome?.settled
    || gp?.first_product_settled
    || gp?.gameplay_capability?.energy_loop?.first_product_settled
    || Number(gp?.completed_recipe_jobs || 0) >= 1,
  );
  const hasSensorPack = typeof gp?.sensor_pack_remaining_service_units === "number"
    && gp.sensor_pack_remaining_service_units >= 0
    && gp.sensor_pack_remaining_service_units < 0xffffffff;
  const hasStandingPolicies = Array.isArray(gp?.standing_policies) && gp.standing_policies.length > 0;
  if (firstSettled || hasSensorPack || hasStandingPolicies) {
    return 1;
  }

  return 0;
}

export function resolveVisibleQuotePanelsForTier({ tier = 0, expertFullAudit = false, state = null } = {}) {
  const gp = state?.snapshot?.player_gameplay || {};
  const blockerText = String(
    gp?.primary_blocker_kind
    || gp?.primary_intent?.blocker_kind
    || state?.primaryBlockerKind
    || "",
  ).toLowerCase();
  const powerElevated = /power|electricity|battery|stall/.test(blockerText);
  const transferElevated = /material|shortage|input|transfer|backpressure|output_full|container/.test(blockerText);
  const validationElevated = /validation|product|module/.test(blockerText);

  const full = Boolean(expertFullAudit) || tier >= 3;
  return {
    tier,
    expertFullAudit: Boolean(expertFullAudit),
    scheduleRecipe: full || tier >= 1 || transferElevated || isQuoteActive(state?.scheduleRecipeQuote, state?.scheduleRecipeQuoteRequest),
    powerSurvival: full || tier >= 1 || powerElevated || isQuoteActive(state?.powerSurvivalQuote, state?.powerSurvivalQuoteRequest),
    fragmentRefill: full || tier >= 1 || isQuoteActive(state?.fragmentRefillPreview, state?.fragmentRefillPreviewRequest),
    powerSale: full || tier >= 2 || isQuoteActive(state?.powerSaleQuote, state?.powerSaleQuoteRequest),
    transferMaterial: full || tier >= 2 || transferElevated || isQuoteActive(state?.transferMaterialQuote, state?.transferMaterialQuoteRequest),
    marketDecision: full || tier >= 2 || isQuoteActive(state?.marketQuoteDecision, state?.marketQuoteDecisionRequest),
    productValidation: full || validationElevated || isQuoteActive(state?.productValidationQuote, state?.productValidationQuoteRequest),
    refineLegacy: Boolean(expertFullAudit) || isQuoteActive(state?.refineQuotePreflight, state?.refineQuoteRequest),
    warDeclaration: Boolean(expertFullAudit) || isQuoteActive(state?.warDeclarationQuote, state?.warDeclarationQuoteRequest),
    governanceVote: full || isQuoteActive(state?.governanceVoteQuote, state?.governanceVoteQuoteRequest),
  };
}

export function createExpertAuditPreferenceControl({ windowRef } = {}) {
  const store = createViewerUserPreferencesStore({
    windowRef,
    definitions: {
      expertFullAudit: {
        storagePrefix: PHASE4_EXPERT_AUDIT_STORAGE_PREFIX,
        fallbackValue: false,
        deserialize: (raw) => raw === "1",
        serialize: (enabled) => (enabled ? "1" : "0"),
      },
    },
  });
  return Object.freeze({
    read: () => Boolean(store.read("expertFullAudit")),
    write: (enabled) => store.write("expertFullAudit", Boolean(enabled)),
    clear: () => {
      removeSafeStorageItem(windowRef, store.storageKeyFor("expertFullAudit"), "localStorage");
    },
  });
}

export function resolveC10DelegationBridgeModel({ firstProductSettled = false, dismissed = false, locale = "en" } = {}) {
  if (!firstProductSettled || dismissed) {
    return null;
  }
  const zh = String(locale || "en").toLowerCase().startsWith("zh");
  return {
    code: "C10",
    visible: true,
    autoEnablesDelegation: false,
    title: zh ? "从手动首产迈向常驻方针委托" : "Bridge from manual first batch to standing delegation",
    body: zh
      ? "第一笔手动产线已跑通。接下来你无需逐批守在屏幕前——可以为 Agent 设定常驻生产方针与风险护栏，让它在你离线时自主推进并在遇阻时汇总结算战报。"
      : "Your first manual production run has settled. You no longer need to watch every batch—set a standing production policy and risk guardrails so your Agent advances while you are away and summarizes settled dispatches or blockers.",
    learnActionLabel: zh ? "了解有损方针委托" : "Learn about lossy policy delegation",
    skipActionLabel: zh ? "跳过提示，继续手动操作" : "Skip and keep manual control",
  };
}

export const PHASE4_MIDGAME_HELP_UNITS = Object.freeze({
  H07: Object.freeze({
    id: "inline-help-h07-lossy-posture",
    zh: Object.freeze({
      label: "打开有损方针与三档姿态说明",
      title: "有损方针与三档姿态",
      lines: Object.freeze([
        "你下达的是目标与边界，而非逐帧遥控脚本。提交前三行复诵会标出首要目标、硬性止损护栏与行事姿态：保守姿态优先保电保耐久，平衡姿态兼顾吞吐与储备，激进姿态允许消耗备件冲刺窗口机会。护栏之外的高风险动作仍会停下等你拍板。",
      ]),
    }),
    en: Object.freeze({
      label: "Open lossy policy and posture guidance",
      title: "Lossy Policy & Three Risk Postures",
      lines: Object.freeze([
        "You delegate goals and guardrails rather than step-by-step remote control. Before submission, the three-line intent echo summarizes the primary objective, hard stop limits, and risk posture: Conservative protects power and durability, Balanced sustains steady output, and Opportunistic spends spare capacity to seize timed openings. Actions beyond your guardrails still pause for your decision.",
      ]),
    }),
  }),
  H08: Object.freeze({
    id: "inline-help-h08-sensor-pack-wear",
    zh: Object.freeze({
      label: "打开有限探针寿命与深层盲盒说明",
      title: "有限探针寿命与深层盲盒",
      lines: Object.freeze([
        "未勘探的深层矿袋在探测前对所有报价与接口保密。每次成功深层勘探会消耗 1 点探针可用次数（如 3/4）；次数归零后探针退役，需通过组装厂制造维修件或新探针补给，无法靠反复刷新预览提前剧透矿脉。",
      ]),
    }),
    en: Object.freeze({
      label: "Open SensorPack service wear and subsurface fog guidance",
      title: "Finite SensorPack Wear & Subsurface Fog",
      lines: Object.freeze([
        "Undiscovered subsurface pockets remain hidden from all quotes until surveyed. Each completed deep survey consumes one SensorPack service charge (for example, 3/4 remaining); once depleted, the unit retires until replenished via crafted hardware parts or a replacement pack. Previewing quotes never reveals hidden grades early.",
      ]),
    }),
  }),
  H09: Object.freeze({
    id: "inline-help-h09-fleet-relay-dilemma",
    zh: Object.freeze({
      label: "打开舰队单向接力与困境收件箱说明",
      title: "舰队单向接力与两卡困境收件箱",
      lines: Object.freeze([
        "名下多台机体共享电力护栏但各自校验独立授权：低优清理任务会在缺电时主动礼让主产线，单向接力边会在产出达标且路损受控时自动转运。为避免信息过载，收件箱至多展开 2 张最紧迫决策卡（结果未确认的原操作永远置顶），其余后台机体预警汇总在下方折叠条中。",
      ]),
    }),
    en: Object.freeze({
      label: "Open fleet relay and dilemma inbox guidance",
      title: "One-Way Fleet Relays & Two-Card Dilemma Inbox",
      lines: Object.freeze([
        "Multiple controlled Agents share power guardrails while enforcing per-Agent authority: lower-priority tasks yield power first, and relay edges transfer output once batch and transit-loss limits are met. To prevent overload, the inbox expands at most two top-priority cards—always keeping unconfirmed original operations first—while summarizing remaining fleet alerts in the folded digest bar.",
      ]),
    }),
  }),
  H10: Object.freeze({
    id: "inline-help-h10-storm-beacon-mutual-aid",
    zh: Object.freeze({
      label: "打开空间风暴预警与托管信标说明",
      title: "空间风暴预警与托管信标互助",
      lines: Object.freeze([
        "挂载探针可提前捕获所在区块的空间风暴预警倒计时：你可提前停机避险，也可备好维修件在风暴期履约紧急托管信标或待风暴消退后抢采浅层富矿露头。托管信标须在同站点最新修订下原子交割；公开动态流仅展示匿名物资紧缺度与微仓护航里程碑，不公开交易对手隐私。",
      ]),
    }),
    en: Object.freeze({
      label: "Open spatial storm forecast and escrow beacon guidance",
      title: "Spatial Storm Forecasts & Escrow Beacon Aid",
      lines: Object.freeze([
        "An active SensorPack reveals incoming spatial storm forecasts ahead of impact: you can shut down safely or stock spare parts to fulfill emergency escrow beacons and harvest post-storm shallow outcrops. Escrow beacons settle atomically at co-located sites, and the public World Feed reports only anonymized supply shortages and depot milestones.",
      ]),
    }),
  }),
});

export function getPhase4MidgameHelpUnit(code, locale = "en") {
  const unit = PHASE4_MIDGAME_HELP_UNITS[code];
  if (!unit) return null;
  const zh = String(locale || "en").toLowerCase().startsWith("zh");
  const copy = zh ? unit.zh : unit.en;
  return { id: unit.id, label: copy.label, title: copy.title, lines: [...copy.lines] };
}

const CUE_SPECS = Object.freeze({
  S00: Object.freeze({ durationMs: 180, filterType: "lowpass", cutoffHz: 920, tones: [{ freq: 440, startS: 0, endS: 0.18 }] }),
  S03: Object.freeze({ durationMs: 320, filterType: "lowpass", cutoffHz: 1100, tones: [{ freq: 523.25, startS: 0, endS: 0.15 }, { freq: 659.25, startS: 0.14, endS: 0.32 }] }),
  S04: Object.freeze({ durationMs: 380, filterType: "lowpass", cutoffHz: 1320, tones: [{ freq: 587.33, startS: 0, endS: 0.36 }, { freq: 880, startS: 0.04, endS: 0.38 }] }),
  S05: Object.freeze({ durationMs: 360, filterType: "bandpass", cutoffHz: 660, tones: [{ freq: 330, startS: 0, endS: 0.13 }, { freq: 330, startS: 0.19, endS: 0.34 }] }),
});

export function createObservatoryAudioCueController({
  windowRef,
  audioContextFactory = null,
  nowMsFn = () => Date.now(),
} = {}) {
  const prefStore = createViewerUserPreferencesStore({
    windowRef,
    definitions: {
      soundCues: {
        storagePrefix: PHASE4_SOUND_CUES_STORAGE_PREFIX,
        fallbackValue: { cues_opt_in: false, volume_pct: DEFAULT_CUE_VOLUME_PCT },
        deserialize: (raw) => {
          if (!raw) return { cues_opt_in: false, volume_pct: DEFAULT_CUE_VOLUME_PCT };
          const parsed = JSON.parse(raw);
          return {
            cues_opt_in: Boolean(parsed?.cues_opt_in),
            volume_pct: clampVolumePct(parsed?.volume_pct),
          };
        },
        serialize: (val) => JSON.stringify({
          cues_opt_in: Boolean(val?.cues_opt_in),
          volume_pct: clampVolumePct(val?.volume_pct),
        }),
      },
    },
  });

  const initial = prefStore.read("soundCues");
  let cuesOptIn = Boolean(initial.cues_opt_in);
  let volumePct = clampVolumePct(initial.volume_pct);
  let status = cuesOptIn ? "paused_awaiting_gesture" : "off";
  let audioCtx = null;
  const recentPlayTimestampsMs = [];
  const emittedEventKeys = new Set();

  function persist() {
    prefStore.write("soundCues", { cues_opt_in: cuesOptIn, volume_pct: volumePct });
  }

  function resolveAudioContext() {
    if (audioCtx) return audioCtx;
    const factory = audioContextFactory
      || (typeof windowRef?.AudioContext === "function" ? () => new windowRef.AudioContext() : null)
      || (typeof windowRef?.webkitAudioContext === "function" ? () => new windowRef.webkitAudioContext() : null);
    if (!factory) return null;
    try {
      audioCtx = factory();
      return audioCtx;
    } catch (_) {
      return null;
    }
  }

  function synthesizeCue(cueId) {
    const spec = CUE_SPECS[cueId];
    if (!spec) return false;
    const ctx = resolveAudioContext();
    if (!ctx) {
      status = "unavailable";
      return false;
    }
    if (typeof ctx.resume === "function" && ctx.state === "suspended") {
      try { void ctx.resume(); } catch (_) {}
    }
    const baseTime = Number(ctx.currentTime) || 0;
    const gainPeak = (volumePct / 100) * 0.18;
    if (
      typeof ctx.createOscillator === "function"
      && typeof ctx.createGain === "function"
    ) {
      const filter = typeof ctx.createBiquadFilter === "function" ? ctx.createBiquadFilter() : null;
      if (filter) {
        filter.type = spec.filterType;
        if (filter.frequency) filter.frequency.value = spec.cutoffHz;
      }
      const masterGain = ctx.createGain();
      if (masterGain.gain) masterGain.gain.value = gainPeak;
      if (filter && typeof filter.connect === "function") {
        filter.connect(masterGain);
      }
      if (typeof masterGain.connect === "function" && ctx.destination) {
        masterGain.connect(ctx.destination);
      }
      for (const tone of spec.tones) {
        const osc = ctx.createOscillator();
        osc.type = "sine";
        if (osc.frequency) osc.frequency.value = tone.freq;
        if (typeof osc.connect === "function") {
          osc.connect(filter || masterGain);
        }
        if (typeof osc.start === "function") osc.start(baseTime + tone.startS);
        if (typeof osc.stop === "function") osc.stop(baseTime + tone.endS);
      }
    }
    return true;
  }

  function enableWithGesture() {
    cuesOptIn = true;
    persist();
    const ok = synthesizeCue("S00");
    status = ok ? "available" : "unavailable";
    return getState();
  }

  function resumeWithGesture() {
    if (!cuesOptIn) return getState();
    const ok = synthesizeCue("S00");
    status = ok ? "available" : "unavailable";
    return getState();
  }

  function disable() {
    cuesOptIn = false;
    status = "off";
    persist();
    return getState();
  }

  function setVolumePct(nextVolume) {
    volumePct = clampVolumePct(nextVolume);
    persist();
    return getState();
  }

  function playDiscreteCue(cueId, eventKey = "") {
    if (!CUE_SPECS[cueId] || !cuesOptIn || status !== "available") {
      return { played: false, reason: status };
    }
    if (eventKey) {
      if (emittedEventKeys.has(eventKey)) {
        return { played: false, reason: "duplicate_event_key" };
      }
      emittedEventKeys.add(eventKey);
    }
    if (volumePct <= 0) {
      return { played: false, reason: "muted_zero_volume" };
    }
    const now = nowMsFn();
    while (recentPlayTimestampsMs.length > 0 && (now - recentPlayTimestampsMs[0]) >= AUDIO_RATE_LIMIT_WINDOW_MS) {
      recentPlayTimestampsMs.shift();
    }
    if (recentPlayTimestampsMs.length >= MAX_AUDIO_CUES_PER_5S_WINDOW) {
      return { played: false, reason: "rate_limited_5s_window" };
    }
    const ok = synthesizeCue(cueId);
    if (!ok) {
      return { played: false, reason: "unavailable" };
    }
    recentPlayTimestampsMs.push(now);
    return { played: true, cueId, durationMs: CUE_SPECS[cueId].durationMs };
  }

  function clearStoredPreferences() {
    cuesOptIn = false;
    volumePct = DEFAULT_CUE_VOLUME_PCT;
    status = "off";
    emittedEventKeys.clear();
    recentPlayTimestampsMs.length = 0;
    removeSafeStorageItem(windowRef, prefStore.storageKeyFor("soundCues"), "localStorage");
    return getState();
  }

  function getState() {
    return {
      cuesOptIn,
      volumePct,
      status,
      mutedZeroVolume: cuesOptIn && volumePct === 0,
      storageKey: prefStore.storageKeyFor("soundCues"),
    };
  }

  return Object.freeze({
    enableWithGesture,
    resumeWithGesture,
    disable,
    setVolumePct,
    playDiscreteCue,
    clearStoredPreferences,
    getState,
  });
}

export function classifyMicroDepotVisualStatus(depot) {
  if (depot?.status_unknown === true) return "unknown";
  if (depot?.status == null) {
    const lim = Number(depot?.throughput_limit_units_per_epoch ?? depot?.throughputLimitUnitsPerEpoch);
    const upkeep = depot?.upkeep_paid ?? depot?.upkeepPaid;
    if ((Number.isFinite(lim) && lim > 0) || typeof upkeep === "boolean") {
      return upkeep === false ? "degraded" : "active";
    }
    return "unknown";
  }
  const raw = String(depot.status).trim().toLowerCase();
  if (!raw || raw === "unknown" || raw === "unverified" || raw === "pending_verification") {
    return "unknown";
  }
  if (KNOWN_DEGRADED_DEPOT_STATUSES.has(raw)) return "degraded";
  if (KNOWN_ACTIVE_DEPOT_STATUSES.has(raw)) return "active";
  return "unknown";
}

export function drawUnknownMicroDepotGlyph(context, pt, isHighlighted = false) {
  if (!context || !pt) return false;
  const half = isHighlighted ? 10 : 9;
  if (typeof context.save === "function") context.save();
  if (typeof context.setLineDash === "function") context.setLineDash([3, 3]);
  context.fillStyle = "rgba(30, 41, 59, 0.86)";
  if (typeof context.fillRect === "function") {
    context.fillRect(pt.x - half, pt.y - half, half * 2, half * 2);
  }
  context.strokeStyle = isHighlighted ? "#cbd5e1" : "rgba(148, 163, 184, 0.88)";
  context.lineWidth = isHighlighted ? 1.8 : 1.35;
  if (typeof context.strokeRect === "function") {
    context.strokeRect(pt.x - half, pt.y - half, half * 2, half * 2);
  }
  if (typeof context.setLineDash === "function") context.setLineDash([]);
  context.fillStyle = "#e2e8f0";
  context.font = "bold 11px monospace";
  context.textAlign = "center";
  context.textBaseline = "middle";
  if (typeof context.fillText === "function") {
    context.fillText("?", pt.x, pt.y + 0.5);
  }
  if (typeof context.restore === "function") context.restore();
  return true;
}

export function resolveActiveStandingPolicyRelayEdges(source) {
  const list = Array.isArray(source?.standing_policy_relay_edges)
    ? source.standing_policy_relay_edges
    : (Array.isArray(source?.standingPolicyRelayEdges)
      ? source.standingPolicyRelayEdges
      : (Array.isArray(source?.player_gameplay?.standing_policy_relay_edges)
        ? source.player_gameplay.standing_policy_relay_edges
        : []));
  const active = [];
  for (const edge of list) {
    if (!edge || typeof edge !== "object") continue;
    const st = String(edge.status ?? "active").trim().toLowerCase();
    if (edge.active === false || st === "paused" || st === "revoked" || st === "disabled" || st === "inactive") {
      continue;
    }
    const sourceSiteId = String(edge.source_site_id || edge.sourceSiteId || edge.from_site_id || "").trim();
    const destinationSiteId = String(edge.destination_site_id || edge.destinationSiteId || edge.to_site_id || "").trim();
    if (!sourceSiteId || !destinationSiteId || sourceSiteId === destinationSiteId) continue;
    active.push({
      edgeId: String(edge.edge_id || edge.id || `${sourceSiteId}->${destinationSiteId}`),
      sourceSiteId,
      destinationSiteId,
      sourcePos: edge.source_pos || edge.from || null,
      destinationPos: edge.destination_pos || edge.to || null,
    });
  }
  return active;
}

export function drawActiveRelayCorridorArrows(context, renderState, projectWorldPointFn) {
  if (!context || !renderState || typeof projectWorldPointFn !== "function") return 0;
  const edges = resolveActiveStandingPolicyRelayEdges(renderState);
  if (!edges.length) return 0;
  const locations = Array.isArray(renderState.locations) ? renderState.locations : [];
  let drawn = 0;

  for (const edge of edges.slice(0, 16)) {
    const srcPos = edge.sourcePos || locations.find((l) => l?.id === edge.sourceSiteId)?.pos;
    const dstPos = edge.destinationPos || locations.find((l) => l?.id === edge.destinationSiteId)?.pos;
    const fromPt = srcPos ? projectWorldPointFn(srcPos) : null;
    const toPt = dstPos ? projectWorldPointFn(dstPos) : null;
    if (!fromPt || !toPt) continue;
    const dx = toPt.x - fromPt.x;
    const dy = toPt.y - fromPt.y;
    const span = Math.hypot(dx, dy);
    if (span < 20) continue;

    const ux = dx / span;
    const uy = dy / span;
    const midX = fromPt.x + dx * 0.56;
    const midY = fromPt.y + dy * 0.56;
    const headLen = 7.5;
    const headHalfW = 4.2;

    if (typeof context.save === "function") context.save();
    if (typeof context.setLineDash === "function") context.setLineDash([5, 4]);
    context.strokeStyle = "rgba(56, 189, 248, 0.78)";
    context.lineWidth = 1.6;
    if (typeof context.beginPath === "function" && typeof context.moveTo === "function" && typeof context.lineTo === "function") {
      context.beginPath();
      context.moveTo(fromPt.x, fromPt.y);
      context.lineTo(toPt.x, toPt.y);
      if (typeof context.stroke === "function") context.stroke();

      if (typeof context.setLineDash === "function") context.setLineDash([]);
      context.fillStyle = "#38bdf8";
      context.beginPath();
      context.moveTo(midX + ux * (headLen * 0.5), midY + uy * (headLen * 0.5));
      context.lineTo(midX - ux * (headLen * 0.5) - uy * headHalfW, midY - uy * (headLen * 0.5) + ux * headHalfW);
      context.lineTo(midX - ux * (headLen * 0.5) + uy * headHalfW, midY - uy * (headLen * 0.5) - ux * headHalfW);
      if (typeof context.closePath === "function") context.closePath();
      if (typeof context.fill === "function") context.fill();
    }
    if (typeof context.restore === "function") context.restore();
    drawn += 1;
  }
  return drawn;
}

export function resolvePhase4DiscreteCueSignals(state) {
  const gp = state?.snapshot?.player_gameplay || state?.playerGameplay || {};
  const starter = normalizeIndustrialStarterProfile(
    gp?.starter_industrial_feasibility,
    gp?.gameplay_capability?.energy_loop,
  );
  const jobId = starter?.settled?.jobId
    ?? state?.starterIndustrialOutcome?.settled?.jobId
    ?? gp?.starter_industrial_outcome?.settled?.jobId
    ?? null;
  const pocketReveals = Array.isArray(gp?.subsurface_pocket_reveals)
    ? gp.subsurface_pocket_reveals
    : (Array.isArray(gp?.subsurface_reveals) ? gp.subsurface_reveals : []);
  const validReveals = pocketReveals.filter((r) => r && typeof r === "object" && r.site_id);
  const latestReveal = validReveals[validReveals.length - 1] || null;
  const crises = Array.isArray(gp?.visible_spatial_crises)
    ? gp.visible_spatial_crises
    : (Array.isArray(gp?.visibleSpatialCrises)
      ? gp.visibleSpatialCrises
      : (Array.isArray(gp?.readable_spatial_crises) ? gp.readable_spatial_crises : []));
  const forecast = crises.find((c) => String(c?.phase || c?.status || "").trim().toLowerCase() === "forecast");
  const crisisId = forecast?.crisis_id || forecast?.id || null;
  return {
    s03Key: jobId != null ? `s03:${jobId}` : "",
    s04Key: latestReveal ? `s04:${latestReveal.site_id}:${validReveals.length}` : "",
    s05Key: crisisId ? `s05:${crisisId}` : "",
  };
}
