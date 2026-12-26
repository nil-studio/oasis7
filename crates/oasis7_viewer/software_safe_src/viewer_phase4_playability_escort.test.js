import { describe, expect, it, vi } from "vitest";
import {
  classifyMicroDepotVisualStatus,
  createObservatoryAudioCueController,
  drawActiveRelayCorridorArrows,
  drawUnknownMicroDepotGlyph,
  getPhase4MidgameHelpUnit,
  resolveC10DelegationBridgeModel,
  resolveGameplayProgressionTier,
  resolveVisibleQuotePanelsForTier,
} from "./viewer_phase4_playability_escort.js";

function createFakeWindow() {
  const map = new Map();
  return {
    location: { pathname: "/viewer.html" },
    localStorage: {
      getItem: (k) => (map.has(k) ? map.get(k) : null),
      setItem: (k, v) => { map.set(k, String(v)); },
      removeItem: (k) => { map.delete(k); },
      dump: () => Object.fromEntries(map.entries()),
    },
  };
}

function createFakeAudioContextFactory() {
  const startedTones = [];
  const factory = () => ({
    state: "running",
    currentTime: 10,
    destination: {},
    resume: vi.fn(),
    createBiquadFilter: () => ({ type: "lowpass", frequency: { value: 0 }, connect: vi.fn() }),
    createGain: () => ({ gain: { value: 0 }, connect: vi.fn() }),
    createOscillator: () => {
      const osc = {
        type: "sine",
        frequency: { value: 0 },
        connect: vi.fn(),
        start: vi.fn((t) => startedTones.push({ freq: osc.frequency.value, start: t })),
        stop: vi.fn(),
      };
      return osc;
    },
  });
  return { factory, startedTones };
}

describe("viewer_phase4_playability_escort", () => {
  it("resolves Tier 0..3 milestone progressive disclosure with attention_elevation and expert audit override", () => {
    const tier0State = { snapshot: { player_gameplay: {} } };
    expect(resolveGameplayProgressionTier(tier0State)).toBe(0);
    const vis0 = resolveVisibleQuotePanelsForTier({ tier: 0, expertFullAudit: false, state: tier0State });
    expect(vis0.refineLegacy).toBe(false);
    expect(vis0.warDeclaration).toBe(false);
    expect(vis0.governanceVote).toBe(false);
    expect(vis0.scheduleRecipe).toBe(false);

    // Blocker attention_elevation surfaces powerSurvival even at Tier 0!
    const powerBlockedTier0 = {
      snapshot: { player_gameplay: { primary_blocker_kind: "low_power" } },
    };
    const visBlocked = resolveVisibleQuotePanelsForTier({
      tier: 0,
      expertFullAudit: false,
      state: powerBlockedTier0,
    });
    expect(visBlocked.powerSurvival).toBe(true);

    // Tier 1 after first ingot settled
    const tier1State = { starterIndustrialOutcome: { settled: { jobId: "job-1" } }, snapshot: { player_gameplay: {} } };
    expect(resolveGameplayProgressionTier(tier1State)).toBe(1);
    const vis1 = resolveVisibleQuotePanelsForTier({ tier: 1, state: tier1State });
    expect(vis1.scheduleRecipe).toBe(true);
    expect(vis1.powerSurvival).toBe(true);
    expect(vis1.fragmentRefill).toBe(true);
    expect(vis1.transferMaterial).toBe(false);

    // Tier 2 with active relay edge
    const tier2State = {
      snapshot: {
        player_gameplay: {
          standing_policy_relay_edges: [{ source_site_id: "site-a", destination_site_id: "site-b", status: "active" }],
        },
      },
    };
    expect(resolveGameplayProgressionTier(tier2State)).toBe(2);
    const vis2 = resolveVisibleQuotePanelsForTier({ tier: 2, state: tier2State });
    expect(vis2.transferMaterial).toBe(true);
    expect(vis2.powerSale).toBe(true);
    expect(vis2.marketDecision).toBe(true);

    // Tier 3 or Expert Full Audit unlocks all calculators
    const tier3State = {
      snapshot: { player_gameplay: { regional_charter_lane_status: "verified_charter_contribution" } },
    };
    expect(resolveGameplayProgressionTier(tier3State)).toBe(3);
    const visExpert = resolveVisibleQuotePanelsForTier({ tier: 0, expertFullAudit: true, state: tier0State });
    expect(visExpert.refineLegacy).toBe(true);
    expect(visExpert.warDeclaration).toBe(true);
    expect(visExpert.productValidation).toBe(true);
  });

  it("delivers non-coercive C10 bridge and bilingual H07..H10 context help units", () => {
    expect(resolveC10DelegationBridgeModel({ firstProductSettled: false, locale: "zh" })).toBeNull();
    const c10Zh = resolveC10DelegationBridgeModel({ firstProductSettled: true, locale: "zh-CN" });
    expect(c10Zh?.autoEnablesDelegation).toBe(false);
    expect(c10Zh?.body).toContain("第一笔手动产线已跑通");
    expect(c10Zh?.learnActionLabel).toBe("了解有损方针委托");

    for (const code of ["H07", "H08", "H09", "H10"]) {
      const zh = getPhase4MidgameHelpUnit(code, "zh");
      const en = getPhase4MidgameHelpUnit(code, "en");
      expect(zh?.lines[0].length).toBeGreaterThan(20);
      expect(en?.lines[0].length).toBeGreaterThan(20);
    }
  });

  it("synthesizes S03..S05 Web Audio micro-cues with localStorage memory, autoplay pause, dedup, and 5s rate limit", () => {
    const win = createFakeWindow();
    const { factory, startedTones } = createFakeAudioContextFactory();
    let nowMs = 1000;
    const ctrl = createObservatoryAudioCueController({
      windowRef: win,
      audioContextFactory: factory,
      nowMsFn: () => nowMs,
    });
    expect(ctrl.getState().status).toBe("off");
    expect(ctrl.playDiscreteCue("S03", "evt-1").played).toBe(false);

    ctrl.enableWithGesture();
    ctrl.setVolumePct(40);
    expect(ctrl.getState().status).toBe("available");
    const rawStored = JSON.stringify(win.localStorage.dump());
    expect(rawStored).toContain("\"cues_opt_in\":true");
    expect(rawStored).toContain("\"volume_pct\":40");

    // Reloading browser enters paused_awaiting_gesture until explicit user gesture
    const reloaded = createObservatoryAudioCueController({
      windowRef: win,
      audioContextFactory: factory,
      nowMsFn: () => nowMs,
    });
    expect(reloaded.getState().status).toBe("paused_awaiting_gesture");
    expect(reloaded.playDiscreteCue("S03", "evt-reload").played).toBe(false);
    reloaded.resumeWithGesture();
    expect(reloaded.getState().status).toBe("available");

    // Duplicate event key is suppressed; 5s rolling window caps at 2 cues
    expect(reloaded.playDiscreteCue("S03", "dispatch-1").played).toBe(true);
    expect(reloaded.playDiscreteCue("S03", "dispatch-1").reason).toBe("duplicate_event_key");
    expect(reloaded.playDiscreteCue("S04", "pocket-1").played).toBe(true);
    expect(reloaded.playDiscreteCue("S05", "storm-1").reason).toBe("rate_limited_5s_window");

    nowMs += 5100;
    expect(reloaded.playDiscreteCue("S05", "storm-2").played).toBe(true);
    expect(startedTones.some((t) => t.freq === 523.25)).toBe(true);
    expect(startedTones.some((t) => t.freq === 880)).toBe(true);
    expect(startedTones.some((t) => t.freq === 330)).toBe(true);

    reloaded.clearStoredPreferences();
    expect(Object.keys(win.localStorage.dump())).toHaveLength(0);
  });

  it("draws slate-gray '?' glyph for unknown MicroDepots and directional arrows strictly for active relay edges", () => {
    expect(classifyMicroDepotVisualStatus({ status: "" })).toBe("unknown");
    expect(classifyMicroDepotVisualStatus({ status: "unknown" })).toBe("unknown");
    expect(classifyMicroDepotVisualStatus({ status: "active" })).toBe("active");
    expect(classifyMicroDepotVisualStatus({ status: "degraded" })).toBe("degraded");

    const texts = [];
    const strokes = [];
    const ctx = {
      save: vi.fn(),
      restore: vi.fn(),
      setLineDash: vi.fn(),
      fillRect: vi.fn(),
      strokeRect: vi.fn(function () { strokes.push(this.strokeStyle); }),
      fillText: vi.fn((txt) => texts.push(txt)),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      closePath: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn(),
    };
    expect(drawUnknownMicroDepotGlyph(ctx, { x: 50, y: 60 }, false)).toBe(true);
    expect(texts).toEqual(["?"]);
    expect(strokes[0]).not.toContain("52, 211, 153");

    const renderState = {
      locations: [
        { id: "site-a", pos: { x: 10, y: 20 } },
        { id: "site-b", pos: { x: 110, y: 120 } },
      ],
      standing_policy_relay_edges: [
        { source_site_id: "site-a", destination_site_id: "site-b", status: "active" },
        { source_site_id: "site-b", destination_site_id: "site-a", status: "paused" },
      ],
    };
    const count = drawActiveRelayCorridorArrows(ctx, renderState, (pos) => pos);
    expect(count).toBe(1);
    expect(ctx.fill).toHaveBeenCalledTimes(1);
  });
});
