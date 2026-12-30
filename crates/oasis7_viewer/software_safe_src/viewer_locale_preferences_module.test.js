import { beforeEach, describe, expect, it, vi } from "vitest";
import { createViewerLocalePreferencesModule } from "./viewer_locale_preferences_module.js";

function normalizeUiLocale(locale) {
  return locale === "zh" || locale === "en" ? locale : null;
}

function setViewerPath(path) {
  window.history.replaceState({}, "", `http://127.0.0.1:4173${path}`);
}

function createPreferencesModule(stateOverrides = {}) {
  return createViewerLocalePreferencesModule({
    documentRef: document,
    getSearchParams: () => new URL(window.location.href).searchParams,
    normalizeUiLocale,
    promptOverridesVisibilityStoragePrefix: "oasis7:viewer:prompt-overrides-visible",
    renderViewer: vi.fn(),
    state: {
      promptOverridesVisible: false,
      uiLocale: "en",
      ...stateOverrides,
    },
    uiLocaleStoragePrefix: "oasis7:viewer:ui-locale",
    windowRef: window,
  });
}

describe("viewer locale preferences module", () => {
  beforeEach(() => {
    window.localStorage.clear();
    setViewerPath("/viewer.html?test_api=1&connect=0");
  });

  it("shares stored UI locale across canonical viewer entrypoints and isolates retired alias paths", () => {
    setViewerPath("/viewer.html?test_api=1&connect=0");
    createPreferencesModule().setViewerLocale("zh");

    setViewerPath("/?test_api=1&connect=0");
    expect(createPreferencesModule().resolveInitialUiLocale()).toBe("zh");

    setViewerPath("/software_safe.html?test_api=1&connect=0");
    expect(createPreferencesModule().resolveInitialUiLocale()).toBe("en");
  });

  it("ignores the retired language query parameter when locale is absent or invalid", () => {
    setViewerPath("/viewer.html?locale=fr&language=zh&test_api=1&connect=0");
    expect(createPreferencesModule().resolveInitialUiLocale()).toBe("en");

    setViewerPath("/viewer.html?language=zh&test_api=1&connect=0");
    expect(createPreferencesModule().resolveInitialUiLocale()).toBe("en");
  });

  it("prefers a valid locale query over stored choices and falls back to English for explicit unsupported foreign locale tags", () => {
    window.localStorage.setItem("oasis7:viewer:ui-locale:viewer", "zh");
    setViewerPath("/viewer.html?locale=en&language=zh");
    expect(createPreferencesModule().resolveInitialUiLocale()).toBe("en");
    expect(window.localStorage.getItem("oasis7:viewer:ui-locale:viewer")).toBe("zh");

    const zhBrowserModule = () => createViewerLocalePreferencesModule({
      documentRef: document,
      getSearchParams: () => new URL(window.location.href).searchParams,
      normalizeUiLocale,
      promptOverridesVisibilityStoragePrefix: "oasis7:viewer:prompt-overrides-visible",
      renderViewer: vi.fn(),
      state: { promptOverridesVisible: false, uiLocale: "en" },
      uiLocaleStoragePrefix: "oasis7:viewer:ui-locale",
      windowRef: {
        history: window.history,
        localStorage: window.localStorage,
        location: window.location,
        navigator: { languages: ["zh-CN", "zh"], language: "zh-CN" },
      },
    });

    setViewerPath("/viewer.html?locale=fr-FR&test_api=1");
    expect(zhBrowserModule().resolveInitialUiLocale()).toBe("en");

    setViewerPath("/viewer.html?locale=ja-JP&test_api=1");
    expect(zhBrowserModule().resolveInitialUiLocale()).toBe("en");

    setViewerPath("/viewer.html?locale=zh-TW&test_api=1");
    expect(zhBrowserModule().resolveInitialUiLocale()).toBe("zh");
  });

  it("ignores existing path-specific locale keys without writing either key", () => {
    const prefix = "oasis7:viewer:ui-locale";
    const entries = ["/viewer.html", "/"];
    for (const path of entries) window.localStorage.setItem(`${prefix}:${path}`, "zh");
    for (const path of entries) {
      setViewerPath(path);
      expect(createPreferencesModule().resolveInitialUiLocale()).toBe("en");
      expect(window.localStorage.getItem(`${prefix}:${path}`)).toBe("zh");
      expect(window.localStorage.getItem(`${prefix}:viewer`)).toBeNull();
    }
  });

  it("keeps UI locale updates usable when localStorage is unavailable", () => {
    const localStorageDescriptor = Object.getOwnPropertyDescriptor(window, "localStorage");
    const module = createPreferencesModule();
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      get() {
        throw new Error("localStorage unavailable");
      },
    });

    try {
      expect(module.resolveInitialUiLocale()).toBe("en");
      expect(module.setViewerLocale("zh")).toBe("zh");
      expect(document.documentElement.lang).toBe("zh-CN");
    } finally {
      Object.defineProperty(window, "localStorage", localStorageDescriptor);
    }
  });

  it("keeps UI locale updates usable when history state cannot be rewritten", () => {
    const module = createPreferencesModule();
    const replaceStateSpy = vi.spyOn(window.history, "replaceState").mockImplementation(() => {
      throw new Error("history state unavailable");
    });

    try {
      expect(module.setViewerLocale("zh")).toBe("zh");
      expect(document.documentElement.lang).toBe("zh-CN");
      expect(window.localStorage.getItem("oasis7:viewer:ui-locale:viewer")).toBe("zh");
    } finally {
      replaceStateSpy.mockRestore();
    }
  });

  it("shares prompt override visibility across canonical viewer entrypoints and isolates retired alias paths", () => {
    setViewerPath("/viewer.html?test_api=1&connect=0");
    createPreferencesModule().setPromptOverridesVisible(true);

    setViewerPath("/?test_api=1&connect=0");
    expect(createPreferencesModule().resolveStoredPromptOverridesVisibility()).toBe(true);

    setViewerPath("/software_safe.html?test_api=1&connect=0");
    expect(createPreferencesModule().resolveStoredPromptOverridesVisibility()).toBe(false);
  });

  it("ignores existing path-specific prompt visibility keys without writing either key", () => {
    const prefix = "oasis7:viewer:prompt-overrides-visible";
    const entries = ["/viewer.html", "/"];
    for (const path of entries) window.localStorage.setItem(`${prefix}:${path}`, "1");
    for (const path of entries) {
      setViewerPath(path);
      expect(createPreferencesModule().resolveStoredPromptOverridesVisibility()).toBe(false);
      expect(window.localStorage.getItem(`${prefix}:${path}`)).toBe("1");
      expect(window.localStorage.getItem(`${prefix}:viewer`)).toBeNull();
    }
  });

  it("keeps prompt override visibility updates usable when localStorage is unavailable", () => {
    const localStorageDescriptor = Object.getOwnPropertyDescriptor(window, "localStorage");
    const module = createPreferencesModule();
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      get() {
        throw new Error("localStorage unavailable");
      },
    });

    try {
      expect(module.resolveStoredPromptOverridesVisibility()).toBe(false);
      expect(module.setPromptOverridesVisible(true)).toBe(true);
    } finally {
      Object.defineProperty(window, "localStorage", localStorageDescriptor);
    }
  });

  it("keeps custom Viewer preferences separate from the canonical entrypoints", () => {
    window.localStorage.setItem("oasis7:viewer:ui-locale:viewer", "zh");
    window.localStorage.setItem("oasis7:viewer:prompt-overrides-visible:viewer", "1");

    setViewerPath("/tools/viewer.html?test_api=1&connect=0");
    const module = createPreferencesModule();

    expect(module.resolveInitialUiLocale()).toBe("en");
    expect(module.resolveStoredPromptOverridesVisibility()).toBe(false);
    expect(module.setViewerLocale("en")).toBe("en");
    expect(module.setPromptOverridesVisible(false)).toBe(false);
    expect(window.localStorage.getItem("oasis7:viewer:ui-locale:/tools/viewer.html")).toBe("en");
    expect(window.localStorage.getItem("oasis7:viewer:prompt-overrides-visible:/tools/viewer.html")).toBe("0");

    setViewerPath("/viewer.html");
    expect(createPreferencesModule().resolveInitialUiLocale()).toBe("zh");
    expect(createPreferencesModule().resolveStoredPromptOverridesVisibility()).toBe(true);
  });

  it("falls back to browser navigator.languages when query and stored preferences are absent", () => {
    const withNavigator = (navigatorValue) =>
      createViewerLocalePreferencesModule({
        documentRef: document,
        getSearchParams: () => new URL(window.location.href).searchParams,
        normalizeUiLocale,
        promptOverridesVisibilityStoragePrefix: "oasis7:viewer:prompt-overrides-visible",
        renderViewer: vi.fn(),
        state: { promptOverridesVisible: false, uiLocale: "en" },
        uiLocaleStoragePrefix: "oasis7:viewer:ui-locale",
        windowRef: {
          history: window.history,
          localStorage: window.localStorage,
          location: window.location,
          navigator: navigatorValue,
        },
      });

    setViewerPath("/viewer.html?test_api=1&connect=0");
    expect(withNavigator({ languages: ["zh-CN", "en-US"], language: "zh-CN" }).resolveInitialUiLocale()).toBe("zh");
    expect(withNavigator({ languages: ["fr-FR", "zh-TW"], language: "fr-FR" }).resolveInitialUiLocale()).toBe("zh");
    expect(withNavigator({ languages: ["en-GB"], language: "en-GB" }).resolveInitialUiLocale()).toBe("en");
    expect(withNavigator({ languages: ["fr-FR", "ja-JP"], language: "fr-FR" }).resolveInitialUiLocale()).toBe("en");
    expect(withNavigator({ languages: [], language: "zh_HK" }).resolveInitialUiLocale()).toBe("zh");
    expect(withNavigator(null).resolveInitialUiLocale()).toBe("en");

    window.localStorage.setItem("oasis7:viewer:ui-locale:viewer", "en");
    expect(withNavigator({ languages: ["zh-CN"], language: "zh-CN" }).resolveInitialUiLocale()).toBe("en");

    setViewerPath("/viewer.html?locale=zh&test_api=1");
    expect(withNavigator({ languages: ["en-US"], language: "en-US" }).resolveInitialUiLocale()).toBe("zh");
  });

  it("validates shared viewer_i18n helpers and declarative preferences store unknown-key guard", async () => {
    const i18n = await import("./viewer_i18n.js");
    const { createViewerUserPreferencesStore } = await import("./viewer_user_preferences_store.js");

    expect(i18n.normalizeUiLocale("zh-TW")).toBe("zh");
    expect(i18n.normalizeUiLocale("en-GB")).toBe("en");
    expect(i18n.normalizeUiLocale("fr")).toBeNull();
    expect(i18n.localeCode("zh-CN")).toBe("zh");
    expect(i18n.localeCode("en")).toBe("en");
    expect(i18n.tr("zh-CN", "中文", "English")).toBe("中文");
    expect(i18n.tr("en-US", "中文", "English")).toBe("English");
    expect(i18n.formatLocaleNumber("en", 12345)).toBe("12,345");
    expect(i18n.formatLocaleNumber("zh", 12345)).toBe("12,345");
    expect(i18n.formatLocaleNumber("en", null)).toBe("—");
    expect(i18n.formatLocaleNumber("en", Number.NaN)).toBe("—");
    expect(i18n.trPlural("en", 1, { zh: "# 处", one: "# hub", other: "# hubs" })).toBe("1 hub");
    expect(i18n.trPlural("en", 3, { zh: "# 处", one: "# hub", other: "# hubs" })).toBe("3 hubs");
    expect(i18n.trPlural("zh", 1, { zh: "{count} 处", one: "{count} hub", other: "{count} hubs" })).toBe("1 处");
    expect(
      i18n.trPlural("en", 0, {
        zh: "# 处",
        zeroZh: "暂无微仓",
        zero: "No hubs",
        one: "# hub",
        other: "# hubs",
      }),
    ).toBe("No hubs");
    expect(
      i18n.trPlural("zh", 0, {
        zh: "# 处",
        zeroZh: "暂无微仓",
        zero: "No hubs",
        one: "# hub",
        other: "# hubs",
      }),
    ).toBe("暂无微仓");
    expect(i18n.formatLocaleList("en", ["Electricity", "Data", "Materials"])).toBe("Electricity, Data, and Materials");
    expect(i18n.formatLocaleList("zh", ["电力", "数据", "材料"])).toBe("电力、数据和材料");
    expect(i18n.formatLocaleList("en", ["", null])).toBe("");

    const store = createViewerUserPreferencesStore({
      windowRef: window,
      definitions: {
        sample: {
          storagePrefix: "oasis7:viewer:test-sample",
          fallbackValue: "default",
          deserialize: (raw) => raw || "default",
          serialize: (val) => val,
        },
      },
    });
    expect(store.read("sample")).toBe("default");
    expect(store.write("sample", "custom")).toBe(true);
    expect(store.read("sample")).toBe("custom");
    expect(() => store.read("unknown_key")).toThrow(/unknown viewer preference/);
  });

  it("syncs canonical document.title between Oasis7 观察器 and oasis7 Viewer without overwriting custom fixture titles", () => {
    const module = createPreferencesModule();

    document.title = "oasis7 Viewer";
    module.setViewerLocale("zh");
    expect(document.documentElement.lang).toBe("zh-CN");
    expect(document.title).toBe("Oasis7 观察器");

    module.setViewerLocale("en");
    expect(document.documentElement.lang).toBe("en");
    expect(document.title).toBe("oasis7 Viewer");

    document.title = "viewer first agent claim evidence";
    module.setViewerLocale("zh");
    expect(document.title).toBe("viewer first agent claim evidence");
    document.title = "oasis7 Viewer";
  });
});
