import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { checkCandidate } from "./check-hosted-map-candidate.mjs";

function capture() {
  const world = { world_id: "station", genesis_digest: "genesis" };
  const identity = { service_id: "accounts", environment_id: "staging", instance_epoch: "7" };
  const origin = "https://play.example.org", namespace = "c".repeat(64);
  const viewerWsEndpoint = "wss://play.example.org/live";
  const servicePublicKey = "a".repeat(64), participantIssuerPublicKey = "b".repeat(64);
  const api = "/api/public/hosted-account/v2";
  return JSON.parse(JSON.stringify({
    expected: { origin, viewerWsEndpoint, world, identity, servicePublicKey, participantIssuerPublicKey, namespace, generation: 2 },
    runtime: { deploymentMode: "hosted_public_join", viewerWsEndpoint, browserGameClient: {
      world, identity, servicePublicKey, participantIssuerPublicKey, endpoint: api, byokEnabled: false,
    } },
    capabilities: { api_version: 2, ok: true, registration_enabled: true, passkey: { available: true }, local_identity: {
      available: true, session_cookie_present: false, enrollment_enabled: true, namespace,
      first_bind_available: true, enrollment_recovery: true, algorithm: "Ed25519", protocol_version: 1, origins: [origin],
      options_path: api + "/local-identity/options", complete_path: api + "/local-identity/complete",
    } },
    discovery: { api_version: 2, ok: true, schema_revision: 1, identity, world, world_service_public_key: servicePublicKey,
      phase_capabilities: { formal_participant_lookup: true, formal_owner_view: true, participant_registration: true, participant_recovery: true, owner_control: true, executor_control: true },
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
  ["existing_player_controls", c => { c.discovery.phase_capabilities.executor_control = false; }],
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
