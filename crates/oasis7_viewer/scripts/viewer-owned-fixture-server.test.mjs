import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,mkdirSync,symlinkSync,unlinkSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {startOwnedViewerFixtureServer,fingerprintViewerAssets,createOwnedViewerEvidence,isExpectedViewerMissingAsset} from './viewer-owned-fixture-server.mjs';
const setup=async()=>{const dir=mkdtempSync(join(tmpdir(),'viewer-product-server-'));const root=join(dir,'assets'),out=join(dir,'evidence');mkdirSync(root);mkdirSync(out);writeFileSync(join(root,'viewer.html'),'<head></head>');writeFileSync(join(root,'test.wasm'),Buffer.from([0,97,115,109,1,0,0,0]));return{root,out,server:await startOwnedViewerFixtureServer({artifactRoot:root,source:'test',out,expectedAssets:fingerprintViewerAssets(root)})};};
test('same owned origin serves real bytes/no-store and refuses mutation/path escape',async()=>{
 const {server}=await setup();const url=server.url.replace('density-qa.localhost','127.0.0.1');
 try{const response=await fetch(url);const html=await response.text();assert.match(html,/trusted_local_only/);assert.match(html,/density-qa.localhost/);const wasm=await fetch(new URL('/test.wasm',url));assert.equal(wasm.headers.get('cache-control'),'no-store');assert.equal((await wasm.arrayBuffer()).byteLength,8);assert.equal((await fetch(url,{method:'POST'})).status,405);assert.equal((await fetch(new URL('/%2e%2e%2foutside',url))).status,403);server.verifyAssets();server.assertHealthy();}finally{await server.close();}
});
test('standard WS pages prove1000 same-cut records; snapshot stays empty and writes fail closed',async()=>{
 const {server}=await setup(),url=new URL(server.url);url.hostname='127.0.0.1';url.protocol='ws:';url.pathname='/qa-world-ws';url.search='';const socket=new WebSocket(url);
 const receive=()=>new Promise((yes,no)=>{const timer=setTimeout(()=>no(Error('WS test timeout')),10000);socket.addEventListener('message',e=>{clearTimeout(timer);yes(JSON.parse(e.data));},{once:true});});
 try{await new Promise((yes,no)=>{socket.addEventListener('open',yes,{once:true});socket.addEventListener('error',no,{once:true});});let next=receive();socket.send(JSON.stringify({type:'request_snapshot'}));assert.deepEqual((await next).snapshot.model.agents,{});let cursor=null,count=0;
 do{next=receive();socket.send(JSON.stringify({type:'request_world_view',query:{request_generation:'1:1',page_size:200,...(cursor?{cursor}:{})}}));const response=await next;assert.equal(response.view.source_cut,server.fixture.description().cut);count+=response.view.entities.length;cursor=response.view.next_cursor;}while(cursor);assert.equal(count,1000);server.assertHealthy();const closed=new Promise(yes=>socket.addEventListener('close',yes,{once:true}));socket.send(JSON.stringify({type:'Command'}));await closed;assert.throws(()=>server.assertHealthy(),/non-read/);}finally{socket.close();await server.close();}
});
test('asset mutation cannot inherit the original immutable proof',async()=>{const {server,root}=await setup();try{writeFileSync(join(root,'test.wasm'),'changed');assert.throws(()=>server.verifyAssets(),/changed/);}finally{await server.close();}});
test('first HTTP evidence append failure remains terminal even if a second append could succeed',()=>{
 const original=Error('first append failed');let calls=0,stops=0;
 const evidence=createOwnedViewerEvidence({append:()=>{if(++calls===1)throw original;},persistFailure:()=>{},stopSource:()=>stops++});
 assert.throws(()=>evidence.write({kind:'http',status:200}),e=>e===original);
 assert.throws(()=>evidence.write({kind:'http',status:404}),e=>e===original);
 assert.equal(calls,1);assert.equal(stops,1);
});
test('falsy collection failures also stay terminal and preserve their original value',()=>{for(const original of [null,undefined,0,'',false]){let calls=0;const evidence=createOwnedViewerEvidence({append:()=>{calls++;throw original;},persistFailure:()=>{},stopSource:()=>{}});assert.throws(()=>evidence.write({status:200}),e=>Object.is(e,original));assert.throws(()=>evidence.write({status:404}),e=>Object.is(e,original));assert.equal(calls,1);}});
test('non-missing resource read failure is terminal rather than healthy404',{skip:process.platform==='win32'},async()=>{
 const {server,root}=await setup(),path=join(root,'read-loop.js'),url=new URL('/read-loop.js',server.url.replace('density-qa.localhost','127.0.0.1'));
 symlinkSync('read-loop.js',path);
 try{assert.equal((await fetch(url)).status,500);assert.throws(()=>server.assertHealthy(),e=>e.code==='ELOOP');assert.equal((await fetch(new URL('/test.wasm',url))).status,503);assert.equal(server.statistics().readFailure.code,'ELOOP');}finally{unlinkSync(path);server.verifyAssets();await server.close();}
});
test('only actual missing path errors may become ordinary404',()=>{for(const code of ['ENOENT','ENOTDIR'])assert.equal(isExpectedViewerMissingAsset({code}),true);for(const code of ['EIO','EACCES','ELOOP','EMFILE',undefined])assert.equal(isExpectedViewerMissingAsset({code}),false);});
test('resource read error survives a second evidence-write failure',{skip:process.platform==='win32'},async()=>{
 const {server,root,out}=await setup(),path=join(root,'read-loop.js'),url=new URL('/read-loop.js',server.url.replace('density-qa.localhost','127.0.0.1'));
 symlinkSync('read-loop.js',path);mkdirSync(join(out,'server.jsonl'));
 try{assert.equal((await fetch(url)).status,500);assert.throws(()=>server.assertHealthy(),e=>e.code==='ELOOP');assert.equal(server.statistics().readFailure.code,'ELOOP');assert.match(server.statistics().readFailure.collectionError,/EISDIR/);}finally{unlinkSync(path);server.verifyAssets();await server.close();}
});
