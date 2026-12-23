import { describe, expect, it, vi } from "vitest";
import { assertNoLegacyRun } from "./browser_legacy_run_guard.js";

const disabled = {
  ok: true, enabled: false, authenticated: false, executor_available: false,
  reason: "deployment_unavailable", presets: [],
};
const reply = cap => ({ ok: true, status: 200, json: async () => cap });

describe("deployment proof before browser execution", () => {
  it("uses one same-origin GET per check and never caches a previous approval", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(reply(disabled))
      .mockResolvedValueOnce(reply({ ...disabled, enabled: true }));
    const { signal } = new AbortController();
    await assertNoLegacyRun({ fetch, signal });
    await expect(assertNoLegacyRun({ fetch, signal })).rejects.toMatchObject({ code: "legacy_migration_required" });
    expect(fetch).toHaveBeenCalledTimes(2);
    for (const [url, options] of fetch.mock.calls) {
      expect(url).toBe("/v1/agent-client/capabilities");
      expect(options).toEqual({
        method: "GET", signal, credentials: "same-origin", mode: "same-origin",
        cache: "no-store", redirect: "error", referrerPolicy: "no-referrer",
        headers: { Accept: "application/json" },
      });
    }
  });

  it.each(["management_only", "session_execution", "unknown", undefined])(
    "blocks enabled policy %s without any connection lookup or mutation", async policy => {
      const fetch = vi.fn(async () => reply({
        ok: true, enabled: true, authenticated: true, executor_available: false,
        legacy_execution_policy: policy,
      }));
      await expect(assertNoLegacyRun({ fetch })).rejects.toMatchObject({ code: "legacy_migration_required" });
      expect(fetch).toHaveBeenCalledOnce();
    });

  it.each([
    null, {}, [], ...Object.keys(disabled).map(key => {
      const cap = { ...disabled };
      delete cap[key];
      return cap;
    }),
    { ...disabled, executor_available: true },
    { ...disabled, executor_available: "false" },
    { ...disabled, executor_available: null },
    { ...disabled, enabled: "false" },
    { ...disabled, authenticated: true },
    { ...disabled, authenticated: "false" },
    { ...disabled, reason: "authentication_required" },
    { ...disabled, legacy_execution_policy: "management_only" },
    { ...disabled, legacy_execution_policy: null },
    { ...disabled, run_state: "running" },
    { ...disabled, presets: [{}] },
    { ...disabled, presets: null },
  ])("rejects incomplete or contradictory evidence %j", async cap => {
    const fetch = vi.fn(async () => reply(cap));
    await expect(assertNoLegacyRun({ fetch })).rejects.toMatchObject({ code: "legacy_state_unknown" });
    expect(fetch).toHaveBeenCalledOnce();
  });

  it.each([202, 401, 404, 503])("does not accept a disabled body on HTTP %i", async status => {
    const fetch = vi.fn(async () => ({ ...reply(disabled), status, ok: status < 300 }));
    await expect(assertNoLegacyRun({ fetch })).rejects.toMatchObject({ code: "legacy_state_unknown" });
  });

  it("fails closed on transport and parsing errors without exposing response details", async () => {
    const fail = async () => { throw new Error("private-canary"); };
    for (const fetch of [fail, async () => ({ ...reply(disabled), json: fail })]) {
      await expect(assertNoLegacyRun({ fetch })).rejects.toMatchObject({
        code: "legacy_state_unknown", message: "legacy_state_unknown",
      });
    }
  });

  it("never sends after cancellation or trusts a late response", async () => {
    const controller = new AbortController();
    const fetch = vi.fn(async () => ({
      ...reply(disabled), json: async () => { controller.abort(); return disabled; },
    }));
    for (let i = 0; i < 2; i++) {
      await expect(assertNoLegacyRun({ fetch, signal: controller.signal })).rejects.toMatchObject({ code: "legacy_state_unknown" });
    }
    expect(fetch).toHaveBeenCalledOnce();
    expect(fetch.mock.calls[0][1].signal).toBe(controller.signal);
  });
});
