import {resolve} from 'node:path';
import {gateway} from './account-sites.mjs';
const index='/accounts/admin';

// Use real Chrome form encoding and Origin/Fetch Metadata. Only Access is simulated.
// All browser requests are confined to the disposable workerd fixture.
export async function gatewayBrowser(mf,writer,persist,run) {
  const {loadPlaywright,browserExecutablePath,fullBrowserLaunchOptions} =
    await import('../../../../scripts/playwright-module-loader.mjs');
  const {chromium}=loadPlaywright(import.meta.url);
  const {createServer}=await import('node:https');
  const {execFileSync}=await import('node:child_process');
  const {readFileSync}=await import('node:fs');
  const {buffer}=await import('node:stream/consumers');
  const host=new URL(gateway).hostname;
  const key=resolve(persist,'local.key'), cert=resolve(persist,'local.crt');
  execFileSync('openssl',['req','-x509','-newkey','rsa:2048','-nodes','-days','1',
    '-subj','/CN='+host,'-keyout',key,'-out',cert],{stdio:'ignore'});
  let identity=writer, posts=0, browser;
  // Playwright request interception runs before Chrome supplies Sec-Fetch-Site.
  // Receive the final headers over loopback TLS instead of inventing that header.
  const edge=createServer({key:readFileSync(key),cert:readFileSync(cert)},async(req,res)=>{
    try {
      if(req.headers.host!==host || !req.url.startsWith(index) || !['GET','POST'].includes(req.method))
        return res.writeHead(404).end();
      const headers={...req.headers,'cf-access-jwt-assertion':identity};
      const write=req.method==='POST';
      if(write) {
        posts++;
        if(headers.origin!==gateway || headers['sec-fetch-site']!=='same-origin')
          return res.writeHead(412).end();
      }
      const response=await mf.dispatchFetch(gateway+req.url,{
        method:req.method,headers,...(write?{body:await buffer(req)}:{}),
      });
      const output=Object.fromEntries(response.headers);
      delete output['content-length'];
      res.writeHead(response.status,output).end(await response.text());
    } catch { res.destroy(); }
  });
  await new Promise((done,reject)=>edge.once('error',reject).listen(0,'127.0.0.1',done));
  try {
    browser=await chromium.launch({...fullBrowserLaunchOptions(browserExecutablePath()),args:[
      '--no-proxy-server','--host-resolver-rules=MAP '+host+' 127.0.0.1:'+edge.address().port+', MAP * ~NOTFOUND',
    ]});
    const context=await browser.newContext({locale:'zh-CN',serviceWorkers:'block',ignoreHTTPSErrors:true});
    context.setDefaultTimeout(12000);
    await run(context,subject=>{identity=subject;},()=>posts);
  } finally {
    edge.close();
    edge.closeAllConnections();
    await browser?.close();
  }
}
