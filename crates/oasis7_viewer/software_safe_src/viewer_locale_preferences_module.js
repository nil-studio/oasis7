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
  const viewerEntryAliasSegments = ["/viewer.html", "/software_safe.html", "/"];

  function viewerEntryStorageSegment() {
    const pathname = windowRef.location.pathname || "/viewer.html";
    if (viewerEntryAliasSegments.includes(pathname)) {
      return "viewer";
    }
    return pathname;
  }

  function uiLocaleStorageKey() {
    return `${uiLocaleStoragePrefix}:${viewerEntryStorageSegment()}`;
  }

  function trySetStorageItem(getStorage, key, value) {
    try {
      getStorage()?.setItem(key, value);
    } catch (_) {
    }
  }

  function persistUiLocale(locale) {
    trySetStorageItem(() => windowRef.localStorage, uiLocaleStorageKey(), locale);
  }

  function resolveStoredUiLocale() {
    try {
      return normalizeUiLocale(windowRef.localStorage?.getItem(uiLocaleStorageKey()));
    } catch (_) {
      return null;
    }
  }

  function resolveInitialUiLocale() {
    const params = getSearchParams();
    return normalizeUiLocale(params.get("locale"))
      || normalizeUiLocale(params.get("language"))
      || resolveStoredUiLocale()
      || "en";
  }

  function promptOverridesVisibilityStorageKey() {
    return `${promptOverridesVisibilityStoragePrefix}:${viewerEntryStorageSegment()}`;
  }

  function persistPromptOverridesVisibility(visible) {
    trySetStorageItem(() => windowRef.localStorage, promptOverridesVisibilityStorageKey(), visible ? "1" : "0");
  }

  function resolveStoredPromptOverridesVisibility() {
    try {
      return windowRef.localStorage?.getItem(promptOverridesVisibilityStorageKey()) === "1";
    } catch (_) {
      return false;
    }
  }

  function applyUiLocaleToDocument(locale) {
    documentRef.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
  }

  function updateUiLocaleQuery(locale) {
    try {
      const url = new URL(windowRef.location.href);
      url.searchParams.set("locale", locale);
      url.searchParams.delete("language");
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
    persistUiLocale(normalized);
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
    persistPromptOverridesVisibility(state.promptOverridesVisible);
    renderViewer();
    return state.promptOverridesVisible;
  }

  function togglePromptOverridesVisible() {
    return setPromptOverridesVisible(!state.promptOverridesVisible);
  }

  return {
    applyUiLocaleToDocument,
    resolveInitialUiLocale,
    resolveStoredPromptOverridesVisibility,
    setPromptOverridesVisible,
    setViewerLocale,
    togglePromptOverridesVisible,
    toggleViewerLocale,
  };
}
