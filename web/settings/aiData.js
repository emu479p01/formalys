/**
 * System Settings -> AI data access (/settings/ai-data, Master Admin only).
 *
 * Contract routes:
 *  - GET /api/ai/data-access
 *  - GET /api/ai/data-access/{app}
 *  - PUT /api/ai/data-access/{app} { enabled, tables: [{ name, read, create, edit, fields: [name] }] }
 */

import { el, clearNode, renderBanner, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';

export function blockedFieldReasonLabel(blocked, translate = t) {
  if (blocked === 'encrypted') return translate('ui.aiData.blockedEncrypted');
  if (blocked === 'attachment') return translate('ui.aiData.blockedAttachment');
  return '';
}

export function normalizeAppPolicy(raw) {
  const tables = Array.isArray(raw?.tables) ? raw.tables : [];
  return {
    app: String(raw?.app || ''),
    label: String(raw?.label || raw?.app || ''),
    enabled: Boolean(raw?.enabled),
    tables: tables.map((tb) => {
      const read = Boolean(tb?.read);
      return {
        name: String(tb?.name || ''),
        label: String(tb?.label || tb?.name || ''),
        read,
        create: read && Boolean(tb?.create),
        edit: read && Boolean(tb?.edit),
        fields: (Array.isArray(tb?.fields) ? tb.fields : []).map((f) => ({
          name: String(f?.name || ''),
          label: String(f?.label || f?.name || ''),
          type: String(f?.type || ''),
          open: Boolean(f?.open) && !f?.blocked,
          blocked: f?.blocked === 'encrypted' || f?.blocked === 'attachment' ? f.blocked : null,
        })),
      };
    }),
  };
}

export function buildPolicyPayload(policy) {
  return {
    enabled: Boolean(policy?.enabled),
    tables: (Array.isArray(policy?.tables) ? policy.tables : []).map((tb) => {
      const read = Boolean(tb.read);
      return {
        name: tb.name,
        read,
        create: read && Boolean(tb.create),
        edit: read && Boolean(tb.edit),
        fields: (Array.isArray(tb.fields) ? tb.fields : [])
          .filter((f) => f.open && !f.blocked)
          .map((f) => f.name),
      };
    }),
  };
}

export function summarizePolicy(policy) {
  const tables = Array.isArray(policy?.tables) ? policy.tables : [];
  let openTables = 0;
  let openFields = 0;
  let lockedFields = 0;
  let createTables = 0;
  let editTables = 0;
  for (const tb of tables) {
    if (tb.read) {
      openTables += 1;
      if (tb.create) createTables += 1;
      if (tb.edit) editTables += 1;
    }
    for (const f of tb.fields || []) {
      if (f.blocked) lockedFields += 1;
      else if (f.open) openFields += 1;
    }
  }
  return {
    enabled: Boolean(policy?.enabled),
    totalTables: tables.length,
    openTables,
    createTables,
    editTables,
    openFields,
    lockedFields,
  };
}

export function mountAiDataSection(container, { state, scoped, notify }) {
  let cancelled = false;
  let apps = [];
  let selectedApp = '';
  let draft = null;
  let originalJson = '';
  let loadingList = false;
  let loadingPolicy = false;
  let saving = false;
  // Only the newest policy load may apply.
  let loadGen = 0;
  let errorText = '';

  const ownerEmail = state?.user?.email || '';
  const dirtyScope = { app: '_system', model: 'settings', object: 'ai-data' };

  const isDirty = () => {
    if (!draft) return false;
    return JSON.stringify(buildPolicyPayload(draft)) !== originalJson;
  };

  const syncDirtyFlag = () => {
    if (scoped && typeof scoped.setDirty === 'function') {
      if (isDirty()) scoped.setDirty(dirtyScope, true, t('ui.aiData.title'));
      else scoped.clearDirtyFor(dirtyScope);
    }
  };

  const errHost = el('div', { 'aria-live': 'polite' });
  const appListHost = el('div', { className: 'ai-data-app-list', 'data-testid': 'ai-data-app-list' });
  const detailHost = el('div', { className: 'ai-data-detail', 'data-testid': 'ai-data-detail' });

  const refreshBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'ai-data-refresh',
    text: t('ui.common.refresh'),
    onClick: () => void loadApps(),
  });

  function renderError() {
    clearNode(errHost);
    if (errorText) {
      errHost.appendChild(renderBanner({ type: 'error', text: errorText }));
    }
  }

  function renderAppList() {
    clearNode(appListHost);
    if (loadingList) {
      appListHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
      return;
    }
    if (apps.length === 0) {
      appListHost.appendChild(el('p', { className: 'muted-text', 'data-testid': 'ai-data-apps-empty', text: t('ui.aiData.emptyApps') }));
      return;
    }
    const items = apps.map((a) => {
      const active = a.app === selectedApp;
      const statusText = a.enabled
        ? t('ui.aiData.statusOpenCount', { open: a.openTables ?? 0, total: a.tableCount ?? 0 })
        : t('ui.aiData.statusOff');
      return el('button', {
        type: 'button',
        className: active ? 'ai-data-app-item active' : 'ai-data-app-item',
        'aria-pressed': String(active),
        disabled: saving,
        'data-testid': `ai-data-app-${a.app}`,
        onClick: () => void selectApp(a.app),
      }, [
        el('div', { className: 'ai-data-app-item-head' }, [
          el('strong', { text: a.label || a.app }),
          el('span', {
            className: a.enabled ? 'badge badge-success' : 'badge badge-neutral',
            text: a.enabled ? t('ui.aiData.enabledBadge') : t('ui.aiData.disabledBadge'),
          }),
        ]),
        el('span', { className: 'muted-text', text: statusText }),
      ]);
    });
    appListHost.appendChild(el('div', { className: 'ai-data-app-buttons' }, items));
  }

  function renderSummaryBox(summary) {
    const text = !summary.enabled
      ? t('ui.aiData.summaryOff')
      : summary.openTables === 0
        ? t('ui.aiData.summaryNoTables')
        : t('ui.aiData.summaryOpen', {
            openTables: summary.openTables,
            totalTables: summary.totalTables,
            openFields: summary.openFields,
            createTables: summary.createTables,
            editTables: summary.editTables,
          });
    return el('div', {
      className: 'ai-data-summary',
      role: 'status',
      'aria-live': 'polite',
      'data-testid': 'ai-data-summary',
    }, [
      el('strong', { text: t('ui.aiData.summaryHeading') }),
      el('p', { text }),
      summary.lockedFields > 0
        ? el('p', {
            className: 'field-hint',
            text: t('ui.aiData.summaryLockedHint', { count: summary.lockedFields }),
          })
        : null,
    ]);
  }

  function renderDetail() {
    clearNode(detailHost);
    if (!selectedApp) {
      detailHost.appendChild(el('p', { className: 'muted-text', text: t('ui.aiData.selectAppPrompt') }));
      return;
    }
    if (loadingPolicy || !draft) {
      detailHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
      return;
    }

    const dirty = isDirty();
    const summary = summarizePolicy(draft);

    const enabledCheckbox = el('input', {
      id: 'ai-data-app-enabled',
      type: 'checkbox',
      checked: draft.enabled,
      'data-testid': 'ai-data-app-enabled',
      onChange: (ev) => {
        draft.enabled = Boolean(ev.target.checked);
        syncDirtyFlag();
        renderDetail();
      },
    });

    const saveBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary btn-sm',
      disabled: saving || !dirty,
      'data-testid': 'ai-data-save',
      text: saving ? t('ui.common.saving') : t('ui.common.save'),
      onClick: () => void savePolicy(),
    });

    const header = el('div', { className: 'page-header ai-data-detail-header' }, [
      el('div', null, [
        el('h3', { className: 'card-title', text: draft.label || draft.app }),
        el('label', { className: 'checkbox-row ai-data-switch', for: 'ai-data-app-enabled' }, [
          enabledCheckbox,
          el('span', { text: t('ui.aiData.enableSwitchLabel') }),
        ]),
      ]),
      el('div', { className: 'page-actions' }, [
        dirty
          ? el('span', {
              className: 'badge badge-warning',
              'data-testid': 'ai-data-unsaved-badge',
              text: t('ui.aiData.unsavedBadge'),
            })
          : null,
        saveBtn,
      ]),
    ]);

    const tableCards = draft.tables.map((tb) => {
      const selectableFields = tb.fields.filter((f) => !f.blocked);
      const allSelected = selectableFields.length > 0 && selectableFields.every((f) => f.open);

      const readCb = el('input', {
        type: 'checkbox',
        checked: tb.read,
        disabled: !draft.enabled,
        'data-testid': `ai-data-table-${tb.name}-read`,
        onChange: (ev) => {
          tb.read = Boolean(ev.target.checked);
          if (!tb.read) {
            tb.create = false;
            tb.edit = false;
          }
          syncDirtyFlag();
          renderDetail();
        },
      });
      const createCb = el('input', {
        type: 'checkbox',
        checked: tb.create,
        disabled: !draft.enabled,
        'data-testid': `ai-data-table-${tb.name}-create`,
        onChange: (ev) => {
          tb.create = Boolean(ev.target.checked);
          if (tb.create) tb.read = true;
          syncDirtyFlag();
          renderDetail();
        },
      });
      const editCb = el('input', {
        type: 'checkbox',
        checked: tb.edit,
        disabled: !draft.enabled,
        'data-testid': `ai-data-table-${tb.name}-edit`,
        onChange: (ev) => {
          tb.edit = Boolean(ev.target.checked);
          if (tb.edit) tb.read = true;
          syncDirtyFlag();
          renderDetail();
        },
      });

      const selectAllBtn = el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        disabled: !draft.enabled || selectableFields.length === 0,
        'data-testid': `ai-data-table-${tb.name}-select-all`,
        text: allSelected ? t('ui.aiData.deselectAllFields') : t('ui.aiData.selectAllFields'),
        onClick: () => {
          const next = !allSelected;
          for (const f of selectableFields) f.open = next;
          syncDirtyFlag();
          renderDetail();
        },
      });

      const fieldRows = tb.fields.map((f) => {
        const locked = Boolean(f.blocked);
        const cb = el('input', {
          type: 'checkbox',
          checked: !locked && f.open,
          disabled: locked || !draft.enabled,
          'data-testid': `ai-data-field-${tb.name}-${f.name}`,
          onChange: (ev) => {
            f.open = Boolean(ev.target.checked);
            syncDirtyFlag();
            renderDetail();
          },
        });
        return el('label', {
          className: locked ? 'ai-data-field-item is-locked' : 'ai-data-field-item',
          'data-testid': `ai-data-field-row-${tb.name}-${f.name}`,
        }, [
          cb,
          el('span', { className: 'ai-data-field-label', text: f.label || f.name }),
          el('span', { className: 'muted-text mono', text: f.type }),
          locked
            ? el('span', {
                className: 'badge badge-neutral ai-data-lock-badge',
                'data-testid': `ai-data-field-locked-${tb.name}-${f.name}`,
                text: blockedFieldReasonLabel(f.blocked),
              })
            : null,
        ]);
      });

      return el('section', {
        className: 'card ai-data-table-card',
        'data-testid': `ai-data-table-${tb.name}`,
      }, [
        el('div', { className: 'ai-data-table-head' }, [
          el('h4', { className: 'ai-data-table-title', text: tb.label || tb.name }),
          el('div', { className: 'ai-data-ops' }, [
            el('label', { className: 'checkbox-row' }, [readCb, el('span', { text: t('ui.aiData.opRead') })]),
            el('label', { className: 'checkbox-row' }, [createCb, el('span', { text: t('ui.aiData.opCreate') })]),
            el('label', { className: 'checkbox-row' }, [editCb, el('span', { text: t('ui.aiData.opEdit') })]),
          ]),
        ]),
        el('div', { className: 'ai-data-fields-head' }, [
          el('span', { className: 'muted-text', text: t('ui.aiData.fieldsHeading') }),
          selectAllBtn,
        ]),
        fieldRows.length > 0
          ? el('div', { className: 'ai-data-fields-grid' }, fieldRows)
          : el('p', { className: 'muted-text', text: t('ui.aiData.noFields') }),
      ]);
    });

    detailHost.appendChild(
      el('div', { className: 'form-stack' }, [
        header,
        renderSummaryBox(summary),
        el('p', { className: 'field-hint', text: t('ui.aiData.readRequiredHint') }),
        tableCards.length > 0
          ? el('div', { className: 'form-stack' }, tableCards)
          : el('p', { className: 'muted-text', text: t('ui.aiData.noTables') }),
      ]),
    );
  }

  async function selectApp(appName) {
    if (saving || !appName || appName === selectedApp) return;
    if (isDirty()) {
      const leave = await confirmDialog({
        title: t('ui.dirty.title'),
        message: t('ui.dirty.message'),
        confirmLabel: t('ui.dirty.leave'),
        cancelLabel: t('ui.dirty.stay'),
        danger: true,
      });
      if (!leave || saving) return;
    }
    const gen = ++loadGen;
    selectedApp = appName;
    errorText = '';
    loadingPolicy = true;
    draft = null;
    syncDirtyFlag();
    renderError();
    renderAppList();
    renderDetail();

    try {
      const raw = await api.get(`/api/ai/data-access/${encodeURIComponent(appName)}`);
      if (cancelled || gen !== loadGen) return;
      draft = normalizeAppPolicy(raw);
      originalJson = JSON.stringify(buildPolicyPayload(draft));
    } catch (err) {
      if (cancelled || gen !== loadGen) return;
      errorText = err instanceof ApiError ? err.message : String(err);
      renderError();
    } finally {
      if (gen === loadGen) {
        loadingPolicy = false;
        if (!cancelled) renderDetail();
      }
    }
  }

  async function savePolicy() {
    if (!draft || saving) return;
    // What is saved is fixed here; the retry after a fresh sign-in and the outcome use it.
    const policy = structuredClone(draft);
    const gen = loadGen;
    const payload = buildPolicyPayload(policy);
    const put = async () => {
      if (cancelled) throw new Error('section left');
      try {
        return await api.put(`/api/ai/data-access/${encodeURIComponent(policy.app)}`, payload);
      } catch (err) {
        // A section that was left asks for nothing more, a fresh sign-in included.
        if (cancelled) throw new Error('section left');
        throw err;
      }
    };
    const showSaving = (value) => {
      saving = value;
      refreshBtn.disabled = value;
      renderAppList();
      renderDetail();
    };
    errorText = '';
    renderError();
    showSaving(true);
    try {
      await runWithReauth(ownerEmail, put);
      if (cancelled) return;
      if (gen === loadGen) originalJson = JSON.stringify(payload);
      const listItem = apps.find((a) => a.app === policy.app);
      if (listItem) {
        listItem.enabled = policy.enabled;
        listItem.openTables = summarizePolicy(policy).openTables;
      }
      syncDirtyFlag();
      notify?.('success', t('ui.aiData.savedNotice'));
    } catch (err) {
      if (cancelled) return;
      errorText = err instanceof ApiError ? err.message : String(err);
      renderError();
    } finally {
      saving = false;
      if (!cancelled) showSaving(false);
    }
  }

  async function loadApps() {
    if (saving) return;
    if (isDirty()) {
      const leave = await confirmDialog({
        title: t('ui.dirty.title'),
        message: t('ui.dirty.message'),
        confirmLabel: t('ui.dirty.leave'),
        cancelLabel: t('ui.dirty.stay'),
        danger: true,
      });
      if (!leave) return;
    }
    loadingList = true;
    errorText = '';
    renderError();
    renderAppList();
    try {
      const res = await api.get('/api/ai/data-access');
      if (cancelled) return;
      apps = Array.isArray(res?.apps) ? res.apps : [];
      if (apps.length > 0 && !selectedApp) {
        await selectApp(apps[0].app);
      } else if (selectedApp) {
        renderDetail();
      }
    } catch (err) {
      if (cancelled) return;
      errorText = err instanceof ApiError ? err.message : String(err);
      renderError();
    } finally {
      loadingList = false;
      if (!cancelled) renderAppList();
    }
  }

  container.appendChild(
    el('div', { className: 'form-stack', 'data-testid': 'settings-ai-data-view' }, [
      errHost,
      el('section', { className: 'card form-stack' }, [
        el('div', { className: 'page-header' }, [
          el('div', null, [
            el('h2', { className: 'card-title', text: t('ui.aiData.title') }),
            el('p', { className: 'card-desc', text: t('ui.aiData.subtitle') }),
          ]),
          el('div', { className: 'page-actions' }, [
            refreshBtn,
          ]),
        ]),
        el('div', { className: 'ai-data-layout' }, [appListHost, detailHost]),
      ]),
    ]),
  );

  void loadApps();

  return () => {
    cancelled = true;
    if (scoped && typeof scoped.clearDirtyFor === 'function') {
      scoped.clearDirtyFor(dirtyScope);
    }
  };
}
