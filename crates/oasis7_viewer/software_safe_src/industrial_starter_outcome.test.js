import { describe, expect, it } from "vitest";
import { normalizeIndustrialStarterProfile } from "./industrial_starter_outcome.js";
const fixture = () => ({ profile_id: "starter-industrial-smelter-to-assembler-v1", profile_revision: 1, status: "candidate_available", progression_effect: "open_assembler_candidate_only", next_action: "build_factory_assembler_mk1", evidence_class: "durable-milestone-backed", settled_outcome: { settlement_job_id: 5, settled_at: 27, settlement: { requester_agent_id: "starter-agent-0", accepted_batches: 12, consume: [{ kind: "iron_ore", amount: 48 }], produce: [{ kind: "iron_ingot", amount: 36 }], power_required: 24 } } });
const loopFixture = () => ({ first_product_settled: true, owner_electricity_balance: 68, active_power_plant_count: 1, stalled_power_plant_count: 1, active_miner_count: 1, gross_generation_per_tick: 12, active_recipe_power_demand_per_tick: 3, net_electricity_per_tick: 9, positive_net_self_sustaining: true, candidates: [{ factory_kind: "factory.power.radiation.mk1", display_name: "Radiation Power Plant MK1", unlocked: true, construction_electricity_cost: 0, generation_profile: { factory_kind: "factory.power.radiation.mk1", settlement_boundary: "periodic_depreciation_tick", gross_output_per_tick: 12 }, blocker: null }, { factory_kind: "factory.power.thermal.mk1", display_name: "Carbon Thermal Power Plant MK1", unlocked: false, construction_electricity_cost: 6, generation_profile: { factory_kind: "factory.power.thermal.mk1", settlement_boundary: "periodic_depreciation_tick", gross_output_per_tick: 24 }, blocker: "insufficient gear in agent:starter-agent-0" }] });
describe("starter industrial outcome", () => {
  it("uses actual settled inputs/output and normalizes production energyLoop candidate DTO fields", () => {
    const result = normalizeIndustrialStarterProfile(fixture(), loopFixture());
    expect(result.settled.produce).toEqual([{kind:"iron_ingot",amount:36}]);
    expect(result.settled.consume).toEqual([{kind:"iron_ore",amount:48}]);
    expect(result.settled.powerRequired).toBe(24);
    expect(result.candidateAvailable).toBe(true);
    expect(result.energyLoop).toMatchObject({ firstProductSettled: true, ownerElectricityBalance: 68, netElectricityPerTick: 9, positiveNetSelfSustaining: true });
    expect(result.energyLoop.candidates[0]).toMatchObject({ displayName: "Radiation Power Plant MK1", generationPerTick: 12, blockerReason: null });
    expect(result.energyLoop.candidates[1]).toMatchObject({ displayName: "Carbon Thermal Power Plant MK1", generationPerTick: 24, blockerReason: "insufficient gear in agent:starter-agent-0" });
  });
  it("does not advertise Assembler eligibility for a preproduction chain candidate", () => {
    const data = fixture(); delete data.settled_outcome;
    data.next_action = "build_factory_smelter_mk1"; data.progression_effect = "none"; data.evidence_class = "candidate-only";
    expect(normalizeIndustrialStarterProfile(data).candidateAvailable).toBe(false);
    expect(normalizeIndustrialStarterProfile(data).energyLoop).toBeNull();
  });
  it("keeps legacy absent settlement unpublished without deriving from balance", () => {
    const data = fixture(); delete data.settled_outcome; data.iron_ingot_balance = 999;
    expect(normalizeIndustrialStarterProfile(data).settled).toBeNull();
  });
  it("rejects malformed numeric settlement provenance", () => {
    for (const invalid of [true, 1.5, -1, "36"]) {
      const data = fixture(); data.settled_outcome.settlement.produce[0].amount = invalid;
      expect(normalizeIndustrialStarterProfile(data).settled).toBeNull();
    }
  });
});
