import { describe, expect, it, vi } from "vitest";
import {
  BrowserGameStorageError,
  createScopedTimerRegistry,
  hasPositiveViewportBox,
  normalizeFiniteCameraTelemetry,
  normalizeFiniteViewportBox,
  openRetryableIndexedDB,
  readBoundedByobStream,
  readBoundedByteStream,
  readBoundedStringStream,
  readBoundedUtf8Stream,
  readSafeStorageItem,
  releaseStreamReaderNonBlocking,
  removeSafeStorageItem,
  resolveSafeStorage,
  runTransientIndexedDBOperation,
  writeSafeStorageItem,
} from "./index.js";

describe("L0 runtime_primitives (#11486 Slice ARCH-1)", () => {
  describe("openRetryableIndexedDB & runTransientIndexedDBOperation", () => {
    it("recovers from synchronous indexedDB.open throws and transient error/blocked events without TDZ or cache lock-out", async () => {
      let attemptCount = 0;
      const openedDb = {
        closed: false,
        objectStoreNames: { length: 1, contains: (name) => name === "records" },
        close() { this.closed = true; },
      };
      const fakeIdb = {
        open() {
          attemptCount += 1;
          if (attemptCount === 1) {
            throw new Error("SecurityError: synchronous denial");
          }
          const req = {};
          queueMicrotask(() => {
            if (attemptCount === 2) {
              req.onblocked?.();
              return;
            }
            req.result = openedDb;
            req.onupgradeneeded?.();
            req.onsuccess?.();
          });
          return req;
        },
      };

      const upgrades = [];
      const handle = openRetryableIndexedDB({
        indexedDBRef: fakeIdb,
        dbName: "test-db",
        version: 1,
        unavailableCode: "idb_unavailable",
        blockedCode: "idb_blocked",
        onUpgrade: () => upgrades.push("upgraded"),
      });

      await expect(handle.open()).rejects.toMatchObject({
        name: "BrowserGameStorageError",
        code: "idb_unavailable",
      });
      await expect(handle.open()).rejects.toMatchObject({
        name: "BrowserGameStorageError",
        code: "idb_blocked",
      });
      const db = await handle.open();
      expect(db).toBe(openedDb);
      expect(await handle.open()).toBe(openedDb);
      expect(attemptCount).toBe(3);
      expect(upgrades).toEqual(["upgraded"]);

      openedDb.onversionchange();
      expect(openedDb.closed).toBe(true);
      openedDb.closed = false;
      await handle.open();
      expect(attemptCount).toBe(4);
      handle.close();
      await Promise.resolve();
      expect(openedDb.closed).toBe(true);
    });

    it("closes invalid databases when validateDatabase fails and closes transient operations in finally", async () => {
      let closedCount = 0;
      const fakeIdb = {
        open() {
          const req = {};
          queueMicrotask(() => {
            req.result = {
              objectStoreNames: { length: 0, contains: () => false },
              close() { closedCount += 1; },
            };
            req.onsuccess?.();
          });
          return req;
        },
      };
      const handle = openRetryableIndexedDB({
        indexedDBRef: fakeIdb,
        dbName: "corrupt-db",
        validateDatabase: () => "schema_corrupt",
      });
      await expect(handle.open()).rejects.toBeInstanceOf(BrowserGameStorageError);
      expect(closedCount).toBe(1);

      let transientClosed = 0;
      const value = await runTransientIndexedDBOperation(
        {
          indexedDBRef: {
            open() {
              const req = {};
              queueMicrotask(() => {
                req.result = { tag: "transient-db", close() { transientClosed += 1; } };
                req.onsuccess?.();
              });
              return req;
            },
          },
          dbName: "transient-db",
        },
        async (db) => db.tag,
      );
      expect(value).toBe("transient-db");
      await Promise.resolve();
      expect(transientClosed).toBe(1);
    });
  });

  describe("bounded_stream_primitive", () => {
    it("reads bounded byte and UTF-8 streams and cancels stalled readers non-blockingly on overflow", async () => {
      let cancelCalled = 0;
      const neverSettlingCancel = () => {
        cancelCalled += 1;
        return new Promise(() => {});
      };
      const makeByteStream = (chunks) => {
        let index = 0;
        return {
          getReader() {
            return {
              async read() {
                if (index >= chunks.length) return { value: undefined, done: true };
                return { value: chunks[index++], done: false };
              },
              cancel: neverSettlingCancel,
              releaseLock() {},
            };
          },
        };
      };

      const okBytes = await readBoundedByteStream(
        makeByteStream([new Uint8Array([1, 2]), new Uint8Array([3])]),
        { maxBytes: 4 },
      );
      expect([...okBytes]).toEqual([1, 2, 3]);
      expect(cancelCalled).toBe(1);

      await expect(
        readBoundedUtf8Stream(
          makeByteStream([new TextEncoder().encode("hello"), new TextEncoder().encode(" world")]),
          {
            maxBytes: 6,
            createLimitError: () => new Error("utf8_bound"),
          },
        ),
      ).rejects.toThrow("utf8_bound");
      expect(cancelCalled).toBe(2);
    });

    it("handles BYOB streams and aborts stalled string streams immediately without hanging", async () => {
      const received = [];
      let byobDone = false;
      const byobStream = {
        getReader(opts) {
          expect(opts).toEqual({ mode: "byob" });
          return {
            async read(buf) {
              if (byobDone) return { value: new Uint8Array(buf.buffer, 0, 0), done: true };
              byobDone = true;
              const slice = new Uint8Array(buf.buffer, 0, 3);
              slice.set([9, 8, 7]);
              return { value: slice, done: false };
            },
            cancel: () => new Promise(() => {}),
            releaseLock() {},
          };
        },
      };
      await readBoundedByobStream(byobStream, {
        chunkBytes: 16,
        onChunk: (chunk) => received.push([...chunk]),
      });
      expect(received).toEqual([[9, 8, 7]]);

      const aborter = new AbortController();
      let stringCancelCalls = 0;
      let releaseHang;
      const stalledStringStream = {
        getReader() {
          return {
            read: () => new Promise((_, reject) => { releaseHang = reject; }),
            cancel() {
              stringCancelCalls += 1;
              releaseHang?.(new Error("aborted"));
              return new Promise(() => {});
            },
          };
        },
      };
      const reading = readBoundedStringStream(stalledStringStream, {
        maxBytes: 32,
        signal: aborter.signal,
        createCancelledError: () => new Error("stream_cancelled"),
      });
      aborter.abort();
      await expect(reading).rejects.toThrow("stream_cancelled");
      expect(stringCancelCalls).toBeGreaterThanOrEqual(1);
      expect(() => releaseStreamReaderNonBlocking(null)).not.toThrow();
    });
  });

  describe("createScopedTimerRegistry", () => {
    it("replaces named timeouts/intervals cleanly and suppresses callbacks after dispose()", () => {
      vi.useFakeTimers();
      try {
        const registry = createScopedTimerRegistry();
        const events = [];

        registry.setNamedTimeout("debounce", () => events.push("first"), 50);
        registry.setNamedTimeout("debounce", () => events.push("second"), 50);
        registry.setNamedInterval("poll", () => events.push("tick"), 40);
        expect(registry.hasNamed("debounce")).toBe(true);
        expect(registry.activeCount()).toBe(2);

        vi.advanceTimersByTime(55);
        expect(events).toEqual(["tick", "second"]);
        expect(registry.hasNamed("debounce")).toBe(false);

        registry.dispose();
        expect(registry.isDisposed()).toBe(true);
        expect(registry.activeCount()).toBe(0);
        expect(registry.scheduleTimeout(() => events.push("late"), 10)).toBeNull();
        vi.advanceTimersByTime(200);
        expect(events).toEqual(["tick", "second"]);
      } finally {
        vi.useRealTimers();
      }
    });
  });

  describe("safe_storage_primitive & viewport_geometry_primitive", () => {
    it("absorbs SecurityError / QuotaExceededError across storage getters and operations", () => {
      const hostileWindow = {
        get localStorage() {
          throw new Error("SecurityError");
        },
      };
      expect(resolveSafeStorage(hostileWindow, "localStorage")).toBeNull();
      expect(readSafeStorageItem(hostileWindow, "k")).toBeNull();
      expect(writeSafeStorageItem(hostileWindow, "k", "v")).toBe(false);
      expect(removeSafeStorageItem(hostileWindow, "k")).toBe(false);

      const store = new Map();
      const goodWindow = {
        localStorage: {
          getItem: (k) => store.has(k) ? store.get(k) : null,
          setItem: (k, v) => store.set(k, v),
          removeItem: (k) => store.delete(k),
        },
      };
      expect(writeSafeStorageItem(goodWindow, "theme", "terminal")).toBe(true);
      expect(readSafeStorageItem(goodWindow, "theme")).toBe("terminal");
      expect(removeSafeStorageItem(goodWindow, "theme")).toBe(true);
      expect(readSafeStorageItem(goodWindow, "theme")).toBeNull();
    });

    it("normalizes 0x0 collapsed viewports and non-finite camera telemetry without NaN", () => {
      expect(hasPositiveViewportBox({ width: 0, height: 540 })).toBe(false);
      expect(hasPositiveViewportBox({ width: 960, height: 540 })).toBe(true);
      expect(normalizeFiniteViewportBox({ width: 0, height: 0 }, { width: 960, height: 540 })).toEqual({
        width: 960,
        height: 540,
        collapsed: true,
      });
      expect(normalizeFiniteCameraTelemetry({ zoom: NaN, pan_x_px: undefined, pan_y_px: 12 })).toEqual({
        zoom: null,
        panXPx: null,
        panYPx: null,
        effectiveZoom: 1,
        effectivePanXPx: 0,
        effectivePanYPx: 12,
      });
      expect(normalizeFiniteCameraTelemetry({ zoom: 1.5, pan_x_px: -20, pan_y_px: 35 })).toEqual({
        zoom: 1.5,
        panXPx: -20,
        panYPx: 35,
        effectiveZoom: 1.5,
        effectivePanXPx: -20,
        effectivePanYPx: 35,
      });
    });
  });
});
