import { fireEvent, render } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { AgentCallsignEditor, AgentServiceRecordBadges } from "./agent_service_record_badges.jsx";
import {
  MAX_CUSTOM_CALLSIGN_SCALARS,
  resolveAgentServiceRecordView,
  sanitizeCustomCallsign,
} from "./agent_service_record_model.js";
import { OutcomeDispatchCard } from "./outcome_dispatch_surface.jsx";

describe("AgentServiceRecordBadges and callsign isolation", () => {
  it("renders factual bilingual veteran badge chips without buff claims", () => {
    const raw = {
      agent_service_record: {
        agent_id: "a1",
        canonical_label: "Agent a1",
        visible_custom_callsign: "铁卫先锋",
        badges: [
          { kind: "first_ingot_founder" },
          { kind: "high_radiation_completions", value: 2 },
          { kind: "low_battery_clutch_return", value: 1 },
          { kind: "zero_loss_courier_streak", value: 4 },
        ],
      },
    };
    const zhView = resolveAgentServiceRecordView(raw, "zh-CN");
    const { container } = render(() => <AgentServiceRecordBadges view={zhView} locale="zh-CN" />);
    const text = container.textContent;
    expect(text).toContain("铁卫先锋");
    expect(text).toContain("首锭奠基");
    expect(text).toContain("高辐射完赛 x2");
    expect(text).toContain("低电绝境归航 x1");
    expect(text).toContain("零损货运连胜 x4");
    expect(text).not.toMatch(/buff|yield\s*\+|damage\s*\+/i);

    const enView = resolveAgentServiceRecordView(raw, "en-US");
    expect(enView.badges.map((b) => b.label)).toEqual([
      "First-Ingot Founder",
      "High-Rad Completions x2",
      "Low-Battery Clutch x1",
      "Zero-Loss Courier x4",
    ]);
  });

  it("strips control characters, caps callsigns at 24 scalars, and applies CSS truncation", () => {
    const dirty = `\u0000\u0007  ${"甲乙丙丁戊己庚辛壬癸子丑寅卯辰巳午未申酉戌亥甲乙丙丁"}  `;
    const cleaned = sanitizeCustomCallsign(dirty);
    expect(cleaned).not.toBeNull();
    expect(Array.from(cleaned).length).toBe(MAX_CUSTOM_CALLSIGN_SCALARS);
    expect(cleaned.includes("\u0000")).toBe(false);

    const view = resolveAgentServiceRecordView({
      agent_id: "a1",
      canonical_label: "Agent a1",
      visible_custom_callsign: cleaned,
      badges: [],
    }, "zh-CN");
    const { container } = render(() => <AgentServiceRecordBadges view={view} locale="zh-CN" />);
    const sig = container.querySelector("[data-service-record-signature]");
    expect(sig.getAttribute("style")).toContain("text-overflow: ellipsis");
    expect(sig.getAttribute("style")).toContain("white-space: nowrap");
  });

  it("falls back to canonicalLabel in OutcomeDispatchCard footer when callsign is absent", () => {
    const dispatchView = {
      receiptId: "recipe_receipt:91",
      primaryCausalPivot: "steady_batch_completed",
      headline: "Settled: iron_ingot +2",
      causalPivotLine: "Nominal batch",
      stacksSummary: "iron_ingot +2",
      policyCreditLine: "",
      postureTradeoffLine: "",
    };
    const publicRecord = resolveAgentServiceRecordView({
      agent_id: "a1",
      canonical_label: "Hauler a1",
      badges: [{ kind: "first_ingot_founder" }],
    }, "en-US");
    const { container } = render(() => (
      <OutcomeDispatchCard view={dispatchView} serviceRecord={publicRecord} locale="en-US" />
    ));
    const sig = container.querySelector("[data-service-record-signature]");
    expect(sig.getAttribute("data-service-record-callsign-private")).toBe("0");
    expect(sig.textContent).toContain("Hauler a1");
    expect(container.textContent).toContain("First-Ingot Founder");
  });

  it("guards IME composition on Enter and dispatches set_agent_custom_callsign on save/clear", async () => {
    const sendAgencyControl = vi.fn().mockResolvedValue({ ok: true, status: "ok" });
    const mockCore = { sendAgencyControl };
    const { container } = render(() => (
      <AgentCallsignEditor core={mockCore} agentId="a1" currentCallsign="Alpha" locale="zh-CN" />
    ));
    const input = container.querySelector("[data-callsign-input]");
    fireEvent.input(input, { target: { value: "铁卫\u0000一号" } });
    fireEvent.keyDown(input, { key: "Enter", isComposing: true });
    expect(sendAgencyControl).not.toHaveBeenCalled();

    fireEvent.keyDown(input, { key: "Enter", isComposing: false });
    expect(sendAgencyControl).toHaveBeenCalledWith(
      "a1",
      { operation: "set_agent_custom_callsign", custom_callsign: "铁卫一号" },
      null,
      { awaitAck: true },
    );

    await Promise.resolve();
    const clearBtn = container.querySelector("[data-callsign-clear]");
    fireEvent.click(clearBtn);
    expect(sendAgencyControl).toHaveBeenCalledWith(
      "a1",
      { operation: "set_agent_custom_callsign", custom_callsign: "" },
      null,
      { awaitAck: true },
    );
  });
});
