import { createViewerModelConnectionClient, hostedRunState } from "./viewer_model_connection_client.js";
export function browserAgentLockName(world, accountId, agentId) {
 return 'oasis7:browser-agent:' + JSON.stringify([world.world_id, world.genesis_digest, accountId, agentId]);
}
export class LegacyRunGuardError extends Error {
 constructor(code) { super(code); this.name = "LegacyRunGuardError"; this.code = code; }
}
const reject = (code) => { throw new LegacyRunGuardError(code); };
export async function assertNoLegacyRun({ client = createViewerModelConnectionClient(), signal } = {}) {
 try {
  const cap = await client.capabilities({ signal });
  if (cap?.ok !== true) reject("legacy_state_unknown");
  // A missing/unreachable endpoint is not evidence of a disabled deployment.
  if (cap.enabled === false && cap.authenticated === false
    && cap.reason === "deployment_unavailable" && cap.legacy_execution_policy == null) return;
  if (cap.enabled !== true || cap.authenticated !== true) reject("legacy_state_unknown");
  if (cap.legacy_execution_policy !== "management_only") reject("legacy_migration_required");
  // This startup policy forbids legacy workers for every session. The list is
  // still checked for inconsistent local projections; a session list alone
  // never proves that another session has no worker.
  const connections = await client.list({ signal });
  if (!Array.isArray(connections)) reject("legacy_state_unknown");
  for (const item of connections) {
   const state = hostedRunState(item);
   if (state === "running") reject("legacy_run_active");
   if (state === "unknown") reject("legacy_state_unknown");
  }
 } catch (error) {
  if (error instanceof LegacyRunGuardError) throw error;
  reject("legacy_state_unknown");
 }
}
