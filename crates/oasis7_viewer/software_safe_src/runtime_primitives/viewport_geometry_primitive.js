// @ts-check
export function hasPositiveViewportBox(box, minPx = 1) {
  const width = Number(box?.width);
  const height = Number(box?.height);
  const floor = Number.isFinite(minPx) && minPx > 0 ? minPx : Number.EPSILON;
  return Number.isFinite(width) && Number.isFinite(height) && width >= floor && height >= floor;
}

export function normalizeFiniteViewportBox(box, fallback = { width: 0, height: 0 }) {
  const width = Number(box?.width);
  const height = Number(box?.height);
  if (Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0) {
    return { width, height, collapsed: false };
  }
  const fallbackWidth = Number(fallback?.width);
  const fallbackHeight = Number(fallback?.height);
  return {
    width: Number.isFinite(fallbackWidth) && fallbackWidth > 0 ? fallbackWidth : 0,
    height: Number.isFinite(fallbackHeight) && fallbackHeight > 0 ? fallbackHeight : 0,
    collapsed: true,
  };
}

export function normalizeFiniteCameraTelemetry(cameraState) {
  const rawZoom = Number(cameraState?.zoom);
  const hasZoom = cameraState?.zoom !== null && cameraState?.zoom !== undefined && cameraState?.zoom !== "" && Number.isFinite(rawZoom);
  const rawPanX = Number(cameraState?.pan_x_px ?? cameraState?.panX);
  const rawPanY = Number(cameraState?.pan_y_px ?? cameraState?.panY);
  const hasPanX = (cameraState?.pan_x_px !== null && cameraState?.pan_x_px !== undefined && cameraState?.pan_x_px !== ""
    || cameraState?.panX !== null && cameraState?.panX !== undefined && cameraState?.panX !== "") && Number.isFinite(rawPanX);
  const hasPanY = (cameraState?.pan_y_px !== null && cameraState?.pan_y_px !== undefined && cameraState?.pan_y_px !== ""
    || cameraState?.panY !== null && cameraState?.panY !== undefined && cameraState?.panY !== "") && Number.isFinite(rawPanY);
  return {
    zoom: hasZoom ? rawZoom : null,
    panXPx: hasPanX && hasPanY ? rawPanX : null,
    panYPx: hasPanX && hasPanY ? rawPanY : null,
    effectiveZoom: Math.max(0.5, hasZoom && rawZoom > 0 ? rawZoom : 1),
    effectivePanXPx: hasPanX ? rawPanX : 0,
    effectivePanYPx: hasPanY ? rawPanY : 0,
  };
}
