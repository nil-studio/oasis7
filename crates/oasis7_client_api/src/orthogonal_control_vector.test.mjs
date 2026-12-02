// Independent Node BigInt/Ed25519 consumer of the fixed numeric-CBOR vector.
import {readFileSync, writeFileSync} from 'node:fs';
import {createPrivateKey, createPublicKey, sign, verify} from 'node:crypto';
import assert from 'node:assert/strict';
const path = new URL('../../../fixtures/orthogonal-control/authority-nonce-v1.json', import.meta.url);
function head(major, n) {
  n = BigInt(n);
  if (n < 24n) return Buffer.from([major * 32 + Number(n)]);
  for (const [limit, width, code] of [[256n,1,24],[65536n,2,25],[4294967296n,4,26],[1n<<64n,8,27]]) {
    if (n < limit) {
      const out = Buffer.alloc(width + 1); out[0] = major * 32 + code;
      for (let i = width; i > 0; --i) { out[i] = Number(n & 255n); n >>= 8n; }
      return out;
    }
  }
  throw new Error('integer overflow');
}
function cbor(v) {
  if (typeof v === 'bigint' || typeof v === 'number') return head(0, v);
  if (typeof v === 'string') { const b = Buffer.from(v); return Buffer.concat([head(3,b.length),b]); }
  if (Array.isArray(v)) return Buffer.concat([head(4,v.length),...v.map(cbor)]);
  const pairs = Object.entries(v).map(([k,v]) => [cbor(k),cbor(v)]);
  pairs.sort((a,b) => a[0].length-b[0].length || Buffer.compare(a[0],b[0]));
  return Buffer.concat([head(5,pairs.length),...pairs.flat()]);
}
const key = createPrivateKey({key:Buffer.from('302e020100300506032b657004220420'+'07'.repeat(32),'hex'),format:'der',type:'pkcs8'});
const pub = createPublicKey(key);
const actor = [...pub.export({format:'der',type:'spki'}).subarray(-32)];
const request = {world_wire_id:Array(16).fill(1),actor_pubkey:actor,nonce:'18446744073709551615'};
assert.match(request.nonce,/^(0|[1-9][0-9]*)$/);
const image = cbor(['oasis7.world-service.v1','/v1/sessions/authority',{...request,nonce:BigInt(request.nonce)}]);
const signature = sign(null,image,key);
const expected = {request,canonical_hex:image.toString('hex'),signature_hex:signature.toString('hex')};
if (process.argv.includes('--generate')) writeFileSync(path,JSON.stringify(expected,null,2)+'\n');
const vector = JSON.parse(readFileSync(path));
assert.deepEqual(vector,expected);
assert.ok(verify(null,Buffer.from(vector.canonical_hex,'hex'),pub,Buffer.from(vector.signature_hex,'hex')));
assert.equal(JSON.parse(JSON.stringify(request)).nonce,request.nonce);
