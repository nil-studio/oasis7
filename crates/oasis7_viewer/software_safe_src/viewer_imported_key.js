// Imported account keys stay in this page's memory, without the gameplay key cache.
const encoder = new TextEncoder();
const prefix = Uint8Array.from([48,46,2,1,0,48,5,6,3,43,101,112,4,34,4,32]);
function hex(value) {
  if (typeof value !== "string" || !/^[0-9a-f]{64}$/i.test(value)) throw new Error("native_key_invalid");
  return Uint8Array.from(value.match(/../g), byte => parseInt(byte, 16));
}
function decode(value) {
  if (typeof value !== "string" || !/^[A-Za-z0-9_-]+$/.test(value)) throw new Error("native_challenge_invalid");
  return Uint8Array.from(atob(value.replace(/-/g, "+").replace(/_/g, "/")), c => c.charCodeAt(0));
}
function encode(value) { return btoa(String.fromCharCode(...new Uint8Array(value))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, ""); }
export function nativeSigningBytes(options) {
  const chunks = [encoder.encode("oasis7.identity.native.v1\0"), Uint8Array.of(1)];
  for (const value of [options.identity_service_id, options.environment_id, options.audience, options.purpose, options.account_context, options.operation_id]) {
    if (typeof value !== "string" || value.length > 4096) throw new Error("native_challenge_invalid");
    const bytes = encoder.encode(value); const size = new Uint8Array(4); new DataView(size.buffer).setUint32(0, bytes.length);
    chunks.push(size, bytes);
  }
  const nonce = decode(options.nonce); if (nonce.length !== 32) throw new Error("native_challenge_invalid");
  chunks.push(hex(options.public_key), nonce);
  for (const value of [options.issued_at, options.expires_at]) {
    if (!Number.isSafeInteger(value) || value < 0) throw new Error("native_challenge_invalid");
    const bytes = new Uint8Array(8); new DataView(bytes.buffer).setBigUint64(0, BigInt(value)); chunks.push(bytes);
  }
  const bytes = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0)); let offset = 0;
  for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
  return bytes;
}
export async function importAccountKey(publicHex, privateHex, crypto = globalThis.crypto) {
  const publicBytes = hex(publicHex.trim()); const seed = hex(privateHex.trim()); privateHex = "";
  if (!crypto?.subtle) throw new Error("native_key_unsupported");
  const pkcs8 = new Uint8Array(prefix.length + seed.length); pkcs8.set(prefix); pkcs8.set(seed, prefix.length);
  let key;
  try { key = await crypto.subtle.importKey("pkcs8", pkcs8, "Ed25519", false, ["sign"]); }
  catch { throw new Error("native_key_unsupported"); }
  finally { seed.fill(0); pkcs8.fill(0); }
  const verify = await crypto.subtle.importKey("raw", publicBytes, "Ed25519", false, ["verify"]);
  const proof = crypto.getRandomValues(new Uint8Array(32));
  if (!await crypto.subtle.verify("Ed25519", verify, await crypto.subtle.sign("Ed25519", key, proof), proof)) throw new Error("native_key_mismatch");
  return Object.freeze({ publicKey: publicHex.trim().toLowerCase(), async signChallenge(started, capability, intent, origin = globalThis.location.origin) {
    const o = started.options;
    if (!o || o.identity_service_id !== capability.identity_service_id || o.environment_id !== capability.environment_id || o.audience !== origin || o.purpose !== intent || o.public_key !== this.publicKey || o.operation_id !== started.ceremony_id || started.operation_id !== started.ceremony_id || !/^[A-Za-z0-9_-]{43}$/.test(started.ceremony_id) || (intent === "login" ? o.account_context !== "" : !o.account_context) || o.expires_at !== started.expires_at || o.expires_at <= Date.now() || o.issued_at > Date.now() + 5000 || o.expires_at - o.issued_at !== 120000) throw new Error("native_challenge_invalid");
    const bytes = nativeSigningBytes(o);
    if (encode(bytes) !== o.signed_bytes) throw new Error("native_challenge_invalid");
    return encode(await crypto.subtle.sign("Ed25519", key, bytes));
  } });
}

export function renderImportedKey(root, { account, busy, client, locale, run, onAuthenticated, isActive = () => true, reuseDisclosure = null }) {
  const modeKey = account ? "account" : "login";
  let activeLocale = locale;
  const applyLocale = (refs, nextLocale, nextBusy) => {
    activeLocale = nextLocale;
    const en = String(nextLocale || "").trim().toLowerCase().startsWith("en");
    const t = (zh, enText) => (en ? enText : zh);
    refs.section.disabled = Boolean(nextBusy);
    refs.summary.textContent = account
      ? t("管理账号密钥", "Manage account keys")
      : t("使用已绑定密钥登录", "Sign in with linked key");
    refs.legend.textContent = account
      ? t("导入账号密钥", "Import account key")
      : t("导入密钥登录", "Sign in with imported key");
    refs.hint.textContent = t(
      "仅支持已绑定的 Ed25519 账号密钥。私钥仅用于本页内存签名，退出或关闭页面后需重新导入。请勿输入钱包或节点私钥；此方式不具备通行密钥的抗钓鱼保护。",
      "Supports linked Ed25519 account keys only. The private key stays in page memory for signing and must be re-imported after signing out or closing the tab. Never enter wallet or node private keys; this method does not provide passkey phishing protection.",
    );
    const placeholder = t("64 位十六进制", "64 hex characters");
    refs.pubLabel.data = t("公钥", "Public key");
    refs.pub.placeholder = placeholder;
    refs.secretLabel.data = t("私钥种子", "Private key seed");
    refs.secret.placeholder = placeholder;
    if (account) {
      if (refs.buttons[0]) refs.buttons[0].textContent = t("绑定这把密钥到当前账号", "Link this key to current account");
      if (refs.buttons[1]) refs.buttons[1].textContent = t("加载已绑定密钥用于安全确认", "Load linked key for security confirmation");
    } else if (refs.buttons[0]) {
      refs.buttons[0].textContent = t("使用导入密钥登录", "Sign in with imported key");
    }
  };
  if (reuseDisclosure?.dataset?.importedKeyMode === modeKey && typeof reuseDisclosure.__updateImportedKeyLocale === "function") {
    reuseDisclosure.__updateImportedKeyLocale(locale, busy);
    root.append(reuseDisclosure);
    return reuseDisclosure;
  }
  const disclosure = document.createElement("details");
  disclosure.dataset.importedKeyMode = modeKey;
  const summary = document.createElement("summary");
  disclosure.append(summary);
  const section = document.createElement("fieldset"); section.className = "stack";
  const legend = document.createElement("legend");
  section.append(legend);
  const hint = document.createElement("p");
  section.append(hint);
  function input(type) {
    const row = document.createElement("label"); row.className = "stack";
    const labelNode = document.createTextNode("");
    const node = document.createElement("input"); node.type = type; node.autocomplete = "off"; node.spellcheck = false; node.maxLength = 64;
    row.append(labelNode, node); section.append(row);
    return { labelNode, node };
  }
  const { labelNode: pubLabel, node: pub } = input("text");
  const { labelNode: secretLabel, node: secret } = input("password");
  const buttons = [];
  function action(operation) {
    const button = document.createElement("button"); button.type = "button";
    button.addEventListener("click", () => {
      const publicHex = pub.value; let privateHex = secret.value; secret.value = ""; pub.value = "";
      // Import starts only on the explicit click; do not retain plaintext in render state.
      const signer = importAccountKey(publicHex, privateHex); privateHex = "";
      run(async () => { let key;
        try { key = await signer; } catch (error) {
          error.stage = String(activeLocale || "").trim().toLowerCase().startsWith("en") ? "Local key import" : "本地密钥导入";
          throw error;
        }
        if (isActive()) await operation(key); });
    });
    buttons.push(button);
    section.append(button);
  }
  if (account) {
    action(key => client.bindImportedKey(key));
    action(key => client.useImportedKey(key));
  } else action(async key => { await client.loginImportedKey(key); await onAuthenticated(); });
  const refs = { summary, section, legend, hint, pubLabel, pub, secretLabel, secret, buttons };
  disclosure.__updateImportedKeyLocale = (nextLocale, nextBusy) => applyLocale(refs, nextLocale, nextBusy);
  disclosure.__clearImportedKeyInputs = () => { pub.value = ""; secret.value = ""; disclosure.open = false; };
  applyLocale(refs, locale, busy);
  disclosure.append(section); root.append(disclosure);
  return disclosure;
}
