/**
 * Pure business logic helpers for Work screens:
 *  - Validation with field-level messages
 *  - Exact writable payload builder (never sends unchanged encrypted mask, attaches _fw_lines)
 *  - Optimistic conflict comparison and resolution (no silent overwrite)
 *  - Per-account/app/form draft reference storage
 *  - Typed filter operators and query parameter builder
 *  - Delete impact explanation (restrict, cascade, setNull)
 *  - Plain-language history entry formatting
 */

import {
  ENCRYPTED_FIELD_MASK,
  isEncryptedMask,
  parseDecimalLocale,
  parseIntLocale,
  formatFieldValue,
} from './format.js';

export const SYSTEM_FIELDS = new Set([
  'id',
  'createdAt',
  'createdBy',
  'modifiedAt',
  'modifiedBy',
  'sys_version',
  'sys_createdAt',
  'sys_createdBy',
  'sys_modifiedAt',
  'sys_modifiedBy',
  'FW_RowVersion',
]);

export function isFieldEditable(field, createMode) {
  if (!field) return false;
  if (SYSTEM_FIELDS.has(field.name)) return false;
  if (field.readOnly) return false;
  if (createMode) return field.allowEditOnCreate !== false;
  return field.allowEdit !== false;
}

export function visibleFormGroups(form, table) {
  if (!table) return [];
  const rawGroups = Array.isArray(form?.groups) && form.groups.length > 0
    ? form.groups
    : [{
        id: 'default',
        label: '',
        fields: (table.fields || [])
          .filter((f) => !SYSTEM_FIELDS.has(f.name) && !f.hidden)
          .map((f) => f.name),
      }];
  return rawGroups
    .filter((g) => g && !g.hidden)
    .map((g, idx) => ({
      id: g.id || `group-${idx}`,
      label: g.label || '',
      fields: (g.fields || [])
        .map((fn) => (table.fields || []).find((f) => f.name === fn))
        .filter((f) => Boolean(f) && !f.hidden),
    }));
}

/**
 * The columns of a list form, before the person picks among them. A form that names no
 * list fields and no fields in its groups shows every table field except the system fields.
 */
export function listColumns(form, table) {
  const fields = table?.fields || [];
  let names = Array.isArray(form?.listFields) && form.listFields.length > 0
    ? form.listFields
    : (form?.groups || []).flatMap((g) => g.fields || []).slice(0, 5);
  if (names.length === 0) {
    names = fields.filter((f) => !SYSTEM_FIELDS.has(f.name)).map((f) => f.name);
  }
  return names
    .map((fn) => fields.find((f) => f.name === fn))
    .filter((f) => Boolean(f) && !f.hidden);
}

/** The query key the report route expects for a declared parameter. */
export function reportParameterKey(parameter) {
  return `param.${parameter.field}.${parameter.operator ?? 'eq'}`;
}

export function isDatetimeParameter(parameter, field) {
  return field ? field.type === 'datetime' : /^(sys_)?(created|modified)At$/.test(parameter.field);
}

/**
 * A local date and time as the UTC text the server stores and compares. `to` includes the
 * whole minute that was chosen.
 */
export function reportDatetimeValue(local, operator) {
  const time = local ? new Date(local).getTime() : NaN;
  if (Number.isNaN(time)) return '';
  return new Date(operator === 'to' ? time + 59_999 : time).toISOString();
}

/** Query string for the declared report parameters, and the required keys without a value. */
export function buildReportQuery(parameters, values = {}) {
  const query = new URLSearchParams();
  const missing = [];
  for (const parameter of parameters || []) {
    const key = reportParameterKey(parameter);
    const value = String(values[key] ?? '');
    if (value !== '') query.set(key, value);
    else if (parameter.required === true && !missing.includes(key)) missing.push(key);
  }
  return { query: query.toString(), missing };
}

export function validateRecord({ table, record, createMode, locale = 'en', t }) {
  const errors = [];
  if (!table) return { errors };
  for (const field of table.fields || []) {
    if (SYSTEM_FIELDS.has(field.name)) continue;
    if (field.readOnly) continue;
    if (!isFieldEditable(field, createMode)) continue;
    const raw = record ? record[field.name] : undefined;
    const label = field.label || field.name;

    if (field.encrypted && isEncryptedMask(raw)) {
      if (createMode) {
        errors.push({ field: field.name, label, message: t('ui.work.validation.required', { label }) });
      }
      continue;
    }

    const empty = raw === undefined || raw === null || raw === '';
    if (field.mandatory && empty) {
      errors.push({ field: field.name, label, message: t('ui.work.validation.required', { label }) });
      continue;
    }
    if (empty) continue;

    if (field.type === 'int') {
      if (typeof raw === 'number' && !Number.isInteger(raw)) {
        errors.push({ field: field.name, label, message: t('ui.work.validation.integer', { label }) });
      } else if (typeof raw === 'string' && parseIntLocale(raw, locale) === null) {
        errors.push({ field: field.name, label, message: t('ui.work.validation.integer', { label }) });
      }
    } else if (field.type === 'real') {
      if (typeof raw === 'string' && parseDecimalLocale(raw, locale) === null) {
        errors.push({ field: field.name, label, message: t('ui.work.validation.decimal', { label }) });
      }
    } else if (field.type === 'string' && field.maxLength && String(raw).length > field.maxLength) {
      errors.push({
        field: field.name,
        label,
        message: t('ui.work.validation.maxLength', { label, max: field.maxLength }),
      });
    }
  }
  return { errors };
}

/**
 * Build payload for POST / PATCH / draft save.
 * Never sends unchanged encrypted mask back to the server.
 * Attaches `sys_version` on update and `_fw_lines` when provided.
 */
export function buildWritablePayload({ table, record, createMode, sysVersion = null, linesPayload = null }) {
  const payload = {};
  if (!table || !record) return payload;

  for (const field of table.fields || []) {
    if (!isFieldEditable(field, createMode)) continue;
    if (!Object.prototype.hasOwnProperty.call(record, field.name)) continue;
    const val = record[field.name];
    if (field.encrypted) {
      if (val === ENCRYPTED_FIELD_MASK) continue;
      if (!createMode && (val === null || val === '')) continue;
    }
    payload[field.name] = val === '' && (field.type === 'int' || field.type === 'real' || field.type === 'enum' || field.type === 'reference' || field.type === 'date' || field.type === 'datetime')
      ? null
      : val;
  }

  if (!createMode) {
    const ver = sysVersion ?? record.sys_version;
    if (ver !== undefined && ver !== null) {
      payload.sys_version = ver;
    }
  }

  if (linesPayload && Object.keys(linesPayload).length > 0) {
    payload._fw_lines = linesPayload;
  }

  return payload;
}

function valuesEqual(a, b) {
  if (a === b) return true;
  if ((a === null || a === undefined || a === '') && (b === null || b === undefined || b === '')) return true;
  return String(a) === String(b);
}

/**
 * Compare base (loaded), local (edited), and server (latest) records for conflict resolution.
 */
export function buildConflictEntries({ table, baseRecord = {}, localRecord = {}, serverRecord = {} }) {
  const entries = [];
  for (const field of table?.fields || []) {
    if (SYSTEM_FIELDS.has(field.name)) continue;
    if (field.readOnly) continue;
    const baseValue = baseRecord[field.name];
    const localValue = localRecord[field.name];
    const serverValue = serverRecord[field.name];
    const localChanged = !valuesEqual(baseValue, localValue);
    const serverChanged = !valuesEqual(baseValue, serverValue);
    if (!localChanged && !serverChanged) continue;
    const differs = !valuesEqual(localValue, serverValue);
    if (!differs) continue;
    entries.push({
      field: field.name,
      label: field.label || field.name,
      fieldMeta: field,
      baseValue,
      localValue,
      serverValue,
      localChanged,
      serverChanged,
      // Default to server when only server changed; otherwise let user decide (preselect local if only local changed)
      defaultChoice: serverChanged && !localChanged ? 'server' : 'local',
    });
  }
  return entries;
}

/**
 * Apply per-field conflict choices onto a fresh record based on the latest serverRecord.
 */
export function resolveConflictRecord({ table, serverRecord = {}, localRecord = {}, choices = {} }) {
  const merged = { ...serverRecord };
  for (const field of table?.fields || []) {
    if (SYSTEM_FIELDS.has(field.name)) continue;
    const choice = choices[field.name];
    if (choice === 'local') {
      const localVal = localRecord[field.name];
      if (field.encrypted && isEncryptedMask(localVal)) {
        merged[field.name] = serverRecord[field.name];
      } else {
        merged[field.name] = localVal;
      }
    }
  }
  if (serverRecord.sys_version !== undefined) {
    merged.sys_version = serverRecord.sys_version;
  }
  return merged;
}

// Draft metadata stored in ScopedStateStore (partitioned by account + app + form + record)
// Server keeps the encrypted snapshot; local scope only remembers the token + offer state for return.
export function saveDraftRef(scoped, { app, form, recordId = 'new', token, expiresAt, table, values }) {
  if (!scoped) return;
  scoped.set(
    { app, model: 'work-draft', object: `${form}:${recordId}` },
    { token, expiresAt, table, values, savedAt: new Date().toISOString() },
  );
}

export function loadDraftRef(scoped, { app, form, recordId = 'new' }) {
  if (!scoped) return null;
  const entry = scoped.get({ app, model: 'work-draft', object: `${form}:${recordId}` }, null);
  if (!entry) return null;
  if (entry.expiresAt && Date.parse(entry.expiresAt) <= Date.now()) {
    scoped.delete({ app, model: 'work-draft', object: `${form}:${recordId}` });
    return null;
  }
  return entry;
}

export function clearDraftRef(scoped, { app, form, recordId = 'new' }) {
  if (!scoped) return;
  scoped.delete({ app, model: 'work-draft', object: `${form}:${recordId}` });
}

export function filterOperatorsForField(field) {
  if (!field || field.encrypted) return [];
  switch (field.type) {
    case 'string':
      return ['contains', 'eq', 'ne'];
    case 'int':
    case 'real':
    case 'date':
    case 'datetime':
      return ['eq', 'ne', 'gt', 'gte', 'lt', 'lte'];
    case 'boolean':
    case 'enum':
    case 'reference':
      return ['eq', 'ne'];
    default:
      return ['eq'];
  }
}

export function buildListParams({
  limit = 25,
  offset = 0,
  sortKey = 'id',
  sortDir = 'desc',
  search = '',
  fieldFilters = [],
} = {}) {
  const params = {
    limit: String(limit),
    offset: String(offset),
    sort: `${sortKey}:${sortDir}`,
  };
  if (search && search.trim()) {
    params.search = search.trim();
  }
  for (const f of fieldFilters || []) {
    if (!f || !f.field || f.value === undefined || f.value === null || f.value === '') continue;
    const op = f.operator || 'eq';
    params[`filter.${f.field}.${op}`] = String(f.value);
  }
  return params;
}

/** The conditions with `condition` added: it replaces one with the same field and operator. */
export function withCondition(conditions, condition) {
  const same = (c) => c.field === condition.field && c.operator === condition.operator;
  return conditions.some(same)
    ? conditions.map((c) => (same(c) ? condition : c))
    : [...conditions, condition];
}

/**
 * The list state in a saved filter, which is stored as list parameters. Conditions on
 * fields that are no longer in the table are left out, and a sort on a field that cannot
 * be sorted gives the default sort.
 */
export function readSavedQuery(stored, fields = []) {
  const query = (typeof stored === 'string' ? JSON.parse(stored) : stored) || {};
  let [sortKey, sortDir = ''] = String(query.sort || '').split(':');
  if (sortKey && sortKey !== 'id' && !fields.some((f) => f.name === sortKey && !f.encrypted)) {
    [sortKey, sortDir] = ['id', 'desc'];
  }
  const fieldFilters = [];
  for (const [key, value] of Object.entries(query)) {
    const [, field, operator] = /^filter\.(.+)\.([^.]+)$/.exec(key) || [];
    if (field && fields.some((f) => f.name === field)) {
      fieldFilters.push({ field, operator, value: String(value) });
    }
  }
  return { search: String(query.search || ''), sortKey, sortDir, fieldFilters };
}

/**
 * Explain in plain words what child tables reference this table and what delete will do.
 */
export function describeDeleteImpact({ table, tables = [] }) {
  const blockedBy = [];
  const cascades = [];
  const clears = [];
  if (!table) return { blockedBy, cascades, clears };

  for (const child of tables || []) {
    for (const field of child.fields || []) {
      if (field.type !== 'reference' || field.reference?.table !== table.name) continue;
      const entry = {
        table: child.name,
        tableLabel: child.label || child.name,
        field: field.name,
        fieldLabel: field.label || field.name,
      };
      const onDelete = field.reference?.onDelete || 'restrict';
      if (onDelete === 'cascade') cascades.push(entry);
      else if (onDelete === 'setNull') clears.push(entry);
      else blockedBy.push(entry);
    }
  }
  return { blockedBy, cascades, clears };
}

/**
 * Describe a single history entry in plain language.
 */
export function describeHistoryEntry(entry, { table, enums = [], locale = 'en', t }) {
  const action = String(entry?.action || entry?.op || 'update').toLowerCase();
  const actor = entry?.actor || entry?.modifiedBy || entry?.createdBy || entry?.email || t('ui.common.unknown');
  const at = entry?.at || entry?.modifiedAt || entry?.createdAt || entry?.timestamp || '';
  const verbKey =
    action === 'insert' || action === 'create'
      ? 'ui.work.history.created'
      : action === 'delete'
        ? 'ui.work.history.deleted'
        : 'ui.work.history.updated';
  const summary = t(verbKey, { actor });

  const changes = [];
  if (Array.isArray(entry?.changes)) {
    for (const ch of entry.changes) {
      const fMeta = table?.fields?.find((f) => f.name === ch.field);
      const label = fMeta?.label || ch.field;
      const fromText = fMeta?.encrypted ? ENCRYPTED_FIELD_MASK : formatFieldValue(fMeta, ch.from, { locale, enums });
      const toText = fMeta?.encrypted ? ENCRYPTED_FIELD_MASK : formatFieldValue(fMeta, ch.to, { locale, enums });
      changes.push({ label, from: fromText, to: toText });
    }
  }
  return { summary, actor, at, changes };
}

/**
 * Resolve display labels for only the reference IDs actually present in `rows`
 * in batched requests via `GET /api/data/{table}?lookup=1&ids=1,2,3` (max 200
 * IDs per request). Missing or disallowed IDs are omitted by the server and
 * stored as `unavailableLabel` (neutral text) rather than a raw technical ID.
 *
 * `sources` (`[{ table, rows }]`) gathers several tables' rows into one request
 * per referenced table. With `showIdFirst` an ID stands for itself until
 * the server answers, so it is asked for once.
 */
export async function resolveLookupLabels({
  api,
  table,
  rows = [],
  sources = [{ table, rows }],
  lookups = {},
  unavailableLabel = 'Record unavailable',
  showIdFirst = false,
}) {
  const missingByTable = new Map();
  for (const source of sources) {
    const refFields = (source.table?.fields || []).filter((f) => f.type === 'reference' && f.reference?.table);
    for (const field of refFields) {
      const rt = field.reference.table;
      if (!lookups[rt]) lookups[rt] = {};
      for (const row of source.rows || []) {
        const idVal = row?.[field.name];
        if (idVal === null || idVal === undefined || idVal === '') continue;
        if (Object.prototype.hasOwnProperty.call(lookups[rt], idVal)) continue;
        if (!missingByTable.has(rt)) missingByTable.set(rt, new Set());
        missingByTable.get(rt).add(String(idVal));
      }
    }
  }

  const tasks = [];
  for (const [rt, idSet] of missingByTable.entries()) {
    const allIds = [...idSet].filter((idStr) => /^\d+$/.test(idStr) && Number(idStr) > 0);
    // Mark non-numeric / invalid IDs unavailable without hitting the server
    for (const idStr of idSet) {
      if (!allIds.includes(idStr)) lookups[rt][idStr] = unavailableLabel;
    }
    if (showIdFirst) {
      for (const idStr of allIds) lookups[rt][idStr] = idStr;
    }
    for (let i = 0; i < allIds.length; i += 200) {
      const chunk = allIds.slice(i, i + 200);
      tasks.push(
        (async () => {
          try {
            const qs = new URLSearchParams({
              lookup: '1',
              ids: chunk.join(','),
            }).toString();
            const res = await api.get(`/api/data/${encodeURIComponent(rt)}?${qs}`);
            const hits = Array.isArray(res?.data) ? res.data : [];
            const byId = new Map();
            for (const hit of hits) {
              const key = String(hit?.id ?? '');
              const display = typeof hit?.display === 'string' ? hit.display.trim() : '';
              if (key && display) byId.set(key, display);
            }
            for (const idStr of chunk) {
              lookups[rt][idStr] = byId.get(idStr) || unavailableLabel;
            }
          } catch {
            for (const idStr of chunk) {
              lookups[rt][idStr] = unavailableLabel;
            }
          }
        })(),
      );
    }
  }

  await Promise.all(tasks);
  return lookups;
}

/**
 * Where each chosen column goes in a phone row. Metadata and column order decide:
 * the title field, then a number that is not an id as the amount, a choice as the
 * status, and the next two on the second line. The rest are in the row's details.
 */
export function phoneRowFields(cols = [], table = null) {
  const key = cols.find((f) => f.name === table?.titleField) || cols[0] || null;
  const rest = cols.filter((f) => f !== key);
  const isId = (f) => Boolean(f.reference) || /^id$|_id$|[a-z]Id$/.test(f.name);
  const amount = rest.find((f) => (f.type === 'real' || f.type === 'int') && !isId(f)) || null;
  const status = rest.find((f) => f.type === 'enum') || null;
  const sub = rest.filter((f) => f !== amount && f !== status).slice(0, 2);
  return { key, amount, status, sub };
}
