import {WorkerEntrypoint} from 'cloudflare:workers';

export {default, DevTestAccounts} from './entry.mjs';

// Named Service Binding only. The public fetch handler never routes to this method.
export class AccountDirectory extends WorkerEntrypoint {
  async readDirectory(wire) {
    if (typeof wire !== 'string' || wire.length > 4096) return null;
    return send(this.env, 'account-directory', wire);
  }
  async runOperation(wire) {
    if (typeof wire !== 'string' || wire.length > 65657) return null;
    return send(this.env, 'account-operation', wire);
  }
}

// Only the platform gateway receives this distinct named binding.
export class AccountControl extends WorkerEntrypoint {
  async control(wire) {
    if (typeof wire !== 'string' || wire.length > 16384) return null;
    return send(this.env, 'account-control', wire);
  }
}

// Provision this binding only for an independent operator, never the gateway.
export class AccountIssuance extends WorkerEntrypoint {
  async issue(wire) {
    if (typeof wire !== 'string' || wire.length > 4096) return null;
    return send(this.env, 'account-issuance', wire);
  }
}

async function send(env, path, wire) {
  const ns = env.DEV_TEST_ACCOUNTS;
  const target = ns.get(ns.idFromName('account-service-v1'));
  const res = await target.fetch('https://directory.invalid/_private/' + path, {
    method: 'POST', body: wire,
  });
  return res.status === 200 ? res.text() : null;
}
