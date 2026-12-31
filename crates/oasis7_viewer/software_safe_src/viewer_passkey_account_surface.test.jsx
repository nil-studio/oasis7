import { afterEach, describe, expect, it, vi } from "vitest";
import { createSignal } from "solid-js";
import { cleanup, render, screen, waitFor } from "@solidjs/testing-library";
import { PasskeyAccountSurface } from "./viewer_passkey_account_surface.jsx";
import { accountErrorNotice } from "./viewer_passkey_account_module.js";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe("hosted account surface", () => {
  it("shows an unavailable Identity v2 service when capability discovery returns a 404 HTML page", async () => {
    const fetch = vi.fn(async () => ({
      ok: false,
      status: 404,
      json: async () => { throw new Error("HTML response"); },
    }));
    vi.stubGlobal("fetch", fetch);
    render(() => <PasskeyAccountSurface locale="en" />);
    expect(await screen.findByText("Identity v2 is unavailable (HTTP 404)")).toBeVisible();
    expect(fetch.mock.calls.map(([path]) => path)).toEqual(["/api/public/hosted-account/v2/capabilities"]);
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("reports a v2 service failure in the current Viewer locale", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => ({
      ok: false,
      status: 503,
      json: async () => ({ ok: false, error_code: "identity_store_unavailable" }),
    })));
    render(() => <PasskeyAccountSurface locale="zh-CN" />);
    expect(await screen.findByText("账号服务暂时不可用（Identity v2，HTTP 503）")).toBeVisible();
  });

  it("live-switches passkey, imported-key, and email recovery copy between English and Chinese without remounting", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url) => {
      if (String(url).endsWith("/capabilities")) {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            api_version: 2,
            ok: true,
            csrf_token: "csrf-live",
            registration_enabled: true,
            passkey: { available: true },
            native_key: { available: true, identity_service_id: "id-svc", environment_id: "prod" },
            email: { available: true },
            email_recovery: { available: true },
          }),
        };
      }
      return {
        ok: false,
        status: 401,
        json: async () => ({ api_version: 2, ok: false, error_code: "session_expired" }),
      };
    }));

    const [locale, setLocale] = createSignal("en");
    const { container } = render(() => <PasskeyAccountSurface gateLocale={locale()} locale={locale()} />);

    expect(await screen.findByRole("button", { name: "Sign in with email" })).toBeVisible();
    expect(screen.getByRole("button", { name: "Create account without email" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Sign in with passkey" })).toBeEnabled();
    const disclosure = container.querySelector("details");
    expect(disclosure?.querySelector("summary")?.textContent).toBe("Sign in with linked key");
    expect(screen.getByRole("button", { name: "Lost your passkey? Recover via linked email" })).toBeVisible();
    expect(container.textContent).not.toMatch(/[\u4e00-\u9fff]/);

    disclosure.open = true;
    const keyInputs = disclosure.querySelectorAll("input");
    keyInputs[0].value = "ab".repeat(32);
    keyInputs[1].value = "cd".repeat(32);

    setLocale("zh");
    expect(await screen.findByRole("button", { name: "免邮箱创建账号" })).toBeVisible();
    expect(screen.getByRole("button", { name: "使用通行密钥登录" })).toBeVisible();
    expect(container.querySelector("details")).toBe(disclosure);
    expect(disclosure.open).toBe(true);
    expect(disclosure.querySelector("summary")?.textContent).toBe("使用已绑定密钥登录");
    expect(keyInputs[0].value).toBe("ab".repeat(32));
    expect(keyInputs[1].value).toBe("cd".repeat(32));
    expect(keyInputs[0].placeholder).toBe("64 位十六进制");
    expect(screen.getByRole("button", { name: "使用邮箱登录" })).toBeVisible();

    setLocale("en");
    expect(await screen.findByRole("button", { name: "Create account without email" })).toBeVisible();
    expect(container.querySelector("details")).toBe(disclosure);
    expect(disclosure.open).toBe(true);
    expect(disclosure.querySelector("summary")?.textContent).toBe("Sign in with linked key");
    expect(keyInputs[0].value).toBe("ab".repeat(32));
    expect(keyInputs[1].value).toBe("cd".repeat(32));
    expect(keyInputs[0].placeholder).toBe("64 hex characters");
    expect(container.textContent).not.toMatch(/[\u4e00-\u9fff]/);
  });

  it("formats accountErrorNotice without raw client-side code brackets while preserving server HTTP and diagnostic details", () => {
    const serverNotice = accountErrorNotice(
      { code: "native_key_invalid", stage: "本地密钥导入", endpoint: "/native-key/complete", status: 400, diagnostic_id: "diag-1" },
      "账号请求",
      "en",
    );
    expect(serverNotice).toContain("Local key import:");
    expect(serverNotice).toContain("Enter 64-character hexadecimal values");
    expect(serverNotice).toContain("[native_key_invalid; HTTP 400; Diagnostic ID diag-1]");
    expect(serverNotice).not.toMatch(/[\u4e00-\u9fff]/);

    const localError = Object.assign(new Error("native_key_invalid"), { code: "native_key_invalid", stage: "本地密钥导入" });
    const localZh = accountErrorNotice(localError, "账号请求", "zh");
    const localEn = accountErrorNotice(localError, "账号请求", "en");
    expect(localZh).toContain("本地密钥导入：请输入各 64 位十六进制的 Ed25519 公钥和私钥种子。");
    expect(localZh).not.toContain("[native_key_invalid]");
    expect(localEn).toContain("Local key import: Enter 64-character hexadecimal values for both the Ed25519 public key and private key seed.");
    expect(localEn).not.toContain("[native_key_invalid]");
  });

  it("allows cancelling or timing out a hung WebAuthn passkey prompt without permanently locking the login dialog", async () => {
    const { createPasskeyAccountClient, mountPasskeyAccount } = await import("./viewer_passkey_account_module.js");
    const cancelCalls = [];
    const fetchMock = vi.fn(async (url) => {
      const path = String(url);
      if (path.endsWith("/capabilities")) {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            api_version: 2,
            ok: true,
            csrf_token: "csrf-hang",
            registration_enabled: true,
            passkey: { available: true },
          }),
        };
      }
      if (path.endsWith("/passkeys/registration/options")) {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            ceremony_id: "ceremony-hang-1",
            operation_id: "ceremony-hang-1",
            options: { publicKey: { challenge: "AQ", user: { id: "AQ" } } },
          }),
        };
      }
      if (path.endsWith("/ceremonies/ceremony-hang-1/cancel")) {
        cancelCalls.push(path);
        return { ok: true, status: 200, json: async () => ({ ok: true, phase: "cancelled" }) };
      }
      return { ok: false, status: 401, json: async () => ({ ok: false, error_code: "session_expired" }) };
    });

    let receivedSignal = null;
    const hungCreate = vi.fn((opts) => {
      receivedSignal = opts?.signal || null;
      return new Promise(() => {});
    });

    const root = document.createElement("div");
    document.body.append(root);
    const client = createPasskeyAccountClient({ fetch: fetchMock, credentials: { create: hungCreate } });
    const surface = mountPasskeyAccount(root, { client, gateLocale: "zh", locale: "zh" });

    try {
      await waitFor(() => {
        expect(screen.getByRole("button", { name: "免邮箱创建账号" })).toBeEnabled();
      });
      screen.getByRole("button", { name: "免邮箱创建账号" }).click();

      const cancelPromptBtn = await screen.findByRole("button", { name: "取消通行密钥等待" });
      expect(cancelPromptBtn).toBeEnabled();
      expect(root.querySelector('[role="status"]')?.textContent).toContain("正在等待浏览器或设备确认通行密钥");

      surface.setLocale("en");
      const cancelPromptBtnEn = screen.getByRole("button", { name: "Cancel passkey prompt" });
      expect(cancelPromptBtnEn).toBeEnabled();
      expect(root.querySelector('[role="status"]')?.textContent).toContain("Waiting for your browser or device to confirm the passkey");

      cancelPromptBtnEn.click();
      expect(receivedSignal?.aborted).toBe(true);

      await waitFor(() => {
        expect(screen.getByRole("button", { name: "Create account without email" })).toBeEnabled();
      });
      expect(cancelCalls).toHaveLength(1);
      expect(root.querySelector('[role="status"]')?.textContent).toContain("System passkey verification: Passkey verification was cancelled.");
      expect(root.querySelector('[role="status"]')?.textContent).not.toContain("[passkey_cancelled]");
    } finally {
      surface.dispose();
      root.remove();
    }

    const timedOutClient = createPasskeyAccountClient({
      fetch: fetchMock,
      credentials: { create: vi.fn(() => new Promise(() => {})) },
      passkeyPromptTimeoutMs: 20,
    });
    await expect(timedOutClient.register()).rejects.toMatchObject({ name: "NotAllowedError" });
  });

  it("shows neutral probing status across delayed /capabilities and /session without duplicate /capabilities or premature expiry, then focuses first control", async () => {
    let releaseCapabilities;
    let releaseSession;
    const capabilitiesGate = new Promise((resolve) => { releaseCapabilities = resolve; });
    const sessionGate = new Promise((resolve) => { releaseSession = resolve; });
    const states = [];
    const fetchMock = vi.fn(async (url) => {
      const path = String(url);
      if (path.endsWith("/capabilities")) {
        await capabilitiesGate;
        return {
          ok: true,
          status: 200,
          json: async () => ({
            api_version: 2,
            ok: true,
            csrf_token: "csrf-delayed",
            registration_enabled: true,
            passkey: { available: true },
            local_identity: { available: true, session_cookie_present: false },
          }),
        };
      }
      if (path.endsWith("/session")) {
        await sessionGate;
        return {
          ok: false,
          status: 401,
          json: async () => ({ api_version: 2, ok: false, error_code: "session_expired" }),
        };
      }
      throw new Error(`unexpected ${path}`);
    });
    vi.stubGlobal("fetch", fetchMock);

    let dialogRef;
    render(() => (
      <div role="dialog" tabIndex="-1" ref={dialogRef}>
        <PasskeyAccountSurface
          gateLocale="zh"
          locale="zh"
          onAccountState={(next) => states.push(next)}
        />
      </div>
    ));
    dialogRef.focus();

    expect(screen.getByTestId("hosted-auth-probing-status")).toHaveTextContent("正在检查当前登录状态与可用账号入口");
    expect(screen.queryByRole("button", { name: "免邮箱创建账号" })).toBeNull();
    expect(dialogRef.textContent).not.toContain("已过期");
    expect(states.at(-1)).toEqual({ signedIn: false, phase: "probing" });

    releaseCapabilities();
    await waitFor(() => {
      expect(fetchMock.mock.calls.some(([path]) => String(path).endsWith("/session"))).toBe(true);
    });
    expect(screen.getByTestId("hosted-auth-probing-status")).toHaveTextContent("正在检查当前登录状态与可用账号入口");
    expect(screen.queryByRole("button", { name: "免邮箱创建账号" })).toBeNull();
    expect(states.at(-1)).toEqual({ signedIn: false, phase: "probing" });

    releaseSession();
    const createBtn = await screen.findByRole("button", { name: "免邮箱创建账号" });
    expect(createBtn).toBeEnabled();
    expect(screen.getByRole("button", { name: "使用通行密钥登录" })).toBeEnabled();
    expect(dialogRef.textContent).not.toContain("已过期");
    expect(states.at(-1)).toEqual({ signedIn: false, phase: "anonymous" });
    expect(fetchMock.mock.calls.filter(([path]) => String(path).endsWith("/capabilities"))).toHaveLength(1);
    await waitFor(() => expect(document.activeElement).toBe(createBtn));
  });

  it("allows legacyForm fallback strictly on HTTP 404 and keeps 503/401/network failures diagnosable and retryable", async () => {
    let mode = "503";
    const states = [];
    const fetchMock = vi.fn(async (url) => {
      const path = String(url);
      if (path.endsWith("/capabilities")) {
        if (mode === "network") throw new TypeError("offline");
        if (mode === "503") return { ok: false, status: 503, json: async () => ({ ok: false, error_code: "identity_store_unavailable" }) };
        if (mode === "401") return { ok: false, status: 401, json: async () => ({ ok: false, error_code: "origin_rejected" }) };
        if (mode === "404") return { ok: false, status: 404, json: async () => ({ ok: false, error_code: "not_found" }) };
        return {
          ok: true,
          status: 200,
          json: async () => ({ api_version: 2, ok: true, csrf_token: "csrf-ok", registration_enabled: true, passkey: { available: true } }),
        };
      }
      return { ok: false, status: 401, json: async () => ({ api_version: 2, ok: false, error_code: "session_expired" }) };
    });
    vi.stubGlobal("fetch", fetchMock);

    render(() => (
      <PasskeyAccountSurface
        locale="en"
        onAccountState={(next) => states.push(next)}
        legacyForm={() => <div data-testid="legacy-fallback-form"><input aria-label="Legacy Email" /></div>}
      />
    ));

    expect(await screen.findByText("Identity v2 is unavailable (HTTP 503)")).toBeVisible();
    expect(screen.queryByTestId("legacy-fallback-form")).toBeNull();
    expect(states.at(-1)).toMatchObject({ signedIn: false, phase: "service_error", status: 503 });

    mode = "network";
    screen.getByRole("button", { name: "Retry account service" }).click();
    expect(await screen.findByText(/Cannot reach the account service/)).toBeVisible();
    expect(screen.queryByTestId("legacy-fallback-form")).toBeNull();
    expect(states.at(-1)).toMatchObject({ signedIn: false, phase: "service_error", status: null });

    mode = "401";
    screen.getByRole("button", { name: "Retry account service" }).click();
    expect(await screen.findByText("Identity v2 is unavailable (HTTP 401)")).toBeVisible();
    expect(screen.queryByTestId("legacy-fallback-form")).toBeNull();

    mode = "200";
    screen.getByRole("button", { name: "Retry account service" }).click();
    expect(await screen.findByRole("button", { name: "Create account without email" })).toBeEnabled();
    expect(states.at(-1)).toEqual({ signedIn: false, phase: "anonymous" });

    cleanup();
    mode = "404";
    states.length = 0;
    render(() => (
      <PasskeyAccountSurface
        locale="en"
        onAccountState={(next) => states.push(next)}
        legacyForm={() => <div data-testid="legacy-fallback-form"><input aria-label="Legacy Email" /></div>}
      />
    ));
    expect(await screen.findByTestId("legacy-fallback-form")).toBeVisible();
    expect(states.at(-1)).toEqual({ signedIn: false, phase: "anonymous", legacyFallback: true });
  });
});
