/**
 * Package screens (export app, export model, deployment package, import preview/diff/confirm)
 * and Orphan Tables typed purge screen.
 *
 * Calls the real API.csv routes and displays real server errors verbatim when P9 is not built.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { openPackagePreviewModal } from './changeFlow.js';

export function renderPackagesView({ store, notify, reloadMetadata, readOnly, env }) {
  const root = el('div', { className: 'form-stack', 'data-testid': 'designer-packages' });
  const exportErrorHost = el('div');
  const importErrorHost = el('div');

  const setExportErr = (err) => {
    clearNode(exportErrorHost);
    if (!err) return;
    exportErrorHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };
  const setImportErr = (err) => {
    clearNode(importErrorHost);
    if (!err) return;
    importErrorHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };

  root.appendChild(
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('p', { className: 'page-eyebrow', text: t('ui.designer.eyebrow') }),
        el('h1', { className: 'page-title', text: t('ui.designer.packages.title') }),
        el('p', { className: 'page-subtitle', text: t('ui.designer.packages.desc') }),
      ]),
    ]),
  );
  root.appendChild(
    el('div', { className: 'action-bar' }, [
      el('div', { className: 'action-bar-primary' }, [
        el('a', { href: '/designer', className: 'btn btn-sm', 'data-nav': 'true', text: t('ui.common.back') }),
      ]),
    ]),
  );

  if (readOnly) {
    root.appendChild(
      renderBanner({ type: 'info', text: t('ui.designer.readOnlyBanner', { env }) }),
    );
  }

  // ---- 1. Import package (works in DEV, UAT, PROD) ----
  const fileInput = el('input', {
    id: 'pkg-import-file',
    type: 'file',
    className: 'input',
    accept: '.json,.zip,.emuapp.json,.emumodel.json,application/json,application/zip',
    'data-testid': 'pkg-import-file',
  });
  const previewBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    'data-testid': 'pkg-import-preview-btn',
    text: t('ui.home.importPreviewBtn'),
    onClick: async () => {
      setImportErr(null);
      const file = fileInput.files?.[0];
      if (!file) {
        setImportErr(t('ui.home.importFile'));
        return;
      }
      const runPreview = async () => {
        const form = new FormData();
        form.append('file', file);
        return api.postForm('/api/designer/packages/import/preview', form);
      };
      previewBtn.disabled = true;
      try {
        const preview = await runPreview();
        openPackagePreviewModal({
          store,
          preview,
          onRevalidate: runPreview,
          onApplied: async () => {
            notify('success', t('ui.home.importApplied'));
            await reloadMetadata();
          },
        });
      } catch (err) {
        setImportErr(err);
      } finally {
        previewBtn.disabled = false;
      }
    },
  });

  root.appendChild(
    el('section', { className: 'card', 'data-testid': 'pkg-import-card' }, [
      el('h2', { className: 'card-title', text: t('ui.designer.packages.importTitle') }),
      el('p', { className: 'card-desc', text: t('ui.designer.packages.importDesc') }),
      importErrorHost,
      el('div', { className: 'form-stack' }, [
        el('div', { className: 'field' }, [
          el('label', { for: 'pkg-import-file', text: t('ui.home.importFile') }),
          fileInput,
        ]),
        el('div', { className: 'row-actions' }, [previewBtn]),
      ]),
    ]),
  );

  // ---- 2. Export package (App / Model / Selected Models) ----
  const apps = store.apps.filter((a) => a.name !== 'system');
  let selectedApp = apps[0]?.name || '';
  let selectedModel = apps[0]?.models?.[0]?.name || '';
  let deployMode = 'vendor';
  const checkedModels = new Set();

  const modelSelect = el('select', {
    id: 'pkg-export-model',
    className: 'select',
    'data-testid': 'pkg-export-model',
    onChange: () => { selectedModel = modelSelect.value; },
  });
  const deployListHost = el('div', { className: 'tag-list' });

  function syncModels() {
    clearNode(modelSelect);
    clearNode(deployListHost);
    checkedModels.clear();
    const appObj = apps.find((a) => a.name === selectedApp);
    const models = appObj?.models || [];
    for (const m of models) {
      modelSelect.appendChild(el('option', { value: m.name, text: `${m.label || m.name} (${m.layer})` }));
    }
    selectedModel = models[0]?.name || '';
    modelSelect.value = selectedModel;

    const eligible = models.filter((m) =>
      deployMode === 'promotion' || ['SYS', 'LOC', 'ISV'].includes(m.layer),
    );
    if (eligible.length === 0) {
      deployListHost.appendChild(el('span', { className: 'muted-text', text: t('ui.common.none') }));
    } else {
      for (const m of eligible) {
        const cb = el('input', {
          type: 'checkbox',
          onChange: () => {
            if (cb.checked) checkedModels.add(m.name);
            else checkedModels.delete(m.name);
          },
        });
        deployListHost.appendChild(
          el('label', { className: 'checkbox-row' }, [cb, `${m.name} (${m.layer})`]),
        );
      }
    }
  }

  const appSelect = el('select', {
    id: 'pkg-export-app',
    className: 'select',
    'data-testid': 'pkg-export-app',
    onChange: () => {
      selectedApp = appSelect.value;
      syncModels();
    },
  }, apps.map((a) => el('option', { value: a.name, text: `${a.label || a.name} (${a.name})` })));

  const modeSelect = el('select', {
    id: 'pkg-deploy-mode',
    className: 'select',
    'data-testid': 'pkg-deploy-mode',
    onChange: () => {
      deployMode = modeSelect.value;
      syncModels();
    },
  }, [
    el('option', { value: 'vendor', text: t('ui.designer.packages.modeVendor') }),
    el('option', { value: 'promotion', text: t('ui.designer.packages.modePromotion') }),
  ]);

  syncModels();

  async function downloadJson(url, filename, method = 'GET', body = undefined) {
    setExportErr(null);
    try {
      const payload = method === 'POST' ? await api.post(url, body) : await api.get(url);
      const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
      const href = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = href;
      a.download = filename;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(href), 1000);
    } catch (err) {
      setExportErr(err);
    }
  }

  root.appendChild(
    el('section', { className: 'card', 'data-testid': 'pkg-export-card' }, [
      el('h2', { className: 'card-title', text: t('ui.designer.packages.exportTitle') }),
      exportErrorHost,
      apps.length === 0
        ? el('p', { className: 'muted-text', text: t('ui.home.emptyTitle') })
        : el('div', { className: 'form-stack' }, [
            el('div', { className: 'form-grid' }, [
              el('div', { className: 'field' }, [
                el('label', { for: 'pkg-export-app', text: t('ui.designer.appPlacement') }),
                appSelect,
              ]),
              el('div', { className: 'field' }, [
                el('label', { for: 'pkg-export-model', text: t('ui.designer.modelPlacement') }),
                modelSelect,
              ]),
            ]),
            el('div', { className: 'row-actions' }, [
              el('button', {
                type: 'button',
                className: 'btn',
                'data-testid': 'pkg-export-app-btn',
                text: t('ui.designer.packages.exportAppBtn'),
                onClick: () =>
                  void downloadJson(
                    `/api/designer/packages/app/${encodeURIComponent(selectedApp)}/export`,
                    `${selectedApp}.emuapp.json`,
                  ),
              }),
              el('button', {
                type: 'button',
                className: 'btn',
                disabled: !selectedModel,
                'data-testid': 'pkg-export-model-btn',
                text: t('ui.designer.packages.exportModelBtn'),
                onClick: () =>
                  void downloadJson(
                    `/api/designer/packages/model/${encodeURIComponent(selectedApp)}/${encodeURIComponent(selectedModel)}/export`,
                    `${selectedApp}.${selectedModel}.emumodel.json`,
                  ),
              }),
            ]),
            el('hr', { className: 'section-divider' }),
            el('h3', { className: 'review-subheading', text: t('ui.designer.packages.deployTitle') }),
            el('div', { className: 'field' }, [
              el('label', { for: 'pkg-deploy-mode', text: t('ui.designer.packages.deployMode') }),
              modeSelect,
            ]),
            deployListHost,
            el('div', { className: 'row-actions' }, [
              el('button', {
                type: 'button',
                className: 'btn',
                'data-testid': 'pkg-export-selected-btn',
                text: t('ui.designer.packages.exportSelectedBtn'),
                onClick: () =>
                  void downloadJson(
                    `/api/designer/packages/models/${encodeURIComponent(selectedApp)}/export`,
                    `${selectedApp}.${deployMode}.emuapp.json`,
                    'POST',
                    { mode: deployMode, models: [...checkedModels] },
                  ),
              }),
            ]),
          ]),
    ]),
  );

  return root;
}

/**
 * Orphan tables view with typed-name purge confirmation.
 */
export function renderOrphansView({ store, notify, readOnly }) {
  const root = el('div', { className: 'form-stack', 'data-testid': 'designer-orphans' });
  const statusHost = el('div');
  const listHost = el('div', { className: 'form-stack' });
  let selectedTable = store.orphanTables[0] || '';
  let typedConfirm = '';

  const setErr = (err) => {
    clearNode(statusHost);
    if (!err) return;
    statusHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };

  function redraw() {
    clearNode(listHost);
    if (store.orphanTables.length > 0) {
      listHost.appendChild(
        el('div', { className: 'tag-list' }, store.orphanTables.map((name) =>
          el('button', {
            type: 'button',
            className: name === selectedTable ? 'btn btn-primary btn-sm mono' : 'btn btn-sm mono',
            'data-testid': `orphan-pick-${name}`,
            text: name,
            onClick: () => {
              selectedTable = name;
              typedConfirm = '';
              redraw();
            },
          }),
        )),
      );
    } else {
      listHost.appendChild(el('p', { className: 'muted-text', text: t('ui.designer.orphans.empty') }));
    }

    const tableInput = el('input', {
      id: 'orphan-table-name',
      type: 'text',
      className: 'input mono',
      disabled: readOnly,
      placeholder: t('ui.designer.orphans.tablePlaceholder'),
      value: selectedTable,
      'data-testid': 'orphan-table-input',
      onInput: () => {
        selectedTable = tableInput.value.trim();
        updatePurgeState();
      },
    });
    const confirmInput = el('input', {
      id: 'orphan-confirm-input',
      type: 'text',
      className: 'input mono',
      disabled: readOnly,
      placeholder: selectedTable || t('ui.designer.orphans.tablePlaceholder'),
      value: typedConfirm,
      'data-testid': 'orphan-confirm-input',
      onInput: () => {
        typedConfirm = confirmInput.value.trim();
        updatePurgeState();
      },
    });
    const purgeBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger',
      disabled: true,
      'data-testid': 'orphan-purge-btn',
      text: t('ui.designer.orphans.purgeBtn'),
      onClick: async () => {
        setErr(null);
        purgeBtn.disabled = true;
        try {
          await store.purgeOrphan(selectedTable, typedConfirm);
          notify('success', t('ui.designer.orphans.purged', { name: selectedTable }));
          selectedTable = store.orphanTables[0] || '';
          typedConfirm = '';
          redraw();
        } catch (err) {
          setErr(err);
          updatePurgeState();
        }
      },
    });

    const updatePurgeState = () => {
      purgeBtn.disabled = readOnly || !selectedTable || typedConfirm !== selectedTable;
    };
    updatePurgeState();

    listHost.appendChild(
      el('div', { className: 'form-stack' }, [
        el('div', { className: 'field' }, [
          el('label', { for: 'orphan-table-name', text: t('ui.designer.orphans.tableName') }),
          tableInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', {
            for: 'orphan-confirm-input',
            text: t('ui.designer.orphans.typeConfirm', { name: selectedTable || '…' }),
          }),
          confirmInput,
        ]),
        el('div', { className: 'row-actions' }, [purgeBtn]),
      ]),
    );
  }

  root.appendChild(
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('p', { className: 'page-eyebrow', text: t('ui.designer.eyebrow') }),
        el('h1', { className: 'page-title', text: t('ui.designer.orphans.title') }),
        el('p', { className: 'page-subtitle', text: t('ui.designer.orphans.desc') }),
      ]),
    ]),
  );
  root.appendChild(
    el('div', { className: 'action-bar' }, [
      el('div', { className: 'action-bar-primary' }, [
        el('a', { href: '/designer', className: 'btn btn-sm', 'data-nav': 'true', text: t('ui.common.back') }),
      ]),
    ]),
  );

  root.appendChild(el('section', { className: 'card' }, [statusHost, listHost]));
  redraw();
  return root;
}
