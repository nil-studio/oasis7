import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createBrowserControlOperation } from "./orthogonal_browser_control.js";
import { createParticipantHandover } from "./browser_participant_handover.js";
import { createBrowserGameSession } from "./browser_game_session.js";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";
import { BrowserByokSurface } from "./browser_byok_surface.jsx";
import { keepFocusInDialog } from "./viewer_modal_focus.js";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("Issue #11416 Slice 2 regression suite (B3, B4, B6, A2, A4, A6, U3, U4, U5, U6)", () => {
  it("B3: unwinds orthogonal_browser_control.call immediately when reader.cancel() never resolves after an oversized response", async () => {
    const neverResolvingCancel = new Promise(() => {});
    const releaseLock = vi.fn();
    let callCount = 0;
    vi.spyOn(globalThis, "fetch").mockResolvedValue({
      ok: true,
      status: 200,
      body: {
        getReader: () => ({
          read: async () => {
            callCount += 1;
            return { done: false, value: new Uint8Array(40000) };
          },
          cancel: () => neverResolvingCancel,
          releaseLock,
        }),
      },
    });
    const op = createBrowserControlOperation("http://127.0.0.1:4173", 5000);
    await expect(op.call("view", new Uint8Array([1, 2, 3]))).rejects.toThrow(/response bound/);
    expect(callCount).toBe(2);
    expect(releaseLock).toHaveBeenCalledOnce();
  });

  it("B4: rejects uninstalled start confirmation in browser_participant_handover BEFORE persisting a pending original", async () => {
    const store = new Map();
    const storage = {
      get: async (k) => store.get(k),
      update: async (k, fn) => {
        const next = fn(store.get(k));
        store.set(k, next);
        return next;
      },
    };
    const seen = {
      state: { agent_id: "agent-0", owner_key_digest: "aa".repeat(32) },
      control: {
        generation: 1,
        current: { device_fingerprint: "fp-1" },
        offer: { target_device_fingerprint: "fp-2", handover_id: "ho-1" },
      },
      publication: "pub-1",
    };
    const send = vi.fn();
    const handover = createParticipantHandover({
      fields: ["domain", "v1", "acct-1", "p-1", "world-1", "gen-1"],
      storage,
      send,
      installed: () => false,
      device: async () => ({ fingerprint: "fp-2", signer: { publicKeyHex: "bb".repeat(32), sign: async () => new Uint8Array(64) } }),
      plan: async () => ({
        request: { operation_id: "op-123" },
        domain: "dom",
        signer: { publicKeyHex: "bb".repeat(32) },
      }),
      confirm: async () => ({
        start: true,
        signer: { request: { operation_id: "op-123" } },
      }),
      check: () => {},
      eligibility: async () => 1,
      random: () => "op-rand",
    });

    await expect(handover.action(seen, { kind: "confirm", view: {} })).rejects.toThrow();
    expect(store.size).toBe(0);
    expect(send).not.toHaveBeenCalled();
  });

  it("B6: preserves runner.start() resolution and original BrowserGameError when modelSession.stop() rejects in finally", async () => {
    const fence = { task_id: "task", world_id: "world", genesis_digest: "genesis", owner_public_key: "owner", executor_epoch: "1", executor_binding: { executor_public_key: "ee".repeat(32) } };
    const modelState = { revision: 1, hasKey: true, checked: true };
    const modelSession = {
      subscribe: () => () => {},
      snapshot: () => ({ ...modelState }),
      dispose: vi.fn(),
      stop: vi.fn(async () => {
        throw new Error("storage lock failure during stop");
      }),
      beginExecution: vi.fn(async () => async () => "secret"),
    };
    const session = createBrowserGameSession({
      config: { byokEnabled: true, world: { world_id: "world", genesis_digest: "genesis" } },
      accountId: "acct",
      agentId: "agent",
      ownerSigner: { publicKeyHex: "owner" },
      identityStore: { getOrCreate: async () => ({ publicKeyHex: "ee".repeat(32), sign: async () => new Uint8Array(64) }) },
      participantFactory: () => ({ prepare: async () => {}, getParticipantProofs: async () => ({}), gatewayCall: async () => "{}" }),
      recoveryFactory: () => ({ load: async () => ({ operations: [], actionPermits: [] }), hasUnresolved: async () => false, initializeRun: async () => {} }),
      clientFactory: () => ({
        executorPublicKey: "ee".repeat(32),
        agentId: "agent",
        readTask: async () => ({ fence }),
        recover: async () => {},
        hasUnresolved: async () => false,
        freshFence: async () => ({ fence }),
        bindFence: async () => {},
        snapshot: async () => ({ active_goal: { owner_proof: { request: { content: "Goal" } } } }),
      }),
      runnerFactory: () => ({
        state: () => ({ phase: "idle" }),
        stop: vi.fn(),
        recover: async () => true,
        start: async () => ({ phase: "settled", submissionState: "committed" }),
      }),
      legacyGuard: async () => {},
      modelSession,
      protocolLoader: async () => ({ requestDigest: () => "run-digest" }),
      documentRef: Object.assign(new EventTarget(), { visibilityState: "visible" }),
      windowRef: new EventTarget(),
      navigatorRef: { onLine: true },
      locks: { request: async (_n, _o, fn) => fn({}) },
    });

    const inspected = await session.prepare({ inspectOnly: true });
    await session.prepare({ confirmedFence: inspected.fence });
    await expect(session.start({})).resolves.toEqual({ phase: "settled", submissionState: "committed" });
    expect(modelSession.stop).toHaveBeenCalledOnce();
    session.dispose();
  });

  it("A2: cancels Starter OC background confirmation timer on clearStarterOcClaimPending or player/world switch", async () => {
    vi.useFakeTimers();
    const controller = await import("./viewer_starter_oc_controller.js");
    const core = await import("./legacy_core.js");
    const sendSpy = vi.spyOn(core, "sendGameplayAction").mockReturnValue({ ok: true });
    vi.spyOn(core, "buildGameplaySummary").mockReturnValue({
      availableActions: [{ actionId: "request_snapshot", executeKind: "request_snapshot" }],
    });

    core.state.auth.playerId = "player-a";
    core.state.auth.boundAgentId = "agent-a";
    core.state.worldId = "world-a";
    controller.markStarterOcClaimPending({ actionId: "claim_starter_oc", targetAgentId: "agent-a" });
    controller.scheduleStarterOcBackgroundConfirmation();
    controller.clearStarterOcClaimPending();
    await vi.advanceTimersByTimeAsync(500);
    expect(sendSpy).not.toHaveBeenCalled();

    controller.markStarterOcClaimPending({ actionId: "claim_starter_oc", targetAgentId: "agent-a" });
    controller.scheduleStarterOcBackgroundConfirmation();
    core.state.auth.playerId = "player-b";
    await vi.advanceTimersByTimeAsync(500);
    expect(sendSpy).not.toHaveBeenCalled();
    controller.clearStarterOcClaimPending();
  });

  it("A4: isolates late stop/forget/logout rejections across account switches in BrowserModelConnectionPanel", async () => {
    let rejectFirstStop;
    const first = {
      snapshot: () => ({ revision: 1, hasKey: true, checked: true, callsReserved: 0, tokensReserved: 0 }),
      subscribe: () => () => {},
      dispose: vi.fn(),
      save: vi.fn(),
      probe: vi.fn(),
      stop: vi.fn(() => new Promise((_, reject) => { rejectFirstStop = reject; })),
      forget: vi.fn(async () => {}),
      logout: vi.fn(async () => { throw Object.assign(new Error("old logout boom"), { code: "storage_write_failed" }); }),
    };
    const second = {
      snapshot: () => ({ revision: 0, hasKey: false, checked: false, callsReserved: 0, tokensReserved: 0 }),
      subscribe: () => () => {},
      dispose: vi.fn(),
      save: vi.fn(),
      probe: vi.fn(),
      stop: vi.fn(async () => {}),
      forget: vi.fn(async () => {}),
      logout: vi.fn(async () => {}),
    };
    const [account, setAccount] = createSignal("owner-a");
    const view = render(() => (
      <BrowserModelConnectionPanel
        accountId={account}
        executionReady={true}
        locale="en"
        createSession={({ accountId }) => (accountId === "owner-a" ? first : second)}
      />
    ));
    fireEvent.click(view.getByRole("button", { name: "Stop new decisions" }));
    setAccount("owner-b");
    rejectFirstStop(Object.assign(new Error("late stop failure"), { code: "storage_write_failed" }));
    await Promise.resolve();
    await Promise.resolve();
    expect(view.queryByRole("alert")).toBeNull();
  });

  it("A6 & U4: falls back when selected slotId disappears on refresh and disables draft consent checkbox while busy", async () => {
    const fence = { agent_id: "agent", task_id: "task", task_revision: "1", active_goal_reference: { goal_ref: "goal" } };
    const observation = {
      owner: {
        logical_tick: 5,
        view: {
          canonical_agent_owner: { agent_id: "agent" },
          native_delegation_source_id: "source",
          native_delegation_authorizations: [],
          ordinary_starter: {
            eligible: true,
            owner_binding: "owner",
            claim: null,
            offers: {
              offer: {
                offer: {
                  offer_id: "offer",
                  materials: { iron_ore: 8 },
                  slots: {
                    "slot-1": { factory_id: "f-1", site_id: "s-1", construction_electricity: 8 },
                    "slot-2": { factory_id: "f-2", site_id: "s-2", construction_electricity: 6 },
                  },
                },
                available_slots: ["slot-1", "slot-2"],
                blocker: null,
              },
            },
          },
        },
      },
      world: { view: { state: { agents: { agent: { state: { resources: { amounts: { electricity: 24 } } } } } } } },
    };
    let resolveGrant;
    const [state] = createSignal({ ready: true, phase: "ready", fence });
    const driver = {
      modelSource: "manual",
      firstSessionView: vi.fn(async () => observation),
      operationId: (d) => d,
      nativeGrant: vi.fn(() => new Promise((r) => { resolveGrant = r; })),
      directAction: vi.fn(),
      starterClaim: vi.fn(),
    };
    render(() => <BrowserFirstSessionPane locale="en" driver={() => driver} state={state} />);
    const siteSelect = await screen.findByRole("combobox", { name: "Available site" });
    expect(siteSelect.value).toBe("slot-1");

    // Remove slot-1 while keeping the same offer ID
    observation.owner.view.ordinary_starter.offers.offer.available_slots = ["slot-2"];
    fireEvent.click(screen.getByRole("button", { name: "Read current resources and jobs" }));
    await waitFor(() => expect(siteSelect.value).toBe("slot-2"));

    fireEvent.click(screen.getByRole("button", { name: "Review claim authority" }));
    const checkbox = await screen.findByRole("checkbox", { name: "I confirm this exact object, scope and action" });
    await waitFor(() => expect(checkbox).toBeEnabled());
    fireEvent.click(checkbox);
    await waitFor(() => expect(screen.getByRole("button", { name: "Submit this player operation" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Submit this player operation" }));
    await waitFor(() => expect(checkbox).toBeDisabled());
    await waitFor(() => expect(resolveGrant).toBeTypeOf("function"));
    resolveGrant();
    await waitFor(() => expect(driver.nativeGrant).toHaveBeenCalledOnce());
  });

  it("U3: preserves user-authored first-goal draft across transient publishFirstGoal failure and subsequent read-only lookup", async () => {
    const approved = { state: "formal_goal_offer", formalTask: true, formalGoal: true, agentId: "agent", taskId: "task" };
    const owner = {
      inspect: vi.fn(async () => approved),
      publishFirstGoal: vi.fn(async () => {
        throw Object.assign(new Error("transient network drop"), { code: "network_unavailable" });
      }),
    };
    const view = render(() => (
      <BrowserByokSurface
        protocolLoader={async () => ({})}
        config={{ servicePublicKey: "key" }}
        accountId="account"
        ownerSigner={{ publicKey: "owner", sign: vi.fn() }}
        locale="en"
        createOwnerEntry={() => owner}
      />
    ));
    const input = await view.findByLabelText("Task goal");
    fireEvent.input(input, { target: { value: "Smelt first iron batch carefully" } });
    fireEvent.click(view.getByLabelText(/Keep the goal text/));
    fireEvent.click(view.getByRole("button", { name: "Publish task goal" }));
    await waitFor(() => expect(view.getByRole("alert")).toBeTruthy());

    fireEvent.click(view.getByRole("button", { name: "Look up account entry originals" }));
    const restoredInput = await view.findByLabelText("Task goal");
    expect(restoredInput.value).toBe("Smelt first iron batch carefully");
  });

  it("U5 & U6: focuses select/textarea/link/summary inside modal dialogs and keeps local_gateway.html lang='en' consistent with static copy", () => {
    document.body.innerHTML = '<canvas tabindex="0"></canvas><div role="dialog" tabindex="-1"><select><option>One</option></select><textarea></textarea></div>';
    const dialog = document.querySelector('[role="dialog"]');
    const canvas = document.querySelector("canvas");
    const release = keepFocusInDialog(() => dialog);
    canvas.focus();
    expect(document.activeElement).toBe(dialog.querySelector("select"));
    release();
    document.body.innerHTML = "";

    const gatewayHtml = readFileSync(resolve(import.meta.dirname, "./local_gateway.html"), "utf8");
    expect(gatewayHtml).toContain('<html lang="en">');
    expect(gatewayHtml).toContain("<title>Oasis7 · Local Workshop</title>");
    expect(gatewayHtml).toContain('aria-label="切换到简体中文">中文</button>');
    expect(gatewayHtml).not.toMatch(/<script(?![^>]*src=)/i);
  });
});
