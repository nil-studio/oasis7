import assert from 'node:assert/strict';
import {test} from 'node:test';
import {fingerprint,kek} from './fixtures/account-sites.mjs';
import {issuanceDigest,openDirectory,signDirectory} from '../platform/environment_rpc.mjs';
import {confirmIssuance} from '../platform/account_operator.mjs';
import {runtime,message,platform,directory,nonce,now} from './fixtures/account-control.mjs';

// Only this isolated client holds the operator binding. No bearer crosses the RPC.
const operatorKey='ba'.repeat(32), firstToken='65'.repeat(32), replacement='67'.repeat(32);
const issueDomain='oasis7.accounts.issuance.request.v1';
const tokenName='ACCOUNT_SERVICE_CONSUMER_ONE';

async function consumerSite(t) {
  const {deploy,settings,proof,control,directoryCall,publicRequest,send}=await runtime(t);
  const first=message(0);
  const lease=first.record.intent.command.action;
  assert.equal((await control(first)).version,1);
  const until=lease.expires_at_unix-10;
  const metadata={};
  const configure=(generation,version,caller='caller')=>{
    Object.assign(metadata,{generation,versions:{[caller]:version},
      issuer_key_sha256:fingerprint(operatorKey),credentials:[
      {caller_id:caller,token_secret:tokenName,expires_at_unix:until,revoked:false},
    ]});
  };
  const publish=(value,extra={},entry)=>deploy({
    ACCOUNT_SITE_CONSUMERS:JSON.stringify(metadata),ACCOUNT_ISSUANCE_KEY:operatorKey,[tokenName]:value,...extra,
  },entry);
  async function packet(version,kind='apply',overrides={}){
    return {kind,actor_id:proof.actor_id,environment:'lab',service_id:'service',release:proof.release,
      revision:proof.revision,lifecycle_version:version,generation:metadata.generation,
      settings_sha256:await issuanceDigest(JSON.stringify(metadata)),
      nonce:nonce(),checked_at:now(),expires_at_unix:now()+20,...overrides};
  }
  async function issue(msg,key=operatorKey) {
    const value=await send('issue',await signDirectory(key,issueDomain,JSON.stringify(msg)));
    if(value===null)return false;
    const data=await openDirectory(key,'oasis7.accounts.issuance.result.v1',value);
    assert.deepEqual(JSON.parse(data),msg);
    return true;
  }
  async function change(version,action,args) {
    const generation=(await directoryCall(version)).policy_generation;
    const result=await directoryCall(version,{kind:'change',change:{
      operation_id:'gw-'+nonce().slice(0,32),environment:'lab',expected_generation:generation,
      action,arguments:args,
    }});
    return result?.status;
  }
  const grant=(version,ref)=>change(version,'upsert_grant',{account_ref:'A',caller_id:'caller',
    grant_ref:ref,expires_at_unix:String(until-10),enabled:'true'});
  async function mcp(token,args={method:'accounts'}) {
    const res=await publicRequest('/accounts/mcp',{method:'POST',headers:{
      'Content-Type':'application/json',Authorization:'Bearer '+token},
      body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/call',
        params:{name:'account_service_call',arguments:args}})});
    if(!res.ok)return res.status;
    return (await res.json()).result.structuredContent;
  }
  async function transition(version) {
    const m=message(version);
    m.actor.revision=m.record.intent.revision=settings.authority.revision;
    return (await control(m))?.version;
  }
  configure(2,1);
  return {configure,publish,packet,issue,change,grant,mcp,transition,send,publicRequest,
    directoryCall,until,metadata,deploy};
}

test('operator issuance binds one batch, restores management only and preserves original usage',async t=>{
  const {publish,packet,issue,change,grant,mcp,transition,directoryCall,configure,until,deploy}=await consumerSite(t);
  await publish(firstToken);
  assert.equal(await issue(await packet(1,'lookup')),false);
  assert.equal((await directoryCall(1)).policy_generation,2);
  assert.notEqual((await mcp(firstToken))?.status,'ok');
  const apply=await packet(1);
  const results=await Promise.all([issue(apply),issue(await packet(1))]);
  assert.equal(results.filter(Boolean).length,1);
  assert.equal(await issue(apply),false);
  await publish(firstToken);
  const check=await packet(1,'lookup');
  assert.equal(await issue(check),true);
  assert.equal(await issue(check),false);
  assert.equal(await mcp(firstToken),401);
  assert.equal(await change(1,'create_account',{account_ref:'A',account_id:'id-A',alias:'Alice',
    provider:'generic',sealed_material:'synthetic-only'}),'committed');
  assert.equal(await grant(1,'grant-1'),'committed');
  const open={method:'open',grant_ref:'grant-1',expires_at_unix:until-20};
  const session=await mcp(firstToken,open);
  assert.equal(session.value.usage.used,1);
  const describe={method:'describe',session_ref:session.value.result.session_ref};
  assert.equal((await mcp(firstToken,describe)).value.usage.used,2);
  await publish(replacement);
  assert.equal(await issue(await packet(1,'lookup')),false);
  assert.equal(await mcp(replacement),401);
  // Stopping and restoring must work even after removing the issuer and bearer secrets.
  await deploy();
  assert.equal(await transition(1),2);
  assert.equal(await transition(2),3);
  assert.ok(await directoryCall(3));
  assert.notEqual(await grant(3,'grant-2'),'committed');
  await publish(firstToken);
  assert.equal(await issue(await packet(1,'lookup')),false);
  assert.equal(await mcp(firstToken),401);
  configure(3,2);
  await publish(firstToken);
  assert.equal(await issue(await packet(3)),false);
  configure(3,1);
  await publish(replacement);
  assert.equal(await issue(await packet(3)),false);
  configure(3,2,'another-caller');
  await publish(replacement);
  assert.equal(await issue(await packet(3)),false);
  configure(3,2);
  await publish(replacement);
  assert.equal(await issue(await packet(3)),true);
  assert.equal(await mcp(replacement),401);
  assert.equal(await grant(3,'grant-3'),'committed');
  assert.equal(await mcp(firstToken),401);
  assert.notEqual((await mcp(replacement,open)).status,'ok');
  assert.notEqual((await mcp(replacement,describe)).status,'ok');
  const active=await mcp(replacement);
  assert.equal(active.value.usage.used,3);
  assert.equal((await directoryCall(3,{kind:'export'})).manifest.max_calls,23);
  await publish(replacement);
  assert.equal(await issue(await packet(3,'lookup')),true);
  assert.equal((await mcp(replacement)).value.usage.used,4);
});

test('consumer issuance refuses alternate authorities, stale deployments and secret reuse',async t=>{
  const {publish,packet,issue,send,publicRequest,metadata}=await consumerSite(t);
  await publish(firstToken);
  const msg=await packet(1);
  const wire=await signDirectory(operatorKey,issueDomain,JSON.stringify(msg));
  assert.equal((await publicRequest('/_private/account-issuance',{method:'POST',body:wire})).status,404);
  for(const path of ['control','operation','read'])assert.equal(await send(path,wire),null);
  for(const key of [platform,directory,kek,firstToken])assert.equal(await issue(msg,key),false);
  for(const edit of [{actor_id:nonce()},{service_id:'wrong'},{environment:'lab2'},{release:'wrong'},
    {revision:3},{lifecycle_version:3},{generation:3},{settings_sha256:nonce()},
    {checked_at:now()+5},{expires_at_unix:now()},{expires_at_unix:now()+60},{extra:true}]){
    assert.equal(await issue(await packet(1,'apply',edit)),false);
  }
  for(const value of [operatorKey,platform,directory,kek,'00'.repeat(32)]){
    await publish(value);
    assert.equal(await issue(msg),false);
  }
  metadata.issuer_key_sha256=fingerprint(platform);
  await publish(firstToken,{ACCOUNT_ISSUANCE_KEY:platform});
  assert.equal(await issue(await packet(1),platform),false);
  metadata.issuer_key_sha256=fingerprint(operatorKey);
  await publish(firstToken);
  assert.equal(await issue(await packet(1)),true);
});

test('a staged batch never owns restore, including a lost issuance response',async t=>{
  const {configure,deploy,publish,packet,issue,send,transition,directoryCall}=await consumerSite(t);
  await publish(firstToken);
  assert.equal(await transition(1),2);
  assert.equal(await issue(await packet(1)),false);
  assert.equal(await transition(2),3);
  assert.equal((await directoryCall(3)).policy_generation,2);
  const target=await packet(3);
  const env={ACCOUNT_ISSUANCE_KEY:operatorKey,ACCOUNT_ISSUANCE:{issue:wire=>send('issue',wire)}};
  let lost;
  const noReply={...env,ACCOUNT_ISSUANCE:{async issue(wire){lost=await send('issue',wire);return null;}}};
  assert.equal(await confirmIssuance(noReply,'apply',target),false);
  assert.ok(lost);
  assert.equal(await confirmIssuance({...env,ACCOUNT_ISSUANCE:{issue:()=>lost}},'lookup',target),false);
  assert.equal(await confirmIssuance(env,'lookup',target),true);
  assert.equal(await transition(3),4);
  assert.equal(await transition(4),5);
  configure(3,2);
  await publish(replacement);
  assert.equal(await transition(5),6);
  await deploy(); // No staged metadata or secrets are needed to restore the committed policy.
  assert.equal(await transition(6),7);
  assert.equal((await directoryCall(7)).policy_generation,3);
  await publish(replacement);
  assert.equal(await confirmIssuance(env,'apply',await packet(7)),true);
  assert.equal(await issue(await packet(7,'lookup')),true);
});
