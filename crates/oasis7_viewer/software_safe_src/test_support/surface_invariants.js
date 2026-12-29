const NATIVE_OUTER_INTERACTIVE_SELECTOR = "button, a[href], summary";
const NATIVE_INNER_INTERACTIVE_SELECTOR =
  'button, a[href], input:not([type="hidden"]), select, textarea, summary, details';

const NON_JSON_FORMATTING_ACCIDENT_RE =
  /(?:\bNaN(?:\b|px|%|em|rem|vh|vw)|-?\bInfinity(?:\b|px|%|em|rem|vh|vw)|\bundefined(?:\b|px|%|em|rem|vh|vw)|\[object Object\])/;
const FORMATTING_ACCIDENT_RE =
  /(?:\bNaN(?:\b|px|%|em|rem|vh|vw)|-?\bInfinity(?:\b|px|%|em|rem|vh|vw)|\bundefined(?:\b|px|%|em|rem|vh|vw)|\bnull(?:\b|px|%|em|rem|vh|vw)|\[object Object\])/;
const CJK_HAN_RE = /\p{Script=Han}/u;

const ACCESSIBLE_TEXT_ATTRS = [
  "aria-label",
  "aria-valuetext",
  "title",
  "placeholder",
  "alt",
];
const NUMERIC_OR_STYLE_ATTRS = [
  "style",
  "aria-valuenow",
  "aria-valuemin",
  "aria-valuemax",
];
const DEFAULT_AUTONYM_EXEMPT_SELECTORS = [
  '[data-viewer-global-control="locale"]',
  '[data-testid="viewer-locale-toggle"]',
  'button[data-locale="zh"]',
  'button[data-locale^="zh-"]',
  'button[data-target-locale]',
  '[data-allow-autonym="true"]',
];

function describeElement(el) {
  if (!el || el.nodeType !== 1) return "<unknown>";
  const tag = el.tagName.toLowerCase();
  const id = el.id ? `#${el.id}` : "";
  const testId = el.getAttribute("data-testid");
  const testIdSuffix = testId ? `[data-testid="${testId}"]` : "";
  const cls = typeof el.className === "string" && el.className.trim()
    ? `.${el.className.trim().split(/\s+/).slice(0, 2).join(".")}`
    : "";
  return `<${tag}${id}${testIdSuffix}${cls}>`;
}

function escapeAttrValue(raw) {
  return String(raw).replace(/\\/g, "\\\\").replace(/"/g, '\\"');
}

function queryAllById(root, id) {
  if (!root || typeof root.querySelectorAll !== "function") return [];
  return Array.from(root.querySelectorAll(`[id="${escapeAttrValue(id)}"]`));
}

function hasInteractiveAriaRole(el) {
  if (!el || el.nodeType !== 1 || !el.hasAttribute?.("role")) return false;
  const rawRole = String(el.getAttribute("role") || "").trim().toLowerCase();
  if (!rawRole) return false;
  return rawRole.split(/\s+/).some((token) => token === "button" || token === "link");
}

function isOuterInteractiveControl(el) {
  if (!el || el.nodeType !== 1) return false;
  return Boolean(el.matches?.(NATIVE_OUTER_INTERACTIVE_SELECTOR)) || hasInteractiveAriaRole(el);
}

function isInnerInteractiveControl(el) {
  if (!el || el.nodeType !== 1) return false;
  return Boolean(el.matches?.(NATIVE_INNER_INTERACTIVE_SELECTOR)) || hasInteractiveAriaRole(el);
}

function isDetailsElement(el) {
  return Boolean(el && el.nodeType !== 1 ? false : el?.tagName?.toLowerCase() === "details");
}

function hasClosedAncestorDetails(el) {
  let parent = el?.parentElement || null;
  while (parent) {
    if (isDetailsElement(parent) && !parent.open) {
      return true;
    }
    parent = parent.parentElement;
  }
  return false;
}

function isElementEffectivelyHiddenOrCollapsed(el) {
  if (!el || el.nodeType !== 1) return true;
  if (isDetailsElement(el) && !el.open) return true;
  if (hasClosedAncestorDetails(el)) return true;
  let cursor = el;
  while (cursor && cursor.nodeType === 1) {
    const inlineDisplay = String(cursor.style?.display || "").trim().toLowerCase();
    const inlineVisibility = String(cursor.style?.visibility || "").trim().toLowerCase();
    if (
      cursor.hidden === true
      || cursor.hasAttribute("hidden")
      || cursor.getAttribute("aria-hidden") === "true"
      || cursor.hasAttribute("inert")
      || inlineDisplay === "none"
      || inlineVisibility === "hidden"
    ) {
      return true;
    }
    cursor = cursor.parentElement;
  }
  return false;
}

function checkNestedInteractiveControls(container, violations) {
  const candidates = [
    ...(container.nodeType === 1 ? [container] : []),
    ...Array.from(container.querySelectorAll(`${NATIVE_OUTER_INTERACTIVE_SELECTOR}, [role]`)),
  ];
  const outerControls = candidates.filter(isOuterInteractiveControl);

  for (const outer of outerControls) {
    const innerCandidates = Array.from(
      outer.querySelectorAll(`${NATIVE_INNER_INTERACTIVE_SELECTOR}, [role]`),
    );
    for (const inner of innerCandidates) {
      if (isInnerInteractiveControl(inner)) {
        violations.push(
          `[nested-interactive] ${describeElement(outer)} must not nest interactive control ${describeElement(inner)}`,
        );
      }
    }
    const innerTabbables = Array.from(outer.querySelectorAll("[tabindex]"));
    for (const inner of innerTabbables) {
      const rawTabIndex = String(inner.getAttribute("tabindex") ?? "").trim();
      const parsed = Number.parseInt(rawTabIndex, 10);
      if (Number.isFinite(parsed) && parsed >= 0) {
        violations.push(
          `[nested-tabindex] ${describeElement(outer)} must not nest focusable descendant ${describeElement(inner)} with tabindex="${rawTabIndex}"`,
        );
      }
    }
  }
}

function checkDisclosureContracts(container, options, violations) {
  const allowUnmountedWhenCollapsed = options.allowUnmountedWhenCollapsed === true;
  const docRoot = container.isConnected && container.ownerDocument ? container.ownerDocument : container;

  const expandedNodes = Array.from(container.querySelectorAll("[aria-expanded]"));
  if (container.nodeType === 1 && container.hasAttribute?.("aria-expanded")) {
    expandedNodes.unshift(container);
  }
  for (const control of expandedNodes) {
    const rawExpanded = control.getAttribute("aria-expanded");
    if (rawExpanded !== "true" && rawExpanded !== "false") {
      violations.push(
        `[aria-expanded-value] ${describeElement(control)} has invalid aria-expanded=${JSON.stringify(rawExpanded)} (expected "true" or "false")`,
      );
    }
  }

  const controlsNodes = Array.from(container.querySelectorAll("[aria-controls]"));
  if (container.nodeType === 1 && container.hasAttribute?.("aria-controls")) {
    controlsNodes.unshift(container);
  }
  for (const control of controlsNodes) {
    const rawControls = String(control.getAttribute("aria-controls") ?? "").trim();
    if (!rawControls || rawControls === "undefined" || rawControls === "null") {
      violations.push(
        `[aria-controls-empty] ${describeElement(control)} has empty or invalid aria-controls=${JSON.stringify(control.getAttribute("aria-controls"))}`,
      );
      continue;
    }
    const targetIds = rawControls.split(/\s+/).filter(Boolean);
    const expandedAttr = control.getAttribute("aria-expanded");

    for (const targetId of targetIds) {
      if (targetId === "undefined" || targetId === "null") {
        violations.push(
          `[aria-controls-token] ${describeElement(control)} references invalid ID token ${JSON.stringify(targetId)}`,
        );
        continue;
      }
      const matches = queryAllById(docRoot, targetId);

      if (matches.length > 1) {
        violations.push(
          `[aria-controls-duplicate-id] ${describeElement(control)} references duplicate target id="${targetId}" (${matches.length} elements)`,
        );
        continue;
      }

      const target = matches[0] || null;
      if (expandedAttr === "true") {
        if (!target) {
          violations.push(
            `[aria-controls-missing] ${describeElement(control)} with aria-expanded="true" references missing target #${targetId}`,
          );
          continue;
        }
        if (isElementEffectivelyHiddenOrCollapsed(target)) {
          violations.push(
            `[aria-controls-collapsed-when-expanded] ${describeElement(control)} has aria-expanded="true" but target ${describeElement(target)} is hidden or closed`,
          );
        }
      } else if (expandedAttr === "false") {
        if (!target) {
          if (!allowUnmountedWhenCollapsed) {
            violations.push(
              `[aria-controls-missing] ${describeElement(control)} with aria-expanded="false" references missing target #${targetId}`,
            );
          }
          continue;
        }
        if (!isElementEffectivelyHiddenOrCollapsed(target)) {
          violations.push(
            `[aria-controls-visible-when-collapsed] ${describeElement(control)} has aria-expanded="false" but target ${describeElement(target)} is neither hidden nor closed`,
          );
        }
      } else if (!target && !allowUnmountedWhenCollapsed) {
        violations.push(
          `[aria-controls-missing] ${describeElement(control)} references missing target #${targetId}`,
        );
      }
    }
  }
}

function checkProgressElements(container, violations) {
  const progressNodes = Array.from(container.querySelectorAll("progress"));
  if (container.nodeType === 1 && container.tagName?.toLowerCase() === "progress") {
    progressNodes.unshift(container);
  }
  for (const prog of progressNodes) {
    const hasValue = prog.hasAttribute("value");
    const hasMax = prog.hasAttribute("max");
    if (hasValue && hasMax && prog.hasAttribute("aria-valuenow")) {
      violations.push(
        `[progress-aria-conflict] ${describeElement(prog)} must not set aria-valuenow alongside native value and max`,
      );
    }
    let effectiveMax = 1;
    if (hasMax) {
      const rawMax = String(prog.getAttribute("max") ?? "").trim();
      const maxNum = rawMax === "" ? Number.NaN : Number(rawMax);
      if (!Number.isFinite(maxNum) || maxNum <= 0) {
        violations.push(
          `[progress-invalid-max] ${describeElement(prog)} has non-positive or non-finite max=${JSON.stringify(prog.getAttribute("max"))}`,
        );
        effectiveMax = Number.NaN;
      } else {
        effectiveMax = maxNum;
      }
    }
    if (hasValue) {
      const rawVal = String(prog.getAttribute("value") ?? "").trim();
      const valNum = rawVal === "" ? Number.NaN : Number(rawVal);
      if (
        !Number.isFinite(valNum)
        || valNum < 0
        || (Number.isFinite(effectiveMax) && effectiveMax > 0 && valNum > effectiveMax)
      ) {
        violations.push(
          `[progress-invalid-value] ${describeElement(prog)} has out-of-range or non-finite value=${JSON.stringify(prog.getAttribute("value"))} (max=${JSON.stringify(hasMax ? prog.getAttribute("max") : "1 (default)")})`,
        );
      }
    }
  }
}

function isInsideSkippedTag(node) {
  const parent = node.nodeType === 1 ? node : node.parentElement;
  return Boolean(parent?.closest?.("script, style"));
}

function isInsideRawJsonDump(node) {
  const parent = node.nodeType === 1 ? node : node.parentElement;
  return Boolean(parent?.closest?.("pre.json, code.json, [data-raw-json='true']"));
}

function isExemptFromEnglishCjk(el, exemptSelector) {
  if (!el || el.nodeType !== 1) return false;
  return Boolean(el.closest?.(exemptSelector));
}

function isVisibleValueControl(el) {
  if (!el || el.nodeType !== 1) return false;
  const tag = el.tagName.toLowerCase();
  if (tag === "textarea") return true;
  if (tag === "input") {
    return String(el.getAttribute("type") || "text").trim().toLowerCase() !== "hidden";
  }
  return false;
}

function checkFormattingAndBilingualPurity(container, options, violations) {
  const normalizedLocale = String(options.locale || "").trim().toLowerCase();
  const isEnglishLocale = normalizedLocale.startsWith("en");
  const checkEnglishCjkPurity = options.checkEnglishCjkPurity !== false;
  const customCjkSelectors = Array.isArray(options.allowCjkSelectors) ? options.allowCjkSelectors : [];
  const combinedExemptSelector = [...DEFAULT_AUTONYM_EXEMPT_SELECTORS, ...customCjkSelectors].join(", ");

  const doc = container.ownerDocument || (typeof document !== "undefined" ? document : null);
  if (doc && typeof doc.createTreeWalker === "function") {
    const walker = doc.createTreeWalker(container, 4 /* NodeFilter.SHOW_TEXT */);
    let textNode = walker.nextNode();
    while (textNode) {
      if (!isInsideSkippedTag(textNode)) {
        const value = String(textNode.nodeValue || "");
        const pattern = isInsideRawJsonDump(textNode) ? NON_JSON_FORMATTING_ACCIDENT_RE : FORMATTING_ACCIDENT_RE;
        if (pattern.test(value)) {
          violations.push(
            `[text-formatting-leak] ${describeElement(textNode.parentElement)} text leaked formatting token: ${JSON.stringify(value.trim().slice(0, 120))}`,
          );
        }
        if (
          isEnglishLocale
          && checkEnglishCjkPurity
          && CJK_HAN_RE.test(value)
          && !isExemptFromEnglishCjk(textNode.parentElement, combinedExemptSelector)
        ) {
          violations.push(
            `[en-cjk-leak] ${describeElement(textNode.parentElement)} rendered CJK text under English locale (${options.locale}): ${JSON.stringify(value.trim().slice(0, 120))}`,
          );
        }
      }
      textNode = walker.nextNode();
    }
  }

  const elements = [
    ...(container.nodeType === 1 ? [container] : []),
    ...(typeof container.querySelectorAll === "function" ? Array.from(container.querySelectorAll("*")) : []),
  ];
  for (const el of elements) {
    if (isInsideSkippedTag(el)) continue;
    const exemptCjk = isExemptFromEnglishCjk(el, combinedExemptSelector);
    for (const attrName of [...ACCESSIBLE_TEXT_ATTRS, ...NUMERIC_OR_STYLE_ATTRS]) {
      const val = el.getAttribute?.(attrName);
      if (!val) continue;
      if (FORMATTING_ACCIDENT_RE.test(val)) {
        violations.push(
          `[attr-formatting-leak] ${describeElement(el)} attribute ${attrName}=${JSON.stringify(val)} leaked formatting token`,
        );
      }
    }
    if (isEnglishLocale && checkEnglishCjkPurity && !exemptCjk) {
      for (const attrName of ACCESSIBLE_TEXT_ATTRS) {
        const val = el.getAttribute?.(attrName);
        if (val && CJK_HAN_RE.test(val)) {
          violations.push(
            `[en-cjk-attr-leak] ${describeElement(el)} attribute ${attrName}=${JSON.stringify(val)} leaked CJK text under English locale (${options.locale})`,
          );
        }
      }
    }
    if (isVisibleValueControl(el) && typeof el.value === "string" && el.value.length > 0) {
      if (FORMATTING_ACCIDENT_RE.test(el.value)) {
        violations.push(
          `[value-formatting-leak] ${describeElement(el)} live value=${JSON.stringify(el.value.slice(0, 120))} leaked formatting token`,
        );
      }
      if (isEnglishLocale && checkEnglishCjkPurity && !exemptCjk && CJK_HAN_RE.test(el.value)) {
        violations.push(
          `[en-cjk-value-leak] ${describeElement(el)} live value=${JSON.stringify(el.value.slice(0, 120))} leaked CJK text under English locale (${options.locale})`,
        );
      }
    }
  }
}

export function collectSurfaceInvariantViolations(container, options = {}) {
  if (!container || typeof container.querySelectorAll !== "function") {
    return ["[invalid-container] assertSurfaceInvariants requires a DOM Element or DocumentFragment container"];
  }
  const violations = [];
  checkNestedInteractiveControls(container, violations);
  checkDisclosureContracts(container, options, violations);
  checkProgressElements(container, violations);
  checkFormattingAndBilingualPurity(container, options, violations);
  return violations;
}

export function assertSurfaceInvariants(container, options = {}) {
  const violations = collectSurfaceInvariantViolations(container, options);
  if (violations.length > 0) {
    const localeLabel = options.locale ? ` (locale=${options.locale})` : "";
    throw new Error(
      `surface_invariants failed${localeLabel} with ${violations.length} violation(s):\n- ${violations.join("\n- ")}`,
    );
  }
}
