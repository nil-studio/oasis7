import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";
import { boundedFirstProductionSelection, directBuildSelection } from "./browser_game_permit.js";
import { firstSessionFacts, firstSessionWorkspaceState } from "./browser_first_session_facts.js";
afterEach(cleanup);
const fence = { agent_id: "agent", task_id: "task", task_revision: "1", active_goal_reference: { goal_ref: "goal" } };
const selection = boundedFirstProductionSelection({ factory: "factory", recipe: "recipe.smelter.iron_ingot", batches: 1, maxElectricity: 8,
 maxConsume: [{ kind: "iron_ore", amount: 4 }, { kind: "carbon_fuel", amount: 1 }, { kind: "maintenance_part", amount: 1 }] }, "agent");
function fixture({ claimed = true, built = true, settled = false, modelReady = true, locale = "en", formalOnly = false, modelSource = "byok" } = {}) {
 const claim = { agent_id: "agent", owner_binding: "owner", offer_id: "offer", slot_id: "slot", site_id: "site", factory_id: "factory",
  location_id: "location", profile_id: "ordinary-industrial-starter-v1", profile_revision: 1, recipe_id: "recipe.smelter.iron_ingot", materials: { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 } };
 const first = { ...claim, job_id: 42, consume: selection.maxConsume, produce: [{ kind: "iron_ingot", amount: 3 }], byproducts: [{ kind: "slag", amount: 1 }], power_required: 8 };
 const observation = { owner: { logical_tick: 5, view: { canonical_agent_owner: { agent_id: "agent" }, native_delegation_source_id: "source",
  native_delegation_authorizations: ["ScheduleRecipe", "BuildFactory"].map((action) => ({ grant: { grant_id: action, source_id: "source", agent_id: "agent", object_id: "factory", action_kinds: [action], revision: 1,
   valid_from_tick: 0, valid_until_tick: 100, limit_units: 8, revoked: false }, spent_units: 0, remaining_units: 8 })),
  ordinary_starter: { eligible: true, owner_binding: "owner", claim: claimed ? { ...claim, ...(settled ? { first_production: first } : {}) } : null,
   offers: { offer: { offer: { offer_id: "offer", materials: claim.materials, slots: { slot: { factory_id: "factory", site_id: "site", construction_electricity: 8 } } }, available_slots: ["slot"], blocker: null } } } } },
  world: { view: { state: { agents: { agent: { state: { resources: { amounts: { electricity: 24 } } } } }, material_ledgers: { "agent:agent": { iron_ore: 4 }, "site:site": { iron_ore: 4, carbon_fuel: 1, maintenance_part: 1 } },
   factories: built ? { factory: { factory_id: "factory", site_id: "site", builder_agent_id: "agent", site_location_id: "location", input_ledger: "site:site" } } : {},
   agent_location_authorities: { agent: { active: true, agent_id: "agent", location_id: "location" } },
   factory_site_authorities: { site: { active: true, chunk_ready: true, site_id: "site", location_id: "location", owner_agent_id: "agent" } },
   location_anchors: { location: { active: true, location_id: "location" } },
  } } } };
 const [state, setState] = createSignal({ ready: true, phase: "ready", fence });
 const preview = { permitId: "preview-id", confirmedFence: fence, contextOperationId: "preview:fixture", selection };
 const driver = { modelSource, firstSessionView: vi.fn(async () => observation), operationId: vi.fn((domain) => domain),
  nextPreviewPermitId: vi.fn(async () => "preview-id"), endPreview: vi.fn(async () => {}),
  preview: vi.fn(async () => preview), nativeGrant: vi.fn(async () => {}), directAction: vi.fn(async () => {}),
  starterClaim: vi.fn(async () => ({ type: "WorldRule", data: { actor_id: "agent", request_id: "claim", command: { kind: "ordinary_starter", data: {} } } })),
  modelSession: { snapshot: () => modelSource === "device" ? ({ checked: modelReady, source: "device", phase: "ready", stopped: !modelReady }) : ({ checked: modelReady, hasKey: modelReady }) },
  start: vi.fn(async () => { setState((old) => ({ ...old, phase: "settled", submissionState: "committed", agentDelegated: true, originalOperationId: "original-action" })); }),
 };
 render(() => <BrowserFirstSessionPane formalOnly={formalOnly} locale={locale} driver={() => driver} state={state} />);
 return { driver, observation, first, setState, preview };
}
describe("ordinary first-session native consumer", () => {
 it("reads formal claim and settlement evidence without assuming a balance or permitting another action", async () => {
  const f = fixture();
  f.observation.world = null;
  f.setState({ ready: false, phase: "formal_bound", formalNative: true, fence });
  expect(await screen.findByText("Starter claimed")).toBeVisible();
  expect(screen.getByText(/No first-batch settlement/)).toBeVisible();
  expect(screen.getByText(/balances remain unverified/)).toBeVisible();
  expect(screen.queryByText(/Materials I hold/)).toBeNull();
  const refresh = screen.getByRole("button", { name: "Read current resources and jobs" });
  f.observation.owner.view.ordinary_starter.claim.first_production = f.first;
  fireEvent.click(refresh);
  const receipt = await screen.findByRole("status");
  for (const value of ["Iron ingot × 3", "Maintenance part × 1", "Slag × 1", "8 electricity", "Job 42"]) expect(receipt).toHaveTextContent(value);
  expect(screen.queryByRole("combobox", { name: "Next choice" })).toBeNull();
  f.first.factory_id = "wrong-factory";
  fireEvent.click(refresh);
  await screen.findByRole("alert");
  expect(screen.queryByText(/First product settled/)).toBeNull();
  expect(f.driver.directAction).not.toHaveBeenCalled();
  expect(f.driver.nativeGrant).not.toHaveBeenCalled();
  expect(f.driver.start).not.toHaveBeenCalled();
 });
 it("limits formal setup to reviewed grants, without sending the claim or invoking a model", async () => {
  const f = fixture({ claimed: false, built: false });
  f.setState({ ready: false, phase: "formal_bound", formalNative: true, fence });
  fireEvent.click(await screen.findByRole("button", { name: "Review claim authority" }));
  const send = await screen.findByRole("button", { name: "Submit this player operation" });
  expect(send).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: "I confirm this exact object, scope and action" }));
  fireEvent.click(send);
  await waitFor(() => expect(f.driver.nativeGrant).toHaveBeenCalledTimes(1));
  expect(f.driver.starterClaim).not.toHaveBeenCalled();
  expect(f.driver.directAction).not.toHaveBeenCalled();
  expect(f.driver.start).not.toHaveBeenCalled();
 });
 it.each(["zh-CN", "en"])("explains finite supply exhaustion and distinguishes an unpublished offer in %s", async (locale) => {
  const f = fixture({ claimed: false, built: false, locale }), zh = locale === "zh-CN";
  await screen.findByRole("button", { name: zh ? "准备领取权限" : "Review claim authority" });
  const status = f.observation.owner.view.ordinary_starter;
  status.eligible = false; status.blocker = "ordinary_starter_supply_unavailable";
  status.offers.offer.blocker = "ordinary_starter_supply_unavailable"; status.offers.offer.available_slots = [];
  fireEvent.click(screen.getByRole("button", { name: zh ? "读取当前资源与作业" : "Read current resources and jobs" }));
  expect(await screen.findByText(zh ? /有限材料、电力或可用场地不足/ : /Finite materials, electricity or available sites are insufficient/)).toBeVisible();
  expect(screen.getByRole("status")).toHaveTextContent(zh ? "不保证后续补充供给" : "later replenishment is not guaranteed");
  expect(screen.getByRole("status")).not.toHaveTextContent("ordinary_starter_supply_unavailable");
  expect(screen.getByText(/"starter_blocker": "ordinary_starter_supply_unavailable"/).closest("details")).not.toBeNull();
  expect(screen.getByRole("button", { name: zh ? "准备领取权限" : "Review claim authority" })).toBeDisabled();
  status.offers = {};
  fireEvent.click(screen.getByRole("button", { name: zh ? "读取当前资源与作业" : "Read current resources and jobs" }));
  expect(await screen.findByText(zh ? /尚未公布可领取的公共起步方案/ : /has not published a public starter offer/)).toBeVisible();
  expect(screen.queryByText(zh ? /有限材料、电力或可用场地不足/ : /Finite materials, electricity or available sites are insufficient/)).toBeNull();
  expect(f.driver.start).not.toHaveBeenCalled(); expect(f.driver.directAction).not.toHaveBeenCalled(); expect(f.driver.nativeGrant).not.toHaveBeenCalled();
 });
 it.each(["zh-CN", "en"])("explains unknown originals with read-only recovery guidance in %s", async (locale) => {
  const f = fixture({ locale }), zh = locale === "zh-CN";
  f.driver.preview.mockRejectedValue(Object.assign(new Error("operation_unknown"), { code: "operation_unknown" }));
  fireEvent.click(await screen.findByRole("button", { name: zh ? "核对单批权限与完整报价" : "Review one-batch authority and full quote" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent(zh ? "请保留原件" : "Retain the original");
  expect(alert).toHaveTextContent(zh ? "只读核对原件" : "Look up original operations");
  expect(alert).toHaveTextContent(zh ? "结果未知时不要再次提交" : "do not submit again while the result is unknown");
  expect(alert).not.toHaveTextContent("operation_unknown");
  expect(screen.getByText(/"error": "operation_unknown"/).closest("details")).not.toBeNull();
  expect(f.driver.preview).toHaveBeenCalledTimes(1);
  expect(f.driver.start).not.toHaveBeenCalled(); expect(f.driver.directAction).not.toHaveBeenCalled(); expect(f.driver.nativeGrant).not.toHaveBeenCalled();
 });
 it("waits for explicit exact grant confirmation and never starts a model for the claim", async () => {
  const f = fixture({ claimed: false, built: false });
  const button = await screen.findByRole("button", { name: "Review claim authority" });
  fireEvent.click(button);
  expect(await screen.findByText(/Claim the selected starter/)).toBeVisible();
  expect(f.driver.nativeGrant).not.toHaveBeenCalled(); expect(f.driver.start).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("checkbox", { name: "I confirm this exact object, scope and action" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Submit this player operation" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "Submit this player operation" }));
  await waitFor(() => expect(f.driver.nativeGrant).toHaveBeenCalledTimes(1));
  expect(f.driver.nativeGrant.mock.calls[0][0]).toMatchObject({ confirmedFence: fence, operation: { action_kinds: ["WorldRule"], object_id: "offer", limit_units: "1" } });
  expect(f.driver.start).not.toHaveBeenCalled(); expect(f.driver.directAction).not.toHaveBeenCalled();
  f.observation.owner.view.native_delegation_authorizations.push({ grant: { grant_id: "claim", source_id: "source", agent_id: "agent", object_id: "offer", action_kinds: ["WorldRule"], revision: 1, valid_from_tick: 0, valid_until_tick: 100, limit_units: 1, revoked: false }, spent_units: 0, remaining_units: 1 });
  fireEvent.click(screen.getByRole("button", { name: "Read current resources and jobs" }));
  fireEvent.click(await screen.findByRole("button", { name: "Review this claim" }));
  await waitFor(() => expect(f.driver.operationId).toHaveBeenCalledWith("first-session-starter-claim", { fence, owner: "owner", offer: "offer", slot: "slot" }));
  expect(f.driver.start).not.toHaveBeenCalled(); expect(f.driver.directAction).not.toHaveBeenCalled();
 });
 it.each([["zh-CN", false], ["en", false], ["zh-CN", true], ["en", true]])("submits manually in %s with no key (BYOK %s)", async (locale, byokEnabled) => {
  const f = fixture({ locale, modelReady: false }), zh = locale === "zh-CN";
  if (!byokEnabled) f.driver.modelSession = null;
  fireEvent.click(await screen.findByRole("button", { name: zh ? "核对单批权限与完整报价" : "Review one-batch authority and full quote" }));
  const submit = await screen.findByRole("button", { name: zh ? "由我提交这次操作" : "Submit this action myself" });
  expect(submit).toBeDisabled();
  expect(Boolean(screen.queryByText(/请先配置并检查模型连接|configure and check a model connection/))).toBe(byokEnabled);
  expect(screen.queryByText(/模型代办会在我的供应商账号计费|model delegation charges/)).toBeNull();
  expect(screen.queryByRole("button", { name: zh ? "让 Agent 只代办这一批" : "Let the Agent handle only this batch" })).toBeNull();
  expect(f.driver.directAction).not.toHaveBeenCalled();
  const consent = screen.getByRole("checkbox", { name: zh ? "我确认这份报价和这次玩家操作" : "I confirm this quote and this player action" });
  await waitFor(() => expect(consent).toBeEnabled());
  fireEvent.click(consent);
  await waitFor(() => expect(submit).toBeEnabled());
  fireEvent.click(submit);
  await waitFor(() => expect(f.driver.directAction).toHaveBeenCalledTimes(1));
  expect(f.driver.directAction).toHaveBeenCalledWith({ permitId: "first-session-player-action", confirmedFence: fence,
   selection, contextOperationId: "preview:fixture" });
  expect(f.driver.start).not.toHaveBeenCalled();
  expect(screen.queryByText(/首批产品已由世界结算|First product settled by the world/)).toBeNull();
 });
 it("requires fresh confirmation after changing between direct and paid execution", async () => {
  const f = fixture();
  fireEvent.click(await screen.findByRole("button", { name: "Review one-batch authority and full quote" }));
  const mode = await screen.findByRole("combobox", { name: "Batch execution" });
  await waitFor(() => expect(mode).toBeEnabled());
  expect(mode.value).toBe("player");
  fireEvent.click(screen.getByRole("checkbox", { name: "I confirm this quote and this player action" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Submit this action myself" })).toBeEnabled());
  fireEvent.change(mode, { target: { value: "agent" } });
  expect(screen.getByRole("button", { name: "Let the Agent handle only this batch" })).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: /model delegation charges/ }));
  fireEvent.change(mode, { target: { value: "player" } });
  expect(screen.getByRole("button", { name: "Submit this action myself" })).toBeDisabled();
  expect(f.driver.start).not.toHaveBeenCalled(); expect(f.driver.directAction).not.toHaveBeenCalled();
 });
 it("keeps an unknown first submission out of the paid route", async () => {
  const f = fixture();
  f.driver.directAction.mockRejectedValue(Object.assign(new Error("operation_unknown"), { code: "operation_unknown" }));
  fireEvent.click(await screen.findByRole("button", { name: "Review one-batch authority and full quote" }));
  const consent = await screen.findByRole("checkbox", { name: "I confirm this quote and this player action" });
  await waitFor(() => expect(consent).toBeEnabled());
  fireEvent.click(consent);
  fireEvent.click(screen.getByRole("button", { name: "Submit this action myself" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Retain the original");
  expect(screen.queryByRole("combobox", { name: "Batch execution" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Submit this action myself" })).toBeNull();
  expect(f.driver.directAction).toHaveBeenCalledTimes(1); expect(f.driver.start).not.toHaveBeenCalled();
 });
 it("does not reuse paid consent if the model becomes unavailable", async () => {
  const f = fixture();
  fireEvent.click(await screen.findByRole("button", { name: "Review one-batch authority and full quote" }));
  const mode = await screen.findByRole("combobox", { name: "Batch execution" });
  await waitFor(() => expect(mode).toBeEnabled());
  fireEvent.change(mode, { target: { value: "agent" } });
  fireEvent.click(screen.getByRole("checkbox", { name: /model delegation charges/ }));
  expect(screen.getByRole("button", { name: "Let the Agent handle only this batch" })).toBeEnabled();
  f.driver.modelSession.snapshot = () => ({ checked: false, hasKey: false });
  f.setState(old => ({ ...old }));
  expect(screen.getByRole("button", { name: "Submit this action myself" })).toBeDisabled();
  expect(screen.getByRole("checkbox", { name: "I confirm this quote and this player action" })).not.toBeChecked();
  expect(f.driver.start).not.toHaveBeenCalled(); expect(f.driver.directAction).not.toHaveBeenCalled();
 });
 it("confirms full signed inputs and delegates one exact quoted Context, then distinguishes request confirmation from product settlement", async () => {
  const f = fixture();
  fireEvent.click(await screen.findByRole("button", { name: "Review one-batch authority and full quote" }));
  expect(await screen.findByText(/Full input limit:.*Maintenance part × 1/)).toBeVisible();
  expect(f.driver.start).not.toHaveBeenCalled();
  fireEvent.change(screen.getByRole("combobox", { name: "Batch execution" }), { target: { value: "agent" } });
  fireEvent.click(screen.getByRole("checkbox", { name: "I confirm this quote and current task; model delegation charges my provider account" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Let the Agent handle only this batch" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "Let the Agent handle only this batch" }));
  await waitFor(() => expect(f.driver.start).toHaveBeenCalledWith({ modelConfirmed: true, delegation: { permitId: "first-session-agent-one-batch", selection,
   contextOperationId: "preview:fixture" } }));
  expect(f.driver.directAction).not.toHaveBeenCalled();
  expect(await screen.findByText(/Request result: Confirmed/)).toBeVisible();
  expect(screen.queryByText(/First product settled by the world/)).toBeNull();
  f.observation.owner.view.ordinary_starter.claim.first_production = f.first;
  fireEvent.click(screen.getByRole("button", { name: "Read current resources and jobs" }));
  expect(await screen.findByText(/First product settled by the world/)).toBeVisible();
  expect(screen.getByRole("combobox", { name: "Next choice" }).value).toBe("");
 });
 it("requires the player's independent next choice, and submits that chosen batch without calling the model", async () => {
  const f = fixture({ settled: true });
  const choice = await screen.findByRole("combobox", { name: "Next choice" });
  expect(screen.queryByRole("button", { name: "Review one-batch authority and full quote" })).toBeNull();
  fireEvent.change(choice, { target: { value: "produce" } });
  fireEvent.click(screen.getByRole("button", { name: "Review one-batch authority and full quote" }));
  await screen.findByRole("button", { name: "Submit this action myself" });
  fireEvent.click(screen.getByRole("checkbox", { name: "I confirm this quote and this player action" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Submit this action myself" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "Submit this action myself" }));
  await waitFor(() => expect(f.driver.directAction).toHaveBeenCalledWith({ permitId: "first-session-player-action", confirmedFence: fence,
   selection, contextOperationId: "preview:fixture" }));
  expect(f.driver.start).not.toHaveBeenCalled();
 });
 it("fails closed for another owner's factory or first-production receipt", async () => {
  const f = fixture({ settled: true });
  await screen.findByRole("combobox", { name: "Next choice" });
  const altered = structuredClone(f.observation); altered.owner.view.ordinary_starter.claim.first_production.factory_id = "other-owner-factory";
  expect(() => firstSessionFacts(altered, "agent")).toThrow("game_response_invalid");
  altered.owner.view.ordinary_starter.claim.first_production.factory_id = "factory";
  altered.world.view.state.factories.factory.builder_agent_id = "another-agent";
  expect(() => firstSessionFacts(altered, "agent")).toThrow("game_response_invalid");
 });
 it("distinguishes a verified empty electricity stock from a missing Agent observation", async () => {
  const f = fixture(); await screen.findByRole("button", { name: "Review one-batch authority and full quote" });
  const observed = structuredClone(f.observation); observed.world.view.state.agents.agent.state.resources.amounts = {};
  expect(firstSessionFacts(observed, "agent").electricity).toBe(0);
  delete observed.world.view.state.agents.agent;
  expect(firstSessionFacts(observed, "agent").electricity).toBeNull();
 });
});

it.each(["device", "byok"])("requires exact formal first-batch consent for %s", async (modelSource) => {
 const f = fixture({ formalOnly: true, modelSource });
 f.setState(old => ({ ...old, formalNative: true }));
 const review = await screen.findByRole("button", { name: "Review one-batch authority and full quote" });
 fireEvent.click(review);
 const mode = await screen.findByRole("combobox", { name: "Batch execution" });
 expect(mode.value).toBe("player");
 fireEvent.change(mode, { target: { value: "agent" } });
 const start = screen.getByRole("button", { name: "Let the Agent handle only this batch" });
 expect(start).toBeDisabled();
 const label = modelSource === "device" ? /use only installed on-device model resources/ : /model delegation charges my provider account/;
 fireEvent.click(screen.getByRole("checkbox", { name: label }));
 await waitFor(() => expect(start).toBeEnabled());
 fireEvent.click(start);
 await waitFor(() => expect(f.driver.start).toHaveBeenCalledWith({ modelConfirmed: true,
  delegation: { permitId: "first-session-agent-one-batch", selection, contextOperationId: "preview:fixture" } }));
 expect(f.driver.start).toHaveBeenCalledTimes(1);
 expect(f.driver.directAction).not.toHaveBeenCalled();
});
it("keeps formal manual only when formal native qualification is absent", async () => {
 const f = fixture({ formalOnly: true, modelSource: "device" });
 fireEvent.click(await screen.findByRole("button", { name: "Review one-batch authority and full quote" }));
 await screen.findByRole("button", { name: "Submit this action myself" });
 expect(screen.queryByRole("combobox", { name: "Batch execution" })).toBeNull();
 expect(f.driver.start).not.toHaveBeenCalled();
});

describe("anchored ordinary first-factory workspace (#8374)", () => {
 it("drives cold-entry claim -> build -> multi-input supply -> first-batch quote on one site/factory anchor without fake progress", async () => {
  const claimRecord = {
   agent_id: "agent", owner_binding: "owner", offer_id: "offer", slot_id: "slot", site_id: "site", factory_id: "factory",
   location_id: "location", profile_id: "ordinary-industrial-starter-v1", profile_revision: 1,
   recipe_id: "recipe.smelter.iron_ingot", materials: { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 },
  };
  const buildQuote = {
   permitId: "build-preview-id",
   confirmedFence: fence,
   contextOperationId: "preview:build",
   selection: directBuildSelection({
    site: "site",
    factory: "factory",
    factoryKind: "factory.smelter.mk1",
    maxElectricity: 8,
    maxConsume: [{ kind: "iron_ore", amount: 2 }],
   }, "agent"),
  };
  const batchQuote = {
   permitId: "batch-preview-id",
   confirmedFence: fence,
   contextOperationId: "preview:batch",
   selection,
  };
  const authorizations = [];
  const observation = {
   openPreviews: [],
   actionOriginals: [],
   owner: {
    logical_tick: 5,
    view: {
     canonical_agent_owner: { agent_id: "agent" },
     native_delegation_source_id: "source",
     native_delegation_authorizations: authorizations,
     ordinary_starter: {
      eligible: true,
      owner_binding: "owner",
      claim: null,
      offers: {
       exhausted: {
        offer: {
         offer_id: "exhausted",
         materials: claimRecord.materials,
         slots: { stale_slot: { factory_id: "stale-factory", site_id: "stale-site", construction_electricity: 99 } },
        },
        available_slots: [],
        blocker: "ordinary_starter_supply_unavailable",
       },
       offer: {
        offer: {
         offer_id: "offer",
         materials: claimRecord.materials,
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
      material_ledgers: { "agent:agent": {}, "site:site": {} },
      factories: {},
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
  const driver = {
   modelSource: "manual",
   firstSessionView: vi.fn(async () => observation),
   operationId: vi.fn((domain, payload) => `${domain}:${JSON.stringify(payload).length}`),
   nextPreviewPermitId: vi.fn(async ({ kind }) => `${kind}-preview-id`),
   endPreview: vi.fn(async ({ contextOperationId }) => {
    observation.openPreviews = observation.openPreviews.filter((item) => item.contextOperationId !== contextOperationId);
   }),
   preview: vi.fn(async ({ permitId, kind }) => {
    const quote = kind === "build" ? buildQuote : batchQuote;
    observation.openPreviews = [{
     permitId,
     contextOperationId: quote.contextOperationId,
     context: { valid_until_tick: 100 },
     hasOriginal: false,
     selection: quote.selection,
    }];
    return quote;
   }),
   nativeGrant: vi.fn(async ({ operation }) => {
    if (operation.operation === "install") {
     const limit = Number(operation.limit_units);
     authorizations.push({
      grant: {
       grant_id: operation.grant_id,
       source_id: "source",
       agent_id: "agent",
       object_id: operation.object_id,
       action_kinds: operation.action_kinds,
       revision: 1,
       valid_from_tick: 0,
       valid_until_tick: 100,
       limit_units: limit,
       revoked: false,
      },
      spent_units: 0,
      remaining_units: limit,
     });
    }
    setState((old) => ({ ...old, phase: "ready", code: null, agentDelegated: false }));
   }),
   directAction: vi.fn(async ({ permitId, selection: chosen, contextOperationId }) => {
    const opId = `${contextOperationId ?? `direct:${permitId}`}:action`;
    if (contextOperationId) {
     observation.openPreviews = observation.openPreviews.filter((item) => item.contextOperationId !== contextOperationId);
    }
    if (chosen.kind === "direct_action" && chosen.action.type === "WorldRule") {
     observation.owner.view.ordinary_starter.claim = { ...claimRecord };
     observation.world.view.state.material_ledgers["agent:agent"] = { iron_ore: 8, carbon_fuel: 2, maintenance_part: 2 };
    } else if (chosen.kind === "direct_build") {
     observation.world.view.state.pending_factory_builds = { build_1: { factory_id: "factory" } };
    } else if (chosen.kind === "direct_action" && chosen.action.type === "TransferMaterial") {
     const { kind, amount, from_ledger: fromLedger, to_ledger: toLedger } = chosen.action.data;
     observation.world.view.state.material_ledgers["agent:agent"][kind] -= amount;
     observation.world.view.state.material_ledgers["site:site"][kind] =
      (observation.world.view.state.material_ledgers["site:site"][kind] ?? 0) + amount;
     const transferGrant = authorizations.find(({ grant }) =>
      !grant.revoked && grant.object_id === `${fromLedger}->${toLedger}:${kind}` && grant.action_kinds.includes("TransferMaterial"));
     if (transferGrant) {
      transferGrant.spent_units += 1;
      transferGrant.remaining_units -= 1;
     }
    } else if (chosen.kind === "first_production") {
     observation.world.view.state.pending_recipe_jobs = {
      job_42: { factory_id: "factory", requester_agent_id: "agent", recipe_id: "recipe.smelter.iron_ingot" },
     };
     const scheduleGrant = authorizations.find(({ grant }) =>
      !grant.revoked && grant.object_id === "factory" && grant.action_kinds.includes("ScheduleRecipe"));
     if (scheduleGrant) {
      scheduleGrant.spent_units += 8;
      scheduleGrant.remaining_units -= 8;
     }
    }
    observation.actionOriginals.push({
     selection: chosen,
     mode: "direct",
     operationId: opId,
     state: "committed",
     modelInvoked: false,
    });
    setState((old) => ({ ...old, phase: "settled", submissionState: "committed", agentDelegated: false, originalOperationId: opId }));
   }),
   starterClaim: vi.fn(async () => ({
    type: "WorldRule",
    data: { actor_id: "agent", request_id: "claim-req", command: { kind: "ordinary_starter", data: {} } },
   })),
   modelSession: null,
   start: vi.fn(),
  };

  render(() => <BrowserFirstSessionPane locale="en" driver={() => driver} state={state} />);
  const clickEnabled = async (role, name) => {
   const control = await screen.findByRole(role, { name });
   await waitFor(() => expect(control).toBeEnabled());
   fireEvent.click(control);
  };

  // 1. Anchors automatically to the viable offer/site instead of the exhausted one; switching manually to exhausted reports another offer is available.
  const anchor = await screen.findByTestId("first-session-workspace-anchor");
  await waitFor(() => expect(anchor).toHaveAttribute("data-workspace-stage", "claim_starter"));
  expect(screen.getByTestId("first-session-anchor-target")).toHaveTextContent("Candidate site site · Planned smelter factory");
  expect(screen.getByTestId("first-session-rights-summary")).toHaveTextContent("Claim right: Not authorized yet (needs 1)");
  expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("does not have starter-claim authority yet");

  const offerSelect = screen.getByRole("combobox", { name: "Published offer" });
  fireEvent.change(offerSelect, { target: { value: "exhausted" } });
  expect(anchor).toHaveAttribute("data-workspace-stage", "claim_starter");
  expect(screen.getByRole("combobox", { name: "Available site" }).options.length).toBe(0);
  expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("another published offer is still claimable");
  expect(screen.getByTestId("first-session-next-commitment")).toHaveTextContent("Select another available published offer and site below");
  await clickEnabled("button", "Read current resources and jobs");
  await waitFor(() => expect(offerSelect.value).toBe("offer"));

  // Authorize WorldRule claim grant, then confirm starter claim.
  await clickEnabled("button", "Review claim authority");
  expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("commitment draft is staged");
  await clickEnabled("checkbox", "I confirm this exact object, scope and action");
  await clickEnabled("button", "Submit this player operation");
  await waitFor(() => expect(screen.getByTestId("first-session-rights-summary")).toHaveTextContent("Claim right: Active (1/1)"));

  await clickEnabled("button", "Review this claim");
  await clickEnabled("checkbox", "I confirm this exact object, scope and action");
  await clickEnabled("button", "Submit this player operation");

  // 2. Transitions on the same anchor to build_smelter, stages a live build quote (with openPreviews lock), then build_admitted.
  await waitFor(() => expect(anchor).toHaveAttribute("data-workspace-stage", "build_smelter"));
  expect(screen.getByTestId("first-session-anchor-target")).toHaveTextContent("Anchored site site · Smelter factory");
  expect(screen.getByTestId("first-session-rights-summary")).toHaveTextContent("Build right: Not authorized yet (needs 8)");

  await clickEnabled("button", "Review build authority and quote");
  await clickEnabled("checkbox", "I confirm this exact object, scope and action");
  await clickEnabled("button", "Submit this player operation");
  await waitFor(() => expect(screen.getByTestId("first-session-rights-summary")).toHaveTextContent("Build right: Active (8/8)"));

  await clickEnabled("button", "Review build authority and quote");
  expect(await screen.findByText(/settled construction readies the facility and does not settle iron-ingot output/)).toBeVisible();
  expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("An authenticated quote is staged");
  expect(screen.getByTestId("first-session-next-commitment")).toHaveTextContent("Verify full construction material and electricity limits below");
  await clickEnabled("checkbox", "I confirm this quote and this player action");
  await clickEnabled("button", "Submit this action myself");

  await waitFor(() => expect(anchor).toHaveAttribute("data-workspace-stage", "build_admitted"));
  expect(screen.getByRole("button", { name: "Review build authority and quote" })).toBeDisabled();
  expect(screen.queryByText(/First product settled/)).toBeNull();

  // World settles smelter construction; factory input ledger starts empty while materials are held by Agent.
  observation.world.view.state.pending_factory_builds = {};
  observation.world.view.state.factories = {
   factory: { factory_id: "factory", site_id: "site", builder_agent_id: "agent", site_location_id: "location", input_ledger: "site:site" },
  };
  await clickEnabled("button", "Read current resources and jobs");

  // 3. Supply inputs: partial transfer (4 of 8 iron_ore) still auto-advances past the spent iron_ore grant to carbon_fuel and maintenance_part.
  await waitFor(() => expect(anchor).toHaveAttribute("data-workspace-stage", "supply_inputs"));
  expect(screen.getByTestId("first-session-supply-gap")).toHaveTextContent("Iron ore, Carbon fuel, Maintenance part");
  expect(screen.getByRole("combobox", { name: "Material to supply" }).value).toBe("iron_ore");
  expect(screen.getByRole("spinbutton", { name: "Supply amount" }).value).toBe("8");

  for (const [expectedKind, defaultAmount, sendAmount, remainingAfter] of [
   ["iron_ore", "8", "4", "Carbon fuel, Maintenance part"],
   ["carbon_fuel", "2", "2", "Maintenance part"],
   ["maintenance_part", "2", "2", null],
  ]) {
   await waitFor(() => expect(screen.getByRole("combobox", { name: "Material to supply" }).value).toBe(expectedKind));
   const spin = screen.getByRole("spinbutton", { name: "Supply amount" });
   expect(spin.value).toBe(defaultAmount);
   if (sendAmount !== defaultAmount) {
    fireEvent.input(spin, { target: { value: sendAmount } });
    expect(spin.value).toBe(sendAmount);
   }
   await clickEnabled("button", "Review material transfer");
   await clickEnabled("checkbox", "I confirm this exact object, scope and action");
   await clickEnabled("button", "Submit this player operation");
   await waitFor(() => expect(screen.getByTestId("first-session-rights-summary")).toHaveTextContent(/Supply right.*Active/));

   await clickEnabled("button", "Review material transfer");
   await clickEnabled("checkbox", "I confirm this exact object, scope and action");
   await clickEnabled("button", "Submit this player operation");

   const railItems = () => Array.from(screen.getByTestId("first-session-progress-rail").querySelectorAll("li"));
   if (remainingAfter) {
    await waitFor(() => expect(screen.getByTestId("first-session-supply-gap")).toHaveTextContent(remainingAfter));
    expect(railItems()[2]).toHaveAttribute("data-step-state", "current");
    expect(railItems()[3]).toHaveAttribute("data-step-state", "upcoming");
   } else {
    await waitFor(() => expect(anchor).toHaveAttribute("data-workspace-stage", "ready_first_batch"));
    expect(railItems()[2]).toHaveAttribute("data-step-state", "done");
    expect(railItems()[3]).toHaveAttribute("data-step-state", "current");
   }
  }

  // 4. Preparation ready != settled output: committed TransferMaterial status must not masquerade as admitted production before quoting.
  expect(screen.getByTestId("first-session-anchor-badge")).toHaveTextContent("Factory ready (no product settled yet)");
  await clickEnabled("button", "Review one-batch authority and full quote");
  await clickEnabled("checkbox", "I confirm this exact object, scope and action");
  await clickEnabled("button", "Submit this player operation");
  await waitFor(() => expect(screen.getByTestId("first-session-rights-summary")).toHaveTextContent("Batch schedule right: Active (8/8)"));
  expect(anchor).toHaveAttribute("data-workspace-stage", "ready_first_batch");
  expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("first iron-ingot batch quote has not been reviewed and submitted yet");
  expect(screen.getByTestId("first-session-next-commitment")).toHaveTextContent("inspect the authenticated 1-batch iron-ingot quote");

  await clickEnabled("button", "Review one-batch authority and full quote");
  await waitFor(() => expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("An authenticated quote is staged"));
  expect(screen.getByTestId("first-session-next-commitment")).toHaveTextContent("Verify full one-batch inputs");
  await clickEnabled("checkbox", "I confirm this quote and this player action");
  await clickEnabled("button", "Submit this action myself");

  await waitFor(() => {
   expect(screen.getByText(/Request result: Confirmed/)).toBeVisible();
   expect(anchor).toHaveAttribute("data-workspace-stage", "batch_admitted");
   expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("request confirmation is not product settlement");
  });
  expect(screen.getByTestId("first-session-anchor-badge")).toHaveTextContent("First batch admitted · awaiting settlement");
  expect(screen.getByRole("button", { name: "Review one-batch authority and full quote" })).toBeDisabled();
  expect(screen.queryByText(/First product settled by the world/)).toBeNull();
  const postSubmitItems = Array.from(screen.getByTestId("first-session-progress-rail").querySelectorAll("li"));
  expect(postSubmitItems[2]).toHaveAttribute("data-step-state", "done");
  expect(postSubmitItems[3]).toHaveAttribute("data-step-state", "current");
  expect(driver.start).not.toHaveBeenCalled();
 });

 it("separates preparation modes, refreshes facts when moving from formal_bound to ready, and locks mutations on unknown originals", async () => {
  const f = fixture({ claimed: false, built: false });
  const fullWorld = f.observation.world;
  f.setState({ ready: false, phase: "idle", fence });
  const anchor = await screen.findByTestId("first-session-workspace-anchor");
  await waitFor(() => expect(anchor).toHaveAttribute("data-preparation-mode", "true"));
  expect(anchor).toHaveAttribute("data-workspace-stage", "executor_setup");
  const idleSteps = Array.from(screen.getByTestId("first-session-progress-rail").querySelectorAll("li"));
  expect(idleSteps.every((item) => item.getAttribute("data-step-state") !== "current")).toBe(true);

  f.observation.world = null;
  f.setState({ ready: false, phase: "formal_bound", formalNative: true, fence });
  await waitFor(() => expect(anchor).toHaveAttribute("data-workspace-stage", "formal_setup"));
  expect(anchor).toHaveAttribute("data-preparation-mode", "true");
  expect(screen.getByTestId("first-session-anchor-badge")).toHaveTextContent("Preparation only");
  expect(screen.queryByTestId("first-session-ledger-strip")).toBeNull();
  const formalSteps = Array.from(screen.getByTestId("first-session-progress-rail").querySelectorAll("li"));
  expect(formalSteps.every((item) => item.getAttribute("data-step-state") !== "current")).toBe(true);

  // Staging a grant in formal_bound updates workspace guidance; operation_unknown clears the draft and locks grant actions while keeping read-only refresh open.
  const reviewClaimBtn = await screen.findByRole("button", { name: "Review claim authority" });
  await waitFor(() => expect(reviewClaimBtn).toBeEnabled());
  fireEvent.click(reviewClaimBtn);
  expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("commitment draft is staged");
  f.driver.nativeGrant.mockRejectedValueOnce(Object.assign(new Error("operation_unknown"), { code: "operation_unknown" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "I confirm this exact object, scope and action" }));
  fireEvent.click(screen.getByRole("button", { name: "Submit this player operation" }));

  await waitFor(() => {
   expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("original operation result is still unverified");
   expect(screen.getByRole("button", { name: "Read current resources and jobs" })).toBeEnabled();
  });
  expect(screen.queryByRole("button", { name: "Submit this player operation" })).toBeNull();
  expect(screen.getByRole("button", { name: "Review claim authority" })).toBeDisabled();

  // Transitioning from formal_bound -> ready on the same driver & fence clears errors/drafts and reloads full world facts.
  f.observation.world = fullWorld;
  f.setState({ ready: true, phase: "ready", fence });
  await waitFor(() => expect(anchor).toHaveAttribute("data-workspace-stage", "claim_starter"));
  expect(anchor).toHaveAttribute("data-preparation-mode", "false");
  expect(screen.getByTestId("first-session-ledger-strip")).toHaveTextContent("Current electricity: 24");
  expect(screen.getByRole("button", { name: "Review claim authority" })).toBeEnabled();
 });

 it("prioritizes no-eligible-site, empty-stock supply, expired condition check, and unknown original lockout without fake progress", async () => {
  const f = fixture({ claimed: false, built: false });
  const claimBtn = await screen.findByRole("button", { name: "Review claim authority" });
  await waitFor(() => expect(claimBtn).toBeEnabled());
  f.observation.owner.view.ordinary_starter.offers = {};
  f.observation.owner.view.ordinary_starter.eligible = false;
  f.observation.owner.view.ordinary_starter.blocker = "ordinary_starter_supply_unavailable";
  fireEvent.click(screen.getByRole("button", { name: "Read current resources and jobs" }));

  const anchor = screen.getByTestId("first-session-workspace-anchor");
  await waitFor(() => {
   expect(anchor).toHaveAttribute("data-workspace-stage", "no_eligible_site");
   const blockedSteps = Array.from(screen.getByTestId("first-session-progress-rail").querySelectorAll("li"));
   expect(blockedSteps.map((item) => item.getAttribute("data-step-state"))).toEqual([
    "upcoming",
    "upcoming",
    "upcoming",
    "upcoming",
   ]);
  });
  expect(screen.getByTestId("first-session-primary-blocker")).toHaveTextContent("No eligible site or public starter supply");

  // Built factory with empty input ledger AND empty personal ledger stays in supply_inputs (not ready_first_batch) and uses claim slot build power.
  const emptySupplyObs = structuredClone(f.observation);
  emptySupplyObs.owner.view.ordinary_starter = {
   eligible: true,
   owner_binding: "owner",
   claim: {
    agent_id: "agent", owner_binding: "owner", offer_id: "offer", slot_id: "slot", site_id: "site", factory_id: "factory",
    location_id: "location", profile_id: "ordinary-industrial-starter-v1", profile_revision: 1,
    recipe_id: "recipe.smelter.iron_ingot", materials: { iron_ore: 4 },
   },
   offers: {
    other: { offer: { offer_id: "other", materials: { iron_ore: 4 }, slots: { s2: { factory_id: "f2", site_id: "s2", construction_electricity: 99 } } }, available_slots: ["s2"], blocker: null },
    offer: { offer: { offer_id: "offer", materials: { iron_ore: 4 }, slots: { slot: { factory_id: "factory", site_id: "site", construction_electricity: 12 } } }, available_slots: [], blocker: null },
   },
  };
  emptySupplyObs.world.view.state.material_ledgers = { "agent:agent": {}, "site:site": {} };
  emptySupplyObs.world.view.state.factories = {
   factory: { factory_id: "factory", site_id: "site", builder_agent_id: "agent", site_location_id: "location", input_ledger: "site:site" },
  };
  const emptySupplyFacts = firstSessionFacts(emptySupplyObs, "agent");
  const emptySupplyWs = firstSessionWorkspaceState({
   facts: emptySupplyFacts,
   state: { ready: true, phase: "ready", fence },
   offerId: "other",
   slotId: "s2",
  });
  expect(emptySupplyWs.anchor.stage).toBe("supply_inputs");
  expect(emptySupplyWs.anchor.requiredBuildPower).toBe(12);
  expect(emptySupplyWs.blockerKind).toBe("factory_inputs_empty");

  // Unknown original outranks open/expired condition check, which outranks supply gap.
  const builtFacts = firstSessionFacts({
   ...emptySupplyObs,
   openPreviews: [{ permitId: "p1", contextOperationId: "preview:p1", context: { valid_until_tick: 2 }, hasOriginal: false }],
   owner: { ...emptySupplyObs.owner, logical_tick: 10 },
  }, "agent");
  const expiredWs = firstSessionWorkspaceState({ facts: builtFacts, state: { ready: true, phase: "ready", fence } });
  expect(expiredWs.blockerKind).toBe("condition_check_expired");
  expect(expiredWs.nextKind).toBe("end_condition_check");

  const unknownWs = firstSessionWorkspaceState({
   facts: builtFacts,
   state: { ready: true, phase: "paused", submissionState: "unknown", fence },
  });
  expect(unknownWs.blockerKind).toBe("unknown_or_pending_original");
  expect(unknownWs.nextKind).toBe("lookup_original_readonly");
 });

 it("locks ready-mode quote and mutation buttons while an original is unknown, then unlocks once recovery reconciles it", async () => {
  const f = fixture();
  const quoteBtn = await screen.findByRole("button", { name: "Review one-batch authority and full quote" });
  await waitFor(() => expect(quoteBtn).toBeEnabled());
  f.observation.actionOriginals = [
   { operationId: "direct:op-1:action", mode: "direct", selection, state: "unknown", modelInvoked: false },
  ];
  f.setState({
   ready: true,
   phase: "paused",
   code: "original_result_requires_recovery",
   originalOperationId: "direct:op-1:action",
   submissionState: "unknown",
   fence,
  });
  fireEvent.click(screen.getByRole("button", { name: "Read current resources and jobs" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Read current resources and jobs" })).toBeEnabled());
  expect(quoteBtn).toBeDisabled();
  expect(screen.getByRole("button", { name: "Review material transfer" })).toBeDisabled();

  // session.recover() + session.prepare() updates the journal original to rejected and restores phase="ready"/code=null while leaving stale submissionState="unknown" on status.
  f.observation.actionOriginals[0].state = "rejected";
  f.setState({
   ready: true,
   phase: "ready",
   code: null,
   originalOperationId: "direct:op-1:action",
   submissionState: "unknown",
   fence,
  });
  fireEvent.click(screen.getByRole("button", { name: "Read current resources and jobs" }));
  await waitFor(() => expect(quoteBtn).toBeEnabled());
  expect(screen.getByText(/Request result: Rejected/)).toBeVisible();
 });

 it("orders multi-ring elastic frontier offers numerically past 128 slots and selects innermost viable ring ahead of Ring 10", async () => {
  const f = fixture({ claimed: false, built: false });
  const claimBtn = await screen.findByRole("button", { name: "Review claim authority" });
  await waitFor(() => expect(claimBtn).toBeEnabled());
  const baseOffer = structuredClone(f.observation.owner.view.ordinary_starter.offers.offer);
  const ringOffer = (id, slotId, available) => ({
   ...structuredClone(baseOffer),
   offer: {
    ...structuredClone(baseOffer.offer),
    offer_id: id,
    slots: {
     [slotId]: {
      ...structuredClone(baseOffer.offer.slots.slot),
      slot_id: slotId,
      site_id: slotId.replace("slot", "site"),
      factory_id: slotId.replace("slot", "smelter"),
     },
    },
   },
   available_slots: available ? [slotId] : [],
   blocker: available ? null : "ordinary_starter_supply_unavailable",
  });
  // Insert ring-10 before ring-5/ring-9 to ensure lexicographical key order cannot hijack inward-first selection.
  f.observation.owner.view.ordinary_starter.offers = {
   "ordinary-industrial-starter-v1": ringOffer("ordinary-industrial-starter-v1", "ordinary-starter-slot-1", false),
   "ordinary-industrial-starter-v1-ring-10": ringOffer("ordinary-industrial-starter-v1-ring-10", "ordinary-starter-slot-289", true),
   "ordinary-industrial-starter-v1-ring-5": ringOffer("ordinary-industrial-starter-v1-ring-5", "ordinary-starter-slot-129", true),
   "ordinary-industrial-starter-v1-ring-9": ringOffer("ordinary-industrial-starter-v1-ring-9", "ordinary-starter-slot-288", true),
  };
  fireEvent.click(screen.getByRole("button", { name: "Read current resources and jobs" }));

  const offerSelect = await screen.findByLabelText("Published offer");
  await waitFor(() => expect(offerSelect.value).toBe("ordinary-industrial-starter-v1-ring-5"));
  const optionValues = Array.from(offerSelect.querySelectorAll("option")).map((opt) => opt.value);
  expect(optionValues).toEqual([
   "ordinary-industrial-starter-v1",
   "ordinary-industrial-starter-v1-ring-5",
   "ordinary-industrial-starter-v1-ring-9",
   "ordinary-industrial-starter-v1-ring-10",
  ]);
  const siteSelect = screen.getByLabelText("Available site");
  expect(siteSelect.value).toBe("ordinary-starter-slot-129");
 });
});
