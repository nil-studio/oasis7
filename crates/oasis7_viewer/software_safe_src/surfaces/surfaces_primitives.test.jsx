import { createSignal } from "solid-js";
import { fireEvent, render } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import {
  BoundedProgress,
  SelectableActionCard,
  normalizeBoundedProgress,
} from "./index.js";
import { createScopedEpochTracker } from "../domain_models/scoped_epoch_tracker.js";

describe("L3 surfaces: SelectableActionCard", () => {
  it("renders accessible button semantics without nested focusable roles and coordinates click, double-click, quick-command, and Enter activation", () => {
    const [selected, setSelected] = createSignal(false);
    const onSelect = vi.fn(() => setSelected(true));
    const onOpenSelected = vi.fn();

    const view = render(() => (
      <SelectableActionCard
        testId="card-agent-0"
        selectKind="agent"
        selectId="agent-0"
        agentSessionStatus="current"
        selected={selected()}
        title="Rover Alpha"
        coords="12m, 34m"
        selectedLabel="Selected"
        quickActionLabel="Command →"
        onSelect={onSelect}
        onOpenSelected={onOpenSelected}
      >
        <div class="badge-row">Active</div>
      </SelectableActionCard>
    ));

    const btn = view.getByTestId("card-agent-0");
    expect(btn.tagName).toBe("BUTTON");
    expect(btn).toHaveAttribute("type", "button");
    expect(btn).toHaveAttribute("aria-pressed", "false");
    expect(btn).toHaveAttribute("data-selected", "false");

    // Enter while unselected does not trigger onOpenSelected
    fireEvent.keyDown(btn, { key: "Enter" });
    expect(onOpenSelected).not.toHaveBeenCalled();

    // First click selects card and reveals quick-command pill with zero nested focusable controls
    fireEvent.click(btn);
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(btn).toHaveAttribute("aria-pressed", "true");
    expect(btn).toHaveAttribute("data-selected", "true");
    expect(
      btn.querySelectorAll('button, a[href], [role="link"], [role="button"], [tabindex]'),
    ).toHaveLength(0);

    // Clicking quick-command pill triggers onOpenSelected and stops propagation to onSelect
    const quickPill = view.getByTestId("target-card-open-command");
    fireEvent.click(quickPill);
    expect(onOpenSelected).toHaveBeenCalledTimes(1);
    expect(onSelect).toHaveBeenCalledTimes(1);

    // Enter while selected opens details/command surface directly
    fireEvent.keyDown(btn, { key: "Enter" });
    expect(onOpenSelected).toHaveBeenCalledTimes(2);

    // Double-click invokes both onSelect and onOpenSelected
    fireEvent.dblClick(btn);
    expect(onSelect).toHaveBeenCalledTimes(2);
    expect(onOpenSelected).toHaveBeenCalledTimes(3);
  });
});

describe("L3 surfaces: BoundedProgress", () => {
  it("clamps non-finite, negative, overflow, and degenerate max values while keeping value and max in the same unit domain", () => {
    expect(normalizeBoundedProgress(8250, 10000)).toEqual({
      value: 8250,
      max: 10000,
      percent: 83,
    });
    expect(normalizeBoundedProgress(-50, 10000)).toEqual({
      value: 0,
      max: 10000,
      percent: 0,
    });
    expect(normalizeBoundedProgress(25000, 10000)).toEqual({
      value: 10000,
      max: 10000,
      percent: 100,
    });
    expect(normalizeBoundedProgress(Number.NaN, 0)).toEqual({
      value: 0,
      max: 100,
      percent: 0,
    });

    const view = render(() => (
      <BoundedProgress
        testId="cliff-progress"
        max={10000}
        value={7500}
        ariaLabel="Next move progress"
      />
    ));
    const bar = view.getByTestId("cliff-progress");
    expect(bar.tagName).toBe("PROGRESS");
    expect(bar).toHaveAttribute("max", "10000");
    expect(bar).toHaveAttribute("value", "7500");
    expect(bar).toHaveAttribute("aria-label", "Next move progress");
    expect(bar).toHaveAttribute("data-progress-pct", "75");
    expect(bar).not.toHaveAttribute("aria-valuenow");
  });
});

describe("L2 domain_models: createScopedEpochTracker", () => {
  it("invalidates prior async epoch tokens across next(), invalidate(), and dispose()", () => {
    const tracker = createScopedEpochTracker();
    const first = tracker.next();
    expect(first()).toBe(true);

    const captured = tracker.capture();
    expect(captured()).toBe(true);

    const second = tracker.next();
    expect(first()).toBe(false);
    expect(captured()).toBe(false);
    expect(second()).toBe(true);

    tracker.invalidate();
    expect(second()).toBe(false);

    const third = tracker.next();
    expect(third()).toBe(true);
    tracker.dispose();
    expect(tracker.isDisposed()).toBe(true);
    expect(third()).toBe(false);
    expect(tracker.next()()).toBe(false);
  });
});
