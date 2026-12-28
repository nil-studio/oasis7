import { afterEach, describe, expect, it, vi } from "vitest";
import { createSignal } from "solid-js";
import { cleanup, render, screen } from "@solidjs/testing-library";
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

  it("formats accountErrorNotice in English without CJK leaks when locale is en", () => {
    const notice = accountErrorNotice(
      { code: "native_key_invalid", stage: "本地密钥导入", endpoint: "/native-key/complete", status: 400, diagnostic_id: "diag-1" },
      "账号请求",
      "en",
    );
    expect(notice).toContain("Local key import:");
    expect(notice).toContain("Enter 64-character hexadecimal values");
    expect(notice).toContain("Diagnostic ID diag-1");
    expect(notice).not.toMatch(/[\u4e00-\u9fff]/);
  });
});
