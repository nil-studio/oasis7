import assert from 'node:assert/strict';
import {test} from 'node:test';
import {createHash} from 'node:crypto';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {Miniflare, convertV4MiniflareOptions} from 'miniflare';
import {signDirectory, openDirectory} from '../platform/environment_rpc.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const now = () => Math.floor(Date.now() / 1000);
const gateway = 'https://gateway.example.test';
const issuer = 'https://team.cloudflareaccess.com';
const audience = 'isolated-gateway';
const index = '/accounts/admin';
const path = id => index + '/environments/' + id;
const token = '98'.repeat(32);
const requestDomain = 'oasis7.accounts.directory.read.v1';
const replyDomain = 'oasis7.accounts.directory.result.v1';
const fingerprint = key => createHash('sha256').update(Buffer.from(key,'hex')).digest('hex');

// The negative-test RPC caller is separate from the actual gateway module.
const harness = `
export default {
  async fetch(request, env) {
    const result = await env.ACCOUNT_ENV_PREVIEW.readDirectory(await request.text());
    return result ? new Response(result) : new Response('',{status:503});
  }
};`;

function worker(name, bindings, entry, serviceBindings = {}) {
  const module = (file, type = 'ESModule') => ({type, path: resolve(root, 'build', file)});
  return {
    name, modulesRoot: root, compatibilityDate: '2026-10-25', cf: false,
    modules: [...entry, module('index.js'), module('index_bg.wasm','CompiledWasm')],
    durableObjects: {DEV_TEST_ACCOUNTS:{className:'DevTestAccounts',useSQLite:true}},
    bindings, serviceBindings,
    outboundService: () => { throw Error('no external network'); },
  };
}

function fixture(site, secret, alias, expiry) {
  const {id, service_id, lifecycle_version, binding} = site;
  const origin = 'https://' + id + '.example.test';
  const policy = {
    version:1, generation:1, service_id, environment:id, origin, max_calls:10,
    expires_at_unix:expiry,
    credentials:[{caller_id:'caller',token_secret:'ACCOUNT_SERVICE_TOKEN',expires_at_unix:expiry,revoked:false}],
    accounts:{A:{account_id:'id-'+id,alias,environment:id,provider:'generic',
      credential_secret:'ACCOUNT_SERVICE_MATERIAL',credential_version:1,disabled:false}},
    grants:[{grant_ref:'grant-A',caller_id:'caller',account_ref:'A',authorization_version:1,
      expires_at_unix:expiry,enabled:true}],
  };
  site.service_key_sha256 = fingerprint(secret);
  const reader = {gateway,issuer,revision:1,environment:id,service_id,lifecycle_version,
    service_key_sha256:site.service_key_sha256,
    subjects:['alex'],enabled:true};
  return {id,origin,binding,reader,secret,policy,build() {
    return worker(id,{
      ACCOUNT_SERVICE_ENVIRONMENT:id,ACCOUNT_SERVICE_POLICY:JSON.stringify(policy),
      ACCOUNT_SERVICE_TOKEN:token,ACCOUNT_SERVICE_MATERIAL:'LOCAL_CANARY',
      ACCOUNT_DIRECTORY_READER:JSON.stringify(reader),ACCOUNT_DIRECTORY_KEY:this.secret,
    },['environment_target.mjs','entry.mjs'].map(file => ({
      path:resolve(root,'build',file),type:'ESModule',
    })));
  }};
}

// Chrome drives the built gateway. Only the Access edge is simulated here.
// Route every browser request locally, including favicon and error requests.
async function browserCheck(mf,alex,sam,b1,prod) {
  const {loadPlaywright,browserExecutablePath,fullBrowserLaunchOptions} =
    await import('../../../scripts/playwright-module-loader.mjs');
  const {chromium} = loadPlaywright(import.meta.url);
  const browser = await chromium.launch({
    ...fullBrowserLaunchOptions(browserExecutablePath()),
    ignoreDefaultArgs:['--disable-back-forward-cache'],
  });
  try {
    const context = await browser.newContext({locale:'zh-CN',serviceWorkers:'block'});
    let identity = alex;
    const visits = [];
    await context.route('**/*',async route=>{
      const req = route.request();
      const url = new URL(req.url());
      if (req.method() !== 'GET' || url.origin !== gateway || !req.isNavigationRequest())
        return route.abort();
      const headers = await req.allHeaders();
      headers['cf-access-jwt-assertion'] = identity;
      const res = await mf.dispatchFetch(req.url(),{headers});
      visits.push([url.pathname,res.status]);
      const out = Object.fromEntries(res.headers);
      delete out['content-length'];
      await route.fulfill({status:res.status,headers:out,body:await res.text()});
    });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    const link = (tab,path) => tab.locator('a[href="'+path+'"]');
    await page.goto(gateway+index);
    await link(page,b1).click();
    await page.getByText('Preview account',{exact:true}).waitFor();
    const other = await context.newPage();
    await other.goto(gateway+prod);
    await other.getByText('Online account',{exact:true}).waitFor();
    assert.doesNotMatch(await page.innerText('body'),/Online account/);
    await link(page,index).click();
    await link(page,prod).click();
    await page.getByText('正式环境',{exact:true}).waitFor();
    await page.reload();
    assert.match(await page.innerText('body'),/Online account/);
    await link(page,index).click();
    // The previous detail must not survive loss of the original identity.
    identity = sam;
    const before = visits.length;
    await page.goBack();
    await page.getByText('not found',{exact:true}).waitFor();
    assert.ok(visits.slice(before).some(([route,status])=>route===prod && status===404));
    assert.doesNotMatch(await page.innerText('body'),/Online account/);
    // Chrome can evict a no-store page. Exercise the persisted event branch
    // explicitly as well, without assuming the back navigation used memory.
    const cleared = await other.evaluate(() => {
      dispatchEvent(new PageTransitionEvent('pagehide',{persisted:true}));
      return document.body.childElementCount === 0;
    });
    assert.equal(cleared,true);
    const reload = other.waitForResponse(res => res.url()===gateway+prod && res.status()===404);
    await other.evaluate(() => {
      dispatchEvent(new PageTransitionEvent('pageshow',{persisted:true}));
    });
    await reload;
    await other.getByText('not found',{exact:true}).waitFor();
    assert.doesNotMatch(await other.innerText('body'),/Online account/);
    await page.goto(gateway+index);
    assert.equal(await link(page,prod).count(),0);
    assert.equal(await link(page,b1).count(),1);
    console.log('Chrome navigation, history, simulated persisted restoration and independent tabs passed');
  } finally {
    await browser.close();
  }
}

test('private account reads isolate two sites and reject stale, misrouted and replayed data',
  {timeout:110000}, async t => {
  const kp = await crypto.subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},true,['sign','verify']);
  const {x,y} = await crypto.subtle.exportKey('jwk',kp.publicKey);
  const trust = {access_issuer:issuer,access_audience:audience,
    principals:['alex','sam','empty'].map(subject=>({subject,role:'admin'})),
    public_jwks:[{kty:'EC',kid:'admin',alg:'ES256',crv:'P-256',x,y}]};
  async function jwt(sub, aud = audience) {
    const b64 = value => Buffer.from(JSON.stringify(value)).toString('base64url');
    const input = b64({alg:'ES256',kid:'admin'}) + '.' +
      b64({iss:issuer,aud,sub,iat:now()-2,exp:now()+600});
    const sig = await crypto.subtle.sign({name:'ECDSA',hash:'SHA-256'},kp.privateKey,Buffer.from(input));
    return input + '.' + Buffer.from(sig).toString('base64url');
  }
  const alex = await jwt('alex'), sam = await jwt('sam');
  const expiry = now()+1200;
  const environments = [
    {id:'technical-preview-b1',name:'B1',binding:'ACCOUNT_ENV_PREVIEW',service_id:'preview-service',
      lifecycle_version:2,members:{alex:'maintainer',sam:'reader'}},
    {id:'production',name:'Online',binding:'ACCOUNT_ENV_ONLINE',service_id:'online-service',
      lifecycle_version:5,members:{alex:'reader'}},
  ].map(site=>({...site,status:'active',expires_at_unix:expiry}));
  const catalog = {origin:gateway,issuer,audience,revision:1,environments};
  const preview = fixture(environments[0],'17'.repeat(32),'Preview account',expiry);
  const online = fixture(environments[1],'25'.repeat(32),'Online account',expiry);
  const persist = mkdtempSync(resolve(tmpdir(),'oasis7-account-reads-'));
  let mf;
  t.after(async()=>{await mf?.dispose();rmSync(persist,{recursive:true,force:true});});
  async function deploy({destination=preview.id, key=preview.secret, staleReply}={}) {
    await mf?.dispose();
    const gatewayWorker = worker('gateway',{
      ACCOUNT_GATEWAY_CATALOG:JSON.stringify(catalog),ACCOUNT_GATEWAY_TRUST:JSON.stringify(trust),
      ACCOUNT_GATEWAY_REVISION:String(catalog.revision),
      ACCOUNT_ENV_PREVIEW_KEY:key,ACCOUNT_ENV_ONLINE_KEY:online.secret,
    },[{type:'ESModule',path:resolve(root,'build','account_gateway.mjs')}],{
      ...(destination ? {ACCOUNT_ENV_PREVIEW:{name:destination,entrypoint:'AccountDirectory'}} : {}),
      ACCOUNT_ENV_ONLINE:{name:online.id,entrypoint:'AccountDirectory'},
    });
    const caller = {
      name:'test-caller',modulesRoot:root,compatibilityDate:'2026-10-25',
      modules:[{type:'ESModule',path:resolve(root,'build','test-caller.mjs'),contents:harness}],
      serviceBindings:{ACCOUNT_ENV_PREVIEW:{name:preview.id,entrypoint:'AccountDirectory'}},
    };
    const workers = [gatewayWorker,preview.build(),online.build(),caller];
    if (staleReply) {
      workers.push({name:'delayed',compatibilityDate:'2026-10-25',modulesRoot:root,
        bindings:{STALE_REPLY:staleReply},modules:[{
          type:'ESModule',path:resolve(root,'build','delayed.mjs'),contents:`
            import {WorkerEntrypoint} from 'cloudflare:workers';
            export class AccountDirectory extends WorkerEntrypoint {
              async readDirectory() { return this.env.STALE_REPLY; }
            }
            export default {fetch(){return new Response('',{status:404});}};
          `,
        }]});
    }
    mf = new Miniflare({...convertV4MiniflareOptions({workers}),
      resourcePersistencePath:persist,unsafeDevRegistryPath:resolve(persist,'registry')});
    await mf.ready;
  }
  async function get(route,status=200,auth=alex,extra={}) {
    const response=await mf.dispatchFetch(gateway+route,{headers:{
      'Cf-Access-Jwt-Assertion':auth,...extra,
    }});
    const html=await response.text();
    assert.equal(response.status,status,route+' '+html.slice(0,50));
    assert.equal(response.headers.get('cache-control'),'no-store');
    if (status === 200) {
      const nonce = html.match(/<script nonce="([a-f0-9-]+)">/)?.[1];
      assert.ok(nonce && response.headers.get('content-security-policy').includes("'nonce-"+nonce+"'"));
      assert.doesNotMatch(html, /<form|<input/);
    }
    for (const str of ['LOCAL_CANARY',token,alex,'ACCOUNT_ENV_',preview.secret,online.secret])
      assert.ok(!html.includes(str));
    return html;
  }
  async function initialize(site) {
    const target = await mf.getWorker(site.id);
    for (const route of ['/_private/account-directory','/_private/gateway/accounts/admin']){
      const response = await target.fetch(site.origin+route,{method:'POST',body:'test'});
      assert.equal(response.status,404);
    }
    const result=await target.fetch(site.origin+'/accounts/mcp',{
      method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},
      body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/list',params:{}}),
    });
    assert.equal(result.status,200);
    assert.match(await result.text(),/account_service_call/);
  }
  await deploy();
  for (const route of ['/','/_private/gateway'+index,'/_private/account-directory','/test-rpc',
    '/mcp','/accounts/mcp',index+'/export',index+'/environments',index+'?site=production',
    path('production')+'/receipts/123',path('b1'),path('%70roduction')]) {
    await get(route,404);
  }
  for (const method of ['POST','PUT','DELETE','OPTIONS','HEAD']) {
    const res = await mf.dispatchFetch(gateway+index,{method,headers:{'Cf-Access-Jwt-Assertion':alex}});
    assert.equal(res.status,404);
  }
  await get(index,401,'');
  await get(index,401,'',{'Cf-Access-Authenticated-User-Email':'alex@example.test'});
  await get(index,403,alex,{'Sec-Fetch-Site':'cross-site'});
  await get(index,403,alex,{Origin:'https://other.example.test'});
  const empty = await get(index,200,await jwt('empty'));
  assert.match(empty,/No accessible environments/);
  assert.doesNotMatch(empty,/technical-preview-b1|production/);
  await get(index,401,await jwt('alex','site-app'));
  await get(index,401,alex,{Authorization:'Bearer '+token});
  assert.match(await get(index),/production/);
  assert.doesNotMatch(await get(index,200,sam),/production|Online/);
  assert.equal(await get(path(online.id),404,sam),await get(path('absent'),404,sam));
  const b1=path(preview.id), prod=path(online.id);
  await get(b1+'?environment=production',404);
  await get(b1,503); // No ledger. A read must not create one.
  await initialize(preview);
  await initialize(online);
  if (process.env.OASIS7_ACCOUNT_BROWSER_TEST === '1') {
    await browserCheck(mf,alex,sam,b1,prod);
  }
  for (const route of [b1,prod,b1]){
    const html=await get(route);
    assert.match(html,route===b1?/Preview account/:/Online account/);
    assert.doesNotMatch(html,route===b1?/Online account/:/Preview account/);
    assert.ok(html.includes('id-'+(route===b1?preview.id:online.id)));
    assert.ok(!html.includes('id-'+(route===b1?online.id:preview.id)));
  }
  await get(b1,503,sam); // Gateway grants access but local ceiling excludes Sam.
  const command = {gateway,scope:{
    issuer,subject:'alex',environment:preview.id,service_id:preview.policy.service_id,
    lifecycle_version:2,revision:1,request_id:Array(16).fill(3),expires_at_unix:now()+28,
  }};
  const sign = scope => signDirectory(preview.secret,requestDomain,JSON.stringify({gateway,scope}));
  const direct = async (wire,status=503)=>{
    const caller=await mf.getWorker('test-caller');
    const res=await caller.fetch('https://caller.example.test/',{method:'POST',body:wire});
    assert.equal(res.status,status);return res.text();
  };
  for (const change of [{revision:2},{environment:online.id},{subject:'sam'},{lifecycle_version:1},
    {issuer:'https://other.example.test'},{service_id:'wrong'},{expires_at_unix:now()-1}]){
    await direct(await sign({...command.scope,...change}));
  }
  const wire=await sign(command.scope);
  await direct(wire+' ');
  const result=await direct(wire,200);
  const reply=JSON.parse(await openDirectory(preview.secret,replyDomain,result));
  assert.deepEqual(reply.request,command);
  assert.doesNotMatch(JSON.stringify(reply),/LOCAL_CANARY|credential_secret|token_secret/);
  await direct(wire);
  await deploy();
  await direct(wire);
  // Even a correctly signed, unexpired result cannot answer a different request.
  for (const staleReply of [result,result+' ']) {
    await deploy({destination:'delayed',staleReply});
    assert.doesNotMatch(await get(b1,503),/Preview account/);
  }
  await deploy({destination:online.id});
  await get(b1,503);
  await deploy({destination:null});
  await get(b1,503);
  await get(prod);
  await deploy({key:''});
  await get(index);
  await get(b1,503);
  await get(prod);
  await deploy({key:online.secret});
  await get(b1,503);
  await get(prod,503); // Refuse a shared identity.
  const original = preview.secret, rotated = '36'.repeat(32);
  preview.secret = rotated;
  await deploy();
  await get(b1,503); // Both values changed, neither identity pin did.
  await direct(await signDirectory(rotated,requestDomain,JSON.stringify({
    gateway,scope:{...command.scope,request_id:Array(16).fill(7),expires_at_unix:now()+25},
  })));
  preview.secret = original;
  await deploy();
  await get(b1);
  catalog.revision=2;
  preview.reader.revision=2;
  preview.reader.enabled=false;
  delete environments[0].members.alex;
  await deploy({key:''});
  await get(b1,404);
  catalog.revision=1;
  environments[0].members.alex='maintainer';
  await deploy();
  await get(index,503); // Revocation was persisted even without the site key.
  catalog.revision=3;
  preview.reader.revision=3;
  await deploy();
  await get(b1,503); // Disabled at the target only.
  preview.reader.enabled=true;
  preview.secret=rotated;
  environments[0].service_key_sha256=preview.reader.service_key_sha256=fingerprint(rotated);
  preview.reader.revision=catalog.revision=4;
  await deploy();
  await get(b1);
  preview.secret=original;
  await deploy();
  await get(b1,503);
  preview.reader.revision=1;
  preview.reader.service_key_sha256=fingerprint(original);
  await deploy();
  await direct(await sign({...command.scope,request_id:Array(16).fill(8),expires_at_unix:now()+25}));
  delete environments[0].members.alex;
  await deploy();
  await get(index,503); // Same version, different scope.
});
