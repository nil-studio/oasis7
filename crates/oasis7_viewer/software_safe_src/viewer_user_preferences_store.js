import { readSafeStorageItem, writeSafeStorageItem } from "./runtime_primitives/safe_storage_primitive.js";

const CANONICAL_VIEWER_ENTRY_SEGMENTS = new Set(["/viewer.html", "/"]);

export function resolveViewerPreferenceStorageSegment(windowRef) {
  const pathname = windowRef?.location?.pathname || "/viewer.html";
  if (CANONICAL_VIEWER_ENTRY_SEGMENTS.has(pathname)) {
    return "viewer";
  }
  return pathname;
}

export function createViewerUserPreferencesStore({ windowRef, definitions }) {
  function definitionFor(name) {
    const def = definitions?.[name];
    if (!def) {
      throw new Error(`unknown viewer preference: ${name}`);
    }
    return def;
  }

  function storageKeyFor(name) {
    const def = definitionFor(name);
    return `${def.storagePrefix}:${resolveViewerPreferenceStorageSegment(windowRef)}`;
  }

  function read(name) {
    const def = definitionFor(name);
    try {
      return def.deserialize(readSafeStorageItem(windowRef, storageKeyFor(name), "localStorage"));
    } catch (_) {
      return def.fallbackValue;
    }
  }

  function write(name, value) {
    const def = definitionFor(name);
    const serialized = def.serialize(value);
    if (serialized === null || serialized === undefined) {
      return false;
    }
    return writeSafeStorageItem(windowRef, storageKeyFor(name), String(serialized), "localStorage");
  }

  return Object.freeze({
    read,
    storageKeyFor,
    write,
  });
}
