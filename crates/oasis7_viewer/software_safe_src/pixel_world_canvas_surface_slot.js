const PIXEL_WORLD_RUNTIME_CANVAS_ID = "pixel-world-embedded-runtime-canvas";
const RETAINED_SLOT_KEY = "__OASIS7_RETAINED_PIXEL_WORLD_WEBGL_CANVAS__";
const BOUND_SINGLETON_KEY = "__OASIS7_BOUND_PIXEL_WORLD_WEBGL_SINGLETON__";

function slotHost() {
  return typeof window !== "undefined" && window ? window : globalThis;
}

function readRetainedWebglCanvas() {
  return slotHost()[RETAINED_SLOT_KEY] || null;
}

function writeRetainedWebglCanvas(canvas) {
  slotHost()[RETAINED_SLOT_KEY] = canvas || null;
}

function readBoundSingletonWebglCanvas() {
  return slotHost()[BOUND_SINGLETON_KEY] || null;
}

function writeBoundSingletonWebglCanvas(canvas) {
  slotHost()[BOUND_SINGLETON_KEY] = canvas || null;
}

function isWebglBackendCanvas(canvas, explicitBackend = null) {
  if (!canvas || canvas.tagName !== "CANVAS") {
    return false;
  }
  const backend = explicitBackend || canvas.getAttribute?.("data-renderer-backend");
  return backend === "webgl2"
    || (backend !== "canvas2d" && canvas.getAttribute?.("alt") === "Pixel World Embedded Runtime");
}

function bindPersistentSlotContextLossSentinel(canvas) {
  if (!canvas || canvas.__oasis7SlotContextLostBound || typeof canvas.addEventListener !== "function") {
    return;
  }
  canvas.__oasis7SlotContextLostBound = true;
  canvas.addEventListener("webglcontextlost", (event) => {
    event?.preventDefault?.();
    invalidateBoundPixelWorldWebglCanvas(canvas);
  });
}

function isRetainedWebglContextLost(canvas) {
  if (!canvas || canvas.__oasis7ContextLost) {
    return true;
  }
  if (!isWebglBackendCanvas(canvas)) {
    return false;
  }
  try {
    const gl = canvas.getContext?.("webgl2");
    if (gl && typeof gl.isContextLost === "function" && gl.isContextLost()) {
      invalidateBoundPixelWorldWebglCanvas(canvas);
      return true;
    }
  } catch {
    return false;
  }
  return false;
}

export function recordBoundPixelWorldWebglSingleton(canvas, explicitBackend = null) {
  if (!isWebglBackendCanvas(canvas, explicitBackend)) {
    return;
  }
  if (!readBoundSingletonWebglCanvas()) {
    writeBoundSingletonWebglCanvas(canvas);
  }
}

export function rememberBoundPixelWorldWebglCanvas(canvas, explicitBackend = null) {
  if (!isWebglBackendCanvas(canvas, explicitBackend) || canvas.__oasis7ContextLost) {
    return;
  }
  bindPersistentSlotContextLossSentinel(canvas);
  if (isRetainedWebglContextLost(canvas)) {
    return;
  }
  recordBoundPixelWorldWebglSingleton(canvas, explicitBackend);
  writeRetainedWebglCanvas(canvas);
}

export function invalidateBoundPixelWorldWebglCanvas(canvas) {
  if (canvas) {
    canvas.__oasis7ContextLost = true;
    recordBoundPixelWorldWebglSingleton(canvas);
  }
  const retained = readRetainedWebglCanvas();
  if (!canvas || retained === canvas) {
    writeRetainedWebglCanvas(null);
  }
}

export function hasOtherBoundPixelWorldWebglCanvas(canvas) {
  const singleton = readBoundSingletonWebglCanvas() || readRetainedWebglCanvas();
  return Boolean(
    singleton
    && canvas
    && singleton !== canvas,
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
    || isRetainedWebglContextLost(retained)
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
  writeBoundSingletonWebglCanvas(null);
}
