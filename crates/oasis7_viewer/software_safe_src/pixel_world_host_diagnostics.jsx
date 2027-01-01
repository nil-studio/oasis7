import { tr } from "./viewer_i18n.js";
import { normalizeFiniteCameraTelemetry } from "./runtime_primitives/viewport_geometry_primitive.js";
import { localizeRendererFatalMessage } from "./viewer_auth_notice_i18n.js";
import { createSignal, onCleanup, Show } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { arrayField } from "./pixel_world_visual_clarity.jsx";

const RENDERER_STATUS_ZH = {
  ready: "运行就绪",
  loading: "加载中",
  booting: "初始化中",
  unavailable: "不可用",
};

const RENDERER_STATUS_EN = {
  ready: "Ready",
  loading: "Loading",
  booting: "Booting",
  unavailable: "Unavailable",
};

const RUNTIME_SOURCE_ZH = {
  wasm_bindgen_runtime: "WASM 实时桥接",
  surface_unavailable: "图形表面不可用",
  detached: "未挂载",
  deferred: "按路由推迟",
  stub_runtime: "占位运行时",
};

const RUNTIME_SOURCE_EN = {
  wasm_bindgen_runtime: "WASM live bridge",
  surface_unavailable: "Surface unavailable",
  detached: "Detached",
  deferred: "Deferred by route",
  stub_runtime: "Stub runtime",
};

const RENDERER_BACKEND_ZH = {
  webgl2: "WebGL2",
  canvas2d: "Canvas2D（2D 回退）",
};

const RENDERER_BACKEND_EN = {
  webgl2: "WebGL2",
  canvas2d: "Canvas2D (2D fallback)",
};

export function describePixelWorldStageFallback({
  locale,
  rendererStatus,
  rendererFatal,
  rendererNeedsReload,
  rendererReloadLabel,
  resourceStage,
}) {
  const stageCopyMap = {
    descriptor: tr(locale, "正在查找世界画面资源…", "Finding world graphics…"),
    download: tr(locale, "正在下载世界画面资源…", "Downloading world graphics…"),
    verify: tr(locale, "正在核对画面资源完整性…", "Verifying world graphics…"),
    compile: tr(locale, "正在准备世界画面…", "Preparing world graphics…"),
    prepare: tr(locale, "正在准备世界画面…", "Preparing world graphics…"),
    ready: tr(locale, "正在连接世界画面…", "Attaching world graphics…"),
  };
  if (rendererStatus !== "unavailable") {
    return {
      tone: "loading",
      badge: tr(locale, "世界画面初始化", "Initializing World Stage"),
      resourceCopy: stageCopyMap[resourceStage] || tr(locale, "正在准备世界画面…", "Preparing world graphics…"),
      derivingCopy: tr(locale, "世界桥接层正在生成画面显示状态。", "Rust bridge is deriving the world display state."),
    };
  }
  if (rendererFatal?.code === "pixel_world_scope_changed") {
    return {
      tone: "syncing",
      badge: tr(locale, "范围同步中", "Syncing Scope"),
      title: tr(locale, "正在重新确认可见范围；旧内容已清除。", "Reconfirming visible scope; previous content cleared."),
      detail: tr(locale, "等待最新获准快照完成后自动恢复画面。", "World stage resumes automatically once the authorized snapshot arrives."),
      retryLabel: tr(locale, "重试画面渲染", "Retry Renderer"),
    };
  }
  if (rendererFatal?.code === "pixel_world_scope_snapshot_failed") {
    return {
      tone: "degraded",
      badge: tr(locale, "范围同步失败", "Scope Sync Failed"),
      title: tr(locale, "未能获取最新授权范围快照", "Could not load the authorized scope snapshot"),
      detail: tr(
        locale,
        "自动重试仍未完成范围确认，请点击重试重新请求范围快照；「目标」与「指令」面板仍可正常使用。",
        "Automatic retries did not complete scope confirmation. Retry to request the authorized snapshot again.",
      ),
      targetsLabel: tr(locale, "选择目标 →", "Open Targets →"),
      retryLabel: tr(locale, "重试画面渲染", "Retry Renderer"),
    };
  }
  if (rendererNeedsReload) {
    return {
      tone: "context-lost",
      badge: tr(locale, "图形需重载", "Reload Needed"),
      title: tr(locale, "图形上下文已丢失，需要重新加载页面恢复图形。", "The graphics context was lost. Reload the page to restore graphics."),
      detail: null,
      retryLabel: rendererReloadLabel,
    };
  }
  if (rendererFatal?.code === "pixel_world_renderer_deferred") {
    return {
      tone: "degraded",
      badge: tr(locale, "按需加载画面", "Graphics Deferred"),
      title: tr(locale, "世界画面已按路由推迟加载", "World graphics deferred by route"),
      detail: tr(
        locale,
        "当前入口按路由参数暂未挂载世界画布；点击重试即可立即加载画面，「目标」与「指令」面板仍可正常使用。",
        "World canvas mounting was deferred by the current route; click Retry Renderer to load graphics now, or continue via Targets and Command.",
      ),
      targetsLabel: tr(locale, "选择目标 →", "Open Targets →"),
      retryLabel: tr(locale, "重试画面渲染", "Retry Renderer"),
    };
  }
  if (rendererFatal?.code === "pixel_world_first_frame_timeout") {
    return {
      tone: "degraded",
      badge: tr(locale, "首帧等待超时", "First Frame Timeout"),
      title: tr(locale, "世界画布首帧未按时呈现", "World canvas did not present its first frame in time"),
      detail: tr(
        locale,
        "当前画布尚未完成首帧绘制，请点击重试恢复世界画面；「目标」与「指令」面板仍可正常使用。",
        "The active canvas has not completed its first frame yet. Retry to restore the world stage, or continue via Targets and Command.",
      ),
      targetsLabel: tr(locale, "选择目标 →", "Open Targets →"),
      retryLabel: tr(locale, "重试画面渲染", "Retry Renderer"),
    };
  }
  if (
    rendererFatal?.code === "pixel_world_renderer_canvas_detached"
    || rendererFatal?.code === "pixel_world_renderer_mount_missing_canvas"
  ) {
    return {
      tone: "degraded",
      badge: tr(locale, "画布需重连", "Reattach Needed"),
      title: tr(locale, "世界画布挂载已失效", "World canvas mount became detached"),
      detail: tr(
        locale,
        "当前可见画布节点已脱离或被替换，请点击重试重新绑定并恢复绘制。",
        "The active canvas node was detached or replaced. Retry to rebind and restore drawing.",
      ),
      targetsLabel: tr(locale, "选择目标 →", "Open Targets →"),
      retryLabel: tr(locale, "重试画面渲染", "Retry Renderer"),
    };
  }
  return {
    tone: "degraded",
    badge: tr(locale, "文字指挥模式", "Command Mode"),
    title: tr(locale, "此浏览器中的图形不可用", "Graphics unavailable in this browser"),
    detail: tr(
      locale,
      "世界画布已自动切换为轻量模式；「目标」与「指令」面板仍可正常查看快照与指挥行动体。",
      "World canvas switched to lightweight mode; Targets and Command panels remain fully usable.",
    ),
    targetsLabel: tr(locale, "选择目标 →", "Open Targets →"),
    retryLabel: tr(locale, "重试画面渲染", "Retry Renderer"),
  };
}

export function PixelWorldHostDiagnostics(props) {
  const locale = () => props.locale();
  const isZh = () => core.isLocaleZh(locale());
  const renderState = () => props.renderState();
  const visualState = () => props.visualState();
  const rendererStatus = () => props.rendererStatus();
  const runtimeSource = () => props.runtimeSource();
  const rendererBackend = () => props.rendererBackend?.() || null;
  const cameraState = () => props.cameraState();
  const hoverSelection = () => props.hoverSelection();
  const rendererFatal = () => props.rendererFatal();
  const rendererNeedsReload = () => props.rendererNeedsReload();
  const focusMode = () => props.focusMode();
  const maximized = () => props.maximized();
  const derivedCount = (agents) => (agents || []).filter((agent) => agent.position_source === "location_derived").length;
  const [confirmFatal, setConfirmFatal] = createSignal(false);
  const [dtoCopyState, setDtoCopyState] = createSignal("idle");
  let armFatalBtnRef = null;
  let cancelFatalBtnRef = null;
  let copyResetTimer = null;
  onCleanup(() => {
    if (copyResetTimer) clearTimeout(copyResetTimer);
  });

  const copyRenderDto = async () => {
    const payload = JSON.stringify(renderState(), null, 2) || "";
    let copied = false;
    try {
      if (globalThis.navigator?.clipboard?.writeText) {
        await globalThis.navigator.clipboard.writeText(payload);
        copied = true;
      }
    } catch {
      copied = false;
    }
    if (!copied && typeof document !== "undefined") {
      try {
        const ta = document.createElement("textarea");
        ta.value = payload;
        ta.setAttribute("readonly", "");
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        copied = Boolean(document.execCommand?.("copy"));
        document.body.removeChild(ta);
      } catch {
        copied = false;
      }
    }
    if (copyResetTimer) clearTimeout(copyResetTimer);
    if (copied) {
      setDtoCopyState("copied");
      copyResetTimer = setTimeout(() => setDtoCopyState("idle"), 2000);
    } else {
      setDtoCopyState("failed");
      copyResetTimer = setTimeout(() => setDtoCopyState("idle"), 4000);
    }
  };

  return (
    <>
      <Show when={!focusMode() || !maximized()}>
        <details class="diagnostic pixel-world-render-diagnostics" data-renderer-state={rendererStatus()} data-renderer-backend={rendererBackend() || undefined}>
          <summary>{tr(locale(), "画面渲染诊断", "Renderer Diagnostics")}</summary>
          <div class="pixel-world-host__toolbar badge-row">
            <span class="badge badge--accent">{isZh() ? `地点 ${visualState().locations.length}` : `Locations ${visualState().locations.length}`}</span>
            <span class="badge badge--accent">{isZh() ? `矿脉 ${visualState().fragmentTerrain.length}` : `Veins ${visualState().fragmentTerrain.length}`}</span>
            <span class="badge badge--accent">{isZh() ? `行动体 ${visualState().agents.length}` : `Agents ${visualState().agents.length}`}</span>
            <Show when={renderState()?.world_tick !== null && renderState()?.world_tick !== undefined}>
              <span class="badge badge--accent" data-world-tick={String(renderState()?.world_tick)}>
                {isZh() ? `世界 Tick ${renderState()?.world_tick}` : `Tick ${renderState()?.world_tick}`}
              </span>
            </Show>
            <span class="badge">{isZh() ? `路线 ${visualState().links.length}` : `Routes ${visualState().links.length}`}</span>
            <span class="badge">{isZh() ? `热点 ${arrayField(renderState(), "visual_hotspots", "visualHotspots").length}` : `Hotspots ${arrayField(renderState(), "visual_hotspots", "visualHotspots").length}`}</span>
            <span class="badge">{isZh() ? `派生定位 ${derivedCount(visualState().agents)}` : `Derived positions: ${derivedCount(visualState().agents)}`}</span>
            <span class="badge">{visualState().worldBounds ? tr(locale(), "世界边界：已就绪", "World bounds: Ready") : tr(locale(), "世界边界：缺失", "World bounds: Missing")}</span>
            <span class="badge">{isZh() ? `渲染状态：${RENDERER_STATUS_ZH[rendererStatus()] || rendererStatus()}` : `Renderer: ${RENDERER_STATUS_EN[rendererStatus()] || rendererStatus()}`}</span>
            <span class="badge">{isZh() ? `图形引擎：${RUNTIME_SOURCE_ZH[runtimeSource()] || runtimeSource()}` : `Runtime: ${RUNTIME_SOURCE_EN[runtimeSource()] || runtimeSource()}`}</span>
            <Show when={rendererBackend()}>
              {(backend) => <span class="badge" data-testid="pixel-world-diagnostics-backend">{isZh() ? `渲染后端：${RENDERER_BACKEND_ZH[backend()] || backend()}` : `Backend: ${RENDERER_BACKEND_EN[backend()] || backend()}`}</span>}
            </Show>
            <Show when={normalizeFiniteCameraTelemetry(cameraState()).zoom !== null}>
              <span class="badge">{isZh() ? `缩放 ${Math.round(normalizeFiniteCameraTelemetry(cameraState()).zoom * 100)}%` : `Zoom ${Math.round(normalizeFiniteCameraTelemetry(cameraState()).zoom * 100)}%`}</span>
            </Show>
            <Show when={normalizeFiniteCameraTelemetry(cameraState()).panXPx !== null}>
              <span class="badge">{isZh() ? `平移 ${normalizeFiniteCameraTelemetry(cameraState()).panXPx}, ${normalizeFiniteCameraTelemetry(cameraState()).panYPx}` : `Pan ${normalizeFiniteCameraTelemetry(cameraState()).panXPx}, ${normalizeFiniteCameraTelemetry(cameraState()).panYPx}`}</span>
            </Show>
            <Show when={hoverSelection()}><span class="badge">{isZh() ? `悬停 ${hoverSelection().kind}/${hoverSelection().id}` : `Hover ${hoverSelection().kind}/${hoverSelection().id}`}</span></Show>
            <button type="button" onClick={props.requestReadyMode}>
              {rendererNeedsReload() ? props.rendererReloadLabel() : tr(locale(), "重新挂载嵌入式 Renderer", "Reattach Embedded Renderer")}
            </button>
            <Show
              when={confirmFatal()}
              fallback={(
                <button
                  ref={(el) => { armFatalBtnRef = el; }}
                  type="button"
                  data-testid="pixel-world-arm-simulate-fatal"
                  onClick={() => {
                    setConfirmFatal(true);
                    queueMicrotask(() => cancelFatalBtnRef?.focus?.());
                  }}
                >
                  {tr(locale(), "模拟 Renderer Fatal", "Simulate Renderer Fatal")}
                </button>
              )}
            >
              <button
                type="button"
                data-testid="pixel-world-confirm-simulate-fatal"
                onClick={() => {
                  setConfirmFatal(false);
                  props.simulateFatal?.();
                }}
              >
                {tr(locale(), "确认触发渲染故障", "Confirm Simulate Fatal")}
              </button>
              <button
                ref={(el) => { cancelFatalBtnRef = el; }}
                type="button"
                data-testid="pixel-world-cancel-simulate-fatal"
                onClick={() => {
                  setConfirmFatal(false);
                  queueMicrotask(() => armFatalBtnRef?.focus?.());
                }}
              >
                {tr(locale(), "取消", "Cancel")}
              </button>
            </Show>
            <div class="feedback-detail">
              {tr(locale(), "当前世界舞台只依赖 wasm/Rust bridge、嵌入式 canvas、轻量拖拽缩放和事件回传。", "The world stage depends only on the wasm/Rust bridge, embedded canvas, light pan-zoom interaction, and event callbacks.")}
            </div>
            <Show when={rendererStatus() === "unavailable" && rendererFatal()}>
              <div class="feedback-detail" data-renderer-fatal>{localizeRendererFatalMessage(rendererFatal(), locale())}</div>
            </Show>
          </div>
        </details>
      </Show>
      <Show when={focusMode() && renderState()}>
        <details
          id="viewer-focus-diagnostics-drawer"
          class="pixel-world-focus-drawer pixel-world-focus-drawer--diagnostics"
          open={props.diagnosticsDrawerOpen()}
          onToggle={(event) => {
            const open = event.currentTarget.open;
            if (open === Boolean(props.diagnosticsDrawerOpen())) return;
            if (open) props.focusController.noteDiagnosticsDrawerSummaryOpen(event.currentTarget);
            else props.focusController.closeDiagnosticsDrawer({ returnFocus: true });
          }}
        >
          <summary class="pixel-world-focus-drawer__summary">
            <span>{tr(locale(), "世界与舞台状态", "World & Stage Status")}</span>
          </summary>
          <div class="pixel-world-focus-drawer__close-rail">
            <button
              type="button"
              class="pixel-world-focus-drawer__close"
              data-testid="focus-diagnostics-drawer-close"
              aria-label={tr(locale(), "收起电影视图诊断抽屉", "Close diagnostics drawer")}
              onClick={() => props.focusController.closeDiagnosticsDrawer({ returnFocus: true })}
            >
              {tr(locale(), "收起", "Close")}
            </button>
          </div>
          <div class="pixel-world-focus-drawer__body">
            <div class="badge-row">
              <Show when={renderState().world_tick !== null && renderState().world_tick !== undefined}>
                <span class="badge badge--accent" data-world-tick={String(renderState().world_tick)}>
                  {isZh() ? `世界 Tick ${renderState().world_tick}` : `Tick ${renderState().world_tick}`}
                </span>
              </Show>
              <span class="badge badge--accent">{isZh() ? `站点 ${visualState().locations.length} · 行动体 ${visualState().agents.length} · 干线 ${visualState().links.length}` : `Locations ${visualState().locations.length} · Agents ${visualState().agents.length} · Routes ${visualState().links.length}`}</span>
              <span class={rendererStatus() === "ready" ? "badge badge--good" : "badge badge--warn"}>{isZh() ? `渲染状态：${RENDERER_STATUS_ZH[rendererStatus()] || rendererStatus()}` : `Renderer: ${RENDERER_STATUS_EN[rendererStatus()] || rendererStatus()}`}</span>
              <span class={rendererStatus() === "ready" && !rendererFatal() ? "badge sr-only" : "badge"}>{isZh() ? `图形引擎：${RUNTIME_SOURCE_ZH[runtimeSource()] || runtimeSource()}` : `Runtime: ${RUNTIME_SOURCE_EN[runtimeSource()] || runtimeSource()}`}</span>
              <Show when={rendererBackend()}>
                {(backend) => <span class="badge">{isZh() ? `渲染后端：${RENDERER_BACKEND_ZH[backend()] || backend()}` : `Backend: ${RENDERER_BACKEND_EN[backend()] || backend()}`}</span>}
              </Show>
              <span class={rendererStatus() === "ready" && !rendererFatal() ? "badge sr-only" : "badge"}>{isZh() ? `派生定位：${derivedCount(renderState().agents)}` : `Derived positions: ${derivedCount(renderState().agents)}`}</span>
              <Show when={rendererFatal()}><span class="badge badge--warn" data-testid="focus-diagnostics-fatal-badge">{localizeRendererFatalMessage(rendererFatal(), locale())}</span></Show>
            </div>
            <div class="toolbar toolbar--spaced">
              <button type="button" onClick={props.requestReadyMode}>
                {rendererNeedsReload() ? props.rendererReloadLabel() : tr(locale(), "重新挂载嵌入式 Renderer", "Reattach Embedded Renderer")}
              </button>
            </div>
          </div>
        </details>
      </Show>
      <details class="diagnostic" onToggle={(event) => props.setRenderDtoOpen(event.currentTarget.open)}>
        <summary>{tr(locale(), "展开 Render DTO", "Expand Render DTO")}</summary>
        <Show when={props.renderDtoOpen()}>
          <div class="stack flow-top">
            <div class="toolbar">
              <button
                type="button"
                data-testid="pixel-world-copy-render-dto"
                onClick={() => void copyRenderDto()}
              >
                {dtoCopyState() === "copied"
                  ? tr(locale(), "已复制 JSON", "Copied JSON")
                  : dtoCopyState() === "failed"
                    ? tr(locale(), "复制失败", "Copy failed")
                    : tr(locale(), "复制 JSON", "Copy JSON")}
              </button>
              <Show when={dtoCopyState() !== "idle"}>
                <span
                  role={dtoCopyState() === "failed" ? "alert" : "status"}
                  aria-live={dtoCopyState() === "failed" ? "assertive" : "polite"}
                  data-testid="pixel-world-copy-render-dto-status"
                >
                  {dtoCopyState() === "failed"
                    ? tr(locale(), "复制失败，请手动选择复制下方 JSON", "Copy failed; select JSON manually")
                    : tr(locale(), "已复制到剪贴板", "Copied to clipboard")}
                </span>
              </Show>
            </div>
            <pre class="json">{JSON.stringify(renderState(), null, 2)}</pre>
          </div>
        </Show>
      </details>
    </>
  );
}
