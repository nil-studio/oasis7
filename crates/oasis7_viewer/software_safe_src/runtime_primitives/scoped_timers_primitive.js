// @ts-check
export function createScopedTimerRegistry({
  setTimeoutImpl = (...args) => globalThis.setTimeout(...args),
  clearTimeoutImpl = (...args) => globalThis.clearTimeout(...args),
  setIntervalImpl = (...args) => globalThis.setInterval(...args),
  clearIntervalImpl = (...args) => globalThis.clearInterval(...args),
} = {}) {
  let disposed = false;
  const timeouts = new Set();
  const intervals = new Set();
  const named = new Map();

  function clearNamed(key) {
    const entry = named.get(key);
    if (!entry) return false;
    named.delete(key);
    if (entry.kind === "interval") {
      intervals.delete(entry.id);
      clearIntervalImpl(entry.id);
    } else {
      timeouts.delete(entry.id);
      clearTimeoutImpl(entry.id);
    }
    return true;
  }

  function scheduleTimeout(callback, delayMs) {
    if (disposed) return null;
    let id = null;
    id = setTimeoutImpl(() => {
      timeouts.delete(id);
      if (!disposed) callback();
    }, delayMs);
    timeouts.add(id);
    return id;
  }

  function setNamedTimeout(key, callback, delayMs) {
    clearNamed(key);
    if (disposed) return null;
    let id = null;
    id = setTimeoutImpl(() => {
      timeouts.delete(id);
      const current = named.get(key);
      if (current && current.id === id) named.delete(key);
      if (!disposed) callback();
    }, delayMs);
    timeouts.add(id);
    named.set(key, { kind: "timeout", id });
    return id;
  }

  function scheduleInterval(callback, intervalMs) {
    if (disposed) return null;
    const id = setIntervalImpl(() => {
      if (!disposed) callback();
    }, intervalMs);
    intervals.add(id);
    return id;
  }

  function setNamedInterval(key, callback, intervalMs) {
    clearNamed(key);
    if (disposed) return null;
    const id = setIntervalImpl(() => {
      if (!disposed) callback();
    }, intervalMs);
    intervals.add(id);
    named.set(key, { kind: "interval", id });
    return id;
  }

  function clearTimeoutHandle(id) {
    if (id === null || id === undefined) return;
    timeouts.delete(id);
    for (const [key, entry] of named.entries()) {
      if (entry.kind === "timeout" && entry.id === id) named.delete(key);
    }
    clearTimeoutImpl(id);
  }

  function clearIntervalHandle(id) {
    if (id === null || id === undefined) return;
    intervals.delete(id);
    for (const [key, entry] of named.entries()) {
      if (entry.kind === "interval" && entry.id === id) named.delete(key);
    }
    clearIntervalImpl(id);
  }

  function clearAll() {
    named.clear();
    for (const id of timeouts) clearTimeoutImpl(id);
    timeouts.clear();
    for (const id of intervals) clearIntervalImpl(id);
    intervals.clear();
  }

  function dispose() {
    disposed = true;
    clearAll();
  }

  return Object.freeze({
    isDisposed: () => disposed,
    hasNamed: (key) => named.has(key),
    activeCount: () => timeouts.size + intervals.size,
    scheduleTimeout,
    setNamedTimeout,
    scheduleInterval,
    setNamedInterval,
    clearNamed,
    clearTimeout: clearTimeoutHandle,
    clearInterval: clearIntervalHandle,
    clearAll,
    dispose,
  });
}
