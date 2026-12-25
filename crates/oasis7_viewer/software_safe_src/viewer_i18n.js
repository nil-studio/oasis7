let fallbackLocaleReader = () => "en";

export function setViewerDefaultLocaleReader(reader) {
  fallbackLocaleReader = typeof reader === "function" ? reader : () => "en";
}

export function normalizeUiLocale(raw) {
  const value = String(raw || "").trim().toLowerCase();
  if (!value) {
    return null;
  }
  if (
    ["zh", "zh-cn", "zh_cn", "cn", "chinese"].includes(value)
    || value.startsWith("zh-")
    || value.startsWith("zh_")
  ) {
    return "zh";
  }
  if (
    ["en", "en-us", "en_us", "english"].includes(value)
    || value.startsWith("en-")
    || value.startsWith("en_")
  ) {
    return "en";
  }
  return null;
}

export function isZhLocale(locale) {
  const target = locale === undefined ? fallbackLocaleReader() : locale;
  return normalizeUiLocale(target) === "zh";
}

export function localeCode(locale) {
  return isZhLocale(locale) ? "zh" : "en";
}

export function tr(locale, zh, en) {
  return isZhLocale(locale) ? zh : en;
}
