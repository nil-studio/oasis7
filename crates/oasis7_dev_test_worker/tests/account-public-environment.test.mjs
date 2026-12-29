import assert from 'node:assert/strict';
import {test} from 'node:test';
import {resolve} from 'node:path';
import {Miniflare,convertV4MiniflareOptions} from 'miniflare';
import {root} from './fixtures/account-sites.mjs';

const b1='technical-preview-b1';
const unknown='未确认';
const secret='PRIVATE_CANARY';
const paths=['/','/skill','/SKILL.md'];

test('public instructions show only the canonical deployment ID without accessing durable storage',async t=>{
  // The same origin and unrelated private policy must not determine the label.
  const origin='https://test.example.test';
  const cases=[
    [b1,b1],['production','production'],['test','test'],['lab-27','lab-27'],
    ['a'.repeat(64),'a'.repeat(64)],[undefined,unknown],['',unknown],
    ['b1',unknown],['B1',unknown],[' test',unknown],['-lab',unknown],['lab-',unknown],
    ['x'.repeat(65),unknown],['<img src=x>',unknown],['**link**',unknown],[123,unknown],
  ];
  let mf;
  t.after(async()=>mf?.dispose());
  for(const [value,expected] of cases){
    const options=convertV4MiniflareOptions({
      name:'public-instructions',modulesRoot:root,compatibilityDate:'2026-10-25',cf:false,
      modules:['entry.mjs','index.js','index_bg.wasm'].map(file=>({
        type:file.endsWith('.wasm')?'CompiledWasm':'ESModule',path:resolve(root,'build',file),
      })),
      // Deliberately no DEV_TEST_ACCOUNTS binding, including for HEAD.
      bindings:{ACCOUNT_SERVICE_POLICY:JSON.stringify({environment:'private-site',secret}),
        ACCOUNT_SERVICE_TOKEN:secret,...(value===undefined?{}:{ACCOUNT_SERVICE_ENVIRONMENT:value})},
      outboundService:()=>{throw Error('unexpected outbound request');},
    });
    if(mf)await mf.setOptions(options);
    else mf=new Miniflare(options);
    for(const path of paths){
      const markdown=path==='/SKILL.md';
      const response=await mf.dispatchFetch(origin+path,{headers:{'X-Environment':'other-site'}});
      assert.equal(response.status,200);
      const text=await response.text();
      const label=markdown?text.match(/当前环境：\*\*([^*]+)\*\*/):text.match(/环境：<strong>([^<]+)<\/strong>/);
      assert.equal(label?.[1],expected,path+' with '+JSON.stringify(value));
      assert.doesNotMatch(text,/PRIVATE_CANARY|private-site|other-site|legacy-test|\{\{ENVIRONMENT\}\}|<img src=x>|\*\*link\*\*/);
      assert.equal(response.headers.get('Cache-Control'),'no-store');
      assert.equal(response.headers.get('Content-Type'),(markdown?'text/markdown':'text/html')+'; charset=utf-8');
      if(value===b1){
        const head=await mf.dispatchFetch(origin+path,{method:'HEAD'});
        assert.equal(head.status,200);
        assert.equal(await head.text(),'');
        assert.equal(head.headers.get('Content-Type'),response.headers.get('Content-Type'));
        assert.equal((await mf.dispatchFetch(origin+path+'?environment=production')).status,404);
        assert.equal((await mf.dispatchFetch(origin+path,{method:'POST'})).status,404);
      }
    }
  }
});
