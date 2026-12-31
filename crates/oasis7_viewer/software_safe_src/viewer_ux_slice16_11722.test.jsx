import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BrowserByokSurface } from "./browser_byok_surface.jsx";
import { BrowserFirstSessionPane } from "./browser_first_session_pane.jsx";
import { BrowserModelConnectionPanel } from "./browser_model_connection_panel.jsx";
import { BrowserDeviceModelPanel } from "./browser_device_model_panel.jsx";
import { AgentClaimChoiceCard } from "./agent_claim_choice_card.jsx";
import { AgentClaimSessionBoundaryCard } from "./viewer_agent_claim_panel.jsx";
import { BrowserCanonicalEntry } from "./browser_canonical_entry.jsx";
import { BrowserFirstDelegation } from "./browser_first_delegation.jsx";

afterEach(cleanup);

describe("Round-6 Slice UX-16: Viewer entry, first-session, BYOK & claim copy slimming (#11722)", () => {
  it("T1: collapses BYOK entry/executor protocol walls behind default-closed disclosures and renders compact strips + budget chips", async () => {
    const session = {
      snapshot: () => ({ phase: "ready", ready: true, code: null }),
      subscribe: () => () => {},
      stop: vi.fn(),
      dispose: vi.fn(),
      modelSession: {
        subscribe: () => () => {},
        snapshot: () => ({ hasKey: true, checked: true, callsReserved: 0, tokensReserved: 0 }),
      },
    };
    const view = render(() => (
      <BrowserByokSurface
        config={{ servicePublicKey: "k", byokEnabled: true }}
        accountId="acc-1"
        agentId="agent-1"
        ownerSigner={{ publicKey: "owner-1", sign: vi.fn() }}
        locale="en"
        protocolLoader={async () => ({})}
        createOwnerEntry={() => ({ inspect: async () => ({ state: "ready", agentId: "agent-1", taskId: "task-1" }) })}
        createSession={() => session}
      />
    ));

    const entryStrip = await view.findByTestId("byok-entry-compact-strip");
    expect(entryStrip).toHaveTextContent("Verify account game permissions");
    const entryRules = view.getByTestId("byok-entry-rules-disclosure");
    expect(entryRules).toHaveProperty("open", false);

    const execStrip = await view.findByTestId("byok-executor-compact-strip");
    expect(execStrip).toHaveTextContent("Executor: this browser");
    const execRules = view.getByTestId("byok-executor-rules-disclosure");
    expect(execRules).toHaveProperty("open", false);

    const budgetChips = view.getByTestId("byok-run-budget-chips");
    expect(budgetChips).toHaveTextContent("≤8 calls · 131072 tokens · ≤512 out · 120s");
  });

  it("T2: removes permanent above-the-fold protocol manifesto in BrowserFirstSessionPane and folds settlement rules into a closed disclosure", () => {
    const driver = {
      firstSessionView: vi.fn(async () => null),
      operationId: () => "op-1",
    };
    const view = render(() => (
      <BrowserFirstSessionPane
        locale="zh"
        driver={() => driver}
        state={() => ({ phase: "unprepared", ready: false })}
      />
    ));

    const rulesDisclosure = view.getByTestId("first-session-rules-disclosure");
    expect(rulesDisclosure).toHaveProperty("open", false);
    expect(rulesDisclosure.textContent).toContain("原料是生产投入");
    expect(view.getByTestId("first-session-workspace-anchor")).toBeInTheDocument();
  });

  it("T3 & T4: compacts BrowserModelConnectionPanel and BrowserDeviceModelPanel disclaimers into 1-line strips + closed disclosures", () => {
    const modelApi = {
      snapshot: () => ({ revision: 1, hasKey: false, checking: false, checked: false, callsReserved: 0, tokensReserved: 0 }),
      subscribe: () => () => {},
      dispose: vi.fn(),
      save: vi.fn(),
      probe: vi.fn(),
      stop: vi.fn(async () => {}),
      forget: vi.fn(async () => {}),
      logout: vi.fn(async () => {}),
    };
    const byokView = render(() => (
      <BrowserModelConnectionPanel accountId="owner-1" executionReady={true} locale="en" createSession={() => modelApi} />
    ));
    expect(byokView.getByTestId("byok-panel-compact-strip")).toHaveTextContent("Your provider account pays");
    expect(byokView.getByTestId("byok-storage-billing-disclosure")).toHaveProperty("open", false);
    byokView.unmount();

    const devSession = {
      subscribe: () => () => {},
      snapshot: () => ({ revision: 1, source: "device", phase: "idle", checked: false, callsReserved: 1, bytesReserved: 512 }),
      availability: vi.fn(async () => "available"),
      probe: vi.fn(),
    };
    const devView = render(() => (
      <BrowserDeviceModelPanel session={() => devSession} executionReady={true} locale="zh" />
    ));
    expect(devView.getByTestId("device-model-compact-strip")).toHaveTextContent("无需 Key");
    expect(devView.getByTestId("device-model-rules-disclosure")).toHaveProperty("open", false);
    expect(devView.getByTestId("device-model-budget-line")).toHaveTextContent("1/8 · 512/131072 · ≤8192 B · 120s");
  });

  it("T5: condenses AgentClaimChoiceCard defer warning and AgentClaimSessionBoundaryCard boundary rules behind default-closed disclosures", () => {
    const claimView = render(() => (
      <AgentClaimChoiceCard
        locale={() => "en"}
        quote={() => ({ total_upfront_amount: "100", eligible_claim_balance: "100", upkeep_runway_epochs: 0 })}
        choiceQuote={() => ({ fallback_reason: "candidate_rationale_missing", claim_choice_class: "wait_or_fund_first" })}
      />
    ));
    expect(claimView.getByTestId("claim-defer-summary")).toHaveTextContent(
      "No canonical route rationale is published, so no candidate is recommended.",
    );
    expect(claimView.getByTestId("claim-defer-rationale-details")).toHaveProperty("open", false);
    claimView.unmount();

    const boundaryView = render(() => (
      <AgentClaimSessionBoundaryCard
        locale="zh"
        CalloutCard={(p) => <section>{p.children}</section>}
        gameplay={{ agentClaim: { owned_claim_count: 0, claim_cap: 1 } }}
      />
    ));
    expect(boundaryView.getByTestId("claim-boundary-rules-details")).toHaveProperty("open", false);
  });

  it("T6: keeps BrowserCanonicalEntry lead-in to one concise line and splits BrowserFirstDelegation quota strip from checkbox label", async () => {
    const entryView = render(() => (
      <BrowserCanonicalEntry
        locale="en"
        config={{ world: { world_id: "w1", genesis_digest: "g1" } }}
        accountClient={{ session: async () => ({ api_version: 2, ok: true, authentication: { state: "expired" } }) }}
      />
    ));
    await waitFor(() => {
      expect(screen.getByText("Sign in to create or recover your player identity in this world.")).toBeInTheDocument();
    });
    entryView.unmount();

    const delView = render(() => (
      <BrowserFirstDelegation
        tr={(_, en) => en}
        config={{ world: { world_id: "w1" } }}
        accountId="acc-1"
        entry={{}}
        approved={{ agentId: "ag-1" }}
      />
    ));
    expect(delView.getByTestId("first-delegation-quota-strip")).toHaveTextContent("100 ticks · 32");
    const checkbox = delView.getByRole("checkbox");
    fireEvent.click(checkbox);
    expect(checkbox).toBeChecked();
  });
});
