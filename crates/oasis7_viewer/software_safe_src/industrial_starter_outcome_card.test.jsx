import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { normalizeIndustrialStarterProfile } from "./industrial_starter_outcome.js";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
describe("visible starter outcome", () => {
 it("renders actual outcome, co-located handoff continuation, energy loop net rate, and candidate generation rates without certifying stability or delivery", () => {
  const profile=normalizeIndustrialStarterProfile({profile_id:"starter-industrial-smelter-to-assembler-v1",profile_revision:1,status:"candidate_available",progression_effect:"open_assembler_candidate_only",next_action:"build_factory_assembler_mk1",evidence_class:"durable-milestone-backed",settled_outcome:{settlement_job_id:5,settled_at:27,settlement:{requester_agent_id:"starter-agent-0",accepted_batches:12,consume:[{kind:"iron_ore",amount:48}],produce:[{kind:"iron_ingot",amount:36}],power_required:24}}},{first_product_settled:true,owner_electricity_balance:68,active_power_plant_count:1,stalled_power_plant_count:1,active_miner_count:1,gross_generation_per_tick:12,active_recipe_power_demand_per_tick:3,net_electricity_per_tick:9,positive_net_self_sustaining:true,candidates:[{factory_kind:"factory.power.radiation.mk1",display_name:"Radiation Power Plant MK1",unlocked:true,construction_electricity_cost:0,generation_profile:{gross_output_per_tick:12},blocker:null},{factory_kind:"factory.miner.mk1",display_name:"Miner MK1",unlocked:true,construction_electricity_cost:4,generation_profile:null,blocker:null}]});
  const {container}=render(()=> <IndustrialStarterOutcomeCard profile={profile} locale={()=>"zh"} />);
  expect(container.textContent).toContain("iron_ingot × 36"); expect(container.textContent).toContain("iron_ore × 48");
  expect(container.textContent).toContain("用电需求: 24"); expect(container.textContent).toContain("production_only");
  expect(container.textContent).toContain("零距离同址直交"); expect(container.textContent).toContain("site:site-assembler");
  expect(container.textContent).toContain("稳定运行与交付仍需分别验证"); expect(container.textContent).toContain("Assembler MK1");
  expect(container.textContent).toContain("净发电效率 +9/步"); expect(container.textContent).toContain("正净值自持已建立");
  expect(container.textContent).toContain("三能源域隔离"); expect(container.textContent).toContain("+12/步"); expect(container.textContent).toContain("Miner MK1");
 });
 it("shows unpublished legacy facts rather than estimates",()=>{const {container}=render(()=> <IndustrialStarterOutcomeCard profile={{profileId:"legacy",profileRevision:1,candidateAvailable:false,settled:null,energyLoop:null}} locale={()=>"zh"} />);expect(container.textContent).toContain("尚未发布");expect(container.textContent).not.toContain("已结算产出");});
});
