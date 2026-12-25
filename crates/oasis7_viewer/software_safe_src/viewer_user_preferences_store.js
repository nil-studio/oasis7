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
      const raw = windowRef?.localStorage?.getItem(storageKeyFor(name));
      return def.deserialize(raw);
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
    try {
      windowRef?.localStorage?.setItem(storageKeyFor(name), String(serialized));
      return true;
    } catch (_) {
      return false;
    }
  }

  return Object.freeze({
    read,
    storageKeyFor,
    write,
  });
}
