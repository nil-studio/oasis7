// Async renderers can focus their canvas after an account dialog has mounted.
// Keep the active modal's focus boundary valid as its controls arrive, while
// allowing persistent shell-level controls (such as the global locale toggle).
const DIALOG_FOCUSABLE_SELECTOR = [
  "input:not([disabled]):not([type=\"hidden\"])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "button:not([disabled])",
  "a[href]",
  "summary",
  "[tabindex]:not([tabindex=\"-1\"]):not([disabled])",
].join(",");

function isDisabledByFieldset(node) {
  const fieldset = node.closest("fieldset[disabled]");
  if (!fieldset) return false;
  const firstLegend = Array.from(fieldset.children).find((child) => child.tagName === "LEGEND");
  return !firstLegend || !firstLegend.contains(node);
}

export function isGlobalViewerControl(target) {
  return target instanceof Element && Boolean(target.closest("[data-viewer-global-control]"));
}

export function keepFocusInDialog(getDialog) {
  function guard(event) {
    const dialog = getDialog();
    if (!dialog?.isConnected || dialog.contains(event.target) || isGlobalViewerControl(event.target)) return;
    const first = [...dialog.querySelectorAll(DIALOG_FOCUSABLE_SELECTOR)]
      .find((node) => !node.closest("[hidden], [inert], [aria-hidden=\"true\"]") && !isDisabledByFieldset(node));
    (first || dialog).focus();
  }
  document.addEventListener("focusin", guard);
  return () => document.removeEventListener("focusin", guard);
}
