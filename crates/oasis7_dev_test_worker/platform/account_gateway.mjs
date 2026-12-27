// Dedicated read-only deployment. The site's default worker and named directory
// service are intentionally absent from the gateway's public module exports.
export {DevTestAccounts} from './index.js';

const identityHeaders = [
  'Cf-Access-Jwt-Assertion', 'Cf-Access-Authenticated-User-Email',
  'Origin', 'Sec-Fetch-Site', 'Accept-Language',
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
function navigationResponse(html, response) {
  const nonce = crypto.randomUUID();
  const headers = new Headers(response.headers);
  headers.delete('Content-Length');
  headers.set('Cache-Control', 'no-store');
  headers.set('Content-Security-Policy', [
    "default-src 'none'", "base-uri 'none'", "frame-ancestors 'none'",
    "form-action 'none'", "style-src 'unsafe-inline'", "script-src 'nonce-" + nonce + "'",
  ].join('; '));
  const guard = `<script nonce="${nonce}">
    addEventListener('pagehide', () => document.body.replaceChildren());
    addEventListener('pageshow', event => { if (event.persisted) location.reload(); });
  </script>`;
  const trimmed = html.trimEnd();
  if (!trimmed.endsWith('</body></html>')) return deny(503);
  return new Response(trimmed.slice(0, -'</body></html>'.length) + guard + '</body></html>', {headers});
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (request.method !== 'GET' || request.body !== null || url.protocol !== 'https:' ||
        request.url !== url.origin + url.pathname ||
        !(url.pathname === '/accounts/admin' ||
          url.pathname.startsWith('/accounts/admin/environments/'))) {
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
      const response = await gateway.fetch(url.origin + '/_private/gateway' + url.pathname,
        {headers, redirect: 'manual'});
      if ([401, 403, 404].includes(response.status)) return response;
      if (response.status !== 200 || !response.headers.get('Content-Type')?.startsWith('text/html'))
        return deny(503);
      return navigationResponse(await response.text(), response);
    } catch {
      return deny(503);
    }
  },
};
