const MARGIN = 10;
const MIN_HEIGHT = 56;

function overlapsHorizontally(rect, span) {
  if (!span || !Number.isFinite(span.left) || !Number.isFinite(span.right) || span.right <= span.left) {
    return true;
  }
  if (!Number.isFinite(rect?.left) || !Number.isFinite(rect?.right) || rect.right <= rect.left) {
    return true;
  }
  return rect.right > span.left - 6 && rect.left < span.right + 6;
}

export function hotspotTooltipSafeBand(
  summary,
  command,
  viewportHeight,
  preferredTop = 52,
  extraObstacles = [],
  horizontalSpan = null,
) {
  const obstacles = [summary, command, ...(Array.isArray(extraObstacles) ? extraObstacles : [])]
    .filter((rect) => Boolean(rect) && overlapsHorizontally(rect, horizontalSpan))
    .map((rect) => ({
      top: Math.max(MARGIN, rect.top - 6),
      bottom: Math.min(viewportHeight - MARGIN, (rect.bottom ?? viewportHeight) + 6),
    }))
    .sort((a, b) => a.top - b.top);
  const bands = [];
  let cursor = MARGIN;
  for (const obstacle of obstacles) {
    if (obstacle.top - cursor >= MIN_HEIGHT) bands.push({ top: cursor, bottom: obstacle.top });
    cursor = Math.max(cursor, obstacle.bottom);
  }
  if (viewportHeight - MARGIN - cursor >= MIN_HEIGHT) bands.push({ top: cursor, bottom: viewportHeight - MARGIN });
  // Keep the close reachable even on smaller viewports with no unoccupied HUD band.
  if (!bands.length) bands.push({ top: MARGIN, bottom: Math.max(MARGIN + MIN_HEIGHT, viewportHeight - MARGIN) });
  const distance = (band) => Math.abs(Math.max(band.top, Math.min(band.bottom - MIN_HEIGHT, preferredTop)) - preferredTop);
  bands.sort((a, b) => distance(a) - distance(b));
  const band = bands[0];
  return { top: band.top, maxHeight: band.bottom - band.top };
}

export function installHotspotTooltipPlacement(tooltip) {
  const feed = document.querySelector('[data-viewer-overlay="feed"]');
  const command = document.querySelector('[data-viewer-overlay="next-move"]');
  const summary = feed?.querySelector("summary");
  const cinematicEntry = document.querySelector('[data-viewer-overlay="cinematic-entry"]');
  const secondaryNav = document.querySelector(".secondary-viewer-nav");
  const focusHud = document.querySelector('[data-focus-hud="true"]');
  const focusReceipt = document.querySelector(".pixel-world-focus-receipt");
  const radar = document.querySelector('[data-testid="pixel-world-tactical-radar"]');
  const exploration = document.querySelector(".pixel-world-exploration-disclosure");
  const visibleRect = (node) => {
    if (!node) return null;
    const style = getComputedStyle(node);
    if (style.display === "none" || style.visibility === "hidden" || Number(style.opacity) === 0) return null;
    const rect = node.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0 ? rect : null;
  };
  const update = () => {
    tooltip.style.removeProperty("top");
    tooltip.style.removeProperty("bottom");
    const tooltipRect = tooltip.getBoundingClientRect();
    const horizontalSpan = tooltipRect.width > 0 ? { left: tooltipRect.left, right: tooltipRect.right } : null;
    const trigger = tooltip.id
      ? document.querySelector(`.pixel-world-hotspot[aria-describedby="${tooltip.id}"]`)
      : null;
    const triggerRect = visibleRect(trigger);
    const preferredTop = triggerRect ? triggerRect.top : tooltipRect.top;
    const feedObstacle = feed?.open ? visibleRect(feed) : visibleRect(summary);
    const explorationObstacle = exploration?.open ? visibleRect(exploration) : null;
    const extraObstacles = [cinematicEntry, secondaryNav, focusHud, focusReceipt, radar, explorationObstacle]
      .map((item) => (item && "top" in item ? item : visibleRect(item)))
      .filter(Boolean);
    const band = hotspotTooltipSafeBand(feedObstacle, visibleRect(command), window.innerHeight, preferredTop, extraObstacles, horizontalSpan);
    tooltip.style.top = `${band.top}px`;
    tooltip.style.bottom = "auto";
    tooltip.style.setProperty("--hotspot-tooltip-max-height", `${band.maxHeight}px`);
  };
  update();
  const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
  for (const node of [summary, feed, command, cinematicEntry, secondaryNav, focusHud, focusReceipt, radar, exploration]) {
    if (node) observer?.observe(node);
  }
  window.addEventListener("resize", update);
  feed?.addEventListener("toggle", update);
  exploration?.addEventListener("toggle", update);
  return () => {
    observer?.disconnect();
    window.removeEventListener("resize", update);
    feed?.removeEventListener("toggle", update);
    exploration?.removeEventListener("toggle", update);
  };
}
