import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createBrowserGameDatabase } from "./browser_game_identity.js";
import { createOrthogonalOutboxDatabase } from "./orthogonal_browser_outbox.js";
import { callBrowserModel } from "./browser_model_provider.js";
import { createBrowserGameClient } from "./browser_game_client.js";
import { createBrowserModelSession } from "./browser_model_session.js";
import { BrowserDeviceModelPanel } from "./browser_device_model_panel.jsx";

describe("Viewer & Site Round-4 Slice 2 (#11454: B2, B3, B6, A3, U6)", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("B2: resets cached opening Promise after transient IndexedDB blocked/error failures in createBrowserGameDatabase and createOrthogonalOutboxDatabase", async () => {
    const makeFlakyIdb = () => {
      let calls = 0;
      const records = new Map();
      return {
        getCalls: () => calls,
        open() {
          calls += 1;
          const req = {};
          if (calls === 1) {
            queueMicrotask(() => req.onblocked?.());
          } else {
            queueMicrotask(() => {
              const db = {
                objectStoreNames: {
                  length: 1,
                  contains: (name) => name === "records",
                },
                onversionchange: null,
                close: vi.fn(),
                transaction(_name, _mode) {
                  const tx = {
                    durability: "strict",
                    oncomplete: null,
                    onabort: null,
                    onerror: null,
                    abort() {
                      queueMicrotask(() => tx.onabort?.());
                    },
                    objectStore() {
                      return {
                        get(k) {
                          const r = { result: records.get(k), onsuccess: null };
                          queueMicrotask(() => {
                            r.onsuccess?.();
                            queueMicrotask(() => tx.oncomplete?.());
                          });
                          return r;
                        },
                        put(v, k) {
                          records.set(k, v);
                        },
                      };
                    },
                  };
                  return tx;
                },
              };
              req.result = db;
              req.onsuccess?.();
            });
          }
          return req;
        },
      };
    };

    const gameIdb = makeFlakyIdb();
    const gameDb = createBrowserGameDatabase(gameIdb);
    await expect(gameDb.get("k1")).rejects.toMatchObject({ code: "indexeddb_blocked" });
    await expect(gameDb.update("k1", () => ({ ok: true }))).resolves.toEqual({ ok: true });
    expect(gameIdb.getCalls()).toBe(2);

    const outboxIdb = makeFlakyIdb();
    const outboxDb = createOrthogonalOutboxDatabase(outboxIdb);
    await expect(outboxDb.read("o1")).rejects.toMatchObject({ code: "outbox_storage_unavailable" });
    await expect(outboxDb.write("o1", () => ({ seq: 1 }))).resolves.toEqual({ seq: 1 });
    expect(outboxIdb.getCalls()).toBe(2);

    // Synchronous SecurityError throw on open() must reject with typed BrowserGameStorageError (no TDZ ReferenceError) and allow retry.
    let syncThrowGame = true;
    const syncGameDb = createBrowserGameDatabase({
      open(...args) {
        if (syncThrowGame) {
          syncThrowGame = false;
          throw new DOMException("Storage denied", "SecurityError");
        }
        return gameIdb.open(...args);
      },
    });
    await expect(syncGameDb.get("k1")).rejects.toMatchObject({
      name: "BrowserGameStorageError",
      code: "indexeddb_unavailable",
    });
    await expect(syncGameDb.get("k1")).resolves.toEqual({ ok: true });

    let syncThrowOutbox = true;
    const syncOutboxDb = createOrthogonalOutboxDatabase({
      open(...args) {
        if (syncThrowOutbox) {
          syncThrowOutbox = false;
          throw new DOMException("Storage denied", "SecurityError");
        }
        return outboxIdb.open(...args);
      },
    });
    await expect(syncOutboxDb.read("o1")).rejects.toMatchObject({
      name: "BrowserGameStorageError",
      code: "outbox_storage_unavailable",
    });
    await expect(syncOutboxDb.read("o1")).resolves.toEqual({ seq: 1 });
  });

  it("B3: does not hang on stalled reader.cancel() when callBrowserModel or createBrowserGameClient aborts oversized streams", async () => {
    const neverSettlingCancel = vi.fn(() => new Promise(() => {}));

    const oversizedProviderFetch = vi.fn(async () => ({
      ok: true,
      status: 200,
      headers: new Headers(),
      body: {
        getReader: () => ({
          read: vi.fn(async () => ({ done: false, value: new Uint8Array(300_000) })),
          cancel: neverSettlingCancel,
        }),
      },
    }));

    await expect(
      callBrowserModel({
        key: "sk-test-valid",
        messages: [{ role: "user", content: "ping" }],
        tools: [],
        maxOutputTokens: 32,
        fetchImpl: oversizedProviderFetch,
      }),
    ).rejects.toMatchObject({ code: "output_limit" });
    expect(neverSettlingCancel).toHaveBeenCalledTimes(1);

    const stalledGameCancel = vi.fn(() => new Promise(() => {}));
    const gameFetch = vi.fn(async (url) => {
      if (String(url).endsWith("/capabilities")) {
        return {
          ok: true,
          status: 200,
          json: async () => ({ csrf_token: "csrf-ok" }),
        };
      }
      return {
        ok: true,
        status: 200,
        headers: new Headers(),
        body: {
          getReader: () => ({
            read: vi.fn(async () => ({ done: false, value: new Uint8Array(2 * 1024 * 1024 + 64) })),
            cancel: stalledGameCancel,
          }),
        },
      };
    });

    const hex64 = "a".repeat(64);
    const client = createBrowserGameClient({
      config: {
        endpoint: "/api/public/hosted-account/v2",
        servicePublicKey: hex64,
        world: { world_id: "w1", genesis_digest: "g1" },
      },
      codec: {
        signingBytes: () => new Uint8Array([1, 2, 3]),
        verifyGatewayResponse: () => "{}",
        validate: (_k, _r, p) => p,
        build: () => "{}",
      },
      ownerSigner: { publicKeyHex: hex64, sign: async () => new Uint8Array(64) },
      executorSigner: { publicKeyHex: "b".repeat(64), sign: async () => new Uint8Array(64) },
      participantProofs: { owner: { id: "owner-1" }, admission: { id: "adm-1" } },
      agentId: "agent-0",
      recovery: {
        load: async () => ({ operations: [] }),
        remember: async (x) => x,
        settle: async () => {},
        hasUnresolved: async () => false,
        reconcile: async () => ({ operations: [] }),
      },
      fetchImpl: gameFetch,
    });

    await expect(client.ownerView()).rejects.toMatchObject({ code: "game_response_limit" });
    expect(stalledGameCancel).toHaveBeenCalledTimes(1);
  });

  it("A3: rejects beginExecution with 'stopped' if session is stopped or hidden while store.beginProbe is awaiting Web Lock", async () => {
    const map = new Map();
    const storage = {
      getItem: (k) => (map.has(k) ? map.get(k) : null),
      setItem: (k, v) => map.set(k, String(v)),
      removeItem: (k) => map.delete(k),
    };

    let releaseProbeGate;
    let gateNextLock = false;
    let queue = Promise.resolve();
    const locks = {
      request(_name, optionsOrFn, maybeFn) {
        const fn = typeof optionsOrFn === "function" ? optionsOrFn : maybeFn;
        const run = queue.then(async () => {
          const shouldPauseAfter = gateNextLock;
          gateNextLock = false;
          const out = await fn();
          if (shouldPauseAfter) {
            await new Promise((res) => {
              releaseProbeGate = res;
            });
          }
          return out;
        });
        queue = run.catch(() => {});
        return run;
      },
    };

    const fakeDoc = Object.assign(new EventTarget(), { visibilityState: "visible" });
    const fakeWin = new EventTarget();

    const session = createBrowserModelSession({
      accountId: "acc-r4-a3",
      storage,
      locks,
      documentRef: fakeDoc,
      windowRef: fakeWin,
      navigatorRef: { onLine: true },
    });

    try {
      await session.save("sk-secret-key", session.snapshot().revision);
      const rev = session.snapshot().revision;

      gateNextLock = true;
      const pendingBegin = session.beginExecution(rev);
      await vi.waitFor(() => {
        expect(typeof releaseProbeGate).toBe("function");
      });

      // Stop session (synchronously bumps generation via cancel(), then queues store.stop() behind current lock).
      const stopPromise = session.stop();
      releaseProbeGate();

      await expect(pendingBegin).rejects.toMatchObject({ code: "stopped" });
      await stopPromise;
      await expect(
        session.reserveExecution({ inputBytes: 64, maxOutputTokens: 32 }),
      ).rejects.toMatchObject({ code: "stopped" });
    } finally {
      session.dispose();
    }
  });

  it("B6: disables BrowserDeviceModelPanel local connection button when snapshot is null and guards site/assets/app.js standalone validation nodes", async () => {
    const [snap, setSnap] = createSignal({ revision: 3, phase: "idle", checked: false });
    const listeners = new Set();
    const probeSpy = vi.fn(async () => "available");
    const fakeDeviceSession = {
      snapshot: () => snap(),
      subscribe: (fn) => {
        listeners.add(fn);
        return () => listeners.delete(fn);
      },
      availability: vi.fn(async () => "available"),
      probe: probeSpy,
    };

    render(() => (
      <BrowserDeviceModelPanel
        locale="en"
        executionReady={true}
        session={fakeDeviceSession}
      />
    ));

    fireEvent.click(screen.getByRole("button", { name: "Check device capability" }));
    await vi.waitFor(() => {
      expect(fakeDeviceSession.availability).toHaveBeenCalledTimes(1);
    });

    const checkbox = screen.getByRole("checkbox");
    fireEvent.click(checkbox);
    const probeBtn = screen.getByRole("button", { name: "Check local model connection" });
    expect(probeBtn).not.toBeDisabled();

    // Nullify snapshot and notify subscribers: button must immediately become disabled without throwing.
    setSnap(null);
    for (const fn of listeners) fn();
    expect(probeBtn).toBeDisabled();
    fireEvent.click(probeBtn);
    expect(probeSpy).not.toHaveBeenCalled();

    // Also execute site/assets/app.js with a standalone [data-package-validation-copy] outside .preview-validation.
    const orphanNode = document.createElement("p");
    orphanNode.setAttribute("data-package-validation-copy", "");
    orphanNode.setAttribute("data-verified-release", "2026-06-03_v2");
    orphanNode.textContent = "Recorded validation note";
    document.body.appendChild(orphanNode);

    const appJsPath = resolve(process.cwd(), "../../site/assets/app.js");
    const appJsSource = readFileSync(appJsPath, "utf8");
    expect(() => {
      // eslint-disable-next-line no-new-func
      new Function(appJsSource)();
    }).not.toThrow();
    expect(orphanNode.textContent).toBe("Recorded validation note");
  });

  it("U6: strips unrendered inline Markdown backtick spans from HTML text nodes across all 8 public site pages", () => {
    const pages = [
      "site/index.html",
      "site/en/index.html",
      "site/deck/index.html",
      "site/deck/en/index.html",
      "site/doc/cn/index.html",
      "site/doc/en/index.html",
      "site/doc/cn/project-overview.html",
      "site/doc/en/project-overview.html",
    ];
    const tokenRe = /(<script\b[^>]*>[\s\S]*?<\/script>|<style\b[^>]*>[\s\S]*?<\/style>|<!--[\s\S]*?-->|<[^>]+>)/gi;

    for (const rel of pages) {
      const full = resolve(process.cwd(), "../..", rel);
      const html = readFileSync(full, "utf8");
      const textOnly = html
        .split(tokenRe)
        .filter((_, idx) => idx % 2 === 0)
        .join("");
      expect(textOnly, `${rel} should have no raw Markdown backticks in HTML text`).not.toMatch(/`[^`\n]+`/);
    }
  });
});
