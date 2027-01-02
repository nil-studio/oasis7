// @ts-check
/**
 * L2 scoped async epoch tracker eliminating manual `let generation = 0` counters
 * across L3 (`.jsx`) view surfaces.
 */
export function createScopedEpochTracker() {
  let epoch = 0;
  let disposed = false;

  return Object.freeze({
    next() {
      const expected = ++epoch;
      return () => !disposed && expected === epoch;
    },
    capture() {
      const expected = epoch;
      return () => !disposed && expected === epoch;
    },
    invalidate() {
      epoch += 1;
      return epoch;
    },
    dispose() {
      disposed = true;
      epoch += 1;
    },
    current: () => epoch,
    isDisposed: () => disposed,
  });
}
