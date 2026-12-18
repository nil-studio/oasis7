import { describe, expect, it, vi } from "vitest";
import { invalidateAuthConnection } from "./viewer_auth_session_module.js";
import { createViewerPromptRequestModule } from "./viewer_prompt_request_module.js";

const ENHANCED = { negotiated: true, version: 2, capabilities: ["prompt_control_result_v1"], authorityEpoch: "authority-1" };
const NO_RESULTS = { negotiated: true, version: 2, capabilities: [], authorityEpoch: null };

function fixture(viewerProtocol = NO_RESULTS, deploymentMode = "hosted_public_join") {
  const state = {
    auth: { playerId: "player", publicKey: "key", sessionEpoch: 12, bindingEpoch: 9, boundAgentId: "agent" },
    hostedAccess: { deployment_mode: deploymentMode },
    promptDraft: { currentVersion: 3, rollbackTargetVersion: 2 },
    viewerProtocol,
  };
  const sendJson = vi.fn();
  const ensureHostedPlayerAuthAvailable = vi.fn();
  const ensureRegisteredPlayerSession = vi.fn();
  const requestHostedStrongAuthGrant = vi.fn(async () => ({ grant_id: "grant" }));
  const buildPromptControlAuthProof = vi.fn(async () => ({ nonce: 1 }));
  const queued = [];
  const prompt = createViewerPromptRequestModule({
    state,
    selectedAgentId: () => "agent",
    selectedAgentPromptProfile: () => ({ version: 3 }),
    currentBoundAgentControlError: () => null,
    promptControlReadinessError: () => null,
    attachPromptControlIdentity: (request) => {
      request.expected_authority_epoch = state.viewerProtocol.authorityEpoch;
      request.session_epoch = state.auth.sessionEpoch;
      request.binding_epoch = state.auth.bindingEpoch;
    },
    promptDraftValuesForRequest: () => ({}),
    nextRequestId: () => 17,
    createSemanticFeedback: () => ({}),
    snapshotSemanticFeedback: (feedback) => feedback,
    enqueueSemanticCommand: ({ execute }) => queued.push(execute),
    ensureHostedPlayerAuthAvailable,
    assertPromptFeedbackActive: () => {},
    assertSemanticCapability: () => {},
    ensureRegisteredPlayerSession,
    requestHostedStrongAuthGrant,
    buildPromptControlAuthProof,
    sendJson,
    schedulePromptControlAckTimeout: () => {},
    render: () => {},
  });
  return {
    state, prompt, queued, ensureHostedPlayerAuthAvailable, ensureRegisteredPlayerSession,
    requestHostedStrongAuthGrant, buildPromptControlAuthProof, sendJson,
  };
}

describe("Viewer Prompt protocol", () => {
  it.each([
    ["missing capability", NO_RESULTS],
    ["v1", { ...ENHANCED, version: 1 }],
    ["connection negotiating", { ...ENHANCED, negotiated: false }],
    ["malformed authority epoch", { ...ENHANCED, authorityEpoch: {} }],
    ["missing authority epoch", { ...ENHANCED, authorityEpoch: null }],
  ])("blocks Preview, Apply and Rollback before auth when %s", (_, protocol) => {
    const f = fixture(protocol);
    for (const mode of ["preview", "apply", "rollback"]) {
      expect(f.prompt.sendPromptControl(mode)).toMatchObject({
        ok: false, reason: expect.stringContaining("current Viewer connection"),
      });
    }
    expect(f.queued).toHaveLength(0);
    expect(f.ensureHostedPlayerAuthAvailable).not.toHaveBeenCalled();
    expect(f.ensureRegisteredPlayerSession).not.toHaveBeenCalled();
    expect(f.requestHostedStrongAuthGrant).not.toHaveBeenCalled();
    expect(f.buildPromptControlAuthProof).not.toHaveBeenCalled();
    expect(f.sendJson).not.toHaveBeenCalled();
  });

  it("requires negotiation and registration for trusted-local previews and writes", async () => {
    const unsupportedLocal = fixture(NO_RESULTS, "trusted_local_only");
    expect(unsupportedLocal.prompt.sendPromptControl("preview").ok).toBe(false);
    expect(unsupportedLocal.prompt.sendPromptControl("apply").ok).toBe(false);
    expect(unsupportedLocal.queued).toHaveLength(0);

    const local = fixture(ENHANCED, "trusted_local_only");
    local.state.auth.sessionEpoch = null;
    local.state.auth.bindingEpoch = null;
    local.ensureRegisteredPlayerSession.mockImplementation(async () => {
      local.state.auth.sessionEpoch = 42;
      local.state.auth.bindingEpoch = 11;
    });
    expect(local.prompt.sendPromptControl("preview").ok).toBe(true);
    expect(local.prompt.sendPromptControl("apply").ok).toBe(true);
    expect(local.prompt.sendPromptControl("rollback").ok).toBe(true);
    for (const execute of local.queued) await execute();
    expect(local.ensureRegisteredPlayerSession).toHaveBeenCalledWith("agent", { requireBindingEpoch: true });
    expect(local.sendJson.mock.calls.map(([frame]) => frame.command.mode)).toEqual(["preview", "apply", "rollback"]);
    for (const [frame] of local.sendJson.mock.calls) {
      expect(frame.command.request).toMatchObject({ session_epoch: 42, binding_epoch: 11 });
    }
    expect(local.requestHostedStrongAuthGrant).not.toHaveBeenCalled();
  });

  it.each(["preview", "apply", "rollback"])("sends %s with current enhanced authority and existing grant", async (mode) => {
    const f = fixture(ENHANCED);
    f.requestHostedStrongAuthGrant.mockResolvedValue({ grant_id: "grant" });
    expect(f.prompt.sendPromptControl(mode).ok).toBe(true);
    await f.queued[0]();
    expect(f.requestHostedStrongAuthGrant).toHaveBeenCalledWith(`prompt_control_${mode}`, "agent");
    expect(f.buildPromptControlAuthProof).toHaveBeenCalledWith(mode, expect.objectContaining({
      request_id: "pc-00000017", session_epoch: 12, binding_epoch: 9, expected_authority_epoch: "authority-1",
    }), f.state.auth);
    expect(f.sendJson).toHaveBeenCalledOnce();
    expect(f.sendJson).toHaveBeenCalledWith({
      type: "prompt_control",
      command: {
        mode,
        request: expect.objectContaining({
          request_id: "pc-00000017",
          expected_authority_epoch: "authority-1",
          strong_auth_grant: { grant_id: "grant" },
        }),
      },
    });
  });

  it("does not sign a preview after the Agent binding changes during authorization", async () => {
    const f = fixture(ENHANCED);
    f.requestHostedStrongAuthGrant.mockImplementation(async () => {
      f.state.auth.bindingEpoch++;
      return { grant_id: "grant" };
    });
    expect(f.prompt.sendPromptControl("preview").ok).toBe(true);
    await expect(f.queued[0]()).rejects.toThrow("binding changed");
    expect(f.buildPromptControlAuthProof).not.toHaveBeenCalled();
    expect(f.sendJson).not.toHaveBeenCalled();
  });

  it("refuses hosted preview without a grant", async () => {
    const f = fixture(ENHANCED);
    f.requestHostedStrongAuthGrant.mockResolvedValue(null);
    expect(f.prompt.sendPromptControl("preview").ok).toBe(true);
    await expect(f.queued[0]()).rejects.toThrow("strong auth");
    expect(f.buildPromptControlAuthProof).not.toHaveBeenCalled();
    expect(f.sendJson).not.toHaveBeenCalled();
  });

  it.each(["preview", "apply"])("does not start queued %s after a same-authority reconnect", async (mode) => {
    const f = fixture(ENHANCED);
    expect(f.prompt.sendPromptControl(mode).ok).toBe(true);
    invalidateAuthConnection();
    await expect(f.queued[0]()).rejects.toThrow("authority changed");
    expect(f.ensureHostedPlayerAuthAvailable).not.toHaveBeenCalled();
    expect(f.sendJson).not.toHaveBeenCalled();
  });

  it.each(["preview", "rollback"])("does not send a signed %s after a reconnect drops the capability", async (mode) => {
    const f = fixture(ENHANCED);
    f.buildPromptControlAuthProof.mockImplementation(async () => {
      invalidateAuthConnection();
      f.state.viewerProtocol = NO_RESULTS;
      return { nonce: 2 };
    });
    expect(f.prompt.sendPromptControl(mode).ok).toBe(true);
    await expect(f.queued[0]()).rejects.toThrow("current Viewer connection");
    expect(f.buildPromptControlAuthProof).toHaveBeenCalledOnce();
    expect(f.sendJson).not.toHaveBeenCalled();
  });
});
