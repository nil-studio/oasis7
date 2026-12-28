// Dedicated management deployment. The site's default worker and named directory
// service are intentionally absent from the gateway's public module exports.
export {DevTestAccounts} from './index.js';

const identityHeaders = [
  'Cf-Access-Jwt-Assertion', 'Cf-Access-Authenticated-User-Email',
  'Origin', 'Sec-Fetch-Site', 'Accept-Language', 'Content-Type',
  'Authorization', // The DO must reject mixed consumer/admin authentication.
];

function deny(status) {
  return new Response(status === 404 ? 'not found' : 'unavailable', {
    status,
    headers: {
      'Cache-Control': 'no-store',
      'Content-Security-Policy': "default-src 'none'; frame-ancestors 'none'",
      'Referrer-Policy': 'no-referrer',
    },
  });
}

// A restored page may come from browser memory without an HTTP cache lookup.
// Discard its contents before suspension and re-enter through Access on restore.
function navigationResponse(html, response, manage, platform) {
  const nonce = crypto.randomUUID();
  const headers = new Headers(response.headers);
  headers.delete('Content-Length');
  headers.set('Cache-Control', 'no-store');
  headers.set('Content-Security-Policy', [
    "default-src 'none'", "base-uri 'none'", "frame-ancestors 'none'",
    manage ? "form-action 'self'" : "form-action 'none'", "style-src 'unsafe-inline'", "script-src 'nonce-" + nonce + "'",
  ].join('; '));
  const guard = `<script nonce="${nonce}">
    addEventListener('pagehide', () => document.body.replaceChildren());
    // Re-enter via GET. A reload of a POST could replay its credentials.
    const resume = ${platform ? "document.querySelector('a[data-lifecycle]')?.pathname" : "null"} ?? location.pathname;
    addEventListener('pageshow', event => { if (event.persisted) location.replace(resume); });
    const receipt = document.getElementById('receipt');
    if (receipt) {
      receipt.hidden = false;
      const field = receipt.querySelector('input');
      receipt.querySelector('button').onclick = () => {
        if (field.reportValidity()) location.assign(location.pathname + '/receipts/' + field.value);
      };
    }
    addEventListener('submit', event => {
      const form = event.target;
      const refs = ['environment', 'account_ref', 'grant_ref', 'caller_id']
        .map(name => form.elements.namedItem(name)?.value).filter(Boolean);
      if (!confirm([form.querySelector('button').textContent, ...refs].join(' · ')))
        event.preventDefault();
    });
  </script>`;
  const trimmed = html.trimEnd();
  if (!trimmed.endsWith('</body></html>')) return deny(503);
  return new Response(trimmed.slice(0, -'</body></html>'.length) + guard + '</body></html>',
    {headers, status:response.status});
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    // Existing read-only installations retain the original directory protocol.
    // The management path still requires Access, site authority and a bound form.
    const manage = env.ACCOUNT_GATEWAY_CSRF_KEY !== undefined;
    const write = request.method === 'POST';
    const enabled = manage && env.ACCOUNT_REGISTRY_INVENTORY !== undefined;
    const collection = url.pathname === '/accounts/admin/environments';
    const platform = enabled && (write
      ? collection || /^\/accounts\/admin\/environments\/[a-z0-9-]{1,64}\/(stop|restore|reconcile)$/.test(url.pathname)
      : request.method === 'GET' && request.body === null &&
        (collection || /^\/accounts\/admin\/environments\/[a-z0-9-]{1,64}\/lifecycle$/.test(url.pathname)));
    const detail = /^\/accounts\/admin\/environments\/[a-z0-9-]{1,64}$/;
    const scopedRead = /^\/accounts\/admin\/environments\/[a-z0-9-]{1,64}\/(export|receipts\/gw-[0-9a-f]{32})$/;
    const read = request.method === 'GET' && request.body === null &&
      (url.pathname === '/accounts/admin' || detail.test(url.pathname) ||
        (manage && scopedRead.test(url.pathname)));
    if (url.protocol !== 'https:' || request.url !== url.origin + url.pathname ||
        !(platform || read || (manage && write && detail.test(url.pathname)))) {
      return deny(404);
    }
    try {
      const headers = new Headers();
      for (const name of identityHeaders) {
        const value = request.headers.get(name);
        if (value !== null) headers.set(name, value);
      }
      const ns = env.DEV_TEST_ACCOUNTS;
      const gateway = ns.get(ns.idFromName('account-gateway-v1'));
      // Rust validates the original public origin, path, signed identity and role.
      const prefix = platform ? '/_private/gateway/platform' : manage ? '/_private/gateway/manage' : '/_private/gateway';
      const response = await gateway.fetch(url.origin + prefix + url.pathname,
        {method:request.method, body:request.body, headers, redirect:'manual'});
      if ([400, 401, 403, 404].includes(response.status)) return response;
      const type = response.headers.get('Content-Type');
      if (manage && read && url.pathname.endsWith('/export') && scopedRead.test(url.pathname)) {
        if (response.status !== 200 || type !== 'application/json') return deny(503);
        const headers = new Headers(response.headers);
        const id = url.pathname.split('/')[4];
        headers.set('Content-Disposition', 'attachment; filename="' + id + '.json"');
        return new Response(response.body,{headers});
      }
      if (![200, 202, 409].includes(response.status) || !type?.startsWith('text/html')) return deny(503);
      return navigationResponse(await response.text(), response, manage, platform);
    } catch {
      return deny(503);
    }
  },
};
