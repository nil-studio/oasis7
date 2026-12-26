const PIXEL_WORLD_RUNTIME_CANVAS_ID = "pixel-world-embedded-runtime-canvas";

let retainedWebglCanvas = null;

export function rememberBoundPixelWorldWebglCanvas(canvas) {
  if (!canvas || canvas.tagName !== "CANVAS" || canvas.__oasis7ContextLost) {
    return;
  }
  const backend = canvas.getAttribute?.("data-renderer-backend");
  const isBoundWebgl = backend === "webgl2"
    || (backend !== "canvas2d" && canvas.getAttribute?.("alt") === "Pixel World Embedded Runtime");
  if (!isBoundWebgl) {
    return;
  }
  retainedWebglCanvas = canvas;
}

export function invalidateBoundPixelWorldWebglCanvas(canvas) {
  if (canvas) {
    canvas.__oasis7ContextLost = true;
  }
  if (!canvas || retainedWebglCanvas === canvas) {
    retainedWebglCanvas = null;
  }
}

export function hasOtherBoundPixelWorldWebglCanvas(canvas) {
  return Boolean(
    retainedWebglCanvas
    && !retainedWebglCanvas.__oasis7ContextLost
    && canvas
    && retainedWebglCanvas !== canvas,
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
  if (
    !placeholderCanvas
    || !retainedWebglCanvas
    || retainedWebglCanvas.__oasis7ContextLost
    || retainedWebglCanvas === placeholderCanvas
    || retainedWebglCanvas.isConnected
    || !placeholderCanvas.parentNode
  ) {
    return placeholderCanvas;
  }
  syncAdoptedCanvasAttributes(placeholderCanvas, retainedWebglCanvas, onKeyDown);
  placeholderCanvas.replaceWith(retainedWebglCanvas);
  return retainedWebglCanvas;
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
  retainedWebglCanvas = null;
}
