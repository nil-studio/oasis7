import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { HarvestUnpackHeader } from "./outcome_dispatch_surface.jsx";
import { AsyncReliefEchoList, NextDispatchCliffhangerBar } from "./cliffhanger_relief_surface.jsx";
import {
  ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS,
  resolveAsyncReliefEchoes,
  resolveCliffhangerView,
} from "./cliffhanger_relief_model.js";

describe("NextDispatchCliffhangerBar and AsyncReliefEchoList", () => {
  it("renders cliffhanger bar strictly for 7000..=9500 progress_bps", () => {
    for (const [bps, expected] of [[6900, false], [7000, true], [9500, true], [10000, false]]) {
      const gp = {
        next_dispatch_cliffhanger: {
          milestone_id: "job-99",
          milestone_kind: "pending_recipe_job",
          completed_units: bps / 100,
          target_units: 100,
          progress_bps: bps,
          remaining_ticks_or_units: 100 - bps / 100,
          milestone_summary: { zh_cn: "铁锭精炼", en_us: "Refine iron ingot" },
          headline: { zh_cn: `进度 ${bps / 100}%`, en_us: `Progress ${bps / 100}%` },
        },
      };
      expect(Boolean(resolveCliffhangerView(gp, "en"))).toBe(expected);
      const { container } = render(() => <NextDispatchCliffhangerBar view={resolveCliffhangerView(gp, "en")} locale="en" />);
      const bar = container.querySelector("[data-next-dispatch-cliffhanger]");
      expect(Boolean(bar)).toBe(expected);
      if (expected) {
        expect(bar.getAttribute("data-cliffhanger-progress-bps")).toBe(String(bps));
        expect(container.querySelector("[data-cliffhanger-pct]").textContent).toBe(`${bps / 100}%`);
      }
    }
  });

  it("renders bilingual relief badges and defensively strips forbidden private keys", () => {
    const leaky = {
      settlement_id: "rcpt-1",
      crisis_context_tag: "dust_storm",
      cumulative_unique_assisted_count: 3,
      counterparty_public_label: { zh_cn: "过境远征行动体", en_us: "Passing expedition unit" },
      summary_line: { zh_cn: "已完成托管信标履约", en_us: "Escrow beacon fulfilled" },
      taker_balance: 999,
      custom_callsign: "SECRET_CALLSIGN",
      taker_agent_id: "agent-secret-42",
    };
    const echoes = resolveAsyncReliefEchoes({ async_relief_echoes: [leaky] }, "zh-CN");
    expect(echoes).toHaveLength(1);
    const json = JSON.stringify(echoes);
    for (const key of ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS) {
      expect(json).not.toContain(key);
    }
    const { container } = render(() => <AsyncReliefEchoList echoes={echoes} locale="zh-CN" />);
    expect(container.querySelector("[data-relief-context-badge]").textContent).toBe("dust_storm");
    expect(container.querySelector("[data-relief-assisted-count]").textContent).toContain("3");
    expect(container.querySelector("[data-relief-summary]").textContent).toContain("托管信标履约");
  });

  it("shows relief beacon ack badge on HarvestUnpackHeader when count > 0", () => {
    const { container } = render(() => (
      <HarvestUnpackHeader
        locale="en"
        view={{
          displayPriority: "top_harvest_first",
          yieldedToSafetyReconciliation: false,
          windowCompleteness: "complete_since_ack",
          revealedSubsurfaceCount: 0,
          reliefBeaconAckCount: 2,
          headline: "Settled",
          stacksSummary: "",
        }}
      />
    ));
    expect(container.querySelector("[data-harvest-relief-count]").textContent).toContain("2");
  });
});
