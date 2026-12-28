import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  consumeLocalGatewayLocaleQuery,
  normalizeLocalGatewayLocale,
  readStoredLocalGatewayLocale,
  resolveLocalGatewayLocale,
  writeLocalGatewayLocale,
} from "./local_gateway_config.js";

function createFakeWindow({
  pathname = "/",
  search = "",
  hash = "",
  languages = ["en-US"],
  language = "en-US",
} = {}) {
  const storage = new Map();
  const win = {
    location: { pathname, search, hash },
    history: {
      replaceState: vi.fn((_state, _title, nextUrl) => {
        const parsed = new URL(nextUrl, "https://127.0.0.1");
        win.location.pathname = parsed.pathname;
        win.location.search = parsed.search;
        win.location.hash = parsed.hash;
      }),
    },
    localStorage: {
      getItem: (key) => (storage.has(key) ? storage.get(key) : null),
      setItem: (key, val) => storage.set(key, String(val)),
    },
    navigator: { languages, language },
  };
  return win;
}

describe("local_gateway / enroll bilingual i18n and site Chinese eyebrow guards (#11343)", () => {
  it("resolves locale across ?locale=, canonical Viewer localStorage, JSON preferences, and navigator.languages", () => {
    expect(normalizeLocalGatewayLocale("zh-CN")).toBe("zh");
    expect(normalizeLocalGatewayLocale("en-GB")).toBe("en");
    expect(normalizeLocalGatewayLocale("fr-FR")).toBeNull();

    // Query override consumes valid ?locale= and strips search while preserving hash
    const queryWin = createFakeWindow({ search: "?locale=en", hash: "#abcd", languages: ["zh-CN"] });
    expect(resolveLocalGatewayLocale(queryWin)).toBe("en");
    expect(queryWin.location.search).toBe("");
    expect(queryWin.location.hash).toBe("#abcd");
    expect(queryWin.localStorage.getItem("oasis7.viewer.locale.v1:viewer")).toBe("en");

    // Multi-parameter or unexpected query is NOT stripped so localConfig() fails closed
    const suspiciousWin = createFakeWindow({ search: "?locale=zh&endpoint=evil", languages: ["en-US"] });
    expect(consumeLocalGatewayLocaleQuery(suspiciousWin)).toBeNull();
    expect(suspiciousWin.location.search).toBe("?locale=zh&endpoint=evil");

    // Stored canonical preference overrides navigator.languages
    const storedWin = createFakeWindow({ languages: ["en-US"] });
    writeLocalGatewayLocale("zh", storedWin);
    expect(readStoredLocalGatewayLocale(storedWin)).toBe("zh");
    expect(resolveLocalGatewayLocale(storedWin)).toBe("zh");

    // Supports oasis7.viewer.preferences.v1 JSON object fallback
    const jsonPrefWin = createFakeWindow({ languages: ["en-US"] });
    jsonPrefWin.localStorage.setItem("oasis7.viewer.preferences.v1", JSON.stringify({ uiLocale: "zh" }));
    expect(resolveLocalGatewayLocale(jsonPrefWin)).toBe("zh");

    // Falls back to navigator.languages, then en
    expect(resolveLocalGatewayLocale(createFakeWindow({ languages: ["fr-FR", "zh-TW"] }))).toBe("zh");
    expect(resolveLocalGatewayLocale(createFakeWindow({ languages: ["fr-FR"], language: "fr-FR" }))).toBe("en");
  });

  it("wires #locale-toggle in local_gateway.html and removes residual English eyebrows from Chinese site pages", () => {
    const gatewayHtml = readFileSync(resolve(import.meta.dirname, "./local_gateway.html"), "utf8");
    expect(gatewayHtml).toContain('id="locale-toggle"');
    expect(gatewayHtml).toContain('data-testid="local-gateway-locale-toggle"');
    for (const requiredId of [
      "workshop-label",
      "builder-label",
      "observations",
      "electricity-label",
      "data-label",
      "simulation-label",
      "sequence-label",
      "construction",
      "construction-cost",
      "construction-recovery",
      "gateway-footer",
    ]) {
      expect(gatewayHtml).toContain(`id="${requiredId}"`);
    }

    const repoRoot = resolve(import.meta.dirname, "../../..");
    const zhHomeHtml = readFileSync(resolve(repoRoot, "site/index.html"), "utf8");
    expect(zhHomeHtml).toContain('<p class="eyebrow">开始之前</p>');
    expect(zhHomeHtml).not.toContain('<p class="eyebrow">BEFORE YOU BEGIN</p>');

    const zhStoryHtml = readFileSync(resolve(repoRoot, "site/story/index.html"), "utf8");
    expect(zhStoryHtml).toContain('<p class="eyebrow">小说阅读器</p>');
    expect(zhStoryHtml).not.toContain('<p class="eyebrow">Story Reader</p>');
  });
});
