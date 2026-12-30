import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import { describePixelWorldStageFallback } from "./pixel_world_host_diagnostics.jsx";
import {
  renderPixelWorldHost,
  sampleSnapshot,
  testHarness,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";
import {
  MobileJumpRail,
  focusViewerPanel,
  installViewerRouteController,
} from "./viewer_navigation.jsx";

describe("PixelWorld stage loading and software-safe degradation UX", () => {
  afterEach(() => {
    delete document.documentElement.dataset.viewerActiveRoute;
  });

  it("separates loading, scope-sync, degraded command-mode, and context-lost tones cleanly", () => {
    const loading = describePixelWorldStageFallback({
      locale: "zh",
      rendererStatus: "booting",
      rendererFatal: null,
      rendererNeedsReload: false,
      rendererReloadLabel: "重新加载页面恢复图形",
      resourceStage: "descriptor",
    });
    expect(loading).toMatchObject({
      tone: "loading",
      badge: "世界画面初始化",
      resourceCopy: "正在查找世界画面资源…",
      derivingCopy: "世界桥接层正在生成画面显示状态。",
    });

    const syncing = describePixelWorldStageFallback({
      locale: "zh",
      rendererStatus: "unavailable",
      rendererFatal: { code: "pixel_world_scope_changed", message: "scope changed" },
      rendererNeedsReload: false,
      rendererReloadLabel: "重新加载页面恢复图形",
      resourceStage: "ready",
    });
    expect(syncing).toMatchObject({
      tone: "syncing",
      badge: "范围同步中",
      title: "正在重新确认可见范围；旧内容已清除。",
      retryLabel: "重试画面渲染",
    });

    const degraded = describePixelWorldStageFallback({
      locale: "en",
      rendererStatus: "unavailable",
      rendererFatal: { code: "pixel_world_webgl2_unavailable", message: "webgl2 unavailable" },
      rendererNeedsReload: false,
      rendererReloadLabel: "Reload page to restore graphics",
      resourceStage: "ready",
    });
    expect(degraded).toMatchObject({
      tone: "degraded",
      badge: "Command Mode",
      title: "Graphics unavailable in this browser",
      targetsLabel: "Open Targets →",
      retryLabel: "Retry Renderer",
    });
    expect(`${degraded.badge} ${degraded.title} ${degraded.detail}`).not.toMatch(
      /pixel_world_|CONTEXT_LOST_WEBGL|fatal/i,
    );

    const contextLost = describePixelWorldStageFallback({
      locale: "en",
      rendererStatus: "unavailable",
      rendererFatal: { code: "pixel_world_context_lost", message: "context lost" },
      rendererNeedsReload: true,
      rendererReloadLabel: "Reload page to restore graphics",
      resourceStage: "ready",
    });
    expect(contextLost).toMatchObject({
      tone: "context-lost",
      badge: "Reload Needed",
      retryLabel: "Reload page to restore graphics",
    });
  });

  it("renders degraded command-mode fallback with one retry button, an Open Targets link, and isolated transport connection status", async () => {
    useTestRustRenderState();
    testHarness.canvasContextSpy.mockReturnValue(null);

    try {
      const { core, container } = await renderPixelWorldHost(
        sampleSnapshot(),
        "?test_api=1&connect=0&locale=en",
      );
      core.state.connectionStatus = "connected";

      await waitFor(() => {
        expect(screen.getByText("Graphics unavailable in this browser")).toBeInTheDocument();
      });

      const fallback = container.querySelector('[data-viewer-overlay="renderer-unavailable"]');
      expect(fallback).toHaveAttribute("data-renderer-state", "unavailable");
      expect(fallback).toHaveAttribute("data-renderer-tone", "degraded");
      expect(fallback?.querySelectorAll("button")).toHaveLength(1);

      const openTargetsLink = screen.getByTestId("pixel-world-degraded-open-targets");
      expect(openTargetsLink.tagName).toBe("A");
      expect(openTargetsLink).toHaveAttribute("href", "#viewer-targets-panel");
      expect(openTargetsLink).toHaveTextContent("Open Targets →");

      // Local WebGL2 fallback must record lastError for diagnostics without marking transport connectionStatus="error"
      // or polluting target sync progress with raw pixel_world_host internal strings.
      expect(core.state.lastError).toContain("pixel_world_host:");
      expect(core.state.connectionStatus).toBe("connected");
      expect(core.buildTargetSyncProgress().lastError).toBeNull();
    } finally {
      testHarness.canvasContextSpy.mockReturnValue({});
    }
  });

  it("syncs documentElement.dataset.viewerActiveRoute across World, Targets, and Command routes", () => {
    window.history.replaceState({}, "", "/viewer.html#viewer-stage-panel");
    const cleanupRoutes = installViewerRouteController();
    const view = render(() => (
      <div>
        <MobileJumpRail locale={() => "zh"} tr={(_l, zh) => zh} />
        <section id="viewer-stage-panel" tabIndex="-1" />
        <section id="viewer-targets-panel" tabIndex="-1" />
        <section id="viewer-details-panel" tabIndex="-1" />
      </div>
    ));

    try {
      expect(document.documentElement.dataset.viewerActiveRoute).toBe("stage");
      fireEvent.click(screen.getByRole("link", { name: "目标" }));
      expect(document.documentElement.dataset.viewerActiveRoute).toBe("targets");
      focusViewerPanel("viewer-details-panel");
      expect(document.documentElement.dataset.viewerActiveRoute).toBe("command");
      fireEvent.keyDown(window, { key: "Escape" });
      expect(document.documentElement.dataset.viewerActiveRoute).toBe("stage");
    } finally {
      view.unmount();
      cleanupRoutes();
    }
  });
});
