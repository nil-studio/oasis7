import { describe, expect, it, vi } from "vitest";
import { installSession } from "./viewer_auth_session_module.js";
import { generateEphemeralEd25519Keypair } from "./viewer_auth_crypto.js";
import { createHostedMapAdmission } from "./viewer_hosted_map_admission.js";

const accountId = "player", agentId = "robot", world = "world";
const operation = "a".repeat(64);
const binding = () => ({ state: { status: "bound", agent_id: agentId, owner_key_digest: "owner",
  owner_generation: "1", control_generation: "0" } });
const pending = () => ({ state: { status: "pending", client_operation_id: operation }, local: { operation } });
function fixture() {
  const signal = new AbortController();
  const state = { worldId: world, connectionStatus: "connected", auth: {} };
  const session = vi.fn(async () => ({ ok: true, api_version: 2, authentication: { state: "authenticated" },
    account: { account_id: accountId } }));
  const join = vi.fn(async () => {
    state.auth = { source: "hosted_account_cookie", hostedAccountId: accountId, available: true, playerId: "p",
      deviceSessionId: "device", sessionEpoch: 1, publicKey: "pk", registrationStatus: "registered",
      runtimeStatus: "registered", boundAgentId: agentId };
  });
  const publish = vi.fn(), focus = vi.fn(() => true);
  const proof = { ownerControl: { rawJson: "{}" } };
  const participant = { inspect: vi.fn(async () => ({ state: "bound", agentId })),
    registerParticipant: vi.fn(async () => proof), continueOriginal: vi.fn(async () => proof) };
  const entry = { read: vi.fn(async () => binding()), openObserved: vi.fn(async () => ({ participant, operation, ownerSigner: { publicKeyHex: "same" } })),
    close: vi.fn() };
  const admission = createHostedMapAdmission({
    core: { state, joinHostedAccountWorld: join }, config: { world: { world_id: world } }, publish, timeoutMs: 3000,
    accountClient: { session }, firstOwner: () => entry,
    protocol: async () => ({ build: () => JSON.stringify(agentId) }),
  });
  const frame = (present = true, failed = false) => admission.surface({
    failed: () => failed, presents: (w, id) => present && w === world && id === agentId, focus,
  });
  frame();
  const play = original => admission.admit({ accountId, signal: signal.signal, original });
  return { session, state, signal, play, join, entry, publish, focus, participant, admission, frame };
}

describe("hosted map admission", () => {
  it("needs the participant, live control and the actual frame, then revokes on scope change", async () => {
    const f = fixture();
    f.frame(false);
    const attempt = f.play();
    await vi.waitFor(() => expect(f.join).toHaveBeenCalledOnce());
    expect(f.join.mock.calls[0][1]).toEqual({ takeover: false });
    expect(f.publish).not.toHaveBeenCalled();
    await f.play();
    expect(f.join).toHaveBeenCalledOnce();
    f.state.auth.runtimeStatus = "issued";
    f.frame();
    expect(f.focus).not.toHaveBeenCalled();
    f.state.auth.runtimeStatus = "registered";
    f.admission.observe();
    expect(await attempt).toEqual({ phase: "admitted" });
    expect(f.publish).toHaveBeenCalledWith({ accountId, agentId, world });
    expect(f.focus).toHaveBeenCalledWith(agentId);
    expect(f.participant.registerParticipant).not.toHaveBeenCalled();
    f.state.auth.sessionEpoch++;
    f.admission.observe();
    expect(f.publish).toHaveBeenLastCalledWith(null);
  });
  it("preserves admission through periodic renewal but drops a forced rebind", async () => {
    const f = fixture();
    expect((await f.play()).phase).toBe("admitted");
    const auth = f.state.auth;
    Object.assign(auth, { syncInFlight: true, registrationStatus: "registering", runtimeStatus: "registering",
      pendingRequestedAgentId: null, pendingForceRebind: false });
    f.admission.observe();
    Object.assign(auth, { syncInFlight: false, registrationStatus: "registered", runtimeStatus: "registered" });
    f.admission.observe();
    expect(f.publish).toHaveBeenCalledTimes(1);
    Object.assign(auth, { syncInFlight: true, registrationStatus: "registering", runtimeStatus: "registering",
      pendingForceRebind: true });
    f.admission.observe();
    expect(f.publish).toHaveBeenLastCalledWith(null);
  });
  it("allows the exclusive first enrollment and checks binding again after the frame", async () => {
    const f = fixture();
    f.entry.read.mockResolvedValueOnce({ state: { status: "unknown" }, generation: "3" });
    expect(await f.play()).toEqual({ phase: "admitted" });
    expect(f.participant.registerParticipant).toHaveBeenCalledOnce();
    expect(f.entry.read).toHaveBeenCalledTimes(2);
    expect(f.entry.close).toHaveBeenCalledOnce();
  });
  it("will only continue the precise saved unsent operation after an extra click", async () => {
    const f = fixture();
    f.entry.read.mockResolvedValueOnce(pending()).mockResolvedValueOnce(pending()).mockResolvedValueOnce(pending());
    f.participant.registerParticipant.mockRejectedValueOnce({ code: "participant_original_not_sent" });
    const next = await f.play();
    expect(next).toEqual({ phase: "confirm_original", original: operation });
    expect(f.participant.continueOriginal).not.toHaveBeenCalled();
    expect(await f.play(next.original)).toEqual({ phase: "admitted" });
    expect(f.participant.continueOriginal).toHaveBeenCalledWith(true);
  });
  it("never sends after an application replacement or possible delivery", async () => {
    const f = fixture();
    f.entry.read.mockResolvedValue(pending());
    expect((await f.play("b".repeat(64))).phase).toBe("verify_world");
    expect(f.entry.openObserved).not.toHaveBeenCalled();
    f.participant.registerParticipant.mockRejectedValueOnce({ code: "participant_registration_pending" });
    expect((await f.play()).phase).toBe("verify_world");
    expect(f.participant.continueOriginal).not.toHaveBeenCalled();
    expect(f.join).not.toHaveBeenCalled();
  });
  it.each([
    [{ state: { status: "unknown" } }, "world_unavailable"],
    [{ state: pending().state }, "control_elsewhere"],
    [{ state: { ...binding().state, control_generation: "2" } }, "control_elsewhere"],
  ])("does not create an owner on ambiguous or foreign bindings %s", async (value, phase) => {
    const f = fixture();
    f.entry.read.mockResolvedValue(value);
    expect(await f.play()).toEqual({ phase });
    expect(f.entry.openObserved).not.toHaveBeenCalled();
    expect(f.join).not.toHaveBeenCalled();
  });
  it("verifies the actual key again after first issuance and keeps lost rendering behind the gate", async () => {
    const f = fixture();
    f.entry.read.mockResolvedValueOnce(pending());
    f.entry.openObserved.mockResolvedValueOnce({ participant: f.participant, operation, ownerSigner: { publicKeyHex: "other" } });
    expect((await f.play()).phase).toBe("control_elsewhere");
    expect(f.publish).not.toHaveBeenCalled();
    expect((await f.play()).phase).toBe("admitted");
    f.frame(false, true);
    expect(f.publish).toHaveBeenLastCalledWith(null);
  });
  it("checks the account, registered owner and renderer again before dismissing", async () => {
    for (const change of ["account", "owner", "scope", "renderer"]) {
      const f = fixture();
      f.entry.read.mockResolvedValueOnce(binding()).mockImplementationOnce(async () => {
        const final = binding();
        if (change === "owner") final.state.owner_generation = "2";
        if (change === "scope") f.state.auth.sessionEpoch++;
        if (change === "account") f.session.mockResolvedValueOnce({ api_version: 2, ok: true,
          authentication: { state: "authenticated" }, account: { account_id: "other" } });
        if (change === "renderer") f.frame(false);
        return final;
      });
      expect((await f.play()).phase).not.toBe("admitted");
      expect(f.publish).not.toHaveBeenCalled();
    }
  });
  it("keeps the player behind the gate on a renderer failure or a cancelled mount", async () => {
    const f = fixture();
    f.frame(false, true);
    expect(await f.play()).toEqual({ phase: "render_failed" });
    f.frame(false);
    const next = f.play();
    await vi.waitFor(() => expect(f.entry.openObserved).toHaveBeenCalledTimes(2));
    f.signal.abort();
    expect((await next).phase).not.toBe("admitted");
    f.frame();
    expect(f.publish).not.toHaveBeenCalled();
  });
});

it("rechecks the installed device against the same account and task without admitting a successor as Owner", async () => {
  const f = fixture();
  const pair = await generateEphemeralEd25519Keypair();
  await installSession(f.state, { ...pair, available: true, playerId: "p", deviceSessionId: "device",
    sessionEpoch: 4, source: "hosted_account_cookie", hostedAccountId: accountId, registrationStatus: "registered",
    runtimeStatus: "registered", boundAgentId: agentId });
  const seen = () => ({
    state: { ...binding().state, control_generation: "2" },
    control: { generation: "2", logical_tick: "9", branch_id: "main", reorg_epoch: "0",
      policy_digest: "policy", binding_digest: "binding", account_key: "account",
      current: { device_fingerprint: pair.publicKey,
      remaining_batches: "2", grant_id: "allow", task_id: "smelt", valid_until_tick: "10" } },
    publication: { checkpoint_digest: "a", authority_context: "b", anchor: { position: 4,
      record_id: "c", active_authority_id: "d" } },
  });
  f.entry.read.mockImplementation(async () => seen());
  f.entry.matchesControlDevice = vi.fn(async b => b.control.current.device_fingerprint === pair.publicKey);
  expect(await f.play()).toEqual({ phase: "control_confirmed", remaining: "2" });
  expect(f.entry.read).toHaveBeenCalledTimes(2);
  function advanced() {
    const next = seen();
    next.publication.anchor.position++;
    next.publication.anchor.record_id = "new-record";
    next.publication.checkpoint_digest = "new-checkpoint";
    next.control.logical_tick = "10";
    return next;
  }
  f.entry.read.mockResolvedValueOnce(seen()).mockResolvedValueOnce(advanced());
  expect(await f.play()).toEqual({ phase: "control_confirmed", remaining: "2" });
  for (const mutate of [
    v => { v.publication.anchor.active_authority_id = "other"; },
    v => { v.publication.authority_context = "other"; },
    v => { v.publication.anchor.record_id = "c"; },
    v => { v.publication.checkpoint_digest = "a"; },
    v => { v.control.logical_tick = "8"; },
    v => { v.control.branch_id = "other"; },
    v => { v.control.reorg_epoch = "1"; },
    v => { v.control.policy_digest = "other"; },
    v => { v.control.binding_digest = "other"; },
  ]) {
    const late = advanced();
    mutate(late);
    f.entry.read.mockResolvedValueOnce(seen()).mockResolvedValueOnce(late);
    expect(await f.play()).toEqual({ phase: "verify_world" });
  }
  for (const mutate of [
    v => { v.control.current = null; },
    v => { v.state.control_generation = "3"; },
    v => { v.control.current.device_fingerprint = "old"; },
    v => { v.control.current.task_id = "other"; },
    v => { v.control.current.remaining_batches = "1"; },
    v => { v.publication.anchor.position--; },
    v => { v.publication.anchor.record_id = "other"; },
    v => { v.publication.checkpoint_digest = "other"; },
    v => { v.control.logical_tick = "10"; },
    v => { v.publication.authority_context = "other"; },
  ]) {
    const late = seen();
    mutate(late);
    f.entry.read.mockResolvedValueOnce(seen()).mockResolvedValueOnce(late);
    expect(await f.play()).toEqual({ phase: "verify_world" });
  }
  const inactive = seen();
  inactive.control.current = null;
  f.entry.read.mockResolvedValueOnce(inactive);
  expect(await f.play()).toEqual({ phase: "control_inactive" });
  f.state.auth = { ...f.state.auth };
  expect(await f.play()).toEqual({ phase: "control_elsewhere" });
  expect(f.entry.openObserved).not.toHaveBeenCalled();
  expect(f.join).not.toHaveBeenCalled();
  expect(f.publish).not.toHaveBeenCalled();
  expect(f.focus).not.toHaveBeenCalled();
});

it("retires a published Owner before checking a successor on the same gate", async () => {
  const f = fixture();
  expect(await f.play()).toEqual({ phase: "admitted" });
  const successor = { state: { ...binding().state, control_generation: "1" },
    control: { generation: "1", current: null } };
  f.entry.read.mockResolvedValue(successor);
  const recheck = f.play();
  expect(f.publish).toHaveBeenLastCalledWith(null);
  expect(await recheck).toEqual({ phase: "control_inactive" });
  f.admission.observe();
  expect(f.publish).toHaveBeenCalledTimes(2);
  expect(f.join).toHaveBeenCalledOnce();
  expect(f.entry.openObserved).toHaveBeenCalledOnce();
});

it("requires an exact approved generation and fresh slot epoch before joining as a device", async () => {
  const f = fixture();
  const pair = await generateEphemeralEd25519Keypair();
  const next = { ...binding(), deviceControl: true, control: {
    generation: "2", logical_tick: "10", branch_id: "main", reorg_epoch: "0",
    policy_digest: "policy", binding_digest: "binding", account_key: "account",
    current: { device_fingerprint: "fingerprint", remaining_batches: "1", grant_id: "g", task_id: "smelt", valid_until_tick: "12" } },
    publication: { checkpoint_digest: "a", authority_context: "b", anchor: { position: 5,
      record_id: "c", active_authority_id: "d" } } };
  next.state.control_generation = "2";
  const confirmed = { expectedEpoch: 4, generation: "2", fingerprint: "fingerprint", agentId };
  f.entry.read.mockResolvedValue(next);
  f.entry.deviceAction = vi.fn(async () => confirmed);
  f.entry.matchesControlDevice = vi.fn(async () => true);
  const panel = await f.admission.admit({ accountId, signal: f.signal.signal, devicePanel: true });
  expect(f.join).not.toHaveBeenCalled();
  for (const changed of [{ expectedEpoch: 3 }, { generation: "1" }, { fingerprint: "other" }, { agentId: "other" }]) {
    await expect(panel.run({ kind: "join", confirmed: { ...confirmed, ...changed } })).rejects.toThrow();
  }
  expect(f.join).not.toHaveBeenCalled();
  f.join.mockImplementationOnce(async () => {
    await installSession(f.state, { ...pair, available: true, playerId: "p", deviceSessionId: "device",
      sessionEpoch: 5, source: "hosted_account_cookie", hostedAccountId: accountId, registrationStatus: "registered",
      runtimeStatus: "registered", boundAgentId: agentId });
  });
  await expect(panel.run({ kind: "join", confirmed })).resolves.toEqual({ status: "installed" });
  expect(f.join).toHaveBeenCalledWith({ account_id: accountId }, { takeover: true, expectedEpoch: 4 });
  const lost = vi.fn();
  await panel.showMap(lost);
  expect(f.focus).toHaveBeenCalledWith(agentId);
  f.admission.observe();
  expect(lost).not.toHaveBeenCalled();
  f.state.auth.sessionEpoch++;
  f.admission.observe();
  expect(lost).toHaveBeenCalledOnce();
  expect(f.publish).not.toHaveBeenCalled();
  expect(f.entry.openObserved).not.toHaveBeenCalled();
  panel.close();
  await expect(panel.run({ kind: "status" })).rejects.toThrow();
});
