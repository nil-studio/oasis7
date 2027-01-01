import {loadRecord} from './store.mjs';
const enc = new TextEncoder(), dec = new TextDecoder('utf-8', {fatal: true});
const hex = b => Array.from(new Uint8Array(b), x => x.toString(16).padStart(2, '0')).join('');
const unhex = s => { if (typeof s !== 'string' || s.length % 2 || !/^[0-9a-f]+$/.test(s)) throw Error('hex'); return Uint8Array.from(s.match(/../g), x => parseInt(x, 16)); };
const kek = h => /^[0-9a-f]{64}$/.test(h) ? crypto.subtle.importKey('raw', unhex(h), {name: 'AES-GCM'}, false, ['encrypt', 'decrypt']) : Promise.reject(Error('kek'));
export async function verifyAccessJws(jwkJson, signingInput, sigBytes) {
  try {
    const r = JSON.parse(jwkJson), ec = r.kty === 'EC';
    const jwk = ec ? {kty: 'EC', crv: r.crv, x: r.x, y: r.y} : {kty: 'RSA', alg: 'RS256', n: r.n, e: r.e};
    const key = await crypto.subtle.importKey('jwk', jwk, ec ? {name: 'ECDSA', namedCurve: 'P-256'} : {name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256'}, false, ['verify']);
    return await crypto.subtle.verify(ec ? {name: 'ECDSA', hash: 'SHA-256'} : {name: 'RSASSA-PKCS1-v1_5'}, key, sigBytes, signingInput);
  } catch { return false; }
}
export async function sealAccountCredential(kekHex, aadText, rawMaterial) {
  const plain = enc.encode(rawMaterial);
  if (!plain.byteLength || plain.byteLength > 5120) throw Error('bound');
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const cipher = await crypto.subtle.encrypt({name: 'AES-GCM', iv, additionalData: enc.encode(aadText), tagLength: 128}, await kek(kekHex), plain);
  return JSON.stringify({version: 1, iv: hex(iv), ciphertext: hex(cipher)});
}
export async function verifyAccountCredential(state, kekHex, recordKey, aadText) {
  return (await unsealAccountCredential(state, kekHex, recordKey, aadText)) !== null;
}
export async function unsealAccountCredential(state, kekHex, recordKey, aadText) {
  try {
    const raw = loadRecord(state, recordKey); if (!raw) return null;
    const rec = JSON.parse(raw);
    if (rec.version !== 1 || typeof rec.iv !== 'string' || rec.iv.length !== 24 || typeof rec.ciphertext !== 'string' || rec.ciphertext.length > 12288) return null;
    const plain = await crypto.subtle.decrypt({name: 'AES-GCM', iv: unhex(rec.iv), additionalData: enc.encode(aadText), tagLength: 128}, await kek(kekHex), unhex(rec.ciphertext));
    if (!plain.byteLength || plain.byteLength > 5120) return null;
    const text = dec.decode(plain);
    return text.length > 0 ? text : null;
  } catch { return null; }
}
