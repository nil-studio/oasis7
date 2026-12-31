import { createSignal } from "solid-js";
import { hasPositiveViewportBox, normalizeFiniteCameraTelemetry } from "./runtime_primitives/viewport_geometry_primitive.js";

const PIXEL_WORLD_CANVAS_WIDTH = 960;
const PIXEL_WORLD_CANVAS_HEIGHT = 540;
export const PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX = 44;

const [retainedLegendFilter, setRetainedLegendFilter] = createSignal(null);
let retainedLegendConsumerCount = 0;
let removeGlobalLegendListener = null;

export function normalizeLegendFilterLayer(rawLayer) {
  const trimmed = typeof rawLayer === "string" ? rawLayer.trim() : "";
  return !trimmed || trimmed === "all" ? null : trimmed;
}

export function syncRetainedLegendFilter(rawLayer) {
  const normalized = normalizeLegendFilterLayer(rawLayer);
  setRetainedLegendFilter((prev) => (prev === normalized ? prev : normalized));
  return normalized;
}

export function readRetainedLegendFilter() {
  return retainedLegendFilter();
}

export function retainLegendFilterConsumer() {
  retainedLegendConsumerCount += 1;
  if (!removeGlobalLegendListener && typeof window !== "undefined") {
    const onLegend = (ev) => {
      syncRetainedLegendFilter(ev?.detail?.layer);
    };
    window.addEventListener("oasis7:pixel-world-legend-filter", onLegend);
    removeGlobalLegendListener = () => {
      window.removeEventListener("oasis7:pixel-world-legend-filter", onLegend);
      removeGlobalLegendListener = null;
    };
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    retainedLegendConsumerCount = Math.max(0, retainedLegendConsumerCount - 1);
    if (retainedLegendConsumerCount === 0) {
      removeGlobalLegendListener?.();
      setRetainedLegendFilter(null);
    }
  };
}

const CAMERA_HOOK_SYMBOL = Symbol.for("oasis7.pixelWorldCameraHook");

export function observeCorePixelWorldCamera(stateObj, onCameraChange) {
  if (!stateObj || typeof stateObj !== "object" || typeof onCameraChange !== "function") {
    return () => {};
  }
  let hook = stateObj[CAMERA_HOOK_SYMBOL];
  if (!hook) {
    const listeners = new Set();
    let currentValue = stateObj.pixelWorldCamera ?? null;
    const desc = Object.getOwnPropertyDescriptor(stateObj, "pixelWorldCamera");
    if (!desc || desc.configurable !== false) {
      hook = { listeners, getCurrent: () => currentValue };
      Object.defineProperty(stateObj, CAMERA_HOOK_SYMBOL, {
        value: hook,
        enumerable: false,
        configurable: true,
      });
      Object.defineProperty(stateObj, "pixelWorldCamera", {
        enumerable: true,
        configurable: true,
        get() {
          return currentValue;
        },
        set(next) {
          currentValue = next ?? null;
          for (const listener of [...listeners]) {
            listener(currentValue);
          }
        },
      });
    }
  }
  if (!hook) {
    onCameraChange(stateObj.pixelWorldCamera ?? null);
    return () => {};
  }
  hook.listeners.add(onCameraChange);
  onCameraChange(hook.getCurrent());
  return () => {
    hook.listeners.delete(onCameraChange);
  };
}

export function pixelWorldHotspotIntersectsStage(
  style,
  stageSize,
  glyphSize = PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX,
) {
  const x = parseFloat(style?.left || "50") * stageSize.width / 100;
  const y = parseFloat(style?.top || "50") * stageSize.height / 100;
  const radius = glyphSize / 2;
  return x + radius > 0 && y + radius > 0
    && x - radius < stageSize.width && y - radius < stageSize.height;
}

function safeNumber(value, fallback = 0) {
  const number = Number(value);
  return Number.isFinite(number) ? number : fallback;
}

function clampRatio(value) {
  return Math.min(1, Math.max(0, safeNumber(value)));
}

export function toCanvasPoint(position, worldBounds, width, height, cameraState) {
  if (!position || !worldBounds) return null;
  const x = clampRatio(safeNumber(position.x_cm ?? position.xCm) / Math.max(1, safeNumber(worldBounds.width_cm ?? worldBounds.widthCm, 1)));
  const y = clampRatio(safeNumber(position.y_cm ?? position.yCm) / Math.max(1, safeNumber(worldBounds.depth_cm ?? worldBounds.depthCm, 1)));
  const camera = normalizeFiniteCameraTelemetry(cameraState);
  return {
    x: width / 2 + (20 + x * Math.max(1, width - 40) - width / 2) * camera.effectiveZoom + camera.effectivePanXPx,
    y: height / 2 + (20 + y * Math.max(1, height - 40) - height / 2) * camera.effectiveZoom + camera.effectivePanYPx,
  };
}

export function projectWorldEntityPoint(
  position,
  worldBounds,
  cameraState,
  stageSize = { width: PIXEL_WORLD_CANVAS_WIDTH, height: PIXEL_WORLD_CANVAS_HEIGHT },
  offsetPx = [0, 0],
) {
  const stageWidth = Number(stageSize?.width) > 0 ? Number(stageSize.width) : PIXEL_WORLD_CANVAS_WIDTH;
  const stageHeight = Number(stageSize?.height) > 0 ? Number(stageSize.height) : PIXEL_WORLD_CANVAS_HEIGHT;
  const point = toCanvasPoint(position, worldBounds, stageWidth, stageHeight, cameraState);
  if (!point) return null;
  const dx = Number(offsetPx?.[0]) || 0;
  const dy = Number(offsetPx?.[1]) || 0;
  const effectiveX = point.x + dx;
  const effectiveY = point.y + dy;
  const radius = PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX / 2;
  const visible = effectiveX + radius > 0 && effectiveY + radius > 0
    && effectiveX - radius < stageWidth && effectiveY - radius < stageHeight;
  return {
    x: effectiveX,
    y: effectiveY,
    anchorX: point.x,
    anchorY: point.y,
    visible,
    style: {
      left: `${(point.x / stageWidth) * 100}%`,
      top: `${(point.y / stageHeight) * 100}%`,
      transform: dx === 0 && dy === 0
        ? "translate(-50%, -50%)"
        : `translate(calc(-50% + ${dx}px), calc(-50% + ${dy}px))`,
    },
  };
}

export function pixelWorldHotspotGlyphSize(hotspot) {
  return Math.max(
    14,
    Math.min(32, safeNumber(hotspot?.size_hint_px ?? hotspot?.sizeHintPx, 16)),
  );
}

export function pixelWorldHotspotStyle(
  hotspot,
  worldBounds,
  index = 0,
  cameraState,
  stageSize = { width: PIXEL_WORLD_CANVAS_WIDTH, height: PIXEL_WORLD_CANVAS_HEIGHT },
) {
  const fallback = {
    left: `${20 + ((index % 4) * 16)}%`,
    top: `${22 + (Math.floor(index / 4) * 16)}%`,
  };
  const position = hotspot?.pos;
  const stageWidth = Number(stageSize?.width);
  const stageHeight = Number(stageSize?.height);
  if (!position || !worldBounds || !hasPositiveViewportBox(stageSize, Number.EPSILON)) {
    return {
      ...fallback,
      width: `${PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX}px`,
      height: `${PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX}px`,
      transform: "translate(-50%, -50%)",
    };
  }

  const point = toCanvasPoint(position, worldBounds, stageWidth, stageHeight, cameraState);

  return {
    left: `${(point.x / stageWidth) * 100}%`,
    top: `${(point.y / stageHeight) * 100}%`,
    width: `${PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX}px`,
    height: `${PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX}px`,
    transform: "translate(-50%, -50%)",
  };
}
