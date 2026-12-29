import { Show, createSignal, onCleanup, onMount } from "solid-js";

const CANONICAL_VIEWER_ROUTE_HASHES = new Set([
  "#viewer-stage-panel",
  "#viewer-targets-panel",
  "#viewer-details-panel",
]);

function normalizeViewerRouteHash(hash) {
  const normalized = String(hash || "").trim();
  if (normalized === "#viewer-targets-panel" || normalized === "#viewer-details-panel") {
    return normalized;
  }
  return "#viewer-stage-panel";
}

function viewerRouteKeyFromHash(hash) {
  if (hash === "#viewer-targets-panel") return "targets";
  if (hash === "#viewer-details-panel") return "command";
  return "stage";
}

const [activeViewerRouteHash, setActiveViewerRouteHash] = createSignal(
  typeof window !== "undefined" ? normalizeViewerRouteHash(window.location.hash) : "#viewer-stage-panel",
);

function syncActiveViewerRouteHash(nextHash) {
  const sourceHash = nextHash !== undefined
    ? nextHash
    : (typeof window !== "undefined" ? window.location.hash : "");
  const normalized = normalizeViewerRouteHash(sourceHash);
  setActiveViewerRouteHash(normalized);
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.dataset.viewerActiveRoute = viewerRouteKeyFromHash(normalized);
  }
}

function focusViewerTarget(href) {
  const target = href?.startsWith("#") ? document.getElementById(href.slice(1)) : null;
  if (!target) {
    return null;
  }
  let ancestor = target.parentElement?.closest("details");
  while (ancestor) {
    ancestor.open = true;
    ancestor = ancestor.parentElement?.closest("details");
  }
  if (target instanceof HTMLDetailsElement) {
    target.open = true;
  }
  window.location.hash = href;
  if (CANONICAL_VIEWER_ROUTE_HASHES.has(href)) {
    syncActiveViewerRouteHash(href);
  } else {
    syncActiveViewerRouteHash();
  }
  const focusTarget = target instanceof HTMLDetailsElement
    ? target.querySelector("summary") || target
    : target;
  focusTarget.focus();
  target.scrollIntoView?.({ behavior: "auto", block: "start", inline: "nearest" });
  return target;
}

function closeViewerDetails(target) {
  if (!(target instanceof HTMLElement)) {
    return;
  }
  let details = target instanceof HTMLDetailsElement ? target : target.closest("details");
  while (details) {
    details.open = false;
    details = details.parentElement?.closest("details") || null;
  }
}

function isWorldSummaryOverlayOpen() {
  if (typeof document === "undefined") {
    return false;
  }
  const gameplay = document.getElementById("viewer-gameplay-details");
  if (gameplay instanceof HTMLDetailsElement) {
    return gameplay.open;
  }
  const diagnostics = document.getElementById("viewer-diagnostics-panel");
  return Boolean(diagnostics?.open);
}

function closeWorldSummaryOverlay() {
  if (typeof document === "undefined") {
    return false;
  }
  const diagnostics = document.getElementById("viewer-diagnostics-panel");
  const gameplay = document.getElementById("viewer-gameplay-details");
  if (diagnostics) {
    closeViewerDetails(diagnostics);
  }
  if (gameplay) {
    closeViewerDetails(gameplay);
  }
  focusViewerTarget("#viewer-stage-panel");
  return true;
}

function jumpToWorldSummarySection(sectionKey) {
  if (typeof document === "undefined") {
    return null;
  }
  const gameplay = document.getElementById("viewer-gameplay-details");
  const diagnostics = document.getElementById("viewer-diagnostics-panel");
  if (gameplay instanceof HTMLDetailsElement) {
    gameplay.open = true;
  }
  if (sectionKey === "diagnostics") {
    if (diagnostics instanceof HTMLDetailsElement) {
      diagnostics.open = true;
    }
    window.location.hash = "#viewer-diagnostics-panel";
    syncActiveViewerRouteHash();
    const overlay = diagnostics?.closest('[data-viewer-overlay="world-summary"]');
    if (overlay && diagnostics) {
      const toolbarH = overlay.querySelector(".world-summary-overlay__toolbar")?.getBoundingClientRect().height || 52;
      const overlayRect = overlay.getBoundingClientRect();
      const diagRect = diagnostics.getBoundingClientRect();
      overlay.scrollTop = Math.max(0, overlay.scrollTop + (diagRect.top - overlayRect.top) - (toolbarH + 10));
    } else {
      diagnostics?.scrollIntoView?.({ behavior: "auto", block: "start", inline: "nearest" });
    }
    diagnostics?.querySelector("summary")?.focus();
    return diagnostics;
  }
  window.location.hash = "#viewer-gameplay-details";
  syncActiveViewerRouteHash();
  const overlay = gameplay?.closest('[data-viewer-overlay="world-summary"]');
  if (overlay) {
    overlay.scrollTop = 0;
  } else {
    gameplay?.scrollIntoView?.({ behavior: "auto", block: "start", inline: "nearest" });
  }
  gameplay?.querySelector("summary")?.focus();
  return gameplay;
}

function focusViewerAnchor(event) {
  const href = event.currentTarget.getAttribute("href");
  if (!focusViewerTarget(href)) {
    return;
  }
  event.preventDefault();
}

function focusViewerPanel(panelId) {
  return focusViewerTarget(`#${panelId}`);
}

function isEditableEventTarget(target) {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
    return true;
  }
  return target.isContentEditable || Boolean(target.closest("[contenteditable='true']"));
}

function installViewerRouteController() {
  syncActiveViewerRouteHash();
  const handleRouteSync = () => syncActiveViewerRouteHash();
  const handleKeyDown = (event) => {
    if (
      !event.defaultPrevented
      && event.key === "/"
      && !event.ctrlKey
      && !event.metaKey
      && !event.altKey
      && !event.isComposing
      && event.keyCode !== 229
      && !document.body.classList.contains("pixel-world-focus-active")
      && !isEditableEventTarget(event.target)
    ) {
      const searchInput = document.getElementById("entity-search");
      if (searchInput && focusViewerTarget("#viewer-targets-panel")) {
        event.preventDefault();
        searchInput.focus();
        searchInput.select?.();
        return;
      }
    }
    const summaryOpen = isWorldSummaryOverlayOpen();
    const worldFeed = typeof document !== "undefined" ? document.getElementById("viewer-world-feed") : null;
    const feedOpen = worldFeed instanceof HTMLDetailsElement && worldFeed.open;
    const explorationDisclosure = typeof document !== "undefined"
      ? document.querySelector(".pixel-world-exploration-disclosure")
      : null;
    const explorationOpen = explorationDisclosure instanceof HTMLDetailsElement && explorationDisclosure.open;
    const closableHash = [
      "#viewer-targets-panel",
      "#viewer-details-panel",
      "#viewer-diagnostics-panel",
      "#viewer-gameplay-details",
    ].includes(window.location.hash);
    if (
      event.defaultPrevented
      || event.key !== "Escape"
      || event.isComposing
      || event.keyCode === 229
      || document.body.classList.contains("pixel-world-focus-active")
      || (!closableHash && !summaryOpen && !feedOpen && !explorationOpen)
    ) {
      return;
    }
    event.preventDefault();
    if (
      summaryOpen
      || window.location.hash === "#viewer-diagnostics-panel"
      || window.location.hash === "#viewer-gameplay-details"
    ) {
      closeWorldSummaryOverlay();
      return;
    }
    if (!closableHash && explorationOpen) {
      explorationDisclosure.open = false;
      explorationDisclosure.querySelector("summary")?.focus();
      return;
    }
    if (!closableHash && feedOpen) {
      worldFeed.open = false;
      worldFeed.querySelector("summary")?.focus();
      return;
    }
    focusViewerTarget("#viewer-stage-panel");
  };
  window.addEventListener("keydown", handleKeyDown);
  window.addEventListener("hashchange", handleRouteSync);
  window.addEventListener("popstate", handleRouteSync);
  return () => {
    window.removeEventListener("keydown", handleKeyDown);
    window.removeEventListener("hashchange", handleRouteSync);
    window.removeEventListener("popstate", handleRouteSync);
    if (typeof document !== "undefined" && document.documentElement) {
      delete document.documentElement.dataset.viewerActiveRoute;
    }
  };
}

function MobileJumpRail(props) {
  const locale = () => props.locale();
  const translate = (zh, en) => props.tr(locale(), zh, en);
  onMount(() => syncActiveViewerRouteHash());
  const isRouteActive = (href) => activeViewerRouteHash() === href;
  const railLinkClass = (href) =>
    isRouteActive(href) ? "mobile-rail__link mobile-rail__link--active" : "mobile-rail__link";
  return (
    <nav class="mobile-rail" data-viewer-overlay={props["data-viewer-overlay"] || "navigation"} aria-label={translate("主入口分区导航", "Primary entry section navigation")}>
      <a
        class={railLinkClass("#viewer-stage-panel")}
        href="#viewer-stage-panel"
        aria-current={isRouteActive("#viewer-stage-panel") ? "location" : undefined}
        data-route-active={isRouteActive("#viewer-stage-panel") ? "true" : undefined}
        onClick={focusViewerAnchor}
      >
        {translate("世界", "World")}
      </a>
      <a
        class={railLinkClass("#viewer-targets-panel")}
        href="#viewer-targets-panel"
        aria-current={isRouteActive("#viewer-targets-panel") ? "location" : undefined}
        data-route-active={isRouteActive("#viewer-targets-panel") ? "true" : undefined}
        onClick={focusViewerAnchor}
      >
        {translate("目标", "Targets")}
      </a>
      <a
        class={railLinkClass("#viewer-details-panel")}
        href="#viewer-details-panel"
        aria-current={isRouteActive("#viewer-details-panel") ? "location" : undefined}
        data-route-active={isRouteActive("#viewer-details-panel") ? "true" : undefined}
        onClick={focusViewerAnchor}
      >
        {translate("指令", "Command")}
      </a>
    </nav>
  );
}

function findOpenModalFocusables() {
  if (typeof document === "undefined") {
    return [];
  }
  const modal = document.querySelector('.auth-gate[aria-modal="true"]');
  if (!(modal instanceof HTMLElement)) {
    return [];
  }
  return [...modal.querySelectorAll(
    [
      "a[href], summary",
      "button:not([disabled])",
      "input:not([disabled])",
      "select:not([disabled])",
      "textarea:not([disabled])",
      "[tabindex]:not([tabindex='-1'])",
    ].join(","),
  )].filter(
    (element) =>
      !element.closest("[hidden], [inert]")
      && !element.hasAttribute("aria-hidden")
      && (!element.closest("details:not([open])") || element.tagName === "SUMMARY"),
  );
}

function GlobalViewerLocaleSwitch(props) {
  const locale = () => (typeof props.locale === "function" ? props.locale() : props.locale);
  const isZh = () => String(locale() || "").toLowerCase().startsWith("zh");
  const handleKeyDown = (event) => {
    if (event.key !== "Tab") {
      return;
    }
    const modalFocusables = findOpenModalFocusables();
    if (modalFocusables.length === 0) {
      return;
    }
    event.preventDefault();
    const target = event.shiftKey
      ? modalFocusables[modalFocusables.length - 1]
      : modalFocusables[0];
    target?.focus();
  };
  return (
    <Show when={typeof props.onToggleLocale === "function"}>
      <div class="viewer-global-locale" data-viewer-global-control="locale">
        <button
          type="button"
          class="secondary-viewer-nav__locale viewer-global-locale__button"
          data-testid="viewer-locale-toggle"
          data-target-locale={isZh() ? "en" : "zh"}
          aria-label={isZh() ? "Switch to English" : "切换为中文"}
          title={isZh() ? "Switch to English" : "切换为中文"}
          onKeyDown={handleKeyDown}
          onClick={() => props.onToggleLocale()}
        >
          {isZh() ? "EN" : "中文"}
        </button>
      </div>
    </Show>
  );
}

function resolveSecondaryNavOverlayTarget() {
  if (typeof document === "undefined") {
    return { open: false, controlsId: "viewer-diagnostics-panel" };
  }
  const gameplay = document.getElementById("viewer-gameplay-details");
  const diagnostics = document.getElementById("viewer-diagnostics-panel");
  const gameplayOpen = gameplay instanceof HTMLDetailsElement && gameplay.open;
  const diagnosticsOpen = diagnostics instanceof HTMLDetailsElement && diagnostics.open;
  return {
    open: gameplayOpen || diagnosticsOpen,
    controlsId: gameplayOpen && !diagnosticsOpen ? "viewer-gameplay-details" : "viewer-diagnostics-panel",
  };
}

function SecondaryViewerNavigation(props) {
  const locale = () => props.locale();
  const translate = (zh, en) => props.tr(locale(), zh, en);
  const [diagnosticsOpen, setDiagnosticsOpen] = createSignal(false);
  const [controlledPanelId, setControlledPanelId] = createSignal("viewer-diagnostics-panel");
  const syncOpenState = () => {
    const next = resolveSecondaryNavOverlayTarget();
    setDiagnosticsOpen(next.open);
    setControlledPanelId(next.controlsId);
  };
  const toggleDiagnostics = () => {
    if (isWorldSummaryOverlayOpen()) {
      closeWorldSummaryOverlay();
      syncOpenState();
      return;
    }
    focusViewerTarget("#viewer-diagnostics-panel");
    syncOpenState();
  };
  onMount(() => {
    const diagnostics = document.getElementById("viewer-diagnostics-panel");
    const gameplay = document.getElementById("viewer-gameplay-details");
    const handleGameplayToggle = () => {
      if (
        gameplay instanceof HTMLDetailsElement
        && !gameplay.open
        && diagnostics instanceof HTMLDetailsElement
        && diagnostics.open
      ) {
        diagnostics.open = false;
      }
      syncOpenState();
    };
    syncOpenState();
    diagnostics?.addEventListener("toggle", syncOpenState);
    gameplay?.addEventListener("toggle", handleGameplayToggle);
    onCleanup(() => {
      diagnostics?.removeEventListener("toggle", syncOpenState);
      gameplay?.removeEventListener("toggle", handleGameplayToggle);
    });
  });
  return (
    <nav class="secondary-viewer-nav" aria-label={translate("次级查看入口", "Secondary viewer navigation")}>
      <button
        type="button"
        class="secondary-viewer-nav__more"
        aria-controls={controlledPanelId()}
        aria-expanded={diagnosticsOpen()}
        onClick={toggleDiagnostics}
      >
        {translate("更多", "More")}
      </button>
    </nav>
  );
}

export {
  GlobalViewerLocaleSwitch,
  MobileJumpRail,
  SecondaryViewerNavigation,
  closeWorldSummaryOverlay,
  focusViewerAnchor,
  focusViewerPanel,
  installViewerRouteController,
  jumpToWorldSummarySection,
};
