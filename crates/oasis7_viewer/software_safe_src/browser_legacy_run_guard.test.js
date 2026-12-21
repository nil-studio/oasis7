import { describe, expect, it, vi } from "vitest";
import { createViewerModelConnectionClient } from "./viewer_model_connection_client.js";
import { assertNoLegacyRun } from "./browser_legacy_run_guard.js";
const client = (cap = { ok:true,enabled:true,authenticated:true,legacy_execution_policy:"management_only" }, items = []) => ({capabilities:vi.fn(async()=>cap),list:vi.fn(async()=>items)});
describe("legacy execution migration guard", () => {
 it("allows only explicit deployment disablement without listing", async()=>{
  const api=client({ok:true,enabled:false,authenticated:false,reason:"deployment_unavailable"}); await assertNoLegacyRun({client:api}); expect(api.list).not.toHaveBeenCalled();
 });
 it("requires a complete enabled authenticated list", async()=>{
  const api=client(undefined,[{state:"ready",run_state:"stopped",execution:{phase:"finished"}}]); await assertNoLegacyRun({client:api}); expect(api.list).toHaveBeenCalledOnce();
  for(const cap of [{ok:true,enabled:false},{ok:true,enabled:true,authenticated:false},{enabled:false}]) await expect(assertNoLegacyRun({client:client(cap)})).rejects.toMatchObject({code:"legacy_state_unknown"});
 });
 it("blocks both live run projections", async()=>{
  for(const item of [{state:"ready",run_state:"running"},{state:"ready",run_state:"stopped",execution:{phase:"running"}}]) await expect(assertNoLegacyRun({client:client(undefined,[item])})).rejects.toMatchObject({code:"legacy_run_active"});
 });
 it("does not interpret network/list corruption as no legacy run", async()=>{
  const api=client(); api.list.mockRejectedValue(new Error("network")); await expect(assertNoLegacyRun({client:api})).rejects.toMatchObject({code:"legacy_state_unknown"});
  api.capabilities.mockRejectedValue(new Error("network")); await expect(assertNoLegacyRun({client:api})).rejects.toMatchObject({code:"legacy_state_unknown"});
  for(const items of [null,[{}],[{state:"ready",run_state:"unknown"}]]) await expect(assertNoLegacyRun({client:client(undefined,items)})).rejects.toMatchObject({code:"legacy_state_unknown"});
 });
});

it("rejects an empty session list when the server can still start legacy workers", async () => {
 for (const policy of ["session_execution", "unrecognized", undefined]) {
  const api=client({ok:true,enabled:true,authenticated:true,legacy_execution_policy:policy},[]);
  await expect(assertNoLegacyRun({client:api})).rejects.toMatchObject({code:"legacy_migration_required"});
  expect(api.list).not.toHaveBeenCalled();
 }
});

describe("legacy execution guard with the production model connection decoder", () => {
  const management = { ok: true, enabled: true, authenticated: true, legacy_execution_policy: "management_only" };
  const disabled = { ok: true, enabled: false, authenticated: false, reason: "deployment_unavailable" };
  const stopped = { id: "connection", version: 1, state: "ready", run_state: "stopped" };
  function decodedClient(capabilities, ...connections) {
    const fetch = vi.fn(async (path) => ({
      ok: true,
      json: async () => path.endsWith("/capabilities")
        ? capabilities
        : { ok: true, page_limit: 64, connections, list_cut: "fixture-cut", next_cursor: null },
    }));
    return { api: createViewerModelConnectionClient({ fetch }), fetch };
  }

  it.each([1, 2, 3])("fails closed if read %i returns after cancellation and stops pagination", async (cancelAt) => {
    const controller = new AbortController();
    const responses = [
      management,
      { page_limit: 64, connections: [stopped], list_cut: "cut", next_cursor: "next" },
      { page_limit: 64, connections: [], list_cut: "cut", next_cursor: null },
    ];
    const fetch = vi.fn(async () => ({
      ok: true,
      json: async () => {
        if (fetch.mock.calls.length === cancelAt) controller.abort();
        return responses.shift();
      },
    }));
    const client = createViewerModelConnectionClient({ fetch });
    await expect(assertNoLegacyRun({ client, signal: controller.signal })).rejects.toMatchObject({ code: "legacy_state_unknown" });
    expect(fetch).toHaveBeenCalledTimes(cancelAt);
    for (const [, options] of fetch.mock.calls) expect(options.signal).toBe(controller.signal);
  });

  it.each([
    { ...disabled, executor_available: true },
    { ...disabled, executor_available: "false" },
    { ...disabled, executor_available: null },
    { ...management, executor_available: true },
    { ...disabled, enabled: undefined },
    { ...disabled, enabled: "false" },
    { ...disabled, authenticated: undefined },
    { ...disabled, authenticated: true },
    { ...disabled, authenticated: "false" },
    { ...disabled, reason: "authentication_required" },
    { ...disabled, legacy_execution_policy: "session_execution" },
    { ...disabled, legacy_execution_policy: "unrecognized" },
    { ...disabled, legacy_execution_policy: null },
    { ...management, authenticated: 1 },
  ])("does not mistake a malformed or contradictory capability for disabled: %j", async (capabilities) => {
    const { api, fetch } = decodedClient(capabilities);
    await expect(assertNoLegacyRun({ client: api })).rejects.toMatchObject({ code: "legacy_state_unknown" });
    expect(fetch).toHaveBeenCalledOnce();
  });

  it.each([
    { state: undefined },
    { state: ["ready"] },
    { run_state: undefined },
    { run_state: "unrecognized" },
    { execution: false },
    { execution: [] },
    { execution: {} },
    { execution: { phase: "unrecognized", raw_key: "private-canary" } },
  ])("does not lose unknown execution evidence: %j", async (entry) => {
    const { api } = decodedClient(management, { ...stopped, ...entry });
    await expect(assertNoLegacyRun({ client: api })).rejects.toMatchObject({ code: "legacy_state_unknown" });
    if (entry.execution != null) expect((await api.list())[0].execution).toEqual({ phase: "unknown" });
  });

  it("distinguishes an explicitly disabled deployment from legitimate absence of an execution", async () => {
    const { api, fetch } = decodedClient(disabled);
    await assertNoLegacyRun({ client: api });
    expect(fetch).toHaveBeenCalledOnce();

    for (const entries of [[], [stopped], [{ ...stopped, execution: null }], [{ ...stopped, execution: { phase: "finished" } }]]) {
      await assertNoLegacyRun({ client: decodedClient(management, ...entries).api });
    }
    await expect(assertNoLegacyRun({
      client: decodedClient(management, { ...stopped, execution: { phase: "running" } }).api,
    })).rejects.toMatchObject({ code: "legacy_run_active" });
  });
});
