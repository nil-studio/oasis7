import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { webcrypto } from "node:crypto";
import { BrowserCanonicalEntry } from "./browser_canonical_entry.jsx";
import { createBrowserGameDatabase, createBrowserOwnerIdentity } from "./browser_game_identity.js";
import { continueBrowserOutbox } from "./browser_orthogonal_recovery.js";
import { openBrowserDelegatedSession } from "./orthogonal_browser_session.js";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";

vi.mock("./browser_game_identity.js", async original => ({ ...await original(), createBrowserGameDatabase: vi.fn() }));
vi.mock("./orthogonal_browser_session.js", () => ({ openBrowserDelegatedSession: vi.fn() }));
vi.mock("./viewer_runtime_config_module.js", () => ({ viewerRuntimeConfig: vi.fn() }));
afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.resetAllMocks(); });

const config = { endpoint: "/api/public/hosted-account/v2", servicePublicKey: "service", world: { world_id: "world", genesis_digest: "genesis" } };
const scope = { worldId: "world", genesisDigest: "genesis", accountId: "account" };
const account = id => ({ api_version: 2, ok: true, authentication: { state: "authenticated" }, account: { account_id: id } });
const signedOut = { api_version: 2, ok: true, authentication: { state: "expired" } };
const verify = () => fireEvent.click(screen.getByRole("button", { name: "Verify account and player identity" }));
const prepareButton = () => screen.findByRole("button", { name: "Prepare player, Agent and Task" });

function setup({ createSession, createModelStore, ...overrides } = {}) {
  const accountClient = { session: vi.fn(async () => account("account")) };
  const identity = async scope => ({ publicKeyHex: `owner-${scope.accountId}`, sign: vi.fn(async () => new Uint8Array(64)) });
  const identityStore = { getOrCreate: vi.fn(identity), getExisting: vi.fn(identity) };
  const inspect = vi.fn(async () => ({ state: "needs_task", agentId: "canonical-agent" })), prepare = vi.fn();
  const createOwnerEntry = vi.fn(() => ({ inspect, prepare, dispose: vi.fn() }));
  const view = render(() => <BrowserCanonicalEntry locale="en" config={config} accountClient={accountClient} identityStore={identityStore}
    surfaceProps={{ protocolLoader: async () => ({}), createOwnerEntry, createSession, createModelStore }} {...overrides} />);
  return { accountClient, identityStore, inspect, prepare, createOwnerEntry, view };
}

describe("ordinary canonical account entry", () => {
  it("opens from the signed-in account without a Viewer join or selected Agent", async () => {
    const f = setup();
    expect(await prepareButton()).toBeVisible();
    expect(f.identityStore.getOrCreate).toHaveBeenCalledWith(scope);
    expect(f.createOwnerEntry.mock.calls[0][0]).toMatchObject({ accountId: "account", ownerSigner: { publicKeyHex: "owner-account" } });
    expect(f.inspect).toHaveBeenCalledTimes(1);
    expect(f.prepare).not.toHaveBeenCalled();
  });

  it.each([true, false])("reopens the same durable owner in Continue after a reload (Viewer first = %s)", async viewerFirst => {
    vi.stubGlobal("crypto", webcrypto);
    vi.stubGlobal("isSecureContext", true);
    vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, json: async () => account("account") })));
    const records = new Map();
    const storage = {
      get: async key => structuredClone(records.get(key)),
      update: async (key, apply) => {
        records.set(key, structuredClone(apply(records.get(key))));
        return structuredClone(records.get(key));
      },
      close: vi.fn(),
    };
    const owners = () => createBrowserOwnerIdentity({ storage, cryptoImpl: webcrypto });
    const temporary = { publicKey: "ef".repeat(32), sign: vi.fn() };
    const viewer = { legacyAccountId: "account", legacyOwnerSigner: temporary };
    const first = setup({ identityStore: owners(), ...(viewerFirst ? viewer : {}) });
    await prepareButton();
    const owner = first.createOwnerEntry.mock.calls[0][0].ownerSigner;
    expect(owner.publicKeyHex).not.toBe(temporary.publicKey);
    expect((await owners().getExisting(scope)).publicKeyHex).toBe(owner.publicKeyHex);
    first.view.unmount();

    const reloaded = setup({ identityStore: owners(), ...viewer });
    await prepareButton();
    expect(reloaded.createOwnerEntry.mock.calls[0][0].ownerSigner.publicKeyHex).toBe(owner.publicKeyHex);
    reloaded.view.unmount();
    createBrowserGameDatabase.mockReturnValue(storage);
    viewerRuntimeConfig.mockReturnValue({ orthogonalContinue: config });
    const continueExisting = vi.fn(async check => { await check("authority"); return { retained: 0, oldEpochRequiresProof: [] }; });
    openBrowserDelegatedSession.mockResolvedValue({ continueExisting, close: vi.fn() });
    await expect(continueBrowserOutbox(new AbortController().signal)).resolves.toBe("reconciled");
    const [options, recovered] = openBrowserDelegatedSession.mock.calls[0];
    expect(recovered.publicKeyHex).toBe(owner.publicKeyHex);
    expect(JSON.parse(options.partitionJson).actor).toEqual(Array.from(Buffer.from(owner.publicKeyHex, "hex")));
    expect(continueExisting).toHaveBeenCalledOnce();
    expect(temporary.sign).not.toHaveBeenCalled();
    expect(records.size).toBe(1);
  });

  it("invalidates the old signer while rechecking and changes account and world independently", async () => {
    let current = config;
    const f = setup({ config: () => current });
    await prepareButton();
    const previous = f.createOwnerEntry.mock.calls[0][0];
    f.accountClient.session.mockResolvedValue(account("second"));
    verify();
    expect(previous.signal.aborted).toBe(true);
    await expect(previous.ownerSigner.sign(new Uint8Array())).rejects.toThrow("game_session_changed");
    await prepareButton();
    expect(f.identityStore.getOrCreate).toHaveBeenLastCalledWith({ ...scope, accountId: "second" });
    expect(f.createOwnerEntry.mock.calls.at(-1)[0].ownerSigner.publicKeyHex).toBe("owner-second");
    current = { ...config, world: { ...config.world, world_id: "other" } };
    verify();
    await prepareButton();
    expect(f.identityStore.getOrCreate).toHaveBeenLastCalledWith({ ...scope, worldId: "other", accountId: "second" });
  });

  it("refuses a changed or missing owner after rechecking the same scope", async () => {
    const f = setup();
    await prepareButton();
    f.identityStore.getExisting.mockResolvedValueOnce({ publicKeyHex: "different-owner", sign: vi.fn() })
      .mockRejectedValueOnce(Object.assign(new Error(), { code: "identity_missing" }));
    for (let n = 0; n < 2; n++) {
      verify();
      expect(await screen.findByRole("alert")).toHaveTextContent("Restore the original identity");
    }
    expect(f.createOwnerEntry).toHaveBeenCalledOnce();
    expect(f.identityStore.getOrCreate).toHaveBeenCalledOnce();
    expect(f.prepare).not.toHaveBeenCalled();
  });

  it("rejects account changes while opening the local identity", async () => {
    const session = vi.fn().mockResolvedValueOnce(account("account")).mockResolvedValueOnce(account("other"));
    const f = setup({ accountClient: { session } });
    expect(await screen.findByRole("alert")).toHaveTextContent("could not be verified");
    expect(f.createOwnerEntry).not.toHaveBeenCalled();
  });

  it.each([
    ["session_expired", true], ["session_revoked", true], ["switch", true], ["network_unavailable", false], ["same", false],
  ])("stops the previous executor and clears its model only on logout or switch (%s)", async (outcome, logout) => {
    const modelSession = { logout: vi.fn(async () => {}), snapshot: () => ({ hasKey: false }), subscribe: () => () => {} };
    const session = { modelSession, snapshot: () => ({ phase: "unprepared" }), subscribe: () => () => {}, dispose: vi.fn() };
    const f = setup({ createSession: () => session });
    f.inspect.mockResolvedValueOnce({ state: "ready", agentId: "canonical-agent" });
    await screen.findByRole("button", { name: "Inspect current task" });
    if (outcome === "switch") f.accountClient.session.mockResolvedValue(account("other"));
    else if (outcome !== "same") f.accountClient.session.mockRejectedValue({ code: outcome });
    verify();
    expect(session.dispose).toHaveBeenCalled();
    await waitFor(() => expect(screen.getByRole("button", { name: "Verify account and player identity" })).toBeEnabled());
    expect(modelSession.logout).toHaveBeenCalledTimes(logout ? 1 : 0);
    expect(screen.queryByRole("button", { name: "Inspect current task" })).toBeNull();
  });

  it("clears retained BYOK on canonical logout after selecting device from formal manual", async () => {
    const clear = vi.fn(async () => {}), deviceLogout = vi.fn(async () => {});
    const createSession = vi.fn(({ modelSource }) => ({
      modelSession: modelSource === "device" ? { logout: deviceLogout, snapshot: () => ({ source: "device", phase: "idle" }), subscribe: () => () => {} } : null,
      snapshot: () => ({ phase: "unprepared" }), subscribe: () => () => {}, stop: vi.fn(), dispose: vi.fn(),
    }));
    const f = setup({ createSession, createModelStore: () => ({ clear }), config: { ...config, byokEnabled: true } });
    f.inspect.mockResolvedValueOnce({ state: "ready", agentId: "canonical-agent" });
    const source = await screen.findByRole("combobox", { name: "AI connection" });
    expect(source.value).toBe("manual");
    fireEvent.change(source, { target: { value: "device" } });
    await waitFor(() => expect(createSession).toHaveBeenLastCalledWith(expect.objectContaining({ modelSource: "device" })));
    expect(clear).not.toHaveBeenCalled();
    f.accountClient.session.mockRejectedValue({ code: "session_revoked" });
    verify();
    await waitFor(() => expect(screen.getByRole("button", { name: "Verify account and player identity" })).toBeEnabled());
    expect(clear).toHaveBeenCalledOnce();
    expect(deviceLogout).not.toHaveBeenCalled();
    expect(screen.queryByRole("combobox", { name: "AI connection" })).toBeNull();
  });

  it("does not switch signers or retry when the participant authority rejects the owner", async () => {
    const f = setup();
    f.inspect.mockRejectedValueOnce(Object.assign(new Error(), { code: "participant_owner_mismatch" }));
    expect(await screen.findByText(/participant_owner_mismatch/)).toBeVisible();
    expect(f.createOwnerEntry).toHaveBeenCalledOnce();
    expect(f.identityStore.getOrCreate).toHaveBeenCalledOnce();
    expect(f.prepare).not.toHaveBeenCalled();
  });

  it.each([signedOut, { ...account("account"), api_version: 1 }, { ...account("account"), ok: false }])(
    "requires authenticated v2 evidence before touching the owner store", async reply => {
      const f = setup({ accountClient: { session: vi.fn(async () => reply) } });
      await waitFor(() => expect(screen.getByRole("button", { name: "Verify account and player identity" })).toBeEnabled());
      expect(f.identityStore.getOrCreate).not.toHaveBeenCalled();
      expect(f.createOwnerEntry).not.toHaveBeenCalled();
    },
  );
});
