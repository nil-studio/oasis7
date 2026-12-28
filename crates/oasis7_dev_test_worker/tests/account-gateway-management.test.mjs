import assert from 'node:assert/strict';
import {test} from 'node:test';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {Miniflare, convertV4MiniflareOptions} from 'miniflare';
import {gateway, issuer, kek, migrate, root, site, token, worker} from './fixtures/account-sites.mjs';

const index = '/accounts/admin';
const preview = index+'/environments/preview';
const prod = index+'/environments/production';
const csrf = '65'.repeat(32);
const material = 'synthetic+material&never-reflect';
const now = () => Math.floor(Date.now()/1000);

// Test-only entrypoint. The production read-only stub never selects this DO path.
const harness = `
export {DevTestAccounts} from './index.js';
export default {
  fetch(req,env) {
    const ns=env.DEV_TEST_ACCOUNTS;
    const stub=ns.get(ns.idFromName('account-gateway-v1'));
    const url=new URL(req.url);
    return stub.fetch(url.origin+'/_private/gateway/manage'+url.pathname+url.search,req);
  }
};`;

// Corrupt an authenticated response AFTER the real target has applied the change.
// Even a valid signature cannot substitute for request and receipt correlation.
const relay = `
import {WorkerEntrypoint} from 'cloudflare:workers';
import {openDirectory,signDirectory} from '../platform/environment_rpc.mjs';
export class AccountDirectory extends WorkerEntrypoint {
  async runOperation(wire){
    const result=await this.env.TARGET.runOperation(wire);
    if (!result) return null;
    const domain='oasis7.accounts.operation.result.v1';
    const message=JSON.parse(await openDirectory(this.env.KEY,domain,result));
    const {request,result:r}=message;
    if (r.status==='committed') {
      switch(r.receipt.target_ref){
        case 'wrong-scope': request.scope.environment='production'; break;
        case 'wrong-target': r.receipt.target_ref='impostor'; break;
        case 'wrong-actor': r.receipt.actor='impostor'; break;
        case 'lost': return null;
        case 'timeout': await new Promise(done=>setTimeout(done,5500)); break;
        default: return result;
      }
    } else if (r.status==='exported' && this.env.BAD_EXPORT){
      r.manifest.environment='production';
    } else return result;
    return signDirectory(this.env.KEY,domain,JSON.stringify(message));
  }
}
export default {fetch(){return new Response('',{status:404});}};`;

function fields(page,action) {
  const form = [...page.matchAll(/<form [^>]+>([\s\S]*?)<\/form>/g)]
    .find(m=>m[1].includes('name="action" value="'+action+'"'));
  assert.ok(form,action);
  return Object.fromEntries([...form[1].matchAll(/type="hidden" name="(\w+)" value="([^"]+)"/g)]
    .map(m=>[m[1],m[2]]));
}

test('gateway forms bind one target and recover committed operations without disclosing credentials',
  {timeout:90000}, async t=>{
  const pair = await crypto.subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},true,['sign','verify']);
  const jwk = await crypto.subtle.exportKey('jwk',pair.publicKey);
  const audience = 'gateway-audience';
  async function identity(sub,aud=audience) {
    const b64 = v=>Buffer.from(JSON.stringify(v)).toString('base64url');
    const input=b64({alg:'ES256',kid:'key'})+'.'+b64({iss:issuer,aud,sub,iat:now()-2,exp:now()+600});
    const sig=await crypto.subtle.sign({name:'ECDSA',hash:'SHA-256'},pair.privateKey,Buffer.from(input));
    return input+'.'+Buffer.from(sig).toString('base64url');
  }
  const [writer,reader,auditor,legacy]=await Promise.all([
    identity('writer'),identity('reader'),identity('auditor'),identity('legacy-user','legacy'),
  ]);
  const a=site('preview','12'.repeat(32),jwk), b=site('production','34'.repeat(32),jwk);
  const trust={access_issuer:issuer,access_audience:audience,public_jwks:a.policy.admin.public_jwks,
    principals:['writer','reader','auditor'].map(subject=>({subject,role:'admin'}))};
  const environments=[a,b].map(s=>({
    id:s.id,name:'Site <'+s.id+'>',binding:'ACCOUNT_ENV_'+s.id.toUpperCase(),service_id:s.policy.service_id,
    service_key_sha256:s.reader.service_key_sha256,lifecycle_version:1,status:'active',
    expires_at_unix:s.policy.expires_at_unix,members:{writer:'maintainer',reader:'reader',auditor:'reader'},
    exporters:s===a?['auditor','reader']:[],
  }));
  const catalog={origin:gateway,issuer,audience,revision:1,environments};
  const persist=mkdtempSync(resolve(tmpdir(),'oasis7-gateway-management-'));
  let mf;
  t.after(async()=>{await mf?.dispose();rmSync(persist,{recursive:true,force:true});});
  async function deploy({badExport=false,csrfKey=csrf}={}) {
    await mf?.dispose();
    const stub=worker('gateway',{
      ACCOUNT_GATEWAY_CATALOG:JSON.stringify(catalog),ACCOUNT_GATEWAY_TRUST:JSON.stringify(trust),
      ACCOUNT_GATEWAY_REVISION:String(catalog.revision),ACCOUNT_GATEWAY_CSRF_KEY:csrfKey,
      ACCOUNT_ENV_PREVIEW_KEY:a.secret,ACCOUNT_ENV_PRODUCTION_KEY:b.secret,
    },[{type:'ESModule',path:resolve(root,'build','stub.mjs'),contents:harness}],{
      ACCOUNT_ENV_PREVIEW:{name:'relay',entrypoint:'AccountDirectory'},
      ACCOUNT_ENV_PRODUCTION:{name:b.id,entrypoint:'AccountDirectory'},
    });
    const proxy={name:'relay',modulesRoot:root,compatibilityDate:'2026-10-25',
      modules:[{type:'ESModule',path:resolve(root,'build','relay.mjs'),contents:relay},
        {type:'ESModule',path:resolve(root,'platform','environment_rpc.mjs')}],
      bindings:{KEY:a.secret,BAD_EXPORT:badExport},
      serviceBindings:{TARGET:{name:a.id,entrypoint:'AccountDirectory'}}};
    const sites=[a,b].map(s=>({...s.build(),routes:[s.origin+'/*']}));
    mf=new Miniflare({...convertV4MiniflareOptions({workers:[stub,...sites,proxy]}),
      resourcePersistencePath:persist,unsafeDevRegistryPath:resolve(persist,'registry')});
  }
  async function request(path,status=200,who=writer,body,extra={}) {
    const headers={'Cf-Access-Jwt-Assertion':who,...(body?{
      Origin:gateway,'Sec-Fetch-Site':'same-origin','Content-Type':'application/x-www-form-urlencoded',
    }:{}),...extra};
    const response=await mf.dispatchFetch(gateway+path,{headers,...(body?{
      method:'POST',body:new URLSearchParams(body).toString(),
    }:{})});
    const text=await response.text();
    assert.equal(response.status,status,path+' '+text.slice(0,50));
    assert.equal(response.headers.get('cache-control'),'no-store');
    for(const value of [token,kek,csrf,a.secret,b.secret,writer,material,'synthetic+material',
      'ACCOUNT_SERVICE_','request_digest','LOCAL_CANARY','impostor','<preview>']) assert.ok(!text.includes(value));
    return text;
  }
  await deploy();
  await migrate(mf,a,legacy);
  await migrate(mf,b,legacy);
  const page=await request(preview);
  assert.equal(new Set([...page.matchAll(/name="operation_id" value="([^"]+)"/g)].map(m=>m[1])).size,6);
  assert.match(page,/Register account/);
  assert.ok(page.includes('grant-A'));
  assert.match(page,/Disable without revoking grants/);
  assert.doesNotMatch(await request(preview,200,reader),/grant-A/);
  assert.doesNotMatch(page,/\/export|confirm_environment/);
  assert.doesNotMatch(await request(preview,200,reader),/<form|\/export/);
  assert.match(await request(preview,200,auditor),/\/export/);
  await request(preview+'/export',404);
  await request(prod+'/export',404,auditor);
  await request(preview+'/export',503,reader);
  await request(preview,401,legacy);
  await request(preview+'?environment=production',404);
  await request(preview+'/receipts/no',404);
  await request(preview+'/export/export',404);
  const change={...fields(page,'update_alias'),account_ref:'A',alias:'Updated preview'};
  await request(preview,403,reader,change);
  await request(preview,403,writer,change,{Origin:'null'});
  await request(preview,403,writer,change,{'Sec-Fetch-Site':'cross-site'});
  await request(preview,403,writer,{...change,csrf_token:'0'.repeat(64)});
  await request(prod,400,writer,change);
  await request(prod,403,writer,{...change,environment:'production',confirm_environment:'production'});
  assert.match(await request(preview,200,writer,change),/Committed/);
  assert.match(await request(preview,200,writer,change),/Committed/);
  assert.match(await request(preview,409,writer,{...change,alias:'conflict'}),/operation_conflict/);
  const path='/receipts/'+change.operation_id;
  assert.match(await request(preview+path),/Rename account/);
  assert.match(await request(preview+path,202,reader),/Unconfirmed/);
  assert.match(await request(prod+path,202),/Unconfirmed/);
  const zh=await request(prod,200,writer,null,{'Accept-Language':'zh-CN'});
  assert.match(zh,/正式环境/);
  assert.match(zh,/Original production/);
  assert.doesNotMatch(zh,/Updated preview/);
  const update={...fields(zh,'update_alias'),account_ref:'A',alias:'正式环境别名'};
  await request(prod,400,writer,update);
  assert.match(await request(prod,200,writer,{...update,confirm_environment:'production'},
    {'Accept-Language':'zh-CN'}),/已提交/);
  const create=(html,ref)=>({...fields(html,'create_account'),account_ref:ref,account_id:'id-'+ref,
    alias:'alias-'+ref,provider:'generic',sealed_material:material});
  assert.match(await request(preview,409,writer,create(page,'stale')),/version_conflict/);
  for(const ref of ['new','wrong-scope','wrong-actor','wrong-target','lost','timeout']){
    const form=create(await request(preview),ref);
    const result=await request(preview,ref==='new'?200:202,writer,form);
    assert.ok(result.includes('/receipts/'+form.operation_id));
    if(ref!=='new') assert.match(result,/Unconfirmed/);
    assert.match(await request(preview+'/receipts/'+form.operation_id),/Committed/);
  }
  const rotate={...fields(await request(preview),'rotate_credential'),account_ref:'A',sealed_material:material+'-2'};
  assert.match(await request(preview,200,writer,rotate),/Rotate credential/);
  const issue={...fields(await request(preview),'upsert_grant'),grant_ref:'short',
    caller_id:'caller',account_ref:'new',expires_at_unix:String(now()+450)};
  assert.equal(issue.enabled,'true');
  assert.match(await request(preview,200,writer,issue),/Committed/);
  const revoke={...fields(await request(preview),'set_grant_enabled'),grant_ref:'short'};
  assert.equal(revoke.enabled,'false');
  assert.match(await request(preview,200,writer,revoke),/Committed/);
  const retained={...issue,...fields(await request(preview),'upsert_grant'),grant_ref:'retained'};
  assert.match(await request(preview,200,writer,retained),/Committed/);
  for(const disabled of ['true','false']) {
    const change={...fields(await request(preview),'set_account_disabled'),account_ref:'new',disabled};
    assert.match(await request(preview,200,writer,change),/Committed/);
  }
  const manifest=JSON.parse(await request(preview+'/export',200,auditor));
  assert.equal(manifest.environment,'preview');
  assert.equal(manifest.grants.find(g=>g.grant_ref==='short').enabled,false);
  const active=manifest.grants.find(g=>g.grant_ref==='retained');
  assert.equal(active.enabled,true);
  assert.equal(active.authorization_version,3);
  assert.equal(manifest.directory.accounts.length,7);
  assert.equal(manifest.directory.accounts.find(row=>row.account_ref==='A').credential_version,2);
  assert.deepEqual(manifest.audit,[]);
  assert.equal(manifest.migration_receipt,null);
  assert.doesNotMatch(await request(prod),/alias-new|Updated preview/);
  await deploy({badExport:true,csrfKey:b.secret});
  await request(preview+'/export',503,auditor);
  await request(preview,503);
  catalog.revision=2;
  a.reader.revision=2;
  a.reader.maintainers=[];
  await deploy();
  assert.doesNotMatch(await request(preview),/<form/);
  await request(preview,403,writer,rotate);
});
