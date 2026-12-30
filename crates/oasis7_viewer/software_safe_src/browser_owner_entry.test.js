import { describe, expect, it, vi } from "vitest";
import { config, fixture } from "./test_support/browser_owner_entry_fixture.js";
describe("browser canonical owner entry", () => {
 function formalMap() {
  const f = fixture(), sent = [], changes = {};
  f.existing();
  const publication = { anchor: { position: 9, record_id: "ab".repeat(32), active_authority_id: "cd".repeat(32) },
   checkpoint_digest: "bc".repeat(32), authority_context: "dd".repeat(32) };
  const formal_profile = { name: "controlled_single_authority", version: 1 };
  const reply = value => new Response(JSON.stringify({ api_version: 2, ok: true, ...value }));
  let access;
  const fetchImpl = async (url, options) => {
   const body = options?.body ? JSON.parse(options.body) : null;
   if (url.endsWith("/entry-owner/control")) {
    sent.push({ body, access });
    if (body.operation.kind === "formal_goal_prepare") {
     if (changes.dropPrepare) throw new Error("lost response");
     return reply({ world_response: { owner_proof: body.operation.request, goal_ref: "fixture-goal" } });
    }
    if (body.operation.kind === "formal_goal_publish") {
     changes.publish = body.operation.request.signed_payload.payload.request;
     if (changes.dropPublish) throw new Error("lost response");
     return reply({ world_response: { formal_profile, outcome: { status: "received", durability: "volatile" } } });
    }
    if (body.operation.kind === "formal_task_create") {
     if (changes.lost) throw new Error("lost reply");
     return reply({ world_response: { formal_profile, outcome: { status: "received", durability: "volatile" } } });
    }
    if (changes.rejected) return reply({ world_response: { formal_profile, outcome: { status: "rejected" } } });
    if (!changes.terminal) return new Response(JSON.stringify({ ok: false, error: "participant_unavailable" }), { status: 503 });
    return reply({ world_response: { formal_profile, outcome: { status: "committed", receipt: { original: "game_task_create" } } } });
   }
   const result = await (await f.fetchImpl(url, options)).json();
   if (url.endsWith("/entry/discovery")) Object.assign(result.phase_capabilities,
    { formal_owner_view: true, formal_participant_lookup: true, formal_owner_lookup: true, formal_task_create: !changes.closed, formal_goal_publish: changes.goals === true,
     formal_owner_industry: changes.setup, formal_delegation: changes.setup, formal_executor_bind: changes.bind, formal_native_delegation: changes.setup });
   if (url.endsWith("/participant/authorize")) Object.assign(result,
    { participant_formal_anchor: publication.anchor, owner_lookup_publication: publication });
   if (url.endsWith("/participant/owner-view")) {
    access = body;
    if (changes.emptyGoal) {
     Object.assign(result.world_response.view.game_task_control, {
      task_status: "suspended", executor_epoch: "0", latest_goal_revision: "0", active_goal_revision: "0", active_goal_reference: null,
     });
     if (changes.published) Object.assign(result.world_response.view.game_task_control, {
      latest_goal_revision: "1", active_goal_revision: "1", active_goal_reference: { goal_ref: "fixture-goal",
       publish_operation_id: changes.publishedId ?? changes.publish?.client_operation_id },
     });
    }
    if (!changes.visible) result.world_response.view.game_task_control = null;
    else result.world_response.view.game_task_control.created_operation_id = changes.createdBy ?? sent[0]?.body.operation.request.signed_payload.payload.request.client_operation_id;
   }
   return reply(result);
  };
  return { f, changes, sent, open: (options = {}) => f.create({ fetchImpl, ...options }),
   row: () => [...f.records.values()].find(r => r.taskRaw) };
 }
 function formalGoal() {
  const map = formalMap();
  Object.assign(map.changes, { visible: true, emptyGoal: true, goals: true, createdBy: "task" });
  const build = map.f.codec.build;
  map.f.codec.build = (kind, input) => kind === "goal_publish"
   ? JSON.stringify({ ...JSON.parse(build(kind, input)), goal_ref: "fixture-goal", goal_revision: "1" })
   : build(kind, input);
  return map;
 }
 it("keeps text private and reconciles only the same published goal after a lost reply and rollback", async () => {
  const { changes, open, sent } = formalGoal();
  changes.dropPublish = true;
  const approved = await open().inspect();
  expect(approved.state).toBe("formal_goal_offer");
  const goal = "Private ore target";
  await expect(open().publishFirstGoal({ approved, goal })).rejects.toMatchObject({ code: "owner_consent_required" });
  await expect(open().publishFirstGoal({ approved, goal: "矿".repeat(1400), consent: true })).rejects.toMatchObject({ code: "owner_goal_invalid" });
  expect(sent).toHaveLength(0);
  expect(await open().publishFirstGoal({ approved, goal, consent: true })).toMatchObject({ state: "pending" });
  expect(sent[0].body.operation.kind).toBe("formal_goal_prepare");
  expect(sent[0].body.operation.request.request.content.goal_text).toBe(goal);
  expect(sent[1].body.operation.kind).toBe("formal_goal_publish");
  changes.goals = false; changes.closed = true; changes.terminal = true;
  expect((await open().inspect()).state).toBe("pending");
  changes.published = true;
  expect((await open().inspect()).state).toBe("formal_goal_published");
  changes.setup = true;
  expect((await open().inspect()).state).toBe("formal_goal_published");
  changes.bind = true;
  expect((await open().inspect()).state).toBe("formal_executor_setup");
  expect(sent.slice(2).length).toBeGreaterThan(0);
  for (const {body} of sent.slice(2)) {
   expect(body.operation.kind).toBe("formal_lookup");
   expect(body.operation.request.lookup.original).toEqual(sent[1].body.operation.request.signed_payload);
  }
  expect(JSON.stringify(sent.slice(1))).not.toContain(goal);
  changes.publishedId = "unrelated";
  await expect(open().inspect()).rejects.toMatchObject({ code: "owner_original_conflict" });
 });
 it("requires renewed consent for private preparation and never replaces a rejected publication", async () => {
  const { changes, sent, open } = formalGoal();
  changes.dropPrepare = true;
  const approved = await open().inspect(), goal = "Retained order";
  await expect(open().publishFirstGoal({ approved, goal, consent: true })).rejects.toBeDefined();
  const resumed = await open().inspect();
  expect(resumed.goal).toBe(goal);
  expect(sent).toHaveLength(1);
  await expect(open().publishFirstGoal({ approved: resumed, goal: "changed", consent: true })).rejects.toMatchObject({ code: "owner_original_scope_changed" });
  changes.dropPrepare = false; changes.rejected = true;
  expect((await open().publishFirstGoal({ approved: resumed, goal, consent: true })).state).toBe("formal_goal_rejected");
  expect(sent[1].body.operation).toEqual(sent[0].body.operation);
  expect((await open().inspect()).state).toBe("formal_goal_rejected");
  expect(sent.map(x => x.body.operation.kind)).toEqual(["formal_goal_prepare","formal_goal_prepare","formal_goal_publish","formal_lookup"]);
 });
 it("does not send a retained formal goal when publication closes", async () => {
  const { changes, sent, open, f } = formalGoal();
  const storage = { ...f.storage, update: (key, mutate) => f.storage.update(key, record => {
   const next = mutate(record);
   if (next?.publishRawSendState === "may_have_sent") throw new Error("disk unavailable");
   return next;
  }) };
  const approved = await open().inspect(), goal = "Original";
  const held = await open({ storage }).publishFirstGoal({ approved, goal, consent: true });
  expect(held).toMatchObject({ state: "unsent", continuation: "publishRaw", formalGoal: true });
  changes.goals = false;
  expect((await open().publishFirstGoal({ approved: held, goal, consent: true })).state).toBe("formal_goal_held");
  expect(sent).toHaveLength(1);
  changes.goals = true;
  const row = [...f.records.values()].find(r => r.publishRaw);
  const raw = row.publishRaw, wrong = JSON.parse(raw);
  wrong.signed_payload.payload.request.goal_ref = "other";
  row.publishRaw = JSON.stringify(wrong);
  await expect(open().publishFirstGoal({ approved: held, goal, consent: true })).rejects.toMatchObject({ code: "owner_original_conflict" });
  expect(sent).toHaveLength(1);
  row.publishRaw = raw;
  await open().publishFirstGoal({ approved: held, goal, consent: true });
  expect(sent.filter(x => x.body.operation.kind === "formal_goal_publish")).toHaveLength(1);
 });
 it("refuses owner drift, goal capability removal and an already assigned goal", async () => {
  const { f, changes, sent, open } = formalGoal();
  const approved = await open().inspect(), cmd = { approved, goal: "Goal", consent: true };
  f.changeOwnerEpoch();
  await expect(open().publishFirstGoal(cmd)).rejects.toMatchObject({ code: "owner_original_scope_changed" });
  changes.goals = false;
  expect((await open().publishFirstGoal(cmd)).state).toBe("formal_task_readonly");
  changes.goals = true; changes.emptyGoal = false;
  expect((await open().publishFirstGoal(cmd)).state).toBe("formal_task_readonly");
  expect(sent).toHaveLength(0);
 });
 it.each([true, false])("submits only a confirmed formal task and reconciles the exact original across reloads (lost: %s)", async lost => {
  const { changes, sent, open, row } = formalMap();
  changes.lost = lost;
  const entry = open();
  const approved = await entry.inspect();
  expect(approved).toMatchObject({ state: "formal_task_offer", agentId: "canonical-agent" });
  await expect(entry.createTask({ approved })).rejects.toMatchObject({ code: "owner_consent_required" });
  expect(await entry.prepare({ goal: "Do not publish", consent: true })).toMatchObject({ state: "formal_task_offer" });
  expect(sent).toEqual([]);
  expect(await entry.createTask({ approved, consent: true })).toMatchObject({ state: "pending", formalTask: true });
  const original = row().taskRaw;
  expect(sent[0].body.access).toEqual(sent[0].access);
  expect(sent[0].body.operation.request).toEqual(JSON.parse(original));
  expect(JSON.parse(original).signed_payload.kind).toBe("game_task_create");
  expect(row().taskRawSendState).toBe("may_have_sent");
  changes.closed = lost; // A rollback must retain read-only recovery of the lost reply.
  changes.visible = true;
  expect(await open().inspect()).toMatchObject({ state: "pending" });
  changes.terminal = true;
  changes.visible = false;
  expect(await open().inspect()).toMatchObject({ state: "pending" });
  changes.visible = true;
  expect(await open().inspect()).toMatchObject({ state: "formal_task_readonly", taskId: "canonical-task" });
  expect(await open().createTask({ approved, consent: true })).toMatchObject({ state: "formal_task_readonly" });
  expect(sent.map(c => c.body.operation.kind)).toEqual(["formal_task_create", "formal_lookup", "formal_lookup", "formal_lookup"]);
  for (const { body, access } of sent.slice(1)) {
   expect(body.access).toEqual(access);
   expect(body.operation.request.lookup.original).toEqual(JSON.parse(original).signed_payload);
  }
  expect(row().taskRaw).toBe(original);
  expect(row().taskRawFormalLookup).toBeTruthy();
  expect(row().goalPrepareRaw).toBeUndefined();
  changes.createdBy = "another-task";
  await expect(open().inspect()).rejects.toMatchObject({ code: "owner_original_conflict" });
 });
 it("retains a formal rejection without reopening task creation", async () => {
  const { changes, open, sent } = formalMap();
  const approved = await open().inspect();
  changes.rejected = true;
  expect(await open().createTask({ approved, consent: true })).toMatchObject({ state: "formal_task_rejected" });
  expect(await open().inspect()).toMatchObject({ state: "formal_task_rejected" });
  expect(sent.map(c => c.body.operation.kind)).toEqual(["formal_task_create", "formal_lookup"]);
 });
 it("does not replace the approved owner scope or downgrade to ordinary control", async () => {
  const { f, changes, sent, open, row } = formalMap();
  const approved = await open().inspect();
  f.changeOwnerEpoch();
  await expect(open().createTask({ approved, consent: true })).rejects.toMatchObject({ code: "owner_original_scope_changed" });
  changes.closed = true;
  await expect(open().createTask({ approved, consent: true })).rejects.toMatchObject({ code: "game_protocol_unavailable" });
  expect(sent).toEqual([]);
  expect(row()).toBeUndefined();
 });
 it("continues only the retained unsent formal task under fresh explicit approval", async () => {
  const { f, changes, sent, open, row } = formalMap();
  const storage = { ...f.storage, update: (key, mutate) => f.storage.update(key, record => {
   const next = mutate(record);
   if (next?.taskRawSendState === "may_have_sent") throw new Error("disk unavailable");
   return next;
  }) };
  const approved = await open().inspect();
  expect(await open({ storage }).createTask({ approved, consent: true })).toMatchObject({ state: "unsent", formalTask: true });
  const original = row().taskRaw;
  const retained = await open().inspect();
  changes.closed = true;
  const held = await open().inspect();
  expect(held).toMatchObject({ state: "formal_task_held", formalTask: true });
  expect(held.continuation).toBeUndefined();
  expect(await open().createTask({ approved: retained, consent: true })).toEqual(held);
  expect(await open().continueOriginal({ consent: true })).toEqual(held);
  expect(row().taskRawSendState).toBe("not_sent");
  expect(row().taskRaw).toBe(original);
  expect(sent).toEqual([]);
  changes.closed = false;
  expect(await open().continueOriginal({ goal: "No", consent: true })).toMatchObject({ state: "unsent" });
  expect(sent).toEqual([]);
  expect(await open().createTask({ approved: retained, consent: true })).toMatchObject({ state: "pending" });
  expect(sent.map(c => c.body.operation.kind)).toEqual(["formal_task_create", "formal_lookup"]);
  expect(sent[0].body.operation.request).toEqual(JSON.parse(original));
 });

 it("keeps the saved task unsent if rollout closes between signing and dispatch", async () => {
  const { changes, f, sent, open, row } = formalMap();
  const approved = await open().inspect();
  const storage = { ...f.storage, update: (key, mutate) => f.storage.update(key, record => {
   const next = mutate(record);
   if (next?.formalTask) changes.closed = true;
   return next;
  }) };
  expect(await open({ storage }).createTask({ approved, consent: true })).toMatchObject({ state: "formal_task_held" });
  expect(row().taskRawSendState).toBe("not_sent");
  expect(sent).toEqual([]);
 });
 async function retainedFormal(slot) {
  const f = fixture(), sent = [];
  const kind = slot === "taskRaw" ? "game_task_create" : "game_goal_publish";
  f.setOwnerUnknown(kind);
  expect(await f.create().prepare({ consent: true, goal: "Build" })).toMatchObject({ state: "pending" });
  const row = () => [...f.records.values()].find(r => r[slot]);
  const original = row()[slot];
  const publication = { anchor: { position: 9, record_id: "ab".repeat(32), active_authority_id: "cd".repeat(32) },
   checkpoint_digest: "bc".repeat(32), authority_context: "dd".repeat(32) };
  const profile = { name: "controlled_single_authority", version: 1 };
  const reply = value => new Response(JSON.stringify({ api_version: 2, ok: true, ...value }));
  const changes = {};
  let access;
  const fetchImpl = async (url, options) => {
   const body = options?.body ? JSON.parse(options.body) : null;
   if (url.endsWith("/participant/binding")) return reply({ phase: "participant_binding", account_id: "account",
    world: config.world, identity_namespace: config.identity, state: { status: "bound", agent_id: "canonical-agent" },
    participant_formal_publication: publication });
   if (url.endsWith("/entry-owner/control")) {
    sent.push({ body, access });
    return reply({ bound: body.operation.request, world_response: { formal_profile: profile,
     outcome: { status: "committed", receipt: { original: kind } }, ...changes.result } });
   }
   const result = await (await f.fetchImpl(url, options)).json();
   if (url.endsWith("/entry/discovery")) Object.assign(result.phase_capabilities,
    { formal_owner_view: true, formal_participant_lookup: true, formal_owner_lookup: true });
   if (url.endsWith("/participant/lookup")) result.world_response.formal_profile = profile;
   if (url.endsWith("/participant/authorize")) Object.assign(result,
    { participant_formal_anchor: publication.anchor, owner_lookup_publication: changes.publication ?? publication });
   if (url.endsWith("/participant/owner-view")) access = body;
   return reply(result);
  };
  const codec = { ...f.codec, verifyGatewayResponse: (domain, request, raw, key) => {
   const expected = JSON.parse(raw).bound;
   if (expected && (domain !== "/v1/world/formal-owner-lookup" || JSON.stringify(expected) !== request || changes.tamper)) throw new Error();
   return f.codec.verifyGatewayResponse(domain, request, raw, key);
  } };
  return { f, changes, row, original, publication, sent, open: () => f.create({ fetchImpl, codec }) };
 }
 it.each(["taskRaw", "publishRaw"])("reconciles %s with the active formal proof without resubmitting", async slot => {
  const { f, row, original, publication, sent, open } = await retainedFormal(slot);
  const writes = () => f.calls.filter(call => call.body?.operation?.kind === "submit").length;
  const initial = writes();
  await expect(open().inspect()).rejects.toMatchObject({ code: "game_protocol_unavailable" });
  expect(sent).toHaveLength(1);
  const { body, access } = sent[0];
  expect(body.access).toEqual(access);
  expect(body.operation.kind).toBe("formal_lookup");
  expect(body.operation.request.read.request).toEqual(access.read.request);
  expect(body.operation.request.publication).toEqual(publication);
  expect(body.operation.request.lookup.original).toEqual(JSON.parse(original).signed_payload);
  expect(row()[slot]).toBe(original);
  expect(row()[`${slot}Observation`]).toMatchObject({ disposition: "committed", verified: true });
  expect(JSON.parse(row()[`${slot}FormalLookup`])).toEqual(body.operation.request);
  await expect(open().inspect()).rejects.toMatchObject({ code: "game_protocol_unavailable" });
  expect(sent).toHaveLength(1);
  expect(writes()).toBe(initial);
  const forged = structuredClone(body.operation.request);
  forged.lookup.original.kind = "game_starter_claim";
  row()[`${slot}FormalLookup`] = JSON.stringify(forged);
  await expect(open().inspect()).rejects.toMatchObject({ code: "owner_original_conflict" });
 });
 it("keeps mismatched, ordinary and nonterminal responses pending and never rewrites the original", async () => {
  const { row, original, open, changes, publication, sent } = await retainedFormal("taskRaw");
  changes.publication = { ...publication, anchor: { ...publication.anchor, position: 8 } };
  await expect(open().inspect()).rejects.toMatchObject({ code: "participant_discovery_mismatch" });
  expect(sent).toHaveLength(0);
  delete changes.publication;
  for (const result of [{ formal_profile: null }, { outcome: { status: "unknown" } }, { execution_evidence_scope: "unverified" }, {}]) {
   changes.result = result;
   changes.tamper = !Object.keys(result).length;
   expect(await open().inspect()).toMatchObject({ state: "pending", code: "owner_response_unknown" });
   expect(row().taskRaw).toBe(original);
   expect(row().taskRawTerminalReply).toBeUndefined();
   expect(row().taskRawFormalLookup).toBeUndefined();
  }
  changes.tamper = false;
  changes.result = { outcome: { status: "rejected" } };
  await expect(open().inspect()).rejects.toMatchObject({ code: "owner_operation_rejected" });
  expect(row().taskRawObservation.disposition).toBe("rejected");
 });

 it("uses the latest verified Owner read unchanged for every command and original lookup", async () => {
  const f = fixture();
  let n = 0;
  const owner = f.create({ cryptoImpl: { getRandomValues: bytes => bytes.fill(++n) } });
  expect(await owner.prepare({ goal: "Build", consent: true })).toMatchObject({ state: "ready" });
  let lastRead;
  const operations = [];
  for (const call of f.calls) {
   if (call.path === "/participant/owner-view") lastRead = call.body;
   if (call.path === "/entry-owner/control") {
    expect(call.body.access).toEqual(lastRead);
    operations.push(call.body.operation.kind);
   }
  }
  expect(operations).toEqual(["submit", "lookup", "prepare_goal", "submit", "lookup"]);
 });
 it.each([true, false])("does not treat a formal read as write access or registration consent (bound: %s)", async bound => {
  const f = fixture(); if (bound) f.existing();
  const anchor = { position: 15, record_id: "ab".repeat(32), active_authority_id: "cd".repeat(32) };
  const fetchImpl = async (url, options) => {
   const reply = await f.fetchImpl(url, options);
   const payload = await reply.json();
   if (url.endsWith("/entry/discovery")) Object.assign(payload.phase_capabilities,
    { formal_owner_view: true, formal_participant_lookup: true, owner_control: true });
   if (url.endsWith("/participant/authorize")) payload.participant_formal_anchor = anchor;
   return new Response(JSON.stringify(payload));
  };
  const owner = f.create({ fetchImpl });
  await expect(owner.prepare({ goal: "Wait", consent: true })).rejects.toMatchObject({ code: bound ? "game_protocol_unavailable" : "participant_binding_required" });
  const reads = f.calls.filter(call => call.path === "/participant/owner-view");
  expect(reads.length).toBeGreaterThan(0);
  for (const read of reads) expect(read.body.read.request.formal_anchor).toEqual(anchor);
  expect(f.calls.some(call => ["/entry-owner/control", "/participant/submit"].includes(call.path))).toBe(false);
  expect([...f.records.values()].some(row => row.taskRaw || row.goalPrepareRaw)).toBe(false);
 });
 it.each([["taskRaw", "game_task_create"], ["publishRaw", "game_goal_publish"]])("keeps %s reliably unsent until explicit same-original continuation", async (slot, kind) => {
  const f = fixture(); f.setOwnerUnknown(kind);
  let failDispatch = true;
  const storage = { ...f.storage, update: (key, mutate) => f.storage.update(key, (record) => {
   const next = mutate(record);
   if (failDispatch && next?.[`${slot}Phase`] === "dispatch_may_have_started") throw new Error("fixture disk failure");
   return next;
  }) };
  expect(await f.create({ storage }).prepare({ goal: "Original", consent: true })).toMatchObject({ state: "unsent" });
  const record = [...f.records.values()].find((r) => r[slot]);
  const original = record[slot];
  expect(record[`${slot}Phase`]).toBe("prepared_unsent");
  const submits = () => f.calls.filter((c) => c.body?.operation?.kind === "submit" && c.body.operation.request.signed_payload.kind === kind);
  expect(submits()).toHaveLength(0);
  expect(await f.create().inspect()).toMatchObject({ state: "unsent", operation: { deliveryPhase: "prepared_unsent", disposition: "unknown", nextAction: "query_original" } });
  expect(await f.create().prepare({ goal: "Replacement", consent: true })).toMatchObject({ state: "unsent" });
  expect(submits()).toHaveLength(0);
  failDispatch = false; f.setOwnerUnknown(null);
  const result = await f.create().continueOriginal({ consent: true });
  expect(result.state).toBe(slot === "taskRaw" ? "needs_goal" : "ready");
  expect(submits()).toHaveLength(1);
  expect(submits()[0].rawBody).toContain(`"request":${original}`);
  expect([...f.records.values()].find((r) => r[slot])[slot]).toBe(original);
  expect([...f.records.values()].find((r) => r[slot])[`${slot}Phase`]).toBe("dispatch_may_have_started");
 });
 it("does not infer unsent from a legacy record or resend a terminal original even with a prepared marker", async () => {
  const f = fixture(); f.setOwnerUnknown("game_task_create");
  await f.create().prepare({ goal: "Original", consent: true });
  const record = [...f.records.values()].find((r) => r.taskRaw); delete record.taskRawPhase;
  const before = f.calls.filter((c) => c.body?.operation?.kind === "submit").length;
  expect(await f.create().continueOriginal({ consent: true })).toMatchObject({ state: "pending", code: "owner_operation_pending" });
  expect(f.calls.filter((c) => c.body?.operation?.kind === "submit")).toHaveLength(before);
  f.setOwnerUnknown(null); await f.create().inspect();
  record.taskRawPhase = "prepared_unsent"; delete record.taskRawReceipt;
  await f.create().continueOriginal({ consent: true });
  expect(f.calls.filter((c) => c.body?.operation?.kind === "submit")).toHaveLength(before);
 });
 it("retains a verified terminal when another tab's older lookup completes later", async () => {
  const f = fixture(); f.setOwnerUnknown("game_task_create");
  await f.create().prepare({ goal: "Original", consent: true });
  let release;
  const fetchImpl = async (url, options) => {
   const body = options?.body && JSON.parse(options.body);
   if (body?.operation?.kind === "lookup" && !release) {
    const old = await f.fetchImpl(url, options);
    return new Promise((resolve) => { release = () => resolve(old); });
   }
   return f.fetchImpl(url, options);
  };
  const slow = f.create({ fetchImpl }).inspect();
  await vi.waitFor(() => expect(release).toBeTypeOf("function"));
  f.setOwnerUnknown(null);
  expect(await f.create().inspect()).toMatchObject({ state: "needs_goal" });
  release();
  expect(await slow).toMatchObject({ state: "needs_goal" });
  const record = [...f.records.values()].find((r) => r.taskRaw);
  expect(record.taskRawObservation).toMatchObject({ disposition: "committed", verified: true, nextAction: "read_terminal" });
  const before = f.calls.filter((c) => c.body?.operation?.kind === "submit").length;
  record.taskRawPhase = "prepared_unsent"; delete record.taskRawReceipt;
  await f.create().continueOriginal({ consent: true });
  expect(f.calls.filter((c) => c.body?.operation?.kind === "submit")).toHaveLength(before);
 });
 it("does not dispatch after Stop claims the marker, and does not roll the marker back", async () => {
  const f = fixture(); const abort = new AbortController();
  const storage = { ...f.storage, update: (key, mutate) => f.storage.update(key, (record) => {
   const next = mutate(record); if (next?.taskRawPhase === "dispatch_may_have_started") abort.abort(); return next;
  }) };
  await expect(f.create({ storage, signal: abort.signal }).prepare({ goal: "Goal", consent: true })).rejects.toMatchObject({ code: "participant_stopped" });
  expect([...f.records.values()].find((r) => r.taskRaw).taskRawPhase).toBe("dispatch_may_have_started");
  expect(f.calls.filter((c) => c.body?.operation?.kind === "submit")).toHaveLength(0);
 });
 it("blocks a retained first send when the current task scope changed", async () => {
  const f = fixture(); f.setOwnerUnknown("game_task_create");
  const storage = { ...f.storage, update: (key, mutate) => f.storage.update(key, (record) => {
   const next = mutate(record); if (next?.taskRawPhase === "dispatch_may_have_started") throw new Error("pre-send persistence failure"); return next;
  }) };
  await f.create({ storage }).prepare({ goal: "Goal", consent: true });
  f.existing();
  await expect(f.create().continueOriginal({ consent: true })).rejects.toMatchObject({ code: "owner_original_scope_changed" });
  expect(f.calls.filter((c) => c.body?.operation?.kind === "submit")).toHaveLength(0);
  expect([...f.records.values()].find((r) => r.taskRaw).taskRawPhase).toBe("prepared_unsent");
 });
 it("allows only one continued dispatch across two adapters with the same durable original", async () => {
  const f = fixture(); f.setOwnerUnknown("game_task_create");
  const storage = { ...f.storage, update: (key, mutate) => f.storage.update(key, (record) => {
   const next = mutate(record); if (next?.taskRawPhase === "dispatch_may_have_started") throw new Error("pre-send persistence failure"); return next;
  }) };
  await f.create({ storage }).prepare({ goal: "Goal", consent: true });
  const original = [...f.records.values()].find((r) => r.taskRaw).taskRaw;
  await Promise.allSettled([f.create().continueOriginal({ consent: true }), f.create().continueOriginal({ consent: true })]);
  const submits = f.calls.filter((c) => c.body?.operation?.kind === "submit");
  expect(submits).toHaveLength(1); expect(submits[0].rawBody).toContain(`"request":${original}`);
 });
 it("replays private preparation by its exact proof as a distinct existing operation policy", async () => {
  const f = fixture(); let dropped = false;
  const fetchImpl = async (url, options) => {
   const body = options?.body && JSON.parse(options.body);
   const response = await f.fetchImpl(url, options);
   if (!dropped && body?.operation?.kind === "prepare_goal") { dropped = true; throw new Error("lost private preparation response"); }
   return response;
  };
  expect(await f.create({ fetchImpl }).prepare({ goal: "Original goal", consent: true })).toMatchObject({ state: "pending" });
  const record = [...f.records.values()].find((r) => r.goalPrepareRaw), original = record.goalPrepareRaw;
  delete record.goalPrepareRawPhase; // Old private prepare records already permit exact-proof replay.
  expect(await f.create().prepare({ goal: "Original goal", consent: true })).toMatchObject({ state: "ready" });
  const preparations = f.calls.filter((c) => c.body?.operation?.kind === "prepare_goal");
  expect(preparations).toHaveLength(2);
  expect(preparations.every((c) => c.rawBody.includes(`"request":${original}`))).toBe(true);
 });
 it("prepares a fresh account, real Task and goal before any model/executor action", async () => {
  const f = fixture(), entry = f.create();
  expect(await entry.inspect()).toMatchObject({ state: "needs_participant" });
  expect(f.calls.some((call) => call.path.endsWith("submit"))).toBe(false);
  expect(await entry.prepare({ goal: "Build a workshop", consent: true })).toMatchObject({ state: "ready", agentId: "canonical-agent", taskId: "canonical-task" });
  const mutations = f.calls.filter((call) => call.body?.operation?.kind === "submit").map((call) => call.body.operation.request.signed_payload.kind);
  expect(mutations).toEqual(["game_task_create", "game_goal_publish"]);
  expect(f.calls.some((call) => call.path === "/entry-executor/control")).toBe(false);
  expect([...f.records.values()].find((record) => record.taskRaw).goalPrepareRaw).toContain("Build a workshop");
 });
 it("keeps unknown registration immutable and recovers read-only before further effects", async () => {
  const f = fixture(); f.setUnknown(true);
  expect(await f.create().prepare({ goal: "Goal", consent: true })).toMatchObject({ state: "pending" });
  const submitted = f.calls.filter((call) => call.path === "/participant/submit"); expect(submitted).toHaveLength(1);
  expect(await f.create().inspect()).toMatchObject({ state: "pending" });
  expect(await f.create().prepare({ goal: "Other goal", consent: true })).toMatchObject({ state: "pending" });
  expect(f.calls.filter((call) => call.path === "/participant/submit")).toHaveLength(1);
  f.setUnknown(false);
  expect(await f.create().inspect()).toMatchObject({ state: "needs_task", agentId: "canonical-agent" });
 });
 it.each(["game_task_create", "game_goal_publish"])("looks up an unknown %s original without creating a replacement", async (kind) => {
  const f = fixture(); f.setOwnerUnknown(kind);
  expect(await f.create().prepare({ goal: "Original goal", consent: true })).toMatchObject({ state: "pending" });
  const before = f.calls.filter((call) => call.body?.operation?.kind === "submit").length;
  const original = [...f.records.values()].find((record) => record.taskRaw);
  const expectedRaw = kind === "game_task_create" ? original.taskRaw : original.publishRaw;
  expect(await f.create().inspect()).toMatchObject({ state: "pending" });
  expect(await f.create().prepare({ goal: "Replacement goal", consent: true })).toMatchObject({ state: "pending" });
  expect(f.calls.filter((call) => call.body?.operation?.kind === "submit")).toHaveLength(before);
  expect([...f.records.values()].find((record) => record.taskRaw)[kind === "game_task_create" ? "taskRaw" : "publishRaw"]).toBe(expectedRaw);
  f.setOwnerUnknown(null);
  expect((await f.create().inspect()).state).toBe(kind === "game_task_create" ? "needs_goal" : "ready");
 });
 it("reuses an existing canonical Agent and active goal without rewriting it", async () => {
  const f = fixture(); f.existing();
  expect(await f.create().prepare({ goal: "Do not replace existing", consent: true })).toMatchObject({ state: "ready", agentId: "canonical-agent" });
  expect(f.calls.some((call) => call.path === "/participant/submit" || call.body?.operation?.kind === "submit")).toBe(false);
 });
 it("fails closed on a different existing owner and never creates an alternative Agent", async () => {
  const f = fixture(); f.mismatch();
  await expect(f.create().prepare({ goal: "Goal", consent: true })).rejects.toMatchObject({ code: "participant_registration_rejected" });
  await expect(f.create().prepare({ goal: "Goal", consent: true })).rejects.toMatchObject({ code: "participant_registration_rejected" });
  expect(f.calls.filter((call) => call.path === "/participant/submit")).toHaveLength(1);
  expect(f.calls.some((call) => call.body?.operation?.kind === "submit")).toBe(false);
 });
 it("aborts a real entry session gate before any authorization or world POST", async () => {
  const f = fixture(), abort = new AbortController(); let release;
  const fetchImpl = vi.fn((url, options) => url.endsWith("/session") ? new Promise((resolve) => { release = resolve; }) : f.fetchImpl(url, options));
  const entry = f.create({ signal: abort.signal, fetchImpl });
  const assertion = expect(entry.prepare({ goal: "Goal", consent: true })).rejects.toMatchObject({ code: "participant_stopped" });
  await vi.waitFor(() => expect(release).toBeTypeOf("function"));
  abort.abort(); await assertion;
  release(new Response(JSON.stringify({ api_version: 2, ok: true, account: { account_id: "account" }, authentication: { state: "authenticated" }, csrf_token: "aa".repeat(32) })));
  await Promise.resolve(); await Promise.resolve();
  expect(fetchImpl.mock.calls.some(([, options]) => options.method === "POST")).toBe(false);
  expect(f.calls.some((call) => call.path === "/participant/submit" || call.path === "/entry-owner/control")).toBe(false);
 });
 it("requires explicit consent and ignores a disposed entry", async () => {
  const f = fixture(), entry = f.create();
  await expect(entry.prepare({ goal: "Goal" })).rejects.toMatchObject({ code: "owner_consent_required" });
  entry.dispose(); await expect(entry.inspect()).rejects.toMatchObject({ code: "participant_stopped" });
  expect(f.calls).toHaveLength(0);
 });
});

describe("owner diagnostics preserve originals", () => {
 it("reports a fixed Task build stage without reflecting codec exceptions", async () => {
  const f = fixture(); const canary = "PRIVATE_GOAL_KEY_SIGNATURE";
  const codec = { ...f.codec, build: (kind, input) => { if (kind === "task_create") throw new Error(canary); return f.codec.build(kind, input); } };
  const error = await f.create({ codec }).prepare({ goal: "Goal", consent: true }).catch((value) => value);
  expect(error).toMatchObject({ code: "owner_proof_invalid", diagnostic: { stage: "owner_task_build", category: "proof" } });
  expect(JSON.stringify(error)).not.toContain(canary);
  expect(f.calls.some((call) => call.path === "/entry-owner/control")).toBe(false);
 });
 it("retains the Task original and lookup stage when response verification fails", async () => {
  const f = fixture(); f.setOwnerUnknown("game_task_create");
  await f.create().prepare({ goal: "Goal", consent: true });
  const original = [...f.records.values()].find((record) => record.taskRaw).taskRaw;
  const codec = { ...f.codec, verifyGatewayResponse: (domain, request, raw, key) => {
    if (domain === "/v1/world/lookup" && JSON.parse(request).original?.kind === "game_task_create") throw new Error("PRIVATE_REPLY_SIGNATURE");
    return f.codec.verifyGatewayResponse(domain, request, raw, key);
  } };
  const status = await f.create({ codec }).inspect();
  expect(status).toMatchObject({ state: "pending", code: "owner_response_unknown", diagnostic: { stage: "owner_task_lookup", category: "unknown" } });
  expect(JSON.stringify(status.diagnostic)).not.toContain("PRIVATE_REPLY_SIGNATURE");
  expect([...f.records.values()].find((record) => record.taskRaw).taskRaw).toBe(original);
  expect(f.calls.filter((call) => call.path === "/entry-owner/control" && call.body.operation.kind === "submit")).toHaveLength(1);
 });
 it.each(["unknown", "history_unavailable", "pending"])("preserves verified %s and never resubmits the Task", async (outcome) => {
  const f = fixture(); f.setOwnerOutcome(outcome);
  const result = await f.create().prepare({ goal: "Goal", consent: true });
  expect(result).toMatchObject({ state: "pending", diagnostic: { stage: "owner_task_lookup", outcome, category: outcome } });
  await f.create().inspect();
  expect(f.calls.filter((call) => call.path === "/entry-owner/control" && call.body.operation.kind === "submit")).toHaveLength(1);
 });
 it.each([["rejected", "owner_operation_rejected"], ["expired", "owner_operation_expired"]])("keeps terminal %s distinct", async (outcome, code) => {
  const f = fixture(); f.setOwnerOutcome(outcome);
  await expect(f.create().prepare({ goal: "Goal", consent: true })).rejects.toMatchObject({ code, diagnostic: { stage: "owner_task_lookup", category: outcome } });
 });
});

it.each(["changeOwnerEpoch", "changeTaskFence"])("checks the signed player and refuses %s before delegation", async change => {
 const f = fixture(); f.existing();
 const entry = f.create();
 const ready = await entry.prepare({ goal: "Existing", consent: true });
 await expect(entry.verifyFirstDelegation(ready)).resolves.toBe("player");
 f[change]();
 await expect(entry.verifyFirstDelegation(ready)).rejects.toMatchObject({ code: "owner_original_scope_changed" });
 expect(f.calls.some(call => call.body?.operation?.kind === "submit")).toBe(false);
});

it("reuses verified participant, task and goal terminal replies on inspect() even when historical lookup returns HTTP 202 after redeploy", async () => {
 const f = fixture();
 expect(await f.create().prepare({ goal: "Build a smelter", consent: true })).toMatchObject({ state: "ready", agentId: "canonical-agent", taskId: "canonical-task" });
 const lookupCallsBefore = f.calls.filter((call) => call.path === "/participant/lookup" || (call.path === "/entry-owner/control" && call.body?.operation?.kind === "lookup")).length;
 const fetchImpl = vi.fn(async (url, options) => {
  if (String(url).endsWith("/participant/lookup")) {
   return new Response(JSON.stringify({ api_version: 2, ok: false, error_code: "operation_pending" }), { status: 202 });
  }
  if (String(url).endsWith("/entry-owner/control") && JSON.parse(options?.body || "{}")?.operation?.kind === "lookup") {
   return new Response(JSON.stringify({ api_version: 2, ok: false, error_code: "operation_pending" }), { status: 202 });
  }
  return f.fetchImpl(url, options);
 });
 expect(await f.create({ fetchImpl }).inspect()).toMatchObject({ state: "ready", agentId: "canonical-agent", taskId: "canonical-task" });
 const lookupCallsAfter = f.calls.filter((call) => call.path === "/participant/lookup" || (call.path === "/entry-owner/control" && call.body?.operation?.kind === "lookup")).length;
 expect(lookupCallsAfter).toBe(lookupCallsBefore);
 expect(fetchImpl.mock.calls.some(([url]) => String(url).endsWith("/participant/lookup"))).toBe(false);
});
