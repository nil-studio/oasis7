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

  it("prefers a valid locale query over stored choices", () => {
    window.localStorage.setItem("oasis7:viewer:ui-locale:viewer", "zh");
    setViewerPath("/viewer.html?locale=en&language=zh");
    expect(createPreferencesModule().resolveInitialUiLocale()).toBe("en");
    expect(window.localStorage.getItem("oasis7:viewer:ui-locale:viewer")).toBe("zh");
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
});
