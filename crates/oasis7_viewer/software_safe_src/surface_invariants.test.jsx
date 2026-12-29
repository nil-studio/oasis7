import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import {
  assertSurfaceInvariants,
  collectSurfaceInvariantViolations,
} from "./test_support/surface_invariants.js";

describe("Defense Line 3 surface_invariants contract self-tests (#11487 Slice GATE-3)", () => {
  afterEach(() => {
    cleanup();
    document.body.innerHTML = "";
  });

  it("accepts clean accessible surfaces while preserving protected contracts and locale toggle autonyms", () => {
    const { container } = render(() => (
      <section id="clean-surface">
        <div data-viewer-global-control="locale">
          <button
            type="button"
            data-testid="viewer-locale-toggle"
            aria-label="切换为中文"
            title="切换为中文"
          >
            中文
          </button>
        </div>
        <button type="button" data-locale="zh">
          中文
        </button>
        <button type="button" aria-expanded="false" aria-controls="viewer-diagnostics-panel">
          More
        </button>
        <details id="viewer-diagnostics-panel">
          <summary>Runtime Diagnostics</summary>
          <div>state=hidden_by_default · small_player.first_industrial_win</div>
        </details>
        <button type="button" aria-expanded="false" aria-controls="inline-hidden-panel">
          Toggle Inline
        </button>
        <div id="inline-hidden-panel" style={{ display: "none" }}>
          Collapsed via display:none
        </div>
        <div id="viewer-focus-command-drawer">
          <label for="agent-chat-message">Command</label>
          <textarea id="agent-chat-message" placeholder="Dispatch order" />
        </div>
        <progress value={6} max={16} />
      </section>
    ));

    expect(() => assertSurfaceInvariants(container, { locale: "en-US" })).not.toThrow();
    expect(container.querySelector("#viewer-focus-command-drawer #agent-chat-message")).toBeTruthy();

    const details = container.querySelector("#viewer-diagnostics-panel");
    const moreBtn = container.querySelector('[aria-controls="viewer-diagnostics-panel"]');
    details.open = true;
    moreBtn.setAttribute("aria-expanded", "true");
    expect(() => assertSurfaceInvariants(container, { locale: "en-US" })).not.toThrow();
  });

  it("blocks nested buttons, case-insensitive/multi-token interactive roles, and non-negative nested tabIndex", () => {
    const InnerAction = () => <button type="button">Inner</button>;
    const nestedBtn = render(() => (
      <button type="button">
        Outer
        <InnerAction />
      </button>
    ));
    expect(() => assertSurfaceInvariants(nestedBtn.container, { locale: "en-US" })).toThrow(/\[nested-interactive\]/);
    nestedBtn.unmount();

    const nestedRoleAndTab = render(() => (
      <div role="BUTTON" tabIndex={0}>
        Card
        <span role="custom Link">Jump</span>
        <span tabIndex={0}>Focusable child</span>
      </div>
    ));
    const violations = collectSurfaceInvariantViolations(nestedRoleAndTab.container, { locale: "en-US" });
    expect(violations.some((v) => v.includes("[nested-interactive]"))).toBe(true);
    expect(violations.some((v) => v.includes("[nested-tabindex]"))).toBe(true);
  });

  it("blocks broken aria-expanded / aria-controls target existence, inline display:none mismatches, and closed details mismatches", () => {
    const missingTarget = render(() => (
      <div>
        <button type="button" aria-expanded="false" aria-controls="missing-panel-id">
          More
        </button>
      </div>
    ));
    expect(() => assertSurfaceInvariants(missingTarget.container)).toThrow(/\[aria-controls-missing\]/);
    missingTarget.unmount();

    const mismatchedClosed = render(() => (
      <div>
        <button type="button" aria-expanded="false" aria-controls="always-visible-div">
          Toggle
        </button>
        <div id="always-visible-div">Still visible while collapsed!</div>
      </div>
    ));
    expect(() => assertSurfaceInvariants(mismatchedClosed.container)).toThrow(
      /\[aria-controls-visible-when-collapsed\]/,
    );
    mismatchedClosed.unmount();

    const mismatchedExpanded = render(() => (
      <div>
        <button type="button" aria-expanded="true" aria-controls="closed-details">
          Toggle
        </button>
        <details id="closed-details">
          <summary>Closed</summary>
        </details>
      </div>
    ));
    expect(() => assertSurfaceInvariants(mismatchedExpanded.container)).toThrow(
      /\[aria-controls-collapsed-when-expanded\]/,
    );
    mismatchedExpanded.unmount();

    const mismatchedDisplayNone = render(() => (
      <div>
        <button type="button" aria-expanded="true" aria-controls="display-none-div">
          Toggle
        </button>
        <div id="display-none-div" style={{ display: "none" }}>
          Hidden via inline style
        </div>
      </div>
    ));
    expect(() => assertSurfaceInvariants(mismatchedDisplayNone.container)).toThrow(
      /\[aria-controls-collapsed-when-expanded\]/,
    );
    mismatchedDisplayNone.unmount();

    // Cross-component document-wide duplicate ID detection when one match lives outside container
    const externalDuplicate = document.createElement("div");
    externalDuplicate.id = "shared-disclosure-panel";
    externalDuplicate.setAttribute("aria-hidden", "true");
    document.body.appendChild(externalDuplicate);
    const localWithCollision = render(() => (
      <div>
        <button type="button" aria-expanded="false" aria-controls="shared-disclosure-panel">
          Toggle
        </button>
        <div id="shared-disclosure-panel" aria-hidden="true">
          Local panel
        </div>
      </div>
    ));
    expect(() => assertSurfaceInvariants(localWithCollision.container)).toThrow(
      /\[aria-controls-duplicate-id\]/,
    );
    localWithCollision.unmount();
    externalDuplicate.remove();
  });

  it("blocks progress edge cases, standalone/unit-suffixed formatting leaks, live input value leaks, and <section data-locale='en'> CJK leaks", () => {
    const badProgress = render(() => (
      <div>
        <progress value={5} max={10} aria-valuenow="5" />
        <progress value={25} max={10} />
        <progress value="" max={10} />
        <progress value={40} />
      </div>
    ));
    const progViolations = collectSurfaceInvariantViolations(badProgress.container);
    expect(progViolations.some((v) => v.includes("[progress-aria-conflict]"))).toBe(true);
    expect(progViolations.filter((v) => v.includes("[progress-invalid-value]")).length).toBe(3);
    badProgress.unmount();

    const formattingLeak = render(() => (
      <div style="left: undefinedpx; top: null%; width: Infinitypx;" title="status: null">
        <span>Payload: {"[object Object]"} / Infinity</span>
        <input type="text" value="agent: null" />
      </div>
    ));
    const fmtViolations = collectSurfaceInvariantViolations(formattingLeak.container, { locale: "zh-CN" });
    expect(fmtViolations.some((v) => v.includes("[text-formatting-leak]"))).toBe(true);
    expect(fmtViolations.some((v) => v.includes("[attr-formatting-leak]"))).toBe(true);
    expect(fmtViolations.some((v) => v.includes("[value-formatting-leak]"))).toBe(true);
    formattingLeak.unmount();

    const standaloneNullText = render(() => <div>Current target: null</div>);
    expect(() => assertSurfaceInvariants(standaloneNullText.container, { locale: "en-US" })).toThrow(
      /\[text-formatting-leak\]/,
    );
    standaloneNullText.unmount();

    // Panel wrappers carrying data-locale="en" (e.g. MicroDepotFacilitiesPanel) must NOT be exempted from CJK checks
    const cjkLeakInDataLocaleSection = render(() => (
      <section data-locale="en">
        <span>未翻译的微仓面板文案</span>
      </section>
    ));
    expect(() => assertSurfaceInvariants(cjkLeakInDataLocaleSection.container, { locale: "en-US" })).toThrow(
      /\[en-cjk-leak\]/,
    );
    expect(() => assertSurfaceInvariants(cjkLeakInDataLocaleSection.container, { locale: "zh-CN" })).not.toThrow();
  });
});
