/**
 * The inputs of one function, shared by the function page and the dialog of a form
 * button. They follow the contract of GET /api/action/{name}; the server checks every
 * value again.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { reportDatetimeValue } from './logic.js';
import { renderFieldControl } from './formRenderer.js';

export const QUERY_OPERATORS = Object.freeze(['=', '!=', '>', '>=', '<', '<=', 'LIKE', 'IN']);

export function loadFunctionContract(name) {
  return api.get(`/api/action/${encodeURIComponent(name)}`);
}

async function searchLookup(table, query) {
  const qs = new URLSearchParams({ lookup: '1', limit: '25', ...(query ? { search: query } : {}) });
  const res = await api.get(`/api/data/${encodeURIComponent(table)}?${qs}`);
  return Array.isArray(res?.data) ? res.data : [];
}

function localDatetime(value) {
  const date = new Date(value);
  if (!value || Number.isNaN(date.getTime())) return '';
  return new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

/** One control for a value of `type`. `read()` gives what to send, `undefined` for empty. */
function valueControl({ type, id, value, enums, enumName, choices, table, name, label, testId }) {
  let current = value === null || value === undefined ? '' : value;
  let control;
  let input;
  let read = () => (String(input.value).trim() === '' ? undefined : input.value);
  if (type === 'yesNo') {
    // A filter value: a choice, so that "no" is as deliberate as "yes". `multiple` for IN.
    const multiple = Array.isArray(value);
    const chosen = [].concat(value ?? '').map(String);
    const option = (key, text) => el('option', { value: key, text, selected: chosen.includes(key) });
    input = el('select', { id, className: 'select', multiple }, [
      multiple ? null : option('', t('ui.work.chooseOption')),
      option('true', t('ui.work.yes')),
      option('false', t('ui.work.no')),
    ]);
    control = input;
    read = () => {
      if (!multiple) return input.value === '' ? undefined : input.value === 'true';
      const picked = Array.from(input.options).filter((o) => o.selected).map((o) => o.value === 'true');
      return picked.length ? picked : undefined;
    };
  } else if (type === 'boolean') {
    input = el('input', { id, type: 'checkbox', checked: current === true || current === 'true' });
    control = input;
    read = () => input.checked;
  } else if (type === 'enum') {
    const values = choices || (enums || []).find((e) => e.name === enumName)?.values || [];
    input = el('select', { id, className: 'select' }, [
      el('option', { value: '', text: t('ui.work.chooseOption') }),
      ...values.map((v) => el('option', {
        value: String(v.value), text: v.label || v.name, selected: String(v.value) === String(current),
      })),
    ]);
    control = input;
    read = () => (input.value === '' ? undefined : Number(input.value));
  } else if (type === 'reference') {
    control = renderFieldControl({
      field: { name, label, type: 'reference', reference: { table } },
      value: current,
      inputId: id,
      onSearchLookup: searchLookup,
      onChange: (chosen) => { current = chosen ?? ''; },
    });
    input = control.querySelector('input');
    // Typing over a chosen record drops the choice until another one is picked.
    input.addEventListener('input', () => { current = ''; });
    read = () => (current === '' ? undefined : Number(current));
  } else if (type === 'text') {
    input = el('textarea', { id, className: 'input', rows: 4 });
    input.value = String(current);
    control = input;
  } else {
    input = el('input', {
      id,
      className: 'input',
      type: type === 'date' ? 'date' : type === 'datetime' ? 'datetime-local' : 'text',
      inputmode: type === 'int' ? 'numeric' : type === 'real' ? 'decimal' : null,
    });
    input.value = type === 'datetime' ? localDatetime(current) : String(current);
    control = input;
    if (type === 'datetime') read = () => reportDatetimeValue(input.value, 'from') || undefined;
    if (type === 'int') {
      read = () => {
        const text = input.value.trim();
        if (!text) return undefined;
        return Number.isSafeInteger(Number(text)) ? Number(text) : text;
      };
    }
  }
  input.setAttribute('data-testid', testId);
  return { control, input, read };
}

function labelled(id, label, control, { required, help, error }) {
  return el('div', { className: 'field' }, [
    el('label', { for: id }, [
      label,
      required ? el('span', { className: 'required-mark', 'aria-hidden': 'true', text: ' *' }) : null,
      required ? el('span', { className: 'sr-only', text: ` (${t('ui.work.required')})` }) : null,
    ]),
    control,
    help ? el('p', { className: 'field-hint', text: help }) : null,
    error,
  ]);
}

function queryBuilder({ query, tables, enums, idPrefix }) {
  const table = (tables || []).find((tb) => tb.name === query.table) || { fields: [] };
  const fields = [
    { name: 'id', type: 'int', label: 'id' },
    ...(table.fields || []).filter((f) => !f.encrypted),
  ];
  const fieldOf = (name) => fields.find((f) => f.name === name) || { name, type: 'string' };
  const rows = [];
  let serial = 0;
  const list = el('div', { className: 'form-stack' });

  const addRow = (filter) => {
    const id = `${idPrefix}-query-${serial++}`;
    const row = { value: null };
    const valueHost = el('div', { className: 'fn-query-value' });
    const fieldSelect = el('select', {
      className: 'select', 'aria-label': t('ui.work.function.field'), 'data-testid': 'query-field',
    }, fields.map((f) => el('option', {
      value: f.name, text: f.label || f.name, selected: f.name === filter.field,
    })));
    const opSelect = el('select', {
      className: 'select', 'aria-label': t('ui.work.function.operator'), 'data-testid': 'query-op',
    }, QUERY_OPERATORS.map((op) => el('option', {
      value: op, text: t(`ui.work.function.op.${op}`), selected: op === filter.op,
    })));
    const build = (value) => {
      const field = fieldOf(fieldSelect.value);
      const op = opSelect.value;
      // A list and a pattern are typed as text; yes and no are chosen.
      const yesNo = field.type === 'boolean' && op !== 'LIKE';
      const type = yesNo ? 'yesNo' : op === 'IN' || op === 'LIKE' || field.type === 'text' ? 'string' : field.type;
      const list = yesNo && op === 'IN';
      row.value = valueControl({
        type,
        id,
        value: list ? [].concat(value ?? []) : Array.isArray(value) ? value.join(', ') : value,
        enums,
        enumName: field.enumName,
        table: field.reference?.table,
        name: field.name,
        label: field.label || field.name,
        testId: 'query-value',
      });
      row.value.input.setAttribute('aria-label', t('ui.work.function.value'));
      row.label = field.label || field.name;
      row.error = el('p', { id: `${id}-error`, className: 'field-error', hidden: true });
      clearNode(valueHost);
      valueHost.appendChild(row.value.control);
      valueHost.appendChild(row.error);
      const { error } = row;
      row.value.input.addEventListener('input', () => { error.hidden = true; });
    };
    fieldSelect.addEventListener('change', () => build(''));
    opSelect.addEventListener('change', () => build(''));
    build(filter.value);
    row.node = el('div', { className: 'fn-query-row', 'data-testid': 'query-row' }, [
      fieldSelect,
      opSelect,
      valueHost,
      el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        'data-testid': 'query-remove',
        'aria-label': t('ui.work.function.removeFilter'),
        text: '✕',
        onClick: () => {
          rows.splice(rows.indexOf(row), 1);
          row.node.remove();
          addBtn.focus();
        },
      }),
    ]);
    // `undefined` marks a row that cannot be sent; `null` an empty one.
    row.read = () => {
      const op = opSelect.value;
      let value = row.value.read();
      const { control, input } = row.value;
      const typed = value === undefined && control !== input && input.value.trim();
      row.error.hidden = !typed;
      row.error.textContent = typed ? t('ui.work.report.paramPickRecord', { label: row.label }) : '';
      if (typed) {
        input.focus();
        return undefined;
      }
      if (value === undefined) return null;
      if (op === 'IN' && !Array.isArray(value)) {
        value = String(value).split(',').map((v) => v.trim()).filter(Boolean);
      }
      return { field: fieldSelect.value, op, value };
    };
    rows.push(row);
    list.appendChild(row.node);
  };

  const locked = (query.filters || []).filter((f) => f.locked);
  const shown = (value, field) => {
    const items = (enums || []).find((e) => e.name === field.enumName)?.values || [];
    return [].concat(value ?? '').map((one) => {
      if (field.type === 'boolean') return t(one === true || one === 1 ? 'ui.work.yes' : 'ui.work.no');
      return items.find((v) => v.value === one)?.label || String(one);
    }).join(', ');
  };
  for (const filter of query.filters || []) {
    if (!filter.locked) addRow(filter);
  }
  const addBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'query-add',
    text: t('ui.work.function.addFilter'),
    onClick: () => {
      addRow({ field: fields[0].name, op: '=', value: '' });
      rows[rows.length - 1].node.querySelector('select').focus();
    },
  });
  return {
    node: el('fieldset', { className: 'fn-query', 'data-testid': 'function-query' }, [
      el('legend', { text: t('ui.work.function.filters') }),
      ...locked.map((filter) => {
        const field = fieldOf(filter.field);
        return el('p', { className: 'muted-text', 'data-testid': 'query-locked' }, [
          `${field.label || field.name} ${t(`ui.work.function.op.${filter.op}`)} ${shown(filter.value, field)} `,
          el('span', { className: 'field-hint', text: `(${t('ui.work.function.locked')})` }),
        ]);
      }),
      list,
      el('div', { className: 'row-actions' }, [addBtn]),
    ]),
    read: () => {
      const filters = rows.map((row) => row.read());
      return filters.includes(undefined) ? null : { filters: filters.filter(Boolean) };
    },
  };
}

function safeUuid() {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const h = [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

/**
 * The inputs of `contract`. With `recordId` the record is already known (a form button);
 * without it a function that works on a record asks for one.
 */
export function createFunctionInputs({ contract, tables = [], enums = [], recordId = null, idPrefix = 'fn' }) {
  const node = el('div', { className: 'form-stack' });
  const items = [];
  const add = (name, label, type, options) => {
    const id = `${idPrefix}-param-${name}`;
    const built = valueControl({ ...options, type, id, name, label, enums, testId: `action-param-${name}` });
    const error = el('p', { id: `${id}-error`, className: 'field-error', hidden: true });
    if (options.required) built.input.setAttribute('aria-required', 'true');
    // The mark goes as soon as the person works on the field.
    built.input.addEventListener('input', () => {
      error.hidden = true;
      built.input.classList.remove('is-invalid');
      built.input.removeAttribute('aria-invalid');
    });
    node.appendChild(type === 'boolean'
      ? el('div', { className: 'field' }, [
        el('label', { className: 'checkbox-row', for: id }, [built.control, el('span', { text: label })]),
        options.help ? el('p', { className: 'field-hint', text: options.help }) : null,
      ])
      : labelled(id, label, built.control, { required: options.required, help: options.help, error }));
    items.push({ name, label, required: options.required, error, ...built });
  };

  const image = contract.imageInput || null;
  const parameters = contract.parameters || [];
  if (recordId === null && contract.recordTable) {
    const table = tables.find((tb) => tb.name === contract.recordTable);
    add('recordId', table?.label || contract.recordTable, 'reference', { table: contract.recordTable, required: true });
  } else if (recordId === null && image && !parameters.some((p) => p.name === image.recordIdArgument)) {
    add(image.recordIdArgument, t('ui.work.function.recordId'), 'int', { required: true });
  }
  for (const p of parameters) {
    add(p.name, p.label || p.name, p.type, {
      value: p.default, required: p.required === true && p.type !== 'boolean', help: p.help,
      enumName: p.enumName, table: p.table, choices: p.values,
    });
  }
  const query = contract.query
    ? queryBuilder({ query: contract.query, tables, enums, idPrefix })
    : null;
  if (query) node.appendChild(query.node);

  let fileInput = null;
  if (image) {
    const id = `${idPrefix}-images`;
    fileInput = el('input', {
      id, type: 'file', className: 'input', accept: 'image/jpeg,image/png,image/webp',
      multiple: Boolean(image.multiple), 'data-testid': 'action-image-input',
    });
    node.appendChild(labelled(id, t('ui.work.part2.actionImagesLabel'), fileInput, {}));
  }
  if (node.childNodes.length === 0) {
    node.appendChild(el('p', { className: 'muted-text', text: t('ui.work.part2.actionNoParams') }));
  }

  /** The arguments to send, or `null` after marking what has to be filled in first. */
  const read = () => {
    const body = {};
    let first = null;
    for (const item of items) {
      const value = item.read();
      const typed = value === undefined && item.control !== item.input && item.input.value.trim();
      let message = '';
      if (typed) message = t('ui.work.report.paramPickRecord', { label: item.label });
      else if (value === undefined && item.required) message = t('ui.work.validation.required', { label: item.label });
      item.error.hidden = !message;
      item.error.textContent = message;
      item.input.classList.toggle('is-invalid', Boolean(message));
      if (message) {
        item.input.setAttribute('aria-invalid', 'true');
        item.input.setAttribute('aria-describedby', item.error.id);
        first ||= item;
      } else {
        item.input.removeAttribute('aria-invalid');
      }
      if (value !== undefined) body[item.name] = value;
    }
    if (first) {
      first.input.focus();
      return null;
    }
    if (query) {
      const chosen = query.read();
      if (!chosen) return null;
      body.query = chosen;
    }
    return body;
  };

  /** Uploads the chosen images, then runs the function. */
  const run = async (body) => {
    const files = Array.from(fileInput?.files || []);
    if (files.length > 0) {
      const record = body[image.recordIdArgument] ?? body.recordId;
      const attachmentIds = [];
      for (const file of files) {
        const form = new FormData();
        form.append('file', file);
        const uploaded = await api.postForm(
          `/api/attachments/${encodeURIComponent(image.table)}/${encodeURIComponent(record)}/file?function=${encodeURIComponent(contract.name)}&uploadId=${encodeURIComponent(safeUuid())}`,
          form,
        );
        if (uploaded?.id) attachmentIds.push(uploaded.id);
      }
      body = { ...body, [image.recordIdArgument]: record, attachmentIds };
    }
    return api.post(`/api/action/${encodeURIComponent(contract.name)}`, body);
  };

  return { node, read, run, first: () => node.querySelector('input, select, textarea, button') };
}

/**
 * What a function returned, closed behind "View details". `display` is the action's
 * `resultDisplay`: hidden, expandable (when absent) or expanded. Null when there is
 * nothing to show.
 */
export function renderFunctionResult(result, display) {
  // The server answers {"ok":true} for a function that returns nothing.
  const empty = result === null || result === undefined || result === ''
    || (typeof result === 'object' && (Object.keys(result).length === 0
      || (result.ok === true && Object.keys(result).length === 1)));
  if (empty || display === 'hidden') return null;
  return el('details', { className: 'panel-details action-result', open: display === 'expanded', 'data-testid': 'action-result' }, [
    el('summary', { text: t('ui.work.part2.actionViewDetails') }),
    el('pre', { className: 'mono', text: typeof result === 'string' ? result : JSON.stringify(result, null, 2) }),
  ]);
}

/** The success message of a finished function, with what it returned. */
export function functionDoneNodes(result, display) {
  return [
    renderBanner({ type: 'success', text: t('ui.work.part2.actionDone') }),
    renderFunctionResult(result, display),
  ].filter(Boolean);
}

/** Why a run failed, in the words the person can act on. */
export function functionErrorBanner(error) {
  const refused = error instanceof ApiError && (error.status === 403 || error.status === 404);
  return renderBanner({
    type: 'error',
    text: refused ? t('ui.work.part2.actionRefused') : error instanceof ApiError ? error.message : String(error),
  });
}
