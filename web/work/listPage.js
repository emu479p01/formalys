/**
 * Work List Page (P11 Part 1 #1, #8):
 *  - Columns from metadata with column visibility toggle
 *  - Search + typed filter by field type (encrypted fields excluded)
 *  - Saved filters per person & app (GET/POST /api/data/{table}/filters)
 *  - Sorting, paging, row selection
 *  - Choices shown as enum labels, lookups resolved to display names
 *  - Distinct states: Empty (with next step), No permission, Could not load (with Retry)
 *  - Up to 640px: compact rows, search and Filters on top, other actions in a menu.
 *    The same controls move between the two layouts; nothing is built twice.
 *  - Actions filtered by server metadata + Part 2 Export/Import/Reports entry points
 */

import { el, appendChildren, clearNode, renderBanner, openModal, openSheet, isPhone, onPhoneChange } from '../core/dom.js';
import { formatFieldValue, recordTitleText } from './format.js';
import { t, getLocale } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderListLayout } from './formRenderer.js';
import { buildListParams, filterOperatorsForField, listColumns, readSavedQuery, resolveLookupLabels, withCondition } from './logic.js';
import { openImportDialog, triggerExport, isPart2FeatureBuilt } from './part2.js';
import { RECORD_SAVED_EVENT } from './aiAssistant.js';

// A message for the list page that is opened next: it shows it once, and it is kept
// nowhere else, so it cannot come back after a reload or another sign-in.
let listNotice = null;
export function leaveListNotice(nodes) {
  listNotice = nodes;
}

export function mountListPage(container, context) {
  const { route, state, router, notify } = context;
  const appName = route.params.app;
  const formName = route.params.form;
  const meta = state.meta || {};
  const form = (meta.forms || []).find((f) => f && f.name === formName) || null;
  const table = form ? (meta.tables || []).find((tb) => tb && tb.name === form.table) || null : null;
  const enums = meta.enums || [];
  const locale = getLocale();

  let cancelled = false;
  let rows = [];
  let total = 0;
  let page = 1;
  const pageSize = 25;
  let sortKey = 'id';
  let sortDir = 'desc';
  let search = '';
  let fieldFilters = [];
  let savedFilters = [];
  let lookups = {};
  const selectedIds = new Set();
  // Phone only: check boxes are shown while selecting.
  let selecting = false;
  // True once rows are on screen, so a change of width can redraw them.
  let listShown = false;
  // The newest list request: an answer to an earlier one is dropped.
  let loadSeq = 0;
  let closeSheet = () => {};

  const defaultCols = listColumns(form, table).map((f) => f.name);
  let visibleFields = [...defaultCols];

  const filterableFields = (() => {
    if (!table) return [];
    const names = Array.isArray(form?.filterFields) && form.filterFields.length > 0
      ? form.filterFields
      : defaultCols;
    return names
      .map((fn) => (table.fields || []).find((x) => x.name === fn))
      .filter((f) => Boolean(f) && !f.encrypted && !f.hidden);
  })();

  const root = el('div', { className: 'work-list-page', 'data-testid': 'view-work-list' });
  container.appendChild(root);

  // No permission state when form or table is not visible in metadata
  if (!form || !table) {
    root.appendChild(
      el('section', {
        className: 'state-panel',
        role: 'alert',
        'data-testid': 'work-state-no-permission',
      }, [
        el('h1', { text: t('ui.work.states.noPermissionTitle') }),
        el('p', { text: t('ui.work.states.noPermissionDesc') }),
        el('div', { className: 'state-panel-actions' }, [
          el('a', {
            href: appName ? `/app/${encodeURIComponent(appName)}` : '/',
            className: 'btn btn-primary',
            'data-nav': 'true',
            text: t('ui.area.backHome'),
          }),
        ]),
      ]),
    );
    return () => { cancelled = true; };
  }

  const pageTitle = form.label || form.name;
  const noticeHost = el('div', { className: 'form-stack' }, listNotice);
  listNotice = null;
  const statusHost = el('div');
  const selectionBar = el('div', { className: 'selection-bar', hidden: true, 'data-testid': 'list-selection-bar' });
  const chipHost = el('div');
  // Wide screens scroll the records here, under a fixed head (work.css).
  const tableHost = el('div', { className: 'list-scroll', 'data-page-scroll': 'true', tabindex: '-1' });
  const pagerHost = el('div', { className: 'work-pager', 'data-testid': 'list-pager' });
  const savedFilterHost = el('div', { className: 'saved-filters-row' });

  const searchInput = el('input', {
    type: 'search',
    className: 'input list-search-input',
    placeholder: t('ui.work.list.searchPlaceholder'),
    'aria-label': t('ui.work.list.searchPlaceholder'),
    'data-testid': 'list-search-input',
    value: search,
  });

  const filterFieldSel = el('select', {
    className: 'select list-filter-field',
    'aria-label': t('ui.work.list.filterField'),
    'data-testid': 'list-filter-field',
  }, [
    el('option', { value: '', text: t('ui.work.list.allFields') }),
    ...filterableFields.map((f) => el('option', { value: f.name, text: f.label || f.name })),
  ]);

  const filterOpSel = el('select', {
    className: 'select list-filter-op',
    'aria-label': t('ui.work.list.filterOperator'),
    'data-testid': 'list-filter-op',
    hidden: true,
  });

  const filterValueHost = el('div', { className: 'list-filter-value-wrap' });
  let currentFilterValInput = null;

  function syncFilterControls() {
    clearNode(filterOpSel);
    clearNode(filterValueHost);
    currentFilterValInput = null;
    const fName = filterFieldSel.value;
    if (!fName) {
      filterOpSel.hidden = true;
      return;
    }
    const fMeta = filterableFields.find((f) => f.name === fName);
    const ops = filterOperatorsForField(fMeta);
    filterOpSel.hidden = ops.length <= 1;
    for (const op of ops) {
      filterOpSel.appendChild(el('option', { value: op, text: t(`ui.work.filterOp.${op}`) }));
    }
    if (fMeta?.type === 'boolean') {
      const sel = el('select', { className: 'select', 'aria-label': fMeta.label || fMeta.name, 'data-testid': 'list-filter-value' }, [
        el('option', { value: 'true', text: t('ui.work.yes') }),
        el('option', { value: 'false', text: t('ui.work.no') }),
      ]);
      currentFilterValInput = sel;
      filterValueHost.appendChild(sel);
    } else if (fMeta?.type === 'enum') {
      const enumDef = enums.find((e) => e.name === fMeta.enumName);
      const sel = el('select', { className: 'select', 'aria-label': fMeta.label || fMeta.name, 'data-testid': 'list-filter-value' }, [
        ...(enumDef?.values || []).map((v) =>
          el('option', { value: String(v.value), text: v.label || v.name }),
        ),
      ]);
      currentFilterValInput = sel;
      filterValueHost.appendChild(sel);
    } else {
      const input = el('input', {
        type: fMeta?.type === 'date' ? 'date' : 'text',
        className: 'input',
        placeholder: fMeta?.label || fMeta?.name || '',
        'aria-label': fMeta?.label || fMeta?.name || '',
        'data-testid': 'list-filter-value',
      });
      currentFilterValInput = input;
      filterValueHost.appendChild(input);
    }
  }
  filterFieldSel.addEventListener('change', syncFilterControls);

  function clearSelection() {
    selectedIds.clear();
    renderTable();
    renderSelectionBar();
  }

  function renderSelectionBar() {
    clearNode(selectionBar);
    const phone = isPhone();
    if (selectedIds.size === 0 && !(phone && selecting)) {
      selectionBar.hidden = true;
      return;
    }
    selectionBar.hidden = false;
    selectionBar.appendChild(
      el('span', { text: t('ui.work.list.selectedCount', { count: selectedIds.size }) }),
    );
    const clearBtn = el('button', {
      type: 'button',
      className: 'btn btn-quiet btn-sm',
      text: t('ui.work.list.clearSelection'),
      onClick: clearSelection,
    });
    if (!phone) {
      selectionBar.appendChild(clearBtn);
      return;
    }
    const allSelected = rows.length > 0 && rows.every((r) => selectedIds.has(r.id));
    appendChildren(selectionBar, el('div', { className: 'row-actions' }, [
      el('label', { className: 'phone-select-page' }, [
        el('input', {
          type: 'checkbox',
          checked: allSelected,
          'data-testid': 'list-select-all',
          onChange: () => toggleSelectAll(!allSelected),
        }),
        t('ui.work.list.selectPage'),
      ]),
      clearBtn,
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': 'list-select-done',
        text: t('ui.work.lines.done'),
        onClick: () => {
          selecting = false;
          clearSelection();
          menuBtn.focus();
        },
      }),
    ]));
  }

  // Redrawing replaces the control that was pressed: focus goes to its replacement.
  function refocus(testId) {
    root.querySelector?.(`[data-testid="${testId}"]`)?.focus?.();
  }

  function toggleSelectAll(checked) {
    if (checked) {
      for (const r of rows) selectedIds.add(r.id);
    } else {
      selectedIds.clear();
    }
    renderTable();
    renderSelectionBar();
    refocus('list-select-all');
  }

  function renderSavedFilters() {
    clearNode(savedFilterHost);
    if (savedFilters.length === 0) return;
    savedFilterHost.appendChild(el('span', { className: 'muted-text', text: `${t('ui.work.list.savedFilters')}: ` }));
    for (const sf of savedFilters) {
      savedFilterHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-sm saved-filter-chip',
          text: sf.name,
          onClick: () => {
            closeSheet();
            try {
              const saved = readSavedQuery(sf.query, table.fields);
              search = saved.search;
              searchInput.value = search;
              fieldFilters = saved.fieldFilters;
              if (saved.sortKey) {
                sortKey = saved.sortKey;
                sortDir = saved.sortDir === 'asc' ? 'asc' : 'desc';
              }
              page = 1;
              void loadRecords();
            } catch {
              /* ignore malformed saved query */
            }
          },
        }),
      );
    }
  }

  // A saved condition holds the stored value only: show a choice by its label.
  function filterValueText(field, value) {
    if (field?.type !== 'enum' && field?.type !== 'boolean') return value;
    return formatFieldValue(field, value, { enums, yesLabel: t('ui.work.yes'), noLabel: t('ui.work.no') });
  }

  function renderActiveFilterChips() {
    if (fieldFilters.length === 0) return null;
    return el('div', { className: 'active-filters-row', 'data-testid': 'active-filter-chips' }, [
      ...fieldFilters.map((ff, idx) => {
        const fMeta = filterableFields.find((f) => f.name === ff.field);
        const label = fMeta?.label || ff.field;
        return el('span', { className: 'badge badge-neutral filter-chip' }, [
          `${label} ${t(`ui.work.filterOp.${ff.operator}`)} ${ff.displayValue || filterValueText(fMeta, ff.value)}`,
          el('button', {
            type: 'button',
            className: 'chip-remove-btn',
            'aria-label': t('ui.common.remove'),
            text: '×',
            onClick: () => {
              fieldFilters.splice(idx, 1);
              page = 1;
              void loadRecords();
            },
          }),
        ]);
      }),
    ]);
  }

  function renderTable() {
    listShown = true;
    syncFilterToggleLabel();
    const top = tableHost.scrollTop;
    clearNode(chipHost);
    const chips = renderActiveFilterChips();
    if (chips) chipHost.appendChild(chips);
    clearNode(tableHost);

    const hasFilters = Boolean(search.trim() || fieldFilters.length > 0);
    const emptyNode = el('section', {
      className: 'state-panel',
      'data-testid': 'work-state-empty',
    }, [
      el('h2', { text: hasFilters ? t('ui.work.states.noMatchesTitle') : t('ui.work.states.emptyTitle') }),
      el('p', { text: hasFilters ? t('ui.work.states.noMatchesDesc') : t('ui.work.states.emptyDesc') }),
      el('div', { className: 'state-panel-actions' }, [
        hasFilters
          ? el('button', {
              type: 'button',
              className: 'btn',
              text: t('ui.work.list.clearFilters'),
              onClick: () => {
                search = '';
                searchInput.value = '';
                fieldFilters = [];
                page = 1;
                void loadRecords();
              },
            })
          : null,
        table?.allowed?.create !== false
          ? el('a', {
              href: `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}/new`,
              className: 'btn',
              'data-nav': 'true',
              'data-testid': 'btn-empty-new-record',
              text: t('ui.work.list.newRecord'),
            })
          : null,
      ]),
    ]);

    tableHost.appendChild(
      renderListLayout({
        form,
        table,
        enums,
        rows,
        lookups,
        locale,
        sortKey,
        sortDir,
        visibleFields,
        selectedIds,
        showSelection: true,
        onSort: (fieldName) => {
          if (sortKey === fieldName) {
            sortDir = sortDir === 'asc' ? 'desc' : 'asc';
          } else {
            sortKey = fieldName;
            sortDir = 'asc';
          }
          page = 1;
          void loadRecords();
        },
        onRowClick: (row) => {
          void router.navigate(`/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}/${encodeURIComponent(row.id)}`);
        },
        onEditClick: (row) => {
          void router.navigate(`/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}/${encodeURIComponent(row.id)}`);
        },
        onToggleSelect: (id) => {
          if (selectedIds.has(id)) selectedIds.delete(id);
          else selectedIds.add(id);
          renderTable();
          renderSelectionBar();
          if (isPhone()) refocus(`select-row-${id}`);
        },
        onToggleSelectAll: toggleSelectAll,
        emptyNode,
        phone: isPhone()
          ? {
              selecting,
              hrefOf: (row) => `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}/${encodeURIComponent(row.id)}`,
              nameOf: (row) => recordTitleText({
                table,
                record: row,
                tables: meta.tables,
                enums,
                lookups,
                locale,
                yesLabel: t('ui.work.yes'),
                noLabel: t('ui.work.no'),
                unavailableLabel: t('ui.work.lookup.unavailable'),
              }) || `${pageTitle} #${row.id}`,
              onDetails: openRowDetails,
            }
          : null,
      }),
    );
    tableHost.setAttribute('data-drawn', '');
    // Ticking a row redraws the table; the records stay where they were.
    if (top) tableHost.scrollTop = top;
  }

  function renderPager() {
    clearNode(pagerHost);
    const totalPages = Math.max(1, Math.ceil(total / pageSize));
    const start = total === 0 ? 0 : (page - 1) * pageSize + 1;
    const end = Math.min(total, page * pageSize);

    pagerHost.appendChild(
      el('span', { className: 'muted-text', 'data-testid': 'list-total-count', text: t('ui.work.list.showingRange', { start, end, total }) }),
    );
    pagerHost.appendChild(
      el('div', { className: 'row-actions' }, [
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          disabled: page <= 1,
          'data-testid': 'pager-prev',
          text: t('ui.work.list.prev'),
          onClick: () => { page -= 1; void loadRecords(); },
        }),
        el('span', { className: 'muted-text', text: `${page} / ${totalPages}` }),
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          disabled: page >= totalPages,
          'data-testid': 'pager-next',
          text: t('ui.work.list.next'),
          onClick: () => { page += 1; void loadRecords(); },
        }),
      ]),
    );
  }

  function openRowDetails(name, cells) {
    closeSheet = openSheet({
      title: name,
      closeLabel: t('ui.common.close'),
      body: el('dl', { className: 'phone-details', 'data-testid': 'row-details' }, cells.map(([label, value]) =>
        el('div', null, [el('dt', { text: label }), el('dd', { text: value })]))),
    });
  }

  async function loadSavedFilters() {
    try {
      const res = await api.get(`/api/data/${encodeURIComponent(table.name)}/filters`);
      if (cancelled) return;
      savedFilters = Array.isArray(res?.filters) ? res.filters : [];
      renderSavedFilters();
    } catch {
      /* non-blocking */
    }
  }

  async function loadRecords() {
    const seq = ++loadSeq;
    const stale = () => cancelled || seq !== loadSeq;
    listShown = false;
    tableHost.removeAttribute('data-drawn');
    clearNode(statusHost);
    clearNode(tableHost);
    tableHost.appendChild(el('p', { className: 'muted-text', role: 'status', text: t('ui.common.loading') }));
    if (isPhone()) {
      tableHost.appendChild(el('ul', { className: 'phone-list phone-skeleton', 'aria-hidden': 'true' },
        Array.from({ length: 7 }, () => el('li'))));
    }

    const params = buildListParams({
      limit: pageSize,
      offset: (page - 1) * pageSize,
      sortKey,
      sortDir,
      search,
      fieldFilters,
    });
    const qs = new URLSearchParams(params).toString();
    try {
      const res = await api.get(`/api/data/${encodeURIComponent(table.name)}?${qs}`);
      if (stale()) return;
      const data = Array.isArray(res?.data) ? res.data : [];
      // Names are read into a copy, so those of a dropped answer are not kept.
      const names = Object.fromEntries(Object.entries(lookups).map(([name, ids]) => [name, { ...ids }]));
      await resolveLookupLabels({
        api,
        table,
        rows: data,
        lookups: names,
        unavailableLabel: t('ui.work.lookup.unavailable'),
      });
      if (stale()) return;
      rows = data;
      total = typeof res?.total === 'number' ? res.total : rows.length;
      lookups = names;
      renderTable();
      renderPager();
      renderSelectionBar();
    } catch (err) {
      if (stale()) return;
      clearNode(tableHost);
      clearNode(pagerHost);
      if (err instanceof ApiError && (err.status === 403 || err.status === 404)) {
        tableHost.appendChild(
          el('section', {
            className: 'state-panel',
            role: 'alert',
            'data-testid': 'work-state-no-permission',
          }, [
            el('h2', { text: t('ui.work.states.noPermissionTitle') }),
            el('p', { text: t('ui.work.states.noPermissionDesc') }),
          ]),
        );
      } else {
        tableHost.appendChild(
          el('section', {
            className: 'state-panel',
            role: 'alert',
            'data-testid': 'work-state-error',
          }, [
            el('h2', { text: t('ui.work.states.loadErrorTitle') }),
            el('p', { text: t('ui.work.states.loadErrorDesc') }),
            renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
            el('div', { className: 'state-panel-actions' }, [
              el('button', {
                type: 'button',
                className: 'btn btn-primary',
                'data-testid': 'btn-retry-list',
                // Retry goes on to the place the person came back to.
                'data-keep-scroll': true,
                text: t('ui.common.retry'),
                onClick: () => void loadRecords(),
              }),
            ]),
          ]),
        );
      }
    }
  }

  function openColumnsModal() {
    let closeModal = () => {};
    const draft = new Set(visibleFields);
    const body = el('div', { className: 'tag-list' }, defaultCols.map((fn) => {
      const f = (table.fields || []).find((x) => x.name === fn);
      const cb = el('input', {
        type: 'checkbox',
        checked: draft.has(fn),
        onChange: () => {
          if (cb.checked) draft.add(fn);
          else if (draft.size > 1) draft.delete(fn);
          else cb.checked = true;
        },
      });
      return el('label', { className: 'checkbox-row' }, [cb, f?.label || fn]);
    }));
    closeModal = openModal({
      title: t('ui.work.list.columns'),
      closeLabel: t('ui.common.close'),
      body,
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          text: t('ui.common.apply'),
          onClick: () => {
            visibleFields = defaultCols.filter((fn) => draft.has(fn));
            closeModal('apply');
            renderTable();
          },
        }),
      ],
    });
  }

  function openSaveFilterModal() {
    let closeModal = () => {};
    const nameInput = el('input', {
      id: 'save-filter-name',
      type: 'text',
      className: 'input',
      required: true,
      placeholder: t('ui.work.list.savedFilterPlaceholder'),
    });
    const errHost = el('div');
    closeModal = openModal({
      title: t('ui.work.list.saveFilter'),
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack' }, [
        errHost,
        el('div', { className: 'field' }, [
          el('label', { for: 'save-filter-name', text: t('ui.work.list.savedFilterName') }),
          nameInput,
        ]),
      ]),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          text: t('ui.common.save'),
          onClick: async () => {
            const name = nameInput.value.trim();
            if (!name) return;
            try {
              const query = buildListParams({ sortKey, sortDir, search, fieldFilters });
              await api.post(`/api/data/${encodeURIComponent(table.name)}/filters`, { name, query });
              closeModal('saved');
              notify('success', t('ui.work.list.filterSaved'));
              await loadSavedFilters();
            } catch (err) {
              clearNode(errHost);
              errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
            }
          },
        }),
      ],
    });
  }

  // A phone has no column headers to sort by: the filter sheet holds the same sort state.
  const sortFieldSel = el('select', { className: 'select list-filter-field', 'data-testid': 'list-sort-field' });
  const sortDirSel = el('select', { className: 'select list-filter-field', 'data-testid': 'list-sort-dir' }, [
    el('option', { value: 'asc', text: t('ui.work.list.sortAsc') }),
    el('option', { value: 'desc', text: t('ui.work.list.sortDesc') }),
  ]);
  function phoneSortControls() {
    const names = visibleFields.filter((n) => n !== 'id');
    if (sortKey !== 'id' && !names.includes(sortKey)) names.push(sortKey);
    const fields = names.map((n) => table.fields.find((f) => f.name === n)).filter((f) => f && !f.encrypted);
    clearNode(sortFieldSel);
    appendChildren(sortFieldSel, [
      el('option', { value: 'id', text: t('ui.work.list.sortDefault') }),
      ...fields.map((f) => el('option', { value: f.name, text: f.label || f.name })),
    ]);
    sortFieldSel.value = sortKey;
    sortDirSel.value = sortDir;
    return [
      el('label', { className: 'field' }, [t('ui.work.list.sortBy'), sortFieldSel]),
      el('label', { className: 'field' }, [t('ui.work.list.sortDirection'), sortDirSel]),
    ];
  }
  const applyFilterBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'list-apply-filter',
    text: t('ui.work.list.applyFilter'),
    onClick: () => {
      search = searchInput.value.trim();
      // The sort controls are on screen only in the phone's sheet.
      if (sortFieldSel.isConnected) {
        sortKey = sortFieldSel.value;
        sortDir = sortDirSel.value;
      }
      const fName = filterFieldSel.value;
      if (fName && currentFilterValInput && currentFilterValInput.value !== '') {
        const op = filterOpSel.value || 'eq';
        const val = currentFilterValInput.value;
        const displayValue = currentFilterValInput.selectedOptions?.[0]?.textContent || val;
        fieldFilters = withCondition(fieldFilters, { field: fName, operator: op, value: val, displayValue });
        filterFieldSel.value = '';
        syncFilterControls();
      }
      page = 1;
      void loadRecords();
    },
  });

  searchInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      applyFilterBtn.click();
    }
  });

  const exportCsvBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    'data-testid': 'btn-export-csv',
    hidden: !isPart2FeatureBuilt('export'),
    text: t('ui.work.part2.exportCsv'),
    onClick: () => void triggerExport({
      tableName: table.name,
      format: 'csv',
      queryParams: buildListParams({ sortKey, sortDir, search, fieldFilters }),
      notify,
    }),
  });
  const exportXlsxBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    'data-testid': 'btn-export-xlsx',
    hidden: !isPart2FeatureBuilt('export'),
    text: t('ui.work.part2.exportXlsx'),
    onClick: () => void triggerExport({
      tableName: table.name,
      format: 'xlsx',
      queryParams: buildListParams({ sortKey, sortDir, search, fieldFilters }),
      notify,
    }),
  });
  const importBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    'data-testid': 'btn-import-records',
    hidden: !isPart2FeatureBuilt('tableImport'),
    text: t('ui.work.part2.importTitle'),
    onClick: () => openImportDialog({
      tableName: table.name,
      tableLabel: table.label || table.name,
      tableFields: table.fields || [],
      onImported: () => void loadRecords(),
    }),
  });

  const newBtn = table?.allowed?.create !== false
    ? el('a', {
        href: `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}/new`,
        className: 'btn btn-primary btn-sm',
        'data-nav': 'true',
        'data-testid': 'btn-new-record',
        text: t('ui.work.list.newRecord'),
      })
    : null;
  // Allowed reports from server metadata
  const reportLinks = (meta.reports || []).filter((r) => r.dataSource === table.name).map((rpt) =>
    el('a', {
      href: `/report/${encodeURIComponent(rpt.name)}`,
      className: 'btn btn-quiet btn-sm',
      'data-nav': 'true',
      text: rpt.label || rpt.name,
    }));
  const columnsBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    text: t('ui.work.list.columns'),
    onClick: openColumnsModal,
  });
  const saveFilterBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    text: t('ui.work.list.saveFilter'),
    onClick: openSaveFilterModal,
  });
  const selectBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'list-select-mode',
    text: t('ui.work.list.select'),
    onClick: () => {
      selecting = true;
      renderTable();
      renderSelectionBar();
    },
  });
  const menuBtn = el('button', {
    type: 'button',
    className: 'btn phone-menu-btn',
    'aria-label': t('ui.work.list.moreActions'),
    'aria-haspopup': 'dialog',
    'data-testid': 'list-overflow',
    text: '⋮',
    onClick: () => {
      const items = [exportCsvBtn, exportXlsxBtn, importBtn, ...reportLinks, columnsBtn, saveFilterBtn, selectBtn];
      closeSheet = openSheet({
        title: t('ui.work.list.moreActions'),
        closeLabel: t('ui.common.close'),
        cardClass: 'sheet-menu',
        closeOnAction: true,
        body: items,
      });
    },
  });

  // Only show eyebrow above title when it adds something (avoid "ORDERS / Order")
  const norm = (s) => String(s || '').trim().toLowerCase().replace(/s$/, '');
  const tableLabelText = (table.label || table.name || '').trim();
  const showEyebrow = Boolean(tableLabelText) && norm(tableLabelText) !== norm(pageTitle);

  const pageHeader = el('div', { className: 'page-header' }, [
    el('div', null, [
      showEyebrow ? el('p', { className: 'page-eyebrow', text: tableLabelText }) : null,
      el('h1', { className: 'page-title', text: pageTitle }),
    ]),
  ]);
  const primaryActions = el('div', { className: 'action-bar-primary' });
  const secondaryActions = el('div', { className: 'action-bar-secondary' });
  const actionBar = el('div', { className: 'action-bar', 'data-testid': 'list-action-bar' }, [primaryActions, secondaryActions]);

  const toolbarCard = el('section', { className: 'work-toolbar-card' });
  const filterToggleBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'list-filter-toggle',
    'aria-haspopup': 'dialog',
    text: t('ui.work.list.filters'),
    onClick: () => {
      const body = el('div', { className: 'work-toolbar' }, [
        savedFilterHost, filterFieldSel, filterOpSel, filterValueHost, ...(isPhone() ? phoneSortControls() : []),
      ]);
      const close = openSheet({
        title: t('ui.work.list.filters'),
        closeLabel: t('ui.common.close'),
        cardClass: 'sheet-filters',
        body,
        footer: [
          el('button', {
            type: 'button',
            className: 'btn',
            text: t('ui.work.list.clearFilters'),
            onClick: () => {
              close('clear');
              search = '';
              searchInput.value = '';
              fieldFilters = [];
              page = 1;
              void loadRecords();
            },
          }),
          applyFilterBtn,
        ],
        onClose: () => { closeSheet = () => {}; },
      });
      closeSheet = close;
    },
  });
  applyFilterBtn.addEventListener('click', () => closeSheet());
  function syncFilterToggleLabel() {
    const count = fieldFilters.length + (search.trim() ? 1 : 0);
    filterToggleBtn.textContent = count > 0
      ? t('ui.work.list.filtersCount', { count })
      : t('ui.work.list.filters');
    filterToggleBtn.classList.toggle('has-filters', count > 0);
  }

  const toggleRow = el('div', { className: 'list-filter-toggle-row' });
  const toolbar = el('div', { className: 'work-toolbar' });
  const phoneSearchRow = el('div', { className: 'phone-search-row' });

  // One set of controls, placed for the width of the window.
  function arrange() {
    const phone = isPhone();
    const held = document.activeElement;
    const place = (host, nodes) => {
      clearNode(host);
      appendChildren(host, nodes);
    };
    pageHeader.classList.toggle('phone-page-head', phone);
    toolbarCard.classList.toggle('phone-search', phone);
    if (phone) {
      place(primaryActions, [newBtn]);
      place(secondaryActions, [menuBtn]);
      place(phoneSearchRow, [searchInput, filterToggleBtn]);
      place(toolbarCard, [phoneSearchRow]);
    } else {
      place(primaryActions, [exportCsvBtn, exportXlsxBtn, importBtn, ...reportLinks, columnsBtn, newBtn]);
      place(secondaryActions, []);
      place(toggleRow, [filterToggleBtn]);
      place(toolbar, [searchInput, filterFieldSel, filterOpSel, filterValueHost, applyFilterBtn, saveFilterBtn]);
      place(toolbarCard, [toggleRow, toolbar, savedFilterHost]);
    }
    if (held && held !== document.activeElement && root.contains?.(held)) held.focus();
  }

  // Title and actions share a line.
  pageHeader.appendChild(actionBar);
  root.appendChild(pageHeader);
  root.appendChild(toolbarCard);
  arrange();
  const stopWatchingWidth = onPhoneChange(() => {
    // Rows ticked on the wide screen stay in sight on the phone.
    selecting = selectedIds.size > 0;
    arrange();
    if (listShown) {
      renderTable();
      renderSelectionBar();
    }
  });

  root.appendChild(noticeHost);
  root.appendChild(statusHost);
  root.appendChild(selectionBar);
  root.appendChild(chipHost);
  root.appendChild(tableHost);
  root.appendChild(pagerHost);

  const onRecordSaved = (ev) => {
    const detail = ev?.detail;
    if (!detail || cancelled) return;
    if (detail.table === table.name && (!detail.app || detail.app === appName)) {
      void loadRecords();
    }
  };
  if (typeof window !== 'undefined') {
    window.addEventListener(RECORD_SAVED_EVENT, onRecordSaved);
  }

  void Promise.all([loadRecords(), loadSavedFilters()]);

  return () => {
    cancelled = true;
    closeSheet();
    stopWatchingWidth();
    if (typeof window !== 'undefined') {
      window.removeEventListener(RECORD_SAVED_EVENT, onRecordSaved);
    }
  };
}
