/**
 * Work List Page (P11 Part 1 #1, #8):
 *  - Columns from metadata with column visibility toggle
 *  - Search + typed filter by field type (encrypted fields excluded)
 *  - Saved filters per person & app (GET/POST /api/data/{table}/filters)
 *  - Sorting, paging, row selection
 *  - Choices shown as enum labels, lookups resolved to display names
 *  - Distinct states: Empty (with next step), No permission, Could not load (with Retry)
 *  - Card layout on 360px phone
 *  - Actions filtered by server metadata + Part 2 Export/Import/Reports entry points
 */

import { el, clearNode, renderBanner, openModal } from '../core/dom.js';
import { t, getLocale } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderListLayout } from './formRenderer.js';
import { buildListParams, filterOperatorsForField, resolveLookupLabels } from './logic.js';
import { openImportDialog, triggerExport, isPart2FeatureBuilt } from './part2.js';
import { RECORD_SAVED_EVENT } from './aiAssistant.js';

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

  const defaultCols = (Array.isArray(form?.listFields) && form.listFields.length > 0
    ? form.listFields
    : (form?.groups || []).flatMap((g) => g.fields || []).slice(0, 5)
  ).filter((fn) => {
    const f = (table?.fields || []).find((x) => x.name === fn);
    return Boolean(f) && !f.hidden;
  });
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
  const statusHost = el('div');
  const selectionBar = el('div', { className: 'selection-bar', hidden: true, 'data-testid': 'list-selection-bar' });
  const tableHost = el('div');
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

  function renderSelectionBar() {
    clearNode(selectionBar);
    if (selectedIds.size === 0) {
      selectionBar.hidden = true;
      return;
    }
    selectionBar.hidden = false;
    selectionBar.appendChild(
      el('span', { text: t('ui.work.list.selectedCount', { count: selectedIds.size }) }),
    );
    selectionBar.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        text: t('ui.work.list.clearSelection'),
        onClick: () => {
          selectedIds.clear();
          renderTable();
          renderSelectionBar();
        },
      }),
    );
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
            try {
              const q = typeof sf.query === 'string' ? JSON.parse(sf.query) : (sf.query || {});
              search = q.search || '';
              searchInput.value = search;
              fieldFilters = Array.isArray(q.fieldFilters) ? q.fieldFilters : [];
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

  function renderActiveFilterChips() {
    if (fieldFilters.length === 0) return null;
    return el('div', { className: 'active-filters-row', 'data-testid': 'active-filter-chips' }, [
      ...fieldFilters.map((ff, idx) => {
        const fMeta = filterableFields.find((f) => f.name === ff.field);
        const label = fMeta?.label || ff.field;
        return el('span', { className: 'badge badge-info filter-chip' }, [
          `${label} ${t(`ui.work.filterOp.${ff.operator}`)} ${ff.displayValue || ff.value}`,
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
    clearNode(tableHost);
    const chips = renderActiveFilterChips();
    if (chips) tableHost.appendChild(chips);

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
              className: 'btn btn-primary',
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
        },
        onToggleSelectAll: (checked) => {
          if (checked) {
            for (const r of rows) selectedIds.add(r.id);
          } else {
            selectedIds.clear();
          }
          renderTable();
          renderSelectionBar();
        },
        emptyNode,
      }),
    );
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
    clearNode(statusHost);
    clearNode(tableHost);
    tableHost.appendChild(el('p', { className: 'muted-text', role: 'status', text: t('ui.common.loading') }));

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
      if (cancelled) return;
      rows = Array.isArray(res?.data) ? res.data : [];
      total = typeof res?.total === 'number' ? res.total : rows.length;
      await resolveLookupLabels({
        api,
        table,
        rows,
        lookups,
        unavailableLabel: t('ui.work.lookup.unavailable'),
      });
      if (cancelled) return;
      renderTable();
      renderPager();
      renderSelectionBar();
    } catch (err) {
      if (cancelled) return;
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
              const query = buildListParams({ sortKey, sortDir, search });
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

  const applyFilterBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'list-apply-filter',
    text: t('ui.work.list.applyFilter'),
    onClick: () => {
      search = searchInput.value.trim();
      const fName = filterFieldSel.value;
      if (fName && currentFilterValInput && currentFilterValInput.value !== '') {
        const op = filterOpSel.value || 'eq';
        const val = currentFilterValInput.value;
        const displayValue = currentFilterValInput.selectedOptions?.[0]?.textContent || val;
        fieldFilters.push({ field: fName, operator: op, value: val, displayValue });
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
    className: 'btn btn-sm',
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
    className: 'btn btn-sm',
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
    className: 'btn btn-sm',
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

  const actionButtons = [
    table?.allowed?.create !== false
      ? el('a', {
          href: `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}/new`,
          className: 'btn btn-primary btn-sm',
          'data-nav': 'true',
          'data-testid': 'btn-new-record',
          text: t('ui.work.list.newRecord'),
        })
      : null,
    el('button', {
      type: 'button',
      className: 'btn btn-sm',
      text: t('ui.work.list.columns'),
      onClick: openColumnsModal,
    }),
    exportCsvBtn,
    exportXlsxBtn,
    importBtn,
  ];

  // Allowed reports from server metadata
  for (const rpt of (meta.reports || []).filter((r) => r.dataSource === table.name)) {
    actionButtons.push(
      el('a', {
        href: `/report/${encodeURIComponent(rpt.name)}`,
        className: 'btn btn-sm',
        'data-nav': 'true',
        text: rpt.label || rpt.name,
      }),
    );
  }

  // Only show eyebrow above title when it adds something (avoid "ORDERS / Order")
  const norm = (s) => String(s || '').trim().toLowerCase().replace(/s$/, '');
  const tableLabelText = (table.label || table.name || '').trim();
  const showEyebrow = Boolean(tableLabelText) && norm(tableLabelText) !== norm(pageTitle);

  root.appendChild(
    el('div', { className: 'page-header' }, [
      el('div', null, [
        showEyebrow ? el('p', { className: 'page-eyebrow', text: tableLabelText }) : null,
        el('h1', { className: 'page-title', text: pageTitle }),
      ]),
      el('div', { className: 'page-actions' }, actionButtons),
    ]),
  );

  let filtersExpanded = false;
  const toolbarCard = el('section', { className: 'card work-toolbar-card is-collapsed' });
  const filterToggleBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'list-filter-toggle',
    'aria-expanded': 'false',
    text: t('ui.work.list.filters'),
    onClick: () => {
      filtersExpanded = !filtersExpanded;
      toolbarCard.classList.toggle('is-collapsed', !filtersExpanded);
      filterToggleBtn.setAttribute('aria-expanded', filtersExpanded ? 'true' : 'false');
    },
  });
  function syncFilterToggleLabel() {
    const count = fieldFilters.length + (search.trim() ? 1 : 0);
    filterToggleBtn.textContent = count > 0
      ? t('ui.work.list.filtersCount', { count })
      : t('ui.work.list.filters');
  }
  applyFilterBtn.addEventListener('click', () => {
    syncFilterToggleLabel();
  });

  toolbarCard.appendChild(el('div', { className: 'list-filter-toggle-row' }, [filterToggleBtn]));
  toolbarCard.appendChild(
    el('div', { className: 'work-toolbar' }, [
      searchInput,
      filterFieldSel,
      filterOpSel,
      filterValueHost,
      applyFilterBtn,
      el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        text: t('ui.work.list.saveFilter'),
        onClick: openSaveFilterModal,
      }),
    ]),
  );
  toolbarCard.appendChild(savedFilterHost);
  root.appendChild(toolbarCard);

  root.appendChild(statusHost);
  root.appendChild(selectionBar);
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
    if (typeof window !== 'undefined') {
      window.removeEventListener(RECORD_SAVED_EVENT, onRecordSaved);
    }
  };
}
