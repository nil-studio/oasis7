const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
export function browserControlOrigin(value) {
  if (typeof value !== "string" || value.length > 2048) throw new Error("invalid endpoint");
  const url = new URL(value), host = url.hostname;
  const local = host === "[::1]" || /^127(?:\.(?:0|[1-9][0-9]{0,2})){3}$/.test(host);
  if (url.origin !== value || url.username || url.password || url.search || url.hash
    || (url.protocol !== "https:" && !(url.protocol === "http:" && local))) throw new Error("exact HTTPS or numeric loopback origin required");
  return value;
}

/** One absolute operation budget, including local async work and bounded HTTP. */
export function createBrowserControlOperation(origin, timeout, lifecycle = {}) {
  const deadline = Math.min(performance.now() + timeout, lifecycle.deadline ?? Infinity);
  const check = () => { lifecycle.check?.(); if (performance.now() >= deadline) throw new Error("deadline; originals retained"); };
  const bounded = async (start, cleanup) => {
    check();
    const remaining = deadline - performance.now(); if (remaining <= 0) throw new Error("deadline; originals retained");
    let timer, finished = false;
    const work = Promise.resolve().then(() => { check(); return start(); }).then(value => { if (finished) cleanup?.(value); return value; });
    try {
      const result = await Promise.race([work, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error("deadline; originals retained")), remaining); })]);
      try { check(); } catch (error) { cleanup?.(result); throw error; }
      return result;
    }
    finally { finished = true; clearTimeout(timer); }
  };
  const call = async (kind, raw, cert) => {
    check();
    if (!(raw instanceof Uint8Array) || raw.length > 4096) throw new Error("request bound");
    const post = ["intent", "delegate", "revoke"].includes(kind);
    const path = kind === "view" ? "/v1/world/view" : `/v1/${kind === "intent" ? "intents" : `sessions/${kind}`}`;
    const headers = new Headers();
    if (post) headers.set("content-type", "application/octet-stream");
    else headers.set("x-oasis7-signed-request", hex(raw));
    if (cert) headers.set("x-oasis7-session-certificate", hex(cert));
    if ([...headers].reduce((sum, [k, v]) => sum + k.length + v.length + 4, origin.length + path.length + 256) > 16384) throw new Error("application header bound");
    if (lifecycle.beforeSend) await bounded(() => lifecycle.beforeSend(kind));
    check();
    const remaining = deadline - performance.now();
    if (remaining <= 0) throw new Error("deadline elapsed; originals retained");
    const controller = new AbortController(), timer = setTimeout(() => controller.abort(), remaining);
    let reader;
    try {
      const response = await fetch(origin + path, { method: post ? "POST" : "GET", headers,
        body: post ? raw : undefined, signal: controller.signal, redirect: "error", credentials: "omit", cache: "no-store" });
      if (!post && [502, 503, 504].includes(response.status)) {
        throw Object.assign(new Error("read transport unavailable"), { code: "read_unavailable" });
      }
      if (!response.ok || !response.body) throw new Error("HTTP rejected; originals retained");
      reader = response.body.getReader();
      const chunks = []; let size = 0;
      while (true) {
        const { value, done } = await reader.read();
        check();
        if (done) break;
        size += value.length;
        if (size > 65536) throw new Error("response bound; originals retained");
        chunks.push(value);
      }
      if (performance.now() >= deadline) throw new Error("response deadline; originals retained");
      const bytes = new Uint8Array(size); let offset = 0;
      for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
      return bytes;
    } catch (error) {
      if (!post && (error instanceof TypeError || controller.signal.aborted)) {
        throw Object.assign(new Error("read transport interrupted"), { code: "read_unavailable" });
      }
      throw error;
    } finally {
      clearTimeout(timer);
      if (reader) {
        void reader.cancel().catch(() => {});
        try { reader.releaseLock(); } catch {}
      }
    }
  };
  return { bounded, call, deadline, check, remaining: () => {
    const value = Math.floor(deadline - performance.now());
    if (value < 100) throw new Error("deadline; originals retained");
    return value;
  } };
}
