import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {createServer} from 'node:http';
import {isAbsolute} from 'node:path';
import {buffer} from 'node:stream/consumers';
import {promisify} from 'node:util';

export async function registerPair(context,login,url,until,environment){
  login('writer');
  const tab=await context.newPage();
  tab.on('dialog',d=>d.accept());
  async function write(action,values){
    assert.equal((await tab.goto(url)).status(),200);
    const card=tab.locator('details').filter({has:tab.locator('input[value="'+action+'"]')});
    await card.locator('summary').click();
    for(const [key,value] of Object.entries(values))await card.locator('[name="'+key+'"]').fill(value);
    const [res]=await Promise.all([
      tab.waitForResponse(r=>r.request().method()==='POST'),card.locator('button').click(),
    ]);
    assert.equal(res.status(),200);
    await tab.getByText('已提交',{exact:true}).waitFor();
    assert.ok(!(await tab.content()).includes('cutover-test-material'));
  }
  for(const id of ['a','b']){
    await write('create_account',{account_ref:id,account_id:environment+'-id-'+id,alias:'Account '+id,
      provider:'oasis7',sealed_material:'cutover-test-material-'+environment+'-'+id});
    await write('upsert_grant',{grant_ref:'grant-'+id,caller_id:'caller',account_ref:id,
      expires_at_unix:String(until-5)});
  }
  await tab.close();
}

// Terminate the Rust test-only loopback transport on a distinct port per site.
// No destination comes from the request. Preserve the MCP path, body and bearer.
export async function nativeCutover(binary,dispatch,origins){
  assert.ok(isAbsolute(binary));
  const servers=[],env={};
  let retiredCalls=0;
  try{
    for(const [name,origin] of Object.entries(origins)){
      const server=createServer(async(req,res)=>{
        try{
          const host='127.0.0.1:'+server.address().port;
          if(req.method!=='POST'||req.url!=='/accounts/mcp'||req.headers.host!==host||
             req.headers.origin!=='http://'+host||req.headers['content-type']!=='application/json')
            return res.writeHead(400).end();
          const reply=await dispatch(origin+req.url,{method:'POST',headers:{
            Origin:origin,Authorization:req.headers.authorization,'Content-Type':'application/json',
          },body:await buffer(req)});
          if(name==='RETIRED'){
            assert.equal(reply.status,410);
            assert.equal(reply.headers.get('Location'),null);
            retiredCalls++;
          }
          res.writeHead(reply.status,{'Content-Type':reply.headers.get('Content-Type')}).end(await reply.text());
        }catch{res.destroy();}
      });
      await new Promise((done,reject)=>server.once('error',reject).listen(0,'127.0.0.1',done));
      servers.push(server);
      env['OASIS7_TEST_'+name+'_PORT']=String(server.address().port);
    }
    const test='account_service_identity::tests::cutover::workerd_cutover';
    const {stdout}=await promisify(execFile)(binary,['--exact',test,'--ignored','--color','never'],
      {env,timeout:30000});
    assert.ok(stdout.includes('test '+test+' ... ok'));
    assert.equal(retiredCalls,1);
  }finally{
    for(const server of servers){
      server.close();
      server.closeAllConnections();
    }
  }
}
