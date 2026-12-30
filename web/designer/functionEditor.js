/**
 * Designer: the parameters, record table and query of a function.
 */

import { el, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';

const TYPES = ['string', 'text', 'int', 'real', 'boolean', 'date', 'datetime', 'enum', 'reference'];
const OPERATORS = ['=', '!=', '>', '>=', '<', '<=', 'LIKE', 'IN'];

/** Typed text as the value of a field of `type`; text that does not fit stays for the server to name. */
export function typedValue(type, text) {
  const trimmed = String(text).trim();
  if (trimmed === '') return undefined;
  if (['int', 'real', 'enum', 'reference'].includes(type)) {
    return Number.isFinite(Number(trimmed)) ? Number(trimmed) : trimmed;
  }
  if (type === 'boolean') return trimmed === 'true' ? true : trimmed === 'false' ? false : trimmed;
  return text;
}

export function renderFunctionDefinition({ draft, catalog, readOnly, onChange }) {
  const tables = catalog.tables || [];
  const enums = catalog.enums || [];
  const host = el('div', { className: 'form-stack', 'data-testid': 'function-definition' });

  const field = (label, control) => el('label', { className: 'field' }, [el('span', { text: label }), control]);
  const select = (testId, value, options, change, empty) => el('select', {
    className: 'select', disabled: readOnly, 'data-testid': testId,
    onChange: (event) => change(event.target.value),
  }, [
    empty === undefined ? null : el('option', { value: '', text: empty }),
    ...options.map(([option, text]) => el('option', { value: option, text, selected: option === (value || '') })),
  ]);
  const input = (testId, value, change) => {
    const node = el('input', {
      className: 'input', disabled: readOnly, 'data-testid': testId,
      onInput: () => change(node.value),
    });
    node.value = value === undefined || value === null ? '' : String(value);
    return node;
  };
  const check = (testId, value, label, change) => {
    const node = el('input', {
      type: 'checkbox', disabled: readOnly, checked: Boolean(value), 'data-testid': testId,
      onChange: () => change(node.checked),
    });
    return el('label', { className: 'checkbox-row' }, [node, el('span', { text: label })]);
  };
  const set = (target, key, value) => {
    if (value === undefined || value === '' || value === false) delete target[key];
    else target[key] = value;
    onChange();
  };
  const button = (testId, text, click) => (readOnly ? null : el('button', {
    type: 'button', className: 'btn btn-quiet btn-sm', 'data-testid': testId, text, onClick: click,
  }));
  const named = (list) => list.map((item) => [item.name, item.label ? `${item.label} (${item.name})` : item.name]);

  const parameterRow = (parameter, index, redraw) => el('div', { className: 'card form-stack', 'data-testid': `function-param-${index}` }, [
    el('div', { className: 'form-grid' }, [
      field(t('ui.designer.editor.fn.name'), input(`fn-param-name-${index}`, parameter.name, (v) => { parameter.name = v.trim(); onChange(); })),
      field(t('ui.designer.editor.fn.label'), input(`fn-param-label-${index}`, parameter.label, (v) => set(parameter, 'label', v))),
      field(t('ui.designer.editor.fn.type'), select(`fn-param-type-${index}`, parameter.type, TYPES.map((v) => [v, t(`ui.designer.editor.fn.type.${v}`)]), (v) => {
        parameter.type = v;
        delete parameter.enumName;
        delete parameter.table;
        delete parameter.default;
        onChange();
        redraw();
      })),
      parameter.type === 'enum'
        ? field(t('ui.designer.editor.fn.enum'), select(`fn-param-enum-${index}`, parameter.enumName, named(enums), (v) => set(parameter, 'enumName', v), t('ui.common.none')))
        : null,
      parameter.type === 'reference'
        ? field(t('ui.designer.editor.fn.table'), select(`fn-param-table-${index}`, parameter.table, named(tables), (v) => set(parameter, 'table', v), t('ui.common.none')))
        : null,
      field(t('ui.designer.editor.fn.default'), input(`fn-param-default-${index}`, parameter.default, (v) => {
        const value = typedValue(parameter.type, v);
        if (value === undefined) delete parameter.default;
        else parameter.default = value;
        onChange();
      })),
      field(t('ui.designer.editor.fn.help'), input(`fn-param-help-${index}`, parameter.help, (v) => set(parameter, 'help', v))),
    ]),
    el('div', { className: 'row-actions' }, [
      check(`fn-param-required-${index}`, parameter.required, t('ui.designer.editor.fn.required'), (v) => set(parameter, 'required', v)),
      button(`fn-param-remove-${index}`, t('ui.designer.editor.remove'), () => {
        draft.parameters.splice(index, 1);
        if (draft.parameters.length === 0) delete draft.parameters;
        onChange();
        redraw();
      }),
    ]),
  ]);

  const filterRow = (filter, index, redraw) => {
    const source = tables.find((tb) => tb.name === draft.query.table);
    const fields = [{ name: 'id', type: 'int' }, ...(source?.fields || []).filter((f) => !f.encrypted)];
    const type = () => fields.find((f) => f.name === filter.field)?.type || 'string';
    const text = Array.isArray(filter.value) ? filter.value.join(', ') : filter.value;
    return el('div', { className: 'form-grid', 'data-testid': `function-filter-${index}` }, [
      field(t('ui.work.function.field'), select(`fn-filter-field-${index}`, filter.field, named(fields), (v) => { filter.field = v; delete filter.value; onChange(); redraw(); })),
      field(t('ui.work.function.operator'), select(`fn-filter-op-${index}`, filter.op, OPERATORS.map((v) => [v, t(`ui.work.function.op.${v}`)]), (v) => { filter.op = v; delete filter.value; onChange(); redraw(); })),
      field(t('ui.work.function.value'), input(`fn-filter-value-${index}`, text, (v) => {
        const kind = filter.op === 'LIKE' ? 'string' : type();
        let value = typedValue(kind, v);
        if (filter.op === 'IN' && value !== undefined) {
          value = v.split(',').map((one) => typedValue(kind, one.trim())).filter((one) => one !== undefined);
        }
        if (value === undefined) delete filter.value;
        else filter.value = value;
        onChange();
      })),
      el('div', { className: 'row-actions' }, [
        check(`fn-filter-locked-${index}`, filter.locked, t('ui.designer.editor.fn.locked'), (v) => set(filter, 'locked', v)),
        button(`fn-filter-remove-${index}`, t('ui.designer.editor.remove'), () => {
          draft.query.filters.splice(index, 1);
          onChange();
          redraw();
        }),
      ]),
    ]);
  };

  const add = (...nodes) => {
    for (const node of nodes) if (node) host.appendChild(node);
  };
  const redraw = () => {
    clearNode(host);
    const parameters = draft.parameters || [];
    add(
      el('div', { className: 'section-head' }, [
        el('strong', { className: 'section-mini-title', text: t('ui.designer.editor.parameters') }),
        button('function-add-param', t('ui.designer.editor.fn.addParameter'), () => {
          const taken = new Set(parameters.map((p) => p.name));
          let n = 1;
          while (taken.has(`param${n}`)) n += 1;
          draft.parameters = [...parameters, { name: `param${n}`, type: 'string' }];
          onChange();
          redraw();
        }),
      ]),
      ...parameters.map((parameter, index) => parameterRow(parameter, index, redraw)),
      field(t('ui.designer.editor.fn.recordTable'), select('function-record-table', draft.recordTable, named(tables), (v) => set(draft, 'recordTable', v), t('ui.common.none'))),
      field(t('ui.designer.editor.fn.queryTable'), select('function-query-table', draft.query?.table, named(tables), (v) => {
        if (v) draft.query = { table: v, filters: [] };
        else delete draft.query;
        onChange();
        redraw();
      }, t('ui.common.none'))),
    );
    if (draft.query?.table) {
      add(
        ...(draft.query.filters || []).map((filter, index) => filterRow(filter, index, redraw)),
        el('div', { className: 'row-actions' }, [
          button('function-add-filter', t('ui.work.function.addFilter'), () => {
            draft.query.filters = [...(draft.query.filters || []), { field: 'id', op: '=' }];
            onChange();
            redraw();
          }),
        ]),
      );
    }
  };
  redraw();
  return host;
}
