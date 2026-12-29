// Import only in a trusted operator workload with no public routes.
// The caller provides approved release metadata, never a browser request.
import {openDirectory, signDirectory} from './environment_rpc.mjs';

export async function confirmIssuance(env, kind, target) {
  if (kind !== 'apply' && kind !== 'lookup') throw Error('invalid action');
  const {actor_id,environment,service_id,release,revision,lifecycle_version,generation,settings_sha256} = target;
  if (![revision,lifecycle_version,generation].every(n => Number.isSafeInteger(n) && n > 0)
      || ![actor_id,settings_sha256].every(s => typeof s === 'string' && /^[a-f0-9]{64}$/.test(s))
      || ![environment,service_id,release].every(s => typeof s === 'string' && s.length > 0))
    throw Error('invalid target');
  const nonce = Array.from(crypto.getRandomValues(new Uint8Array(32)),
    byte => byte.toString(16).padStart(2,'0')).join('');
  const checked_at = Math.floor(Date.now()/1000);
  const expires_at_unix = checked_at + 25;
  const body = JSON.stringify({kind,actor_id,environment,service_id,release,revision,
    lifecycle_version,generation,settings_sha256,nonce,checked_at,expires_at_unix});
  let timer;
  try {
    const key = env.ACCOUNT_ISSUANCE_KEY;
    const wire = await signDirectory(key,'oasis7.accounts.issuance.request.v1',body);
    const reply = await Promise.race([
      env.ACCOUNT_ISSUANCE.issue(wire),
      new Promise(resolve => {timer = setTimeout(() => resolve(null), 10000);}),
    ]);
    if (typeof reply !== 'string' || reply.length > 4096) return false;
    const result = await openDirectory(key,'oasis7.accounts.issuance.result.v1',reply);
    return body === result && Math.floor(Date.now()/1000) < expires_at_unix;
  } catch {
    return false; // Unknown outcome. Never automatically retry an apply.
  } finally {
    clearTimeout(timer);
  }
}
