// @ts-check
export function resolveSafeStorage(holder = globalThis, kind = "localStorage") {
  if (!holder) return null;
  try {
    const candidate = kind === "direct" ? holder : holder[kind];
    if (candidate && typeof candidate.getItem === "function") {
      return candidate;
    }
    return null;
  } catch {
    return null;
  }
}

export function readSafeStorageItem(holder, key, kind = "localStorage") {
  const storage = resolveSafeStorage(holder, kind);
  if (!storage) return null;
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

export function writeSafeStorageItem(holder, key, value, kind = "localStorage") {
  const storage = resolveSafeStorage(holder, kind);
  if (!storage || typeof storage.setItem !== "function") return false;
  try {
    storage.setItem(key, String(value));
    return true;
  } catch {
    return false;
  }
}

export function removeSafeStorageItem(holder, key, kind = "localStorage") {
  const storage = resolveSafeStorage(holder, kind);
  if (!storage || typeof storage.removeItem !== "function") return false;
  try {
    storage.removeItem(key);
    return true;
  } catch {
    return false;
  }
}
