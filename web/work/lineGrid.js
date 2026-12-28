/**
 * Keyboard-navigable editable Line Grid for header+lines atomic saves (`_fw_lines`).
 *
 * Features:
 *  - Add, copy/duplicate, remove, and undo (per-account/app/form/record)
 *  - Full keyboard editing (Tab, Enter to move/add, ArrowUp/ArrowDown across rows, Escape)
 *  - Exact decimal totals (`count`, `sum`, `avg`) without IEEE-754 floating-point drift
 *  - Never mutates server until the parent record Save commits header + `_fw_lines` together
 */

import { el, clearNode, openModal, isPhone, onPhoneChange } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { computeAggregates, editRealLocale, formatFieldValue, ENCRYPTED_FIELD_MASK, isEncryptedMask } from './format.js';
import { renderFieldControl } from './formRenderer.js';
import { isFieldEditable, phoneRowFields } from './logic.js';

/** Column widths in pixels by field type: the least a value stays readable in, and the first width. */
const COLUMN_WIDTHS = {
  string: [140, 180],
  multiline: [180, 240],
  int: [80, 100],
  real: [100, 130],
  boolean: [90, 100],
  enum: [120, 150],
  date: [150, 160],
  datetime: [210, 220],
  reference: [180, 220],
  encrypted: [160, 200],
};
const MAX_COLUMN_WIDTH = 640;

export function columnWidths(field) {
  const kind = field.encrypted ? 'encrypted' : field.multiline ? 'multiline' : field.type;
  const [min, initial] = COLUMN_WIDTHS[kind] || COLUMN_WIDTHS.string;
  return { min, initial };
}

function loadWidths(key) {
  try {
    const stored = JSON.parse(localStorage.getItem(key) || '{}');
    return stored && typeof stored === 'object' ? stored : {};
  } catch {
    return {};
  }
}

function saveWidths(key, widths) {
  try {
    localStorage.setItem(key, JSON.stringify(widths));
  } catch {
    /* private window or full storage: the widths last until the page is left */
  }
}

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
  // Where this person's column widths are kept; null keeps them for this page only.
  storageKey = null,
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
  const widths = storageKey ? loadWidths(storageKey) : {};
  // Closes the line panel, when one is open.
  let closePanel = null;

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

  function addRow(template = null, { focus = true } = {}) {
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
    if (!focus) return blank._clientKey;
    // A phone shows no inputs in the list: the new line opens in its panel.
    if (isPhone()) {
      openLinePanel(blank._clientKey);
      return blank._clientKey;
    }
    // Focus first input in new row
    requestAnimationFrame(() => {
      const inputs = container.querySelectorAll(`[data-row-key="${blank._clientKey}"] input, [data-row-key="${blank._clientKey}"] select, [data-row-key="${blank._clientKey}"] textarea`);
      inputs[0]?.focus?.();
    });
    return blank._clientKey;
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

  function lineControl(row, field, inputId, compact = false) {
    return renderFieldControl({
      compact,
      field,
      value: row[field.name],
      createMode: Boolean(row._isNew || !row.id),
      disabled: readOnly,
      locale,
      enums,
      lookups,
      inputId,
      onChange: (nextVal) => {
        if (field.encrypted && isEncryptedMask(nextVal)) {
          row[field.name] = ENCRYPTED_FIELD_MASK;
        } else {
          row[field.name] = nextVal;
        }
        markDirty();
        renderTotals();
      },
      onSearchLookup,
      appName,
      forms,
    });
  }

  const widthOf = (field) => {
    const { min, initial } = columnWidths(field);
    const stored = Number(widths[field.name]);
    return Number.isFinite(stored) && stored > 0
      ? Math.min(MAX_COLUMN_WIDTH, Math.max(min, stored))
      : initial;
  };

  /** A column's drag handle, which the keyboard moves too. */
  function resizeHandle(field, col) {
    const { min } = columnWidths(field);
    const handle = el('span', {
      className: 'col-resize-handle',
      role: 'separator',
      tabindex: '0',
      'aria-orientation': 'vertical',
      'aria-valuemin': min,
      'aria-valuemax': MAX_COLUMN_WIDTH,
      'aria-label': t('ui.work.lines.resize', { column: field.label || field.name }),
      'data-testid': `col-resize-${lineConfig.table}-${field.name}`,
    });
    const apply = (width) => {
      const next = Math.round(Math.min(MAX_COLUMN_WIDTH, Math.max(min, width)));
      widths[field.name] = next;
      col.style.width = `${next}px`;
      handle.setAttribute('aria-valuenow', String(next));
    };
    const keep = () => {
      if (storageKey) saveWidths(storageKey, widths);
    };
    const reset = () => {
      delete widths[field.name];
      col.style.width = `${widthOf(field)}px`;
      handle.setAttribute('aria-valuenow', String(widthOf(field)));
      keep();
    };
    handle.setAttribute('aria-valuenow', String(widthOf(field)));
    handle.addEventListener('keydown', (e) => {
      const step = e.shiftKey ? 24 : 8;
      if (e.key === 'ArrowLeft') apply(widthOf(field) - step);
      else if (e.key === 'ArrowRight') apply(widthOf(field) + step);
      else if (e.key === 'Home') apply(min);
      else if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        reset();
        return;
      } else return;
      e.preventDefault();
      keep();
    });
    handle.addEventListener('dblclick', reset);
    handle.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      const from = e.clientX;
      const start = handle.parentNode.getBoundingClientRect().width;
      const move = (ev) => apply(start + ev.clientX - from);
      const stop = () => {
        handle.removeEventListener('pointermove', move);
        handle.removeEventListener('pointerup', stop);
        handle.removeEventListener('pointercancel', stop);
        keep();
      };
      handle.setPointerCapture?.(e.pointerId);
      handle.addEventListener('pointermove', move);
      handle.addEventListener('pointerup', stop);
      handle.addEventListener('pointercancel', stop);
    });
    return handle;
  }

  /** Scrolls sideways until the focused cell is clear of the two pinned columns. */
  function keepCellClear(scroller, cell) {
    const row = cell?.parentNode;
    if (!row || cell === row.firstElementChild || cell === row.lastElementChild) return;
    const left = row.firstElementChild.getBoundingClientRect().right;
    const right = row.lastElementChild.getBoundingClientRect().left;
    const box = cell.getBoundingClientRect();
    if (box.left < left) scroller.scrollLeft -= left - box.left;
    else if (box.right > right) scroller.scrollLeft += Math.min(box.right - right, box.left - left);
  }

  /** A side panel to read and edit one whole line, with the grid's own controls. */
  function openLinePanel(rowKey) {
    let key = rowKey;
    let leaving = false;
    let close = () => {};
    const position = el('p', { className: 'muted-text', 'aria-live': 'polite', 'data-testid': 'line-panel-position' });
    const body = el('div', { className: 'form-stack', 'data-testid': `line-panel-${lineConfig.table}` });
    const keys = () => activeRows().map((r) => r._clientKey);
    const prevBtn = el('button', {
      type: 'button',
      className: 'btn',
      'data-testid': 'line-panel-prev',
      text: t('ui.work.lines.previous'),
      onClick: () => step(-1),
    });
    const nextBtn = el('button', {
      type: 'button',
      className: 'btn',
      'data-testid': 'line-panel-next',
      text: t('ui.work.lines.next'),
      onClick: () => step(1),
    });

    function focusFirst() {
      const first = body.querySelector('input:not(:disabled), select:not(:disabled), textarea:not(:disabled)');
      if (!first) return;
      // Focus alone should not open the lookup list over the panel.
      if (first.getAttribute('role') === 'combobox') first.dataset.keepClosed = '1';
      first.focus();
    }

    function fill() {
      const all = keys();
      const index = all.indexOf(key);
      const row = rows.find((r) => r._clientKey === key);
      position.textContent = t('ui.work.lines.position', { line: index + 1, total: all.length });
      prevBtn.disabled = index <= 0;
      nextBtn.disabled = index >= all.length - 1;
      clearNode(body);
      for (const f of fields) {
        const inputId = `panel-${lineConfig.table}-${key}-${f.name}`;
        body.appendChild(el('div', { className: 'field' }, [
          el('label', { for: inputId, text: f.mandatory ? `${f.label || f.name} *` : (f.label || f.name) }),
          lineControl(row, f, inputId),
          f.helpText ? el('p', { className: 'field-hint', text: f.helpText }) : null,
        ]));
      }
    }

    function step(by) {
      const all = keys();
      const next = all[all.indexOf(key) + by];
      if (!next) return;
      const held = document.activeElement;
      key = next;
      fill();
      // A button that is now disabled loses focus, which would leave the dialog.
      if (!held || held.disabled || !held.isConnected) focusFirst();
    }

    const lineRow = () => rows.find((r) => r._clientKey === key);

    function copyHere() {
      // The new line opens here; focus stays in the dialog.
      key = addRow(lineRow(), { focus: false });
      fill();
      focusFirst();
    }

    function removeHere() {
      const index = keys().indexOf(key);
      removeRow(lineRow());
      const all = keys();
      if (all.length === 0) {
        close('removed');
        return;
      }
      key = all[Math.min(index, all.length - 1)];
      fill();
      focusFirst();
    }

    // On a phone the grid has no room for these two, so they are here.
    const rowActions = readOnly ? [] : [
      el('button', {
        type: 'button',
        className: 'btn line-panel-row-action',
        'data-testid': 'line-panel-copy',
        text: t('ui.work.lines.copy'),
        onClick: copyHere,
      }),
      el('button', {
        type: 'button',
        className: 'btn line-panel-row-action',
        'data-testid': 'line-panel-remove',
        text: t('ui.work.lines.remove'),
        onClick: removeHere,
      }),
    ];

    // Enter on the last field of the last line adds one, as in the grid.
    body.addEventListener('keydown', (e) => {
      if (readOnly || !isPhone() || e.key !== 'Enter' || e.shiftKey || e.defaultPrevented) return;
      const inputs = body.querySelectorAll('input, select, textarea');
      if (e.target !== inputs[inputs.length - 1] || e.target.tagName === 'TEXTAREA') return;
      if (keys().indexOf(key) !== keys().length - 1) return;
      e.preventDefault();
      key = addRow(null, { focus: false });
      fill();
      focusFirst();
    });

    fill();
    close = openModal({
      title: t('ui.work.lines.panelTitle'),
      closeLabel: t('ui.common.close'),
      cardClass: 'line-panel',
      body: [position, body],
      footer: [
        prevBtn,
        nextBtn,
        ...rowActions,
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'line-panel-done',
          text: t('ui.work.lines.done'),
          onClick: () => close('done'),
        }),
      ],
      onClose: () => {
        closePanel = null;
        if (leaving) return;
        const index = keys().indexOf(key);
        render();
        const opener = container.querySelector?.(`[data-testid="line-open-${lineConfig.table}-${index}"]`)
          || container.querySelector?.(`[data-testid="line-add-${lineConfig.table}"]`);
        opener?.focus?.();
      },
    });
    closePanel = () => {
      leaving = true;
      close('leave');
    };
    // Following a link out of the panel leaves the line.
    body.addEventListener('click', (e) => {
      if (e.target?.closest?.('a[data-nav="true"]')) close('navigate');
    });
    focusFirst();
  }

  function rowButton({ testId, label, icon, text, onClick, extra = '' }) {
    return el('button', {
      type: 'button',
      className: `btn btn-quiet btn-sm line-row-btn ${extra}`.trim(),
      'aria-label': label,
      title: label,
      'data-testid': testId,
      onClick,
    }, [
      el('span', { className: 'line-btn-text', text }),
      el('span', { className: 'line-btn-icon', 'aria-hidden': 'true', text: icon }),
    ]);
  }

  /** A line as two rows of text; the line itself is read and edited in its panel. */
  function phoneLines(visible) {
    const summed = (lineConfig?.aggregates || []).find((a) => a.fn === 'sum')?.field;
    const lastNumber = [...fields].reverse().find((f) => f.type === 'real');
    const total = fields.find((f) => f.name === summed) || lastNumber || null;
    // The amount of a line is what the totals add up.
    const others = fields.filter((f) => f !== total);
    const key = fields.find((f) => f.name === lineTable?.titleField)
      || others.find((f) => f.type === 'reference')
      || others[0];
    const sub = phoneRowFields(others, { titleField: key?.name }).sub;
    const extra = others.filter((f) => f !== key && !sub.includes(f) && (f.type === 'int' || f.type === 'real'));
    const second = [...extra, ...sub].slice(0, 3);
    const options = { locale, enums, lookups, yesLabel: t('ui.work.yes'), noLabel: t('ui.work.no') };
    const shown = (row, f) => (f && formatFieldValue(f, row[f.name], options)) || '';
    return el('ul', { className: 'phone-list phone-lines' }, visible.map((row, rowIdx) => {
      const text = second
        .map((f) => (shown(row, f) ? `${f.label || f.name}: ${shown(row, f)}` : ''))
        .filter(Boolean)
        .join(' · ');
      return el('li', { className: 'phone-row', 'data-row-key': row._clientKey, 'data-testid': `line-row-${lineConfig.table}-${rowIdx}` },
        el('button', {
          type: 'button',
          className: 'phone-row-main',
          'data-testid': `line-open-${lineConfig.table}-${rowIdx}`,
          onClick: () => openLinePanel(row._clientKey),
        }, [
          el('span', { className: 'phone-line-no', text: String(rowIdx + 1) }),
          el('span', { className: 'phone-row-left' }, [
            el('span', { className: 'phone-row-key', text: shown(row, key) || '—' }),
            text ? el('span', { className: 'phone-row-sub', text }) : null,
          ]),
          total ? el('span', { className: 'phone-row-right phone-row-amount', text: shown(row, total) || '—' }) : null,
          el('span', { 'aria-hidden': 'true', className: 'muted-text', text: '›' }),
        ]));
    }));
  }

  function render() {
    const scrolled = bodyHost.firstChild?.scrollLeft || 0;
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
    let scroller = null;
    if (visible.length === 0) {
      bodyHost.appendChild(
        el('p', { className: 'muted-text line-empty-note', text: t('ui.work.lines.empty') }),
      );
    } else if (isPhone()) {
      bodyHost.appendChild(phoneLines(visible));
    } else {
      const cols = fields.map((f, i) => {
        const col = el('col', { className: i === 0 ? 'line-col-first' : null });
        if (col.style) col.style.width = `${widthOf(f)}px`;
        return col;
      });
      const colgroup = el('colgroup', null, [
        ...cols,
        el('col', { className: 'line-col-fill' }),
        el('col', { className: 'line-col-actions' }),
      ]);
      const thead = el('thead', null, el('tr', null, [
        ...fields.map((f, i) => el('th', { className: f.type === 'int' || f.type === 'real' ? 'col-num' : null }, [
          el('span', { className: 'line-col-label', title: f.label || f.name, text: f.mandatory ? `${f.label || f.name} *` : (f.label || f.name) }),
          resizeHandle(f, cols[i]),
        ])),
        el('th', { className: 'col-fill', 'aria-hidden': 'true' }),
        el('th', { className: 'col-actions', text: t('ui.work.list.actions') }),
      ]));

      const tbody = el('tbody', null, visible.map((row, rowIdx) => {
        const cells = fields.map((f, colIdx) => {
          const inputId = `line-${lineConfig.table}-${row._clientKey}-${f.name}`;
          const ctrl = lineControl(row, f, inputId, true);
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

        cells.push(el('td', { className: 'col-fill', 'aria-hidden': 'true' }));
        cells.push(
          el('td', { className: 'col-actions', 'data-label': t('ui.work.list.actions') }, [
            el('div', { className: 'row-actions' }, [
              rowButton({
                testId: `line-open-${lineConfig.table}-${rowIdx}`,
                label: t('ui.work.lines.openLabel', { line: rowIdx + 1 }),
                text: t('ui.work.lines.open'),
                icon: '⤢',
                onClick: () => openLinePanel(row._clientKey),
              }),
              readOnly ? null : rowButton({
                testId: `line-copy-${lineConfig.table}-${rowIdx}`,
                extra: 'line-row-more',
                label: t('ui.work.lines.copy'),
                text: t('ui.work.lines.copy'),
                icon: '⧉',
                onClick: () => copyRow(row),
              }),
              readOnly ? null : rowButton({
                testId: `line-remove-${lineConfig.table}-${rowIdx}`,
                extra: 'line-row-more',
                label: t('ui.work.lines.remove'),
                text: t('ui.work.lines.remove'),
                icon: '✕',
                onClick: () => removeRow(row),
              }),
            ]),
          ]),
        );

        return el('tr', {
          'data-row-key': row._clientKey,
          'data-testid': `line-row-${lineConfig.table}-${rowIdx}`,
        }, cells);
      }));

      scroller = el('div', { className: 'table-scroll line-grid-scroll' }, [
        el('table', { className: 'data-table line-grid-table' }, [colgroup, thead, tbody]),
      ]);
      scroller.addEventListener('focusin', (e) => keepCellClear(scroller, e.target.closest?.('td')));
      // A value cut off by its column can be read by pointing at it.
      scroller.addEventListener('mouseover', (e) => {
        const box = e.target;
        if (!box?.matches?.('input:not([type="password"]):not([inputmode="decimal"]), textarea, select')) return;
        box.title = box.tagName === 'SELECT' ? (box.selectedOptions?.[0]?.textContent || '') : box.value;
      });
      bodyHost.appendChild(scroller);
    }

    container.appendChild(bodyHost);
    renderTotals();
    container.appendChild(totalsHost);
    if (scroller && scrolled) scroller.scrollLeft = scrolled;
  }

  render();
  const stopWatchingWidth = onPhoneChange(() => render());

  return {
    element: container,
    table: lineTable,
    // The lines still on screen, for the names their lookups show.
    rows: activeRows,
    setRows,
    // A phone's list shows names as text, so it is redrawn when they arrive.
    showNames: () => {
      if (!isPhone()) return;
      const held = container.contains?.(document.activeElement) ? document.activeElement.dataset.testid : null;
      render();
      if (held) container.querySelector(`[data-testid="${held}"]`)?.focus();
    },
    toPayload,
    // Called before the grid is dropped: its panel must not outlive it.
    destroy: () => {
      stopWatchingWidth();
      closePanel?.();
    },
    isDirty: () => dirty,
    markClean: () => { dirty = false; },
    activeCount: () => activeRows().length,
  };
}
