import assert from 'node:assert/strict';
import {test} from 'node:test';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {Miniflare, convertV4MiniflareOptions} from 'miniflare';
const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const token = '81'.repeat(32), kek = '92'.repeat(32);
const canary = 'STATIC_SECRET_CANARY_DO_NOT_LEAK', sealed = 'SEALED_CREDENTIAL_CANARY_DO_NOT_LEAK';
const now = () => Math.floor(Date.now() / 1000);
const b64u = b => Buffer.from(b).toString('base64url');
async function signJwt(priv, claims, kid = 'k1') {
  const inp = `${b64u(JSON.stringify({alg: 'ES256', kid, typ: 'JWT'}))}.${b64u(JSON.stringify(claims))}`;
  const sig = await crypto.subtle.sign({name: 'ECDSA', hash: 'SHA-256'}, priv, new TextEncoder().encode(inp));
  return `${inp}.${b64u(new Uint8Array(sig))}`;
}
test('online account directory cutover, Access JWS + CSRF boundary, and sealed vault preserve zero-outbound DO authority', {timeout: 120000}, async () => {
  const kp = await crypto.subtle.generateKey({name: 'ECDSA', namedCurve: 'P-256'}, true, ['sign', 'verify']);
  const rogue = await crypto.subtle.generateKey({name: 'ECDSA', namedCurve: 'P-256'}, true, ['sign', 'verify']);
  const pub = await crypto.subtle.exportKey('jwk', kp.publicKey);
  const origin = 'https://worker.example.test', iss = 'https://team.cloudflareaccess.com', aud = 'oasis7-accounts-admin-aud';
  let outbound = 0, p = {
    version: 1, generation: 1, service_id: 'standalone-admin-test', origin, environment: 'test',
    expires_at_unix: now() + 1800, max_calls: 60,
    credentials: [{caller_id: 'caller', token_secret: 'ACCOUNT_SERVICE_TOKEN', expires_at_unix: now() + 1700, revoked: false}],
    accounts: {
      A: {alias: 'Alpha', account_id: 'id-A', provider: 'generic', environment: 'test', credential_secret: 'ACCOUNT_SERVICE_A', credential_version: 1, disabled: false},
      B: {alias: 'Beta', account_id: 'id-B', provider: 'oasis7', environment: 'test', credential_secret: 'ACCOUNT_SERVICE_B', credential_version: 1, disabled: false},
    },
    grants: [{grant_ref: 'grant-A', caller_id: 'caller', account_ref: 'A', authorization_version: 1, expires_at_unix: now() + 1600, enabled: true}],
    admin: {
      access_issuer: iss, access_audience: aud, credential_kek_secret: 'ACCOUNT_SERVICE_KEK',
      principals: [{subject: 'sub-ops-1', email: 'ops@oasis7.example', role: 'admin'}],
      public_jwks: [{kty: 'EC', kid: 'k1', alg: 'ES256', crv: 'P-256', x: pub.x, y: pub.y, use: 'sig'}],
    },
  };
  const persist = mkdtempSync(resolve(tmpdir(), 'oasis7-account-admin-'));
  const make = () => new Miniflare({...convertV4MiniflareOptions({
    name: 'account-service', modulesRoot: root, compatibilityDate: '2026-10-25', cf: false,
    modules: [{type: 'ESModule', path: resolve(root, 'build/entry.mjs')}, {type: 'ESModule', path: resolve(root, 'build/index.js')}, {type: 'CompiledWasm', path: resolve(root, 'build/index_bg.wasm')}],
    durableObjects: {DEV_TEST_ACCOUNTS: {className: 'DevTestAccounts', useSQLite: true}},
    bindings: {ACCOUNT_SERVICE_ENVIRONMENT: 'test', ACCOUNT_SERVICE_POLICY: JSON.stringify(p), ACCOUNT_SERVICE_TOKEN: token, ACCOUNT_SERVICE_A: canary, ACCOUNT_SERVICE_B: canary, ACCOUNT_SERVICE_KEK: kek},
    outboundService: () => { outbound++; throw Error('outbound forbidden'); },
  }), resourcePersistencePath: persist, unsafeDevRegistryPath: resolve(persist, 'registry')});
  let mf = make();
  const replace = async () => { await mf.dispose(); mf = make(); };
  const adminJwt = (extra = {}, key = kp.privateKey) => signJwt(key, {iss, aud, iat: now() - 5, exp: now() + 600, sub: 'sub-ops-1', email: 'ops@oasis7.example', ...extra});
  const mcp = async args => {
    const r = await mf.dispatchFetch(`${origin}/accounts/mcp`, {method: 'POST', headers: {'Content-Type': 'application/json', Authorization: `Bearer ${token}`}, body: JSON.stringify({jsonrpc: '2.0', id: 1, method: 'tools/call', params: {name: 'account_service_call', arguments: args}})});
    assert.equal(r.status, 200); const t = await r.text(); assertNoLeak(t); return JSON.parse(t).result.structuredContent;
  };
  const getCsrf = html => html.match(/name="csrf_token" value="([0-9a-f]{64})"/)?.[1];
  let activeSession = '';
  const assertNoLeak = t => { for (const s of [canary, sealed, kek, token, 'ACCOUNT_SERVICE_A', 'ACCOUNT_SERVICE_KEK']) assert.ok(!t.includes(s)); if (activeSession) assert.ok(!t.includes(activeSession)); };
  try {
    const jwt = await adminJwt();
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`)).status, 401);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {Authorization: `Bearer ${token}`}})).status, 401);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {Authorization: `Bearer ${token}`, 'Cf-Access-Jwt-Assertion': jwt}})).status, 401);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {'Cf-Access-Jwt-Assertion': await adminJwt({}, rogue.privateKey)}})).status, 401);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {'Cf-Access-Jwt-Assertion': jwt, 'Cf-Access-Authenticated-User-Email': 'spoof@oasis7.example'}})).status, 401);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {'Cf-Access-Jwt-Assertion': await adminJwt({sub: 'other', email: 'other@oasis7.example'})}})).status, 403);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {'Cf-Access-Jwt-Assertion': jwt, 'Sec-Fetch-Site': 'cross-site'}})).status, 403);
    const preGet = await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {'Cf-Access-Jwt-Assertion': jwt}});
    assert.equal(preGet.status, 200); assert.ok(preGet.headers.get('Content-Security-Policy').includes("default-src 'none'"));
    // Native navigation POSTs suppress Origin under no-referrer, unlike dispatchFetch.
    assert.equal(preGet.headers.get('Referrer-Policy'), 'same-origin');
    const returned = await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {
      'Cf-Access-Jwt-Assertion': jwt, 'Sec-Fetch-Site': 'cross-site', Accept: 'text/html,application/xhtml+xml',
    }});
    assert.equal(returned.status, 403);
    const landing = await returned.text();
    assert.match(landing, /href="\/accounts\/admin"/);
    assert.doesNotMatch(landing, /csrf_token|<form|Alpha|op-migrate/);
    assertNoLeak(landing);
    const preHtml = await preGet.text(); assertNoLeak(preHtml);
    const preMig = await mf.dispatchFetch(`${origin}/accounts/admin`, {method: 'POST', headers: {'Cf-Access-Jwt-Assertion': jwt, Origin: origin, 'Content-Type': 'application/json'}, body: JSON.stringify({csrf_token: getCsrf(preHtml), action: 'migrate', operation_id: 'op-preinit', expected_generation: 1})});
    assert.equal(preMig.status, 409); assert.equal((await preMig.json()).code, 'migration_source_state_missing');
    const openA = await mcp({method: 'open', grant_ref: 'grant-A', expires_at_unix: now() + 900});
    const sessionA = openA.value.result.session_ref;
    const initHtml = await (await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {'Cf-Access-Jwt-Assertion': jwt}})).text();
    const csrf = getCsrf(initHtml); assert.ok(csrf);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {method: 'POST', headers: {'Cf-Access-Jwt-Assertion': jwt, 'Content-Type': 'application/json'}, body: JSON.stringify({csrf_token: csrf, action: 'migrate', operation_id: 'op-mig-1', expected_generation: 1})})).status, 403);
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {method: 'POST', headers: {'Cf-Access-Jwt-Assertion': jwt, Origin: origin, 'Content-Type': 'application/json'}, body: JSON.stringify({csrf_token: '00'.repeat(32), action: 'migrate', operation_id: 'op-mig-1', expected_generation: 1})})).status, 403);
    const postAdmin = async (body, asForm = false) => mf.dispatchFetch(`${origin}/accounts/admin`, {
      method: 'POST',
      headers: {'Cf-Access-Jwt-Assertion': jwt, Origin: origin, 'Sec-Fetch-Site': 'same-origin', 'Content-Type': asForm ? 'application/x-www-form-urlencoded' : 'application/json'},
      body: asForm ? new URLSearchParams(body).toString() : JSON.stringify(body),
    });
    const opaque = await mf.dispatchFetch(`${origin}/accounts/admin`, {
      method: 'POST',
      headers: {'Cf-Access-Jwt-Assertion': jwt, Origin: 'null', 'Sec-Fetch-Site': 'same-origin', 'Content-Type': 'application/x-www-form-urlencoded'},
      body: new URLSearchParams({csrf_token: csrf, action: 'migrate', operation_id: 'op-null', expected_generation: '1'}).toString(),
    });
    assert.equal(opaque.status, 403);
    assert.equal((await opaque.json()).code, 'origin_denied');
    const mig = await postAdmin({csrf_token: csrf, action: 'migrate', operation_id: 'op-mig-1', expected_generation: '1'}, true);
    assert.equal(mig.headers.get('Referrer-Policy'), 'same-origin');
    assert.equal(mig.status, 200); const migHtml = await mig.text(); activeSession = sessionA; assertNoLeak(migHtml); assert.ok(migHtml.includes('DO 动态目录'));
    const migRetry = await (await postAdmin({csrf_token: csrf, action: 'migrate', operation_id: 'op-mig-1', expected_generation: 1})).json();
    assert.equal(migRetry.status, 'already_committed');
    assert.equal((await postAdmin({csrf_token: csrf, action: 'update_alias', operation_id: 'op-mig-1', expected_generation: 2, account_ref: 'A', alias: 'X'})).status, 409);
    await replace();
    assert.equal((await mcp({method: 'describe', session_ref: sessionA})).value.usage.used, 2);
    assert.equal((await postAdmin({csrf_token: csrf, action: 'create_account', operation_id: 'op-env-bad', expected_generation: 2, account_ref: 'P', account_id: 'id-P', alias: 'Prod', provider: 'oasis7', environment: 'production', sealed_material: sealed})).status, 400);
    const cCreate = await (await postAdmin({csrf_token: csrf, action: 'create_account', operation_id: 'op-c-1', expected_generation: 2, account_ref: 'C', account_id: 'id-C', alias: 'Charlie', provider: 'oasis7', environment: 'test', sealed_material: sealed})).json();
    assert.equal(cCreate.status, 'committed'); assert.equal(cCreate.policy_generation, 3);
    const gCreate = await (await postAdmin({csrf_token: csrf, action: 'upsert_grant', operation_id: 'op-g-1', expected_generation: 3, grant_ref: 'grant-C', caller_id: 'caller', account_ref: 'C', expires_at_unix: now() + 1200, enabled: true})).json();
    assert.equal(gCreate.policy_generation, 4);
    activeSession = '';
    const openC1 = (await mcp({method: 'open', grant_ref: 'grant-C', expires_at_unix: now() + 600})).value.result.session_ref;
    activeSession = openC1;
    assert.equal((await postAdmin({csrf_token: csrf, action: 'update_alias', operation_id: 'op-a-stale', expected_generation: 3, account_ref: 'A', alias: 'Alpha2'})).status, 409);
    assert.equal((await postAdmin({csrf_token: csrf, action: 'update_alias', operation_id: 'op-a-2', expected_generation: 4, account_ref: 'A', alias: 'Alpha2'})).status, 200);
    activeSession = '';
    assert.equal((await mcp({method: 'describe', session_ref: sessionA})).value.result.alias, 'Alpha2');
    assert.equal((await postAdmin({csrf_token: csrf, action: 'rotate_credential', operation_id: 'op-rot-c', expected_generation: 5, account_ref: 'C', sealed_material: `${sealed}-v2`})).status, 200);
    assert.equal((await mcp({method: 'describe', session_ref: openC1})).code, 'session_scope_denied');
    const openC2 = (await mcp({method: 'open', grant_ref: 'grant-C', expires_at_unix: now() + 600})).value.result.session_ref;
    assert.equal((await mcp({method: 'describe', session_ref: openC2})).value.result.credential_version, 2);
    assert.equal((await postAdmin({csrf_token: csrf, action: 'set_account_disabled', operation_id: 'op-dis-c', expected_generation: 6, account_ref: 'C', disabled: true})).status, 200);
    assert.equal((await mcp({method: 'describe', session_ref: openC2})).code, 'grant_unavailable');
    assert.equal((await postAdmin({csrf_token: csrf, action: 'set_account_disabled', operation_id: 'op-en-c', expected_generation: 7, account_ref: 'C', disabled: false})).status, 200);
    assert.equal((await mcp({method: 'describe', session_ref: openC2})).code, 'session_scope_denied');
    activeSession = sessionA;
    const expResp = await mf.dispatchFetch(`${origin}/accounts/admin/export`, {headers: {'Cf-Access-Jwt-Assertion': jwt}});
    assert.equal(expResp.headers.get('Referrer-Policy'), 'no-referrer');
    const expText = await expResp.text(); assertNoLeak(expText);
    const manifest = JSON.parse(expText); assert.equal(manifest.directory_mode, 'dynamic'); assert.equal(manifest.contains_secrets, false); assert.equal(manifest.directory.accounts.length, 3);
    const enHtml = await (await mf.dispatchFetch(`${origin}/accounts/admin?lang=en&receipt=op-rot-c`, {headers: {'Cf-Access-Jwt-Assertion': jwt}})).text();
    assertNoLeak(enHtml); assert.ok(enHtml.includes('Receipt lookup: committed'));
    p.generation = 2; await replace();
    assert.equal((await mf.dispatchFetch(`${origin}/accounts/admin`, {headers: {'Cf-Access-Jwt-Assertion': jwt}})).status, 503);
    p.accounts = {}; p.grants = []; await replace();
    const afterPlat = await (await mf.dispatchFetch(`${origin}/accounts/admin/export`, {headers: {'Cf-Access-Jwt-Assertion': jwt}})).json();
    assert.equal(afterPlat.platform_generation, 2); assert.equal(afterPlat.directory.accounts.length, 3);
    assert.equal(outbound, 0);
  } finally { await mf.dispose(); rmSync(persist, {recursive: true, force: true}); }
});
