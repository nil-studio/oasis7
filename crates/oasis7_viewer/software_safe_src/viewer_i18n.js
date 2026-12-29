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

const EN_PLURAL_RULES = new Intl.PluralRules("en-US");

function intlLocaleTag(locale) {
  return isZhLocale(locale) ? "zh-CN" : "en-US";
}

export function formatLocaleNumber(locale, value, options = undefined) {
  if (value === null || value === undefined || value === "") {
    return "—";
  }
  const tag = intlLocaleTag(locale);
  if (typeof value === "bigint") {
    return new Intl.NumberFormat(tag, options).format(value);
  }
  const numeric = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(numeric)) {
    return "—";
  }
  return new Intl.NumberFormat(tag, options).format(numeric);
}

function applyPluralTemplate(template, formattedCount, safeCount) {
  if (typeof template === "function") {
    return String(template(formattedCount, safeCount));
  }
  if (template === undefined || template === null) {
    return formattedCount;
  }
  return String(template).replace(/\{count\}|#/g, formattedCount);
}

export function trPlural(locale, count, forms = {}) {
  const {
    zh,
    zeroZh,
    one,
    other,
    zero,
    numberOptions,
  } = forms || {};
  const rawNumeric = typeof count === "number" ? count : Number(count);
  const safeCount = Number.isFinite(rawNumeric) ? rawNumeric : 0;
  const formattedCount = formatLocaleNumber(locale, safeCount, numberOptions);

  if (isZhLocale(locale)) {
    if (safeCount === 0 && zeroZh !== undefined) {
      return applyPluralTemplate(zeroZh, formattedCount, safeCount);
    }
    return applyPluralTemplate(zh ?? other ?? one, formattedCount, safeCount);
  }

  if (safeCount === 0 && zero !== undefined) {
    return applyPluralTemplate(zero, formattedCount, safeCount);
  }
  const category = EN_PLURAL_RULES.select(safeCount);
  const chosen = category === "one" ? (one ?? other) : (other ?? one);
  return applyPluralTemplate(chosen ?? zh, formattedCount, safeCount);
}

export function formatLocaleList(locale, items, options = undefined) {
  const normalized = (Array.isArray(items) ? items : [])
    .map((item) => String(item ?? "").trim())
    .filter(Boolean);
  if (normalized.length === 0) {
    return "";
  }
  if (normalized.length === 1) {
    return normalized[0];
  }
  return new Intl.ListFormat(intlLocaleTag(locale), {
    style: "long",
    type: "conjunction",
    ...options,
  }).format(normalized);
}
