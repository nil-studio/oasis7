import assert from 'node:assert/strict';
import {test} from 'node:test';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {Miniflare, convertV4MiniflareOptions} from 'miniflare';
import {issuer, migrate, root, site, token} from './fixtures/account-sites.mjs';

const options = {modulesRoot:root, compatibilityDate:'2026-10-25', cf:false};
const actorName = 'account-service-v1';
const peerToken = '87'.repeat(32);
const retired = {type:'ESModule', path:resolve(root, 'platform/account_retired.mjs')};

// Test-only reader runs separately, never in the deployed denial module.
const observer = {type:'ESModule', path:resolve(root, 'observer.mjs'), contents:`
  import {DurableObject} from 'cloudflare:workers';
  export class DevTestAccounts extends DurableObject {
    async fetch() {
      const rows = this.ctx.storage.sql.exec('SELECT id, body FROM dev_test_records ORDER BY id').toArray();
      const bytes = new TextEncoder().encode(JSON.stringify(rows));
      const digest = await crypto.subtle.digest('SHA-256', bytes);
      return Response.json({count:rows.length, digest:Array.from(new Uint8Array(digest))});
    }
  }
  export default {fetch(){return new Response(null, {status:404});}};
`};

const client = {
  ...options, name:'client',
  serviceBindings:{
    DIRECTORY:{name:'test',entrypoint:'AccountDirectory'},
    ISSUE:{name:'test',entrypoint:'AccountIssuance'},
    CONTROL:{name:'test',entrypoint:'AccountControl'},
  },
  modules:[{type:'ESModule', path:resolve(root, 'client.mjs'), contents:`
    export default {async fetch(req, env) {
      const wire = await req.text();
      return Response.json([
        (await env.DIRECTORY.fetch(req.url)).status === 410,
        (await env.CONTROL.fetch(req.url)).status === 410,
        await env.DIRECTORY.readDirectory(wire) === null,
        await env.DIRECTORY.runOperation(wire) === null,
        await env.CONTROL.control(wire) === null,
        await env.ISSUE.issue(wire) === null,
      ]);
    }};
  `}],
};

function request(args, bearer = token) {
  return {method:'POST', headers:{Authorization:'Bearer '+bearer,'Content-Type':'application/json'},
    body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/call',
      params:{name:'account_service_call',arguments:args}})};
}

async function gone(response, head = false) {
  assert.equal(response.status, 410);
  assert.equal(response.headers.get('location'), null);
  assert.equal(response.headers.get('cache-control'), 'no-store');
  assert.equal(await response.text(), head ? '' : 'Gone');
}

test('retiring an occupied account Worker closes public, direct and named paths without changing records or peers', async t => {
  const dir = mkdtempSync(resolve(tmpdir(),'oasis7-retired-'));
  const expiry = Math.floor(Date.now()/1000)+1200;
  const pair = await crypto.subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},true,['sign','verify']);
  const jwk = await crypto.subtle.exportKey('jwk',pair.publicKey);
  const b64 = data => Buffer.from(JSON.stringify(data)).toString('base64url');
  const input = b64({alg:'ES256',kid:'key'})+'.'+b64({
    iss:issuer,aud:'legacy',sub:'legacy-user',iat:expiry-1205,exp:expiry-600,
  });
  const sig = await crypto.subtle.sign({name:'ECDSA',hash:'SHA-256'},pair.privateKey,Buffer.from(input));
  const jwt = input+'.'+Buffer.from(sig).toString('base64url');
  const headers = {'Cf-Access-Jwt-Assertion':jwt};
  const old = site('test','12'.repeat(32),jwk), peer = site('production','34'.repeat(32),jwk);
  peer.extraBindings.ACCOUNT_SERVICE_TOKEN = peerToken;
  peer.policy.admin.access_audience = 'peer-only';
  const admin = old.origin+'/accounts/admin';
  let mf;
  t.after(async () => {await mf?.dispose(); rmSync(dir,{recursive:true,force:true});});

  async function deploy(entry) {
    await mf?.dispose();
    const target = {...old.build(),routes:[old.origin+"/*"]};
    if (entry) {
      target.modules = [entry];
      target.bindings = {};
    }
    const workers = [target, peer.build()];
    if (entry === retired) workers.push(client);
    mf = new Miniflare({...convertV4MiniflareOptions({workers}),
      resourcePersistencePath:dir, unsafeDevRegistryPath:resolve(dir,'registry')});
    const ns = (await mf.getBindings(old.id)).DEV_TEST_ACCOUNTS;
    return ns.get(ns.idFromName(actorName));
  }

  async function call(site, args) {
    const worker = await mf.getWorker(site.id);
    const response = await worker.fetch(site.origin+'/accounts/mcp',request(args,site === peer ? peerToken : token));
    assert.equal(response.status,200);
    const result = (await response.json()).result.structuredContent;
    assert.equal(result.status,'ok');
    return result.value;
  }

  async function snapshot() {
    const actor = await deploy(observer);
    const data = await (await actor.fetch(old.origin)).json();
    assert.ok(data.count > 1);
    return data;
  }

  await deploy();
  // Establish an occupied dynamic directory and a working admin export before retirement.
  await migrate(mf,old,jwt);
  const exported = await mf.dispatchFetch(admin+'/export',{headers});
  assert.equal(exported.status,200);
  await exported.arrayBuffer();
  const open = {method:'open',grant_ref:'grant-A',expires_at_unix:expiry-300};
  const describe = async site => ({method:'describe',session_ref:(await call(site,open)).result.session_ref});
  const original = await describe(old), other = await describe(peer);
  assert.equal((await call(old,original)).result.account_ref,'A');
  assert.equal((await call(peer,other)).usage.used,2);
  const before = await snapshot();

  for (const used of [3,4]) {
    const actor = await deploy(retired);
    const worker = await mf.getWorker(old.id);
    await gone(await mf.dispatchFetch(admin,{headers}));
    await gone(await mf.dispatchFetch(admin+'/export',{headers}));
    for (const path of ['/','/skill','/SKILL.md','/accounts/admin','/accounts/admin/export','/unknown']) {
      await gone(await worker.fetch(old.origin+path));
    }
    await gone(await worker.fetch(old.origin+'/SKILL.md',{method:'HEAD'}),true);
    for (const args of [original,open,{method:'accounts'}]) {
      await gone(await worker.fetch(old.origin+'/accounts/mcp',request(args)));
    }
    for (const path of ['/accounts/admin','/accounts/mcp','/mcp','/_private/account-directory',
      '/_private/account-operation','/_private/account-control','/_private/account-issuance']) {
      await gone(await worker.fetch(old.origin+path,request(original)));
      const origin = path.startsWith('/_private/') ? 'https://directory.invalid' : old.origin;
      await gone(await actor.fetch(origin+path,request(original)));
    }
    const rpc = await (await mf.getWorker('client')).fetch(old.origin,request(original));
    assert.deepEqual(await rpc.json(),[true,true,true,true,true,true]);
    const otherWorker = await mf.getWorker(peer.id);
    assert.equal((await otherWorker.fetch(peer.origin+'/accounts/mcp',request(original))).status,401);
    const denied = await otherWorker.fetch(peer.origin+'/accounts/admin/export',{headers});
    assert.ok([401,403].includes(denied.status));
    const active = await call(peer,other);
    assert.equal(active.result.account_ref,'A');
    assert.equal(active.usage.used,used);
  }
  assert.deepEqual(await snapshot(),before);
});
