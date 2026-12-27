import {createHash} from 'node:crypto';
import {resolve, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
export const gateway = 'https://gateway.example.test';
export const issuer = 'https://team.cloudflareaccess.com';
export const token = '98'.repeat(32);
export const fingerprint = key => createHash('sha256').update(Buffer.from(key,'hex')).digest('hex');

export function worker(name, bindings, entry, serviceBindings = {}) {
  const module = (file, type = 'ESModule') => ({type, path: resolve(root, 'build', file)});
  return {
    name, modulesRoot: root, compatibilityDate: '2026-10-25', cf: false,
    modules: [...entry, module('index.js'), module('index_bg.wasm','CompiledWasm')],
    durableObjects: {DEV_TEST_ACCOUNTS:{className:'DevTestAccounts',useSQLite:true}},
    bindings, serviceBindings,
    outboundService: () => { throw Error('no external network'); },
  };
}

export function fixture(site, secret, alias, expiry) {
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
      ...this.extraBindings,
    },['environment_target.mjs','entry.mjs'].map(file => ({
      path:resolve(root,'build',file),type:'ESModule',
    })));
  }};
}
