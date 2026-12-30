function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

export const PIXEL_WORLD_DRAG_THRESHOLD_PX = 4;

export function isNonPrimaryMousePointer(event) {
  return Boolean(
    event
      && (event.pointerType === "mouse" || event.pointerType == null)
      && typeof event.button === "number"
      && event.button !== 0,
  );
}

export function buildPinchDragState(activePointers, cameraState) {
  const [p0, p1] = [...activePointers.values()];
  if (!p0 || !p1) return null;
  return {
    mode: "pinch",
    startMidX: (p0.clientX + p1.clientX) / 2,
    startMidY: (p0.clientY + p1.clientY) / 2,
    startDist: Math.max(8, Math.hypot(p1.clientX - p0.clientX, p1.clientY - p0.clientY)),
    startZoom: Number(cameraState?.zoom) || 1,
    startPanX: Number(cameraState?.pan_x_px) || 0,
    startPanY: Number(cameraState?.pan_y_px) || 0,
    moved: true,
  };
}

export function buildRemainingPointerDragState(activePointers, cameraState) {
  if (!activePointers || activePointers.size === 0) return null;
  if (activePointers.size >= 2) {
    return buildPinchDragState(activePointers, cameraState);
  }
  const [remId, remPt] = activePointers.entries().next().value;
  return {
    mode: "pan",
    pointerId: remId,
    startClientX: remPt.clientX,
    startClientY: remPt.clientY,
    startPanX: Number(cameraState?.pan_x_px) || 0,
    startPanY: Number(cameraState?.pan_y_px) || 0,
    moved: true,
  };
}

export function parsePanRatio(value, fallback = 0.5) {
  if (value === null || value === undefined || value === "" || typeof value === "boolean") {
    return fallback;
  }
  const parsed = Number(value);
  return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : fallback;
}

export function clampCameraPan(panX, panY, width, height, zoom = 1) {
  const w = Math.max(1, Number(width) || 960);
  const h = Math.max(1, Number(height) || 540);
  const z = Math.max(0.5, Number(zoom) || 1);
  const maxPanX = Math.max(w * 0.45, (Math.max(1, w - 40) * z) / 2 + w * 0.15);
  const maxPanY = Math.max(h * 0.45, (Math.max(1, h - 40) * z) / 2 + h * 0.15);
  return {
    pan_x_px: clamp(Number(panX) || 0, -maxPanX, maxPanX),
    pan_y_px: clamp(Number(panY) || 0, -maxPanY, maxPanY),
  };
}

export function computeWheelZoomFactor(event, zoomInStep = 1.12, zoomOutStep = 0.89) {
  if (!event || !Number.isFinite(event.deltaY) || event.deltaY === 0) {
    return null;
  }
  const modeScale = event.deltaMode === 1 ? 20 : event.deltaMode === 2 ? 120 : 1;
  const normDelta = clamp(event.deltaY * modeScale, -240, 240);
  if (event.ctrlKey) {
    return Math.exp(-normDelta * 0.008);
  }
  if (Math.abs(normDelta) >= 60) {
    return normDelta < 0 ? zoomInStep : zoomOutStep;
  }
  const base = normDelta < 0 ? zoomInStep : zoomOutStep;
  return Math.pow(base, Math.abs(normDelta) / 60);
}

export function computeCanvasViewportBounds(worldBounds, width, height, cameraState) {
  const bw = Math.round(Number(worldBounds?.width_cm ?? worldBounds?.widthCm) || 0);
  const bd = Math.round(Number(worldBounds?.depth_cm ?? worldBounds?.depthCm) || 0);
  if (!(bw > 0 && bd > 0)) {
    return null;
  }
  const w = Math.max(1, Number(width) || 960);
  const h = Math.max(1, Number(height) || 540);
  const spanX = Math.max(1, w - 40);
  const spanY = Math.max(1, h - 40);
  const z = Math.max(0.001, Number(cameraState?.zoom) || 1);
  const panX = Number(cameraState?.pan_x_px) || 0;
  const panY = Number(cameraState?.pan_y_px) || 0;
  const invRatioX = (cx) => clamp((w / 2 + (cx - panX - w / 2) / z - 20) / spanX, 0, 1);
  const invRatioY = (cy) => clamp((h / 2 + (cy - panY - h / 2) / z - 20) / spanY, 0, 1);
  const rx0 = invRatioX(0);
  const rx1 = invRatioX(w);
  const ry0 = invRatioY(0);
  const ry1 = invRatioY(h);
  return {
    min_x_cm: String(Math.round(Math.min(rx0, rx1) * bw)),
    max_x_cm: String(Math.round(Math.max(rx0, rx1) * bw)),
    min_y_cm: String(Math.round(Math.min(ry0, ry1) * bd)),
    max_y_cm: String(Math.round(Math.max(ry0, ry1) * bd)),
  };
}

export function mapLetterboxedSvgPoint(clientX, clientY, rect, viewWidth = 200, viewHeight = 106) {
  const rw = rect?.width > 0 ? rect.width : viewWidth;
  const rh = rect?.height > 0 ? rect.height : viewHeight;
  const left = Number(rect?.left) || 0;
  const top = Number(rect?.top) || 0;
  const scale = Math.min(rw / viewWidth, rh / viewHeight) || 1;
  const contentW = viewWidth * scale;
  const contentH = viewHeight * scale;
  const offsetX = (rw - contentW) / 2;
  const offsetY = (rh - contentH) / 2;
  return {
    svgX: ((clientX - left - offsetX) / contentW) * viewWidth,
    svgY: ((clientY - top - offsetY) / contentH) * viewHeight,
  };
}

export function isEditableKeyboardTarget(target) {
  if (!target || typeof target !== "object") return false;
  if (target.isContentEditable) return true;
  const tag = typeof target.tagName === "string" ? target.tagName.toUpperCase() : "";
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
}

export function resolveKeyboardPanDelta(event) {
  if (!event || isEditableKeyboardTarget(event.target)) return null;
  const step = event.shiftKey ? 140 : 48;
  switch (event.key) {
    case "ArrowRight":
    case "d":
    case "D":
      return { dx: -step, dy: 0 };
    case "ArrowLeft":
    case "a":
    case "A":
      return { dx: step, dy: 0 };
    case "ArrowDown":
    case "s":
    case "S":
      return { dx: 0, dy: -step };
    case "ArrowUp":
    case "w":
    case "W":
      return { dx: 0, dy: step };
    default:
      return null;
  }
}
