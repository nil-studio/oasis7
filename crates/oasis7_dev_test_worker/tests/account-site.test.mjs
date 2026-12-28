import assert from 'node:assert/strict';
import {test} from 'node:test';
import {mkdtempSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {Miniflare,convertV4MiniflareOptions} from 'miniflare';
import {openDirectory,sealOperation,signDirectory} from '../platform/environment_rpc.mjs';
import {fingerprint,gateway,issuer,root,token,worker} from './fixtures/account-sites.mjs';

// The worker under test contains no seeding entry point. Only the test actor
// constructor populates empty storage with the exact checked Rust snapshots.
const fixture=JSON.parse(readFileSync(resolve(root,'tests/fixtures/account-site-rows.json')));
const harness=`
import {DevTestAccounts as Actor} from './index.js';
import {commitAccountSite} from '../platform/store.mjs';
export {default} from './entry.mjs';
export class DevTestAccounts extends Actor {
  constructor(ctx,env) {
    super(ctx,env);
    this.state=ctx;
    this.race=env.RACE;
    const db=ctx.storage.sql;
    if (db.exec("SELECT name FROM sqlite_master WHERE name='dev_test_records'").toArray().length) return;
    db.exec("CREATE TABLE dev_test_records(id TEXT PRIMARY KEY, body TEXT NOT NULL)");
    for (const [key,value] of Object.entries(JSON.parse(env.SEED)))
      db.exec("INSERT INTO dev_test_records VALUES(?,?)",key,value);
  }
  async fetch(req) {
    const state=this.state, db=state.storage.sql;
    if(this.race && req.url.endsWith('/accounts/mcp')) {
      const bytes=await req.arrayBuffer(), journal=this.race;
      this.race=null;
      let pulled=false;
      const body=new ReadableStream({pull(controller){
        pulled=true;
        db.exec("UPDATE dev_test_records SET body=? WHERE id='account-site'",journal);
        controller.enqueue(new Uint8Array(bytes));
        controller.close();
      }},{highWaterMark:0});
      const response=await super.fetch(new Request(req.url,{method:'POST',headers:req.headers,body}));
      if (!pulled) throw Error('did not read request');
      return response;
    }
    if(req.url.endsWith('/test-cas')) {
      const {before,after,key,value}=await req.json();
      try {
        commitAccountSite(state,JSON.stringify(before),JSON.stringify(after),key,value);
        return new Response('ok');
      } catch {
        return new Response('conflict',{status:409});
      }
    }
    return super.fetch(req);
  }
}`;
const key='81'.repeat(32);
const origin='https://one.example.test';
const reader={gateway,issuer,revision:1,environment:'lab',service_id:'service',lifecycle_version:1,
  service_key_sha256:fingerprint(key),subjects:['writer'],maintainers:['writer'],enabled:true};
let id=0;
const request=version=>({gateway,scope:{issuer,subject:'writer',revision:1,environment:'lab',
  service_id:'service',lifecycle_version:version,request_id:Array(16).fill(++id),
  expires_at_unix:Math.floor(Date.now()/1000)+25}});

function instance(dir,rows,overrides={}) {
  const bindings={
    SEED:JSON.stringify({'policy-meta':rows.accounts,'__policy_initialized':rows.anchor,
      'account-site':rows.journal,'account-consumers':rows.history}),
    ACCOUNT_SERVICE_ENVIRONMENT:'lab',ACCOUNT_SERVICE_POLICY:fixture.policy,
    ACCOUNT_SERVICE_TOKEN:token,ACCOUNT_SERVICE_MATERIAL:'synthetic-only',
    ACCOUNT_SITE_AUTHORITY:fixture.settings,ACCOUNT_DIRECTORY_READER:JSON.stringify(reader),
    ACCOUNT_DIRECTORY_KEY:key,...overrides,
  };
  for (const name of Object.keys(bindings)) if(bindings[name]===undefined)delete bindings[name];
  const options=worker('bound',bindings,[
    {type:'ESModule',path:resolve(root,'build/seed.mjs'),contents:harness},
    {type:'ESModule',path:resolve(root,'build/entry.mjs')},
    {type:'ESModule',path:resolve(root,'platform/store.mjs')},
  ]);
  return new Miniflare({...convertV4MiniflareOptions(options),resourcePersistencePath:dir,
    unsafeDevRegistryPath:resolve(dir,'registry')});
}

async function rpc(mf,version,operation) {
  const {DEV_TEST_ACCOUNTS:ns}=await mf.getBindings();
  const stub=ns.get(ns.idFromName('account-service-v1'));
  const req=request(version);
  const wire=operation?await sealOperation(key,JSON.stringify({request:req,operation})):
    await signDirectory(key,'oasis7.accounts.directory.read.v1',JSON.stringify(req));
  const res=await stub.fetch('https://directory.invalid/_private/account-'+(operation?'operation':'directory'),
    {method:'POST',body:wire});
  if(!res.ok)return null;
  const domain=operation?'oasis7.accounts.operation.result.v1':'oasis7.accounts.directory.result.v1';
  const msg=JSON.parse(await openDirectory(key,domain,await res.text()));
  assert.deepEqual(msg.request,req);
  return operation?msg.result:msg.directory;
}

function mcp(mf,method='accounts',bearer=token) {
  const body=method==='ping'?{method}:{method:'tools/call',
    params:{name:'account_service_call',arguments:{method}}};
  return mf.dispatchFetch(origin+'/accounts/mcp',{method:'POST',headers:{
    'Content-Type':'application/json',Authorization:'Bearer '+bearer},
    body:JSON.stringify({jsonrpc:'2.0',id:1,...body})});
}

async function list(mf) {
  const res=await mcp(mf);
  assert.equal(res.status,200);
  return (await res.json()).result.structuredContent.value;
}

const update={kind:'change',change:{action:'update_alias',operation_id:'gw-'+'31'.repeat(16),
  expected_generation:4,environment:'lab',arguments:{account_ref:'A',alias:'After restart'}}};

test('bound site persists MCP counters and private writes through actor recreation',async()=>{
  const dir=mkdtempSync(resolve(tmpdir(),'oasis7-site-'));
  let mf=instance(dir,fixture.active);
  try {
    assert.equal((await mcp(mf,'ping')).status,200);
    assert.equal((await mcp(mf,'ping','79'.repeat(32))).status,401);
    assert.equal((await list(mf)).usage.used,1);
    assert.equal((await rpc(mf,1)).policy_generation,4);
    assert.equal(await rpc(mf,3),null);
    assert.equal((await rpc(mf,1,update)).status,'committed');
    await mf.dispose();
    mf=instance(dir,fixture.active);
    assert.equal((await rpc(mf,1,update)).status,'already_committed');
    const result=await list(mf);
    assert.equal(result.usage.used,2);
    assert.equal(result.result.accounts[0].alias,'After restart');
    assert.equal((await mf.dispatchFetch(origin+'/accounts/admin')).status,403);
    assert.equal((await mf.dispatchFetch(origin+'/accounts/admin/export')).status,403);
    assert.equal((await mf.dispatchFetch(origin+'/accounts/admin',{method:'POST'})).status,403);
  } finally { await mf.dispose(); rmSync(dir,{recursive:true,force:true}); }
});

test('stopped site refuses both transports and restoration grants management alone',async()=>{
  for(const mode of ['stopped','restored']) {
    const dir=mkdtempSync(resolve(tmpdir(),'oasis7-site-'));
    const mf=instance(dir,fixture[mode]);
    try{
      for(const method of ['ping','accounts'])assert.notEqual((await mcp(mf,method)).status,200);
      assert.equal(await rpc(mf,1),null);
      assert.equal(await rpc(mf,1,update),null);
      assert.equal((await mf.dispatchFetch(origin+'/accounts/admin/export')).status,403);
      if(mode==='restored'){
        assert.equal((await rpc(mf,3)).policy_generation,4);
        const operation_id='gw-'+'42'.repeat(16);
        const grant={kind:'change',change:{action:'upsert_grant',operation_id,expected_generation:4,
          environment:'lab',arguments:{grant_ref:'new',account_ref:'A',caller_id:'caller',
            enabled:'true',expires_at_unix:'3999999999'}}};
        assert.deepEqual(await rpc(mf,3,grant),{status:'rejected',operation_id,code:'grant_unavailable'});
        assert.equal((await rpc(mf,3,update)).status,'committed');
        assert.notEqual((await mcp(mf)).status,200);
      }else{
        assert.equal(await rpc(mf,2),null);
        assert.equal(await rpc(mf,2,update),null);
      }
    }finally{await mf.dispose();rmSync(dir,{recursive:true,force:true});}
  }
});

test('no fallback on missing components, settings drift or missing authority',async()=>{
  for(const [rows,overrides] of [
    [{...fixture.active,history:''},{}],
    [{...fixture.active,journal:fixture.stopped.journal},{}],
    [fixture.active,{ACCOUNT_SITE_AUTHORITY:undefined}],
    [fixture.active,{ACCOUNT_SITE_AUTHORITY:''}],
    [fixture.active,{ACCOUNT_SITE_AUTHORITY:fixture.settings+' '}],
    [fixture.active,{ACCOUNT_SERVICE_ENVIRONMENT:'lab2'}],
  ]){
    const dir=mkdtempSync(resolve(tmpdir(),'oasis7-site-'));
    const mf=instance(dir,rows,overrides);
    try{
      assert.equal((await mcp(mf,'ping')).status,503);
      assert.equal(await rpc(mf,1),null);
    }finally{await mf.dispose();rmSync(dir,{recursive:true,force:true});}
  }
});

test('legacy paths cannot ignore retained site rows even with the old marker',async()=>{
  const legacy=JSON.parse(fixture.active.accounts);
  delete legacy.dynamic;
  Object.assign(legacy,{version:1,generation:1,grants:{}});
  const old={'__policy_initialized':'1','policy-meta':JSON.stringify(legacy)};
  for(const mixed of [{},{'account-site':fixture.stopped.journal},{'account-consumers':fixture.stopped.history},
      {'account-site':''},{'account-consumers':''}]){
    const dir=mkdtempSync(resolve(tmpdir(),'oasis7-mixed-'));
    const mf=instance(dir,fixture.active,{ACCOUNT_SITE_AUTHORITY:undefined,SEED:JSON.stringify({...old,...mixed})});
    try{
      const clean=Object.keys(mixed).length===0;
      assert.equal((await mcp(mf,'ping')).status,clean?200:503);
      assert.equal(!!(await rpc(mf,1)),clean);
      if(!clean) assert.equal((await mf.dispatchFetch(origin+'/accounts/admin')).status,503);
    }finally{await mf.dispose();rmSync(dir,{recursive:true,force:true});}
  }
});

test('a changed journal during async body read invalidates even a metadata reply',async()=>{
  const dir=mkdtempSync(resolve(tmpdir(),'oasis7-site-race-'));
  const mf=instance(dir,fixture.active,{RACE:fixture.stopped.journal});
  try{
    assert.equal((await mcp(mf,'ping')).status,503);
    assert.equal(await rpc(mf,1),null);
  }finally{await mf.dispose();rmSync(dir,{recursive:true,force:true});}
});

test('site CAS rolls back counters on stale history and immutable vault conflict',async()=>{
  const dir=mkdtempSync(resolve(tmpdir(),'oasis7-site-cas-'));
  const key='acct-cred:'+'37'.repeat(32);
  const before=fixture.active;
  const mf=instance(dir,before,{SEED:JSON.stringify({
    'policy-meta':before.accounts,'__policy_initialized':before.anchor,'account-site':before.journal,
    'account-consumers':before.history,[key]:'existing',
  })});
  try{
    const {DEV_TEST_ACCOUNTS:ns}=await mf.getBindings();
    const cas=body=>ns.get(ns.idFromName('account-service-v1')).fetch('https://test.invalid/test-cas',
      {method:'POST',body:JSON.stringify(body)});
    const after={...before,accounts:'must roll back',anchor:JSON.stringify({...JSON.parse(before.anchor),ledger:'e'.repeat(64)})};
    assert.equal((await cas({before,after,key,value:'new'})).status,409);
    const history='stale';
    assert.equal((await cas({before:{...before,history},after:{...after,history},key:'',value:''})).status,409);
    assert.equal((await list(mf)).usage.used,1);
  }finally{await mf.dispose();rmSync(dir,{recursive:true,force:true});}
});
