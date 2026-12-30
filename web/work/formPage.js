/**
 * Work Form Page (P11 Part 1 #2-#8):
 *  - Uses the shared formRenderer (`renderFormLayout`) — same renderer as Designer preview
 *  - Header + lines saved together via `_fw_lines`
 *  - Inline field errors + top error summary with focus links
 *  - Optimistic concurrency conflict (409): side-by-side comparison, user chooses per field
 *  - Server drafts (POST /api/data/{table}/drafts), offered on return, scoped per person + app
 *  - Dirty-draft guard so leaving with unsaved changes asks once
 *  - Delete confirmation explaining in words what is removed, cleared, or blocked
 *  - Record history in words (honest unavailable state if backend route is absent)
 *  - Encrypted fields show mask and are never sent back unchanged
 *  - Allowed actions bar from server metadata + Part 2 Attachments & Embedded Charts
 */

import { el, clearNode, renderBanner, openModal, isPhone } from '../core/dom.js';
import { t, getLocale } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { ENCRYPTED_FIELD_MASK, formatFieldValue, formatDateLocale, recordTitleText } from './format.js';
import {
  buildWritablePayload,
  validateRecord,
  buildConflictEntries,
  resolveConflictRecord,
  saveDraftRef,
  loadDraftRef,
  clearDraftRef,
  describeDeleteImpact,
  describeHistoryEntry,
  resolveLookupLabels,
  reportParameterKey,
} from './logic.js';
import { applyLookupLabels, renderFormLayout } from './formRenderer.js';
import { createLineGridController } from './lineGrid.js';
import {
  createFunctionInputs,
  functionErrorBanner,
  loadFunctionContract,
  functionDoneNodes,
} from './functionInputs.js';
import { renderAttachmentPanel, renderEmbeddedChart } from './part2.js';
import { leaveListNotice } from './listPage.js';
import { RECORD_SAVED_EVENT } from './aiAssistant.js';

export function mountFormPage(container, context) {
  const { route, state, router, notify, scoped } = context;
  const appName = route.params.app;
  const formName = route.params.form;
  const recordId = route.params.id;
  const isNew = recordId === 'new';
  const meta = state.meta || {};
  const form = (meta.forms || []).find((f) => f && f.name === formName) || null;
  const table = form ? (meta.tables || []).find((tb) => tb && tb.name === form.table) || null : null;
  const enums = meta.enums || [];
  const locale = getLocale();

  const dirtyScope = { app: appName, model: 'work-form', object: `${formName}:${recordId}` };

  let cancelled = false;
  let baseRecord = {};
  let record = {};
  let draftToken = '';
  let lookups = {};
  let errors = [];
  let dirty = false;
  let saving = false;
  const lineControllers = [];

  const root = el('div', { className: 'work-form-page', 'data-testid': 'view-work-form' });
  container.appendChild(root);

  if (!form || !table) {
    root.appendChild(
      el('section', { className: 'state-panel', role: 'alert', 'data-testid': 'work-state-no-permission' }, [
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

  const draftOfferHost = el('div');
  const errorSummaryHost = el('div');
  const statusHost = el('div');
  const formHost = el('div');
  const historyHost = el('div');
  const extrasHost = el('div', { className: 'form-stack' });

  function markDirty() {
    dirty = true;
    scoped.setDirty(dirtyScope, true, form.label || form.name);
  }

  function clearDirty() {
    dirty = false;
    scoped.clearDirtyFor(dirtyScope);
  }

  // A lookup reached by the form itself keeps its sheet closed on a phone.
  function focusField(name) {
    const target = document.getElementById(`field-${name}`);
    if (target?.getAttribute('role') === 'combobox' && isPhone()) target.dataset.keepClosed = '1';
    target?.focus?.();
  }

  function renderErrorSummary() {
    clearNode(errorSummaryHost);
    if (errors.length === 0) return;
    errorSummaryHost.appendChild(
      el('div', {
        className: 'banner banner-error error-summary',
        role: 'alert',
        'data-testid': 'form-error-summary',
      }, [
        el('div', { className: 'banner-body' }, [
          el('strong', { text: t('ui.work.validation.summaryTitle', { count: errors.length }) }),
          el('ul', { className: 'error-summary-list' }, errors.map((err) =>
            el('li', null, [
              err.field
                ? el('a', {
                    href: `#field-${err.field}`,
                    onClick: (e) => {
                      e.preventDefault();
                      focusField(err.field);
                    },
                    text: err.message,
                  })
                : err.message,
            ]),
          )),
        ]),
      ]),
    );
  }

  async function searchLookup(refTable, query) {
    const qs = new URLSearchParams({
      lookup: '1',
      limit: '25',
      ...(query ? { search: query } : {}),
    }).toString();
    const res = await api.get(`/api/data/${encodeURIComponent(refTable)}?${qs}`);
    const hits = Array.isArray(res?.data) ? res.data : [];
    lookups[refTable] = lookups[refTable] || {};
    for (const h of hits) {
      lookups[refTable][h.id] = h.display || String(h.id);
    }
    return hits;
  }

  // Names for the ids the header and the saved lines show. The form does not wait for
  // them and is not rebuilt, so nothing is marked changed and focus stays.
  async function nameReferences() {
    await resolveLookupLabels({
      api,
      sources: [{ table, rows: [record] }, ...lineControllers.map((lc) => ({ table: lc.table, rows: lc.rows() }))],
      lookups,
      unavailableLabel: t('ui.work.lookup.unavailable'),
      showIdFirst: true,
    });
    if (!cancelled) {
      applyLookupLabels(document.body, lookups);
      for (const lc of lineControllers) lc.showNames();
      syncTabTitle();
    }
  }

  async function applyCopyFields(field, nextId) {
    const copyFields = field.reference?.copyFields;
    if (!Array.isArray(copyFields) || copyFields.length === 0 || !nextId) return;
    try {
      const target = await api.get(`/api/data/${encodeURIComponent(field.reference.table)}/${encodeURIComponent(nextId)}`);
      for (const cf of copyFields) {
        if (target && Object.prototype.hasOwnProperty.call(target, cf.from)) {
          record[cf.to] = target[cf.from];
        }
      }
      // The rebuilt form takes the focused control with it: put focus back.
      const focusedId = formHost.contains(document.activeElement) ? document.activeElement.id : '';
      renderForm();
      const again = focusedId ? formHost.querySelector(`#${CSS.escape(focusedId)}`) : null;
      if (again) {
        if (again.getAttribute('role') === 'combobox') again.dataset.keepClosed = '1';
        again.focus();
      }
    } catch {
      /* server will also enforce copyFields on save */
    }
  }

  function renderForm() {
    clearNode(formHost);
    formHost.appendChild(
      renderFormLayout({
        form,
        table,
        enums,
        record,
        createMode: isNew,
        locale,
        errors,
        lookups,
        appName,
        forms: meta.forms || [],
        onFieldChange: (field, nextVal) => {
          record[field.name] = nextVal;
          markDirty();
          if (isNew && draftToken) {
            saveDraftRef(scoped, {
              app: appName,
              form: formName,
              recordId: 'new',
              token: draftToken,
              expiresAt: null,
              table: table.name,
              values: { ...record },
            });
          }
          if (field.type === 'reference') {
            void applyCopyFields(field, nextVal);
          }
        },
        onSearchLookup: searchLookup,
        linesRenderer: () => {
          if (lineControllers.length === 0) return null;
          const wrap = el('div', { className: 'form-stack work-lines-wrap' });
          for (const lc of lineControllers) wrap.appendChild(lc.element);
          return wrap;
        },
      }),
    );
    void nameReferences();
  }

  function destroyLineControllers() {
    for (const lc of lineControllers) lc.destroy();
    lineControllers.length = 0;
  }

  async function buildLineControllers() {
    destroyLineControllers();
    const lineConfigs = Array.isArray(form.lines) ? form.lines : [];
    for (const lc of lineConfigs) {
      const lineTable = (meta.tables || []).find((tb) => tb && tb.name === lc.table);
      if (!lineTable) continue;
      let initialRows = [];
      if (!isNew && lc.refField) {
        try {
          const qs = new URLSearchParams({
            [`filter.${lc.refField}.eq`]: String(recordId),
            limit: '200',
          }).toString();
          const res = await api.get(`/api/data/${encodeURIComponent(lc.table)}?${qs}`);
          initialRows = Array.isArray(res?.data) ? res.data : [];
        } catch {
          initialRows = [];
        }
      }
      const ctrl = createLineGridController({
        lineConfig: lc,
        lineTable,
        enums,
        lookups,
        locale,
        initialRows,
        onDirty: markDirty,
        onSearchLookup: searchLookup,
        appName,
        forms: meta.forms || [],
        storageKey: ['formalys:line-widths', state.user?.id ?? '', appName, formName, lc.table]
          .map((part) => encodeURIComponent(part))
          .join(':'),
      });
      lineControllers.push(ctrl);
    }
  }

  function openConflictModal(serverRecord) {
    const entries = buildConflictEntries({
      table,
      baseRecord,
      localRecord: record,
      serverRecord,
    });
    const choices = {};
    for (const entry of entries) {
      choices[entry.field] = entry.defaultChoice;
    }

    let closeModal = () => {};
    const yesLabel = t('ui.work.yes');
    const noLabel = t('ui.work.no');

    const tableRows = entries.map((entry) => {
      const localDisplay = entry.fieldMeta.encrypted
        ? (entry.localValue ? ENCRYPTED_FIELD_MASK : '—')
        : (formatFieldValue(entry.fieldMeta, entry.localValue, { locale, enums, lookups, yesLabel, noLabel }) || '—');
      const serverDisplay = entry.fieldMeta.encrypted
        ? (entry.serverValue ? ENCRYPTED_FIELD_MASK : '—')
        : (formatFieldValue(entry.fieldMeta, entry.serverValue, { locale, enums, lookups, yesLabel, noLabel }) || '—');

      const radioName = `conflict-${entry.field}`;
      const localRadio = el('input', {
        type: 'radio',
        name: radioName,
        checked: choices[entry.field] === 'local',
        'data-testid': `conflict-keep-local-${entry.field}`,
        onChange: () => { choices[entry.field] = 'local'; },
      });
      const serverRadio = el('input', {
        type: 'radio',
        name: radioName,
        checked: choices[entry.field] === 'server',
        'data-testid': `conflict-use-server-${entry.field}`,
        onChange: () => { choices[entry.field] = 'server'; },
      });

      return el('tr', { 'data-testid': `conflict-row-${entry.field}` }, [
        el('td', { 'data-label': t('ui.work.conflict.field') }, el('strong', { text: entry.label })),
        el('td', { 'data-label': t('ui.work.conflict.yours') }, [
          el('label', { className: 'checkbox-row' }, [localRadio, el('span', { text: localDisplay })]),
        ]),
        el('td', { 'data-label': t('ui.work.conflict.theirs') }, [
          el('label', { className: 'checkbox-row' }, [serverRadio, el('span', { text: serverDisplay })]),
        ]),
      ]);
    });

    const body = el('div', { className: 'form-stack', 'data-testid': 'conflict-dialog' }, [
      renderBanner({ type: 'warning', text: t('ui.work.conflict.desc') }),
      entries.length > 0
        ? el('div', { className: 'table-scroll' }, [
            el('table', { className: 'data-table responsive-table' }, [
              el('thead', null, el('tr', null, [
                el('th', { text: t('ui.work.conflict.field') }),
                el('th', { text: t('ui.work.conflict.yours') }),
                el('th', { text: t('ui.work.conflict.theirs') }),
              ])),
              el('tbody', null, tableRows),
            ]),
          ])
        : el('p', { className: 'muted-text', text: t('ui.work.conflict.noFieldDiffs') }),
    ]);

    const useAllServerBtn = el('button', {
      type: 'button',
      className: 'btn',
      'data-testid': 'conflict-reload-theirs',
      text: t('ui.work.conflict.useAllTheirs'),
      onClick: () => {
        baseRecord = { ...serverRecord };
        record = { ...serverRecord };
        syncTabTitle();
        clearDirty();
        errors = [];
        renderErrorSummary();
        renderForm();
        closeModal('reloaded');
        notify('info', t('ui.work.conflict.reloadedNotice'));
      },
    });

    const applyMergeBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      'data-testid': 'conflict-apply-merge',
      text: t('ui.work.conflict.applyAndSave'),
      onClick: async () => {
        const merged = resolveConflictRecord({ table, serverRecord, localRecord: record, choices });
        baseRecord = { ...serverRecord };
        record = merged;
        closeModal('merged');
        await saveRecord();
      },
    });

    closeModal = openModal({
      title: t('ui.work.conflict.title'),
      closeLabel: t('ui.common.close'),
      body,
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        useAllServerBtn,
        applyMergeBtn,
      ],
    });
  }

  async function saveRecord() {
    if (saving || running) return;
    clearNode(statusHost);
    const { errors: found } = validateRecord({ table, record, createMode: isNew, locale, t });
    errors = found;
    renderErrorSummary();
    renderForm();
    if (errors.length > 0) {
      const firstField = errors[0]?.field;
      if (firstField) focusField(firstField);
      return;
    }

    const linesPayload = {};
    for (const lc of lineControllers) {
      const rowsPayload = lc.toPayload();
      if (rowsPayload.length > 0) {
        const lineTable = lc.element.dataset.testid?.replace('line-grid-', '') || '';
        if (lineTable) linesPayload[lineTable] = rowsPayload;
      }
    }

    const payload = buildWritablePayload({
      table,
      record,
      createMode: isNew,
      sysVersion: baseRecord.sys_version ?? record.sys_version,
      linesPayload: Object.keys(linesPayload).length > 0 ? linesPayload : null,
    });

    saving = true;
    try {
      let saved;
      if (isNew) {
        if (draftToken) {
          saved = await api.post(
            `/api/data/${encodeURIComponent(table.name)}/drafts/${encodeURIComponent(draftToken)}/save`,
            payload,
          );
        } else {
          saved = await api.post(`/api/data/${encodeURIComponent(table.name)}`, payload);
        }
        clearDraftRef(scoped, { app: appName, form: formName, recordId: 'new' });
        clearDirty();
        notify('success', t('ui.work.form.created'));
        await router.replace(
          `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}/${encodeURIComponent(saved.id)}`,
          { skipGuard: true },
        );
      } else {
        saved = await api.patch(`/api/data/${encodeURIComponent(table.name)}/${encodeURIComponent(recordId)}`, payload);
        baseRecord = { ...saved };
        record = { ...saved };
        await buildLineControllers();
        clearDirty();
        notify('success', t('ui.work.form.saved'));
        syncHeaderTitle();
        renderForm();
        void loadHistory();
      }
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        try {
          const latest = await api.get(`/api/data/${encodeURIComponent(table.name)}/${encodeURIComponent(recordId)}`);
          openConflictModal(latest);
        } catch {
          statusHost.appendChild(renderBanner({ type: 'error', text: err.message }));
        }
      } else {
        statusHost.appendChild(
          renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
      }
    } finally {
      saving = false;
    }
  }

  function openDeleteConfirm() {
    const impact = describeDeleteImpact({ table, tables: meta.tables || [] });
    const details = [];
    if (impact.blockedBy.length > 0) {
      details.push(
        el('p', { className: 'field-hint' }, [
          el('strong', { text: `${t('ui.work.delete.blockedTitle')}: ` }),
          impact.blockedBy.map((x) => `${x.tableLabel} (${x.fieldLabel})`).join(', '),
        ]),
      );
    }
    if (impact.cascades.length > 0) {
      details.push(
        el('p', { className: 'field-hint' }, [
          el('strong', { text: `${t('ui.work.delete.cascadeTitle')}: ` }),
          impact.cascades.map((x) => x.tableLabel).join(', '),
        ]),
      );
    }
    if (impact.clears.length > 0) {
      details.push(
        el('p', { className: 'field-hint' }, [
          el('strong', { text: `${t('ui.work.delete.clearTitle')}: ` }),
          impact.clears.map((x) => `${x.tableLabel} (${x.fieldLabel})`).join(', '),
        ]),
      );
    }

    let closeModal = () => {};
    const errHost = el('div');
    const delBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger',
      'data-testid': 'confirm-delete-btn',
      text: t('ui.common.delete'),
      onClick: async () => {
        clearNode(errHost);
        delBtn.disabled = true;
        try {
          await api.delete(`/api/data/${encodeURIComponent(table.name)}/${encodeURIComponent(recordId)}`);
          clearDirty();
          closeModal('deleted');
          notify('success', t('ui.work.delete.done'));
          await router.replace(`/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}`, { skipGuard: true });
        } catch (err) {
          errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
          delBtn.disabled = false;
        }
      },
    });

    closeModal = openModal({
      title: t('ui.work.delete.title'),
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack', 'data-testid': 'delete-confirm-dialog' }, [
        errHost,
        el('p', { text: t('ui.work.delete.prompt') }),
        ...details,
      ]),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        delBtn,
      ],
    });
  }

  async function loadHistory() {
    clearNode(historyHost);
    if (isNew) return;
    const card = el('section', { className: 'card work-group-card', 'data-testid': 'work-history-panel' });
    card.appendChild(el('h2', { className: 'card-title work-group-title', text: t('ui.work.history.title') }));

    const entries = [];
    if (baseRecord.createdAt || baseRecord.createdBy) {
      entries.push({
        action: 'insert',
        actor: baseRecord.createdBy,
        at: baseRecord.createdAt,
      });
    }
    if (baseRecord.modifiedAt && baseRecord.modifiedAt !== baseRecord.createdAt) {
      entries.push({
        action: 'update',
        actor: baseRecord.modifiedBy,
        at: baseRecord.modifiedAt,
      });
    }

    if (entries.length === 0) {
      card.appendChild(el('p', { className: 'muted-text', text: t('ui.work.history.empty') }));
    } else {
      card.appendChild(
        el('ul', { className: 'history-list' }, entries.map((e) => {
          const desc = describeHistoryEntry(e, { table, enums, locale, t });
          return el('li', { className: 'history-item' }, [
            el('span', { className: 'history-summary', text: desc.summary }),
            desc.at ? el('span', { className: 'muted-text history-time', text: formatDateLocale(desc.at, locale, true) }) : null,
          ]);
        })),
      );
    }
    historyHost.appendChild(card);
  }

  function computeRecordTitle() {
    if (isNew) return t('ui.work.form.newTitle', { form: form.label || form.name });
    const titleField = table.titleField;
    const raw = titleField ? (record[titleField] ?? baseRecord[titleField]) : null;
    if (raw !== null && raw !== undefined && String(raw).trim()) {
      return String(raw).trim();
    }
    return `${form.label || form.name} #${recordId}`;
  }

  // The tab names the saved record; what is being typed is not in it yet.
  function syncTabTitle() {
    if (isNew) return;
    const record = recordTitleText({
      table,
      record: baseRecord,
      tables: meta.tables,
      enums,
      lookups,
      locale,
      yesLabel: t('ui.work.yes'),
      noLabel: t('ui.work.no'),
      unavailableLabel: t('ui.work.lookup.unavailable'),
    });
    context.setTitle?.(form.label || form.name, record);
  }

  function syncHeaderTitle() {
    syncTabTitle();
    const titleText = computeRecordTitle();
    titleEl.textContent = titleText;
    const formLabel = (form.label || form.name || '').trim();
    const redundant =
      !formLabel ||
      isNew ||
      titleText.toLowerCase() === formLabel.toLowerCase() ||
      titleText.toLowerCase().startsWith(`${formLabel.toLowerCase()} #`);
    eyebrowEl.hidden = redundant;
    if (!isNew) {
      const crumb = document.querySelector('[data-testid="breadcrumbs"] [aria-current="page"]');
      if (crumb) crumb.textContent = titleText;
    }
  }

  async function init() {
    clearNode(formHost);
    formHost.appendChild(el('p', { className: 'muted-text', role: 'status', text: t('ui.common.loading') }));

    try {
      if (isNew) {
        const existingDraft = loadDraftRef(scoped, { app: appName, form: formName, recordId: 'new' });
        const draftRes = await api.post(`/api/data/${encodeURIComponent(table.name)}/drafts`, {});
        if (cancelled) return;
        draftToken = draftRes.token;
        baseRecord = { ...(draftRes.record || {}) };
        record = { ...(draftRes.record || {}) };

        if (existingDraft && existingDraft.values) {
          draftOfferHost.appendChild(
            renderBanner({
              type: 'info',
              text: t('ui.work.draft.offered'),
              actions: [
                el('button', {
                  type: 'button',
                  className: 'btn btn-primary btn-sm',
                  'data-testid': 'draft-restore-btn',
                  text: t('ui.work.draft.restore'),
                  onClick: () => {
                    record = { ...record, ...existingDraft.values };
                    markDirty();
                    clearNode(draftOfferHost);
                    renderForm();
                  },
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  'data-testid': 'draft-discard-btn',
                  text: t('ui.work.draft.discard'),
                  onClick: () => {
                    clearDraftRef(scoped, { app: appName, form: formName, recordId: 'new' });
                    clearNode(draftOfferHost);
                  },
                }),
              ],
            }),
          );
        }
      } else {
        const loaded = await api.get(`/api/data/${encodeURIComponent(table.name)}/${encodeURIComponent(recordId)}`);
        if (cancelled) return;
        baseRecord = { ...loaded };
        record = { ...loaded };
      }

      await buildLineControllers();
      if (cancelled) return;
      syncHeaderTitle();
      renderForm();
      void loadHistory();

      // Part 2 panels (Attachments & Embedded Charts)
      clearNode(extrasHost);
      if (!isNew) {
        extrasHost.appendChild(renderAttachmentPanel({ tableName: table.name, recordId }));
      }
      for (const ch of form.charts || []) {
        extrasHost.appendChild(renderEmbeddedChart({ chartConfig: ch, charts: meta.charts || [] }));
      }
    } catch (err) {
      if (cancelled) return;
      clearNode(formHost);
      if (err instanceof ApiError && (err.status === 403 || err.status === 404)) {
        formHost.appendChild(
          el('section', { className: 'state-panel', role: 'alert', 'data-testid': 'work-state-no-permission' }, [
            el('h2', { text: t('ui.work.states.noPermissionTitle') }),
            el('p', { text: t('ui.work.states.noPermissionDesc') }),
          ]),
        );
      } else {
        formHost.appendChild(
          el('section', { className: 'state-panel', role: 'alert', 'data-testid': 'work-state-error' }, [
            el('h2', { text: t('ui.work.states.loadErrorTitle') }),
            el('p', { text: t('ui.work.states.loadErrorDesc') }),
            renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
          ]),
        );
      }
    }
  }

  // Shows the record as the function left it. 'gone' when the function removed it.
  async function reloadRecord() {
    try {
      const loaded = await api.get(`/api/data/${encodeURIComponent(table.name)}/${encodeURIComponent(recordId)}`);
      if (cancelled) return;
      baseRecord = { ...loaded };
      record = { ...loaded };
    } catch (err) {
      if (cancelled) return;
      if (err instanceof ApiError && err.status === 404) return 'gone';
      statusHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
      return;
    }
    await buildLineControllers();
    errors = [];
    renderErrorSummary();
    syncHeaderTitle();
    renderForm();
    void loadHistory();
  }

  let asking = false;
  // From Run until the record is shown again the form takes no input.
  let running = false;
  function setRunning(on) {
    running = on;
    for (const node of [formHost, extrasHost]) node.inert = on;
  }
  const saveFirst = () => renderBanner({ type: 'warning', text: t('ui.work.function.saveFirst') });

  async function runFunction(action) {
    if (asking) return;
    clearNode(statusHost);
    // A function reads the stored record, so it has to hold what is on screen.
    if (isNew || dirty) {
      statusHost.appendChild(saveFirst());
      return;
    }
    asking = true;
    const opener = document.activeElement;
    let contract;
    try {
      contract = await loadFunctionContract(action.target || action.action);
    } catch (err) {
      statusHost.appendChild(functionErrorBanner(err));
      return;
    } finally {
      asking = false;
    }
    if (cancelled) return;
    // The person may have typed while the contract was on its way.
    if (dirty) {
      statusHost.appendChild(saveFirst());
      return;
    }

    const id = Number(recordId);
    const inputs = createFunctionInputs({
      contract, tables: meta.tables || [], enums, recordId: id, idPrefix: 'dialog',
    });
    const problems = el('div', { role: 'alert' });
    let close = () => {};
    const runBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      'data-testid': 'function-run',
      text: t('ui.work.part2.runAction'),
      onClick: async () => {
        if (running) return;
        clearNode(problems);
        const body = inputs.read();
        if (!body) return;
        if (dirty) {
          problems.appendChild(saveFirst());
          return;
        }
        setRunning(true);
        runBtn.disabled = true;
        runBtn.textContent = t('ui.work.part2.actionRunning');
        try {
          const result = await inputs.run({ ...body, recordId: id, id });
          // The dialog stays until the record is shown, so nothing is typed
          // into values that are about to be replaced.
          // The function has run: a failed reload must not look like a failed run.
          const after = await reloadRecord().catch((err) => {
            statusHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
          });
          setRunning(false);
          close('done');
          if (cancelled) return;
          const done = functionDoneNodes(result, action.resultDisplay);
          if (after === 'gone') {
            // The record is gone, so the list says that the function finished.
            leaveListNotice(done);
            try {
              await router.replace(`/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}`, { skipGuard: true });
            } finally {
              leaveListNotice(null);
            }
            return;
          }
          statusHost.append(...done);
        } catch (err) {
          setRunning(false);
          runBtn.disabled = false;
          runBtn.textContent = t('ui.work.part2.runAction');
          problems.appendChild(functionErrorBanner(err));
          runBtn.focus();
        }
      },
    });
    opener?.focus?.();
    close = openModal({
      title: action.label || contract.label,
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack', 'data-testid': 'function-dialog' }, [problems, inputs.node]),
      canClose: () => !running,
      footer: [
        el('button', {
          type: 'button',
          className: 'btn',
          'data-testid': 'function-cancel',
          text: t('ui.common.cancel'),
          onClick: () => close('cancel'),
        }),
        runBtn,
      ],
    });
    (inputs.first() || runBtn).focus();
  }

  // A report of this form's table that takes a record id gets the open record.
  function reportHref(name) {
    const path = `/report/${encodeURIComponent(name)}`;
    const report = (meta.reports || []).find((r) => r && r.name === name);
    if (isNew || report?.dataSource !== table?.name) return path;
    const query = new URLSearchParams();
    for (const parameter of report.parameters || []) {
      if (parameter.field === 'id') query.set(reportParameterKey(parameter), recordId);
    }
    return query.size ? `${path}?${query}` : path;
  }

  // Quiet actions first; Save closes the row and Delete stands apart from it.
  const mainActions = [
    el('a', {
      href: `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}`,
      className: 'btn btn-quiet btn-sm form-back-link',
      'data-nav': 'true',
      text: t('ui.common.back'),
    }),
    ...((form.actions || []).filter((a) => !a.hidden).map((a) => {
      const target = a.target || a.action || '';
      if (a.type !== 'report') {
        return el('button', {
          type: 'button',
          className: 'btn btn-quiet btn-sm',
          disabled: a.disabled === true,
          'data-testid': `form-action-${target}`,
          text: a.label || target,
          onClick: () => void runFunction(a),
        });
      }
      return el('a', {
        href: reportHref(target),
        className: 'btn btn-quiet btn-sm',
        'data-nav': 'true',
        text: a.label || target,
      });
    })),
    el('button', {
      type: 'button',
      className: 'btn btn-primary btn-sm',
      'data-testid': 'btn-save-record',
      text: t('ui.common.save'),
      onClick: () => void saveRecord(),
    }),
  ];
  const deleteAction = !isNew && table?.allowed?.delete !== false
    ? el('button', {
        type: 'button',
        className: 'btn btn-danger btn-sm',
        'data-testid': 'btn-delete-record',
        text: t('ui.common.delete'),
        onClick: openDeleteConfirm,
      })
    : null;

  const eyebrowEl = el('p', { className: 'page-eyebrow', text: form.label || form.name, hidden: isNew });
  const titleEl = el('h1', {
    className: 'page-title',
    text: isNew ? t('ui.work.form.newTitle', { form: form.label || form.name }) : `${form.label || form.name} #${recordId}`,
  });

  root.appendChild(
    el('div', { className: 'page-header' }, [
      el('div', null, [
        eyebrowEl,
        titleEl,
      ]),
      el('div', { className: 'action-bar', 'data-testid': 'form-action-bar' }, [
        el('div', { className: 'action-bar-primary' }, mainActions),
        el('div', { className: 'action-bar-secondary' }, [deleteAction]),
      ]),
    ]),
  );

  root.appendChild(draftOfferHost);
  root.appendChild(errorSummaryHost);
  root.appendChild(statusHost);
  root.appendChild(formHost);
  root.appendChild(historyHost);
  root.appendChild(extrasHost);
  // Only a phone shows this bar.
  const stickyBar = el('div', { className: 'form-sticky-bar', 'data-testid': 'form-sticky-bar' }, [
      el('a', {
        href: `/app/${encodeURIComponent(appName)}/form/${encodeURIComponent(formName)}`,
        className: 'btn btn-sm',
        'data-nav': 'true',
        'data-testid': 'btn-cancel-record',
        text: t('ui.common.cancel'),
      }),
      el('button', {
        type: 'button',
        className: 'btn btn-primary btn-sm',
        'data-testid': 'btn-save-record-bottom',
        text: t('ui.common.save'),
        onClick: () => void saveRecord(),
      }),
  ]);
  root.appendChild(stickyBar);

  // An on-screen keyboard covers the foot of the window without resizing the page: lift the
  // bar above it, and keep the focused field above the bar.
  const view = typeof window !== 'undefined' ? window.visualViewport : null;
  const followKeyboard = () => {
    const covered = isPhone() ? Math.max(0, window.innerHeight - view.height - view.offsetTop) : 0;
    stickyBar.style.bottom = covered > 1 ? `${covered}px` : '';
    const field = document.activeElement;
    if (covered > 1 && root.contains(field) && field.matches('input, select, textarea')
      && field.getBoundingClientRect().bottom > stickyBar.getBoundingClientRect().top) {
      field.scrollIntoView({ block: 'center' });
    }
  };
  view?.addEventListener('resize', followKeyboard);
  view?.addEventListener('scroll', followKeyboard);

  const onRecordSaved = (ev) => {
    const detail = ev?.detail;
    if (!detail || cancelled || isNew) return;
    if (
      detail.table === table.name &&
      (!detail.app || detail.app === appName) &&
      String(detail.recordId) === String(recordId)
    ) {
      if (dirty) {
        notify?.('info', t('ui.aiAssistant.formDirtyKeptNotice'));
      } else {
        void init();
      }
    }
  };
  if (typeof window !== 'undefined') {
    window.addEventListener(RECORD_SAVED_EVENT, onRecordSaved);
  }

  void init();

  return () => {
    cancelled = true;
    view?.removeEventListener('resize', followKeyboard);
    view?.removeEventListener('scroll', followKeyboard);
    destroyLineControllers();
    clearDirty();
    if (typeof window !== 'undefined') {
      window.removeEventListener(RECORD_SAVED_EVENT, onRecordSaved);
    }
  };
}
