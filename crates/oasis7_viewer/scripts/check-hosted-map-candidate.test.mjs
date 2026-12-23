import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { checkCandidate, checkPair } from "./check-hosted-map-candidate.mjs";

function capture() {
  const world = { world_id: "station", genesis_digest: "genesis" };
  const identity = { service_id: "accounts", environment_id: "staging", instance_epoch: "7" };
  const origin = "https://play.example.org", namespace = "c".repeat(64);
  const viewerWsEndpoint = "wss://play.example.org/live";
  const servicePublicKey = "a".repeat(64), participantIssuerPublicKey = "b".repeat(64);
  const api = "/api/public/hosted-account/v2";
  return JSON.parse(JSON.stringify({
    expected: { origin, viewerWsEndpoint, world, identity, servicePublicKey, participantIssuerPublicKey, namespace, generation: 2 },
    runtime: { hostedMapEntry: true, deploymentMode: "hosted_public_join", viewerWsEndpoint, browserGameClient: {
      world, identity, servicePublicKey, participantIssuerPublicKey, endpoint: api, byokEnabled: false,
    } },
    capabilities: { api_version: 2, ok: true, registration_enabled: true, passkey: { available: true }, local_identity: {
      available: true, session_cookie_present: false, enrollment_enabled: true, namespace,
      first_bind_available: true, enrollment_recovery: true, algorithm: "Ed25519", protocol_version: 1, origins: [origin],
      options_path: api + "/local-identity/options", complete_path: api + "/local-identity/complete",
    } },
    discovery: { api_version: 2, ok: true, schema_revision: 1, identity, world, world_service_public_key: servicePublicKey,
      phase_capabilities: { formal_participant_lookup: true, formal_owner_view: true, formal_owner_lookup: true,
        formal_task_create: true, formal_goal_publish: true, complete_cold_entry: true, participant_registration: true, participant_recovery: true, formal_device_control: true, formal_handover: true, formal_first_factory: true },
      participant_policy: { ...world, authority_source: "governed", available: true, policy: { ...world, registry_complete: true, enabled: true,
        identity_namespace: identity, generation: 2, issuer_public_key: participantIssuerPublicKey } } },
  }));
}

test("compares separate pins without declaring a successful live run", () => {
  const c = capture();
  assert.deepEqual(checkCandidate("candidate", c),
    { stage: "candidate", metadata_match: true, failures: [], first_owner_verified: false, live_admission_verified: false });
  assert.equal(checkCandidate("rollback", c).metadata_match, false);
});

test("both versions must actually mount the formal map", () => {
  for (const side of ["candidate", "rollback"]) {
    const both = pair();
    delete both[side].runtime.hostedMapEntry;
    assert.deepEqual(checkPair(both).failures, [side + ".hosted_map_entry"]);
  }
});

test("rollback closes local enrollment while retaining login and control", () => {
  const c = capture();
  c.capabilities.local_identity.enrollment_enabled = false;
  c.discovery.participant_policy.policy.enabled = false;
  c.discovery.participant_policy.available = false;
  c.discovery.phase_capabilities.participant_registration = false;
  assert.equal(checkCandidate("rollback", c).metadata_match, true);
  assert.equal(checkCandidate("candidate", c).metadata_match, false);
  c.discovery.phase_capabilities.participant_recovery = false;
  assert.equal(checkCandidate("rollback", c).metadata_match, false);
});

for (const name of ["formal_participant_lookup", "formal_owner_view"]) {
  test("missing " + name + " blocks both candidate and rollback", () => {
    const c = capture();
    delete c.discovery.phase_capabilities[name];
    assert.deepEqual(checkCandidate("candidate", c).failures, ["formal_reads"]);
    c.capabilities.local_identity.enrollment_enabled = false;
    c.discovery.phase_capabilities[name] = false;
    assert.deepEqual(checkCandidate("rollback", c).failures, ["formal_reads"]);
  });
}

for (const [label, alter] of [
  ["governed_world", c => { c.discovery.participant_policy.authority_source = "dev_local_operator"; }],
  ["governed_world", c => { c.discovery.participant_policy.genesis_digest = "different"; }],
  ["world", c => { c.runtime.browserGameClient.world.genesis_digest = "other"; }],
  ["issuer", c => { c.discovery.participant_policy.policy.issuer_public_key = "d".repeat(64); }],
  ["service", c => { c.discovery.world_service_public_key = "d".repeat(64); }],
  ["registry", c => { c.discovery.participant_policy.policy.generation++; }],
  ["identity", c => { c.discovery.identity.instance_epoch = "8"; }],
  ["anonymous_v2", c => { c.capabilities.local_identity.session_cookie_present = true; }],
  ["binding_and_recovery", c => { c.capabilities.local_identity.origins = ["https://other.example.org"]; }],
  ["enrollment", c => { c.capabilities.registration_enabled = false; }],
  ["manual_only", c => { c.runtime.browserGameClient.byokEnabled = true; }],
  ["existing_player_controls", c => { c.discovery.phase_capabilities.formal_handover = false; }],
]) {
  test("rejects mismatched " + label, () => {
    const c = capture();
    alter(c);
    assert.deepEqual(checkCandidate("candidate", c).failures, [label]);
  });
}

test("CLI refuses raw session data and oversized or malformed input without echoing it", () => {
  const c = capture();
  const script = fileURLToPath(new URL("./check-hosted-map-candidate.mjs", import.meta.url));
  const run = input => spawnSync(process.execPath, [script, "candidate"], { input, encoding: "utf8" });
  assert.equal(run(JSON.stringify(c)).status, 0);
  c.capabilities.csrf_token = "do-not-print";
  for (const input of [JSON.stringify(c), "do-not-print", "do-not-print".repeat(30000)]) {
    const result = run(input);
    assert.equal(result.status, 1);
    assert.equal(JSON.parse(result.stdout).metadata_match, false);
    assert.doesNotMatch(result.stdout + result.stderr, /do-not-print/);
  }
});

function pair() {
  const { expected, ...candidate } = capture();
  const rollback = structuredClone(candidate);
  rollback.capabilities.local_identity.enrollment_enabled = false;
  return { expected, candidate, rollback };
}

test("both deployments must recover the original even when new tasks are disabled on rollback", () => {
  const both = pair();
  const rollback = both.rollback.discovery.phase_capabilities;
  rollback.formal_task_create = false;
  rollback.formal_goal_publish = false;
  rollback.complete_cold_entry = false;
  assert.deepEqual(checkPair(both).failures, []);
  delete rollback.formal_owner_lookup;
  both.candidate.discovery.phase_capabilities.formal_owner_lookup = "true";
  assert.deepEqual(checkPair(both).failures, ["candidate.formal_owner_lookup", "rollback.formal_owner_lookup"]);
});

for (const name of ["formal_task_create", "formal_goal_publish", "complete_cold_entry"]) {
  test("candidate requires explicit " + name + " even when all reads and controls are available", () => {
    const both = pair();
    const phases = both.candidate.discovery.phase_capabilities;
    delete phases[name];
    assert.deepEqual(checkPair(both).failures, ["candidate." + name]);
    for (const invalid of [false, 1, "true"]) {
      phases[name] = invalid;
      assert.deepEqual(checkPair(both).failures, ["candidate." + name]);
    }
  });
}

test("formal task capability alone cannot release the map", () => {
  const both = pair();
  for (const capture of [both.candidate, both.rollback]) {
    Object.assign(capture.discovery.phase_capabilities, {
      formal_device_control: false, formal_first_factory: false, complete_cold_entry: false,
    });
  }
  assert.deepEqual(checkPair(both).failures, [
    "candidate.existing_player_controls", "candidate.complete_cold_entry", "rollback.existing_player_controls",
  ]);
});

test("pair closes only new enrollment and never reports a live acceptance", () => {
  const both = pair();
  assert.deepEqual(checkPair(both), {
    stage: "pair", metadata_match: true, failures: [], first_owner_verified: false, live_admission_verified: false,
  });
  assert.deepEqual(checkPair({ ...both, rollback: both.candidate }).failures, ["rollback.enrollment"]);
  both.rollback.discovery.phase_capabilities.formal_owner_view = false;
  both.candidate.discovery.phase_capabilities.formal_participant_lookup = false;
  assert.deepEqual(checkPair(both).failures, ["candidate.formal_reads", "rollback.formal_reads"]);
});

for (const [label, alter] of [
  ["world", (pins, r) => {
    for (const world of [pins.world, r.runtime.browserGameClient.world, r.discovery.world,
      r.discovery.participant_policy, r.discovery.participant_policy.policy]) world.genesis_digest = "replaced";
  }],
  ["identity", (pins, r) => {
    for (const identity of [pins.identity, r.runtime.browserGameClient.identity, r.discovery.identity,
      r.discovery.participant_policy.policy.identity_namespace]) identity.instance_epoch = "8";
  }],
  ["binding_and_recovery", (pins, r) => { r.capabilities.local_identity.namespace = pins.namespace = "e".repeat(64); }],
  ["registry", (pins, r) => { r.discovery.participant_policy.policy.generation = ++pins.generation; }],
  ["issuer", (pins, r) => {
    r.discovery.participant_policy.policy.issuer_public_key =
      r.runtime.browserGameClient.participantIssuerPublicKey = pins.participantIssuerPublicKey = "e".repeat(64);
  }],
  ["service", (pins, r) => {
    r.discovery.world_service_public_key = r.runtime.browserGameClient.servicePublicKey = pins.servicePublicKey = "e".repeat(64);
  }],
]) {
  test("pair detects a separately valid rollback with different " + label, () => {
    const both = pair();
    const expected = structuredClone(both.expected);
    alter(expected, both.rollback);
    assert.equal(checkCandidate("rollback", { ...both.rollback, expected }).metadata_match, true);
    assert.ok(checkPair(both).failures.includes("rollback." + label));
    both.rollback.expected = expected;
    assert.deepEqual(checkPair(both).failures, ["rollback.capture"]);
  });
}

test("pair CLI rejects incomplete or private captures without including their values in errors", () => {
  const script = fileURLToPath(new URL("./check-hosted-map-candidate.mjs", import.meta.url));
  const run = data => spawnSync(process.execPath, [script, "pair"], { input: JSON.stringify(data), encoding: "utf8" });
  const both = pair();
  assert.equal(run(both).status, 0);
  both.rollback.capabilities.csrf_token = "never-echo";
  for (const input of [null, { ...both, candidate: null }, { ...both, rollback: undefined }, both, "never-echo".repeat(55000)]) {
    const result = run(input);
    assert.equal(result.status, 1);
    assert.equal(JSON.parse(result.stdout).metadata_match, false);
    assert.doesNotMatch(result.stdout + result.stderr, /never-echo/);
  }
});

test("candidate needs publication separately from task admission and receipt recovery", () => {
  const both = pair();
  for (const stage of [both.candidate, both.rollback]) Object.assign(stage.discovery.phase_capabilities, {
    formal_goal_publish: false, complete_cold_entry: false, formal_device_control: false, formal_first_factory: false,
  });
  assert.deepEqual(checkPair(both).failures, [
    "candidate.existing_player_controls", "candidate.formal_goal_publish",
    "candidate.complete_cold_entry", "rollback.existing_player_controls",
  ]);
});

test("public captures reject private proposal fields without echoing names or values", () => {
  const script = fileURLToPath(new URL("./check-hosted-map-candidate.mjs", import.meta.url));
  for (const key of ["goal_text", "goal_digest", "reference_salt", "goalPrepareRaw", "goalReceiptRaw"]) {
    const both = pair();
    both.rollback.discovery.extra = [{ [key]: "secret-original" }];
    const result = spawnSync(process.execPath, [script, "pair"], { input: JSON.stringify(both), encoding: "utf8" });
    assert.equal(result.status, 1);
    assert.deepEqual(JSON.parse(result.stdout).failures, ["rollback.public_input_only"]);
    assert.doesNotMatch(result.stdout + result.stderr, /secret-original/);
    assert.ok(!result.stdout.includes(key));
  }
});

test("pair rejects top-level originals even when both deployment records pass", () => {
  const script = fileURLToPath(new URL("./check-hosted-map-candidate.mjs", import.meta.url));
  const input = JSON.stringify({ ...pair(), goalPrepareRaw: "private-original" });
  const result = spawnSync(process.execPath, [script, "pair"], { input, encoding: "utf8" });
  assert.equal(result.status, 1);
  assert.deepEqual(JSON.parse(result.stdout).failures, ["capture"]);
  assert.doesNotMatch(result.stdout + result.stderr, /private-original|goalPrepareRaw/);
});

for (const capability of ["formal_device_control", "formal_handover", "formal_first_factory"]) {
  test("legacy controls cannot replace " + capability + " during rollback", () => {
    const both = pair();
    Object.assign(both.rollback.discovery.phase_capabilities, { owner_control: true, executor_control: true, [capability]: false });
    assert.deepEqual(checkPair(both).failures, ["rollback.existing_player_controls"]);
  });
}
