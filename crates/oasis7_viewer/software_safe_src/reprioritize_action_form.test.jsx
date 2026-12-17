import { createSignal } from "solid-js";
import { fireEvent, render, screen } from "@solidjs/testing-library";
import { beforeEach, describe, expect, it, vi } from "vitest";

const core = vi.hoisted(() => ({
  state: { lastPromptFeedback: null, snapshot: { model: { agent_prompt_profiles: {} } } },
  sendGameplayAction: vi.fn(),
  sendPromptControl: vi.fn(() => ({ ok: true })),
  snapshotSemanticFeedback: (feedback) => feedback,
}));

vi.mock("./legacy_core.js", () => core);

import { ReprioritizeActionForm } from "./reprioritize_action_form.jsx";

const action = { actionId: "reprioritize", label: "Replace this Agent's short-term goal", targetAgentId: "agent-0" };
const tr = (_locale, _zh, en) => en;

describe("ReprioritizeActionForm", () => {
  beforeEach(() => {
    core.state.lastPromptFeedback = null;
    core.state.viewerProtocol = null;
    core.state.snapshot = { model: { agent_prompt_profiles: { "agent-0": { system_prompt_override: "system", long_term_goal_override: "long" } } } };
    core.sendGameplayAction.mockReset();
    core.sendPromptControl.mockReset();
    core.sendPromptControl.mockReturnValue({ ok: true });
  });

  it("opens, rejects whitespace locally, and applies only a short-term goal through prompt control", () => {
    render(() => <ReprioritizeActionForm action={action} locale="en" tr={tr} observeState={() => {}} />);
    fireEvent.click(screen.getByTestId("viewer-available-action-reprioritize"));
    const goal = screen.getByLabelText("Replacement short-term goal");
    fireEvent.input(goal, { target: { value: "  " } });
    fireEvent.submit(goal.closest("form"));
    expect(core.sendPromptControl).not.toHaveBeenCalled();
    expect(goal).toHaveFocus();
    fireEvent.input(goal, { target: { value: "Keep the forge queue moving" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply new goal" }));
    expect(core.sendPromptControl).toHaveBeenCalledWith("apply", {
      agentId: "agent-0",
      shortTermGoal: "Keep the forge queue moving",
      systemPrompt: "system",
      longTermGoal: "long",
    });
    expect(core.sendGameplayAction).not.toHaveBeenCalled();
  });

  function submitWithFeedback(requestId = null) {
    const [revision, setRevision] = createSignal(0);
    const submitted = { id: 17, action: "prompt_apply", agentId: "agent-0", requestId };
    core.state.viewerProtocol = { authorityEpoch: requestId ? "authority-1" : null };
    core.sendPromptControl.mockReturnValue({ ok: true, feedback: submitted });
    render(() => <ReprioritizeActionForm action={action} locale="en" tr={tr} observeState={revision} />);
    fireEvent.click(screen.getByTestId("viewer-available-action-reprioritize"));
    const goal = screen.getByLabelText("Replacement short-term goal");
    fireEvent.input(goal, { target: { value: "Restore power first" } });
    fireEvent.submit(goal.closest("form"));
    return (fields) => {
      core.state.lastPromptFeedback = { ...submitted, ...fields };
      setRevision((value) => value + 1);
    };
  }

  it("only completes on the submitted enhanced Apply result", () => {
    const publish = submitWithFeedback("pc-17");
    const receipt = { request_id: "pc-17", authority_epoch: "authority-1",
      status: "applied", operation: "apply", preview: false };
    for (const observation of [
      { stage: "accepted", response: { ...receipt, status: "accepted" } },
      { id: 18 },
      { action: "prompt_rollback" },
      { agentId: "agent-1" },
      { response: { ...receipt, request_id: "pc-other" } },
      { response: { ...receipt, authority_epoch: "authority-other" } },
      { response: { ...receipt, operation: "rollback" } },
      { response: { ...receipt, preview: true } },
      { stage: "apply_ack", response: { preview: false } },
    ]) {
      publish({ stage: "applied", ok: true, response: receipt, ...observation });
      expect(screen.getByLabelText("Replacement short-term goal")).toHaveValue("Restore power first");
      expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
      expect(core.sendGameplayAction).not.toHaveBeenCalled();
    }

    publish({ stage: "applied", ok: true, response: receipt });
    expect(screen.queryByLabelText("Replacement short-term goal")).not.toBeInTheDocument();
    expect(core.sendGameplayAction).not.toHaveBeenCalled();
  });

  it("still completes on its own trusted-local legacy Apply acknowledgment", () => {
    const publish = submitWithFeedback();
    publish({ id: 18, stage: "apply_ack", ok: true, response: { preview: false } });
    expect(screen.getByLabelText("Replacement short-term goal")).toBeInTheDocument();

    publish({ stage: "apply_ack", ok: true, response: { preview: false } });
    expect(screen.queryByLabelText("Replacement short-term goal")).not.toBeInTheDocument();
    expect(core.sendGameplayAction).toHaveBeenCalledExactlyOnceWith({
      protocol_action: "request_snapshot", action_id: "request_snapshot",
    });
  });

  it("cancels locally without sending", () => {
    render(() => <ReprioritizeActionForm action={action} locale="en" tr={tr} observeState={() => {}} />);
    fireEvent.click(screen.getByTestId("viewer-available-action-reprioritize"));
    fireEvent.input(screen.getByLabelText("Replacement short-term goal"), { target: { value: "temporary" } });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(core.sendPromptControl).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("Replacement short-term goal")).not.toBeInTheDocument();
  });
});
