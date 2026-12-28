// Async renderers can focus their canvas after an account dialog has mounted.
// Keep the active modal's focus boundary valid as its controls arrive, while
// allowing persistent shell-level controls (such as the global locale toggle).
export function isGlobalViewerControl(target) {
  return target instanceof Element && Boolean(target.closest("[data-viewer-global-control]"));
}

export function keepFocusInDialog(getDialog) {
  function guard(event) {
    const dialog = getDialog();
    if (!dialog?.isConnected || dialog.contains(event.target) || isGlobalViewerControl(event.target)) return;
    const first = [...dialog.querySelectorAll('input:not([disabled]),button:not([disabled]),[tabindex="0"]')]
      .find(node => !node.closest("[hidden], [inert]"));
    (first || dialog).focus();
  }
  document.addEventListener("focusin", guard);
  return () => document.removeEventListener("focusin", guard);
}
