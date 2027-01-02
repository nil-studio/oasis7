import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { LocalGameGate } from "./viewer_local_gate.jsx";
import { DeviceControlPanel } from "./viewer_device_control_panel.jsx";
import { HostedLoginGate, ViewerEntryMenu } from "./viewer_hosted_login_gate.jsx";
import { PasskeyAccountSurface } from "./viewer_passkey_account_surface.jsx";
import { PixelWorldEntityInspector, PixelWorldRouteExplorer } from "./pixel_world_world_view_inspector.jsx";
import { createViewerLocalEntry } from "./viewer_local_entry.js";
import * as core from "./domain_models/viewer_state_selectors.js";

vi.mock("./viewer_local_entry.js", async (importOriginal) => ({
  ...(await importOriginal()),
  createViewerLocalEntry: vi.fn(),
}));

describe("Slice UX-31 (#11977): V49-V54 live-region anti-suppression, focus restoration, BCP-47 locale & route inspector", () => {
  const savedLocale = core.state.uiLocale;
  const savedHostedAccess = core.state.hostedAccess;
  const savedAuthAvailable = core.state.auth?.available;
  const savedAuthSource = core.state.auth?.source;
  const savedAuthError = core.state.auth?.error;

  beforeEach(() => {
    core.state.uiLocale = "zh-CN";
    core.state.hostedAccess = { deployment_mode: "hosted_public_join" };
    if (core.state.auth) {
      core.state.auth.available = false;
      core.state.auth.source = "";
      core.state.auth.error = "";
    }
    const caps = {
      api_version: 2,
      ok: true,
      csrf_token: "csrf-test",
      registration_enabled: true,
      passkey: { available: true },
      local_identity: {
        available: true,
        protocol_version: 1,
        algorithm: "Ed25519",
        origins: [location.origin],
        namespace: "demo",
        enrollment_enabled: true,
        first_bind_available: true,
        session_cookie_present: false,
        options_path: "/api/public/hosted-account/v2/local-identity/options",
        complete_path: "/api/public/hosted-account/v2/local-identity/complete",
      },
    };
    vi.stubGlobal("fetch", vi.fn(async () => ({
      ok: true,
      status: 200,
      json: async () => caps,
    })));
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    vi.clearAllMocks();
    core.state.uiLocale = savedLocale;
    core.state.hostedAccess = savedHostedAccess;
    if (core.state.auth) {
      core.state.auth.available = savedAuthAvailable;
      core.state.auth.source = savedAuthSource;
      core.state.auth.error = savedAuthError;
    }
  });

  it("V49 & V53: LocalGameGate honors BCP-47 zh-CN locale and keeps live region outside aria-busy while busy", async () => {
    let resolveInspect;
    let resolveEnroll;
    const run = vi.fn()
      .mockImplementationOnce(() => new Promise((resolve) => { resolveInspect = resolve; }))
      .mockImplementationOnce(() => new Promise((resolve) => { resolveEnroll = resolve; }));
    createViewerLocalEntry.mockImplementation(({ client }) => ({
      run: async (action) => { await client.capabilities(); return run(action); },
      close: vi.fn(),
    }));

    const { container } = render(() => (
      <LocalGameGate locale="zh-CN" requestAdmission={vi.fn(async () => ({ phase: "pending" }))} />
    ));

    const checkingStatus = await screen.findByRole("status");
    expect(checkingStatus).toHaveTextContent("正在核对本机身份");
    expect(checkingStatus.closest('[aria-busy="true"]')).toBeNull();
    expect(container.querySelector(".local-gate__body")?.hasAttribute("aria-busy")).toBe(false);

    await waitFor(() => expect(run).toHaveBeenCalledWith("inspect"));
    resolveInspect({ phase: "new_player" });
    const startBtn = await screen.findByRole("button", { name: "开始游戏" });
    expect(startBtn).not.toHaveAttribute("aria-busy");

    fireEvent.click(startBtn);
    await waitFor(() => {
      expect(startBtn).toHaveAttribute("aria-busy", "true");
      expect(run).toHaveBeenCalledWith("enroll");
    });
    expect(screen.getByRole("status").closest('[aria-busy="true"]')).toBeNull();

    resolveEnroll({ phase: "world_full" });
    const alertRegion = await screen.findByRole("alert");
    expect(alertRegion).toHaveTextContent("世界已满");
    expect(alertRegion.closest('[aria-busy="true"]')).toBeNull();
  });

  it("V52: LocalGameGate moves focus to cancel button on retired-reset arm and restores focus on cancel", async () => {
    createViewerLocalEntry.mockImplementation(({ client }) => ({
      run: async () => { await client.capabilities(); return { phase: "local_identity_retired" }; },
      close: vi.fn(),
    }));

    render(() => <LocalGameGate locale="zh-Hans" requestAdmission={vi.fn()} />);
    const armBtn = await screen.findByRole("button", { name: "原通行密钥已丢失或节点已重建？" });
    armBtn.focus();
    fireEvent.click(armBtn);

    const cancelBtn = await screen.findByRole("button", { name: "保留原登录提示" });
    await waitFor(() => expect(cancelBtn).toHaveFocus());

    fireEvent.click(cancelBtn);
    const restoredArmBtn = await screen.findByRole("button", { name: "原通行密钥已丢失或节点已重建？" });
    await waitFor(() => expect(restoredArmBtn).toHaveFocus());
  });

  it("V50 & V52: DeviceControlPanel keeps notice live region outside aria-busy, exposes map toggle aria-pressed, and restores preview trigger focus on cancel", async () => {
    let releaseStatus;
    const statusGate = new Promise((resolve) => { releaseStatus = resolve; });
    const showMap = vi.fn(async () => {});
    const hideMap = vi.fn();
    const run = vi.fn(async (cmd) => {
      if (cmd.kind === "status") {
        await statusGate;
        return {
          current: true,
          installed: true,
          agent: "agent-1",
          world: "world-1",
          pending: false,
          control: {
            logical_tick: "10",
            generation: "1",
            proof_until_tick: "30",
            current: { grant_id: "grant-7", task_id: "smelt", remaining_batches: 2 },
          },
        };
      }
      if (cmd.kind === "scope") return { task_id: "smelt", factories: ["foundry-1"] };
      if (cmd.kind === "preview") {
        return {
          kind: cmd.choice.kind,
          world: "world-1",
          genesis: "gen-1",
          request: {
            factory_id: cmd.choice.factory_id,
            change: cmd.choice.kind === "revoke" ? { revoke: { grant_id: cmd.choice.grant_id } } : undefined,
          },
          summary: cmd.choice.kind === "produce"
            ? { power: "6", duration: 2, consume: [{ kind: "iron_ore", amount: 2 }], produce: [{ kind: "iron_ingot", amount: 1 }] }
            : undefined,
        };
      }
      throw new Error(`unexpected cmd ${cmd.kind}`);
    });

    const { container } = render(() => (
      <DeviceControlPanel
        accountId="acct-1"
        t={(zh) => zh}
        open={async () => ({ close: vi.fn(), run, showMap, hideMap })}
      />
    ));

    const busyStatus = screen.getByRole("status");
    expect(busyStatus).toHaveTextContent("正在核对…");
    expect(busyStatus.closest('[aria-busy="true"]')).toBeNull();
    expect(container.querySelector("fieldset")).toHaveAttribute("aria-busy", "true");

    releaseStatus();
    const mapBtn = await screen.findByRole("button", { name: "在地图上查看机器人" });
    await waitFor(() => expect(mapBtn).toBeEnabled());
    expect(mapBtn).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(mapBtn);
    const backMapBtn = await screen.findByRole("button", { name: "返回生产面板" });
    expect(backMapBtn).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(backMapBtn);
    expect(await screen.findByRole("button", { name: "在地图上查看机器人" })).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(screen.getByRole("button", { name: "查看原任务和工厂" }));
    const quoteBtn = await screen.findByRole("button", { name: "核价 · 一批铁锭" });
    await waitFor(() => expect(quoteBtn).toBeEnabled());
    quoteBtn.focus();
    fireEvent.click(quoteBtn);

    const cancelQuoteBtn = await screen.findByRole("button", { name: "取消" });
    await waitFor(() => expect(cancelQuoteBtn).toHaveFocus());
    fireEvent.click(cancelQuoteBtn);
    const restoredQuoteBtn = await screen.findByRole("button", { name: "核价 · 一批铁锭" });
    await waitFor(() => expect(restoredQuoteBtn).toHaveFocus());

    const details = container.querySelector("details[data-revoke-details]");
    details.open = true;
    const revokeBtn = screen.getByRole("button", { name: "核对撤销" });
    revokeBtn.focus();
    fireEvent.click(revokeBtn);

    const cancelRevokeBtn = await screen.findByRole("button", { name: "取消" });
    await waitFor(() => expect(cancelRevokeBtn).toHaveFocus());
    fireEvent.click(cancelRevokeBtn);

    await waitFor(() => {
      expect(container.querySelector("details[data-revoke-details]")?.open).toBe(true);
      expect(screen.getByRole("button", { name: "核对撤销" })).toHaveFocus();
    });
  });

  it("V51: AccountDialog and PasskeyAccountSurface never wrap probing status or error alerts in aria-busy='true'", async () => {
    let resolveCaps;
    vi.stubGlobal("fetch", vi.fn(() => new Promise((resolve) => { resolveCaps = resolve; })));
    core.state.auth.source = "hosted_account_cookie";
    core.state.auth.error = "session_expired";

    const { container } = render(() => <HostedLoginGate admissionRequired />);
    const dialog = screen.getByRole("dialog");
    expect(dialog).not.toHaveAttribute("aria-busy");

    const probingStatus = screen.getByTestId("hosted-auth-probing-status");
    expect(probingStatus.closest('[aria-busy="true"]')).toBeNull();
    expect(container.querySelector('.hosted-passkey-account[aria-busy="true"]')).not.toBeNull();

    const gateNotice = screen.getByTestId("hosted-login-gate-notice");
    expect(gateNotice.closest('[aria-busy="true"]')).toBeNull();

    resolveCaps({ ok: false, status: 503, json: async () => ({ error_code: "unavailable" }) });
    const probeAlert = await screen.findByTestId("hosted-auth-probe-error");
    expect(probeAlert.closest('[aria-busy="true"]')).toBeNull();
  });

  it("V51: standalone PasskeyAccountSurface keeps aria-busy on .hosted-passkey-account sibling during probing", () => {
    vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})));
    const { container } = render(() => <PasskeyAccountSurface locale="zh-CN" />);
    expect(container.querySelector('[aria-busy="true"]')).toHaveClass("hosted-passkey-account");
    expect(screen.getByTestId("hosted-auth-probing-status").closest('[aria-busy="true"]')).toBeNull();
  });

  it("V53: ViewerEntryMenu disables active language button across BCP-47 zh-CN and en-US locales", () => {
    core.state.uiLocale = "zh-CN";
    const view = render(() => (
      <ViewerEntryMenu buildViewerEntryUrls={() => ({ softwareSafeUrl: "/viewer/" })} />
    ));
    expect(view.container.querySelector('[data-locale="zh"]')).toBeDisabled();
    expect(view.container.querySelector('[data-locale="en"]')).toBeEnabled();
    view.unmount();

    core.state.uiLocale = "en-US";
    const enView = render(() => (
      <ViewerEntryMenu buildViewerEntryUrls={() => ({ softwareSafeUrl: "/viewer/?lang=en" })} />
    ));
    expect(enView.container.querySelector('[data-locale="en"]')).toBeDisabled();
    expect(enView.container.querySelector('[data-locale="zh"]')).toBeEnabled();
  });

  it("V54: PixelWorldEntityInspector uses localized colons and PixelWorldRouteExplorer links disabled Locate reason via aria-describedby", () => {
    const worldView = {
      source_cut: "cut",
      entities: [
        {
          kind: "factory",
          entity_id: "fac-1",
          label: "一号冶炼厂",
          position: { x_cm: "1200", y_cm: "3400", z_cm: "0" },
          provenance: { geometry_source: "authoritative", freshness: "current", valid_at_source_cut: "cut" },
        },
        {
          kind: "agent",
          entity_id: "ag-untrusted",
          label: "远征机器人",
          position: { x_cm: "100", y_cm: "200", z_cm: "0" },
          provenance: { geometry_source: "unknown", freshness: "unknown", valid_at_source_cut: "cut" },
        },
      ],
      relations: [
        {
          relation_id: "rel-1",
          kind: "logistics_route",
          source_class: "runtime_projection",
          label: "矿石补给线",
          status: "active",
          freshness: "current",
          valid_at_source_cut: "cut",
          from: { kind: "factory", id: "fac-1" },
          to: { kind: "agent", id: "ag-untrusted" },
        },
      ],
    };

    const { container } = render(() => (
      <>
        <PixelWorldEntityInspector
          view={worldView}
          selection={{ kind: "factory", id: "fac-1" }}
          stale={false}
          text={(zh) => zh}
          geometryLabel={(v) => v}
          freshnessLabel={(v) => v}
        />
        <PixelWorldRouteExplorer
          view={worldView}
          stale={false}
          text={(zh) => zh}
          freshnessLabel={(v) => v}
        />
      </>
    ));

    const metricPos = screen.getByTestId("inspector-metric-position");
    expect(metricPos.textContent).toBe("世界位置：X 12 m · Y 34 m");
    expect(container.querySelector(".pixel-world-entity-inspection__raw")?.textContent).toBe("显示坐标：1200, 3400, 0 cm");

    fireEvent.click(screen.getByRole("button", { name: "矿石补给线" }));
    const trustedLocate = screen.getByRole("button", { name: "定位 一号冶炼厂" });
    const untrustedLocate = screen.getByRole("button", { name: "定位 远征机器人" });
    expect(trustedLocate).toBeEnabled();
    expect(trustedLocate).not.toHaveAttribute("aria-describedby");

    expect(untrustedLocate).toBeDisabled();
    const descId = untrustedLocate.getAttribute("aria-describedby");
    expect(descId).toBeTruthy();
    expect(document.getElementById(descId)?.textContent).toBe("无当前可信位置");
  });
});
