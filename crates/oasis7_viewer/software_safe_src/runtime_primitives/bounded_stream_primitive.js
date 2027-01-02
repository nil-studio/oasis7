// @ts-check
import {
  readBoundedByobStream,
  readBoundedByteStream,
  readBoundedUtf8Stream,
  releaseStreamReaderNonBlocking,
} from "../browser_game_protocol.js";

export {
  readBoundedByobStream,
  readBoundedByteStream,
  readBoundedUtf8Stream,
  releaseStreamReaderNonBlocking,
};

const defaultEncoder = new TextEncoder();

export async function readBoundedStringStream(stream, {
  maxBytes,
  byteLength = (text) => defaultEncoder.encode(text).byteLength,
  signal,
  createInvalidStreamError = () => new Error("stream_unavailable"),
  createInvalidChunkError = () => new Error("stream_chunk_invalid"),
  createCancelledError = () => new Error("cancelled"),
  createLimitError = () => new Error("output_limit"),
} = {}) {
  if (typeof stream?.getReader !== "function") throw createInvalidStreamError();
  const reader = stream.getReader();
  const onAbort = () => releaseStreamReaderNonBlocking(reader);
  signal?.addEventListener("abort", onAbort, { once: true });
  let result = "";
  try {
    if (signal?.aborted) throw createCancelledError();
    for (;;) {
      let chunk;
      try {
        chunk = await reader.read();
      } catch (error) {
        if (signal?.aborted) throw createCancelledError();
        throw error;
      }
      const { value, done } = chunk;
      if (signal?.aborted) throw createCancelledError();
      if (done) break;
      if (typeof value !== "string") throw createInvalidChunkError();
      if (value.length > maxBytes || byteLength(result + value) > maxBytes) {
        throw createLimitError();
      }
      result += value;
    }
    return result;
  } finally {
    signal?.removeEventListener("abort", onAbort);
    releaseStreamReaderNonBlocking(reader);
  }
}
