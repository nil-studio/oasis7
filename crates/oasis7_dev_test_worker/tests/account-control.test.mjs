import assert from 'node:assert/strict';
import {test} from 'node:test';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {randomBytes} from 'node:crypto';
import {Miniflare,convertV4MiniflareOptions} from 'miniflare';
import {fingerprint,gateway,issuer,kek,root,site,worker} from './fixtures/account-sites.mjs';
import {openDirectory,sealOperation,signDirectory} from '../platform/environment_rpc.mjs';

const command='oasis7.accounts.control.request.v1', answer='oasis7.accounts.control.result.v1';
const platform='17'.repeat(32), directory='32'.repeat(32);
const now=()=>Math.floor(Date.now()/1000), nonce=()=>randomBytes(32).toString('hex');
const operatorIssuer='https://platform.example.test';
const origin='https://slot1.example.test';
const slot={source:'pool',binding:'ACCOUNT_ENV_SLOT1',worker:'slot1',namespace:'ns-one',origin,
  service_key_sha256:fingerprint(platform)};

// Only this isolated test client can forward fixture messages to named bindings.
const client={
  name:'client',modulesRoot:root,compatibilityDate:'2026-10-25',cf:false,
  serviceBindings:{CONTROL:{name:'slot1',entrypoint:'AccountControl'},
    DIRECTORY:{name:'slot1',entrypoint:'AccountDirectory'}},
  modules:[{type:'ESModule',path:resolve(root,'build/client.mjs'),contents:`
    export default {async fetch(req,env){
      const text=await req.text(),path=new URL(req.url).pathname;
      const value=path==='/control'?await env.CONTROL.control(text):
        path==='/read'?await env.DIRECTORY.readDirectory(text):await env.DIRECTORY.runOperation(text);
      return new Response(value??'',{status:value?200:503});
    }};
  `}],
};

async function runtime(t) {
  const dir=mkdtempSync(resolve(tmpdir(),'oasis7-control-'));
  const jwk={x:'a'.repeat(43),y:'b'.repeat(43)};
  const template=site('slot1',directory,jwk);
  const reader={...template.reader,environment:'',service_id:'service'};
  const until=now()+600;
  const policy={...template.policy,environment:undefined,origin,service_id:'service',
    max_calls:64,expires_at_unix:until,accounts:{},grants:[],credentials:[]};
  const settings={minimum_version:1,versions:{},authority:{slot,service_id:'service',issuer:operatorIssuer,
    revision:1,operators:['operator'],environments:['lab','lab2'],max_calls:64,expires_at_unix:until,keys_ready:true}};
  const proof={gateway,release:'test-release',slot,actor_id:'',revision:1,drained_at:now()-10,unused_until:now()+200};
  let mf;
  t.after(async()=>{await mf?.dispose();rmSync(dir,{recursive:true,force:true});});
  async function deploy(extra={},entry) {
    await mf?.dispose();
    const bindings={ACCOUNT_SITE_AUTHORITY:JSON.stringify(settings),ACCOUNT_PLATFORM_KEY:platform,
      ACCOUNT_DIRECTORY_READER:JSON.stringify(reader),ACCOUNT_DIRECTORY_KEY:directory,
      ACCOUNT_SERVICE_KEK:kek,ACCOUNT_SERVICE_POLICY:JSON.stringify(policy),
      ACCOUNT_SITE_RELEASE:proof.release,ACCOUNT_SITE_CONTROL:JSON.stringify(proof),...extra};
    const target=worker('slot1',bindings,[
      ...(entry?[{type:'ESModule',path:resolve(root,'build/test-slot.mjs'),contents:entry}]:[]),
      ...['environment_target.mjs','entry.mjs'].map(file=>({type:'ESModule',path:resolve(root,'build',file)})),
    ]);
    mf=new Miniflare({...convertV4MiniflareOptions({workers:[client,target]}),
      resourcePersistencePath:dir,unsafeDevRegistryPath:resolve(dir,'registry')});
  }
  await deploy();
  const {DEV_TEST_ACCOUNTS:ns}=await mf.getBindings('slot1');
  proof.actor_id=ns.idFromName('account-service-v1').toString();
  await deploy();
  const send=async(path,wire)=>{
    const resp=await mf.dispatchFetch('https://client.invalid/'+path,{method:'POST',body:wire});
    return resp.ok?resp.text():null;
  };
  async function control(message,key=platform) {
    const reply=await send('control',await signDirectory(key,command,JSON.stringify(message)));
    if(!reply)return null;
    const value=JSON.parse(await openDirectory(key,answer,reply));
    assert.deepEqual(value.message,message);
    return value.outcome;
  }
  async function directoryCall(version,operation) {
    const request={gateway,scope:{issuer,subject:operation?.kind==='export'?'auditor':'writer',environment:'lab',service_id:'service',
      lifecycle_version:version,revision:1,request_id:[...randomBytes(16)],expires_at_unix:now()+20}};
    const reply=operation?
      await send('operation',await sealOperation(directory,JSON.stringify({request,operation}))):
      await send('read',await signDirectory(directory,'oasis7.accounts.directory.read.v1',JSON.stringify(request)));
    if(!reply)return null;
    const result=JSON.parse(await openDirectory(directory,
      operation?'oasis7.accounts.operation.result.v1':'oasis7.accounts.directory.result.v1',reply));
    assert.deepEqual(result.request,request);
    return operation?result.result:result.directory;
  }
  const publicRequest=async(path,options)=> (await mf.getWorker('slot1')).fetch(origin+path,options);
  return {deploy,settings,policy,proof,reader,control,directoryCall,publicRequest,send};
}

function message(version) {
  const action=version===0?{kind:'create',name:'Laboratory',max_calls:23,expires_at_unix:now()+300}:
    {kind:version%2?'stop':'restore'};
  const intent={command:{operation_id:'gw-'+nonce().slice(0,32),environment:'lab',source:'pool',
    expected_version:version,action},issuer:operatorIssuer,subject:'operator',revision:1,
    slot:{...slot},service_id:'service',accepted_at:now()};
  return {kind:'apply',gateway,nonce:nonce(),actor:{issuer:operatorIssuer,subject:'operator',
    revision:1,expires_at_unix:now()+60},record:{intent,outcome:{status:'pending'}},
    checked_at:now(),expires_at_unix:now()+20};
}
function retry(original,kind='apply'){
  return {...original,kind,nonce:nonce(),actor:{...original.actor,expires_at_unix:now()+60},
    checked_at:now(),expires_at_unix:now()+20};
}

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
    export {default, AccountDirectory, AccountControl} from './environment_target.mjs';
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
