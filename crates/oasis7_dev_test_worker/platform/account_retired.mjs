import {DurableObject, WorkerEntrypoint} from 'cloudflare:workers';

// Standalone entry only for a decommissioned, dedicated account Worker.
// Keep the existing class identity without loading any account code or data.
function gone(request) {
  return new Response(request.method === 'HEAD' ? null : 'Gone', {
    status: 410,
    headers: {
      'Cache-Control': 'no-store',
      'Content-Type': 'text/plain; charset=utf-8',
      'Content-Security-Policy': "default-src 'none'; frame-ancestors 'none'",
      'Referrer-Policy': 'no-referrer',
      'X-Content-Type-Options': 'nosniff',
    },
  });
}

export default {fetch: gone};

export class DevTestAccounts extends DurableObject {
  fetch(request) { return gone(request); }
}

// Match the unavailable response of the named Service Binding interfaces.
export class AccountDirectory extends WorkerEntrypoint {
  fetch(request) { return gone(request); }
  readDirectory() { return null; }
  runOperation() { return null; }
}

export class AccountIssuance extends WorkerEntrypoint {
  fetch(request) { return gone(request); }
  issue() { return null; }
}

export class AccountControl extends WorkerEntrypoint {
  fetch(request) { return gone(request); }
  control() { return null; }
}
