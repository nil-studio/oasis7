const PIXEL_WORLD_RUNTIME_CANVAS_ID = "pixel-world-embedded-runtime-canvas";
const RETAINED_SLOT_KEY = "__OASIS7_RETAINED_PIXEL_WORLD_WEBGL_CANVAS__";

function slotHost() {
  return typeof window !== "undefined" && window ? window : globalThis;
}

function readRetainedWebglCanvas() {
  return slotHost()[RETAINED_SLOT_KEY] || null;
}

function writeRetainedWebglCanvas(canvas) {
  slotHost()[RETAINED_SLOT_KEY] = canvas || null;
}

export function rememberBoundPixelWorldWebglCanvas(canvas, explicitBackend = null) {
  if (!canvas || canvas.tagName !== "CANVAS" || canvas.__oasis7ContextLost) {
    return;
  }
  const backend = explicitBackend || canvas.getAttribute?.("data-renderer-backend");
  const isBoundWebgl = backend === "webgl2"
    || (backend !== "canvas2d" && canvas.getAttribute?.("alt") === "Pixel World Embedded Runtime");
  if (!isBoundWebgl) {
    return;
  }
  writeRetainedWebglCanvas(canvas);
}

export function invalidateBoundPixelWorldWebglCanvas(canvas) {
  if (canvas) {
    canvas.__oasis7ContextLost = true;
  }
  const retained = readRetainedWebglCanvas();
  if (!canvas || retained === canvas) {
    writeRetainedWebglCanvas(null);
  }
}

export function hasOtherBoundPixelWorldWebglCanvas(canvas) {
  const retained = readRetainedWebglCanvas();
  return Boolean(
    retained
    && !retained.__oasis7ContextLost
    && canvas
    && retained !== canvas,
  );
}

function syncAdoptedCanvasAttributes(source, target, onKeyDown) {
  for (const attr of ["id", "class", "tabindex", "role", "aria-keyshortcuts", "aria-label", "aria-describedby"]) {
    const value = source.getAttribute?.(attr);
    if (value !== null && value !== undefined) {
      target.setAttribute(attr, value);
    }
  }
  if (typeof onKeyDown === "function") {
    target.onkeydown = onKeyDown;
  }
}

export function adoptRetainedPixelWorldCanvas(placeholderCanvas, onKeyDown) {
  if (placeholderCanvas && typeof onKeyDown === "function") {
    placeholderCanvas.onkeydown = onKeyDown;
  }
  const retained = readRetainedWebglCanvas();
  if (
    !placeholderCanvas
    || !retained
    || retained.__oasis7ContextLost
    || retained === placeholderCanvas
    || retained.isConnected
    || !placeholderCanvas.parentNode
  ) {
    return placeholderCanvas;
  }
  syncAdoptedCanvasAttributes(placeholderCanvas, retained, onKeyDown);
  placeholderCanvas.replaceWith(retained);
  return retained;
}

export function observePixelWorldStageCanvasSlot(container, getActiveCanvas, { onReplace, onDetach } = {}) {
  if (!container || typeof MutationObserver === "undefined") {
    return () => {};
  }
  const observer = new MutationObserver(() => {
    if (!container.isConnected) {
      return;
    }
    const active = getActiveCanvas?.() || null;
    const candidate = container.querySelector(`canvas#${PIXEL_WORLD_RUNTIME_CANVAS_ID}`);
    if (candidate && candidate !== active) {
      onReplace?.(candidate);
      return;
    }
    if (!candidate && active && !active.isConnected) {
      onDetach?.(active);
    }
  });
  observer.observe(container, { childList: true });
  return () => observer.disconnect();
}

export function __resetRetainedPixelWorldCanvasForTest() {
  writeRetainedWebglCanvas(null);
}
