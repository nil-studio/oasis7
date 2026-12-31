import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";
import { boundedFirstProductionSelection } from "./browser_game_permit.js";
import { FirstSessionSmelterFocusCard } from "./first_session_smelter_focus_card.jsx";
import { readFirstSessionSmelterFocusSource } from "./first_session_smelter_focus.js";
import { PixelWorldFocusCommandSurface } from "./pixel_world_focus_command_surface.jsx";

afterEach(cleanup);

const fence = {
 agent_id: "agent",
 owner_binding: "owner",
 task_id: "task",
 task_revision: "1",
 active_goal_reference: { goal_ref: "goal" },
};

const selection = boundedFirstProductionSelection({
 factory: "factory",
 recipe: "recipe.smelter.iron_ingot",
 batches: 1,
 maxElectricity: 8,
 maxConsume: [
  { kind: "iron_ore", amount: 4 },
  { kind: "carbon_fuel", amount: 1 },
  { kind: "maintenance_part", amount: 1 },
 ],
}, "agent");

function createSmelterHarness({ locale = "en", selectedFacility = { kind: "factory", id: "factory" } } = {}) {
 const claim = {
  agent_id: "agent",
  owner_binding: "owner",
  offer_id: "offer",
  slot_id: "slot",
  site_id: "site",
  factory_id: "factory",
  location_id: "location",
  profile_id: "ordinary-industrial-starter-v1",
  profile_revision: 1,
  recipe_id: "recipe.smelter.iron_ingot",
  materials: { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 },
 };
 const settledFirst = {
  ...claim,
  job_id: 42,
  settled_at: 18,
  output_ledger: "site:site",
  accepted_batches: 1,
  consume: selection.maxConsume,
  produce: [{ kind: "iron_ingot", amount: 3 }],
  byproducts: [{ kind: "slag", amount: 1 }],
  power_required: 8,
 };
 const authorizations = [
  {
   grant: {
    grant_id: "schedule-grant",
    source_id: "source",
    agent_id: "agent",
    object_id: "factory",
    action_kinds: ["ScheduleRecipe"],
    revision: 1,
    valid_from_tick: 0,
    valid_until_tick: 100,
    limit_units: 8,
    revoked: false,
   },
   spent_units: 0,
   remaining_units: 8,
  },
 ];
 const observation = {
  openPreviews: [],
  actionOriginals: [],
  owner: {
   logical_tick: 10,
   view: {
    canonical_agent_owner: { agent_id: "agent" },
    native_delegation_source_id: "source",
    native_delegation_authorizations: authorizations,
    ordinary_starter: {
     eligible: true,
     owner_binding: "owner",
     claim: { ...claim },
     offers: {
      offer: {
       offer: {
        offer_id: "offer",
        materials: claim.materials,
        slots: { slot: { factory_id: "factory", site_id: "site", construction_electricity: 8 } },
       },
       available_slots: ["slot"],
       blocker: null,
      },
     },
    },
   },
  },
  world: {
   view: {
    state: {
     agents: { agent: { state: { resources: { amounts: { electricity: 24 } } } } },
     material_ledgers: {
      "agent:agent": {},
      "site:site": { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 },
     },
     factories: {
      factory: {
       factory_id: "factory",
       site_id: "site",
       builder_agent_id: "agent",
       site_location_id: "location",
       input_ledger: "site:site",
      },
     },
     pending_factory_builds: {},
     pending_recipe_jobs: {},
     agent_location_authorities: { agent: { active: true, agent_id: "agent", location_id: "location" } },
     factory_site_authorities: { site: { active: true, chunk_ready: true, site_id: "site", location_id: "location", owner_agent_id: "agent" } },
     location_anchors: { location: { active: true, location_id: "location" } },
    },
   },
  },
 };

 const [state, setState] = createSignal({ ready: true, phase: "ready", fence });
 const [localeSig, setLocaleSig] = createSignal(locale);
 const [mapSelection, setMapSelection] = createSignal(selectedFacility);
 let previewSeq = 0;

 const driver = {
  modelSource: "byok",
  firstSessionView: vi.fn(async () => observation),
  operationId: vi.fn((domain, value) => `${domain}:${JSON.stringify(value).length}`),
  nextPreviewPermitId: vi.fn(async () => `permit-${++previewSeq}`),
  endPreview: vi.fn(async ({ contextOperationId }) => {
   observation.openPreviews = observation.openPreviews.filter((item) => item.contextOperationId !== contextOperationId);
  }),
  preview: vi.fn(async ({ permitId }) => {
   const contextOperationId = `preview:${permitId}`;
   observation.openPreviews = [{
    permitId,
    mode: "preview",
    contextOperationId,
    context: { valid_until_tick: 100 },
    hasOriginal: false,
    selection: { kind: "schedule", selection: { factory: "factory", recipe: claim.recipe_id, batches: 1 } },
   }];
   return {
    permitId,
    confirmedFence: fence,
    contextOperationId,
    contextValidUntilTick: 100,
    selection,
    quote: {
     quote: {
      preview: {
       consume: selection.maxConsume,
       power_required: 8,
       produce: [{ kind: "iron_ingot", amount: 3 }],
       byproducts: [{ kind: "slag", amount: 1 }],
      },
     },
    },
   };
  }),
  nativeGrant: vi.fn(async () => {}),
  directAction: vi.fn(async ({ permitId, selection: chosen, contextOperationId }) => {
   const opId = `${contextOperationId ?? `direct:${permitId}`}:action`;
   observation.openPreviews = observation.openPreviews.filter((item) => item.contextOperationId !== contextOperationId);
   observation.actionOriginals.push({
    selection: chosen,
    mode: "direct",
    operationId: opId,
    state: "committed",
    modelInvoked: false,
    jobId: 43,
   });
   observation.world.view.state.pending_recipe_jobs = {
    job_43: { job_id: 43, factory_id: "factory", requester_agent_id: "agent", recipe_id: claim.recipe_id, ready_at: 25 },
   };
   setState((old) => ({ ...old, phase: "settled", submissionState: "committed", agentDelegated: false, originalOperationId: opId }));
  }),
  starterClaim: vi.fn(),
  modelSession: { snapshot: () => ({ checked: true, hasKey: true }) },
  start: vi.fn(async ({ delegation }) => {
   const opId = `${delegation.contextOperationId}:action`;
   observation.openPreviews = observation.openPreviews.filter((item) => item.contextOperationId !== delegation.contextOperationId);
   observation.actionOriginals.push({
    selection: delegation.selection,
    mode: "agent",
    operationId: opId,
    state: "committed",
    modelInvoked: true,
    jobId: 42,
   });
   observation.world.view.state.pending_recipe_jobs = {
    job_42: { job_id: 42, factory_id: "factory", requester_agent_id: "agent", recipe_id: claim.recipe_id, ready_at: 18 },
   };
   observation.world.view.state.material_ledgers["site:site"] = {
    iron_ore: 4,
    carbon_fuel: 1,
    maintenance_part: 1,
   };
   observation.world.view.state.agents.agent.state.resources.amounts.electricity = 16;
   authorizations[0].spent_units = 8;
   authorizations[0].remaining_units = 0;
   setState((old) => ({
    ...old,
    phase: "settled",
    code: "original_action_committed",
    submissionState: "committed",
    agentDelegated: true,
    originalOperationId: opId,
    modelNote: "Scheduled 1 iron-ingot batch on factory.",
   }));
  }),
 };

 const renderState = () => ({
  module_visual_entities: [
   { id: "factory", kind: "factory", factory_kind: "factory.smelter.mk1", label: "Starter Smelter", pos: { x_cm: 1200, y_cm: 2400, z_cm: 0 } },
   { id: "assembler-1", kind: "factory", factory_kind: "factory.assembler.mk1", site_id: "site", label: "Co-located Assembler", pos: { x_cm: 1250, y_cm: 2400, z_cm: 0 } },
   { id: "other-factory", kind: "factory", factory_kind: "factory.smelter.mk1", label: "Neighbor Smelter", pos: { x_cm: 5000, y_cm: 5000, z_cm: 0 } },
   { id: "foreign-owner", kind: "factory", factory_id: "factory", builder_agent_id: "another-agent", label: "Foreign Smelter", pos: { x_cm: 6000, y_cm: 6000, z_cm: 0 } },
  ],
 });

 render(() => (
  <div>
   <BrowserFirstSessionPane locale={localeSig} driver={() => driver} state={state} />
   <PixelWorldFocusCommandSurface
    locale={localeSig}
    selection={mapSelection}
    renderState={renderState}
   />
  </div>
 ));

 return { driver, observation, authorizations, settledFirst, state, setState, setLocaleSig, setMapSelection };
}

describe("first-session smelter map focus surface (#8373)", () => {
 it("distinguishes quote, condition check, admitted, unknown, rejected, and matched world settlement on the map smelter surface without treating estimated byproducts as actual", async () => {
  const h = createSmelterHarness({ locale: "en" });

  // Initially awaiting first batch on the map facility surface.
  const facilitySurface = await screen.findByTestId("focus-command-facility-surface");
  const focusCard = await within(facilitySurface).findByTestId("first-session-smelter-focus-card");
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "awaiting_batch"));
  expect(within(focusCard).queryByTestId("smelter-focus-reused-outcome-card")).toBeNull();

  // Pre-submission quote rejection does NOT pretend a production action original was submitted or verified from world record.
  h.driver.preview.mockRejectedValueOnce(Object.assign(new Error("quote_rejected"), { code: "quote_rejected" }));
  const quoteBtn = await screen.findByRole("button", { name: "Review one-batch authority and full quote" });
  await waitFor(() => expect(quoteBtn).toBeEnabled());
  fireEvent.click(quoteBtn);
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "rejected"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("no production action was submitted");
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).not.toHaveTextContent("Verified from world record");
  expect(within(focusCard).getByTestId("smelter-focus-world-status")).toHaveTextContent("quote or condition check did not pass (no production action submitted)");

  // 1. Quoted: shows estimated produce & estimated slag byproduct strictly as quote estimates, never settled output or world-record attribution.
  await waitFor(() => expect(quoteBtn).toBeEnabled());
  fireEvent.click(quoteBtn);

  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "quoted"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Authenticated 1-batch quote staged in this browser (no action original submitted yet)");
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).not.toHaveTextContent("Verified from world record");
  const quoteBox = within(focusCard).getByTestId("smelter-focus-quote-estimate");
  expect(quoteBox).toHaveTextContent("estimate, not settled output");
  expect(quoteBox).toHaveTextContent("Estimated output Iron ingot × 3");
  expect(quoteBox).toHaveTextContent("Estimated byproducts Slag × 1");
  expect(within(focusCard).queryByTestId("smelter-focus-reused-outcome-card")).toBeNull();

  // 2. Delegate 1 batch to Agent -> Admitted (world job #42 accepted, ready tick 18, NOT settled yet).
  const mode = await screen.findByRole("combobox", { name: "Batch execution" });
  fireEvent.change(mode, { target: { value: "agent" } });
  fireEvent.click(screen.getByRole("checkbox", { name: /model delegation charges my provider account/ }));
  const delegateBtn = screen.getByRole("button", { name: "Let the Agent handle only this batch" });
  await waitFor(() => expect(delegateBtn).toBeEnabled());
  fireEvent.click(delegateBtn);

  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "admitted"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Adopted by 1-batch Agent delegation");
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Original preview:permit-2:action");
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Scheduled 1 iron-ingot batch on factory.");
  expect(within(focusCard).getByTestId("smelter-focus-world-status")).toHaveTextContent("World job #42");
  expect(within(focusCard).getByTestId("smelter-focus-world-status")).toHaveTextContent("Job admission is not product settlement");
  expect(within(focusCard).queryByTestId("smelter-focus-reused-outcome-card")).toBeNull();

  // 3. Unknown outcome outranks admitted/settled actions, withholds new confirmations, and read-only refresh never resubmits.
  h.observation.actionOriginals[0].state = "unknown";
  h.setState((old) => ({ ...old, phase: "paused", code: "original_result_requires_recovery", submissionState: "unknown" }));
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "unknown"));
  expect(within(focusCard).getByTestId("smelter-focus-world-status")).toHaveTextContent("resubmission is blocked while unknown");
  expect(within(focusCard).queryByTestId("smelter-focus-request-next-quote")).toBeNull();
  expect(h.driver.start).toHaveBeenCalledTimes(1);
  expect(h.driver.directAction).not.toHaveBeenCalled();

  // 4. Explicit submitted-action rejection: no actual output, 1-batch permit not reset.
  h.observation.world.view.state.pending_recipe_jobs = {};
  h.observation.actionOriginals[0].state = "rejected";
  h.setState((old) => ({ ...old, phase: "ready", code: null, submissionState: "rejected" }));
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "rejected"));
  expect(within(focusCard).getByTestId("smelter-focus-world-status")).toHaveTextContent("submitted request was explicitly rejected or expired");
  expect(within(focusCard).queryByTestId("smelter-focus-reused-outcome-card")).toBeNull();

  // 5. Open condition check without live staged quote -> checking phase (pre-submission copy), can explicitly end check.
  h.observation.openPreviews = [{
   permitId: "permit-stale",
   mode: "preview",
   contextOperationId: "preview:permit-stale",
   context: { valid_until_tick: 2 },
   hasOriginal: false,
   selection: { kind: "schedule", selection: { factory: "factory", recipe: "recipe.smelter.iron_ingot", batches: 1 } },
  }];
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "checking"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Condition check open on this smelter (no production action submitted yet)");
  expect(within(focusCard).getByTestId("smelter-focus-world-status")).toHaveTextContent("expired condition check still holds this smelter's decision slot");
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-end-check"));
  await waitFor(() => expect(h.driver.endPreview).toHaveBeenCalledTimes(1));

  // 6. Settled: world settles job #42 matching owner/factory/recipe -> shows actual output + byproducts and reuses IndustrialStarterOutcomeCard.
  h.observation.actionOriginals[0].state = "committed";
  h.observation.owner.view.ordinary_starter.claim.first_production = { ...h.settledFirst };
  h.setState((old) => ({ ...old, phase: "ready", code: null, submissionState: "committed" }));
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));

  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "settled"));
  const reusedCard = within(focusCard).getByTestId("smelter-focus-reused-outcome-card");
  expect(reusedCard).toHaveTextContent("First output milestone recorded (production_only)");
  expect(reusedCard).toHaveTextContent("iron_ingot × 3");
  expect(reusedCard).toHaveTextContent("slag × 1");
  expect(reusedCard).toHaveTextContent("job 42 · tick 18");
 });

 it("simultaneously reports stock sufficient for next batch AND not currently permitted to continue, preserves 1st-batch attribution across a 2nd manual batch, and supports stopping from a staged quote", async () => {
  const h = createSmelterHarness({ locale: "zh-CN" });
  const facilitySurface = await screen.findByTestId("focus-command-facility-surface");
  const focusCard = await within(facilitySurface).findByTestId("first-session-smelter-focus-card");

  // Settle batch 1 via Agent delegation: 4 iron_ore, 1 carbon_fuel, 1 maintenance_part and 16 electricity remain (enough for batch 2!),
  // while ScheduleRecipe grant was 8 units and is now 0/8 exhausted.
  h.observation.actionOriginals.push({
   selection,
   mode: "agent",
   operationId: "preview:permit-1:action",
   state: "committed",
   modelInvoked: true,
   jobId: 42,
  });
  h.observation.world.view.state.material_ledgers["site:site"] = {
   iron_ore: 4,
   carbon_fuel: 1,
   maintenance_part: 1,
  };
  h.observation.world.view.state.agents.agent.state.resources.amounts.electricity = 16;
  h.authorizations[0].spent_units = 8;
  h.authorizations[0].remaining_units = 0;
  h.observation.owner.view.ordinary_starter.claim.first_production = { ...h.settledFirst };
  h.setState((old) => ({
   ...old,
   originalOperationId: "preview:permit-1:action",
   agentDelegated: true,
   modelNote: "Batch 1 agent note.",
  }));

  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "settled"));

  // Simultaneously reads "库存够下一批" AND "当前未获准继续", and does NOT offer next-batch confirmation while ScheduleRecipe grant is 0/8.
  const nextStock = within(focusCard).getByTestId("smelter-focus-next-stock");
  const contPerm = within(focusCard).getByTestId("smelter-focus-continuation-permission");
  expect(nextStock).toHaveAttribute("data-stock-sufficient", "true");
  expect(nextStock).toHaveTextContent("库存够下一批");
  expect(contPerm).toHaveAttribute("data-continuation-permitted", "false");
  expect(contPerm).toHaveTextContent("当前未获准继续");
  expect(contPerm).toHaveTextContent("不会发生第二次模型扣费");
  expect(contPerm).toHaveTextContent("0/8");
  expect(within(focusCard).queryByTestId("smelter-focus-request-next-quote")).toBeNull();

  // Natural stop exit works cleanly without any network write or model charge.
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-natural-stop"));
  expect(within(focusCard).getByTestId("smelter-focus-natural-stop-note")).toHaveTextContent("已在此自然停手");
  expect(h.driver.start).not.toHaveBeenCalled();
  expect(h.driver.directAction).not.toHaveBeenCalled();
  expect(h.driver.preview).not.toHaveBeenCalled();

  // Even if ScheduleRecipe authority is restored (8/8), insufficient factory stock STILL withholds next-batch confirmation.
  h.authorizations[0].spent_units = 0;
  h.authorizations[0].remaining_units = 8;
  h.observation.world.view.state.material_ledgers["site:site"].maintenance_part = 0;
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));
  await waitFor(() => expect(within(focusCard).getByTestId("smelter-focus-next-stock")).toHaveAttribute("data-stock-sufficient", "false"));
  expect(within(focusCard).getByTestId("smelter-focus-next-stock")).toHaveTextContent("厂内库存不足下一批");
  expect(within(focusCard).queryByTestId("smelter-focus-request-next-quote")).toBeNull();

  // Restore stock -> request next-batch quote, then test stopping directly from the staged quote ("暂不继续，保留当前成果停手").
  h.observation.world.view.state.material_ledgers["site:site"].maintenance_part = 1;
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));
  const firstNextQuoteBtn = await within(focusCard).findByTestId("smelter-focus-request-next-quote");
  await waitFor(() => expect(firstNextQuoteBtn).toBeEnabled());
  fireEvent.click(firstNextQuoteBtn);

  const firstConfirmBox = await within(focusCard).findByTestId("smelter-focus-next-confirm-box");
  const stopFromQuoteBtn = within(firstConfirmBox).getByTestId("smelter-focus-stop-from-quote");
  await waitFor(() => expect(stopFromQuoteBtn).toBeEnabled());
  fireEvent.click(stopFromQuoteBtn);

  // Stopping from staged quote shows natural stop confirmation note immediately without faking server endPreview, and allows ending the open check cleanly.
  expect(within(focusCard).getByTestId("smelter-focus-natural-stop-note")).toHaveTextContent("已在此自然停手");
  expect(h.driver.endPreview).not.toHaveBeenCalled();
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-end-check"));
  await waitFor(() => expect(h.driver.endPreview).toHaveBeenCalledTimes(1));
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "settled"));

  // Now stage and confirm the 2nd batch manually -> no model call, no stale Batch 1 modelNote on player Batch 2, and once Batch 2 settles, Batch 1's Agent attribution on job #42 is preserved!
  const nextQuoteBtn = await within(focusCard).findByTestId("smelter-focus-request-next-quote");
  await waitFor(() => expect(nextQuoteBtn).toBeEnabled());
  fireEvent.click(nextQuoteBtn);

  const confirmBox = await within(focusCard).findByTestId("smelter-focus-next-confirm-box");
  const submitNextBtn = within(confirmBox).getByTestId("smelter-focus-submit-next-batch");
  expect(submitNextBtn).toBeDisabled();
  const nextCheckbox = within(confirmBox).getByRole("checkbox");
  await waitFor(() => expect(nextCheckbox).toBeEnabled());
  fireEvent.click(nextCheckbox);
  await waitFor(() => expect(submitNextBtn).toBeEnabled());
  fireEvent.click(submitNextBtn);

  await waitFor(() => expect(h.driver.directAction).toHaveBeenCalledTimes(1));
  expect(h.driver.start).not.toHaveBeenCalled();
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "admitted"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("玩家手动单批请求已采用");
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).not.toHaveTextContent("Batch 1 agent note.");
  expect(within(focusCard).getByTestId("smelter-focus-reused-outcome-card")).toHaveTextContent("首产物里程碑已记录（production_only）");

  // Once Batch 2 finishes in pending_recipe_jobs, phase returns to settled and preserves Batch 1's original Agent attribution (preview:permit-1:action) on first_production job #42!
  h.observation.world.view.state.pending_recipe_jobs = {};
  fireEvent.click(within(focusCard).getByTestId("smelter-focus-readonly-refresh"));
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "settled"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Agent 单批有界委托已采用");
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("原件 preview:permit-1:action");
 });

 it("isolates co-located non-smelters, unmatched projectedProfile, and foreign-owner facilities while keeping refresh strictly read-only", async () => {
  const h = createSmelterHarness({ locale: "en" });
  h.observation.actionOriginals.push({
   selection,
   mode: "direct",
   operationId: "direct:manual-1:action",
   state: "committed",
   modelInvoked: false,
   jobId: 42,
  });
  h.observation.owner.view.ordinary_starter.claim.first_production = { ...h.settledFirst };

  const facilitySurface = await screen.findByTestId("focus-command-facility-surface");
  const focusCard = await within(facilitySurface).findByTestId("first-session-smelter-focus-card");
  const refreshBtn = within(focusCard).getByTestId("smelter-focus-readonly-refresh");
  await waitFor(() => expect(refreshBtn).toBeEnabled());
  fireEvent.click(refreshBtn);
  await waitFor(() => {
   expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "settled");
   expect(refreshBtn).toBeEnabled();
  });
  // Manual 1st batch stop copy never implies a prior model charge occurred.
  expect(within(focusCard).getByTestId("smelter-focus-continuation-permission")).toHaveTextContent("1-batch production run settled and stopped naturally");
  expect(within(focusCard).getByTestId("smelter-focus-continuation-permission")).not.toHaveTextContent("second model charge");

  const viewCallsBefore = h.driver.firstSessionView.mock.calls.length;
  fireEvent.click(refreshBtn);
  await waitFor(() => expect(h.driver.firstSessionView.mock.calls.length).toBe(viewCallsBefore + 1));
  expect(h.driver.firstSessionView).toHaveBeenLastCalledWith({ reconcileOriginals: true });
  expect(within(focusCard).getAllByText(/First output milestone recorded \(production_only\)/)).toHaveLength(1);
  expect(h.driver.start).not.toHaveBeenCalled();
  expect(h.driver.directAction).not.toHaveBeenCalled();
  expect(h.driver.preview).not.toHaveBeenCalled();
  expect(h.driver.nativeGrant).not.toHaveBeenCalled();

  // Selecting a co-located Assembler on the SAME site_id ("site"), another smelter ID, or a foreign-owner facility hides the card completely.
  h.setMapSelection({ kind: "factory", id: "assembler-1" });
  await waitFor(() => expect(within(facilitySurface).queryByTestId("first-session-smelter-focus-card")).toBeNull());

  h.setMapSelection({ kind: "factory", id: "other-factory" });
  expect(within(facilitySurface).queryByTestId("first-session-smelter-focus-card")).toBeNull();

  h.setMapSelection({ kind: "factory", id: "foreign-owner" });
  expect(within(facilitySurface).queryByTestId("first-session-smelter-focus-card")).toBeNull();

  // Returning to the player's own smelter restores the read-back outcome without firing mutations.
  h.setMapSelection({ kind: "factory", id: "factory" });
  const restored = await within(facilitySurface).findByTestId("first-session-smelter-focus-card");
  expect(restored).toHaveAttribute("data-smelter-focus-phase", "settled");
  expect(h.driver.start).not.toHaveBeenCalled();
  expect(h.driver.directAction).not.toHaveBeenCalled();

  // Standalone mount with unmatched foreign projectedProfile does NOT splice foreign candidateAvailable or energyLoop, and C10 learn button works with string locale.
  cleanup();
  const { container } = render(() => (
   <FirstSessionSmelterFocusCard
    locale="en"
    module={{ id: "factory", kind: "factory" }}
    projectedProfile={{
     profileId: "starter-industrial-smelter-to-assembler-v1",
     profileRevision: 1,
     candidateAvailable: true,
     progressionEffect: "open_assembler_candidate_only",
     settled: { jobId: 999, settledAt: 5, owner: "another-agent", acceptedBatches: 1, consume: selection.maxConsume, produce: [{ kind: "iron_ingot", amount: 3 }], powerRequired: 8 },
     energyLoop: { firstProductSettled: true, ownerElectricityBalance: 999, activePowerPlantCount: 3, stalledPowerPlantCount: 0, activeMinerCount: 2, grossGenerationPerTick: 36, activeRecipePowerDemandPerTick: 0, netElectricityPerTick: 36, positiveNetSelfSustaining: true, candidates: [] },
    }}
    source={{
     facts: {
      claim: h.observation.owner.view.ordinary_starter.claim,
      factory: h.observation.world.view.state.factories.factory,
      first: h.settledFirst,
      electricity: 16,
      inputMaterials: { iron_ore: 4, carbon_fuel: 1, maintenance_part: 1 },
      agentMaterials: {},
      grants: [],
      allGrants: [],
      openPreviews: [],
      actionOriginals: [],
      tick: 20,
     },
     state: { ready: true, phase: "ready", fence },
    }}
   />
  ));
  expect(container.textContent).toContain("Verified from world record (local submitter mode unrecorded)");
  expect(container.textContent).toContain("Assembler MK1 candidate eligibility is not yet available.");
  expect(screen.queryByTestId("owner-energy-loop-summary")).toBeNull();
  fireEvent.click(screen.getByTestId("c10-learn-btn"));
  expect(screen.getByTestId("c10-inline-delegation-guide")).toBeVisible();
 });

 it("reconciles unknown originals during read-only lookup and retains unrecorded attribution when Batch 1 settled in another browser before a local Batch 2", async () => {
  const h = createSmelterHarness({ locale: "en" });
  const facilitySurface = await screen.findByTestId("focus-command-facility-surface");
  const focusCard = await within(facilitySurface).findByTestId("first-session-smelter-focus-card");

  // Batch 1 (job #42) was already settled in another browser -> absent from this browser's local actionOriginals.
  h.observation.owner.view.ordinary_starter.claim.first_production = { ...h.settledFirst };
  // Now the player submits a 2nd manual batch in THIS browser whose response was initially lost (unknown).
  h.observation.actionOriginals = [{
   selection,
   mode: "direct",
   operationId: "preview:permit-2:action",
   state: "unknown",
   modelInvoked: false,
  }];
  h.setState((old) => ({
   ...old,
   phase: "paused",
   code: "operation_unknown",
   submissionState: "unknown",
   agentDelegated: false,
   originalOperationId: "preview:permit-2:action",
  }));

  // Wire firstSessionView({ reconcileOriginals: true }) to simulate read-only lookup settling Batch 2 (job #43) with canonical Rust Cognition receipt { commit_record, lineage, feedback }.
  let serverCommittedBatch2 = false;
  h.driver.firstSessionView.mockImplementation(async (opts) => {
   const unknownIdx = h.observation.actionOriginals.findIndex((item) => item.state === "unknown");
   if (opts?.reconcileOriginals && serverCommittedBatch2 && unknownIdx >= 0) {
    h.observation.actionOriginals[unknownIdx] = {
     ...h.observation.actionOriginals[unknownIdx],
     state: "committed",
     receipt: {
      rawJson: JSON.stringify({
       outcome: {
        status: "committed",
        receipt: {
         commit_record: { action_id: "action:43" },
         lineage: { action_id: "action:43", receipt_id: "rcpt-43" },
         feedback: { status: "committed", candidate_action_id: 43, runtime_receipt_id: "rcpt-43" },
        },
       },
      }),
     },
    };
    h.setState((old) => ({ ...old, phase: "ready", code: null, submissionState: "committed" }));
   }
   return h.observation;
  });

  const refreshBtn = within(focusCard).getByTestId("smelter-focus-readonly-refresh");
  await waitFor(() => expect(refreshBtn).toBeEnabled());
  fireEvent.click(refreshBtn);
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "unknown"));

  // Server commits Batch 2 (job #43) and world finishes running Batch 2 -> read-only refresh reconciles the original!
  serverCommittedBatch2 = true;
  await waitFor(() => expect(refreshBtn).toBeEnabled());
  fireEvent.click(refreshBtn);
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "settled"));
  expect(h.driver.firstSessionView).toHaveBeenLastCalledWith({ reconcileOriginals: true });

  // Batch 2 (job #43) MUST NOT be misattributed to historical Batch 1 receipt (job #42): retains unrecorded submitter attribution!
  const adoption = within(focusCard).getByTestId("smelter-focus-adoption");
  expect(adoption).toHaveTextContent("Verified from world record (local submitter mode unrecorded)");
  expect(adoption).not.toHaveTextContent("Submitted directly by player");
  expect(adoption).not.toHaveTextContent("preview:permit-2:action");

  // Conversely, when a local original carries a canonical Cognition receipt matching settled job #42, it DOES match Batch 1!
  h.observation.actionOriginals.unshift({
   selection,
   mode: "agent",
   operationId: "preview:permit-1:action",
   state: "committed",
   modelInvoked: true,
   receipt: {
    rawJson: JSON.stringify({
     outcome: {
      status: "committed",
      receipt: {
       commit_record: { action_id: "action:42" },
       lineage: { action_id: "action:42", receipt_id: "rcpt-42" },
       feedback: { status: "committed", candidate_action_id: 42, runtime_receipt_id: "rcpt-42" },
      },
     },
    }),
   },
  });
  await waitFor(() => expect(refreshBtn).toBeEnabled());
  fireEvent.click(refreshBtn);
  await waitFor(() => expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Adopted by 1-batch Agent delegation"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Original preview:permit-1:action");

  // And if another browser admits Batch 3 (job #99) while this browser's latest original was rejected, admittedOriginal stays unrecorded rather than matching the rejected local original.
  h.observation.actionOriginals.push({
   selection,
   mode: "direct",
   operationId: "preview:permit-rejected:action",
   state: "rejected",
   modelInvoked: false,
  });
  h.observation.world.view.state.pending_recipe_jobs = {
   job_99: { job_id: 99, factory_id: "factory", requester_agent_id: "agent", recipe_id: "recipe.smelter.iron_ingot", ready_at: 40 },
  };
  h.setState((old) => ({ ...old, originalOperationId: null }));
  await waitFor(() => expect(refreshBtn).toBeEnabled());
  fireEvent.click(refreshBtn);
  await waitFor(() => expect(focusCard).toHaveAttribute("data-smelter-focus-phase", "admitted"));
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).toHaveTextContent("Verified from world record (local submitter mode unrecorded)");
  expect(within(focusCard).getByTestId("smelter-focus-adoption")).not.toHaveTextContent("preview:permit-rejected:action");

  // When !ready && !setupOnly (e.g. blocked recovery_required), refreshReadOnly calls driver.recover() without calling firstSessionView() with world:null.
  h.driver.recover = vi.fn(async () => true);
  h.driver.firstSessionView.mockClear();
  h.setState((old) => ({ ...old, ready: false, phase: "blocked", code: "recovery_required" }));
  readFirstSessionSmelterFocusSource().refreshReadOnly();
  await waitFor(() => expect(h.driver.recover).toHaveBeenCalledTimes(1));
  expect(h.driver.firstSessionView).not.toHaveBeenCalled();
 });
});
