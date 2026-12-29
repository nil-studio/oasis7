import {confirmIssuance} from '../platform/account_operator.mjs';
import {issuanceDigest} from '../platform/environment_rpc.mjs';
import {gatewayBrowser} from './fixtures/account-browser.mjs';
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {randomBytes} from 'node:crypto';
import {Miniflare,convertV4MiniflareOptions} from 'miniflare';
import {fingerprint,gateway,issuer,kek,root,site,worker} from './fixtures/account-sites.mjs';

const now=()=>Math.floor(Date.now()/1000);
const index='/accounts/admin', privatePath='/_private/gateway/registry';
const moduleFile=file=>({type:'ESModule',path:resolve(root,'build',file)});

// Bypass HTTP ingress only in the test module. The actual gateway must
// still reject both the internal path and guesses under /accounts/admin.
const harness=`
import gateway from './account_gateway.mjs';
import {DevTestAccounts as Base} from './account_gateway.mjs';
export class DevTestAccounts extends Base {
  constructor(ctx,env){
    super(ctx,env);
    if(env.TEST_DAMAGE)ctx.storage.sql.exec(env.TEST_DAMAGE);
  }
}
export default {fetch(req,env){
  const url=new URL(req.url);
  if(url.pathname!=='/test')return gateway.fetch(req,env);
  const ns=env.DEV_TEST_ACCOUNTS;
  return ns.get(ns.idFromName('account-gateway-v1')).fetch(url.origin+'/_private/gateway/registry',req);
}};`;

const relay=`
import {WorkerEntrypoint} from 'cloudflare:workers';
import {openDirectory,signDirectory} from '../platform/environment_rpc.mjs';
export class AccountDirectory extends WorkerEntrypoint {
  async runOperation(wire){
    const result=await this.env.TARGET.runOperation(wire);
    if(result)await fetch('https://hold.invalid/');
    return result;
  }
}
export class AccountControl extends WorkerEntrypoint {
  async control(wire){
    const {TARGET,KEY,MODE}=this.env;
    const request=JSON.parse(await openDirectory(KEY,'oasis7.accounts.control.request.v1',wire));
    if(MODE==='lookup-only' && request.kind!=='lookup')return null;
    if(MODE==='offline')return null;
    const result=await TARGET.control(wire);
    if(!result||MODE==='lookup-only'||request.kind==='preflight')return result;
    if(MODE==='timeout')await new Promise(resolve=>setTimeout(resolve,5500));
    if(MODE==='lost' || (MODE==='browser' && request.kind==='apply' &&
        request.record.intent.command.action.kind==='stop'))return null;
    const domain='oasis7.accounts.control.result.v1';
    const reply=JSON.parse(await openDirectory(KEY,domain,result));
    if(MODE==='nonce')reply.message.nonce='91'.repeat(32);
    if(MODE==='target')reply.message.record.intent.slot.worker='slot2';
    if(MODE==='version')reply.outcome.version+=1;
    return signDirectory(KEY,domain,JSON.stringify(reply));
  }
}
export default {fetch(){return new Response('',{status:404});}};`;

function submit(environment='lab',version=0){
  return {kind:'submit',revision:1,command:{
    environment,source:'pool',operation_id:'gw-'+randomBytes(16).toString('hex'),expected_version:version,
    action:version===0?{kind:'create',name:'Lab '+environment,max_calls:23,expires_at_unix:now()+300}:
      {kind:version%2?'stop':'restore'},
  }};
}
function lookup({command:{environment,operation_id}},revision=1){
  return {kind:'lookup',revision,environment,operation_id};
}
async function setup(t,consumers={},replacements=[]){
  const dir=mkdtempSync(resolve(tmpdir(),'oasis7-registry-'));
  const pair=await crypto.subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},true,['sign','verify']);
  const jwk=await crypto.subtle.exportKey('jwk',pair.publicKey);
  const audience='gateway-audience';
  async function identity(sub,aud=audience,expiry=now()+600){
    const b64=v=>Buffer.from(JSON.stringify(v)).toString('base64url');
    const input=b64({alg:'ES256',kid:'key'})+'.'+b64({iss:issuer,aud,sub,iat:now()-100,exp:expiry});
    const sig=await crypto.subtle.sign({name:'ECDSA',hash:'SHA-256'},pair.privateKey,Buffer.from(input));
    return input+'.'+Buffer.from(sig).toString('base64url');
  }
  const tokens={};
  for(const sub of ['operator','writer','reader'])tokens[sub]=await identity(sub);
  tokens.expired=await identity('operator',audience,now()-1);
  tokens.other=await identity('other');
  tokens.legacy=await identity('operator','legacy');
  const source={id:'pool',service_id:'service',operators:['operator'],environments:['lab','lab2','lab3'],
    max_calls:64,expires_at_unix:now()+600};
  const sources=replacements.length?replacements.map((environment,i)=>({
    ...source,id:'source'+(i+1),service_id:'fresh-'+environment,environments:[environment],
    operators:['operator','other'],replacement:{environment,operator:'operator',retired_worker:'old-'+environment,
      retired_namespace:'legacy-'+environment,retired_origin:'https://old-'+environment+'.example.test',
      retired_service_id:'retired-'+environment},
  })):[source];
  const slots=[],directories={},targets=[],services={},keys={},proofs=[];
  for(const i of replacements.length?sources.map((_,i)=>i+1):[1,2]){
    const current=replacements.length?sources[i-1]:source;
    const {service_id}=current;
    const name='slot'+i, binding='ACCOUNT_ENV_SLOT'+i;
    const key=('1'+i).repeat(32),control=('2'+i).repeat(32);
    const template=site(name,key,jwk);
    const slot={source:current.id,binding,worker:name,namespace:'ns-'+i,origin:template.origin,
      service_key_sha256:fingerprint(control)};
    slots.push(slot);
    const reader={...template.reader,service_id,environment:''};
    const policy={...template.policy,environment:undefined,service_id,credentials:[],grants:[],
      accounts:{},max_calls:64,expires_at_unix:source.expires_at_unix};
    const settings={minimum_version:1,versions:{},authority:{slot,service_id,issuer,revision:1,
      replacement:current.replacement,operators:current.operators,environments:current.environments,max_calls:64,
      expires_at_unix:source.expires_at_unix,keys_ready:true}};
    const proof={gateway,release:'test-release',slot,actor_id:'',revision:1,drained_at:now()-10,unused_until:now()+200};
    proofs.push(proof);
    targets.push(()=>worker(name,{
      ACCOUNT_SITE_AUTHORITY:JSON.stringify(settings),ACCOUNT_PLATFORM_KEY:control,
      ACCOUNT_DIRECTORY_READER:JSON.stringify(reader),ACCOUNT_DIRECTORY_KEY:key,
      ACCOUNT_SERVICE_KEK:kek,ACCOUNT_SERVICE_POLICY:JSON.stringify(policy),
      ...consumers[i],ACCOUNT_SITE_RELEASE:proof.release,ACCOUNT_SITE_CONTROL:JSON.stringify(proof),
    },['environment_target.mjs','entry.mjs'].map(moduleFile)));
    keys[binding+'_KEY']=key;
    keys[binding+'_CONTROL_KEY']=control;
    directories[binding]={service_key_sha256:fingerprint(key),
      members:i===1?{writer:'maintainer'}:{reader:'reader'},exporters:[]};
    services[binding]={name,entrypoint:'AccountDirectory'};
    services[binding+'_CONTROL']={name:i===1?'relay':name,entrypoint:'AccountControl'};
  }
  const trust={access_issuer:issuer,access_audience:audience,
    public_jwks:site('template','31'.repeat(32),jwk).policy.admin.public_jwks,
    principals:['writer','reader','operator','other'].map(subject=>({subject,role:'admin'}))};
  const proof={actor_id:'',revision:'1',unused_until:now()+200};
  let mf;
  let arrived=0;
  const ready=Promise.withResolvers(),release=Promise.withResolvers();
  const held=[1,2].map(i=>({name:'held'+i,modulesRoot:root,compatibilityDate:'2026-10-25',
    modules:[{...moduleFile('held.mjs'),contents:relay},{type:'ESModule',path:resolve(root,'platform','environment_rpc.mjs')}],
    serviceBindings:{TARGET:{name:'slot'+i,entrypoint:'AccountDirectory'}},
    outboundService:async()=>{
      if(++arrived===2)ready.resolve();
      await release.promise;
      return new Response('');
    }}));
  t.after(async()=>{await mf?.dispose();rmSync(dir,{recursive:true,force:true});});
  async function deploy(mode='',revision=1,extra={},skip=false){
    await mf?.dispose();
    const routes={...services};
    if(mode==='missing')delete routes.ACCOUNT_ENV_SLOT1_CONTROL;
    if(mode==='hold')for(const i of [1,2])routes['ACCOUNT_ENV_SLOT'+i]={name:'held'+i,entrypoint:'AccountDirectory'};
    const stub=worker('gateway',{
      ACCOUNT_GATEWAY_CATALOG:JSON.stringify({origin:gateway,issuer,audience,revision,environments:[]}),
      ACCOUNT_GATEWAY_TRUST:JSON.stringify(trust),ACCOUNT_GATEWAY_REVISION:String(revision),
      ACCOUNT_GATEWAY_CSRF_KEY:'65'.repeat(32),...keys,...(skip?{}:{
        ACCOUNT_REGISTRY_INVENTORY:JSON.stringify({revision,sources,slots}),
        ACCOUNT_REGISTRY_DIRECTORIES:JSON.stringify(directories),
        ACCOUNT_REGISTRY_BOOTSTRAP:JSON.stringify(proof),
      }),...extra,
    },[...(['browser','cutover'].includes(mode)?[]:[{...moduleFile('harness.mjs'),contents:harness}]),moduleFile('account_gateway.mjs')],routes);
    const proxy={name:'relay',modulesRoot:root,compatibilityDate:'2026-10-25',
      modules:[{...moduleFile('relay.mjs'),contents:relay},
        {type:'ESModule',path:resolve(root,'platform','environment_rpc.mjs')}],
      bindings:{KEY:keys.ACCOUNT_ENV_SLOT1_CONTROL_KEY,MODE:mode},
      serviceBindings:{TARGET:{name:'slot1',entrypoint:'AccountControl'}}};
    const operators=Object.keys(consumers).filter(id=>consumers[id].ACCOUNT_ISSUANCE_KEY).map(id=>({
      name:'operator'+id,modulesRoot:root,compatibilityDate:'2026-10-25',
      serviceBindings:{TARGET:{name:'slot'+id,entrypoint:'AccountIssuance'}},
      modules:[{...moduleFile('operator.mjs'),contents:`
        export default {async fetch(req,env){
          return new Response(await env.TARGET.issue(await req.text()));
        }};
      `}],
    }));
    const sites=targets.map(f=>f());
    if(mode==='cutover'){
      sites.forEach((site,i)=>{site.routes=[slots[i].origin+'/*'];});
      sites.push({name:'retired',modulesRoot:root,compatibilityDate:'2026-10-25',
        routes:sources.map(source=>source.replacement.retired_origin+'/*'),
        modules:[{type:'ESModule',path:resolve(root,'platform/account_retired.mjs')}],
        outboundService:()=>{throw Error('retired site must not forward');}});
    }
    mf=new Miniflare({...convertV4MiniflareOptions({workers:[stub,...sites,proxy,...operators,...(mode==='hold'?held:[])]}),
      resourcePersistencePath:dir,unsafeDevRegistryPath:resolve(dir,'registry')});
  }
  await deploy();
  for(const p of [proof,...proofs]){
    const ns=(await mf.getBindings(p.slot?.worker??'gateway')).DEV_TEST_ACCOUNTS;
    p.actor_id=ns.idFromName(p.slot?'account-service-v1':'account-gateway-v1').toString();
  }
  async function request(body,who='operator',path='/test',extra={}){
    const headers={'Cf-Access-Jwt-Assertion':tokens[who],Origin:gateway,'Sec-Fetch-Site':'same-origin',
      'Content-Type':'application/json',...extra};
    const res=await mf.dispatchFetch(gateway+path,{headers,...(body?{method:'POST',body:JSON.stringify(body)}:{})});
    const text=await res.text();
    assert.doesNotMatch(text,/ACCOUNT_ENV_|ns-1|slot1|slot2|actor_id|service_key|control_key/i);
    return {status:res.status,text};
  }
  async function action(body,status=200,who,extra){
    const res=await request(body,who,'/test',extra);
    assert.equal(res.status,status,res.text);
    if(status<300)return JSON.parse(res.text);
  }
  async function page(who='writer',path=index,status=200){
    const res=await request(null,who,path);
    assert.equal(res.status,status,res.text.slice(0,80));
    return res.text;
  }
  async function platform(path,status=200,body,who='operator',extra={}){
    const headers={'Cf-Access-Jwt-Assertion':tokens[who],Origin:gateway,'Sec-Fetch-Site':'same-origin',
      'Content-Type':'application/x-www-form-urlencoded','Accept-Language':'zh-CN',...extra};
    const res=await mf.dispatchFetch(gateway+path,{headers,...(body?{method:'POST',
      body:typeof body==='string'?body:new URLSearchParams(body).toString()}:{})});
    const text=await res.text();
    assert.equal(res.status,status,text.slice(0,110));
    assert.equal(res.headers.get('Cache-Control'),'no-store');
    assert.doesNotMatch(text,/ACCOUNT_ENV_|ns-1|slot1|slot2|actor_id|service_key|control_key|<script(?! nonce=)|eyJhbGci/i);
    return text;
  }
  async function stage(i,generation,token,until,mode=''){
    const key=('a'+i).repeat(32);
    const metadata=JSON.stringify({generation,issuer_key_sha256:fingerprint(key),versions:{caller:generation-1},
      credentials:[{caller_id:'caller',token_secret:'ACCOUNT_SERVICE_CONSUMER_A',expires_at_unix:until,revoked:false}]});
    consumers[i]={...consumers[i],ACCOUNT_SITE_CONSUMERS:metadata,ACCOUNT_SERVICE_CONSUMER_A:token,ACCOUNT_ISSUANCE_KEY:key};
    await deploy(mode);
    return async lifecycle_version=>{
      const operator=await mf.getWorker('operator'+i);
      const binding={issue:async body=>(await operator.fetch('https://operator.invalid/',{method:'POST',body})).text()};
      const {actor_id,release,revision}=proofs[i-1];
      assert.equal(revision,1);
      assert.equal(await confirmIssuance({ACCOUNT_ISSUANCE:binding,ACCOUNT_ISSUANCE_KEY:key},'apply',{
        environment:replacements[i-1]??(i===1?'lab':'lab2'),
        service_id:(replacements.length?sources[i-1]:source).service_id,
        actor_id,release,revision,lifecycle_version,
        generation,settings_sha256:await issuanceDigest(metadata),
      }),true);
    };
  }
  return {stage,dispatch:(...args)=>mf.dispatchFetch(...args),deploy,request,action,page,proof,source,sources,directories,ready,release,platform,proofs,
    getWorker:name=>mf.getWorker(name),
    browser:run=>gatewayBrowser(mf,tokens.operator,dir,(context,login,posts)=>
      run(context,subject=>login(tokens[subject]),posts))};
}

test('only authorized private reservations create sites, with independent live directory grants',async t=>{
  const {deploy,request,action,page,proof}=await setup(t);
  const create=submit();
  await action(create,503); // No first-use attestation for this actor yet.
  await deploy();
  for(const path of [privatePath,index+'/registry'])assert.equal((await request(create,'operator',path)).status,404);
  await action(create,403,'writer');
  await action(create,401,'legacy');
  await action(create,403,'operator',{Origin:'https://other.example.test'});
  await action(create,401,'operator',{Authorization:'Bearer consumer'});
  await action({...create,slot:'slot2'},400);
  await action({...create,revision:2},403);
  const other=submit();
  const race=await Promise.all([request(create),request(other)]);
  assert.deepEqual(race.map(r=>r.status).sort(),[200,400],JSON.stringify(race));
  const first=race[0].status===200?create:other;
  assert.deepEqual(await action(first),{environment:'lab',operation_id:first.command.operation_id,
    phase:'active',confirmed_version:1});
  assert.equal((await action(submit('lab2'))).phase,'active');
  await action(submit('lab3'),400);
  assert.match(await page(),/Lab lab/);
  assert.doesNotMatch(await page(),/Lab lab2/);
  assert.match(await page('reader'),/Lab lab2/);
  assert.doesNotMatch(await page('operator'),/Lab lab/);
  const detail=index+'/environments/lab';
  await page('operator',detail,404);
  await page('writer',detail);
  await page('reader',detail+'2');
  proof.unused_until=now()-1;
  await deploy('lost');
  const stop=submit('lab',1);
  assert.equal((await action(stop,202)).phase,'stopping');
  await page('writer',detail,503);
  await page('reader',detail+'2');
  await action(submit('lab',2),400);
  await deploy('lookup-only');
  assert.equal((await action(stop)).confirmed_version,2);
  await page('writer',detail,503);
  await deploy();
  assert.equal((await action(submit('lab',2))).confirmed_version,3);
  await page('writer',detail);
  assert.equal((await action(lookup(first))).confirmed_version,1);
});

test('timeouts and mismatched signed replies never publish an unconfirmed site',async t=>{
  const {deploy,action,page}=await setup(t);
  await deploy('timeout');
  const create=submit();
  assert.equal((await action(create,202)).phase,'preparing');
  for(const mode of ['target','nonce','version']){
    await deploy(mode);
    assert.equal((await action(lookup(create),202)).confirmed_version,null);
    assert.doesNotMatch(await page(),/Lab lab/);
    await action(submit(),400);
  }
  await deploy('lookup-only');
  assert.equal((await action(create)).confirmed_version,1);
  await page('writer',index+'/environments/lab');
});

test('reservations survive restart, lost requests never trigger a second apply, and policy cannot roll back',async t=>{
  const {deploy,action,page,source}=await setup(t);
  const create=submit();
  await deploy('offline');
  await action(create,202);
  await deploy();
  await action(create,202);
  await action(lookup(create),202);
  await action(submit(),400);
  assert.equal((await action(submit('lab2'))).phase,'active');
  source.operators=[];
  await deploy('',2);
  await action(lookup(create,2),403);
  await action(lookup(create),403);
  await deploy('',1);
  await page('reader',index,503);
  await deploy('',3,{},true);
  await page('reader',index,503);
});

test('local preflight errors cannot consume an operation or leave a live site stopping',async t=>{
  const {deploy,action,page}=await setup(t);
  const create=submit(),stop=submit('lab',1);
  await deploy('missing');
  await action(create,503);
  for(const extra of [{ACCOUNT_ENV_SLOT1_CONTROL_KEY:''},{ACCOUNT_ENV_SLOT1_KEY:''},
      {ACCOUNT_ENV_SLOT1_CONTROL_KEY:'44'.repeat(32)},{ACCOUNT_GATEWAY_CSRF_KEY:'21'.repeat(32)}]){
    await deploy('',1,extra);
    await action(create,503);
    await action(lookup(create),403);
  }
  await deploy();
  assert.equal((await action(create)).confirmed_version,1);
  await deploy('',1,{ACCOUNT_ENV_SLOT1_CONTROL_KEY:''});
  await action(stop,503);
  await page('writer',index+'/environments/lab');
  await deploy('',1,{ACCOUNT_ENV_SLOT1_KEY:''});
  assert.equal((await action(stop)).confirmed_version,2);
});

test('only the stopped site loses its in-flight directory response',{timeout:15000},async t=>{
  const {deploy,action,request,ready,release}=await setup(t);
  await deploy('hold');
  await action(submit());
  await action(submit('lab2'));
  const detail=index+'/environments/lab';
  const results=Promise.all([request(null,'writer',detail),request(null,'reader',detail+'2')]);
  try{
    await Promise.race([ready.promise,results.then(()=>assert.fail('responses were not held'))]);
    assert.equal((await action(submit('lab',1))).phase,'disabled');
  }finally{release.resolve();}
  assert.deepEqual((await results).map(r=>r.status),[503,200]);
});

for(const damage of ['DROP TABLE account_registry','DROP TABLE directory_fence',
    "UPDATE account_registry SET image='{}'","UPDATE directory_fence SET registry_head=NULL"]){
  test('the first-use proof cannot repair damaged history after '+damage,async t=>{
    const {deploy,action,page}=await setup(t);
    await deploy();
    await action(submit());
    await deploy('',1,{TEST_DAMAGE:damage});
    await page('writer',index,503);
    await deploy();
    await action(submit('lab2'),503);
  });
}

const collection=index+'/environments', lab=collection+'/lab', detail=lab+'/lifecycle';
function fields(html,path,action){
  const form=html.match(/<form method="post" action="([^"]+)"[^>]*>([\s\S]*?)<\/form>/);
  assert.equal(form?.[1],path);
  const data=Object.fromEntries([...form[2].matchAll(/type="hidden" name="(\w+)" value="([^"]+)"/g)].map(m=>[m[1],m[2]]));
  assert.equal(data.action,action);
  assert.match(data.csrf_token,/^[a-f0-9]{64}$/);
  assert.match(data.operation_id,/^gw-[a-f0-9]{32}$/);
  return data;
}
function createFields(html){
  return {...fields(html,collection,'create'),name:'Sky <lab> & sea',max_calls:21,expires_at_unix:now()+300};
}

test('public gateway platform forms complete the bilingual lifecycle and show only environment audit data',async t=>{
  const {deploy,platform,page,request}=await setup(t);
  await deploy();
  assert.match(await page('operator'),/Manage environments/);
  assert.doesNotMatch(await page('writer'),/Manage environments/);
  for(const path of [lab+'/stop',lab+'/reconcile',lab+'/restore',collection+'/',detail+'/',collection+'/lab%2Flifecycle']){
    assert.equal((await request(null,'operator',path)).status,404);
  }
  for(const path of [detail,lab+'/export',privatePath,collection+'/lab/apply']){
    assert.equal((await request({},'operator',path)).status,404);
  }
  assert.equal((await request(null,'operator','/_private/gateway/platform'+detail)).status,404);
  assert.match(await platform(collection),/选择环境/);
  const initial=await platform(detail);
  assert.match(initial,/每个调用者的调用上限/);
  const create=createFields(initial);
  const created=await platform(collection,200,create);
  assert.match(created,/Sky &lt;lab&gt; &amp; sea/);
  assert.match(created,/操作已确认/);
  assert.match(created,/0 → 1/);
  assert.match(created,/环境操作记录/);
  assert.doesNotMatch(created,/Sky <lab>|name="account_ref"|name="grant_ref"/);
  await page('operator',lab,404);
  await page('writer',lab);
  const stop={...fields(created,lab+'/stop','stop'),confirm_environment:'lab'};
  await platform(collection,400,create);
  await platform(lab+'/stop',400,{...stop,confirm_environment:'lab2'});
  await platform(lab+'/restore',400,stop);
  await platform(lab+'/stop',400,{...stop,expected_version:'2'});
  await deploy('lost');
  const pending=await platform(lab+'/stop',202,stop);
  assert.match(pending,/直连消费可能仍然可用/);
  assert.doesNotMatch(pending,/操作已确认|name="confirm_environment"/);
  await page('writer',lab,503);
  const check=fields(pending,lab+'/reconcile','reconcile');
  assert.equal(check.operation_id,stop.operation_id);
  await platform(lab+'/reconcile',400,{...check,operation_id:create.operation_id});
  await deploy('lookup-only');
  const stopped=await platform(lab+'/reconcile',200,check,'operator',{'Accept-Language':'en'});
  assert.match(stopped,/new credentials and grants/);
  assert.match(stopped,/1 → 2/);
  const restore={...fields(stopped,lab+'/restore','restore'),confirm_environment:'lab'};
  await deploy();
  const active=await platform(lab+'/restore',200,restore);
  assert.match(active,/2 → 3/);
  for(const form of [create,stop,restore])assert.ok(active.includes(form.operation_id));
  assert.ok(active.includes(issuer));
  assert.match(active,/operator/);
  await platform(lab+'/stop',400,stop);
  await page('writer',lab);
});

test('forms reject foreign identity, version, origin, selectors, self-grants and budget expansion',async t=>{
  const {deploy,platform,source,sources}=await setup(t);
  source.operators.push('other');
  sources.push({...source,id:'restricted-pool',service_id:'restricted-service',operators:['reader'],environments:['secret-lab']});
  await deploy();
  assert.doesNotMatch(await platform(collection),/secret-lab|restricted-pool|restricted-service/);
  assert.doesNotMatch(await platform(collection,200,null,'reader'),/\/lab\/lifecycle/);
  const unknown=await platform(collection+'/absent/lifecycle',404);
  assert.equal(await platform(collection+'/secret-lab/lifecycle',404),unknown);
  assert.equal(await platform(detail,404,null,'reader'),unknown);
  await platform(detail,404,null,'writer');
  await platform(detail,401,null,'expired');
  await platform(detail,401,null,'legacy');
  await platform(detail+'?environment=lab2',404);
  const create=createFields(await platform(detail));
  await platform(collection,403,create,'other');
  await platform(collection,404,create,'writer');
  await platform(collection,401,create,'expired');
  await platform(collection,403,create,'operator',{Origin:'null'});
  await platform(collection,403,create,'operator',{'Sec-Fetch-Site':'cross-site'});
  await platform(collection,401,create,'operator',{Authorization:'Bearer consumer'});
  await platform(collection,400,create,'operator',{'Content-Type':'application/json'});
  await platform(collection,400,new URLSearchParams(create).toString()+'&environment=lab');
  await platform(collection,403,{...create,environment:'lab2'});
  await platform(collection,403,{...create,operation_id:'gw-'+'3'.repeat(32)});
  await platform(collection,403,{...create,csrf_token:'0'.repeat(64)});
  for(const change of [{role:'admin'},{members:'operator'},{source:'restricted-pool'},{binding:'CUSTOM'},
      {max_calls:65},{max_calls:'02'},{expires_at_unix:source.expires_at_unix+1},
      {expires_at_unix:now()},{name:'   '},{action:'restore'}]){
    await platform(collection,400,{...create,...change});
  }
  await deploy('',2);
  await platform(collection,403,create);
  const updated=createFields(await platform(detail));
  source.operators=[];
  await deploy('',3);
  await platform(detail,404);
  await platform(collection,404,updated);
});

test('an unacknowledged creation has audit and readback only, and revoked access cannot see it',async t=>{
  const {deploy,platform,page,source}=await setup(t);
  await deploy('offline');
  const create=createFields(await platform(detail));
  const pending=await platform(collection,202,create);
  assert.match(pending,/准备中/);
  const check=fields(pending,lab+'/reconcile','reconcile');
  assert.equal(check.operation_id,create.operation_id);
  assert.doesNotMatch(await page(),/Sky/);
  await deploy();
  assert.match(await platform(lab+'/reconcile',202,check),/核对原操作/);
  assert.doesNotMatch(await platform(detail),/name="max_calls"/);
  source.operators=[];
  await deploy('',2);
  await platform(lab+'/reconcile',404,check);
  assert.doesNotMatch(await platform(detail,404),/Sky|operator|gw-/);
});

test('capacity and expired sources suppress creation and shared control keys suppress forms',async t=>{
  const {deploy,platform,source,sources,action}=await setup(t);
  sources.push({...source,id:'retired',environments:['old'],expires_at_unix:now()-1});
  await deploy();
  assert.match(await platform(collection+'/old/lifecycle'),/来源已过期/);
  await action(submit());
  await action(submit('lab2'));
  const full=await platform(collection+'/lab3/lifecycle');
  assert.match(full,/暂无空闲资源/);
  assert.doesNotMatch(full,/<form/);
  await deploy('',1,{ACCOUNT_GATEWAY_CSRF_KEY:'21'.repeat(32)});
  await platform(detail,503);
});

if(process.env.OASIS7_ACCOUNT_BROWSER_TEST==='1'){
  test('Chrome exercises the deployed gateway module across two isolated sites',{timeout:75000},async t=>{
    const {deploy,browser}=await setup(t);
    await deploy('browser');
    await browser(async(context,login,posts)=>{
      const tab=await context.newPage();
      const visit=async(path,status=200)=>{
        const res=await tab.goto(gateway+path);
        assert.equal(res.status(),status,path);
      };
      const text=async()=>tab.locator('body').innerText();
      const submitForm=async(form,values,id,status=200)=>{
        for(const [name,value] of Object.entries(values))await form.locator('[name="'+name+'"]').fill(String(value));
        const before=posts();
        let dialog='';
        tab.once('dialog',async d=>{dialog=d.message();await d.accept();});
        const [res]=await Promise.all([
          tab.waitForResponse(r=>r.request().method()==='POST'),form.locator('button').click(),
        ]);
        await tab.waitForLoadState();
        assert.equal(res.status(),status,await text());
        assert.ok(dialog.includes(id) && !dialog.includes('chrome-test-material'));
        assert.equal(posts(),before+1);
        assert.ok(!(await tab.content()).includes('chrome-test-material'));
      };
      for(const id of ['lab','lab2']){
        await visit(index);
        await tab.getByRole('link',{name:'环境管理'}).click();
        await tab.locator('a[href="'+collection+'/'+id+'/lifecycle"]').click();
        await submitForm(tab.locator('form'),{name:'Browser '+id,max_calls:12,expires_at_unix:now()+220},id);
        assert.match(await text(),/操作已确认/);
        assert.match(await text(),/0 → 1/);
      }
      await visit(lab,404);
      login('writer');
      await visit(index);
      assert.doesNotMatch(await text(),/环境管理|Browser lab2/);
      await tab.locator('a[href="'+lab+'"]').click();
      const card=tab.locator('details').filter({has:tab.locator('input[value="create_account"]')});
      await card.locator('summary').click();
      await submitForm(card,{account_ref:'browser-a',account_id:'id-a',alias:'登记甲',provider:'generic',
        sealed_material:'chrome-test-material'},'lab');
      await visit(lab);
      assert.match(await text(),/登记甲/);
      login('operator');
      await visit(detail);
      await submitForm(tab.locator('form'),{confirm_environment:'lab'},'lab',202);
      assert.match(await text(),/直连消费可能仍然可用/);
      const before=posts();
      await tab.evaluate(()=>window.dispatchEvent(new PageTransitionEvent('pageshow',{persisted:true})));
      await tab.waitForURL(gateway+detail);
      assert.equal(posts(),before);
      await submitForm(tab.locator('form'),{},'lab');
      assert.match(await text(),/1 → 2/);
      login('writer');
      await visit(lab,503);
      login('reader');
      await visit(lab+'2');
      assert.match(await text(),/Browser lab2/);
      assert.doesNotMatch(await text(),/登记甲|browser-a/);
      login('operator');
      await visit(detail);
      await submitForm(tab.locator('form'),{confirm_environment:'lab'},'lab');
      assert.match(await text(),/2 → 3/);
      assert.equal(await tab.locator('tbody tr').count(),3);
      login('writer');
      await visit(lab);
      assert.match(await text(),/登记甲/);
      await visit(detail,404);
      assert.equal(posts(),6);
      console.log('Chrome lifecycle, registration, receipt recovery, isolation and directory preservation passed');
    });
  });
}

test('independent issuance and replacement keep both sites on one live gateway revision',async t=>{
  const consumers={};
  const {deploy,action,page,platform,proofs,getWorker,stage}=await setup(t,consumers);
  await deploy();
  for(const id of ['lab','lab2'])assert.equal((await action(submit(id))).phase,'active');
  const until=now()+240;
  const token='81'.repeat(32);
  await (await stage(1,2,token,until))(1);
  async function write(name,values){
    const html=await page('writer',lab);
    const form=[...html.matchAll(/<form [^>]+>([\s\S]*?)<\/form>/g)]
      .find(m=>m[1].includes('name="action" value="'+name+'"'));
    const hidden=Object.fromEntries([...form[1].matchAll(/type="hidden" name="(\w+)" value="([^"]+)"/g)]
      .map(m=>[m[1],m[2]]));
    assert.match(await platform(lab,200,{...hidden,...values},'writer'),/已提交/);
  }
  await write('create_account',{account_ref:'A',account_id:'id-a',alias:'Alice',provider:'generic',
    sealed_material:'synthetic-material'});
  await write('upsert_grant',{caller_id:'caller',grant_ref:'grant-a',account_ref:'A',expires_at_unix:until-5});
  async function call(args){
    const worker=await getWorker('slot1');
    const res=await worker.fetch(proofs[0].slot.origin+'/accounts/mcp',{method:'POST',
      headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},
      body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'account_service_call',arguments:args}})});
    assert.equal(res.status,200);
    return (await res.json()).result.structuredContent.value;
  }
  const {session_ref}= (await call({method:'open',grant_ref:'grant-a',expires_at_unix:until-30})).result;
  const second=await stage(2,2,'82'.repeat(32),until);
  assert.equal((await action(submit('lab2',1))).confirmed_version,2);
  assert.equal((await action(submit('lab2',2))).confirmed_version,3);
  await second(3);
  assert.equal((await call({method:'describe',session_ref})).usage.used,2);
  assert.equal((await action(submit('lab2',3))).confirmed_version,4);
  const replace=await stage(2,3,'83'.repeat(32),until);
  assert.equal((await action(submit('lab2',4))).confirmed_version,5);
  await replace(5);
  await page('reader',lab+'2');
  assert.match(await page('writer',lab),/Alice/);
  assert.equal((await call({method:'describe',session_ref})).usage.used,3);
  assert.equal((await action(submit('lab',1))).confirmed_version,2);
});

const reserved=['test','technical-preview-b1','production'];
function approval(id,changes={}){
  return {ACCOUNT_REPLACEMENT_APPROVAL:JSON.stringify({
    environment:id,service_id:'fresh-'+id,receipt:randomBytes(32).toString('hex'),
    retired_at:now()-10,approved_at:now()-5,until:now()+120,
    max_calls:19,expires_at_unix:now()+240,...changes,
  })};
}

test('only a confirmed operator initializes each reserved ID on its own empty site',async t=>{
  const releases={};
  const {deploy,page,platform,action,request}=await setup(t,releases,reserved);
  await deploy();
  const path=id=>collection+'/'+id;
  for(const [i,id] of reserved.entries()){
    const route=path(id)+'/lifecycle';
    await platform(route,404);
    const permit=approval(id);
    releases[i+1]=permit;
    await deploy('',1,permit);
    const html=await platform(route);
    assert.match(html,/初始化空目录/);
    assert.doesNotMatch(html,/name="name"|name="max_calls"|name="expires_at_unix"|legacy-|retired-|old-/);
    const form={...fields(html,collection,'initialize'),confirm_environment:id};
    await platform(route,404,null,'other');
    await platform(collection,404,form,'other');
    await platform(collection,400,{...form,action:'create'});
    await platform(collection,400,{...form,confirm_environment:'lab'});
    await platform(collection,400,{...form,max_calls:'20'});
    const forged=submit(id);
    forged.command.source='source'+(i+1);
    forged.command.operation_id=form.operation_id;
    forged.command.action={kind:'create',name:id,max_calls:19,
      expires_at_unix:JSON.parse(permit.ACCOUNT_REPLACEMENT_APPROVAL).expires_at_unix};
    await action(forged,400);
    await action({...forged,kind:'initialize'},400);
    assert.equal((await request({},'operator','/_private/gateway/registry')).status,404);
    const result=await platform(collection,200,form);
    assert.match(result,/操作已确认/);
    assert.match(result,/0 → 1/);
    assert.match(result,/初始化空目录/);
    await platform(collection,400,form);
    delete releases[i+1];
    await deploy();
    assert.match(await platform(route),/已启用/);
    assert.match(await page(i?'reader':'writer',path(id)),new RegExp(id));
    await page('writer',path('test'));
  }
  for(const id of reserved){
    const url=path(id),html=await platform(url+'/lifecycle');
    const stop={...fields(html,url+'/stop','stop'),confirm_environment:id};
    const stopped=await platform(url+'/stop',200,stop);
    assert.match(stopped,/已停用/);
    const restore={...fields(stopped,url+'/restore','restore'),confirm_environment:id};
    assert.match(await platform(url+'/restore',200,restore),/2 → 3/);
  }
});

test('approval mismatch fails before reservation and a lost reply stays recoverable after withdrawal',async t=>{
  const releases={};
  const {deploy,platform,page,proofs}=await setup(t,releases,reserved);
  const url=collection+'/test';
  const detail=url+'/lifecycle';
  for(const bad of [{until:now()},{until:now()+20},{approved_at:now()+5},{retired_at:now()+3},
    {receipt:'00'.repeat(32)},{service_id:'retired-test'},{max_calls:65}]){
    await deploy('',1,approval('test',bad));
    await platform(detail,404);
  }
  const permit=approval('test');
  await deploy('',1,permit);
  const form={...fields(await platform(detail),collection,'initialize'),confirm_environment:'test'};
  await platform(collection,503,form);
  releases[1]=approval('test');
  await deploy('',1,permit);
  await platform(collection,503,form);
  releases[1]=permit;
  const unused=proofs[0].unused_until;
  proofs[0].unused_until=now()+5;
  await deploy('',1,permit);
  await platform(collection,503,form);
  proofs[0].unused_until=unused;
  await deploy('lost',1,permit);
  const pending=await platform(collection,202,form);
  const check=fields(pending,url+'/reconcile','reconcile');
  assert.equal(check.operation_id,form.operation_id);
  delete releases[1];
  await deploy('lookup-only');
  assert.match(await platform(url+'/reconcile',200,check),/操作已确认/);
  await page('writer',url);
});

if(process.env.OASIS7_ACCOUNT_BROWSER_TEST==='1'){
  test('Chrome confirms the exact production ID and cannot edit initial limits',async t=>{
    const permit=approval('production');
    const {deploy,browser}=await setup(t,{3:permit},reserved);
    await deploy('browser',1,permit);
    await browser(async(context,login,posts)=>{
      const tab=await context.newPage();
      const route=collection+'/production/lifecycle';
      await tab.goto(gateway+collection);
      await tab.locator('a[href="'+route+'"]').click();
      const form=tab.locator('form');
      const confirm=form.locator('input[name="confirm_environment"]');
      await confirm.fill('test');
      await form.locator('button').click();
      assert.equal(posts(),0);
      assert.equal(await form.locator('input[name=max_calls]').count(),0);
      await confirm.fill('production');
      let dialog='';
      tab.once('dialog',async d=>{dialog=d.message();await d.accept();});
      const [res]=await Promise.all([
        tab.waitForResponse(r=>r.request().method()==='POST'),form.locator('button').click(),
      ]);
      await tab.waitForLoadState();
      assert.equal(res.status(),200);
      assert.match(dialog,/production/);
      assert.equal(posts(),1);
      assert.match(await tab.locator('body').innerText(),/操作已确认/);
      login('reader');
      assert.equal((await tab.goto(gateway+collection+'/production')).status(),200);
      assert.match(await tab.locator('body').innerText(),/production/);
    });
  });
}

test('cutover retires the old origin and enrolls two identities through Chrome',{
  skip:process.env.OASIS7_ACCOUNT_BROWSER_TEST!=='1',
},async t=>{
  const {registerPair,nativeCutover}=await import('./fixtures/account-cutover.mjs');
  const ids=['test','technical-preview-b1'],releases={};
  const {deploy,platform,stage,proofs,sources,browser,dispatch,directories}=await setup(t,releases,ids);
  const retired=sources.map(source=>source.replacement.retired_origin);
  // The same maintainer holds separate grants in both synthetic directories.
  directories.ACCOUNT_ENV_SLOT2.members.writer='maintainer';
  await deploy('cutover');
  for(const origin of retired){
    for(const path of [index,'/SKILL.md','/accounts/mcp']){
      const reply=await dispatch(origin+path);
      assert.equal(reply.status,410);
      assert.equal(reply.headers.get('Location'),null);
      assert.equal(await reply.text(),'Gone');
    }
  }
  const until=now()+190;
  for(const [i,id] of ids.entries()){
    const permit=approval(id);
    releases[i+1]={...permit,ACCOUNT_SERVICE_ENVIRONMENT:id};
    await deploy('cutover',1,permit);
    const html=await platform(collection+'/'+id+'/lifecycle');
    const form={...fields(html,collection,'initialize'),confirm_environment:id};
    assert.match(await platform(collection,200,form),/操作已确认/);
    delete releases[i+1].ACCOUNT_REPLACEMENT_APPROVAL;
    await (await stage(i+1,2,('8'+(i+1)).repeat(32),until,'cutover'))(1);
    const info=await dispatch(proofs[i].slot.origin+'/SKILL.md');
    assert.equal(info.status,200);
    assert.ok((await info.text()).includes('当前环境：**'+id+'**'));
  }
  await browser(async(context,login)=>{
    for(const id of ids)await registerPair(context,login,gateway+collection+'/'+id,until,id);
  });
  await t.test('native client uses only new grants and verifies A -> B -> A',{
    skip:!process.env.OASIS7_ACCOUNT_CUTOVER_CLIENT,
  },()=>nativeCutover(process.env.OASIS7_ACCOUNT_CUTOVER_CLIENT,dispatch,{
    RETIRED:retired[0],FRESH:proofs[0].slot.origin,OTHER:proofs[1].slot.origin,
  }));
});
