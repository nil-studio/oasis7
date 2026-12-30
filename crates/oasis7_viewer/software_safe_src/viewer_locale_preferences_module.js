import { createViewerUserPreferencesStore } from "./viewer_user_preferences_store.js";

export function createViewerLocalePreferencesModule({
  documentRef,
  getSearchParams,
  normalizeUiLocale,
  promptOverridesVisibilityStoragePrefix,
  renderViewer,
  state,
  uiLocaleStoragePrefix,
  windowRef,
}) {
  const preferencesStore = createViewerUserPreferencesStore({
    windowRef,
    definitions: {
      uiLocale: {
        storagePrefix: uiLocaleStoragePrefix,
        fallbackValue: null,
        deserialize: (raw) => normalizeUiLocale(raw),
        serialize: (locale) => normalizeUiLocale(locale),
      },
      promptOverridesVisible: {
        storagePrefix: promptOverridesVisibilityStoragePrefix,
        fallbackValue: false,
        deserialize: (raw) => raw === "1",
        serialize: (visible) => (visible ? "1" : "0"),
      },
    },
  });

  function matchBrowserLanguageTag(tag) {
    const normalized = String(tag || "").trim().toLowerCase();
    if (!normalized) {
      return null;
    }
    if (normalized === "zh" || normalized.startsWith("zh-") || normalized.startsWith("zh_")) {
      return normalizeUiLocale("zh") || "zh";
    }
    if (normalized === "en" || normalized.startsWith("en-") || normalized.startsWith("en_")) {
      return normalizeUiLocale("en") || "en";
    }
    return normalizeUiLocale(normalized);
  }

  function resolveBrowserUiLocale() {
    try {
      const nav = windowRef?.navigator;
      if (!nav) {
        return null;
      }
      const candidates = Array.isArray(nav.languages) && nav.languages.length > 0
        ? nav.languages
        : [nav.language];
      for (const candidate of candidates) {
        const matched = matchBrowserLanguageTag(candidate);
        if (matched) {
          return matched;
        }
      }
    } catch (_) {
    }
    return null;
  }

  function resolveStoredUiLocale() {
    return preferencesStore.read("uiLocale");
  }

  function resolveInitialUiLocale() {
    const params = getSearchParams();
    const rawQueryLocale = params.get("locale");
    if (typeof rawQueryLocale === "string" && rawQueryLocale.trim()) {
      return matchBrowserLanguageTag(rawQueryLocale) || "en";
    }
    return resolveStoredUiLocale()
      || resolveBrowserUiLocale()
      || "en";
  }

  function resolveStoredPromptOverridesVisibility() {
    return preferencesStore.read("promptOverridesVisible");
  }

  const CANONICAL_VIEWER_TITLES = new Set([
    "",
    "oasis7 Viewer",
    "Oasis7 Viewer",
    "Oasis7 观察器",
    "oasis7 观察器",
  ]);

  function applyUiLocaleToDocument(locale) {
    const isZh = locale === "zh";
    documentRef.documentElement.lang = isZh ? "zh-CN" : "en";
    if (typeof documentRef.title === "string" && CANONICAL_VIEWER_TITLES.has(documentRef.title.trim())) {
      documentRef.title = isZh ? "Oasis7 观察器" : "oasis7 Viewer";
    }
  }

  function updateUiLocaleQuery(locale) {
    try {
      const url = new URL(windowRef.location.href);
      url.searchParams.set("locale", locale);
      windowRef.history.replaceState({}, "", url.toString());
    } catch (_) {
    }
  }

  function setViewerLocale(locale) {
    const normalized = normalizeUiLocale(locale);
    if (!normalized) {
      return state.uiLocale;
    }
    state.uiLocale = normalized;
    preferencesStore.write("uiLocale", normalized);
    applyUiLocaleToDocument(normalized);
    updateUiLocaleQuery(normalized);
    renderViewer();
    return state.uiLocale;
  }

  function toggleViewerLocale() {
    return setViewerLocale(state.uiLocale === "zh" ? "en" : "zh");
  }

  function setPromptOverridesVisible(visible) {
    state.promptOverridesVisible = !!visible;
    preferencesStore.write("promptOverridesVisible", state.promptOverridesVisible);
    renderViewer();
    return state.promptOverridesVisible;
  }

  function togglePromptOverridesVisible() {
    return setPromptOverridesVisible(!state.promptOverridesVisible);
  }

  return {
    applyUiLocaleToDocument,
    resolveBrowserUiLocale,
    resolveInitialUiLocale,
    resolveStoredPromptOverridesVisibility,
    setPromptOverridesVisible,
    setViewerLocale,
    togglePromptOverridesVisible,
    toggleViewerLocale,
  };
}
