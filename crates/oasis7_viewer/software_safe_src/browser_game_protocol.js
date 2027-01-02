// Independent protocol WASM and L0 bounded-stream primitives shared across bundled and raw-H2 gateway modules.
export const BROWSER_GAME_PROTOCOL_MAX_JSON_BYTES = 4 * 1024 * 1024;
let loaded;
export function loadBrowserGameProtocol() {
  if (!loaded) loaded = (async () => {
    const url = new URL("./browser-game-client/oasis7_browser_game_client.js", import.meta.url).href;
    const bridge = await import(/* @vite-ignore */ url);
    await bridge.default({ module_or_path: new URL("./browser-game-client/oasis7_browser_game_client_bg.wasm", import.meta.url) });
    if (["world_signing_bytes", "world_request_digest", "world_verify_response", "world_verify_gateway_response", "world_validate", "world_build"].some((name) => typeof bridge[name] !== "function")) throw new Error("game_protocol_unavailable");
    return Object.freeze({
      signingBytes: bridge.world_signing_bytes,
      requestDigest: bridge.world_request_digest,
      verifyResponse: bridge.world_verify_response,
      verifyGatewayResponse: bridge.world_verify_gateway_response,
      validate: bridge.world_validate,
      build: bridge.world_build,
      OrthogonalSigner: bridge.BrowserOrthogonalSigner,
      OrthogonalSession: bridge.BrowserOrthogonalSession,
      OutboxState: bridge.BrowserOrthogonalOutbox,
    });
  })().catch(() => { loaded = null; throw new Error("game_protocol_unavailable"); });
  return loaded;
}

export function releaseStreamReaderNonBlocking(reader) {
  if (!reader) return;
  try {
    void Promise.resolve(reader.cancel()).catch(() => {});
  } catch {
    // Ignore synchronous cancellation failures on already-closed streams.
  }
  try {
    reader.releaseLock?.();
  } catch {
    // Pending read requests may still hold the lock while detaching.
  }
}

export async function readBoundedByteStream(stream, {
  maxBytes,
  wait = (step) => step(),
  afterRead,
  createInvalidStreamError = () => new Error("stream_unavailable"),
  createLimitError = () => new Error("stream_limit_exceeded"),
} = {}) {
  if (typeof stream?.getReader !== "function") throw createInvalidStreamError();
  const reader = stream.getReader();
  const chunks = [];
  let size = 0;
  try {
    for (;;) {
      const { value, done } = await wait(() => reader.read());
      afterRead?.();
      if (done) break;
      const chunkLength = value?.byteLength ?? value?.length ?? 0;
      size += chunkLength;
      if (size > maxBytes) throw createLimitError();
      if (chunkLength > 0) chunks.push(value);
    }
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, offset);
      offset += chunk.byteLength ?? chunk.length;
    }
    return bytes;
  } finally {
    releaseStreamReaderNonBlocking(reader);
  }
}

export async function readBoundedUtf8Stream(stream, {
  maxBytes,
  wait = (step) => step(),
  afterRead,
  createInvalidStreamError = () => new Error("stream_unavailable"),
  createLimitError = () => new Error("stream_limit_exceeded"),
} = {}) {
  if (typeof stream?.getReader !== "function") throw createInvalidStreamError();
  const reader = stream.getReader();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let size = 0;
  let text = "";
  try {
    for (;;) {
      const { value, done } = await wait(() => reader.read());
      afterRead?.();
      if (done) break;
      const chunkLength = value?.byteLength ?? value?.length ?? 0;
      size += chunkLength;
      if (size > maxBytes) throw createLimitError();
      text += decoder.decode(value, { stream: true });
    }
    text += decoder.decode();
    return text;
  } finally {
    releaseStreamReaderNonBlocking(reader);
  }
}

export async function readBoundedByobStream(stream, {
  chunkBytes = 65536,
  wait = (step) => step(),
  onChunk,
  createInvalidStreamError = () => new Error("stream_unavailable"),
  createChunkLimitError = () => new Error("stream_chunk_limit_exceeded"),
  createNoProgressError = () => new Error("stream_no_progress"),
} = {}) {
  if (typeof stream?.getReader !== "function") throw createInvalidStreamError();
  const reader = stream.getReader({ mode: "byob" });
  let buffer = new Uint8Array(chunkBytes);
  try {
    for (;;) {
      const { value, done } = await wait(() => reader.read(buffer));
      if (value?.length) {
        if (value.length > chunkBytes) throw createChunkLimitError();
        await onChunk?.(value);
        buffer = new Uint8Array(value.buffer);
      } else if (!done) {
        throw createNoProgressError();
      }
      if (done) break;
    }
  } finally {
    releaseStreamReaderNonBlocking(reader);
  }
}
