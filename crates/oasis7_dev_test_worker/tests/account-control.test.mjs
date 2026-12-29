import assert from 'node:assert/strict';
import {test} from 'node:test';
import {randomBytes} from 'node:crypto';
import {fingerprint,gateway,issuer,kek} from './fixtures/account-sites.mjs';
import {signDirectory} from '../platform/environment_rpc.mjs';
import {runtime,message,retry,command,platform,directory,now,slot} from './fixtures/account-control.mjs';

test('private binding creates an empty directory, stops, restores and recovers the original receipt',async t=>{
  const {control,directoryCall,publicRequest,deploy}=await runtime(t);
  const first=message(0);
  assert.equal(await directoryCall(1),null);
  assert.equal((await publicRequest('/_private/account-control',{method:'POST',
    body:await signDirectory(platform,command,JSON.stringify(first))})).status,404);
  const created=await control(first);
  assert.equal(created?.version,1);
  assert.equal(created.enabled,true);
  assert.equal(await control(first),null);
  assert.deepEqual(await control(retry(first)),created);
  assert.equal((await directoryCall(1)).policy_generation,2);
  const manifest=(await directoryCall(1,{kind:'export'})).manifest;
  assert.equal(manifest.environment,'lab');
  assert.equal(manifest.max_calls,23);
  assert.equal(manifest.expires_at_unix,first.record.intent.command.action.expires_at_unix);
  assert.deepEqual(manifest.grants,[]);
  assert.equal(manifest.migration_receipt,null);
  const stop=message(1);
  const committed=await control(stop);
  assert.equal(committed?.enabled,false);
  assert.equal(committed.version,2);
  await deploy();
  assert.equal(await directoryCall(1),null);
  assert.equal(await directoryCall(2),null);
  assert.equal(await control(stop),null);
  assert.deepEqual(await control(retry(stop,'lookup')),committed);
  assert.equal(await control(message(1)),null);
  const restored=await control(message(2));
  assert.equal(restored?.version,3);
  assert.equal(await directoryCall(1),null);
  assert.equal((await directoryCall(3)).policy_generation,2);
  assert.deepEqual(await control(retry(first,'lookup')),created);
  assert.deepEqual(await control(retry(stop)),committed);
  assert.ok(await directoryCall(3));
  assert.equal((await publicRequest('/accounts/admin')).status,403);
  const mcp=await publicRequest('/accounts/mcp',{method:'POST',headers:{
    'Content-Type':'application/json',Authorization:'Bearer '+directory},
    body:JSON.stringify({jsonrpc:'2.0',id:1,method:'ping'})});
  assert.equal(mcp.status,401);
});

test('wrong service, operator, scope, resource, timestamp and reservation cannot bind',async t=>{
  const {control,directoryCall}=await runtime(t);
  assert.equal(await control(message(0),directory),null);
  for(const corrupt of [
    m=>m.actor.subject='writer', m=>m.actor.revision=2, m=>m.actor.issuer=issuer,
    m=>m.gateway='https://other.example.test', m=>m.actor.expires_at_unix=now()-1,
    m=>m.expires_at_unix=now()-1, m=>m.expires_at_unix=m.checked_at+31,
    m=>m.nonce='0'.repeat(64), m=>m.checked_at=now()+2,
    m=>m.record.intent.subject='writer', m=>m.record.intent.slot.namespace='other',
    m=>m.record.intent.slot.binding='ACCOUNT_ENV_OTHER', m=>m.record.intent.service_id='other',
    m=>m.record.intent.command.environment='unapproved',
    m=>m.record.intent.command.action.max_calls=65,
    m=>m.record.intent.command.action.expires_at_unix=now()+800,
    m=>m.record.outcome={status:'blocked',reason:'site_not_blank'},
    m=>m.record.outcome={status:'blocked',reason:'history_unavailable'},
    m=>m.record.intent.command.extra='no',
  ]){
    const m=message(0);
    corrupt(m);
    assert.equal(await control(m),null,String(corrupt));
  }
  assert.equal(await directoryCall(1),null);
  const valid=message(0);
  assert.equal((await control(valid)).version,1);
  const altered=structuredClone(retry(valid));
  altered.record.intent.command.action.name='Edited';
  assert.equal(await control(altered),null);
  assert.equal(await control({...altered,kind:'lookup'}),null);
  assert.equal((await control(message(1))).enabled,false);
});

test('allocation needs an independent unused lease and a matching drained release and actor',async t=>{
  const {proof,deploy,control}=await runtime(t);
  for (const overrides of [
    {unused_until:now()-1},{unused_until:undefined},{drained_at:0},{drained_at:now()+120},
    {actor_id:'91'.repeat(32)},{revision:2},{slot:{...slot,namespace:'another'}},{release:'prior'},
  ]){
    await deploy({ACCOUNT_SITE_CONTROL:JSON.stringify({...proof,...overrides})});
    assert.equal(await control(message(0)),null);
  }
  for(const change of [{ACCOUNT_DIRECTORY_KEY:platform},{ACCOUNT_SERVICE_KEK:directory},
      {ACCOUNT_SERVICE_KEK:''},{ACCOUNT_SERVICE_ENVIRONMENT:'wrong'}]){
    await deploy(change);
    assert.equal(await control(message(0)),null);
  }
  await deploy();
  assert.equal((await control(message(0))).version,1);
});

test('only one concurrent allocation survives a lost response and restart',async t=>{
  const {control,deploy,send,directoryCall}=await runtime(t);
  const a=message(0),b=message(0);
  b.record.intent.command.environment='lab2';
  // Discard both responses after the transport completed. Only an explicit
  // readback may tell us which request was committed.
  await Promise.all([a,b].map(async msg=>{await send('control',
    await signDirectory(platform,command,JSON.stringify(msg)));}));
  await deploy();
  const results=[];
  for(const m of [a,b]) results.push(await control(retry(m,'lookup')));
  assert.equal(results.filter(r=>r?.version===1).length,1);
  const winner=results[0]?a:b, loser=results[0]?b:a;
  assert.equal(await control(retry(loser)),null);
  assert.equal((await control(retry(winner))).version,1);
  if (winner===a)assert.ok(await directoryCall(1));
  else assert.equal(await directoryCall(1),null);
});

test('control can stop and look up the exact operation without consumer or directory readiness',async t=>{
  const {control,deploy,directoryCall}=await runtime(t);
  const created=message(0);
  const receipt=await control(created);
  assert.equal(receipt.version,1);
  await deploy({ACCOUNT_SERVICE_POLICY:'',ACCOUNT_DIRECTORY_KEY:'',ACCOUNT_SERVICE_KEK:''});
  const stopped=message(1);
  assert.equal((await control(stopped)).version,2);
  assert.deepEqual(await control(retry(created,'lookup')),receipt);
  assert.equal(await control(message(2)),null);
  await deploy();
  assert.equal((await control(message(2))).version,3);
  assert.equal((await directoryCall(3)).policy_generation,2);
});

function inject(sql) {
  return `
    import {DevTestAccounts as Base} from './index.js';
    export {default, AccountDirectory, AccountControl, AccountIssuance} from './environment_target.mjs';
    export class DevTestAccounts extends Base {
      constructor(ctx,env) {
        super(ctx,env);
        const db=ctx.storage.sql;
        ${sql}
      }
    }`;
}

test('preexisting SQL records and damaged control history cannot be initialized as a new site',async t=>{
  const {deploy,control,directoryCall}=await runtime(t);
  await deploy({},inject(`
    db.exec('CREATE TABLE IF NOT EXISTS dev_test_records(id TEXT PRIMARY KEY,body TEXT NOT NULL)');
    db.exec("INSERT INTO dev_test_records VALUES ('acct-cred:old','occupied')");
  `));
  assert.equal(await control(message(0)),null);
  assert.equal(await directoryCall(1),null);
});

test('lost business rows do not erase the permanent control fence',async t=>{
  const {deploy,control,directoryCall}=await runtime(t);
  const m=message(0);
  assert.equal((await control(m)).version,1);
  const stop=message(1);
  assert.equal((await control(stop)).version,2);
  await deploy({},inject("db.exec('DELETE FROM dev_test_records');"));
  assert.equal(await control(message(0)),null);
  assert.equal(await control(retry(m)),null);
  assert.equal(await control(retry(stop,'lookup')),null);
  assert.equal(await directoryCall(1),null);
});

test('cannot confirm a site with unusable directory versions',async t=>{
  const {deploy,reader,control,directoryCall}=await runtime(t);
  for(const override of [{revision:2},{lifecycle_version:3}]){
    await deploy({ACCOUNT_DIRECTORY_READER:JSON.stringify({...reader,...override})});
    assert.equal(await control(message(0)),null);
  }
  await deploy();
  assert.equal((await control(message(0))).version,1);
  assert.ok(await directoryCall(1));
  assert.equal((await control(message(1))).version,2);
  await deploy({ACCOUNT_DIRECTORY_READER:JSON.stringify({...reader,subjects:['reader']})});
  assert.equal(await control(message(2)),null);
  await deploy();
  assert.equal((await control(message(2))).version,3);
  assert.ok(await directoryCall(3));
});

test('a nonempty directory nonce table alone proves prior business occupancy',async t=>{
  const {deploy,control,directoryCall}=await runtime(t);
  assert.equal(await directoryCall(1),null);
  await deploy({},inject(`
    db.exec("INSERT INTO directory_reads VALUES ('prior',12)");
  `));
  assert.equal(await control(message(0)),null);
});

test('an authenticated request stays consumed until its own expiry after the service expires',async t=>{
  const {control}=await runtime(t);
  const first=message(0);
  first.record.intent.command.action.expires_at_unix=now()+3;
  const created=await control(first);
  assert.equal(created?.version,1);
  await new Promise(resolve=>setTimeout(resolve,3200));
  assert.equal(await control(first),null);
  assert.deepEqual(await control(retry(first,'lookup')),created);
  assert.equal((await control(message(1))).version,2);
  assert.equal(await control(message(2)),null);
});

test('rotating directory credentials may not reuse the control key or vault key',async t=>{
  const {deploy,reader,control,send,directoryCall}=await runtime(t);
  assert.equal((await control(message(0))).version,1);
  assert.ok(await directoryCall(1));
  for(const [revision,key] of [[2,platform],[3,kek]]){
    const settings={...reader,revision,service_key_sha256:fingerprint(key)};
    await deploy({ACCOUNT_DIRECTORY_KEY:key,ACCOUNT_DIRECTORY_READER:JSON.stringify(settings)});
    const read={gateway,scope:{issuer,subject:'writer',environment:'lab',service_id:'service',
      lifecycle_version:1,revision,request_id:[...randomBytes(16)],expires_at_unix:now()+20}};
    assert.equal(await send('read',await signDirectory(key,'oasis7.accounts.directory.read.v1',JSON.stringify(read))),null);
  }
});

test('missing directory key cannot undo a higher revocation revision',async t=>{
  const {deploy,reader,control,directoryCall}=await runtime(t);
  assert.equal((await control(message(0))).version,1);
  assert.ok(await directoryCall(1));
  await deploy({ACCOUNT_DIRECTORY_READER:JSON.stringify({...reader,revision:2,subjects:['auditor']}),
    ACCOUNT_DIRECTORY_KEY:''});
  assert.equal(await directoryCall(1),null);
  await deploy();
  assert.equal(await directoryCall(1),null);
  assert.equal((await control(message(1))).version,2);
});

for(const table of ['directory_reads','directory_fence','both']){
  test('missing '+table+' after binding prevents automatic repair or false restoration',async t=>{
    const {deploy,control,directoryCall}=await runtime(t);
    const create=message(0);
    const receipt=await control(create);
    assert.equal(receipt.version,1);
    assert.ok(await directoryCall(1));
    const tables=table==='both'?['directory_reads','directory_fence']:[table];
    await deploy({},inject(tables.map(name=>'db.exec("DROP TABLE '+name+'");').join('')));
    assert.equal((await control(message(1))).version,2);
    assert.equal(await control(message(2)),null);
    assert.deepEqual(await control(retry(create,'lookup')),receipt);
  });
}
