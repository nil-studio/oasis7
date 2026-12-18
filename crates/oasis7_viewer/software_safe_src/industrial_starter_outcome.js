const text = value => typeof value === "string" && value.trim() ? value : null;
const integer = value => Number.isSafeInteger(value) && value >= 0;
const signedInt = value => Number.isSafeInteger(value);
const stacks = value => Array.isArray(value) && value.every(item => text(item?.kind) && integer(item?.amount)) ? value.map(item => ({ kind: item.kind, amount: item.amount })) : null;

function normalizeEnergyLoop(loop) {
  if (!loop || typeof loop !== "object" || typeof loop.first_product_settled !== "boolean" || !signedInt(loop.owner_electricity_balance)
    || !integer(loop.active_power_plant_count) || !integer(loop.stalled_power_plant_count) || !integer(loop.active_miner_count)
    || !signedInt(loop.gross_generation_per_tick) || !signedInt(loop.active_recipe_power_demand_per_tick) || !signedInt(loop.net_electricity_per_tick)) return null;
  const candidates = Array.isArray(loop.candidates) ? loop.candidates.filter(c => text(c?.factory_kind) && text(c?.display_name) && typeof c?.unlocked === "boolean")
    .map(c => ({ factoryKind: c.factory_kind, displayName: c.display_name, unlocked: c.unlocked, constructionElectricityCost: signedInt(c.construction_electricity_cost) ? c.construction_electricity_cost : 0, generationPerTick: signedInt(c.generation_profile?.gross_output_per_tick) ? c.generation_profile.gross_output_per_tick : null, blockerReason: text(c.blocker) })) : [];
  return { firstProductSettled: loop.first_product_settled, ownerElectricityBalance: loop.owner_electricity_balance, activePowerPlantCount: loop.active_power_plant_count,
    stalledPowerPlantCount: loop.stalled_power_plant_count, activeMinerCount: loop.active_miner_count, grossGenerationPerTick: loop.gross_generation_per_tick,
    activeRecipePowerDemandPerTick: loop.active_recipe_power_demand_per_tick, netElectricityPerTick: loop.net_electricity_per_tick, positiveNetSelfSustaining: Boolean(loop.positive_net_self_sustaining), candidates };
}

export function normalizeIndustrialStarterProfile(value, energyLoop = null) {
  if (!value || !text(value.profile_id) || !integer(value.profile_revision) || value.profile_revision === 0) return null;
  const outcome = value.settled_outcome, settlement = outcome?.settlement;
  let settled = null;
  if (outcome && settlement && text(settlement.requester_agent_id) && integer(outcome.settlement_job_id)
    && integer(outcome.settled_at) && integer(settlement.accepted_batches) && settlement.accepted_batches > 0
    && integer(settlement.power_required) && stacks(settlement.consume) && stacks(settlement.produce)
    && settlement.produce.some(item => item.kind === "iron_ingot" && item.amount > 0)) {
    settled = { jobId: outcome.settlement_job_id, settledAt: outcome.settled_at, owner: settlement.requester_agent_id,
      acceptedBatches: settlement.accepted_batches, consume: stacks(settlement.consume), produce: stacks(settlement.produce), powerRequired: settlement.power_required };
  }
  return { profileId: value.profile_id, profileRevision: value.profile_revision, candidateAvailable: value.status === "candidate_available" && value.next_action === "build_factory_assembler_mk1" && value.progression_effect === "open_assembler_candidate_only" && value.evidence_class === "durable-milestone-backed", progressionEffect: value.progression_effect, settled, energyLoop: normalizeEnergyLoop(energyLoop) };
}
