import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {randomBytes} from 'node:crypto';
import {Miniflare,convertV4MiniflareOptions} from 'miniflare';
import {fingerprint,gateway,issuer,kek,root,site,worker} from './account-sites.mjs';
import {openDirectory,sealOperation,signDirectory} from '../../platform/environment_rpc.mjs';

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
  serviceBindings:{ISSUE:{name:'slot1',entrypoint:'AccountIssuance'},CONTROL:{name:'slot1',entrypoint:'AccountControl'},
    DIRECTORY:{name:'slot1',entrypoint:'AccountDirectory'}},
  modules:[{type:'ESModule',path:resolve(root,'build/client.mjs'),contents:`
    export default {async fetch(req,env){
      const text=await req.text(),path=new URL(req.url).pathname;
      const value=path==='/issue'?await env.ISSUE.issue(text):path==='/control'?await env.CONTROL.control(text):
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

export {runtime,message,retry,command,platform,directory,nonce,now,slot};
