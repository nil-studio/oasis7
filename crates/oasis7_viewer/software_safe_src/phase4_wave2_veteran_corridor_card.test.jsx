import { createSignal } from "solid-js"; import { fireEvent, render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { buildLocalChroniclePostcardExport, normalizePhase4Wave2Surface } from "./phase4_wave2_surface.js";
import { Phase4Wave2VeteranCorridorCard } from "./phase4_wave2_veteran_corridor_card.jsx";
describe("Phase4Wave2VeteranCorridorCard", () => {
  it("stays empty on empty digest, reactively updates bounded digest/merit/PriorOutcomeUnknown, and triggers local ChronicleCardV1 download", () => {
    expect(normalizePhase4Wave2Surface({}, { tactical_digest: { prior_outcome_unknown_count: 0, recent_triplets: [] } })).toBeNull();
    const seed = { schema_version: 1, world_epoch_label: "epoch-1", rules_version: 1, tick_range: [10, 40], milestone_kind: "StormHardenedHauler", landmark_glyph_flags: ["veteran_plaque"], receipt_commitment_prefix: "a1b2c3d4e5f6" };
    const td = { prior_outcome_unknown_count: 1, recent_triplets: [{ action_label: "走廊交割", outcome_label: "按时闭环", impact_label: "+1 履约实绩" }], pinned_dilemmas: [{ dilemma_id: "d1", headline: "教条待复核", deadline_tick: 60 }], active_countdowns: [{ kind: "storm_warning", subject_id: "storm-1", remaining_ticks: 18 }] };
    const mk = (dep) => normalizePhase4Wave2Surface({}, { tactical_digest: td, phase4_wave2_surface: { doctrines: [{ slot: 0, kind: "storm_hardened_hauler", pinned: true, state: "active" }], corridor: { corridor_id: "cor-1", checkpoints_closed: 1, checkpoints_total: 2 }, merit_tracks: { tenure_generation: 2, corridor_reliability: { on_time: 2, grace_cured: 1, storm_exempt: 1, shortfall: 1 }, frontier_survey_utility: { pioneer_windows: 1, blueprint_editions: 2 }, crisis_steward: { beacon_resupplies: 0, depot_escorts: dep, post_storm_repairs: 2 } }, chronicle_seed: seed } });
    const [sig, setSig] = createSignal(mk(3));
    const { getByTestId } = render(() => <Phase4Wave2VeteranCorridorCard surface={sig()} locale="zh-CN" />);
    for (const [id, sub] of [["phase4-wave2-prior-unknown-banner", "(1)"], ["phase4-wave2-pinned-dilemmas", "教条待复核 (#60)"], ["phase4-wave2-active-countdowns", "storm-1"], ["phase4-wave2-recent-triplets", "走廊交割 → 按时闭环"], ["phase4-wave2-corridor-badge", "cor-1 (1/2)"], ["phase4-wave2-merit-tracks", "缺口违约 1 · 先驱消费 1 / 蓝图共创 2 · 信标补给 0 / 微仓护航 3 / 灾后抢修 2"]]) expect(getByTestId(id).textContent).toContain(sub);
    setSig(mk(5)); expect(getByTestId("phase4-wave2-merit-tracks").textContent).toContain("微仓护航 5");
    fireEvent.click(getByTestId("phase4-wave2-chronicle-export-btn"));
    const dl = getByTestId("phase4-wave2-chronicle-download");
    expect([dl.getAttribute("download"), /^data:image\/svg\+xml;charset=utf-8,/.test(dl.getAttribute("href"))]).toEqual(["oasis7-chronicle-card.svg", true]);
    expect(buildLocalChroniclePostcardExport(seed, "Pilot-7").byteLength).toBeLessThanOrEqual(16384);
    for (const [bad, tag, rx] of [[{ ...seed, raw_prompt: "secret" }, undefined, /chronicle_whitelist_violation/], [{ ...seed, tick_range: ["x", "y"] }, undefined, /invalid_bounds/], [seed, "sk-live-secret", /chronicle_canary_detected/]]) expect(() => buildLocalChroniclePostcardExport(bad, tag)).toThrow(rx);
  });
});
