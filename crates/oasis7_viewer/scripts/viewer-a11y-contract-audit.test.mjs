import assert from "node:assert/strict";
import { resolve } from "node:path";
import test from "node:test";
import {
  auditViewerA11yDirectory,
  auditViewerA11ySourceText,
} from "./viewer-a11y-contract-audit.mjs";

const viewerRoot = resolve(new URL("..", import.meta.url).pathname);
const repoRoot = resolve(viewerRoot, "..", "..");
const sourceDir = resolve(viewerRoot, "software_safe_src");

test("all viewer software_safe_src JSX files pass static A11y focus-nesting and progress scale audit", async () => {
  const violations = await auditViewerA11yDirectory(sourceDir, repoRoot);
  assert.deepEqual(violations, []);
});

test("blocks nested <button>, case-insensitive role='button|link', non-negative tabIndex, and comment/self-closing/apostrophe or children-prop subtrees", () => {
  const sample = [
    "export function BrokenCard(props) {",
    "  return (",
    "    // Leading line comment before root button must not hide JSX subtree",
    '    <button type="button" data-icon={<Icon size={16} />} data-note={props.x ? <span>Don\'t</span> : null}>',
    '      <button type="button" onClick={props.onPin}>Pin</button>',
    '      <span role="LINK" tabIndex={0} onClick={props.onInspect}>Inspect</span>',
    '      <Show when={props.active} fallback={<div role="Button">Fallback</div>}>',
    '        <div tabindex={props.visible ? 0 : -1}>Conditional focus</div>',
    '        <span tabindex="0px">HTML-parsed zero tabindex</span>',
    "      </Show>",
    "    </button>",
    "  );",
    "}",
    "export const ExplicitChildrenProp = () => <button type='button' children={<button type='button'>Inner</button>} />;",
  ].join("\n");

  const violations = auditViewerA11ySourceText("broken_card.jsx", sample);
  assert.equal(violations.length, 7);
  assert.match(violations[0], /^broken_card\.jsx:5 \[nested-button-control\]/);
  assert.match(violations[1], /^broken_card\.jsx:6 \[nested-interactive-role\]/);
  assert.match(violations[2], /^broken_card\.jsx:6 \[nested-focusable-tabindex\]/);
  assert.match(violations[3], /^broken_card\.jsx:7 \[nested-interactive-role\]/);
  assert.match(violations[4], /^broken_card\.jsx:8 \[nested-focusable-tabindex\]/);
  assert.match(violations[5], /^broken_card\.jsx:9 \[nested-focusable-tabindex\]/);
  assert.match(violations[6], /^broken_card\.jsx:14 \[nested-button-control\]/);
});

test("allows sibling interactive layout after self-closing JSX inside {expr}, negative tabIndex={-1}, and JS comparisons", () => {
  const sample = [
    "export function CleanSelectableCard(props) {",
    "  const isLow = () => props.count < props.limit && props.limit > 0;",
    "  return (",
    '    <div class="selectable-card">',
    '      <button type="button" tabIndex={0} onClick={() => props.index < props.max && props.onSelect()}>',
    "        {props.icon ? <Icon size={16} /> : null}",
    '        <span {...props.badgeAttrs} tabIndex={-1}>Don\'t trap sibling</span>',
    '        <span tabindex="-1">{isLow() ? "Low" : "OK"}</span>',
    "        <span tabIndex={props.disabled ? -1 : undefined}>Hint</span>",
    "      </button>",
    '      <button type="button" onClick={props.onSecondary}>Legitimate Sibling Button</button>',
    "    </div>",
    "  );",
    "}",
  ].join("\n");

  const violations = auditViewerA11ySourceText("clean_card.jsx", sample);
  assert.deepEqual(violations, []);
});

test("blocks conflicting aria-valuenow on <progress> when max and value are defined, while allowing native progress", () => {
  const broken = [
    "export function ProgressSamples(props) {",
    "  return (",
    "    <div>",
    '      <progress max={10000} value={props.progressBps} aria-valuenow={props.progressPct} aria-label="Cliffhanger" />',
    '      <progress max="100" value="40" aria-valuenow="0.4" aria-label="Ratio mismatch" />',
    '      <progress max={10000} value={props.progressBps} aria-label="Native semantics" />',
    "    </div>",
    "  );",
    "}",
  ].join("\n");

  const violations = auditViewerA11ySourceText("progress_samples.jsx", broken);
  assert.equal(violations.length, 2);
  assert.match(violations[0], /^progress_samples\.jsx:4 \[conflicting-progress-aria-valuenow\]/);
  assert.match(violations[1], /^progress_samples\.jsx:5 \[conflicting-progress-aria-valuenow\]/);
});
