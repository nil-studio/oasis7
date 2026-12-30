const HOTSPOT_POINTER_PROBE_GLOBAL = "__OASIS7_PIXEL_WORLD_HOTSPOT_POINTER_PROBE__";

export function canvasClientPoint(canvas, hotspot) {
  const rect = canvas.getBoundingClientRect();
  const logicalW = Number(canvas?.dataset?.logicalWidth) || Number(canvas?.width) || 0;
  const logicalH = Number(canvas?.dataset?.logicalHeight) || Number(canvas?.height) || 0;
  const scaleX = logicalW > 0 && rect.width > 0 ? rect.width / logicalW : 1;
  const scaleY = logicalH > 0 && rect.height > 0 ? rect.height / logicalH : 1;
  return {
    clientX: rect.left + Number(hotspot.canvas_x) * scaleX,
    clientY: rect.top + Number(hotspot.canvas_y) * scaleY,
  };
}

function nextFrame() {
  return new Promise((resolve) => requestAnimationFrame(() => resolve()));
}

export function installPixelWorldHotspotPointerProbe({
  fixtureName,
  getCanvas,
  getRendererStatus,
  getHotspotHitTargets,
  getLocationHitTargets = () => [],
  getHoverSelection,
  getHoveredHotspot,
}) {
  if (typeof window === "undefined" || !["hotspot_tooltip", "recent_event_glyphs", "routes_and_events"].includes(fixtureName)) {
    return () => {};
  }

  const receiptBase = () => ({
    fixtureName,
    rendererStatus: getRendererStatus(),
    hoverSelection: getHoverSelection(),
  });
  const targetHotspot = (id = "blocker-highlight") => getHotspotHitTargets().find((entry) => entry.id === id) || null;

  window[HOTSPOT_POINTER_PROBE_GLOBAL] = {
    targets() {
      return getHotspotHitTargets();
    },
    locationTargets() {
      return getLocationHitTargets();
    },
    async hover(id = "blocker-highlight") {
      const canvas = getCanvas();
      const hotspot = targetHotspot(id);
      if (!canvas || !hotspot || getRendererStatus() !== "ready") {
        return { ...receiptBase(), dispatched: false, eventType: "pointermove", visible: false, reason: "canvas_hotspot_or_renderer_unavailable" };
      }
      const point = canvasClientPoint(canvas, hotspot);
      const dispatchMove = (clientX, clientY) => canvas.dispatchEvent(new PointerEvent("pointermove", {
        bubbles: true, clientX, clientY, pointerId: 2853,
      }));
      dispatchMove(point.clientX, point.clientY);
      await nextFrame();
      for (let frame = 0; frame < 8 && getHoveredHotspot()?.id !== hotspot.id; frame += 1) {
        dispatchMove(point.clientX, point.clientY);
        await nextFrame();
      }
      const visibleHotspot = getHoveredHotspot();
      return {
        ...receiptBase(),
        dispatched: true,
        eventType: "pointermove",
        hotspot: { id: hotspot.id, label: hotspot.label },
        point,
        visible: visibleHotspot?.id === hotspot.id,
        tooltipLabel: visibleHotspot?.label || null,
      };
    },
    async leave() {
      const canvas = getCanvas();
      if (!canvas) {
        return { ...receiptBase(), dispatched: false, eventType: "pointerleave", cleared: false, reason: "canvas_unavailable" };
      }
      canvas.dispatchEvent(new PointerEvent("pointerleave", { bubbles: true, pointerId: 2853 }));
      await nextFrame();
      return {
        ...receiptBase(),
        dispatched: true,
        eventType: "pointerleave",
        cleared: !getHoveredHotspot(),
      };
    },
  };
  return () => delete window[HOTSPOT_POINTER_PROBE_GLOBAL];
}

export { HOTSPOT_POINTER_PROBE_GLOBAL };
