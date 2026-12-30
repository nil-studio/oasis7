export function createPixelWorldFocusController({
  focusMode,
  commandDrawerOpen,
  diagnosticsDrawerOpen,
  setFocusMode,
  setCommandDrawerOpen,
  setDiagnosticsDrawerOpen,
  setMaximized,
}) {
  let focusInvoker = null;
  let commandDrawerInvoker = null;
  let diagnosticsDrawerInvoker = null;

  function rememberInvoker(event) {
    const candidate = event?.currentTarget instanceof HTMLElement
      ? event.currentTarget
      : document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    return candidate;
  }

  function resolveVisibleInvoker(invoker) {
    if (!(invoker instanceof HTMLElement) || !document.contains(invoker)) {
      return null;
    }
    const closedDetails = invoker.closest("details:not([open])");
    if (closedDetails) {
      const summary = closedDetails.querySelector(":scope > summary") || closedDetails.querySelector("summary");
      if (summary instanceof HTMLElement && summary !== invoker) {
        return resolveVisibleInvoker(summary);
      }
    }
    return invoker;
  }

  function restoreFocus(invoker) {
    if (!invoker) {
      return;
    }
    queueMicrotask(() => {
      resolveVisibleInvoker(invoker)?.focus();
    });
  }

  function closeOpenHotspotTooltip() {
    if (typeof document === "undefined") {
      return false;
    }
    const closeBtn = document.querySelector("[data-hotspot-tooltip] .pixel-world-canvas__hotspot-tooltip-close");
    if (!(closeBtn instanceof HTMLElement)) {
      return false;
    }
    closeBtn.click();
    return true;
  }

  function closeOpenMoreControls({ returnFocus = false } = {}) {
    if (typeof document === "undefined") {
      return false;
    }
    const openMore = document.querySelector(".pixel-world-focus-more-controls[open]");
    if (!openMore) {
      return false;
    }
    openMore.removeAttribute("open");
    if (returnFocus) {
      restoreFocus(openMore.querySelector("summary"));
    }
    return true;
  }

  function enterFocusMode(event) {
    focusInvoker = rememberInvoker(event);
    setFocusMode(true);
    setCommandDrawerOpen(false);
    setDiagnosticsDrawerOpen(false);
    setMaximized(false);
  }

  function exitFocusMode() {
    const invoker = focusInvoker;
    closeOpenMoreControls();
    setFocusMode(false);
    setCommandDrawerOpen(false);
    setDiagnosticsDrawerOpen(false);
    setMaximized(false);
    restoreFocus(invoker);
  }

  function closeCommandDrawer({ returnFocus = false } = {}) {
    setCommandDrawerOpen(false);
    if (returnFocus) {
      restoreFocus(commandDrawerInvoker);
    }
  }

  function closeDiagnosticsDrawer({ returnFocus = false } = {}) {
    setDiagnosticsDrawerOpen(false);
    if (returnFocus) {
      restoreFocus(diagnosticsDrawerInvoker);
    }
  }

  function openCommandDrawer(event) {
    commandDrawerInvoker = rememberInvoker(event);
    setCommandDrawerOpen(true);
    setDiagnosticsDrawerOpen(false);
  }

  function openDiagnosticsDrawer(event) {
    diagnosticsDrawerInvoker = rememberInvoker(event);
    setDiagnosticsDrawerOpen(true);
    setCommandDrawerOpen(false);
  }

  function toggleCommandDrawer(event) {
    if (commandDrawerOpen()) {
      closeCommandDrawer({ returnFocus: true });
      return;
    }
    openCommandDrawer(event);
  }

  function toggleDiagnosticsDrawer(event) {
    if (diagnosticsDrawerOpen()) {
      closeDiagnosticsDrawer({ returnFocus: true });
      return;
    }
    openDiagnosticsDrawer(event);
  }

  function handleKeyDown(event) {
    if (event.defaultPrevented || event.key !== "Escape" || !focusMode() || event.isComposing || event.keyCode === 229) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (closeOpenHotspotTooltip()) {
      return;
    }
    if (closeOpenMoreControls({ returnFocus: true })) {
      return;
    }
    if (commandDrawerOpen()) {
      closeCommandDrawer({ returnFocus: true });
      return;
    }
    if (diagnosticsDrawerOpen()) {
      closeDiagnosticsDrawer({ returnFocus: true });
      return;
    }
    exitFocusMode();
  }

  function noteCommandDrawerSummaryOpen(detailsEl) {
    const summary = detailsEl?.querySelector?.(":scope > summary") || detailsEl?.querySelector?.("summary");
    if (summary instanceof HTMLElement) {
      commandDrawerInvoker = summary;
    }
    setCommandDrawerOpen(true);
    setDiagnosticsDrawerOpen(false);
  }

  function noteDiagnosticsDrawerSummaryOpen(detailsEl) {
    const summary = detailsEl?.querySelector?.(":scope > summary") || detailsEl?.querySelector?.("summary");
    if (summary instanceof HTMLElement) {
      diagnosticsDrawerInvoker = summary;
    }
    setDiagnosticsDrawerOpen(true);
    setCommandDrawerOpen(false);
  }

  return {
    enterFocusMode,
    exitFocusMode,
    openCommandDrawer,
    openDiagnosticsDrawer,
    noteCommandDrawerSummaryOpen,
    noteDiagnosticsDrawerSummaryOpen,
    toggleCommandDrawer,
    toggleDiagnosticsDrawer,
    closeCommandDrawer,
    closeDiagnosticsDrawer,
    handleKeyDown,
  };
}
