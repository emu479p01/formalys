/**
 * Keyboard-navigable editable Line Grid for header+lines atomic saves (`_fw_lines`).
 *
 * Features:
 *  - Add, copy/duplicate, remove, and undo (per-account/app/form/record)
 *  - Full keyboard editing (Tab, Enter to move/add, ArrowUp/ArrowDown across rows, Escape)
 *  - Exact decimal totals (`count`, `sum`, `avg`) without IEEE-754 floating-point drift
 *  - Never mutates server until the parent record Save commits header + `_fw_lines` together
 */

import { el, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { computeAggregates, editRealLocale, ENCRYPTED_FIELD_MASK, isEncryptedMask } from './format.js';
import { renderFieldControl } from './formRenderer.js';
import { isFieldEditable } from './logic.js';

export function createLineGridController({
  lineConfig,
  lineTable,
  enums = [],
  lookups = {},
  locale = 'en',
  initialRows = [],
  readOnly = false,
  onDirty,
  onSearchLookup,
  appName = '',
  forms = [],
}) {
  const refField = lineConfig?.refField || '';
  const fields = (lineConfig?.fields || [])
    .filter((fn) => fn !== refField)
    .map((fn) => (lineTable?.fields || []).find((f) => f.name === fn))
    .filter((f) => Boolean(f) && !f.hidden);

  let rows = (initialRows || []).map((r) => ({ ...r, _clientKey: `srv-${r.id}` }));
  let nextTempId = 1;
  let undoStack = [];
  let dirty = false;

  const container = el('section', {
    className: 'card work-line-card',
    'data-testid': `line-grid-${lineConfig.table}`,
  });

  function snapshot() {
    undoStack.push(rows.map((r) => ({ ...r })));
    if (undoStack.length > 30) undoStack.shift();
  }

  function markDirty() {
    dirty = true;
    onDirty?.();
  }

  function activeRows() {
    return rows.filter((r) => !r._delete);
  }

  function addRow(template = null) {
    snapshot();
    const blank = {};
    for (const f of fields) {
      if (template && Object.prototype.hasOwnProperty.call(template, f.name) && !f.encrypted) {
        blank[f.name] = template[f.name];
      } else if (f.default !== undefined) {
        blank[f.name] = f.default;
      } else {
        blank[f.name] = f.type === 'boolean' ? false : null;
      }
    }
    blank._clientKey = `new-${nextTempId++}`;
    blank._isNew = true;
    rows.push(blank);
    markDirty();
    render();
    // Focus first input in new row
    requestAnimationFrame(() => {
      const inputs = container.querySelectorAll(`[data-row-key="${blank._clientKey}"] input, [data-row-key="${blank._clientKey}"] select, [data-row-key="${blank._clientKey}"] textarea`);
      inputs[0]?.focus?.();
    });
  }

  function copyRow(row) {
    addRow(row);
  }

  function removeRow(row) {
    snapshot();
    if (row._isNew) {
      rows = rows.filter((r) => r._clientKey !== row._clientKey);
    } else {
      row._delete = true;
    }
    markDirty();
    render();
  }

  function undo() {
    if (undoStack.length === 0) return;
    rows = undoStack.pop();
    markDirty();
    render();
  }

  function setRows(nextRows) {
    rows = (nextRows || []).map((r) => ({ ...r, _clientKey: r.id ? `srv-${r.id}` : `new-${nextTempId++}` }));
    undoStack = [];
    dirty = false;
    render();
  }

  function toPayload() {
    const out = [];
    for (const row of rows) {
      if (row._delete) {
        if (!row._isNew && row.id) {
          out.push({ id: row.id, _delete: true });
        }
        continue;
      }
      const createMode = Boolean(row._isNew || !row.id);
      const item = {};
      if (!createMode) {
        item.id = row.id;
        if (row.sys_version !== undefined) item.sys_version = row.sys_version;
      }
      for (const f of fields) {
        if (!isFieldEditable(f, createMode)) continue;
        if (!Object.prototype.hasOwnProperty.call(row, f.name)) continue;
        const val = row[f.name];
        if (f.encrypted) {
          if (val === ENCRYPTED_FIELD_MASK) continue;
          if (!createMode && (val === null || val === '')) continue;
        }
        item[f.name] = val === '' && (f.type === 'int' || f.type === 'real' || f.type === 'enum' || f.type === 'reference' || f.type === 'date' || f.type === 'datetime')
          ? null
          : val;
      }
      out.push(item);
    }
    return out;
  }

  const totalsHost = el('div', { className: 'line-totals-bar', 'data-testid': `line-totals-${lineConfig.table}` });
  const bodyHost = el('div');

  function renderTotals() {
    clearNode(totalsHost);
    const aggs = lineConfig?.aggregates || [];
    if (aggs.length === 0) return;
    const computed = computeAggregates(rows, aggs, locale, lineTable?.fields);
    for (const item of computed) {
      const fMeta = item.field ? fields.find((f) => f.name === item.field) : null;
      const fnLabel = item.fn === 'count'
        ? t('ui.work.lines.count')
        : item.fn === 'sum'
          ? t('ui.work.lines.sum')
          : t('ui.work.lines.avg');
      const label = item.label || (fMeta ? `${fnLabel}: ${fMeta.label || fMeta.name}` : fnLabel);
      totalsHost.appendChild(
        el('div', { className: 'line-total-chip', 'data-testid': `line-total-${lineConfig.table}-${item.fn}-${item.field || 'all'}` }, [
          el('span', { className: 'line-total-label', text: label }),
          el('strong', {
            className: 'line-total-value mono',
            title: editRealLocale(item.raw, locale),
            text: item.formatted,
          }),
        ]),
      );
    }
  }

  function render() {
    clearNode(container);
    const title = lineConfig?.label || lineTable?.label || lineConfig?.table || t('ui.work.lines.title');
    const toolbarActions = [];
    if (!readOnly) {
      toolbarActions.push(
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          disabled: undoStack.length === 0,
          'data-testid': `line-undo-${lineConfig.table}`,
          text: t('ui.work.lines.undo'),
          onClick: undo,
        }),
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
          'data-testid': `line-add-${lineConfig.table}`,
          text: `+ ${t('ui.work.lines.add')}`,
          onClick: () => addRow(null),
        }),
      );
    }

    container.appendChild(
      el('div', { className: 'line-grid-head' }, [
        el('h2', { className: 'card-title work-group-title', text: title }),
        el('div', { className: 'row-actions' }, toolbarActions),
      ]),
    );

    clearNode(bodyHost);
    const visible = activeRows();
    if (visible.length === 0) {
      bodyHost.appendChild(
        el('p', { className: 'muted-text line-empty-note', text: t('ui.work.lines.empty') }),
      );
    } else {
      const thead = el('thead', null, el('tr', null, [
        ...fields.map((f) => el('th', {
          className: f.type === 'int' || f.type === 'real' ? 'col-num' : null,
          text: f.mandatory ? `${f.label || f.name} *` : (f.label || f.name),
        })),
        !readOnly ? el('th', { className: 'col-actions', text: t('ui.work.list.actions') }) : null,
      ]));

      const tbody = el('tbody', null, visible.map((row, rowIdx) => {
        const createMode = Boolean(row._isNew || !row.id);
        const cells = fields.map((f, colIdx) => {
          const inputId = `line-${lineConfig.table}-${row._clientKey}-${f.name}`;
          const ctrl = renderFieldControl({
            field: f,
            value: row[f.name],
            createMode,
            disabled: readOnly,
            locale,
            enums,
            lookups,
            inputId,
            onChange: (nextVal) => {
              if (f.encrypted && isEncryptedMask(nextVal)) {
                row[f.name] = ENCRYPTED_FIELD_MASK;
              } else {
                row[f.name] = nextVal;
              }
              markDirty();
              renderTotals();
            },
            onSearchLookup,
            appName,
            forms,
          });
          ctrl.addEventListener?.('keydown', (e) => {
            if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
              const targetIdx = e.key === 'ArrowDown' ? rowIdx + 1 : rowIdx - 1;
              if (targetIdx >= 0 && targetIdx < visible.length) {
                const nextKey = visible[targetIdx]._clientKey;
                const target = container.querySelector(`#line-${CSS.escape(lineConfig.table)}-${CSS.escape(nextKey)}-${CSS.escape(f.name)}`);
                if (target) {
                  e.preventDefault();
                  target.focus();
                }
              }
            } else if (e.key === 'Enter' && !e.shiftKey && colIdx === fields.length - 1 && rowIdx === visible.length - 1 && !readOnly) {
              e.preventDefault();
              addRow(null);
            }
          });
          return el('td', { 'data-label': f.label || f.name }, ctrl);
        });

        if (!readOnly) {
          cells.push(
            el('td', { className: 'col-actions', 'data-label': t('ui.work.list.actions') }, [
              el('div', { className: 'row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  'aria-label': t('ui.work.lines.copy'),
                  'data-testid': `line-copy-${lineConfig.table}-${rowIdx}`,
                  text: t('ui.work.lines.copy'),
                  onClick: () => copyRow(row),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  'aria-label': t('ui.work.lines.remove'),
                  'data-testid': `line-remove-${lineConfig.table}-${rowIdx}`,
                  text: t('ui.work.lines.remove'),
                  onClick: () => removeRow(row),
                }),
              ]),
            ]),
          );
        }

        return el('tr', {
          'data-row-key': row._clientKey,
          'data-testid': `line-row-${lineConfig.table}-${rowIdx}`,
        }, cells);
      }));

      bodyHost.appendChild(
        el('div', { className: 'table-scroll' }, [
          el('table', { className: 'data-table line-grid-table' }, [thead, tbody]),
        ]),
      );
    }

    container.appendChild(bodyHost);
    renderTotals();
    container.appendChild(totalsHost);
  }

  render();

  return {
    element: container,
    setRows,
    toPayload,
    isDirty: () => dirty,
    markClean: () => { dirty = false; },
    activeCount: () => activeRows().length,
  };
}
