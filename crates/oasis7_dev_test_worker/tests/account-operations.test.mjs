import assert from 'node:assert/strict';
import {test} from 'node:test';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {Miniflare, convertV4MiniflareOptions} from 'miniflare';
import {fixture, root, gateway, issuer, token} from './fixtures/account-sites.mjs';
import {sealOperation, openDirectory, signDirectory} from '../platform/environment_rpc.mjs';

const now = () => Math.floor(Date.now() / 1000);
const replyDomain = 'oasis7.accounts.operation.result.v1';
const kek = '76'.repeat(32);
const material = 'synthetic-private-credential';
const op = n => 'gw-' + n.toString(16).padStart(32,'0');
const lookup = n => ({kind:'receipt', operation_id:op(n)});
const exportDirectory = {kind:'export'};
const adminPath = '/accounts/admin';

// Only this fixture has a test RPC ingress. Neither site exposes private paths.
const caller = `
export default {
  async fetch(req,env) {
    const target = new URL(req.url).pathname === '/one' ? env.ONE : env.TWO;
    const result = await target.runOperation(await req.text());
    return result ? new Response(result) : new Response('', {status:503});
  }
};`;

function site(id, secret, jwk) {
  const entry = fixture({id,service_id:'service-'+id,lifecycle_version:1},secret,'Original '+id,now()+1800);
  entry.reader.subjects = ['writer','reader','auditor'];
  entry.reader.maintainers = ['writer'];
  entry.reader.exporters = ['auditor'];
  entry.policy.admin = {
    access_issuer:issuer, access_audience:'legacy', credential_kek_secret:'ACCOUNT_SERVICE_KEK',
    principals:[{subject:'legacy-user',role:'admin'}],
    public_jwks:[{kty:'EC',kid:'key',alg:'ES256',crv:'P-256',x:jwk.x,y:jwk.y}],
  };
  entry.extraBindings = {ACCOUNT_SERVICE_KEK:kek};
  return entry;
}

async function migrate(mf, entry, jwt) {
  const worker = await mf.getWorker(entry.id);
  const url = entry.origin+adminPath;
  const headers = {'Cf-Access-Jwt-Assertion':jwt};
  const list = await worker.fetch(entry.origin+'/accounts/mcp',{
    method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},
    body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/list',params:{}}),
  });
  assert.equal(list.status,200);
  const html = await (await worker.fetch(url,{headers})).text();
  const csrf = html.match(/name="csrf_token" value="([0-9a-f]{64})"/)?.[1];
  assert.ok(csrf);
  // Use routed HTTP dispatch for Origin-bearing browser requests. The getWorker()
  // RPC proxy has its own Origin policy before the Worker is reached.
  const result = await mf.dispatchFetch(url,{method:'POST',headers:{
    ...headers,Origin:entry.origin,'Sec-Fetch-Site':'same-origin','Content-Type':'application/json',
  },body:JSON.stringify({action:'migrate',csrf_token:csrf,operation_id:'bootstrap',expected_generation:1})});
  assert.equal(result.status,200);
  assert.equal((await result.json()).status,'committed');
  const direct = await worker.fetch(entry.origin+'/_private/account-operation',{method:'POST',body:'test'});
  assert.equal(direct.status,404);
}

test('private site authority authenticates and commits changes without leaking cross-site data',
  {timeout:110000}, async t => {
  const kp = await crypto.subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},true,['sign','verify']);
  const jwk = await crypto.subtle.exportKey('jwk',kp.publicKey);
  const b64 = obj => Buffer.from(JSON.stringify(obj)).toString('base64url');
  const input = b64({alg:'ES256',kid:'key'})+'.'+b64({
    iss:issuer,aud:'legacy',sub:'legacy-user',iat:now()-5,exp:now()+600,
  });
  const sig = await crypto.subtle.sign({name:'ECDSA',hash:'SHA-256'},kp.privateKey,Buffer.from(input));
  const jwt = input+'.'+Buffer.from(sig).toString('base64url');
  const one = site('one','12'.repeat(32),jwk);
  const two = site('two','34'.repeat(32),jwk);
  const persist = mkdtempSync(resolve(tmpdir(),'oasis7-account-operations-'));
  let mf, nonce=0;
  t.after(async()=>{await mf?.dispose();rmSync(persist,{recursive:true,force:true});});
  async function deploy() {
    await mf?.dispose();
    const harness = {
      name:'caller',modulesRoot:root,compatibilityDate:'2026-10-25',
      modules:[{type:'ESModule',path:resolve(root,'build','caller.mjs'),contents:caller}],
      serviceBindings:{
        ONE:{name:'one',entrypoint:'AccountDirectory'},TWO:{name:'two',entrypoint:'AccountDirectory'},
      },
    };
    const targets = [one,two].map(entry=>({...entry.build(),routes:[entry.origin+'/*']}));
    mf = new Miniflare({...convertV4MiniflareOptions({workers:[harness,...targets]}),
      resourcePersistencePath:persist,unsafeDevRegistryPath:resolve(persist,'registry')});
    await mf.ready;
  }
  const change = (number,generation,action,args) => ({kind:'change',change:{
    environment:'one',operation_id:op(number),expected_generation:generation,action,arguments:args,
  }});
  async function pack(operation,subject='writer',entry=one,overrides={}) {
    const request = {gateway,scope:{
      issuer,subject,environment:entry.id,service_id:entry.policy.service_id,
      lifecycle_version:entry.reader.lifecycle_version,revision:entry.reader.revision,
      expires_at_unix:now()+29,request_id:Array(16).fill(++nonce),...overrides,
    }};
    const wire = await sealOperation(entry.secret,JSON.stringify({request,operation}));
    assert.ok(!wire.includes(material));
    return {request,wire};
  }
  async function dispatch(packet,entry=one) {
    const response = await mf.dispatchFetch('https://caller.example.test/'+entry.id,
      {method:'POST',body:packet.wire});
    if (response.status===503) {
      assert.equal(await response.text(),'');
      return null;
    }
    assert.equal(response.status,200);
    const body = await openDirectory(entry.secret,replyDomain,await response.text());
    for (const deny of [token,kek,material,one.secret,two.secret,'ACCOUNT_SERVICE_',jwt,
      'sealed_material','request_digest','record_id','legacy-user','LOCAL_CANARY']) {
      assert.ok(!body.includes(deny));
    }
    const reply = JSON.parse(body);
    assert.deepEqual(reply.request,packet.request);
    return reply.result;
  }
  const run = async (operation,subject,entry,overrides) =>
    dispatch(await pack(operation,subject,entry,overrides),entry);
  // Stop the test Workers and mount only the existing SQLite test harness over
  // the same temporary actor. No storage controls are exposed in a real build.
  async function storage(...commands) {
    await mf.dispose();
    const opts = one.build();
    opts.modules = [
      {type:'ESModule',path:resolve(root,'tests/fixtures/site-store.mjs'),contents:
        "export {default,StoreHarness as DevTestAccounts} from './store.mjs';"},
      ...['tests/fixtures/store.mjs','platform/store.mjs','platform/native.mjs']
        .map(file=>({type:'ESModule',path:resolve(root,file)})),
    ];
    mf = new Miniflare({...convertV4MiniflareOptions(opts),resourcePersistencePath:persist,
      unsafeDevRegistryPath:resolve(persist,'registry')});
    const {DEV_TEST_ACCOUNTS: ns} = await mf.getBindings();
    const stub = ns.get(ns.idFromName('account-service-v1'));
    const values = [];
    for (const command of commands) {
      const response = await stub.fetch('https://fixture.test/',{
        method:'POST',body:JSON.stringify(command),
      });
      assert.equal(response.status,200);
      values.push((await response.json()).value);
    }
    await deploy();
    return values;
  }
  const snapshot = async (entry=one) => (await run(exportDirectory,'auditor',entry)).manifest;
  const mcp = async (args,entry=one) => {
    const response = await mf.dispatchFetch(entry.origin+'/accounts/mcp',{
      method:'POST', headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},
      body:JSON.stringify({jsonrpc:'2.0',id:2,method:'tools/call',
        params:{name:'account_service_call',arguments:args}}),
    });
    assert.equal(response.status,200);
    const text=await response.text();
    assert.ok(!text.includes(material) && !text.includes(kek) && !text.includes(token));
    return JSON.parse(text).result.structuredContent;
  };
  await deploy();
  await migrate(mf,one,jwt);
  await migrate(mf,two,jwt);
  const baseline = await snapshot(two);
  assert.equal(baseline.policy_generation,2);
  assert.equal(baseline.contains_secrets,false);
  assert.deepEqual(baseline.audit,[]);
  assert.equal(baseline.migration_receipt,null);
  assert.equal(await run(exportDirectory,'writer'),null);
  assert.equal(await run(exportDirectory,'reader'),null);
  const rename = change(1,2,'update_alias',{account_ref:'A',alias:'Renamed'});
  for (const subject of ['reader','auditor','outsider']) {
    assert.equal(await run(rename,subject),null);
  }
  for (const bad of [{revision:2},{lifecycle_version:2},{environment:'two'},
    {issuer:'https://other.example.test'},{service_id:'wrong'},{expires_at_unix:now()-1}]) {
    assert.equal(await run(rename,'writer',one,bad),null);
  }
  const packet = await pack(rename);
  assert.equal(await dispatch(packet,two),null);
  assert.equal(await dispatch({wire:packet.wire+'a'}),null);
  assert.equal(await dispatch({wire:await signDirectory(one.secret,
    'oasis7.accounts.directory.read.v1',JSON.stringify(packet.request))}),null);
  assert.equal((await snapshot()).policy_generation,2);
  const committed = await dispatch(packet);
  assert.equal(committed.status,'committed');
  assert.equal(committed.receipt.to_generation,3);
  assert.equal(await dispatch(packet),null);
  await deploy();
  assert.equal(await dispatch(packet),null);
  const same = await run(rename);
  assert.equal(same.status,'already_committed');
  assert.deepEqual(same.receipt,committed.receipt);
  assert.equal((await run(change(1,2,'update_alias',{account_ref:'A',alias:'Other'}))).code,
    'operation_conflict');
  assert.equal((await run(change(2,2,'update_alias',{account_ref:'A',alias:'Outdated'}))).code,
    'version_conflict');
  assert.deepEqual((await run(lookup(1))).receipt,committed.receipt);
  assert.equal((await run(lookup(1),'reader')).receipt,null);
  assert.equal((await run(lookup(1),'writer',two)).receipt,null);

  const create = change(3,3,'create_account',{
    account_ref:'C',account_id:'private-C',provider:'generic',alias:'Added',sealed_material:material,
  });
  // A lost reply can be reconciled only on the original site. Either concurrent
  // RPC may be refused by the actor lock, but at most one can change the ledger.
  const overlap = await Promise.all([run(create),run(create)]);
  assert.equal(overlap.filter(r=>r?.status==='committed').length,1);
  assert.ok(overlap.every(r=>!r || ['already_committed','committed'].includes(r.status)));
  const receipt = (await run(lookup(3))).receipt;
  assert.equal(receipt.to_generation,4);
  assert.deepEqual((await run(create)).receipt,receipt);
  const grant = change(4,4,'upsert_grant',{account_ref:'C',caller_id:'caller',
    grant_ref:'grant-C',expires_at_unix:String(now()+600),enabled:'true'});
  assert.equal((await run(grant)).status,'committed');
  const open = () => mcp({method:'open',grant_ref:'grant-C',expires_at_unix:now()+240});
  const first = await open();
  assert.equal(first.value.usage.used,1);
  const describeFirst = {method:'describe',session_ref:first.value.result.session_ref};
  assert.equal((await mcp(describeFirst,two)).code,'session_unavailable');
  assert.equal((await mcp(describeFirst)).value.result.credential_version,1);
  const rotate = change(5,5,'rotate_credential',{account_ref:'C',sealed_material:material+'-next'});
  assert.equal((await run(rotate)).status,'committed');
  await deploy();
  assert.equal((await run(rotate)).status,'already_committed');
  assert.equal((await mcp(describeFirst)).code,'session_scope_denied');
  const second = await open();
  const describeSecond = {method:'describe',session_ref:second.value.result.session_ref};
  assert.equal((await mcp(describeSecond)).value.result.credential_version,2);
  assert.equal((await run(change(5,5,'rotate_credential',{
    account_ref:'C',sealed_material:'other',
  }))).code,'operation_conflict');
  const revoke = change(6,6,'set_grant_enabled',{grant_ref:'grant-C',enabled:'false'});
  assert.equal((await run(revoke)).status,'committed');
  assert.equal((await mcp(describeSecond)).code,'grant_unavailable');
  assert.equal((await run(change(7,7,'set_account_disabled',{account_ref:'C',disabled:'true'}))).status,
    'committed');
  const enable = change(8,8,'set_account_disabled',{account_ref:'C',disabled:'false'});
  one.extraBindings.ACCOUNT_SERVICE_KEK='43'.repeat(32);
  await deploy();
  assert.equal((await run(enable)).code,'credential_unavailable');
  assert.equal((await snapshot()).policy_generation,8);
  one.extraBindings.ACCOUNT_SERVICE_KEK=kek;
  await deploy();
  assert.equal((await run(enable)).status,'committed');
  assert.equal((await open()).code,'grant_unavailable');
  const directory = await snapshot();
  assert.equal(directory.policy_generation,9);
  assert.equal(directory.directory.accounts.find(a=>a.account_ref==='C').credential_version,2);
  assert.equal(directory.grants.find(g=>g.grant_ref==='grant-C').enabled,false);
  assert.deepEqual(await snapshot(two),baseline);

  const old = await pack(change(9,9,'update_alias',{account_ref:'A',alias:'No'}));
  one.reader.revision=2;
  one.reader.maintainers=[];
  one.reader.exporters=[];
  await deploy();
  assert.equal(await dispatch(old),null);
  assert.equal(await run(change(9,9,'update_alias',{account_ref:'A',alias:'No'})),null);
  assert.equal(await run(exportDirectory,'auditor'),null);
  assert.deepEqual((await run(lookup(3))).receipt,receipt);
  one.reader.subjects=['reader'];
  one.reader.revision=3;
  await deploy();
  assert.equal(await run(lookup(3)),null);
  assert.deepEqual(await snapshot(two),baseline);

  one.reader.revision=4;
  one.reader.subjects=['writer','auditor'];
  one.reader.maintainers=['writer'];
  one.reader.exporters=['auditor'];
  const meta = {op:'load',key:'policy-meta'};
  const marker = {op:'load',key:'__policy_initialized'};
  const [before,initial] = await storage(meta,marker);
  assert.equal(initial,'1');
  assert.equal(JSON.parse(before).generation,9);
  // A conflicting slot must not leave a partial ledger advance or a receipt.
  const collision = change(10,9,'rotate_credential',{account_ref:'C',sealed_material:'collision'});
  assert.equal((await run(collision)).status,'committed');
  const [after] = await storage(meta);
  await storage({op:'meta',old:after,next:before});
  assert.equal(await run(collision),null);
  assert.equal((await run(lookup(10))).receipt,null);
  assert.equal((await snapshot()).policy_generation,9);
  await storage({op:'delete',key:marker.key});
  assert.equal(await run(exportDirectory,'auditor'),null);
  assert.equal(await run(change(11,9,'update_alias',{account_ref:'A',alias:'Forbidden'})),null);
  assert.equal(await run(lookup(3)),null);
  const [unchanged,missing] = await storage(meta,marker);
  assert.ok(unchanged===before);
  assert.equal(missing,'');
  assert.deepEqual(await snapshot(two),baseline);
});
