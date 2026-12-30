import { tr } from "./viewer_i18n.js";
import { Show, createSignal, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { installHotspotTooltipPlacement } from "./pixel_world_tooltip_placement.js";
import { moveFocusFromHotspotTooltip } from "./pixel_world_hotspot_focus.js";
import { PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX, pixelWorldHotspotIntersectsStage } from "./pixel_world_hotspot_projection.js";

function formatHotspotAxisDistance(cmValue) {
  const num = Number(cmValue);
  if (!Number.isFinite(num)) return null;
  const meters = num / 100;
  if (Math.abs(meters) >= 1000) {
    return `${(meters / 1000).toFixed(1).replace(/\.0$/, "")} km`;
  }
  return `${Math.round(meters)} m`;
}

export function formatHotspotSpatialCoordinates(pos) {
  if (!pos || typeof pos !== "object") return "";
  const xDist = formatHotspotAxisDistance(pos.x_cm ?? pos.xCm);
  const yDist = formatHotspotAxisDistance(pos.y_cm ?? pos.yCm);
  return xDist && yDist ? `${xDist}, ${yDist}` : "";
}

export function pixelWorldHotspotKindLabel(locale, kind) {
  const normalizedKind = String(kind || "info").trim().toLowerCase();
  if (normalizedKind === "blocker") return tr(locale, "阻塞", "Blocker");
  if (normalizedKind === "goal") return tr(locale, "目标", "Goal");
  return tr(locale, "信息", "Info");
}

export function pixelWorldHotspotAccessibleLabel(locale, hotspot) {
  const kindLabel = pixelWorldHotspotKindLabel(locale, hotspot?.kind);
  const label = String(hotspot?.label || hotspot?.id || "").trim();
  return tr(
    locale,
    `${kindLabel}热点：${label}；只读说明。`,
    `${kindLabel} hotspot: ${label}; read-only explanation.`,
  );
}

export function pixelWorldHotspotTooltipId(hotspot) {
  const raw = String(hotspot?.id || hotspot?.kind || "hotspot").trim();
  const slug = raw
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "") || "hotspot";
  if (/^[a-z0-9_-]+$/.test(raw)) {
    return `pixel-world-hotspot-tooltip-${slug}`;
  }
  let hash = 2166136261;
  for (let i = 0; i < raw.length; i += 1) {
    hash ^= raw.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return `pixel-world-hotspot-tooltip-${slug}-${(hash >>> 0).toString(36)}`;
}

export function createHotspotFocusRestoration() {
  let trigger;
  return {
    remember: (element) => { trigger = element; },
    restore: () => {
      if (trigger) trigger.dataset.dismissedHover = "true";
      queueMicrotask(() => {
        if (!trigger || !document.contains(trigger)) return;
        trigger.dataset.restoringFocus = "true";
        trigger.focus();
        delete trigger.dataset.restoringFocus;
      });
    },
  };
}

function resolveHotspotLayerKey(hotspot) {
  return String(hotspot?.kind || "").trim().toLowerCase() === "blocker" ? "blocker" : "goal";
}

export function PixelWorldHotspot(props) {
  let buttonRef;
  const [localExplanationOpen, setLocalExplanationOpen] = createSignal(false);
  const [stageSize, setStageSize] = createSignal({ width: 960, height: 540 });
  const [eventLegendFilter, setEventLegendFilter] = createSignal(null);
  onMount(() => {
    const stage = buttonRef.parentElement;
    const update = () => {
      const rect = stage.getBoundingClientRect();
      if (rect.width && rect.height) setStageSize(rect);
    };
    update();
    const onLegendFilter = (ev) => {
      const raw = typeof ev?.detail?.layer === "string" ? ev.detail.layer.trim() : "";
      setEventLegendFilter(!raw || raw === "all" ? null : raw);
    };
    if (typeof window !== "undefined") {
      window.addEventListener("oasis7:pixel-world-legend-filter", onLegendFilter);
    }
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
    observer?.observe(stage);
    onCleanup(() => {
      observer?.disconnect();
      if (typeof window !== "undefined") {
        window.removeEventListener("oasis7:pixel-world-legend-filter", onLegendFilter);
      }
    });
  });
  const glyphOffset = (axis, dimension) => {
    const size = stageSize()[dimension];
    const point = parseFloat(props.style?.[axis] || "50") * size / 100;
    return point - Math.max(22, Math.min(size - 22, point));
  };
  const hotspot = () => props.hotspot;
  const effectiveLegendFilter = () => {
    const explicit = typeof props.activeLegendFilter === "function" ? props.activeLegendFilter() : props.activeLegendFilter;
    const candidate = explicit !== undefined ? explicit : eventLegendFilter();
    return candidate && candidate !== "all" ? candidate : null;
  };
  const filteredOut = () => {
    const active = effectiveLegendFilter();
    return Boolean(active && active !== resolveHotspotLayerKey(hotspot()));
  };
  const visible = () => !filteredOut() && pixelWorldHotspotIntersectsStage(
    props.style,
    stageSize(),
    Math.max(PIXEL_WORLD_HOTSPOT_TOUCH_TARGET_PX, Number(props.glyphSize) || 20),
  );
  const selection = () => ({ kind: "hotspot", id: hotspot().id });
  const inspect = () => {
    delete buttonRef.dataset.dismissedHover;
    setLocalExplanationOpen(true);
    props.onHotspotTrigger?.(buttonRef);
    props.onHotspotInspect?.(selection());
    props.onHover?.(selection());
  };
  const hasOpenExplanation = () => {
    const localOpen = localExplanationOpen();
    const tooltipInDom = typeof document !== "undefined" && Boolean(document.getElementById(pixelWorldHotspotTooltipId(hotspot())));
    if (props.explanationOpen !== undefined) {
      return Boolean(props.explanationOpen || tooltipInDom);
    }
    return Boolean(tooltipInDom || (localOpen && !buttonRef?.dataset?.dismissedHover));
  };
  return (
    <button
      type="button"
      class="pixel-world-hotspot"
      data-hotspot-kind={hotspot().kind}
      data-hotspot-hit-target="44"
      data-renderer-target={props.rendererProjection ? "true" : undefined}
      disabled={!visible()}
      tabIndex={visible() ? 0 : -1}
      aria-hidden={!visible()}
      ref={buttonRef}
      style={{
        ...props.style,
        display: visible() ? undefined : "none",
        "pointer-events": visible() ? undefined : "none",
        "--hotspot-projected-x": props.style?.left,
        "--hotspot-projected-y": props.style?.top,
        left: props.rendererProjection ? props.style?.left : `clamp(22px, ${props.style?.left || "50%"}, calc(100% - 22px))`,
        top: props.rendererProjection ? props.style?.top : `clamp(22px, ${props.style?.top || "50%"}, calc(100% - 22px))`,
      }}
      title={`${pixelWorldHotspotKindLabel(props.locale, hotspot().kind)}: ${hotspot().label}`}
      aria-label={pixelWorldHotspotAccessibleLabel(props.locale, hotspot())}
      aria-describedby={hasOpenExplanation() ? pixelWorldHotspotTooltipId(hotspot()) : undefined}
      onFocus={() => {
        if (buttonRef.dataset.restoringFocus) return;
        inspect();
      }}
      onBlur={() => {
        setLocalExplanationOpen(false);
        props.onHover?.(null);
      }}
      onMouseEnter={() => {
        if (buttonRef.dataset.dismissedHover) return;
        setLocalExplanationOpen(true);
        props.onHotspotTrigger?.(buttonRef);
        props.onHover?.(selection());
      }}
      onMouseMove={() => {
        if (buttonRef.dataset.dismissedHover) return;
        setLocalExplanationOpen(true);
        props.onHotspotHoverIntent?.();
        props.onHotspotTrigger?.(buttonRef);
        props.onHover?.(selection());
      }}
      onMouseLeave={(event) => {
        if (event.relatedTarget?.closest?.("[data-hotspot-tooltip]")?.id === pixelWorldHotspotTooltipId(hotspot())) return;
        delete buttonRef.dataset.dismissedHover;
        setLocalExplanationOpen(false);
        props.onHover?.(null);
      }}
      onKeyDown={(event) => {
        if (event.key === "Tab" && !event.shiftKey) {
          const close = document.getElementById(pixelWorldHotspotTooltipId(hotspot()))?.querySelector("button");
          if (close) {
            event.preventDefault();
            close.focus();
          }
        }
        if (event.key === "Escape" && hasOpenExplanation()) {
          setLocalExplanationOpen(false);
          buttonRef.dataset.dismissedHover = "true";
          event.preventDefault();
          event.stopPropagation();
          props.onHotspotClear?.();
          props.onHover?.(null);
          props.onHotspotRestoreFocus?.();
        }
      }}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        inspect();
      }}
    >
      <span
        class="pixel-world-hotspot__glyph"
        aria-hidden="true"
        style={{
          width: `${Number(props.glyphSize) || 20}px`,
          height: `${Number(props.glyphSize) || 20}px`,
          transform: `translate(${glyphOffset("left", "width")}px, ${glyphOffset("top", "height")}px)`,
          "pointer-events": "none",
        }}
      >
        {hotspot().kind === "blocker" ? "!" : hotspot().kind === "goal" ? "G" : "i"}
      </span>
    </button>
  );
}

export function PixelWorldHotspotTooltip(props) {
  let tooltipRef;
  onMount(() => onCleanup(installHotspotTooltipPlacement(tooltipRef)));
  const hotspot = () => props.hotspot;
  const normalizedKind = () => {
    const raw = String(hotspot()?.kind || "info").trim().toLowerCase();
    return raw === "blocker" || raw === "goal" ? raw : "info";
  };
  const glyph = () => (normalizedKind() === "blocker" ? "!" : normalizedKind() === "goal" ? "◆" : "i");
  const spatialCoords = () => formatHotspotSpatialCoordinates(hotspot()?.pos);
  const subHint = () => {
    if (normalizedKind() === "blocker") {
      return tr(props.locale, "只读阻塞热点 · 请结合下方下一步或指挥面板排障", "Read-only blocker telemetry · resolve via Next Move or Command");
    }
    if (normalizedKind() === "goal") {
      return tr(props.locale, "只读目标锚点 · 代表当前阶段推进方向", "Read-only objective anchor · marks active stage target");
    }
    return tr(props.locale, "只读世界热点说明", "Read-only world hotspot telemetry");
  };

  return (
    <Portal>
      <div
        id={pixelWorldHotspotTooltipId(hotspot())}
        class={`pixel-world-canvas__hotspot-tooltip pixel-world-canvas__hotspot-tooltip--${normalizedKind()}`}
        data-hotspot-tooltip
        data-hotspot-tooltip-kind={normalizedKind()}
        ref={tooltipRef}
        onMouseLeave={(event) => {
          if (event.relatedTarget?.closest?.(".pixel-world-hotspot")?.getAttribute("aria-describedby") === pixelWorldHotspotTooltipId(hotspot())) return;
          props.onHoverLeave?.();
        }}
        role="status"
      >
        <span class="pixel-world-canvas__hotspot-tooltip-icon" aria-hidden="true">{glyph()}</span>
        <div class="pixel-world-canvas__hotspot-tooltip-content">
          <div class="pixel-world-canvas__hotspot-tooltip-meta">
            <span class="pixel-world-canvas__hotspot-tooltip-badge">
              {tr(props.locale, `${pixelWorldHotspotKindLabel(props.locale, hotspot().kind)}热点`, `${pixelWorldHotspotKindLabel(props.locale, hotspot().kind)} Hotspot`)}
            </span>
            <Show when={spatialCoords()}>
              <span class="pixel-world-canvas__hotspot-tooltip-coords" data-testid="hotspot-tooltip-coords">
                {spatialCoords()}
              </span>
            </Show>
          </div>
          <span class="pixel-world-canvas__hotspot-tooltip-title" data-hotspot-tooltip-body>
            {`${pixelWorldHotspotKindLabel(props.locale, hotspot().kind)}: ${hotspot().label}`}
          </span>
          <span class="pixel-world-canvas__hotspot-tooltip-hint">{subHint()}</span>
        </div>
        <button
          type="button"
          class="pixel-world-canvas__hotspot-tooltip-close"
          aria-label={tr(props.locale, "关闭热点说明", "Close hotspot explanation")}
          onKeyDown={(event) => {
            if (event.key === "Tab" && moveFocusFromHotspotTooltip(tooltipRef, event.shiftKey)) event.preventDefault();
            if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              props.onClose?.();
            }
          }}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            props.onClose?.();
          }}
        >
          ×
        </button>
      </div>
    </Portal>
  );
}
