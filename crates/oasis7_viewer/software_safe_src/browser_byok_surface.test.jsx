import { createSignal } from "solid-js";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { BrowserByokSurface } from "./browser_byok_surface.jsx";
afterEach(cleanup);
const ownerProps = { protocolLoader: async () => ({}), createOwnerEntry: () => ({ inspect: async () => ({ state: "ready", agentId: "agent", taskId: "task" }) }) };
it("requires read-only inspection before authorizing the actual executor fence", async () => {
  let value = { phase: "unprepared", ready: false }, listener;
  const fence = { world_id: "test-world", owner_binding: "owner", agent_id: "agent", task_id: "task", active_goal_reference: { goal_ref: "goal" } };
  const modelSession = { subscribe: () => () => {}, snapshot: () => ({ hasKey: false }), stop: vi.fn() };
  const session = { modelSession, subscribe: (fn) => { listener = fn; return () => {}; }, snapshot: () => value,
    prepare: vi.fn(async (options) => { value = { phase: options.inspectOnly ? "inspected" : "ready", ready: !options.inspectOnly, fence, goal: "Make a product" }; listener(); }), dispose: vi.fn(), stop: vi.fn(), start: vi.fn() };
  const view = render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key", byokEnabled: true }} accountId="account" agentId="agent" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" createSession={() => session} />);
  await waitFor(() => expect(view.getByRole("button", { name: "Check task and register executor" }).disabled).toBe(true));
  expect(view.queryByLabelText("Inference API key")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Inspect current task" }));
  await waitFor(() => expect(view.container.textContent).toContain("Task=task"));
  expect(session.prepare).toHaveBeenCalledWith({ inspectOnly: true });
  fireEvent.click(view.getByLabelText(/Confirm the existing task/));
  fireEvent.click(view.getByRole("button", { name: "Check task and register executor" }));
  await waitFor(() => expect(session.prepare).toHaveBeenCalledWith({ takeover: true, confirmedFence: fence }));
  expect(session.start).not.toHaveBeenCalled();
  expect(view.queryByText("Legacy hosted connection management")).toBeNull();
});
it("accepts no key and creates no session when deployment trust is absent", () => {
  const createSession = vi.fn();
  const view = render(() => <BrowserByokSurface accountId="account" agentId="agent" ownerSigner={{}} createSession={createSession} locale="en" />);
  expect(createSession).not.toHaveBeenCalled();
  expect(view.queryByLabelText("Inference API key")).toBeNull();
});

it("prepares a canonical account entry before exposing executor or model controls, without selecting a fabricated projection", async () => {
  const ownerEntry = { inspect: vi.fn(async () => ({ state: "needs_participant" })), prepare: vi.fn(async () => ({ state: "ready", agentId: "real-agent", taskId: "real-task" })) };
  const createSession = vi.fn(() => ({ snapshot: () => ({ phase: "unprepared", ready: false }), subscribe: () => () => {}, dispose: vi.fn(), modelSession: { subscribe: () => () => {}, snapshot: () => ({ hasKey: false }) } }));
  const select = vi.fn(() => false);
  const view = render(() => <BrowserByokSurface config={{ servicePublicKey: "key" }} accountId="account" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" protocolLoader={async () => ({})} createOwnerEntry={() => ownerEntry} createSession={createSession} onCanonicalAgent={select} />);
  await waitFor(() => expect(view.container.textContent).toContain("Account binding needs verification"));
  expect(createSession).not.toHaveBeenCalled();
  expect(view.queryByLabelText("Inference API key")).toBeNull();
  const button = view.getByRole("button", { name: "Prepare player, Agent and Task" });
  expect(button.disabled).toBe(true);
  fireEvent.input(view.getByLabelText("Task goal"), { target: { value: "Make one product" } });
  expect(button.disabled).toBe(true);
  fireEvent.click(view.getByLabelText(/Confirm registration or verification/));
  fireEvent.click(button);
  await waitFor(() => expect(ownerEntry.prepare).toHaveBeenCalledWith({ goal: "Make one product", consent: true }));
  await waitFor(() => expect(createSession).toHaveBeenCalledWith(expect.objectContaining({ agentId: "real-agent" })));
  expect(select).toHaveBeenCalledWith("real-agent");
  expect(view.container.textContent).toContain("Viewer projection is still syncing");
  expect(view.queryByLabelText("Inference API key")).toBeNull();
});
it("ignores a late account preparation result after the installed owner changes", async () => {
  let finish;
  const first = { inspect: async () => ({ state: "needs_participant" }), prepare: () => new Promise((resolve) => { finish = resolve; }) };
  const second = { inspect: async () => ({ state: "owner_mismatch" }) };
  const createSession = vi.fn();
  const [owner, setOwner] = createSignal({ publicKey: "first-owner", sign: vi.fn() });
  const view = render(() => <BrowserByokSurface config={{ servicePublicKey: "key" }} accountId="account" ownerSigner={owner} locale="en" protocolLoader={async () => ({})} createOwnerEntry={({ ownerSigner }) => ownerSigner.publicKeyHex === "first-owner" ? first : second} createSession={createSession} />);
  await waitFor(() => expect(view.container.textContent).toContain("Account binding needs verification"));
  fireEvent.input(view.getByLabelText("Task goal"), { target: { value: "Make one product" } });
  fireEvent.click(view.getByLabelText(/Confirm registration or verification/));
  fireEvent.click(view.getByRole("button", { name: "Prepare player, Agent and Task" }));
  await waitFor(() => expect(finish).toBeTypeOf("function"));
  setOwner({ publicKey: "second-owner", sign: vi.fn() });
  await waitFor(() => expect(view.container.textContent).toContain("Owner identity mismatch"));
  finish({ state: "ready", agentId: "old-agent", taskId: "old-task" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(createSession).not.toHaveBeenCalled();
  expect(view.queryByText(/old-agent/)).toBeNull();
  expect(view.getByRole("button", { name: "Prepare player, Agent and Task" }).disabled).toBe(true);
});

it("disposes executor confirmation when the Viewer target changes", async () => {
  const sessions = [];
  const [selected, setSelected] = createSignal("agent");
  const createSession = vi.fn(() => { const value = { snapshot: () => ({ phase: "unprepared", ready: false }), subscribe: () => () => {}, dispose: vi.fn(), modelSession: { subscribe: () => () => {}, snapshot: () => ({ hasKey: false }) } }; sessions.push(value); return value; });
  render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key" }} accountId="account" agentId={selected} ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" createSession={createSession} />);
  await waitFor(() => expect(sessions).toHaveLength(1));
  setSelected("another-visible-agent");
  await waitFor(() => expect(sessions).toHaveLength(2));
  expect(sessions[0].dispose).toHaveBeenCalledOnce();
  expect(createSession.mock.calls[1][0].agentId).toBe("agent");
});

it("bounds a multibyte goal by UTF-8 bytes before authorizing task preparation", async () => {
  const prepare = vi.fn();
  const view = render(() => <BrowserByokSurface config={{ servicePublicKey: "key" }} accountId="account" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" protocolLoader={async () => ({})} createOwnerEntry={() => ({ inspect: async () => ({ state: "needs_task" }), prepare })} />);
  await waitFor(() => expect(view.getByLabelText("Task goal")).toBeTruthy());
  fireEvent.input(view.getByLabelText("Task goal"), { target: { value: "中".repeat(2731) } });
  fireEvent.click(view.getByLabelText(/Confirm registration or verification/));
  expect(view.container.textContent).toContain("8193 / 8192");
  expect(view.getByRole("button", { name: "Prepare player, Agent and Task" }).disabled).toBe(true);
  expect(prepare).not.toHaveBeenCalled();
});

it("stops first entry preparation and reopens a fresh generation for read-only recovery", async () => {
  let finish, firstSignal;
  const first = { inspect: vi.fn(async () => ({ state: "needs_participant" })), prepare: vi.fn(() => new Promise((resolve) => { finish = resolve; })), dispose: vi.fn() };
  const recovered = { inspect: vi.fn(async () => ({ state: "needs_goal", agentId: "actual-agent", taskId: "actual-task" })), prepare: vi.fn(), dispose: vi.fn() };
  const createSession = vi.fn();
  let count = 0;
  const view = render(() => <BrowserByokSurface config={{ servicePublicKey: "key" }} accountId="account" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" protocolLoader={async () => ({})} createOwnerEntry={({ signal }) => { count++; if (count === 1) { firstSignal = signal; return first; } return recovered; }} createSession={createSession} />);
  await waitFor(() => expect(view.getByLabelText("Task goal")).toBeTruthy());
  fireEvent.input(view.getByLabelText("Task goal"), { target: { value: "Make one product" } });
  fireEvent.click(view.getByLabelText(/Confirm registration or verification/));
  fireEvent.click(view.getByRole("button", { name: "Prepare player, Agent and Task" }));
  await waitFor(() => expect(finish).toBeTypeOf("function"));
  const stop = view.getByRole("button", { name: "Stop entry preparation" });
  expect(stop.disabled).toBe(false);
  fireEvent.click(stop);
  expect(firstSignal.aborted).toBe(true);
  expect(first.dispose).toHaveBeenCalledOnce();
  finish({ state: "ready", agentId: "late-agent", taskId: "late-task" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(createSession).not.toHaveBeenCalled();
  expect(view.queryByText(/late-agent/)).toBeNull();
  expect(view.container.textContent).toContain("Already submitted originals may still commit");
  fireEvent.click(view.getByRole("button", { name: "Reopen and inspect entry originals" }));
  await waitFor(() => expect(recovered.inspect).toHaveBeenCalledOnce());
  expect(first.prepare).toHaveBeenCalledOnce();
  expect(recovered.prepare).not.toHaveBeenCalled();
  expect(createSession).not.toHaveBeenCalled();
  expect(view.getByLabelText(/Confirm registration or verification/).checked).toBe(false);
  expect(view.getByRole("button", { name: "Prepare player, Agent and Task" }).disabled).toBe(true);
});

it("explains that missing server migration policy requires the deployment operator", async () => {
 const fence={world_id:"world",agent_id:"agent",task_id:"task"};
 const session={snapshot:()=>({phase:"inspected",ready:false,fence}),subscribe:()=>()=>{},dispose:vi.fn(),prepare:vi.fn(async()=>{throw Object.assign(new Error(),{code:"legacy_migration_required"});}),modelSession:{subscribe:()=>()=>{},snapshot:()=>({hasKey:false})}};
 const view=render(()=><BrowserByokSurface {...ownerProps} config={{servicePublicKey:"key"}} accountId="account" agentId="agent" ownerSigner={{publicKey:"owner",sign:vi.fn()}} locale="en" createSession={()=>session}/>);
 await waitFor(()=>expect(view.getByRole("button",{name:"Check task and register executor"})).toBeTruthy());
 fireEvent.click(view.getByLabelText(/Confirm the existing task/));
 fireEvent.click(view.getByRole("button",{name:"Check task and register executor"}));
 await waitFor(()=>expect(view.getByRole("alert").textContent).toContain("Ask the deployment operator to disable hosted execution"));
 expect(view.getByRole("alert").textContent).toContain("unknown original result");
 expect(view.getByRole("alert").textContent).toContain("legacy_migration_required");
});

it("requires a separate explicit continuation for a reliably unsent original", async () => {
 const continueOriginal=vi.fn(async()=>({state:"ready",agentId:"agent",taskId:"task"}));
 const entry={inspect:vi.fn(async()=>({state:"unsent",continuation:"publishRaw",goal:"Retained goal"})),prepare:vi.fn(),continueOriginal};
 const createSession=vi.fn(()=>({snapshot:()=>({phase:"unprepared",ready:false}),subscribe:()=>()=>{},dispose:vi.fn(),modelSession:{subscribe:()=>()=>{},snapshot:()=>({hasKey:false})}}));
 const view=render(()=><BrowserByokSurface config={{servicePublicKey:"key"}} accountId="account" ownerSigner={{publicKey:"owner",sign:vi.fn()}} locale="en" protocolLoader={async()=>({})} createOwnerEntry={()=>entry} createSession={createSession}/>);
 await waitFor(()=>expect(view.getByRole("button",{name:"Continue sending the retained original"})).toBeTruthy());
 const button=view.getByRole("button",{name:"Continue sending the retained original"});
 expect(button.disabled).toBe(true);
 expect(view.getByLabelText("Task goal").value).toBe("Retained goal");
 fireEvent.click(view.getByLabelText(/Confirm registration or verification/));
 fireEvent.click(button);
 await waitFor(()=>expect(continueOriginal).toHaveBeenCalledWith({goal:"Retained goal",consent:true}));
 await waitFor(()=>expect(createSession).toHaveBeenCalledOnce());
 expect(entry.prepare).not.toHaveBeenCalled();
 expect(view.container.textContent).toContain("Account task ready");
 expect(view.getByRole("button",{name:"Inspect current task"}).disabled).toBe(false);
});

it.each(["owner","world"])("isolates a late explicit continuation after %s switches",async change=>{
 let finish,oldSignal,count=0;
 const first={inspect:async()=>({state:"unsent",continuation:"publishRaw",goal:"Retained goal"}),continueOriginal:()=>new Promise(resolve=>{finish=resolve;}),dispose:vi.fn()};
 const second={inspect:async()=>({state:"owner_mismatch"}),dispose:vi.fn()};
 const [owner,setOwner]=createSignal({publicKey:"owner-a",sign:vi.fn()});
 const [config,setConfig]=createSignal({servicePublicKey:"key",world:{world_id:"world-a"}});
 const createSession=vi.fn(),onCanonicalAgent=vi.fn();
 const view=render(()=><BrowserByokSurface config={config} accountId="account" ownerSigner={owner} locale="en" protocolLoader={async()=>({})} createOwnerEntry={({signal})=>{count++;if(count===1){oldSignal=signal;return first;}return second;}} createSession={createSession} onCanonicalAgent={onCanonicalAgent}/>);
 await waitFor(()=>expect(view.getByRole("button",{name:"Continue sending the retained original"})).toBeTruthy());
 fireEvent.click(view.getByLabelText(/Confirm registration or verification/));
 fireEvent.click(view.getByRole("button",{name:"Continue sending the retained original"}));
 await waitFor(()=>expect(finish).toBeTypeOf("function"));
 if(change==="owner")setOwner({publicKey:"owner-b",sign:vi.fn()});else setConfig({servicePublicKey:"key",world:{world_id:"world-b"}});
 await waitFor(()=>expect(view.container.textContent).toContain("Owner identity mismatch"));
 expect(oldSignal.aborted).toBe(true);expect(first.dispose).toHaveBeenCalledOnce();
 finish({state:"ready",agentId:"late-agent",taskId:"late-task"});
 await new Promise(resolve=>setTimeout(resolve,0));
 expect(createSession).not.toHaveBeenCalled();expect(onCanonicalAgent).not.toHaveBeenCalled();
 expect(view.queryByText(/late-agent/)).toBeNull();
});

it("clears prior consent when read-only inspection restores a different retained goal", async () => {
 const entry = { inspect: vi.fn().mockResolvedValueOnce({ state: "needs_goal" }).mockResolvedValue({ state: "unsent", continuation: "publishRaw", goal: "Retained goal Y" }), prepare: vi.fn(), continueOriginal: vi.fn() };
 const view = render(() => <BrowserByokSurface config={{ servicePublicKey: "key" }} accountId="account" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" protocolLoader={async () => ({})} createOwnerEntry={() => entry} />);
 await waitFor(() => expect(view.container.textContent).toContain("Goal needs publication"));
 fireEvent.input(view.getByLabelText("Task goal"), { target: { value: "Entered goal X" } });
 const consent = view.getByLabelText(/Confirm registration or verification/);
 fireEvent.click(consent); expect(consent.checked).toBe(true);
 fireEvent.click(view.getByRole("button", { name: "Look up account entry originals" }));
 await waitFor(() => expect(view.getByLabelText("Task goal").value).toBe("Retained goal Y"));
 expect(consent.checked).toBe(false);
 expect(view.getByRole("button", { name: "Continue sending the retained original" }).disabled).toBe(true);
 expect(entry.prepare).not.toHaveBeenCalled(); expect(entry.continueOriginal).not.toHaveBeenCalled();
});

it.each([false, true])("shows paid controls only when the deployment opts in (BYOK %s)", async byokEnabled => {
  const session = {
    snapshot: () => ({ phase: "ready", ready: true }), subscribe: () => () => {}, dispose: vi.fn(),
    modelSession: byokEnabled ? { snapshot: () => ({ hasKey: false }), subscribe: () => () => {} } : null,
  };
  const onLogout = vi.fn();
  const view = render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key", byokEnabled }}
    accountId="account" agentId="agent" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en"
    createSession={() => session} onModelLogoutReady={onLogout} />);
  await view.findByRole("button", { name: "Inspect current task" });
  expect(!!view.queryByLabelText("Inference API key")).toBe(byokEnabled);
  expect(!!view.queryByRole("button", { name: "Confirm Agent start" })).toBe(byokEnabled);
  expect(!!view.queryByRole("button", { name: "Forget local key" })).toBe(byokEnabled);
  expect(onLogout).toHaveBeenCalledTimes(byokEnabled ? 1 : 0);
  expect(view.getByRole("button", { name: "Look up original operations" })).toBeEnabled();
});

it("offers only explicit formal task creation and keeps a visible task out of the executor flow", async () => {
  const approved = { state: "formal_task_offer", formalTask: true, agentId: "map-agent" };
  const owner = { inspect: async () => approved, createTask: vi.fn(async () => ({ ...approved, state: "formal_task_readonly", taskId: "map-task" })) };
  const createSession = vi.fn();
  const view = render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key" }} accountId="account"
    ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" createOwnerEntry={() => owner} createSession={createSession} />);
  const create = await view.findByRole("button", { name: "Create task for this Agent" });
  expect(owner.createTask).not.toHaveBeenCalled();
  expect(view.queryByLabelText("Task goal")).toBeNull();
  fireEvent.click(create);
  await waitFor(() => expect(view.container.textContent).toContain("Task=map-task"));
  expect(owner.createTask).toHaveBeenCalledWith({ approved, consent: true });
  expect(view.container.textContent).toContain("Goal publication and production are unavailable");
  expect(view.queryByRole("button", { name: "Create task for this Agent" })).toBeNull();
  expect(view.queryByLabelText("Task goal")).toBeNull();
  expect(createSession).not.toHaveBeenCalled();
});

it("removes the send action after rollback and preserves read-only inspection", async () => {
  const state = { formalTask: true, agentId: "map-agent" };
  const owner = { inspect: vi.fn().mockResolvedValueOnce({ ...state, state: "unsent" })
    .mockResolvedValue({ ...state, state: "formal_task_held" }), createTask: vi.fn() };
  const view = render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key" }} accountId="account"
    ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" createOwnerEntry={() => owner} />);
  await view.findByRole("button", { name: "Send retained task" });
  fireEvent.click(view.getByRole("button", { name: "Look up account entry originals" }));
  await waitFor(() => expect(view.container.textContent).toContain("Your unsent task is saved on this device"));
  expect(view.queryByRole("button", { name: "Send retained task" })).toBeNull();
  expect(view.queryByRole("button", { name: "Create task for this Agent" })).toBeNull();
  expect(view.queryByLabelText("Task goal")).toBeNull();
  expect(view.getByRole("button", { name: "Look up account entry originals" })).toBeEnabled();
  expect(owner.createTask).not.toHaveBeenCalled();
});

it("binds first-goal consent to the displayed formal task and keeps execution disabled", async () => {
 const approved = { state: "formal_goal_offer", formalTask: true, formalGoal: true, agentId: "agent", taskId: "task" };
 const owner = { inspect: async () => approved, publishFirstGoal: vi.fn(async () => ({ state: "formal_goal_published", formalTask: true, agentId: "agent", taskId: "task" })) };
 const createSession = vi.fn();
 const view = render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key" }} accountId="account"
   ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" createOwnerEntry={() => owner} createSession={createSession} />);
 const input = await view.findByLabelText("Task goal");
 const button = view.getByRole("button", { name: "Publish task goal" });
 const consent = view.getByLabelText(/Keep the goal text/);
 fireEvent.input(input, { target: { value: "矿".repeat(1400) } });
 fireEvent.click(consent);
 expect(button.disabled).toBe(true);
 fireEvent.input(input, { target: { value: "Smelt iron" } });
 expect(consent.checked).toBe(false);
 fireEvent.click(consent);
 fireEvent.click(button);
 await waitFor(() => expect(owner.publishFirstGoal).toHaveBeenCalledWith({ approved, goal: "Smelt iron", consent: true }));
 await waitFor(() => expect(view.container.textContent).toContain("Execution has not started"));
 expect(view.queryByLabelText("Task goal")).toBeNull();
 expect(createSession).not.toHaveBeenCalled();
});

it("keeps formal map registration explicit with model access off and never requests takeover", async () => {
  const approved = { state: "formal_executor_setup", formalInspection: true, formalTask: true, agentId: "map-agent", taskId: "task" };
  const entry = { inspect: vi.fn(async () => approved) };
  const fence = { agent_id: approved.agentId, task_id: approved.taskId, active_goal_reference: { goal_ref: "goal" } };
  let current = { phase: "unprepared", ready: false }, notify;
  const session = {
    subscribe(fn) { notify = fn; return () => {}; }, snapshot: () => current, dispose: vi.fn(),
    prepare: vi.fn(async ({ inspectOnly }) => {
      current = { phase: inspectOnly ? "inspected" : "formal_bound", ready: false, fence };
      notify();
    }),
    firstSessionView: vi.fn(async () => ({ owner: { logical_tick: 1, view: {
      canonical_agent_owner: { agent_id: approved.agentId }, ordinary_starter: { offers: {}, eligible: false },
    } }, world: null })), start: vi.fn(), nativeGrant: vi.fn(),
  };
  const createSession = vi.fn(() => session);
  const view = render(() => <BrowserByokSurface firstSession config={{ servicePublicKey: "key", byokEnabled: false }}
    accountId="account" agentId={approved.agentId} ownerSigner={{ publicKey: "owner", sign: vi.fn() }}
    locale="en" protocolLoader={async () => ({})} createOwnerEntry={() => entry} createSession={createSession} />);
  const inspect = await view.findByRole("button", { name: "Inspect current task" });
  expect(createSession).toHaveBeenCalledWith(expect.objectContaining({ agentId: approved.agentId, formalOnly: true }));
  const bind = view.getByRole("button", { name: "Check task and register executor" });
  expect(bind).toBeDisabled();
  fireEvent.click(inspect);
  const checkbox = await view.findByLabelText(/without replacing another executor/);
  await waitFor(() => expect(checkbox).toBeEnabled());
  expect(bind).toBeDisabled();
  fireEvent.click(checkbox);
  fireEvent.click(bind);
  await waitFor(() => expect(session.prepare).toHaveBeenLastCalledWith({ takeover: false, confirmedFence: fence }));
  expect(await view.findByText(/balances remain unverified/)).toBeVisible();
  expect(view.queryByLabelText("Inference API key")).toBeNull();
  expect(session.nativeGrant).not.toHaveBeenCalled();
  expect(session.start).not.toHaveBeenCalled();
});

it("switches formal providers explicitly, stops old driver, retains account and does not start or prepare", async () => {
  const sessions = [];
  const createSession = vi.fn(options => {
    const session = { options, snapshot: () => ({ phase: "unprepared", ready: false }), subscribe: () => () => {},
      stop: vi.fn(), dispose: vi.fn(), prepare: vi.fn(), start: vi.fn(), modelSession: options.modelSource === "manual" ? null : {
        subscribe: () => () => {}, snapshot: () => ({ checked: false, source: options.modelSource }) } };
    sessions.push(session); return session;
  });
  const clear = vi.fn(async () => {}), onLogout = vi.fn();
  const view = render(() => <BrowserByokSurface config={{ servicePublicKey: "key", byokEnabled: true }} accountId="account"
    agentId="agent" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" protocolLoader={async () => ({})}
    createOwnerEntry={() => ({ inspect: async () => ({ state: "formal_executor_setup", formalInspection: true, agentId: "agent", taskId: "task" }) })}
    createSession={createSession} createModelStore={() => ({ clear })} onModelLogoutReady={onLogout} />);
  const source = await view.findByRole("combobox", { name: "AI connection" });
  expect(source.value).toBe("manual");
  expect(sessions[0].options.modelSource).toBe("manual");
  expect(view.queryByLabelText("Inference API key")).toBeNull();
  fireEvent.change(source, { target: { value: "device" } });
  await waitFor(() => expect(sessions).toHaveLength(2));
  expect(sessions[0].stop).toHaveBeenCalledOnce();
  expect(sessions[0].dispose).toHaveBeenCalledOnce();
  expect(sessions[1].options).toMatchObject({ modelSource: "device", accountId: "account", agentId: "agent", formalOnly: true });
  expect(view.getByRole("button", { name: "Check device capability" })).toBeTruthy();
  expect(view.queryByLabelText("Inference API key")).toBeNull();
  fireEvent.change(view.getByRole("combobox", { name: "AI connection" }), { target: { value: "byok" } });
  await waitFor(() => expect(sessions).toHaveLength(3));
  expect(sessions[1].stop).toHaveBeenCalledOnce();
  fireEvent.change(view.getByRole("combobox", { name: "AI connection" }), { target: { value: "manual" } });
  await waitFor(() => expect(sessions).toHaveLength(4));
  expect(sessions[2].stop).toHaveBeenCalledOnce();
  for (const session of sessions) {
    expect(session.prepare).not.toHaveBeenCalled();
    expect(session.start).not.toHaveBeenCalled();
  }
  // The retained paid credential is cleared on explicit logout even now in manual mode.
  await onLogout.mock.calls.at(-1)[0]();
  expect(clear).toHaveBeenCalledOnce();
});

it("reports a resolved paused device model run with bounded actionable guidance", async () => {
  let listener, snapshot = { phase: "ready", ready: true };
  const session = { snapshot: () => snapshot, subscribe: cb => { listener = cb; return () => {}; }, stop: vi.fn(), dispose: vi.fn(),
    modelSession: { subscribe: () => () => {}, snapshot: () => ({ source: "device", checked: true, phase: "ready", stopped: false }) },
    start: vi.fn(async () => { snapshot = { phase: "paused", ready: false, code: "device_model_unsupported" }; listener(); return snapshot; }) };
  const view = render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key" }} accountId="account"
    agentId="agent" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" createSession={() => session} />);
  fireEvent.change(await view.findByRole("combobox", { name: "AI connection" }), { target: { value: "device" } });
  const checkbox = await view.findByRole("checkbox", { name: /Confirm the actual Agent, Task and goal. Use only installed/ });
  fireEvent.click(checkbox);
  const start = view.getByRole("button", { name: "Confirm Agent start" });
  await waitFor(() => expect(start).toBeEnabled());
  fireEvent.click(start);
  const alert = await view.findByRole("alert");
  expect(alert).toHaveTextContent("Review model support, language and device resources");
  expect(alert).toHaveTextContent("code=device_model_unsupported");
  expect(session.start).toHaveBeenCalledOnce();
  expect(view.queryByLabelText("Inference API key")).toBeNull();
});

it("clears stale alerts on clean state transitions and disables recover while stopped or unprepared", async () => {
  let listener, snapshot = { phase: "unprepared", ready: false, code: null };
  const session = {
    snapshot: () => snapshot,
    subscribe: (cb) => { listener = cb; return () => {}; },
    stop: vi.fn(() => { snapshot = { phase: "stopped", ready: false, code: "stopped" }; listener(); }),
    dispose: vi.fn(),
    prepare: vi.fn(async () => { snapshot = { phase: "inspected", ready: false, code: null, fence: { world_id: "w", owner_binding: "o", agent_id: "agent", task_id: "t" } }; listener(); return snapshot; }),
    recover: vi.fn(async () => true),
  };
  const view = render(() => <BrowserByokSurface {...ownerProps} config={{ servicePublicKey: "key" }} accountId="account"
    agentId="agent" ownerSigner={{ publicKey: "owner", sign: vi.fn() }} locale="en" createSession={() => session} />);
  const recoverButton = await view.findByRole("button", { name: "Look up original operations" });
  expect(recoverButton).toBeDisabled();
  snapshot = { phase: "blocked", ready: false, code: "recovery_required" };
  listener();
  await waitFor(() => expect(view.getByRole("alert")).toHaveTextContent("code=recovery_required"));
  expect(recoverButton).toBeEnabled();
  fireEvent.click(view.getByRole("button", { name: "Inspect current task" }));
  await waitFor(() => expect(view.queryByRole("alert")).toBeNull());
  expect(recoverButton).toBeEnabled();
  fireEvent.click(view.getByRole("button", { name: "Stop new decisions" }));
  await waitFor(() => expect(recoverButton).toBeDisabled());
});
