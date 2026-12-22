import { createSignal, onCleanup, onMount } from "solid-js";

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

function installViewerRouteController() {
  syncActiveViewerRouteHash();
  const handleRouteSync = () => syncActiveViewerRouteHash();
  const handleKeyDown = (event) => {
    if (
      event.defaultPrevented
      || event.key !== "Escape"
      || event.isComposing
      || event.keyCode === 229
      || document.body.classList.contains("pixel-world-focus-active")
      || !["#viewer-targets-panel", "#viewer-details-panel", "#viewer-diagnostics-panel"].includes(window.location.hash)
    ) {
      return;
    }
    event.preventDefault();
    if (window.location.hash === "#viewer-diagnostics-panel") {
      closeViewerDetails(document.getElementById("viewer-diagnostics-panel"));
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

function SecondaryViewerNavigation(props) {
  const locale = () => props.locale();
  const translate = (zh, en) => props.tr(locale(), zh, en);
  const [diagnosticsOpen, setDiagnosticsOpen] = createSignal(false);
  const openDiagnostics = () => {
    const target = focusViewerTarget("#viewer-diagnostics-panel");
    setDiagnosticsOpen(Boolean(target?.open));
  };
  onMount(() => {
    const diagnostics = document.getElementById("viewer-diagnostics-panel");
    if (!diagnostics) return;
    const update = () => setDiagnosticsOpen(diagnostics.open);
    diagnostics.addEventListener("toggle", update);
    onCleanup(() => diagnostics.removeEventListener("toggle", update));
  });
  return (
    <nav class="secondary-viewer-nav" aria-label={translate("次级查看入口", "Secondary viewer navigation")}>
      <button
        type="button"
        class="secondary-viewer-nav__more"
        aria-controls="viewer-diagnostics-panel"
        aria-expanded={diagnosticsOpen()}
        onClick={openDiagnostics}
      >
        {translate("更多", "More")}
      </button>
    </nav>
  );
}

export { MobileJumpRail, SecondaryViewerNavigation, focusViewerAnchor, focusViewerPanel, installViewerRouteController };
