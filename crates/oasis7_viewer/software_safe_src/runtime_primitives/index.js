// @ts-check
export {
  BrowserGameStorageError,
  openRetryableIndexedDB,
  runTransientIndexedDBOperation,
} from "./indexed_db_primitive.js";
export {
  readBoundedByobStream,
  readBoundedByteStream,
  readBoundedStringStream,
  readBoundedUtf8Stream,
  releaseStreamReaderNonBlocking,
} from "./bounded_stream_primitive.js";
export { createScopedTimerRegistry } from "./scoped_timers_primitive.js";
export {
  readSafeStorageItem,
  removeSafeStorageItem,
  resolveSafeStorage,
  writeSafeStorageItem,
} from "./safe_storage_primitive.js";
export {
  hasPositiveViewportBox,
  normalizeFiniteCameraTelemetry,
  normalizeFiniteViewportBox,
} from "./viewport_geometry_primitive.js";
