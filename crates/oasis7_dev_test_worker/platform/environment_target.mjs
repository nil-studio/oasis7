import {WorkerEntrypoint} from 'cloudflare:workers';

export {default, DevTestAccounts} from './entry.mjs';

// Named Service Binding only. The public fetch handler never routes to this method.
export class AccountDirectory extends WorkerEntrypoint {
  async readDirectory(wire) {
    if (typeof wire !== 'string' || wire.length > 4096) return null;
    const ns = this.env.DEV_TEST_ACCOUNTS;
    const target = ns.get(ns.idFromName('account-service-v1'));
    const res = await target.fetch('https://directory.invalid/_private/account-directory', {
      method: 'POST', body: wire,
    });
    return res.status === 200 ? res.text() : null;
  }
}
