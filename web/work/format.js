/**
 * Locale-aware formatting and exact decimal arithmetic for Formalys Work screens.
 * Decimals are NEVER routed through JavaScript IEEE-754 floating-point numbers.
 */

export const ENCRYPTED_FIELD_MASK = '••••••••';

const DECIMAL_RE = /^([+-])?(\d+)(?:\.(\d+))?$/;
const SCI_RE = /^([+-])?(\d+)(?:\.(\d+))?[eE]([+-]?\d+)$/;

export function isEncryptedMask(value) {
  return value === ENCRYPTED_FIELD_MASK;
}

/**
 * Parse a decimal string/number into an exact normalized BigInt representation:
 * { value: BigInt, scale: number } where mathematical value = value / 10^scale.
 * Returns null for invalid/non-finite input.
 */
export function parseDecimal(raw) {
  if (raw === null || raw === undefined || raw === '') return null;
  let text = typeof raw === 'bigint' ? raw.toString() : String(raw).trim();
  if (!text) return null;

  let m = DECIMAL_RE.exec(text);
  if (m) {
    const sign = m[1] === '-' ? '-' : '';
    const intPart = m[2];
    const fracPart = m[3] || '';
    const digits = `${intPart}${fracPart}`;
    const value = BigInt(`${sign}${digits}`);
    return { value, scale: fracPart.length };
  }

  m = SCI_RE.exec(text);
  if (m) {
    const sign = m[1] === '-' ? '-' : '';
    const intPart = m[2];
    const fracPart = m[3] || '';
    const exp = parseInt(m[4], 10);
    if (!Number.isSafeInteger(exp) || Math.abs(exp) > 1000) return null;
    const rawDigits = `${intPart}${fracPart}`;
    const scale = fracPart.length - exp;
    if (scale >= 0) {
      return { value: BigInt(`${sign}${rawDigits}`), scale };
    }
    return { value: BigInt(`${sign}${rawDigits}${'0'.repeat(-scale)}`), scale: 0 };
  }

  return null;
}

export function decimalToString(dec, { trimTrailingZeros = true, minScale = 0 } = {}) {
  if (!dec) return '';
  const neg = dec.value < 0n;
  const abs = neg ? -dec.value : dec.value;
  let digits = abs.toString();
  let scale = dec.scale;
  if (scale > 0) {
    if (digits.length <= scale) {
      digits = digits.padStart(scale + 1, '0');
    }
    let intPart = digits.slice(0, digits.length - scale);
    let fracPart = digits.slice(digits.length - scale);
    if (trimTrailingZeros) {
      while (fracPart.length > minScale && fracPart.endsWith('0')) {
        fracPart = fracPart.slice(0, -1);
      }
    } else if (fracPart.length < minScale) {
      fracPart = fracPart.padEnd(minScale, '0');
    }
    if (!fracPart.length) return `${neg ? '-' : ''}${intPart}`;
    return `${neg ? '-' : ''}${intPart}.${fracPart}`;
  }
  const fracPart = minScale > 0 ? `.${'0'.repeat(minScale)}` : '';
  return `${neg ? '-' : ''}${digits}${fracPart}`;
}

export function compareDecimal(a, b) {
  const da = typeof a === 'object' && a !== null && 'value' in a ? a : parseDecimal(a);
  const db = typeof b === 'object' && b !== null && 'value' in b ? b : parseDecimal(b);
  if (!da && !db) return 0;
  if (!da) return -1;
  if (!db) return 1;
  const scale = Math.max(da.scale, db.scale);
  const va = da.value * (10n ** BigInt(scale - da.scale));
  const vb = db.value * (10n ** BigInt(scale - db.scale));
  if (va < vb) return -1;
  if (va > vb) return 1;
  return 0;
}

export function addDecimal(a, b) {
  const da = typeof a === 'object' && a !== null && 'value' in a ? a : parseDecimal(a);
  const db = typeof b === 'object' && b !== null && 'value' in b ? b : parseDecimal(b);
  if (!da && !db) return '0';
  if (!da) return decimalToString(db);
  if (!db) return decimalToString(da);
  const scale = Math.max(da.scale, db.scale);
  const va = da.value * (10n ** BigInt(scale - da.scale));
  const vb = db.value * (10n ** BigInt(scale - db.scale));
  return decimalToString({ value: va + vb, scale });
}

export function mulDecimal(a, b) {
  const da = typeof a === 'object' && a !== null && 'value' in a ? a : parseDecimal(a);
  const db = typeof b === 'object' && b !== null && 'value' in b ? b : parseDecimal(b);
  if (!da || !db) return null;
  return decimalToString({ value: da.value * db.value, scale: da.scale + db.scale });
}

export function divDecimalByInt(raw, count, maxScale = 6) {
  const dec = typeof raw === 'object' && raw !== null && 'value' in raw ? raw : parseDecimal(raw);
  if (!dec || !Number.isInteger(count) || count === 0) return null;
  const scale = Math.max(dec.scale, maxScale);
  const factor = 10n ** BigInt(scale - dec.scale);
  const numerator = dec.value * factor;
  const denom = BigInt(count);
  const quotient = numerator / denom;
  const remainder = numerator % denom;
  // Round half away from zero
  const absRem = remainder < 0n ? -remainder : remainder;
  const absDenom = denom < 0n ? -denom : denom;
  let rounded = quotient;
  if (absRem * 2n >= absDenom) {
    const sameSign = (numerator < 0n) === (denom < 0n);
    rounded = sameSign ? quotient + 1n : quotient - 1n;
  }
  return decimalToString({ value: rounded, scale });
}

export function localeNumberSymbols(locale = 'en') {
  try {
    const parts = new Intl.NumberFormat(locale).formatToParts(1234567.89);
    const group = parts.find((p) => p.type === 'group')?.value ?? ',';
    const decimal = parts.find((p) => p.type === 'decimal')?.value ?? '.';
    return { group, decimal };
  } catch {
    return { group: ',', decimal: '.' };
  }
}

function groupIntDigits(intDigits, groupSep) {
  if (!groupSep) return intDigits;
  return intDigits.replace(/\B(?=(\d{3})+(?!\d))/g, groupSep);
}

/**
 * Format an exact decimal string/value according to locale without converting to JS Number.
 * Preserves stored digits (including trailing zeros) and never rounds.
 */
export function formatDecimalLocale(raw, locale = 'en', { minFractionDigits = 0, maxFractionDigits = null, trimTrailingZeros = false } = {}) {
  const dec = parseDecimal(raw);
  if (!dec) return raw === null || raw === undefined ? '' : String(raw);
  const canonical = decimalToString(dec, { trimTrailingZeros, minScale: minFractionDigits });
  const neg = canonical.startsWith('-');
  const unsigned = neg ? canonical.slice(1) : canonical;
  let [intPart, fracPart = ''] = unsigned.split('.');
  if (maxFractionDigits !== null && fracPart.length > maxFractionDigits) {
    fracPart = fracPart.slice(0, maxFractionDigits);
  }
  const { group, decimal } = localeNumberSymbols(locale);
  const grouped = groupIntDigits(intPart, group);
  if (!fracPart) return `${neg ? '-' : ''}${grouped}`;
  return `${neg ? '-' : ''}${grouped}${decimal}${fracPart}`;
}

/**
 * Parse a user-entered locale decimal string into a canonical exact decimal string
 * (using `.` as decimal separator and no grouping separators). Never calls parseFloat.
 */
export function parseDecimalLocale(input, locale = 'en') {
  if (input === null || input === undefined) return null;
  const trimmed = String(input).trim();
  if (!trimmed) return null;
  const { group, decimal } = localeNumberSymbols(locale);
  let normalized = trimmed.replace(/\s+/g, '');
  if (group && group !== decimal) {
    normalized = normalized.split(group).join('');
  }
  if (decimal && decimal !== '.') {
    normalized = normalized.split(decimal).join('.');
  }
  const parsed = parseDecimal(normalized);
  if (!parsed) return null;
  return decimalToString(parsed, { trimTrailingZeros: false });
}

/** The `decimals` of a `real` field's metadata, or null when it names none. */
export function realDecimals(field) {
  const d = field?.decimals;
  return Number.isInteger(d) && d >= 0 && d <= 30 ? d : null;
}

/** `numerator / denominator` as an integer, rounded half away from zero. Denominator > 0. */
function divideRounded(numerator, denominator) {
  const quotient = numerator / denominator;
  const remainder = numerator % denominator;
  const half = remainder < 0n ? -remainder : remainder;
  if (half * 2n < denominator) return quotient;
  return numerator < 0n ? quotient - 1n : quotient + 1n;
}

/** True when showing `raw` with `decimals` places leaves out a non-zero digit. */
export function hidesDigits(raw, decimals) {
  const dec = parseDecimal(raw);
  if (!dec || decimals === null || decimals === undefined || dec.scale <= decimals) return false;
  return dec.value % (10n ** BigInt(dec.scale - decimals)) !== 0n;
}

/**
 * How Work shows a `real`: grouped, with exactly `decimals` places when the field names
 * them, otherwise at least two places and every digit it has.
 */
export function formatRealLocale(raw, locale = 'en', decimals = null) {
  let dec = parseDecimal(raw);
  if (!dec) return raw === null || raw === undefined ? '' : String(raw);
  if (decimals === null || decimals === undefined) {
    return formatDecimalLocale(raw, locale, { minFractionDigits: 2 });
  }
  if (dec.scale > decimals) {
    dec = { value: divideRounded(dec.value, 10n ** BigInt(dec.scale - decimals)), scale: decimals };
  }
  const text = decimalToString(dec, { trimTrailingZeros: false, minScale: decimals });
  return formatDecimalLocale(text, locale, { minFractionDigits: decimals });
}

/** The exact value in the locale's own form, without grouping: what a focused input holds. */
export function editRealLocale(raw, locale = 'en') {
  const dec = parseDecimal(raw);
  if (!dec) return raw === null || raw === undefined ? '' : String(raw);
  const { decimal } = localeNumberSymbols(locale);
  return decimalToString(dec, { trimTrailingZeros: false }).replace('.', decimal);
}

export function formatIntLocale(raw, locale = 'en') {
  if (raw === null || raw === undefined || raw === '') return '';
  const text = String(raw).trim();
  if (!/^[+-]?\d+$/.test(text)) return text;
  const neg = text.startsWith('-');
  const digits = neg || text.startsWith('+') ? text.slice(1) : text;
  const { group } = localeNumberSymbols(locale);
  return `${neg ? '-' : ''}${groupIntDigits(digits, group)}`;
}

export function parseIntLocale(input, locale = 'en') {
  if (input === null || input === undefined) return null;
  const trimmed = String(input).trim();
  if (!trimmed) return null;
  const { group } = localeNumberSymbols(locale);
  let normalized = trimmed.replace(/\s+/g, '');
  if (group) normalized = normalized.split(group).join('');
  if (!/^[+-]?\d+$/.test(normalized)) return null;
  const n = Number(normalized);
  if (!Number.isSafeInteger(n)) return null;
  return n;
}

export function formatDateLocale(raw, locale = 'en', withTime = false) {
  if (raw === null || raw === undefined || raw === '') return '';
  const text = String(raw).trim();
  if (!text) return '';
  try {
    // Preserve calendar date for YYYY-MM-DD strings without timezone shift
    const dateOnly = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text);
    const dt = dateOnly
      ? new Date(Number(dateOnly[1]), Number(dateOnly[2]) - 1, Number(dateOnly[3]))
      : new Date(text);
    if (Number.isNaN(dt.getTime())) return text;
    if (withTime) {
      return new Intl.DateTimeFormat(locale, {
        dateStyle: 'medium',
        timeStyle: 'short',
      }).format(dt);
    }
    return new Intl.DateTimeFormat(locale, {
      dateStyle: 'medium',
    }).format(dt);
  } catch {
    return text;
  }
}

export function getEnumLabel(enums, enumName, value) {
  if (!enumName || value === null || value === undefined || value === '') return '';
  const found = (enums || []).find((e) => e && e.name === enumName);
  if (!found || !Array.isArray(found.values)) return String(value);
  const entry = found.values.find((v) => String(v.value) === String(value) || v.name === value);
  return entry ? (entry.label || entry.name || String(value)) : String(value);
}

export function formatFieldValue(field, value, { locale = 'en', enums = [], lookups = {}, yesLabel = 'Yes', noLabel = 'No' } = {}) {
  if (!field) return value === null || value === undefined ? '' : String(value);
  if (field.encrypted) {
    return value ? ENCRYPTED_FIELD_MASK : '';
  }
  if (value === null || value === undefined || value === '') return '';
  switch (field.type) {
    case 'boolean':
      return value === true || value === 1 || value === '1' || value === 'true' ? yesLabel : noLabel;
    case 'enum':
      return getEnumLabel(enums, field.enumName, value);
    case 'reference': {
      const refTable = field.reference?.table;
      const map = refTable ? lookups[refTable] : null;
      if (map && Object.prototype.hasOwnProperty.call(map, value)) {
        return map[value];
      }
      return String(value);
    }
    case 'int':
      return formatIntLocale(value, locale);
    case 'real':
      return formatRealLocale(value, locale, realDecimals(field));
    case 'date':
      return formatDateLocale(value, locale, false);
    case 'datetime':
      return formatDateLocale(value, locale, true);
    default:
      return String(value);
  }
}

/**
 * The record's name for the tab title: the readable value of the table's title field,
 * or '' when there is none. Never the record id.
 */
export function recordTitleText({ table, record, tables = [], lookups = {}, unavailableLabel, ...options }) {
  const field = (table?.fields || []).find((f) => f.name === table.titleField);
  if (!field || field.name === 'id' || field.encrypted) return '';
  if (field.type === 'reference') {
    // Where the other record is named by a reference or its id, its label is only an id.
    const target = tables.find((tb) => tb.name === field.reference?.table);
    const label = target?.fields?.find((f) => f.name === target.titleField);
    if (target?.titleField === 'id' || label?.type === 'reference') return '';
  }
  const value = record?.[field.name];
  const text = formatFieldValue(field, value, { ...options, lookups }).trim();
  // A reference with no label yet, or none at all, would show the other record's id.
  if (field.type === 'reference' && (text === String(value) || text === unavailableLabel)) return '';
  return text;
}

/**
 * Compute exact decimal aggregates for line rows without JS float drift. `fields` is the
 * line table's metadata: it decides how a total is shown.
 */
export function computeAggregates(rows, aggregates = [], locale = 'en', fields = []) {
  const activeRows = (rows || []).filter((r) => !r._delete);
  return (aggregates || []).map((agg) => {
    const fn = agg.fn || 'count';
    if (fn === 'count') {
      return {
        fn,
        field: agg.field || null,
        label: agg.label || null,
        raw: String(activeRows.length),
        formatted: formatIntLocale(activeRows.length, locale),
      };
    }
    const meta = (fields || []).find((f) => f.name === agg.field);
    const isInt = meta?.type === 'int';
    const decimals = realDecimals(meta);
    let sum = '0';
    let count = 0;
    let scale = 2;
    for (const row of activeRows) {
      const parsed = parseDecimal(row[agg.field]);
      if (parsed) {
        sum = addDecimal(sum, parsed);
        count += 1;
        scale = Math.max(scale, parsed.scale);
      }
    }
    if (fn === 'sum') {
      return {
        fn,
        field: agg.field,
        label: agg.label || null,
        raw: sum,
        formatted: isInt ? formatDecimalLocale(sum, locale) : formatRealLocale(sum, locale, decimals),
      };
    }
    // An average is computed, not stored: round it to the precision of what went in.
    const places = decimals ?? (isInt ? 2 : scale);
    const total = parseDecimal(sum);
    const rounded = count > 0
      ? decimalToString({
        value: divideRounded(total.value * (10n ** BigInt(places)), BigInt(count) * (10n ** BigInt(total.scale))),
        scale: places,
      }, { trimTrailingZeros: isInt, minScale: isInt ? 0 : places })
      : '0';
    return {
      fn: 'avg',
      field: agg.field,
      label: agg.label || null,
      raw: count > 0 ? divDecimalByInt(sum, count, 6) : '0',
      formatted: isInt ? formatDecimalLocale(rounded, locale) : formatRealLocale(rounded, locale, decimals),
    };
  });
}
