import { describe, it, expect } from "vitest";
import { webcrypto } from "node:crypto";
import { createBrowserFirstOwner } from "./browser_first_owner.js";

const endpoint = "/api/public/hosted-account/v2";
const identity = { service_id: "issuer", environment_id: "sandbox", instance_epoch: "11" };
const world = { world_id: "world", genesis_digest: "blake3:" + "a".repeat(64) };
const config = { endpoint, identity, world, servicePublicKey: "b".repeat(64), participantIssuerPublicKey: "c".repeat(64) };
const accountId = "account-1";
const encoder = new TextEncoder();
const json = JSON.stringify;
const scope = { identity_namespace: identity, world, account_id: accountId };
const ownerKey = "canonical-owner:" + json([world.world_id, world.genesis_digest, accountId]);
const codec = {
  requestDigest: (domain, value) => domain === "participant-account-world" ? "blake3:" + "a".repeat(64) :
    "blake3:" + JSON.parse(value),
  signingBytes: (domain, request) => Uint8Array.from(encoder.encode(domain + request)),
  build: (kind, input) => {
    if (kind === "participant_device_fingerprint") return input;
    if (kind === "participant_agent_id") return json("agent");
    if (kind === "field") {
      const { json: raw, path } = JSON.parse(input);
      return json(path.reduce((v, key) => v[key], JSON.parse(raw)));
    }
    const body = JSON.parse(input);
    if (kind === "correlation") return json({ key: (body.payload ?? JSON.parse(body.payload_json)).payload.owner.request.client_operation_id });
    throw Error(kind);
  },
  validate: () => true,
  verifyGatewayResponse: () => { throw Error("fixture stops at world"); },
};
function local() {
  const records = new Map();
  const locks = { async request(name, options, work) {
    const previous = this[name] ?? Promise.resolve();
    const result = previous.then(work);
    this[name] = result.catch(() => {});
    return result;
  } };
  return { locks, storage: { records, get: async key => structuredClone(records.get(key)),
    update: async (key, mutate) => {
      const next = mutate(structuredClone(records.get(key)));
      records.set(key, structuredClone(next));
      return structuredClone(next);
    } } };
}
function fixture() {
  const calls = [];
  const gateway = {
    generation: "1", status: "unknown", calls, account: accountId, verified: [],
    async fetchImpl(url, options) {
      const path = url.slice(endpoint.length);
      const reply = (data, status = 200) => new Response(json({ api_version: 2, ok: status === 200, ...data }), { status });
      if (path === "/session") return reply({ account: { account_id: gateway.account }, authentication: { state: "authenticated" }, csrf_token: "a".repeat(64) });
      if (path === "/entry/discovery") return reply({ schema_revision: 1, world, identity, world_service_public_key: config.servicePublicKey,
        participant_policy: { policy: { issuer_public_key: config.participantIssuerPublicKey } }, phase_capabilities: { participant_recovery: true, formal_participant_lookup: gateway.formal, formal_owner_view: gateway.formal, formal_device_control: !!gateway.device, formal_handover: !!gateway.device } });
      if (options.headers["X-Oasis7-CSRF"] !== "a".repeat(64)) throw Error("csrf");
      const body = JSON.parse(options.body);
      calls.push({ path, body });
      if (path === "/participant/device-control") return reply({ ...scope, phase: "participant_device", result: await gateway.device(body) });
      if (path === "/participant/binding") return reply({ ...scope, phase: "participant_binding", can_create_owner: false,
        state: { status: gateway.status, client_operation_id: gateway.operation, agent_id: "agent", owner_generation: "1",
          owner_key_digest: "blake3:" + "e".repeat(64), control_generation: "0" },
        reservation_generation: gateway.status === "unknown" ? gateway.generation : undefined, ...gateway.binding });
      if (path === "/participant/submit") { gateway.original = options.body; throw Error("lost receipt"); }
      if (path === "/participant/lookup") return gateway.lookup ? reply(gateway.lookup(body)) : reply({}, 409);
      if (path === "/participant/owner-view" && !gateway.ownerView) return reply({});
      if (path === "/participant/owner-view" && gateway.ownerView) return reply(await gateway.ownerView(body));
      if (path === "/participant/authorize" && !body.reservation) {
        if (gateway.status !== "bound") return reply({}, 409);
        gateway.recovered = body;
        return reply({ phase: "participant_authorized", participant_formal_anchor: gateway.anchor, admission: {} });
      }
      const p = body.reservation ?? body;
      const owner = body.owner?.request.owner_public_key ?? "";
      const pub = await webcrypto.subtle.importKey("raw", Buffer.from(p.applicant_public_key, "hex"), "Ed25519", false, ["verify"]);
      const message = json(["oasis7.first-owner.v1", p.action, identity.service_id, identity.environment_id, identity.instance_epoch,
        accountId, world.world_id, world.genesis_digest, p.operation_id, p.generation, p.applicant_public_key, owner]);
      if (!await webcrypto.subtle.verify("Ed25519", pub, Buffer.from(p.signature_hex, "hex"), encoder.encode(message))) return reply({}, 401);
      gateway.verified.push(p.action);
      if (p.generation !== gateway.generation || gateway.deny || (gateway.operation && (gateway.operation !== p.operation_id
        || gateway.key !== p.applicant_public_key))) return reply({}, 409);
      if (p.action === "reserve") {
        gateway.operation = p.operation_id; gateway.key = p.applicant_public_key; gateway.status = "pending";
      } else if (!gateway.operation) return reply({}, 409);
      if (p.action === "cancel") {
        gateway.status = "unknown"; gateway.operation = undefined;
        gateway.generation = String(BigInt(gateway.generation) + 1n);
      }
      if (gateway.drop === p.action) { gateway.drop = ""; throw Error("lost"); }
      if (p.action === "complete") return reply({ phase: "participant_authorized", participant_formal_anchor: gateway.anchor, admission: { owner } });
      return reply({ ...scope, phase: "participant_reservation", operation_id: p.operation_id, generation: gateway.generation,
        status: p.action === "cancel" ? "cancelled" : "reserved", can_create_owner: p.action !== "cancel", ...gateway.reservation });
    },
  };
  const db = local();
  const client = (extra = {}) => createBrowserFirstOwner({ config, accountId, codec, fetchImpl: gateway.fetchImpl,
    cryptoImpl: webcrypto, ...db, ...extra });
  return { gateway, client, ...db, calls };
}

describe("opt-in first Owner through the participant gateway", () => {
  it("looks up a lost formal receipt only after binding, without resending or changing the original", async () => {
    const { gateway, client, calls, storage } = fixture();
    gateway.formal = true;
    gateway.binding = { participant_formal_publication: {
      anchor: { position: 10, record_id: "a".repeat(64), active_authority_id: "b".repeat(64) },
      checkpoint_digest: "c".repeat(64), authority_context: "d".repeat(64),
    } };
    gateway.anchor = structuredClone(gateway.binding.participant_formal_publication.anchor);
    const checked = [];
    const formalCodec = { ...codec, validate: (kind, request, raw) => {
      if (kind === "formal_owner_control") checked.push(JSON.parse(request));
      return raw;
    }, verifyGatewayResponse: (domain, request, raw) => {
      if (domain === "/v1/world/participant-owner-view" && json(JSON.parse(request)) === json(JSON.parse(raw).bound)) {
        return json(JSON.parse(raw).world_response);
      }
      if (domain !== "/v1/world/formal-participant-lookup" || json(JSON.parse(request)) !== json(JSON.parse(raw).bound)) throw Error("wrong domain or request");
      return json(JSON.parse(raw).world_response);
    } };
    const open = async () => (await client({ codec: formalCodec }).open(true)).participant;
    await expect((await open()).registerParticipant(true)).rejects.toThrow("participant_registration_pending");
    expect(calls.filter(c => c.path === "/participant/lookup")).toHaveLength(0);
    gateway.status = "bound";
    const original = JSON.parse(gateway.original);
    const key = original.signed_payload.payload.owner.subject_public_key;
    gateway.lookup = bound => ({ bound, world_response: { formal_profile: { name: "controlled_single_authority", version: 1 },
      outcome: { status: "committed", receipt: { owner_public_key: key, account_id: accountId, agent_id: "agent" } } } });
    // The admission is renewed on a later publication than the receipt.
    gateway.anchor.position++;
    gateway.ownerView = bound => ({ bound, world_response: { view: { canonical_agent_owner: { public_key: key, agent_id: "agent" } } } });
    await (await open()).continueOriginal(true);
    expect(checked).toHaveLength(1);
    expect(checked[0].anchor).toEqual(gateway.anchor);
    expect(checked[0].access.read.request.formal_anchor).toEqual(gateway.anchor);
    const record = () => [...storage.records.values()].find(row => row.registrationRaw);
    expect(record().agentId).toBe("agent");
    const saved = record().registrationFormalLookup;
    const signed = record().ownerRead.read;
    const signer = await webcrypto.subtle.importKey("raw", Buffer.from(key, "hex"), "Ed25519", false, ["verify"]);
    expect(await webcrypto.subtle.verify("Ed25519", signer, Buffer.from(signed.signature_hex, "hex"),
      codec.signingBytes("/v1/world/view-json", json(signed.request)))).toBe(true);
    gateway.ownerView = () => ({});
    expect(record().ownerControlRaw).toBeTruthy();
    await expect((await open()).continueOriginal(true)).rejects.toThrow();
    expect(record().ownerControlRaw).toBeUndefined();
    const reads = calls.filter(c => c.path === "/participant/lookup").map(c => c.body);
    expect(reads).toHaveLength(2);
    expect(reads[0].lookup.original).toEqual(original.signed_payload);
    expect(reads[1].lookup).toEqual(reads[0].lookup);
    expect(reads[0].read.request.scope_id).toBe("agent:agent");
    expect(reads[0].read.request.formal_anchor).toEqual(gateway.binding.participant_formal_publication.anchor);
    expect(reads[0].read.request.observation_nonce).not.toBe(reads[1].read.request.observation_nonce);
    const pub = await webcrypto.subtle.importKey("raw", Buffer.from(key, "hex"), "Ed25519", false, ["verify"]);
    expect(await webcrypto.subtle.verify("Ed25519", pub, Buffer.from(reads[0].read.signature_hex, "hex"),
      codec.signingBytes("/v1/world/view", json(reads[0].read.request)))).toBe(true);
    expect(record().registrationFormalLookup).toBe(saved);
    for (const invalid of [null, { ...gateway.anchor, position: 2 ** 53 }, { ...gateway.anchor, record_id: "" }]) {
      gateway.anchor = invalid;
      await expect((await open()).getParticipantProofs()).rejects.toThrow("participant_discovery_mismatch");
    }
    expect(calls.filter(c => c.path === "/participant/owner-view")).toHaveLength(2);
    gateway.binding.participant_formal_publication.anchor.position = 2 ** 53;
    await expect((await open()).continueOriginal(true)).rejects.toThrow("participant_proof_invalid");
    gateway.formal = false;
    await expect((await open()).continueOriginal(true)).rejects.toThrow("participant_discovery_mismatch");
    expect(calls.filter(c => c.path === "/participant/submit")).toHaveLength(1);
    expect(calls.filter(c => c.path === "/participant/lookup")).toHaveLength(2);
  });
  it("keeps the newest owner proof when another tab finishes late, forks or downgrades", async () => {
    const { gateway, client, storage, calls } = fixture();
    gateway.formal = true;
    const anchor = position => ({ position, record_id: "d".repeat(64), active_authority_id: "b".repeat(64) });
    gateway.anchor = anchor(10);
    const verified = { ...codec, validate: (_kind, _request, raw) => raw, verifyGatewayResponse: (_path, _request, raw) => json(JSON.parse(raw).world_response) };
    const { participant } = await client({ codec: verified }).open(true);
    const waiting = Promise.withResolvers();
    const delayed = Promise.withResolvers();
    gateway.ownerView = async q => {
      if (q.read.request.formal_anchor.position === 10) {
        waiting.resolve();
        await delayed.promise;
      }
      return { world_response: { view: { canonical_agent_owner: { public_key: q.owner.subject_public_key, agent_id: "agent" } } } };
    };
    const pending = participant.prepare();
    await waiting.promise;
    gateway.status = "bound";
    gateway.anchor = anchor(11);
    const second = (await client({ codec: verified }).open(true)).participant;
    await second.getParticipantProofs();
    delayed.resolve();
    await expect(pending).rejects.toThrow("participant_original_conflict");
    const record = () => [...storage.records.values()].find(row => row.ownerRead);
    const latest = structuredClone(record());
    expect(latest.ownerRead.read.request.formal_anchor).toEqual(anchor(11));
    expect(latest.ownerControlRaw).toBeTruthy();
    for (const stale of [anchor(9), { ...anchor(11), record_id: "c".repeat(64) }, { ...anchor(11), active_authority_id: "a".repeat(64) }]) {
      gateway.anchor = stale;
      await expect(second.getParticipantProofs()).rejects.toThrow("participant_original_conflict");
    }
    gateway.formal = false;
    gateway.anchor = null;
    await expect(second.getParticipantProofs()).rejects.toThrow("participant_discovery_mismatch");
    expect(calls.filter(c => c.path === "/participant/owner-view")).toHaveLength(2);
    expect(record()).toEqual(latest);
  });
  it("only generates an Owner after receipt and retries reserve loss on the same applicant", async () => {
    const { gateway, client, storage } = fixture();
    expect((await client().read()).state.status).toBe("unknown");
    expect(storage.records.size).toBe(0);
    await expect(client().open(false)).rejects.toThrow();
    gateway.drop = "reserve";
    await expect(client().open(true)).rejects.toThrow();
    expect(storage.records.has(ownerKey)).toBe(false);
    const attempt = [...storage.records.values()][0];
    expect(attempt.applicant.privateKey.extractable).toBe(false);
    expect(attempt.operation).toBe(gateway.operation);
    const { ownerSigner } = await client().open(true);
    expect(ownerSigner.publicKeyHex).toBe(storage.records.get(ownerKey).publicKeyHex);
    expect(ownerSigner.publicKeyHex).not.toBe(gateway.key);
    expect(gateway.verified).toEqual(["reserve", "resume"]);
  });
  it("serializes two tabs and refuses a second device with no original", async () => {
    const { client, gateway } = fixture();
    const [a, b] = await Promise.all([client().open(true), client().open(true)]);
    expect(a.ownerSigner.publicKeyHex).toBe(b.ownerSigner.publicKeyHex);
    const other = local();
    await expect(client(other).open(true)).rejects.toThrow();
    expect(other.storage.records.size).toBe(0);
    expect(gateway.verified).toEqual(["reserve"]);
  });
  it("retains the original wrapped authorization after reply loss and submits only the Owner + admission", async () => {
    const { client, gateway, calls } = fixture();
    gateway.drop = "complete";
    await expect((await client().open(true)).participant.registerParticipant(true)).rejects.toThrow();
    expect(gateway.original).toBeUndefined();
    await expect((await client().open(true)).participant.registerParticipant(true)).rejects.toThrow();
    const [first, retry] = calls.filter(c => c.path === "/participant/authorize");
    expect(first.body).toEqual(retry.body);
    expect(first.body.owner.request.client_operation_id).toBe(gateway.operation);
    expect(gateway.verified).toEqual(["reserve", "complete", "complete"]);
    const payload = JSON.parse(gateway.original).signed_payload.payload;
    expect(payload.owner).toEqual(first.body.owner);
    expect(payload.reservation).toBeUndefined();
    await expect((await client().open(true)).participant.continueOriginal(true)).rejects.toThrow();
    expect(calls.filter(c => c.path === "/participant/submit")).toHaveLength(1);
    expect(calls.some(c => c.path === "/participant/lookup")).toBe(true);
  });
  it("cancels only by explicit request and fences late packets after acknowledgement loss", async () => {
    const { client, gateway, storage } = fixture();
    const saved = await client().reserve(true);
    expect(storage.records.has(ownerKey)).toBe(false);
    await expect(client().cancel(false, saved.operation)).rejects.toThrow();
    gateway.drop = "cancel";
    await expect(client().cancel(true, saved.operation)).rejects.toThrow();
    await expect(client().open(true)).rejects.toThrow();
    const refreshed = await client().read();
    expect(refreshed.local).toEqual({ operation: saved.operation, phase: "cancelling" });
    expect(await client().cancel(true, refreshed.local.operation)).toEqual({ status: "cancelled" });
    expect([...storage.records.values()][0].applicant).toBeUndefined();
    const replacement = await client().reserve(true);
    expect(replacement.operation).not.toBe(saved.operation);
    await expect(client().cancel(true, saved.operation)).rejects.toThrow("participant_original_conflict");
    await expect(client().resume(true, saved.operation)).rejects.toThrow("participant_original_conflict");
    expect(gateway.verified).toEqual(["reserve", "cancel", "reserve"]);
    await client().resume(true, replacement.operation);
    await expect(client().cancel(true, replacement.operation)).rejects.toThrow();
  });
  it("lets a losing browser retry after the winner cancelled, never at the old generation", async () => {
    const { gateway, client, storage } = fixture();
    gateway.deny = true;
    await expect(client().reserve(true)).rejects.toThrow();
    const original = [...storage.records.values()][0];
    gateway.deny = false;
    gateway.status = "pending"; gateway.operation = "d".repeat(64);
    await expect(client().open(true)).rejects.toThrow();
    expect(gateway.verified).toHaveLength(1);
    gateway.status = "unknown"; gateway.operation = undefined; gateway.generation = "3";
    expect((await client().reserve(true)).operation).not.toBe(original.operation);
    expect(gateway.key).not.toBe(original.applicant.publicKeyHex);
    expect(storage.records.has(ownerKey)).toBe(false);
  });
  it("recovers a bound Owner only from existing storage and uses the plain original proof", async () => {
    const { gateway, client, storage } = fixture();
    const initial = await client().open(true);
    gateway.status = "bound";
    const restored = await client().open(true);
    expect(restored.ownerSigner.publicKeyHex).toBe(initial.ownerSigner.publicKeyHex);
    await expect(restored.participant.prepare()).rejects.toThrow();
    expect(gateway.recovered.request.owner_public_key).toBe(initial.ownerSigner.publicKeyHex);
    storage.records.delete(ownerKey);
    await expect(client().open(true)).rejects.toThrow("identity_missing");
    gateway.status = "pending";
    await expect(client().open(true)).rejects.toThrow("identity_missing");
    expect(storage.records.has(ownerKey)).toBe(false);
    expect(gateway.verified).toEqual(["reserve"]);
  });
  it("does not infer permission from unknown, stale context, malformed counters, or a denied reservation", async () => {
    for (const binding of [{ reservation_generation: undefined }, { reservation_generation: 1 },
      { reservation_generation: "18446744073709551616" }, { reservation_generation: "01" }, { can_create_owner: true },
      { identity_namespace: { ...identity, instance_epoch: "12" } }, { world: { ...world, genesis_digest: "other" } },
      { account_id: "other" }, { state: { status: "pending", client_operation_id: "other" } }]) {
      const { gateway, client, storage } = fixture();
      gateway.binding = binding;
      await expect(client().open(true)).rejects.toThrow();
      expect(storage.records.size).toBe(0);
    }
    for (const reservation of [{ operation_id: "bad" }, { status: "cancelled" }, { generation: "2" },
      { can_create_owner: false }, { account_id: "other" }, { world: {} }]) {
      const { gateway, client, storage } = fixture();
      gateway.reservation = reservation;
      await expect(client().open(true)).rejects.toThrow();
      expect(storage.records.has(ownerKey)).toBe(false);
    }
  });
  it("does not create after a session switch or an invalidated reservation response", async () => {
    const { gateway, client, storage } = fixture();
    gateway.account = "other";
    await expect(client().open(true)).rejects.toThrow("participant_account_changed");
    expect(storage.records.size).toBe(0);
    gateway.account = accountId;
    await expect(client({ isCurrent: () => !gateway.operation }).open(true)).rejects.toThrow("participant_stopped");
    expect(storage.records.has(ownerKey)).toBe(false);
    const mutable = structuredClone(config);
    const stale = client({ config: mutable });
    mutable.identity.instance_epoch = "12";
    await expect(stale.open(true)).rejects.toThrow("participant_account_changed");
  });
  it("requires committed local credentials before sending and never replaces a broken applicant", async () => {
    const { client, gateway, storage } = fixture();
    await expect(client({ storage: { ...storage, update: async () => { throw Error("abort"); } } }).reserve(true)).rejects.toThrow();
    expect(gateway.verified).toHaveLength(0);
    await client().reserve(true);
    const attempt = [...storage.records.values()][0];
    attempt.applicant.publicKeyHex = "0".repeat(64);
    await expect(client().open(true)).rejects.toThrow();
    expect(storage.records.has(ownerKey)).toBe(false);
    expect(gateway.verified).toEqual(["reserve"]);
  });
  it("never recreates a missing original after dispatch, even with an intact Owner", async () => {
    const { client, storage, calls } = fixture();
    await expect((await client().open(true)).participant.registerParticipant(true)).rejects.toThrow();
    storage.records.delete([...storage.records.keys()].find(k => k.startsWith("participant:")));
    await expect((await client().open(true)).participant.registerParticipant(true)).rejects.toThrow("participant_original_missing");
    expect(calls.filter(c => c.path === "/participant/submit")).toHaveLength(1);
  });
  it("never registers from a bound observation even if owner-view fails and the applicant is corrupt", async () => {
    const { gateway, client, storage, calls } = fixture();
    await client().open(true);
    gateway.status = "bound";
    storage.records.set([...storage.records.keys()].find(k => k.startsWith("first-owner:")), {});
    const { participant } = await client().open(true);
    await expect(participant.inspect()).rejects.toThrow();
    await expect(participant.registerParticipant(true)).rejects.toThrow("participant_original_conflict");
    expect(calls.some(c => c.path === "/participant/submit")).toBe(false);
  });
  it("checks both configured authorities before occupying the account", async () => {
    const { client, storage, calls } = fixture();
    for (const field of ["servicePublicKey", "participantIssuerPublicKey"]) {
      await expect(client({ config: { ...config, [field]: "f".repeat(64) } }).open(true)).rejects.toThrow("participant_discovery_mismatch");
    }
    expect(storage.records.size).toBe(0);
    expect(calls).toEqual([]);
  });
  it("rechecks original retention after a delayed tab acquires the participant lock", async () => {
    const { client, storage, locks, calls } = fixture();
    let release, notify;
    const delayed = new Promise(resolve => { release = resolve; });
    const reached = new Promise(resolve => { notify = resolve; });
    const lag = { async request(name, options, work) {
      if (name.startsWith("oasis7:participant:")) { notify(); await delayed; }
      return locks.request(name, options, work);
    } };
    const first = await client({ locks: lag }).open(true);
    const second = await client().open(true);
    const stale = first.participant.registerParticipant(true).catch(error => error.code);
    await reached;
    await expect(second.participant.registerParticipant(true)).rejects.toThrow();
    storage.records.delete([...storage.records.keys()].find(k => k.startsWith("participant:")));
    release();
    expect(await stale).toBe("participant_original_missing");
    expect(calls.filter(c => c.path === "/participant/submit")).toHaveLength(1);
  });
});

it("rechecks the displayed application under lock before allocating an Owner", async () => {
  const { gateway, client, storage } = fixture();
  const entry = client(), empty = await entry.read();
  await entry.reserve(true);
  await expect(entry.openObserved(true, empty)).rejects.toMatchObject({ code: "participant_original_conflict" });
  const reserved = await entry.read();
  await entry.cancel(true, reserved.local.operation);
  await expect(entry.openObserved(true, reserved)).rejects.toMatchObject({ code: "participant_original_conflict" });
  expect(storage.records.has(ownerKey)).toBe(false);
  expect(gateway.status).toBe("unknown");
  const next = await entry.read();
  const { operation } = await entry.openObserved(true, next);
  expect(operation).toBe(gateway.operation);
  expect(operation).not.toBe(reserved.local.operation);
});

it("upgrades a legacy receipt atomically only for the same verified registration", async () => {
  const { gateway, client, calls, storage } = fixture();
  const witness = { ...codec, validate: (_kind, _request, raw) => raw, verifyGatewayResponse(domain, request, raw) {
    const response = JSON.parse(raw);
    if (response.path !== domain || json(response.bound) !== json(JSON.parse(request))) throw Error("verification");
    return json(response.world_response);
  } };
  const open = async () => (await client({ codec: witness }).open(true)).participant;
  await expect((await open()).registerParticipant(true)).rejects.toThrow();
  gateway.status = "bound";
  const key = JSON.parse(gateway.original).signed_payload.payload.owner.subject_public_key;
  let agent = "agent";
  gateway.lookup = bound => ({ bound, path: gateway.formal ? "/v1/world/formal-participant-lookup" : "/v1/world/lookup",
    world_response: { formal_profile: gateway.formal ? { name: "controlled_single_authority", version: 1 } : undefined,
      outcome: { status: "committed", receipt: { owner_public_key: key, account_id: accountId, agent_id: agent } } } });
  const inspect = async () => (await open()).inspect().catch(error => error.code);
  await inspect();
  const record = () => [...storage.records.values()].find(row => row.registrationRaw);
  const legacy = record().registrationTerminalReply;
  expect(JSON.parse(legacy).path).toBe("/v1/world/lookup");
  gateway.formal = true;
  gateway.anchor = { position: 3, record_id: "0".repeat(64), active_authority_id: "1".repeat(64) };
  gateway.binding = { participant_formal_publication: {
    anchor: gateway.anchor, checkpoint_digest: "2".repeat(64), authority_context: "3".repeat(64) } };
  agent = "other";
  expect(await inspect()).toBe("participant_original_conflict");
  expect(record().registrationTerminalReply).toBe(legacy);
  expect(record().registrationFormalLookup).toBeUndefined();
  agent = "agent";
  await inspect();
  const promoted = record().registrationTerminalReply;
  expect(JSON.parse(promoted).path).toBe("/v1/world/formal-participant-lookup");
  expect(JSON.parse(record().registrationFormalLookup).lookup.original).toEqual(JSON.parse(gateway.original).signed_payload);
  await expect((await open()).continueOriginal(true)).rejects.toThrow("participant_binding_required");
  expect(record().registrationTerminalReply).toBe(promoted);
  expect(calls.filter(c => c.path === "/participant/submit")).toHaveLength(1);
});

it("keeps controlled accounts out of Owner recovery and requires an exact formal device projection", async () => {
  const { gateway, client, storage, calls } = fixture();
  gateway.status = "bound";
  gateway.formal = true;
  const current = { device_fingerprint: "a".repeat(64), grant_id: "allow", task_id: "smelt", valid_until_tick: "24",
    remaining_batches: "18446744073709551615" };
  const value = {
    state: { status: "bound", agent_id: "agent", owner_generation: "1",
      owner_key_digest: "blake3:" + "e".repeat(64), control_generation: "3" },
    participant_formal_publication: {
      anchor: { position: 10, record_id: "a".repeat(64), active_authority_id: "b".repeat(64) },
      checkpoint_digest: "c".repeat(64), authority_context: "d".repeat(64),
    },
    participant_control: { generation: "3", logical_tick: "24", current, offer: null,
      branch_id: "main", reorg_epoch: "0", account_key: "blake3:" + "a".repeat(64),
      binding_digest: "blake3:" + "b".repeat(64), policy_digest: "blake3:" + "c".repeat(64) },
    next_action: "verify_control_device",
  };
  gateway.binding = value;
  const entry = client();
  const seen = await entry.read();
  expect(seen.control.current).toEqual(current);
  await expect(entry.open(true)).rejects.toThrow("control_elsewhere");
  await expect(entry.openObserved(true, seen)).rejects.toThrow("control_elsewhere");
  gateway.binding = structuredClone(value);
  gateway.binding.participant_control.current = null;
  expect((await entry.read()).control.current).toBeNull();
  for (const mutate of [
    v => { delete v.participant_formal_publication; },
    v => { delete v.participant_control.current; },
    v => { v.state.control_generation = "0"; },
    v => { v.participant_control.generation = "4"; },
    v => { v.participant_control.current.device_fingerprint = "0".repeat(64); },
    v => { v.participant_control.current.valid_until_tick = "23"; },
    v => { v.participant_control.current.remaining_batches = "18446744073709551616"; },
    v => { v.participant_control.current.task_id = ""; },
  ]) {
    gateway.binding = structuredClone(value);
    mutate(gateway.binding);
    await expect(entry.read()).rejects.toThrow("participant_response_unknown");
  }
  gateway.formal = false;
  gateway.binding = value;
  await expect(entry.read()).rejects.toThrow("participant_response_unknown");
  expect(storage.records.size).toBe(0);
  expect(calls.every(c => c.path === "/participant/binding")).toBe(true);
});

async function transfer() {
  const { client, gateway, storage, calls } = fixture();
  const a = client();
  await a.open(true);
  const owner = storage.records.get(ownerKey);
  const bStore = local();
  const b = client({ ...bStore, deviceInstalled: () => gateway.installed === true });
  gateway.formal = true;
  gateway.status = "bound";
  const control = {
    generation: "0", logical_tick: "24", proof_until_tick: "30", current: null, offer: null,
    branch_id: "main", reorg_epoch: "0", account_key: "blake3:" + "a".repeat(64),
    binding_digest: "blake3:" + "b".repeat(64), policy_digest: "blake3:" + "c".repeat(64),
  };
  const state = { status: "bound", agent_id: "agent", owner_generation: "1",
    owner_key_digest: "blake3:" + owner.publicKeyHex, control_generation: "0" };
  const publication = { anchor: { position: 10, record_id: "a".repeat(64), active_authority_id: "b".repeat(64) },
    checkpoint_digest: "c".repeat(64), authority_context: "d".repeat(64) };
  gateway.binding = { participant_formal_publication: publication, next_action: "verify_original_owner",
    state, participant_control: control };
  const original = { kind: "single", task_id: "smelt", max_batches: "2", valid_until_tick: "90" };
  const cleared = () => { calls.length = 0; };
  cleared();
  return { a, b, reopen: () => client({ ...bStore, deviceInstalled: () => gateway.installed === true }), calls, bStore, gateway, control, state, publication, original };
}

async function verifies(signer, domain) {
  const pub = await webcrypto.subtle.importKey("raw", Buffer.from(signer.subject_public_key, "hex"), "Ed25519", false, ["verify"]);
  return webcrypto.subtle.verify("Ed25519", pub, Buffer.from(signer.signature_hex, "hex"), codec.signingBytes(domain, json(signer.request)));
}

it.each(["single", "preauthorize"])("uses the original Owner and an independent device for %s approval", async kind => {
  const { a, b, reopen, calls, bStore, control, state, original, gateway } = await transfer();
  await expect(b.prepareControlDevice(false)).rejects.toThrow("participant_consent_required");
  expect(bStore.storage.records.size).toBe(0);
  const device = await b.prepareControlDevice(true);
  expect(await reopen().prepareControlDevice(true)).toEqual(device);
  const target = kind === "single" ? device : {};
  const choice = { ...original, kind, ...target };
  await expect(b.previewControl(true, choice)).rejects.toThrow("identity_missing");
  const preview = await a.previewControl(true, choice);
  expect(preview.request.change.grant.max_batches).toBe(2);
  const owner = await a.confirmControl(true, preview);
  expect(owner.requires_fresh_admission).toBe(false);
  expect(await verifies(owner.signer, "participant_control_owner_grant_v1")).toBe(true);
  expect(await verifies(owner.signer, "participant_control_device_accept_v1")).toBe(false);
  await expect(a.confirmControl(true, preview)).rejects.toThrow("participant_control_mismatch");
  await expect(b.previewControl(true, { kind: "accept" })).rejects.toThrow("participant_control_mismatch");
  // A separately committed World grant is required before the device can sign.
  control.offer = { grant_id: owner.signer.request.operation_id, task_id: "smelt", remaining_batches: "2",
    valid_until_tick: "90", device_fingerprint: null, handover_id: null, ...target };
  const accept = await b.previewControl(true, { kind: "accept" });
  if (kind === "single") expect(accept.request.operation_id).toBe(device.handover_id);
  expect(accept.request.change.handover.grant_id).toBe(control.offer.grant_id);
  const devicePart = await b.confirmControl(true, accept);
  expect(devicePart.requires_fresh_admission).toBe(true);
  expect(devicePart).not.toHaveProperty("fresh_issuer_signature");
  expect(await verifies(devicePart.signer, "participant_control_device_accept_v1")).toBe(true);
  expect(await verifies(devicePart.signer, "participant_control_fresh_admission_v1")).toBe(false);
  control.current = { device_fingerprint: device.device_fingerprint, grant_id: control.offer.grant_id,
    task_id: "smelt", remaining_batches: "1", valid_until_tick: "90" };
  control.generation = state.control_generation = "1";
  gateway.binding.next_action = "verify_control_device";
  expect(await reopen().matchesControlDevice(await b.read())).toBe(true);
  expect(await a.matchesControlDevice(await a.read())).toBe(false);
  await expect(b.open(true)).rejects.toThrow("control_elsewhere");
  await expect(a.open(true)).rejects.toThrow("control_elsewhere");
  const revoke = await a.previewControl(true, { kind: "revoke", grant_id: control.offer.grant_id });
  const stop = await a.confirmControl(true, revoke);
  expect(await verifies(stop.signer, "participant_control_owner_revoke_v1")).toBe(true);
  // Replacing the projected offer never revokes previous grants implicitly.
  control.offer = control.current = null;
  const prior = await a.previewControl(true, { kind: "revoke", grant_id: "older-allow" });
  expect((await a.confirmControl(true, prior)).signer.request.change).toEqual({ revoke: { grant_id: "older-allow" } });
  expect(bStore.storage.records.has(ownerKey)).toBe(false);
  expect(calls.every(c => c.path === "/participant/binding")).toBe(true);
});

it("rejects altered previews, lost device keys, changed generations and superseded approvals", async () => {
  const { a, b, control, original, state, gateway, bStore } = await transfer();
  const device = await b.prepareControlDevice(true);
  const preview = await a.previewControl(true, { ...original, ...device });
  preview.request.change.grant.max_batches++;
  await expect(a.confirmControl(true, preview)).rejects.toThrow("participant_control_mismatch");
  control.offer = { grant_id: "g", task_id: "smelt", remaining_batches: "1", valid_until_tick: "90", ...device };
  const first = await b.previewControl(true, { kind: "accept" });
  control.offer.grant_id = "replacement";
  await expect(b.confirmControl(true, first)).rejects.toThrow("participant_control_mismatch");
  const second = await b.previewControl(true, { kind: "accept" });
  control.generation = state.control_generation = "1";
  gateway.binding.next_action = "verify_control_device";
  await expect(b.confirmControl(true, second)).rejects.toThrow("participant_control_mismatch");
  await expect(b.previewControl(true, { kind: "accept" })).rejects.toThrow("participant_control_mismatch");
  control.offer.handover_id = control.offer.device_fingerprint = null;
  const third = await b.previewControl(true, { kind: "accept" });
  bStore.storage.records.clear();
  await expect(b.confirmControl(true, third)).rejects.toThrow("participant_control_mismatch");
  expect(bStore.storage.records.size).toBe(0);
});

describe("formal handover gateway", () => {
  it("keeps the exact original through response loss and checks the production receipt separately", async () => {
    const { a, b, control, state, gateway, reopen, original, bStore } = await transfer();
    const commands = [];
    let settled = false;
    gateway.device = async body => {
      commands.push(body);
      if (body.mode === "eligibility") return { status: "eligible", expected_epoch: 41 };
      if (body.mode === "probe") return { status: "scope", task_id: "smelt", agent_id: "agent",
        task_fence_digest: Array(32).fill(8), factories: ["foundry"] };
      if (body.mode === "quote") return { status: "quote", quote_digest: Array(32).fill(9), start: "[24,{}]",
        summary: { power: "8", duration: 3 } };
      const intent = body.signer.request.control ?? body.signer.request;
      const operation_id = intent.operation_id;
      if (body.mode === "submit") {
        if (intent.change.handover) throw Error("lost");
        return { status: "received", operation_id };
      }
      return { status: "committed", operation_id, generation: "1", committed_tick: "25",
        delivery: body.start ? { status: settled ? "settled" : "unconfirmed" } : null };
    };
    const device = await b.deviceAction(true, { kind: "target" });
    const ownerView = await a.deviceAction(true, { kind: "preview", choice: { ...original, ...device } });
    const sent = await a.deviceAction(true, { kind: "confirm", view: ownerView });
    expect(await verifies(commands.at(-1).signer, "participant_control_owner_grant_v1")).toBe(true);
    expect(sent.status).toBe("received");
    await a.deviceAction(true, { kind: "lookup", operation: sent.operation });
    control.offer = { grant_id: sent.operation, task_id: "smelt", remaining_batches: "2", valid_until_tick: "90", ...device };
    const handover = await b.deviceAction(true, { kind: "preview", choice: { kind: "accept" } });
    expect(handover.expected_epoch).toBe(41);
    await expect(b.deviceAction(true, { kind: "confirm", view: handover })).rejects.toThrow();
    const submitted = commands.at(-1);
    expect(submitted.mode).toBe("submit");
    expect(submitted.expected_epoch).toBe(41);
    expect(submitted).not.toHaveProperty("fresh_issuer_signature");
    expect(await verifies(submitted.signer, "participant_control_device_accept_v1")).toBe(true);
    const next = reopen();
    await expect(next.deviceAction(true, { kind: "preview", choice: { kind: "accept" } })).rejects.toThrow();
    control.current = { ...control.offer };
    delete control.current.handover_id;
    control.offer = null;
    control.generation = state.control_generation = "1";
    gateway.binding.next_action = "verify_control_device";
    expect(await next.deviceAction(true, { kind: "status" })).toMatchObject({ pending: true, current: true });
    await next.deviceAction(true, { kind: "lookup", operation: device.handover_id });
    expect(commands.at(-1)).toEqual({ mode: "lookup", signer: submitted.signer });
    expect(commands.filter(c => c.mode === "submit")).toHaveLength(2);

    const production = { kind: "preview", choice: { kind: "produce", factory_id: "foundry", recipe_id: "recipe.smelter.iron_ingot" } };
    await expect(next.deviceAction(true, production)).rejects.toThrow();
    gateway.installed = true;
    const view = await next.deviceAction(true, production);
    const quote = commands.at(-1);
    expect(await verifies(quote.signer, "participant_control_device_production_quote_v1")).toBe(true);
    expect(quote.signer.request.quote_digest).toEqual(Array(32).fill(0));
    const start = await next.deviceAction(true, { kind: "confirm", view });
    const signed = commands.at(-1);
    expect(signed.signer.request.control).toEqual(quote.signer.request.control);
    expect(signed.signer.request.quote_digest).toEqual(Array(32).fill(9));
    expect(signed.signer.request.control.change.consume.batches).toBe(1);
    expect(await verifies(signed.signer, "participant_control_device_production_v1")).toBe(true);
    control.current = null;
    await next.deviceAction(true, { kind: "lookup", operation: start.operation });
    expect((await next.deviceAction(true, { kind: "status" })).pending).toBe(true);
    settled = true;
    const receipt = await reopen().deviceAction(true, { kind: "lookup", operation: start.operation });
    expect(receipt.delivery.status).toBe("settled");
    expect(commands.at(-1)).toEqual({ mode: "lookup", signer: signed.signer, start: signed.start });
    expect((await next.deviceAction(true, { kind: "status" })).pending).toBe(false);
    expect(bStore.storage.records.has(ownerKey)).toBe(false);
  });

  it("refuses changed consent and prevents a second tab overwriting an unresolved original", async () => {
    const { a, gateway, original, calls } = await transfer();
    const choice = { ...original, kind: "preauthorize" };
    await expect(a.deviceAction(true, { kind: "preview", choice })).rejects.toThrow();
    gateway.device = async body => ({ status: "received", operation_id: body.signer.request.operation_id });
    const prepare = () => a.deviceAction(true, { kind: "preview", choice });
    const changed = await prepare();
    changed.request.change.grant.max_batches++;
    await expect(a.deviceAction(true, { kind: "confirm", view: changed })).rejects.toThrow();
    const view = await prepare();
    await expect(a.deviceAction(false, { kind: "confirm", view })).rejects.toThrow("participant_consent_required");
    await a.deviceAction(true, { kind: "confirm", view });
    await expect(prepare()).rejects.toThrow("participant_original_conflict");
    await expect(a.deviceAction(true, { kind: "lookup", operation: "a".repeat(64) })).rejects.toThrow();
    expect(calls.filter(c => c.path === "/participant/device-control")).toHaveLength(1);
  });
});
