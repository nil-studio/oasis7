import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createPixelWorldBevyBridge } from "./pixel_world_bevy_bridge.js";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";
import {
  HEAVY_UI_TEST_TIMEOUT_MS,
  cleanupMountedHost,
  renderPixelWorldHost,
  runtimeMock,
  sampleSnapshot,
  useTestRustRenderState,
} from "./pixel_world_host_test_support.jsx";

describe("Round 6 canvas camera controls, Cinematic command drawer, and SafeAlternativePanel localization", () => {
  afterEach(() => {
    cleanup();
    cleanupMountedHost();
  });

  it("zooms in, zooms out, and resets the world canvas camera from the on-canvas toolbar", async () => {
    useTestRustRenderState();
    await renderPixelWorldHost(sampleSnapshot(), "?test_api=1&connect=0&locale=zh", "zh");

    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-camera-controls")).toBeInTheDocument();
    });

    const toolbar = screen.getByTestId("pixel-world-camera-controls");
    const zoomInBtn = screen.getByTestId("pixel-world-camera-zoom-in");
    const zoomOutBtn = screen.getByTestId("pixel-world-camera-zoom-out");
    const resetBtn = screen.getByTestId("pixel-world-camera-reset");
    const readout = screen.getByTestId("pixel-world-camera-zoom-readout");

    expect(readout).toHaveTextContent("100%");
    expect(toolbar).toHaveAttribute("data-camera-modified", "false");

    fireEvent.click(zoomInBtn);
    await waitFor(() => {
      expect(readout).toHaveTextContent("112%");
    });
    expect(toolbar).toHaveAttribute("data-camera-modified", "true");

    fireEvent.click(zoomInBtn);
    await waitFor(() => {
      expect(readout).toHaveTextContent("125%");
    });

    fireEvent.click(zoomOutBtn);
    await waitFor(() => {
      expect(readout).toHaveTextContent("112%");
    });

    fireEvent.click(resetBtn);
    await waitFor(() => {
      expect(readout).toHaveTextContent("100%");
    });
    expect(toolbar).toHaveAttribute("data-camera-modified", "false");
  }, HEAVY_UI_TEST_TIMEOUT_MS);

  it("resets both zoom and pan in createPixelWorldBevyBridge", () => {
    const events = [];
    const bridge = createPixelWorldBevyBridge({
      onEvent: (ev) => {
        if (ev?.type === "camera_state_changed") events.push(ev.camera);
      },
    });
    const canvas = document.createElement("canvas");
    document.body.appendChild(canvas);
    canvas.width = 960;
    canvas.height = 540;
    vi.spyOn(canvas, "getContext").mockReturnValue({
      clearRect: vi.fn(),
      fillRect: vi.fn(),
      strokeRect: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      stroke: vi.fn(),
    });
    bridge.mount(canvas, { world_bounds: { width_cm: 1000, depth_cm: 1000 }, locations: [], agents: [] });
    bridge.zoomIn();
    expect(events.at(-1)).toMatchObject({ zoom: 1.12, pan_x_px: 0, pan_y_px: 0 });
    canvas.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1, clientX: 200, clientY: 200, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 1, clientX: 150, clientY: 230, bubbles: true }));
    canvas.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1, clientX: 150, clientY: 230, bubbles: true }));
    expect(events.at(-1)).toMatchObject({ zoom: 1.12, pan_x_px: -50, pan_y_px: 30 });
    bridge.resetCamera();
    expect(events.at(-1)).toMatchObject({ zoom: 1, pan_x_px: 0, pan_y_px: 0 });
    bridge.unmount();
  });

  it("toggles Cinematic drawers, auto-closes More controls, and supports tactical quick prompts", async () => {
    useTestRustRenderState();
    const { core } = await renderPixelWorldHost(sampleSnapshot(), "?test_api=1&connect=0&locale=zh", "zh");
    core.applySelection({ kind: "agent", id: "agent-0" });
    core.requestRender();

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "电影视图" })).toBeEnabled();
    });
    fireEvent.click(screen.getByRole("button", { name: "电影视图" }));

    const host = document.querySelector(".pixel-world-host");
    await waitFor(() => {
      expect(host).toHaveAttribute("data-world-focus", "true");
    });

    const moreControls = document.querySelector(".pixel-world-focus-more-controls");
    moreControls.setAttribute("open", "");
    expect(moreControls).toHaveAttribute("open");

    // First Escape closes More controls without exiting Cinematic View
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(moreControls).not.toHaveAttribute("open");
    expect(host).toHaveAttribute("data-world-focus", "true");

    // Clicking an item inside More controls also auto-closes the disclosure
    moreControls.setAttribute("open", "");
    const statusBtn = screen.getByRole("button", { name: "世界状态" });
    expect(statusBtn).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(statusBtn);
    expect(moreControls).not.toHaveAttribute("open");

    const diagnosticsDrawer = document.querySelector("#viewer-focus-diagnostics-drawer");
    expect(diagnosticsDrawer).toHaveProperty("open", true);
    expect(statusBtn).toHaveAttribute("aria-expanded", "true");

    // Explicit Close button on diagnostics drawer closes it cleanly
    fireEvent.click(within(diagnosticsDrawer).getByTestId("focus-diagnostics-drawer-close"));
    expect(diagnosticsDrawer).toHaveProperty("open", false);
    expect(statusBtn).toHaveAttribute("aria-expanded", "false");

    // Top HUD Command & Target button toggles open and closed, and quick prompts populate/clear draft
    const commandBtn = screen.getByRole("button", { name: "命令与目标" });
    expect(commandBtn).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(commandBtn);

    const commandDrawer = document.querySelector("#viewer-focus-command-drawer");
    expect(commandDrawer).toHaveProperty("open", true);
    expect(commandBtn).toHaveAttribute("aria-expanded", "true");
    expect(commandDrawer).not.toHaveTextContent("boundPlayer=");
    expect(commandDrawer).not.toHaveTextContent("Safe movement alternatives /");
    expect(commandDrawer).toHaveTextContent("安全移动替代");

    const promptChip = within(commandDrawer).getByTestId("focus-chat-quick-prompt-0");
    fireEvent.click(promptChip);

    const textarea = commandDrawer.querySelector("#agent-chat-message");
    expect(textarea.value).toContain("请汇报当前执行进度");

    const clearBtn = within(commandDrawer).getByTestId("focus-chat-clear-draft");
    fireEvent.click(clearBtn);
    expect(textarea.value).toBe("");

    // Clicking top HUD Command & Target button while open toggles the drawer closed
    fireEvent.click(commandBtn);
    expect(commandDrawer).toHaveProperty("open", false);
    expect(commandBtn).toHaveAttribute("aria-expanded", "false");
  }, HEAVY_UI_TEST_TIMEOUT_MS);

  it("renders SafeAlternativePanel in pure Simplified Chinese when locale=zh without bilingual slash strings", () => {
    const record = {
      request_id: "req-zh",
      state: "awaiting_confirmation",
      original: { goal: "补给北极微仓", waypoints: [{ x_cm: 10, y_cm: 20, z_cm: 0 }], arrival_tick: 25 },
      candidates: [
        {
          candidate_id: "cand-1",
          goal: "直达北极微仓",
          to: { x_cm: 10, y_cm: 20, z_cm: 0 },
          scope: { agent_id: "agent-0", from: { x_cm: 0, y_cm: 0, z_cm: 0 }, to: { x_cm: 10, y_cm: 20, z_cm: 0 }, maximum_effects: 1 },
          cost_upper_bound: 2,
          risk: "position_change",
          consequences: "消耗 2 单位移动预算",
          retractability: "执行前可撤回",
          recommendation: "终点一致",
          required_authority: "current_agent_owner",
        },
      ],
    };
    render(() => (
      <SafeAlternativePanel
        locale="zh"
        core={{
          state: { safeAlternative: { record, status: record.state }, logicalTime: 1 },
          safeAlternative: { command: vi.fn(), recover: vi.fn() },
        }}
      />
    ));

    expect(screen.getByText("安全移动替代")).toBeInTheDocument();
    expect(screen.getByText("比较替代方案")).toBeInTheDocument();
    expect(screen.getByText("确认此候选方案")).toBeEnabled();
    expect(screen.getByText("执行已确认方案")).toBeDisabled();
    expect(screen.getByText(/单次直达移动/)).toBeInTheDocument();
    expect(screen.getByText(/当前行动体所有者/)).toBeInTheDocument();
    expect(document.body.textContent).not.toMatch(/Safe movement alternatives|Original goal|Compare alternatives/);
  });

  it("routes camera reset through query-aware spatial.overview() when world_view is enabled", async () => {
    useTestRustRenderState();
    const deriveSpy = (runtimeMock.deriveRenderState = vi.fn(runtimeMock.deriveRenderState));
    let requestSpy;
    await renderPixelWorldHost(
      sampleSnapshot(),
      "?test_api=1&connect=0&locale=zh",
      "zh",
      {
        setupCore(loadedCore) {
          loadedCore.state.viewerProtocol.capabilities = ["world_view", "world_view_pins_v1"];
          requestSpy = vi.spyOn(loadedCore, "requestWorldView").mockImplementation(async (query) => ({
            world_id: loadedCore.state.worldId || "W",
            scope_id: "S",
            source_cut: "cut-1",
            request_generation: query.request_generation || "gen-1",
            entities: [
              {
                kind: "agent",
                entity_id: "agent-0",
                label: "Agent 0",
                position: { x_cm: "100", y_cm: "200", z_cm: "0" },
                render_record: { id: "agent-0" },
                provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut-1" },
              },
            ],
            relations: [],
            completeness: "complete",
          }));
        },
      },
    );

    await waitFor(() => {
      expect(screen.getByTestId("pixel-world-camera-reset")).toBeInTheDocument();
    });

    const bounds = { min_x_cm: "0", max_x_cm: "100", min_y_cm: "0", max_y_cm: "200" };
    runtimeMock.onEvent({ type: "camera_state_changed", camera: { zoom: 2, pan_x_px: 20, pan_y_px: -10, viewport_bounds: bounds } });
    await waitFor(() => expect(requestSpy).toHaveBeenCalledWith(expect.objectContaining({ bounds })));
    requestSpy.mockClear();
    deriveSpy.mockClear();

    fireEvent.click(screen.getByTestId("pixel-world-camera-reset"));

    await waitFor(() => {
      expect(requestSpy).toHaveBeenCalled();
    });
    expect(requestSpy.mock.calls[0][0].bounds).toBeUndefined();
    await waitFor(() => {
      expect(
        deriveSpy.mock.calls.some(([input]) => input?.navigation?.mode === "overview" && input?.navigation?.overview_query?.version === 1),
      ).toBe(true);
    });
  }, HEAVY_UI_TEST_TIMEOUT_MS);
});
