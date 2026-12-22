import { EN_MESSAGES } from './locales/en.js';
import { TH_MESSAGES } from './locales/th.js';

const BUILTIN = {
  en: EN_MESSAGES,
  th: TH_MESSAGES,
};

const NATIVE_NAMES = {
  en: 'English',
  th: 'ไทย',
};

let currentLocale = 'en';
let serverMessages = {};
const listeners = new Set();

export function normalizeLocaleTag(locale) {
  if (typeof locale !== 'string' || !locale.trim()) return 'en';
  const cleaned = locale.trim().replace(/_/g, '-');
  const [lang, region] = cleaned.split('-');
  if (!lang) return 'en';
  return region ? `${lang.toLowerCase()}-${region.toUpperCase()}` : lang.toLowerCase();
}

export function baseLanguage(locale) {
  return normalizeLocaleTag(locale).split('-')[0];
}

export function getLocale() {
  return currentLocale;
}

export function setLocale(locale, uiMessages = null) {
  currentLocale = normalizeLocaleTag(locale);
  if (uiMessages && typeof uiMessages === 'object') {
    serverMessages = { ...uiMessages };
  }
  if (typeof document !== 'undefined' && document.documentElement) {
    document.documentElement.lang = baseLanguage(currentLocale);
  }
  for (const fn of listeners) {
    try { fn(currentLocale); } catch { /* ignore listener errors */ }
  }
}

export function clearServerMessages() {
  serverMessages = {};
}

export function onLocaleChange(fn) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function localeDisplayName(code) {
  const norm = normalizeLocaleTag(code);
  const base = baseLanguage(norm);
  if (NATIVE_NAMES[norm]) return NATIVE_NAMES[norm];
  if (NATIVE_NAMES[base] && norm === base) return NATIVE_NAMES[base];
  try {
    const label = new Intl.DisplayNames([norm], { type: 'language' }).of(norm);
    if (label && label.toLowerCase() !== norm.toLowerCase()) return label;
  } catch {
    /* Intl.DisplayNames unavailable */
  }
  return norm;
}

export function supportedLocales(extra = []) {
  const set = new Set(['en', 'th']);
  for (const code of extra || []) {
    if (typeof code === 'string' && code.trim()) {
      set.add(normalizeLocaleTag(code));
    }
  }
  return [...set];
}

/**
 * Resolution order: server uiMessages -> exact locale -> base language (th-TH -> th) -> en -> key.
 */
export function t(key, vars = null) {
  const base = baseLanguage(currentLocale);
  let text =
    (Object.prototype.hasOwnProperty.call(serverMessages, key) ? serverMessages[key] : undefined) ??
    BUILTIN[currentLocale]?.[key] ??
    BUILTIN[base]?.[key] ??
    EN_MESSAGES[key] ??
    String(key);

  if (vars && typeof vars === 'object') {
    text = text.replace(/\{([a-zA-Z0-9_]+)\}/g, (_, name) =>
      vars[name] !== undefined && vars[name] !== null ? String(vars[name]) : '',
    );
  }
  return text;
}
