import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@solidjs/testing-library";
import { PasskeyAccountSurface } from "./viewer_passkey_account_surface.jsx";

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
});
