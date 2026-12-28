/**
 * Shared Form & List Renderer used by BOTH the Work screens (P11) and the
 * Designer live form preview (P12), so what builders preview is what business
 * people actually get.
 *
 * Supports:
 *  - Groups, required marks (*), help text, read-only & hidden fields
 *  - Every field type: string, multiline, int, real (exact decimal string),
 *    boolean, enum (choice labels), date, datetime, reference (searchable lookup
 *    with "Open record" link), encrypted (masked, never sent back unchanged)
 *  - Inline field error messages with aria-invalid / aria-describedby
 *  - Preview mode (`preview: true`) rendering non-mutating sample controls
 */

import { el, clearNode, renderBanner, isPhone, openSheet } from '../core/dom.js';
import { t } from '../core/i18n.js';
import {
  ENCRYPTED_FIELD_MASK,
  isEncryptedMask,
  formatIntLocale,
  formatFieldValue,
  formatRealLocale,
  editRealLocale,
  hidesDigits,
  parseDecimal,
  realDecimals,
  parseDecimalLocale,
  parseIntLocale,
} from './format.js';
import { isFieldEditable, listColumns, phoneRowFields, visibleFormGroups } from './logic.js';

function enumOptionsFor(enums, enumName) {
  const found = (enums || []).find((e) => e && e.name === enumName);
  return Array.isArray(found?.values) ? found.values : [];
}

function defaultLabel(field) {
  return field?.label || field?.name || '';
}

function toDatetimeLocalInput(raw) {
  if (!raw) return '';
  const text = String(raw).trim();
  const m = /^(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2})/.exec(text);
  if (m) return `${m[1]}T${m[2]}`;
  return '';
}

/**
 * Put an open lookup list beside its input, above the page: below it, or above when there
 * is more room there. Positions are set from script, which the content policy allows.
 */
function placeList(input, list) {
  const box = input.getBoundingClientRect?.();
  if (!box || !list.style) return;
  const margin = 8;
  const gap = 4;
  const view = window.visualViewport;
  const vw = document.documentElement.clientWidth;
  const vh = view ? view.height : window.innerHeight;
  const width = Math.min(Math.max(box.width, 240), vw - margin * 2);
  list.style.width = `${width}px`;
  list.style.maxHeight = 'none';
  const wanted = Math.min(list.scrollHeight + 2, 260);
  const below = vh - box.bottom - gap - margin;
  const above = box.top - gap - margin;
  const up = below < wanted && above > below;
  const height = Math.max(0, Math.min(wanted, up ? above : below));
  list.style.maxHeight = `${height}px`;
  list.style.left = `${Math.max(margin, Math.min(box.left, vw - margin - width))}px`;
  list.style.top = `${up ? box.top - gap - height : box.bottom + gap}px`;
  list.dataset.placement = up ? 'top' : 'bottom';
}

/** Whether the input can still be seen in the window and in the box that scrolls it. */
function inputInView(input) {
  const box = input.getBoundingClientRect();
  if (box.bottom <= 0 || box.top >= window.innerHeight || box.right <= 0 || box.left >= window.innerWidth) return false;
  const host = input.closest('.table-scroll, .modal-card');
  if (!host) return true;
  const frame = host.getBoundingClientRect();
  return box.right > frame.left && box.left < frame.right && box.bottom > frame.top && box.top < frame.bottom;
}

/**
 * Searchable lookup control for `reference` fields with "Open record" button.
 */
function renderLookupControl({
  field,
  value,
  disabled,
  inputId,
  describedBy,
  invalid,
  lookups = {},
  onChange,
  onSearchLookup,
  onOpenLookupRecord,
  appName,
  forms = [],
  preview = false,
  compact = false,
}) {
  const refTable = field.reference?.table || '';
  const wrap = el('div', { className: 'lookup-control', 'data-testid': `lookup-${field.name}` });

  if (preview) {
    wrap.appendChild(
      el('div', { className: 'preview-input-mock' }, [
        el('span', { className: 'muted-text', text: t('ui.designer.preview.sampleValue') }),
        el('span', { 'aria-hidden': 'true', text: '▾' }),
      ]),
    );
    return wrap;
  }

  const currentMap = lookups[refTable] || {};
  const chosen = (id) => id !== null && id !== undefined && id !== '';
  // The record chosen now, which a pick or a clear changes without a rebuild.
  let current = value;
  const initialDisplay = chosen(value) ? (currentMap[value] ?? String(value)) : '';
  // Shown as its id until its name is known.
  const raw = chosen(value) && initialDisplay === String(value);

  const listId = `${inputId}-listbox`;
  const searchInput = el('input', {
    id: inputId,
    // Not a search input: there the browser clears the value on Escape.
    type: 'text',
    className: invalid ? 'input is-invalid' : 'input',
    value: initialDisplay,
    placeholder: t('ui.work.lookup.searchPlaceholder'),
    disabled,
    autocomplete: 'off',
    'aria-invalid': invalid ? 'true' : null,
    'aria-describedby': describedBy || null,
    'aria-expanded': 'false',
    'aria-autocomplete': 'list',
    'aria-controls': listId,
    role: 'combobox',
    'data-testid': `field-input-${field.name}`,
    'data-ref-table': raw ? refTable : null,
    'data-ref-raw': raw ? String(value) : null,
    // The name of the chosen record, whatever is typed to search for another.
    'data-ref-label': initialDisplay,
  });
  const settle = (label) => {
    searchInput.value = label;
    searchInput.setAttribute('data-ref-label', label);
    for (const name of ['data-ref-raw', 'data-ref-typed']) searchInput.removeAttribute(name);
  };

  const resultsBox = el('ul', {
    id: listId,
    className: 'lookup-results',
    // The top layer: no table, card or dialog around the field can cut the list off.
    popover: 'manual',
    role: 'listbox',
    onMouseDown: (event) => event.preventDefault(),
    hidden: true,
    'aria-label': defaultLabel(field),
    'data-testid': `lookup-results-${field.name}`,
  });

  let reqSeq = 0;
  let open = false;
  // Rows of the open list, and the one the arrow keys are on.
  let options = [];
  let activeIndex = -1;
  // True from the start of a search until its answer: there is nothing to choose then.
  let searching = false;
  // On a phone the field, its list and its actions move into a sheet: how to close it.
  let sheet = null;

  const focusClosed = () => {
    searchInput.dataset.keepClosed = '1';
    searchInput.focus();
    delete searchInput.dataset.keepClosed;
  };

  const openPhoneSheet = () => {
    if (sheet || disabled || !isPhone()) return false;
    sheet = () => {};
    const home = [...inputWrap.childNodes];
    const actionsHome = actions.parentNode;
    const body = el('div', { className: 'lookup-sheet-body' });
    resultsBox.removeAttribute('popover');
    resultsBox.removeAttribute('style');
    const close = openSheet({
      title: defaultLabel(field),
      closeLabel: t('ui.common.close'),
      cardClass: 'sheet-lookup',
      owner: wrap,
      body,
      onClose: () => {
        sheet = null;
        closeResults();
        resultsBox.setAttribute('popover', 'manual');
        for (const node of home) inputWrap.appendChild(node);
        actionsHome?.appendChild(actions);
        // A search left unfinished names the chosen record again.
        searchInput.value = searchInput.getAttribute('data-ref-label') || '';
        searchInput.removeAttribute('data-ref-typed');
        if (wrap.isConnected) focusClosed();
      },
    });
    body.appendChild(searchInput);
    body.appendChild(actions);
    body.appendChild(resultsBox);
    sheet = close;
    searchInput.focus();
    if (!open && !searching) void runSearch('');
    return true;
  };

  const dropOptions = () => {
    options = [];
    activeIndex = -1;
    searchInput.removeAttribute('aria-activedescendant');
    clearNode(resultsBox);
  };

  // While the list is open it stays with its input, and leaves with it.
  const follow = (event) => {
    if (event?.target === resultsBox) return;
    if (!wrap.isConnected || !inputInView(searchInput)) closeResults();
    else placeList(searchInput, resultsBox);
  };

  const watch = (on) => {
    if (typeof window === 'undefined' || !window.addEventListener) return;
    const method = on ? 'addEventListener' : 'removeEventListener';
    window[method]('scroll', follow, true);
    window[method]('resize', follow);
  };

  const showList = () => {
    resultsBox.hidden = false;
    if (sheet) return;
    if (resultsBox.showPopover && resultsBox.isConnected) {
      if (!resultsBox.matches(':popover-open')) resultsBox.showPopover();
      watch(true);
    }
    placeList(searchInput, resultsBox);
  };

  const closeResults = () => {
    watch(false);
    if (resultsBox.hidePopover && resultsBox.isConnected && resultsBox.matches(':popover-open')) resultsBox.hidePopover();
    reqSeq += 1; // an answer still on its way must not open the list again
    searching = false;
    open = false;
    activeIndex = -1;
    resultsBox.hidden = true;
    searchInput.setAttribute('aria-expanded', 'false');
    searchInput.removeAttribute('aria-activedescendant');
  };

  const choose = (item) => {
    settle(item.display || String(item.id));
    closeResults();
    current = item.id;
    syncActions();
    // Before the change: a form it rebuilds must find focus on the field.
    sheet?.('chosen');
    onChange?.(item.id, item);
  };

  const setActive = (index) => {
    if (options.length === 0) return;
    activeIndex = (index + options.length) % options.length;
    options.forEach(({ node, item }, i) => {
      const active = i === activeIndex;
      node.className = [
        'lookup-option',
        String(item.id) === String(current) ? 'is-selected' : '',
        active ? 'is-active' : '',
      ].filter(Boolean).join(' ');
      node.setAttribute('aria-selected', String(active));
    });
    const { node } = options[activeIndex];
    searchInput.setAttribute('aria-activedescendant', node.id);
    node.scrollIntoView?.({ block: 'nearest' });
  };

  const renderOptions = (items) => {
    dropOptions();
    if (!items || items.length === 0) {
      resultsBox.appendChild(
        el('li', { className: 'lookup-empty', text: t('ui.work.lookup.noMatches') }),
      );
    } else {
      items.forEach((item, index) => {
        const node = el('li', {
          id: `${listId}-${index}`,
          role: 'option',
          className: String(item.id) === String(current) ? 'lookup-option is-selected' : 'lookup-option',
          'aria-selected': String(String(item.id) === String(current)),
          tabindex: '-1',
          text: item.display || String(item.id),
          onMouseDown: (event) => {
            event.preventDefault();
            choose(item);
          },
          onClick: () => choose(item),
        });
        options.push({ node, item });
        resultsBox.appendChild(node);
      });
    }
    open = true;
    showList();
    searchInput.setAttribute('aria-expanded', 'true');
  };

  // `start` is the row to highlight once the answer is in: 1 the first, -1 the last.
  const runSearch = async (query, start = 0) => {
    if (disabled || !onSearchLookup) return;
    const seq = ++reqSeq;
    searching = true;
    // The rows of the earlier search answer another query: take them away now.
    dropOptions();
    if (open) {
      resultsBox.appendChild(el('li', { className: 'lookup-empty', text: t('ui.common.loading') }));
      if (!sheet) placeList(searchInput, resultsBox);
    }
    let hits;
    try {
      hits = await onSearchLookup(refTable, query, field);
    } catch {
      hits = [];
    }
    if (seq !== reqSeq) return;
    searching = false;
    renderOptions(hits);
    if (start) setActive(start > 0 ? 0 : options.length - 1);
  };

  searchInput.addEventListener('focus', () => {
    // Set by a page that puts focus back after it rebuilt the form.
    if (searchInput.dataset.keepClosed) {
      delete searchInput.dataset.keepClosed;
      return;
    }
    if (openPhoneSheet()) return;
    if (!disabled && !open) void runSearch('');
  });
  // The field keeps focus after a choice, so a tap must open the sheet again.
  searchInput.addEventListener('click', () => { openPhoneSheet(); });
  searchInput.addEventListener('input', () => {
    const q = searchInput.value.trim();
    searchInput.setAttribute('data-ref-typed', 'true');
    if (!q && chosen(current)) {
      settle('');
      current = null;
      syncActions();
      onChange?.(null, null);
    }
    void runSearch(q);
  });
  searchInput.addEventListener('keydown', (event) => {
    if (event.isComposing) return;
    // Keys the list uses stop here: a line grid moves between rows with the arrows and
    // adds a row on Enter, and a dialog closes on Escape.
    const used = () => {
      event.preventDefault();
      event.stopPropagation();
    };
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      if (disabled || !onSearchLookup) return;
      const step = event.key === 'ArrowDown' ? 1 : -1;
      // With the list closed, ArrowUp stays with the grid.
      if (!open && step < 0 && !event.altKey) return;
      used();
      if (!open) void runSearch(searchInput.value.trim(), event.altKey ? 0 : step);
      else if (activeIndex < 0) setActive(step > 0 ? 0 : options.length - 1);
      else setActive(activeIndex + step);
    } else if (event.key === 'Enter') {
      // While a search runs, Enter neither picks nor submits the form.
      if (searching) {
        used();
        return;
      }
      if (!open) return;
      used();
      if (activeIndex >= 0) choose(options[activeIndex].item);
      else closeResults();
    } else if (event.key === 'Escape') {
      // In a sheet, Escape closes the sheet.
      if (sheet || (!open && !searching)) return;
      used();
      closeResults();
      // The search is given up, so the field names the chosen record again.
      searchInput.value = searchInput.getAttribute('data-ref-label') || '';
      searchInput.removeAttribute('data-ref-typed');
    } else if (event.key === 'Tab' && !sheet) {
      closeResults();
    }
  });
  searchInput.addEventListener('blur', () => {
    setTimeout(() => {
      // Focus may be back already, with a new search on its way.
      if (!sheet && (!wrap.isConnected || document.activeElement !== searchInput)) closeResults();
    }, 150);
  });

  const targetForm = (forms || []).find((f) => f && f.table === refTable);
  const inputWrap = el('div', { className: 'lookup-input-wrap' }, [searchInput, resultsBox]);
  // In a grid cell the two actions are small buttons inside the control.
  const actions = el('div', { className: compact ? 'lookup-inline-actions' : 'lookup-actions' });

  function syncActions() {
    clearNode(actions);
    const id = current;
    if (!disabled && chosen(id)) {
      const label = t('ui.work.lookup.clear');
      actions.appendChild(
        el('button', {
          type: 'button',
          className: compact ? 'lookup-icon-btn' : 'btn btn-quiet btn-xs',
          'aria-label': compact ? label : null,
          title: compact ? label : null,
          'data-testid': `lookup-clear-${field.name}`,
          text: compact ? '✕' : label,
          onClick: () => {
            settle('');
            current = null;
            syncActions();
            onChange?.(null, null);
            if (!sheet && isPhone()) focusClosed();
            else searchInput.focus();
          },
        }),
      );
    }
    if (chosen(id) && (onOpenLookupRecord || (appName && targetForm))) {
      const label = t('ui.work.lookup.openRecord');
      actions.appendChild(
        el('a', {
          href: targetForm && appName
            ? `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(targetForm.name)}/${encodeURIComponent(id)}`
            : '#',
          className: compact ? 'lookup-icon-btn lookup-open-link' : 'lookup-open-link',
          'aria-label': compact ? label : null,
          title: compact ? label : null,
          'data-nav': targetForm && appName ? 'true' : null,
          'data-testid': `lookup-open-${field.name}`,
          text: compact ? '↗' : label,
          onClick: (event) => {
            if (onOpenLookupRecord) {
              event.preventDefault();
              onOpenLookupRecord(refTable, id, targetForm);
            }
          },
        }),
      );
    }
    actions.hidden = actions.childNodes.length === 0;
    inputWrap.setAttribute('data-actions', String(compact ? actions.childNodes.length : 0));
  }

  syncActions();
  if (compact) inputWrap.appendChild(actions);
  wrap.appendChild(inputWrap);
  if (!compact) wrap.appendChild(actions);
  return wrap;
}

/** Puts the names that have since arrived into lookups still showing an id. */
export function applyLookupLabels(root, lookups) {
  for (const input of root.querySelectorAll('input[data-ref-raw]')) {
    const id = input.getAttribute('data-ref-raw');
    const label = lookups[input.getAttribute('data-ref-table')]?.[id];
    if (label === undefined || label === id) continue;
    input.setAttribute('data-ref-label', label);
    // Anything typed since is the person's own.
    if (!input.getAttribute('data-ref-typed') && input.value === id) input.value = label;
  }
}

/**
 * Render a single field control (used in forms, line grids, and preview).
 */
export function renderFieldControl({
  field,
  value,
  createMode = false,
  disabled = false,
  locale = 'en',
  enums = [],
  lookups = {},
  error = null,
  inputId = null,
  onChange,
  onSearchLookup,
  onOpenLookupRecord,
  appName = '',
  forms = [],
  preview = false,
  // A grid cell: no room under the control.
  compact = false,
}) {
  const id = inputId || `field-${field.name}`;
  const errId = error ? `${id}-error` : null;
  const helpId = field.helpText ? `${id}-help` : null;
  const describedBy = [helpId, errId].filter(Boolean).join(' ') || null;
  const invalid = Boolean(error);
  const readOnly = disabled || !isFieldEditable(field, createMode);

  if (preview) {
    if (field.type === 'boolean') {
      return el('div', { className: 'preview-check-mock' }, [
        el('span', { className: 'preview-checkbox-box', 'aria-hidden': 'true' }),
        el('span', { className: 'muted-text', text: defaultLabel(field) }),
      ]);
    }
    if (field.type === 'enum' || field.type === 'reference') {
      return el('div', { className: 'preview-input-mock' }, [
        el('span', { className: 'muted-text', text: t('ui.designer.preview.sampleValue') }),
        el('span', { 'aria-hidden': 'true', text: '▾' }),
      ]);
    }
    if (field.multiline) {
      return el('div', { className: 'preview-textarea-mock', text: t('ui.designer.preview.sampleValue') });
    }
    if (field.encrypted) {
      return el('div', { className: 'preview-input-mock mono', text: ENCRYPTED_FIELD_MASK });
    }
    return el('div', { className: 'preview-input-mock', text: t('ui.designer.preview.sampleValue') });
  }

  switch (field.type) {
    case 'boolean': {
      const checked = value === true || value === 1 || value === '1' || value === 'true';
      const cb = el('input', {
        id,
        type: 'checkbox',
        className: 'work-checkbox',
        checked,
        disabled: readOnly,
        'aria-invalid': invalid ? 'true' : null,
        'aria-describedby': describedBy,
        'data-testid': `field-input-${field.name}`,
        onChange: () => onChange?.(cb.checked),
      });
      return el('label', { className: 'checkbox-row work-bool-row', for: id }, [
        cb,
        el('span', { text: checked ? t('ui.work.yes') : t('ui.work.no') }),
      ]);
    }

    case 'enum': {
      const options = enumOptionsFor(enums, field.enumName);
      const sel = el('select', {
        id,
        className: invalid ? 'select is-invalid' : 'select',
        disabled: readOnly,
        'aria-invalid': invalid ? 'true' : null,
        'aria-describedby': describedBy,
        'data-testid': `field-input-${field.name}`,
        onChange: () => {
          if (sel.value === '') {
            onChange?.(null);
            return;
          }
          const matched = options.find((o) => String(o.value) === sel.value);
          onChange?.(matched ? matched.value : sel.value);
        },
      }, [
        el('option', { value: '', text: t('ui.work.chooseOption') }),
        ...options.map((opt) =>
          el('option', {
            value: String(opt.value),
            text: opt.label || opt.name || String(opt.value),
            selected: value !== null && value !== undefined && String(value) === String(opt.value),
          }),
        ),
      ]);
      return sel;
    }

    case 'reference':
      return renderLookupControl({
        field,
        value,
        disabled: readOnly,
        inputId: id,
        describedBy,
        invalid,
        lookups,
        onChange,
        onSearchLookup,
        onOpenLookupRecord,
        appName,
        forms,
        preview,
        compact,
      });

    case 'int': {
      const input = el('input', {
        id,
        type: 'text',
        inputmode: 'numeric',
        className: invalid ? 'input input-num is-invalid' : 'input input-num',
        disabled: readOnly,
        value: value === null || value === undefined ? '' : (readOnly ? formatIntLocale(value, locale) : String(value)),
        'aria-invalid': invalid ? 'true' : null,
        'aria-describedby': describedBy,
        'data-testid': `field-input-${field.name}`,
        onInput: () => {
          const raw = input.value.trim();
          if (!raw) {
            onChange?.(null);
            return;
          }
          const parsed = parseIntLocale(raw, locale);
          onChange?.(parsed !== null ? parsed : raw);
        },
      });
      return input;
    }

    case 'real': {
      // Exact decimal text input: NEVER uses <input type="number"> or JS Number/parseFloat.
      // At rest it shows the formatted value; while focused, the exact one.
      const decimals = realDecimals(field);
      let current = value;
      // A read-only value that hides digits stays focusable, so it can be read.
      const peek = readOnly && hidesDigits(value, decimals);
      const syncTitle = () => {
        if (hidesDigits(current, decimals)) input.setAttribute('title', editRealLocale(current, locale));
        else input.removeAttribute('title');
      };
      const input = el('input', {
        id,
        type: 'text',
        inputmode: 'decimal',
        className: invalid ? 'input input-num mono is-invalid' : 'input input-num mono',
        disabled: readOnly && !peek,
        readonly: peek,
        value: formatRealLocale(value, locale, decimals),
        'aria-invalid': invalid ? 'true' : null,
        'aria-describedby': describedBy,
        'data-testid': `field-input-${field.name}`,
        onFocus: () => {
          if (!parseDecimal(current)) return;
          const exact = editRealLocale(current, locale);
          if (input.value === exact) return;
          input.value = exact;
          input.select?.();
        },
        onBlur: () => {
          if (!parseDecimal(current)) return;
          input.value = formatRealLocale(current, locale, decimals);
          syncTitle();
        },
        onInput: () => {
          const raw = input.value.trim();
          if (!raw) {
            current = null;
            onChange?.(null);
            return;
          }
          const canonical = parseDecimalLocale(raw, locale);
          current = canonical !== null ? canonical : raw;
          onChange?.(current);
        },
      });
      syncTitle();
      return input;
    }

    case 'date': {
      const input = el('input', {
        id,
        type: 'date',
        className: invalid ? 'input is-invalid' : 'input',
        disabled: readOnly,
        value: value ? String(value).slice(0, 10) : '',
        'aria-invalid': invalid ? 'true' : null,
        'aria-describedby': describedBy,
        'data-testid': `field-input-${field.name}`,
        onChange: () => onChange?.(input.value || null),
      });
      return input;
    }

    case 'datetime': {
      const input = el('input', {
        id,
        type: 'datetime-local',
        className: invalid ? 'input is-invalid' : 'input',
        disabled: readOnly,
        value: toDatetimeLocalInput(value),
        'aria-invalid': invalid ? 'true' : null,
        'aria-describedby': describedBy,
        'data-testid': `field-input-${field.name}`,
        onChange: () => {
          if (!input.value) {
            onChange?.(null);
            return;
          }
          const dt = new Date(input.value);
          onChange?.(Number.isNaN(dt.getTime()) ? input.value : dt.toISOString());
        },
      });
      return input;
    }

    default: {
      // string (encrypted, multiline, or plain)
      if (field.encrypted) {
        const masked = isEncryptedMask(value);
        const input = el('input', {
          id,
          type: 'password',
          className: invalid ? 'input mono is-invalid' : 'input mono',
          disabled: readOnly,
          autocomplete: 'new-password',
          value: masked ? '' : (value || ''),
          placeholder: masked ? t('ui.work.encryptedPlaceholder') : '',
          'aria-invalid': invalid ? 'true' : null,
          'aria-describedby': describedBy,
          'data-testid': `field-input-${field.name}`,
          onInput: () => {
            if (input.value === '') {
              onChange?.(masked ? ENCRYPTED_FIELD_MASK : '');
            } else {
              onChange?.(input.value);
            }
          },
        });
        return el('div', { className: 'encrypted-field-wrap' }, [
          input,
          masked
            ? el('span', { className: 'field-hint', 'data-testid': `encrypted-mask-${field.name}`, text: t('ui.work.encryptedKeepHint', { mask: ENCRYPTED_FIELD_MASK }) })
            : null,
        ]);
      }

      if (field.multiline) {
        const ta = el('textarea', {
          id,
          className: invalid ? 'input work-textarea is-invalid' : 'input work-textarea',
          rows: '4',
          disabled: readOnly,
          maxlength: field.maxLength ? String(field.maxLength) : null,
          value: value ?? '',
          'aria-invalid': invalid ? 'true' : null,
          'aria-describedby': describedBy,
          'data-testid': `field-input-${field.name}`,
          onInput: () => onChange?.(ta.value),
        });
        return ta;
      }

      const input = el('input', {
        id,
        type: 'text',
        className: invalid ? 'input is-invalid' : 'input',
        disabled: readOnly,
        maxlength: field.maxLength ? String(field.maxLength) : null,
        value: value ?? '',
        'aria-invalid': invalid ? 'true' : null,
        'aria-describedby': describedBy,
        'data-testid': `field-input-${field.name}`,
        onInput: () => onChange?.(input.value),
      });
      return input;
    }
  }
}

/**
 * Shared Form Layout renderer for BOTH Work FormPage and Designer live preview.
 */
export function renderFormLayout({
  form,
  table,
  enums = [],
  record = {},
  createMode = false,
  locale = 'en',
  errors = [],
  lookups = {},
  readOnly = false,
  onFieldChange,
  onSearchLookup,
  onOpenLookupRecord,
  appName = '',
  forms = [],
  linesRenderer = null,
  preview = false,
}) {
  const root = el('div', {
    className: preview ? 'shared-form-layout is-preview' : 'shared-form-layout',
    'data-testid': preview ? 'shared-form-preview' : 'shared-form-layout',
  });

  if (!table) {
    root.appendChild(el('p', { className: 'muted-text', text: t('ui.designer.preview.noTable') }));
    return root;
  }

  const errorByField = new Map();
  for (const err of errors || []) {
    if (err?.field && !errorByField.has(err.field)) {
      errorByField.set(err.field, err.message);
    }
  }

  const groups = visibleFormGroups(form, table);
  const totalFields = groups.reduce((acc, g) => acc + g.fields.length, 0);

  if (totalFields === 0) {
    root.appendChild(el('p', { className: 'muted-text', text: t('ui.designer.preview.noFields') }));
  } else {
    groups.forEach((grp, idx) => {
      const sectionClass = preview ? 'preview-section-card' : 'card work-group-card';
      const titleClass = preview ? 'preview-section-title' : 'card-title work-group-title';
      const gridClass = preview ? 'preview-field-grid' : 'work-field-grid';

      const grid = el('div', { className: gridClass }, grp.fields.map((field) => {
        const inputId = preview ? `preview-field-${field.name}` : `field-${field.name}`;
        const errMsg = errorByField.get(field.name) || null;
        const labelText = defaultLabel(field);

        const labelNode = el(preview ? 'span' : 'label', {
          className: preview ? 'preview-field-label' : 'work-field-label',
          for: preview ? null : inputId,
        }, [
          labelText,
          field.mandatory ? el('span', { className: 'required-mark', 'aria-hidden': 'true', text: ' *' }) : null,
          field.mandatory ? el('span', { className: 'sr-only', text: ` (${t('ui.work.required')})` }) : null,
        ]);

        const control = renderFieldControl({
          field,
          value: record[field.name],
          createMode,
          disabled: readOnly,
          locale,
          enums,
          lookups,
          error: errMsg,
          inputId,
          onChange: (nextVal) => onFieldChange?.(field, nextVal),
          onSearchLookup,
          onOpenLookupRecord,
          appName,
          forms,
          preview,
        });

        return el('div', {
          className: preview
            ? 'preview-field-box'
            : (field.multiline ? 'field work-field work-field-wide' : 'field work-field'),
          'data-testid': preview ? `preview-field-${field.name}` : `work-field-${field.name}`,
        }, [
          labelNode,
          control,
          field.helpText && !preview
            ? el('p', { id: `${inputId}-help`, className: 'field-hint', text: field.helpText })
            : null,
          errMsg && !preview
            ? el('p', {
                id: `${inputId}-error`,
                className: 'field-error',
                role: 'alert',
                'data-testid': `field-error-${field.name}`,
                text: errMsg,
              })
            : null,
        ]);
      }));

      const sectionTitle = grp.label || (preview ? t('ui.designer.editor.sectionNumber', { num: idx + 1 }) : '');
      root.appendChild(
        el('section', { className: sectionClass, 'data-testid': preview ? `preview-group-${grp.id}` : `work-group-${grp.id}` }, [
          sectionTitle ? el('h2', { className: titleClass, text: sectionTitle }) : null,
          grid,
        ]),
      );
    });
  }

  // Lines section (rendered by caller in Work, or lightweight table in preview)
  if (typeof linesRenderer === 'function') {
    const renderedLines = linesRenderer();
    if (renderedLines) root.appendChild(renderedLines);
  }

  return root;
}

/**
 * Shared List Layout renderer for BOTH Work ListPage and Designer list preview.
 */
export function renderListLayout({
  form,
  table,
  enums = [],
  rows = [],
  lookups = {},
  locale = 'en',
  sortKey = 'id',
  sortDir = 'desc',
  visibleFields = null,
  selectedIds = new Set(),
  showSelection = false,
  onSort,
  onRowClick,
  onEditClick,
  onToggleSelect,
  onToggleSelectAll,
  preview = false,
  emptyNode = null,
  // Phone rows in place of the table: { selecting, nameOf(row), onDetails(row, cells), hrefOf(row) }.
  phone = null,
}) {
  if (!table) {
    return el('p', { className: 'muted-text', text: t('ui.designer.preview.noTable') });
  }

  const allCols = listColumns(form, table);

  const cols = Array.isArray(visibleFields)
    ? allCols.filter((f) => visibleFields.includes(f.name))
    : allCols;

  if (cols.length === 0) {
    return preview
      ? el('p', { className: 'muted-text', text: t('ui.designer.preview.noFields') })
      : renderBanner({ type: 'warning', text: t('ui.work.list.noColumns') });
  }

  if (!preview && rows.length === 0 && emptyNode) {
    return emptyNode;
  }

  const allSelected = rows.length > 0 && rows.every((r) => selectedIds.has(r.id));
  const yesLabel = t('ui.work.yes');
  const noLabel = t('ui.work.no');

  if (phone && !preview) {
    return renderPhoneRows({ cols, table, enums, rows, lookups, locale, selectedIds, onToggleSelect, phone });
  }

  const theadCells = [];
  if (showSelection && !preview) {
    const selectAllCb = el('input', {
      type: 'checkbox',
      checked: allSelected,
      'aria-label': t('ui.work.list.selectAll'),
      'data-testid': 'list-select-all',
      onChange: () => onToggleSelectAll?.(!allSelected),
    });
    theadCells.push(el('th', { className: 'col-check' }, selectAllCb));
  }
  for (const field of cols) {
    const sortable = !preview && !field.encrypted;
    const isSorted = sortKey === field.name;
    const arrow = isSorted ? (sortDir === 'asc' ? ' ▲' : ' ▼') : '';
    const ariaSort = isSorted ? (sortDir === 'asc' ? 'ascending' : 'descending') : 'none';
    theadCells.push(
      el('th', {
        className: field.type === 'int' || field.type === 'real' ? 'col-num' : null,
        'aria-sort': sortable ? ariaSort : null,
      }, sortable
        ? el('button', {
            type: 'button',
            className: 'sort-btn',
            'data-testid': `sort-${field.name}`,
            onClick: () => onSort?.(field.name),
            text: `${defaultLabel(field)}${arrow}`,
          })
        : defaultLabel(field)),
    );
  }
  if (!preview) {
    theadCells.push(el('th', { className: 'col-actions', text: t('ui.work.list.actions') }));
  }

  const bodyRows = preview
    ? [el('tr', null, cols.map(() => el('td', { className: 'muted-text', text: t('ui.designer.preview.sampleValue') })))]
    : rows.map((row) => {
        const cells = [];
        if (showSelection) {
          const cb = el('input', {
            type: 'checkbox',
            checked: selectedIds.has(row.id),
            'aria-label': t('ui.work.list.selectRow', { id: row.id }),
            'data-testid': `select-row-${row.id}`,
            onClick: (e) => e.stopPropagation(),
            onChange: () => onToggleSelect?.(row.id),
          });
          cells.push(el('td', { className: 'col-check', 'data-label': '' }, cb));
        }
        for (const [index, field] of cols.entries()) {
          const display = formatFieldValue(field, row[field.name], {
            locale,
            enums,
            lookups,
            yesLabel,
            noLabel,
          });
          const kind = field.type === 'int' || field.type === 'real'
            ? 'col-num'
            : field.type === 'date' || field.type === 'datetime' ? 'col-date' : 'col-text';
          // Text a column cuts short, and digits a number leaves out, stay readable.
          let title = null;
          if (kind === 'col-text') title = display || null;
          else if (field.type === 'real' && hidesDigits(row[field.name], realDecimals(field))) {
            title = editRealLocale(row[field.name], locale);
          }
          // Only a choice field reads as a status, whatever it is called.
          const pill = field.type === 'enum' && display;
          cells.push(
            el('td', {
              className: index === 0 ? `${kind} col-primary` : kind,
              'data-label': defaultLabel(field),
              title,
              text: pill ? null : display || '—',
            }, pill ? el('span', { className: 'status-pill', text: display }) : null),
          );
        }
        cells.push(
          el('td', { className: 'col-actions', 'data-label': t('ui.work.list.actions') }, [
            el('button', {
              type: 'button',
              className: 'btn btn-quiet btn-sm',
              'data-testid': `open-row-${row.id}`,
              text: t('ui.common.open'),
              onClick: (e) => {
                e.stopPropagation();
                onEditClick?.(row);
              },
            }),
          ]),
        );
        return el('tr', {
          className: selectedIds.has(row.id) ? 'work-list-row is-selected' : 'work-list-row',
          tabindex: '0',
          'data-testid': `list-row-${row.id}`,
          onClick: () => onRowClick?.(row),
          onKeydown: (e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              onRowClick?.(row);
            }
          },
        }, cells);
      });

  return el('div', { className: 'table-scroll' }, [
    el('table', {
      className: preview ? 'data-table preview-table' : 'data-table responsive-table work-list-table',
      'data-testid': preview ? 'preview-list-table' : 'work-list-table',
    }, [
      el('thead', null, el('tr', null, theadCells)),
      el('tbody', null, bodyRows),
    ]),
  ]);
}

/** The same rows, columns and formatting as the table, as compact two-line records. */
function renderPhoneRows({ cols, table, enums, rows, lookups, locale, selectedIds, onToggleSelect, phone }) {
  const place = phoneRowFields(cols, table);
  const options = { locale, enums, lookups, yesLabel: t('ui.work.yes'), noLabel: t('ui.work.no') };
  const shown = (row, field) => formatFieldValue(field, row[field.name], options) || '';
  // A yes/no or a bare number says nothing without its name.
  const onSecondLine = (row, field) => {
    const value = shown(row, field);
    return value && ['boolean', 'int', 'real'].includes(field.type) ? `${defaultLabel(field)}: ${value}` : value;
  };

  return el('ul', { className: 'phone-list', 'data-testid': 'work-list-table' }, rows.map((row) => {
    const name = phone.nameOf(row);
    const second = place.sub.map((f) => onSecondLine(row, f)).filter(Boolean).join(' · ');
    const amount = place.amount ? shown(row, place.amount) || '—' : null;
    const status = place.status ? shown(row, place.status) : '';
    const metaId = `phone-row-meta-${row.id}`;
    return el('li', {
      className: selectedIds.has(row.id) ? 'phone-row is-selected' : 'phone-row',
      'data-testid': `list-row-${row.id}`,
    }, [
      phone.selecting
        ? el('label', { className: 'phone-row-check' }, el('input', {
            type: 'checkbox',
            checked: selectedIds.has(row.id),
            'aria-label': t('ui.work.list.selectRow', { id: name }),
            'data-testid': `select-row-${row.id}`,
            onChange: () => onToggleSelect?.(row.id),
          }))
        : null,
      el('a', {
        className: 'phone-row-main',
        href: phone.hrefOf(row),
        'data-nav': 'true',
        'data-testid': `open-row-${row.id}`,
        'aria-label': name,
        'aria-describedby': metaId,
      }, [
        el('span', { className: 'phone-row-left' }, [
          el('span', { className: 'phone-row-key', text: (place.key && shown(row, place.key)) || name }),
          second ? el('span', { className: 'phone-row-sub', text: second }) : null,
        ]),
        el('span', { id: metaId, className: 'phone-row-right' }, [
          amount === null ? null : el('span', { className: 'phone-row-amount', text: amount }),
          status ? el('span', { className: 'status-pill', text: status }) : null,
        ]),
      ]),
      el('button', {
        type: 'button',
        className: 'phone-row-more',
        'aria-label': t('ui.work.list.detailsFor', { name }),
        'data-testid': `row-details-${row.id}`,
        text: '⋯',
        onClick: () => phone.onDetails(name, cols.map((f) => [defaultLabel(f), shown(row, f) || '—'])),
      }),
    ]);
  }));
}
