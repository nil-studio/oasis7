#!/usr/bin/env node
// Offline check for #10344. No cookies, requests, secrets or raw results.
// node scripts/check-hosted-map-candidate.mjs candidate|rollback < capture.json
// Input: { expected, runtime, capabilities, discovery }. Copy the trusted
// Viewer JSON and public, anonymous /capabilities (omit csrf_token) and
// /entry/discovery responses from one release. Provision expected separately:
// { origin, world, identity, namespace, viewerWsEndpoint, servicePublicKey,
//   participantIssuerPublicKey, generation }. See the adjacent test for a sample.
// node scripts/check-hosted-map-candidate.mjs pair < pair.json
// Pair input: { expected, candidate, rollback }. Both captures contain
// { runtime, capabilities, discovery } only. Supply ONE independently pinned
// deployment for both. A rollback closes local enrollment in that deployment,
// retaining the original players, service keys, issuer generation and world.
// Only metadata belongs here. Do not paste a private proposal or receipt.
// New goal publication is optional on rollback. Original lookup is required.
// A passing metadata check does NOT grant admission or prove live gameplay.
import { pathToFileURL } from "node:url";
import { parseViewerRuntimeConfig } from "../software_safe_src/viewer_runtime_config_policy.js";

const prefix = "/api/public/hosted-account/v2/local-identity/";
const key = s => typeof s === "string" && /^[0-9a-f]{64}$/.test(s);
const same = (a, b, fields) => fields.every(k => typeof a?.[k] === "string" && a[k] && a[k] === b?.[k]);
const worldFields = ["world_id", "genesis_digest"];
const identityFields = ["service_id", "environment_id", "instance_epoch"];
const ok = result => result?.api_version === 2 && result.ok === true;
const code = (stage, failures) => ({
  stage, metadata_match: !failures.length, failures, first_owner_verified: false, live_admission_verified: false,
});

// Reject private proposal or receipt fields even inside otherwise public
// envelopes. Never include a rejected key, path or value in the report.
function hasGoalMaterial(input) {
  const pending = [input], seen = new Set();
  while (pending.length) {
    const item = pending.pop();
    if (!item || typeof item !== "object" || seen.has(item)) continue;
    seen.add(item);
    for (const [name, value] of Object.entries(item)) {
      if (["goal_text", "goal_digest", "reference_salt", "goalPrepareRaw", "goalReceiptRaw"].includes(name)) return true;
      if (value && typeof value === "object") pending.push(value);
    }
  }
  return false;
}

export function checkCandidate(stage, capture) {
  if (stage !== "candidate" && stage !== "rollback") return code("invalid", ["stage"]);
  const checks = [];
  const require = (id, condition) => { if (!condition) checks.push(id); };
  try {
    if (hasGoalMaterial(capture)) return code(stage, ["public_input_only"]);
    const { expected: pins, capabilities: caps, discovery: info, runtime } = capture;
    const origin = new URL(pins.origin);
    require("origin", origin.protocol === "https:" && origin.origin === pins.origin);
    const parsed = parseViewerRuntimeConfig({
      querySelectorAll: () => [{ type: "application/json", textContent: JSON.stringify(runtime) }],
    });
    const game = parsed.browserGameClient;
    require("hosted_map_entry", parsed.hostedMapEntry === true);
    require("hosted_viewer", parsed.deploymentMode === "hosted_public_join" && game
      && parsed.viewerWsEndpoint === pins.viewerWsEndpoint && parsed.viewerWsEndpoint.startsWith("wss:"));
    // The no-model lane is the mandatory cold-entry test for this candidate.
    require("manual_only", game?.byokEnabled === false);
    require("world", same(game?.world, pins.world, worldFields) && same(info?.world, pins.world, worldFields));
    require("identity", same(game?.identity, pins.identity, identityFields) && same(info?.identity, pins.identity, identityFields));
    require("service", key(pins.servicePublicKey) && game?.servicePublicKey === pins.servicePublicKey
      && info?.world_service_public_key === pins.servicePublicKey);

    const local = caps?.local_identity;
    require("anonymous_v2", ok(caps) && local?.available === true && local.session_cookie_present === false
      && local.algorithm === "Ed25519" && local.protocol_version === 1
      && local.options_path === prefix + "options" && local.complete_path === prefix + "complete");
    require("binding_and_recovery", caps?.passkey?.available === true && local?.first_bind_available === true
      && local?.enrollment_recovery === true && key(pins.namespace) && local?.namespace === pins.namespace
      && Array.isArray(local?.origins) && local.origins.includes(pins.origin));
    require("public_input_only", !Object.hasOwn(caps, "csrf_token"));
    const open = stage === "candidate";
    require("enrollment", typeof caps.registration_enabled === "boolean"
      && (!open || caps.registration_enabled) && local?.enrollment_enabled === open);

    const policy = info?.participant_policy?.policy;
    const phases = info?.phase_capabilities;
    require("discovery", ok(info) && info.schema_revision === 1 && phases?.participant_recovery === true);
    require("issuer", key(pins.participantIssuerPublicKey) && pins.servicePublicKey !== pins.participantIssuerPublicKey
      && game?.participantIssuerPublicKey === pins.participantIssuerPublicKey
      && policy?.issuer_public_key === pins.participantIssuerPublicKey);
    require("governed_world", info?.participant_policy?.authority_source === "governed"
      && same(info.participant_policy, pins.world, worldFields));
    require("registry", policy?.registry_complete === true && same(policy, pins.world, worldFields)
      && same(policy?.identity_namespace, pins.identity, identityFields)
      && Number.isSafeInteger(pins.generation) && pins.generation > 0 && policy?.generation === pins.generation);
    // Existing formal registrations still need their original receipt and
    // a current owner observation when new enrollment is rolled back.
    require("formal_reads", phases?.formal_participant_lookup === true && phases?.formal_owner_view === true);
    // A lost task or goal reply must remain recoverable after rollback.
    require("formal_owner_lookup", phases?.formal_owner_lookup === true);
    require("existing_player_controls", phases?.formal_device_control === true && phases?.formal_handover === true
      && phases?.formal_first_factory === true);
    if (open) {
      // A new task alone does not establish the rest of the first session.
      require("formal_task_create", phases?.formal_task_create === true);
      require("formal_goal_publish", phases?.formal_goal_publish === true);
      require("complete_cold_entry", phases?.complete_cold_entry === true);
      require("first_participant", phases?.participant_registration === true
        && info?.participant_policy?.available === true && policy?.enabled === true);
    }
    return code(stage, checks);
  } catch {
    return code(stage, ["invalid_metadata"]);
  }
}

// Two successful independent captures could describe unrelated worlds.
// Do not allow a per-stage expected block to redefine the shared pins.
export function checkPair(input) {
  const failures = [];
  const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
  if (!object(input) || !object(input.expected)) return code("pair", ["expected"]);
  if (Object.keys(input).some(k => !["expected", "candidate", "rollback"].includes(k))) {
    return code("pair", ["capture"]);
  }
  for (const stage of ["candidate", "rollback"]) {
    const capture = input[stage];
    if (!object(capture) || Object.keys(capture).some(k => !["runtime", "discovery", "capabilities"].includes(k))) {
      failures.push(stage + ".capture");
      continue;
    }
    const result = checkCandidate(stage, { ...capture, expected: input.expected });
    for (const id of result.failures) failures.push(stage + "." + id);
  }
  return code("pair", failures);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let report = code("invalid", ["input"]);
  try {
    if (process.argv.length !== 3) throw new Error();
    const chunks = [];
    let bytes = 0;
    const pair = process.argv[2] === "pair";
    for await (const chunk of process.stdin) {
      bytes += chunk.length;
      if (bytes > (pair ? 512 : 256) * 1024) throw new Error();
      chunks.push(chunk);
    }
    const input = JSON.parse(new TextDecoder("utf8", { fatal: true }).decode(Buffer.concat(chunks)));
    report = pair ? checkPair(input) : checkCandidate(process.argv[2], input);
  } catch { /* Never log request data or parser errors. */ }
  console.log(JSON.stringify(report));
  process.exitCode = report.metadata_match ? 0 : 1;
}
