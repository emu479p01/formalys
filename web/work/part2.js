/**
 * Part 2 screens built against exact Emu API shapes for routes P6, P7, and P8
 * are still building:
 *   1. Attachments:        GET/POST /api/data/:table/:id/attachments, DELETE /api/attachments/:id
 *   2. Import (preview):   POST /api/data/:table/import/preview, /apply, error file
 *   3. Data entity import: POST /api/entities/:name/import/preview, /apply
 *   4. Export:             GET /api/data/:table/export?format=csv|xlsx
 *   5. Function & images:  POST /api/functions/:name, GET/POST /api/functions/:name/images
 *   6. Embedded charts:    GET /api/charts/:name/data
 *   7. Report launch:      GET /api/reports/:name/pdf
 *
 * Until each backend route exists, the screen states plainly that this feature
 * is not available yet: NO fake data, NO fake success.
 */

import { el, clearNode, renderBanner, openModal } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

function isUnavailable(err) {
  return err instanceof ApiError && (err.status === 404 || err.status === 501 || err.status === 405);
}

function renderNotAvailableCard({ title, description, testId }) {
  return el('section', {
    className: 'state-panel work-not-available',
    role: 'status',
    'data-testid': testId,
  }, [
    el('h2', { text: title }),
    el('p', { text: t('ui.work.part2.notAvailableYet') }),
    description ? el('p', { className: 'muted-text', text: description }) : null,
  ]);
}

/**
 * 1. Attachments panel (Emu AttachmentPanel.vue shape)
 */
export function renderAttachmentPanel({ tableName, recordId }) {
  const host = el('section', {
    className: 'card work-group-card',
    'data-testid': 'work-attachments-panel',
  });
  const body = el('div', { className: 'form-stack' });
  host.appendChild(
    el('div', { className: 'page-header' }, [
      el('h2', { className: 'card-title work-group-title', text: t('ui.work.part2.attachmentsTitle') }),
    ]),
  );
  host.appendChild(body);

  if (!tableName || !recordId || recordId === 'new') {
    body.appendChild(el('p', { className: 'muted-text', text: t('ui.work.part2.attachmentsSaveFirst') }));
    return host;
  }

  async function load() {
    clearNode(body);
    body.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get(`/api/data/${encodeURIComponent(tableName)}/${encodeURIComponent(recordId)}/attachments`);
      clearNode(body);
      const items = Array.isArray(res?.data) ? res.data : (Array.isArray(res) ? res : []);
      if (items.length === 0) {
        body.appendChild(el('p', { className: 'muted-text', text: t('ui.work.part2.attachmentsEmpty') }));
      } else {
        body.appendChild(
          el('ul', { className: 'nav-list' }, items.map((item) =>
            el('li', { className: 'attachment-row' }, [
              el('span', { text: item.fileName || item.name || '' }),
              item.size !== undefined ? el('span', { className: 'muted-text', text: `${item.size} B` }) : null,
            ]),
          )),
        );
      }
      const fileInput = el('input', {
        type: 'file',
        className: 'input',
        'aria-label': t('ui.work.part2.uploadFile'),
      });
      const uploadBtn = el('button', {
        type: 'button',
        className: 'btn btn-sm',
        text: t('ui.work.part2.uploadFile'),
        onClick: async () => {
          const file = fileInput.files?.[0];
          if (!file) return;
          const form = new FormData();
          form.append('file', file);
          try {
            await api.postForm(`/api/data/${encodeURIComponent(tableName)}/${encodeURIComponent(recordId)}/attachments`, form);
            await load();
          } catch (err) {
            body.appendChild(renderBanner({
              type: isUnavailable(err) ? 'info' : 'error',
              text: isUnavailable(err) ? t('ui.work.part2.notAvailableYet') : (err instanceof ApiError ? err.message : String(err)),
            }));
          }
        },
      });
      body.appendChild(el('div', { className: 'row-actions' }, [fileInput, uploadBtn]));
    } catch (err) {
      clearNode(body);
      if (isUnavailable(err)) {
        body.appendChild(
          renderNotAvailableCard({
            title: t('ui.work.part2.attachmentsTitle'),
            description: t('ui.work.part2.attachmentsPendingDesc'),
            testId: 'attachments-not-available',
          }),
        );
      } else {
        body.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
      }
    }
  }

  void load();
  return host;
}

/**
 * 2. Import dialog with preview & error file (Emu ImportDialog.vue shape)
 */
export function openImportDialog({ tableName, tableLabel, onImported }) {
  const statusHost = el('div');
  const previewHost = el('div');
  let previewToken = null;
  let closeModal = () => {};

  const fileInput = el('input', {
    id: 'work-import-file',
    type: 'file',
    className: 'input',
    accept: '.csv,.xlsx',
    'data-testid': 'work-import-file',
  });

  const applyBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    disabled: true,
    'data-testid': 'work-import-apply',
    text: t('ui.work.part2.importApply'),
    onClick: async () => {
      if (!previewToken) return;
      clearNode(statusHost);
      applyBtn.disabled = true;
      try {
        await api.post(`/api/data/${encodeURIComponent(tableName)}/import/apply`, { previewToken });
        closeModal('done');
        onImported?.();
      } catch (err) {
        statusHost.appendChild(renderBanner({
          type: isUnavailable(err) ? 'info' : 'error',
          text: isUnavailable(err) ? t('ui.work.part2.notAvailableYet') : (err instanceof ApiError ? err.message : String(err)),
        }));
      }
    },
  });

  const previewBtn = el('button', {
    type: 'button',
    className: 'btn',
    'data-testid': 'work-import-preview',
    text: t('ui.work.part2.importPreview'),
    onClick: async () => {
      clearNode(statusHost);
      clearNode(previewHost);
      previewToken = null;
      applyBtn.disabled = true;
      const file = fileInput.files?.[0];
      if (!file) {
        statusHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.selectFileFirst') }));
        return;
      }
      const form = new FormData();
      form.append('file', file);
      try {
        const res = await api.postForm(`/api/data/${encodeURIComponent(tableName)}/import/preview`, form);
        previewToken = res?.previewToken || res?.token || null;
        const okCount = res?.validCount ?? res?.created ?? 0;
        const errCount = Array.isArray(res?.errors) ? res.errors.length : (res?.errorCount ?? 0);
        previewHost.appendChild(
          renderBanner({
            type: errCount > 0 ? 'warning' : 'info',
            text: t('ui.work.part2.importSummary', { valid: okCount, errors: errCount }),
          }),
        );
        if (res?.errorFileUrl) {
          previewHost.appendChild(
            el('a', {
              href: res.errorFileUrl,
              className: 'btn btn-sm',
              download: 'import-errors.csv',
              text: t('ui.work.part2.downloadErrors'),
            }),
          );
        }
        applyBtn.disabled = !previewToken;
      } catch (err) {
        if (isUnavailable(err)) {
          statusHost.appendChild(
            renderNotAvailableCard({
              title: t('ui.work.part2.importTitle'),
              description: t('ui.work.part2.importPendingDesc'),
              testId: 'import-not-available',
            }),
          );
        } else {
          statusHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
        }
      }
    },
  });

  closeModal = openModal({
    title: `${t('ui.work.part2.importTitle')} — ${tableLabel || tableName}`,
    closeLabel: t('ui.common.close'),
    body: el('div', { className: 'form-stack' }, [
      statusHost,
      el('div', { className: 'field' }, [
        el('label', { for: 'work-import-file', text: t('ui.work.part2.importFileLabel') }),
        fileInput,
      ]),
      previewHost,
    ]),
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      previewBtn,
      applyBtn,
    ],
  });
}

/**
 * 3. Data entity import dialog (Emu DataEntityImportDialog.vue shape)
 */
export function openDataEntityImportDialog({ entityName, entityLabel, onImported }) {
  const statusHost = el('div');
  let closeModal = () => {};
  const fileInput = el('input', {
    id: 'work-entity-import-file',
    type: 'file',
    className: 'input',
    accept: '.zip,.xlsx',
  });
  const submitBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    text: t('ui.work.part2.importPreview'),
    onClick: async () => {
      clearNode(statusHost);
      const file = fileInput.files?.[0];
      if (!file) {
        statusHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.selectFileFirst') }));
        return;
      }
      const form = new FormData();
      form.append('file', file);
      try {
        await api.postForm(`/api/entities/${encodeURIComponent(entityName)}/import/preview`, form);
        onImported?.();
      } catch (err) {
        statusHost.appendChild(
          isUnavailable(err)
            ? renderNotAvailableCard({
                title: t('ui.work.part2.entityImportTitle'),
                description: t('ui.work.part2.importPendingDesc'),
                testId: 'entity-import-not-available',
              })
            : renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
      }
    },
  });

  closeModal = openModal({
    title: `${t('ui.work.part2.entityImportTitle')} — ${entityLabel || entityName}`,
    closeLabel: t('ui.common.close'),
    body: el('div', { className: 'form-stack' }, [
      statusHost,
      el('div', { className: 'field' }, [
        el('label', { for: 'work-entity-import-file', text: t('ui.work.part2.importFileLabel') }),
        fileInput,
      ]),
    ]),
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      submitBtn,
    ],
  });
}

/**
 * 4. Export helper (Emu CSV/XLSX export shape)
 */
export async function triggerExport({ tableName, format = 'csv', queryParams = {}, notify }) {
  const qs = new URLSearchParams({ ...queryParams, format }).toString();
  try {
    const res = await fetch(`/api/data/${encodeURIComponent(tableName)}/export?${qs}`, {
      credentials: 'same-origin',
    });
    if (res.status === 404 || res.status === 501 || res.status === 405) {
      notify?.('info', t('ui.work.part2.exportNotAvailable'));
      return false;
    }
    if (!res.ok) {
      notify?.('error', t('ui.work.part2.exportFailed'));
      return false;
    }
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${tableName}.${format}`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
    return true;
  } catch {
    notify?.('error', t('ui.work.part2.exportFailed'));
    return false;
  }
}

/**
 * 5. Function & image action page / dialog (Emu ActionPage.vue & ActionDialog.vue & FunctionImages.vue shapes)
 */
export function renderActionPage({ functionName, functions = [], notify }) {
  const fnMeta = functions.find((f) => f && f.name === functionName) || null;
  const title = fnMeta?.label || functionName || t('ui.work.part2.actionTitle');
  const statusHost = el('div');
  const paramsHost = el('div', { className: 'form-stack' });
  const paramValues = {};

  for (const param of fnMeta?.parameters || []) {
    const input = el('input', {
      id: `fn-param-${param.name}`,
      type: 'text',
      className: 'input',
      onInput: () => { paramValues[param.name] = input.value; },
    });
    paramsHost.appendChild(
      el('div', { className: 'field' }, [
        el('label', { for: `fn-param-${param.name}`, text: param.label || param.name }),
        input,
      ]),
    );
  }

  const runBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    'data-testid': 'action-run-btn',
    text: t('ui.work.part2.runAction'),
    onClick: async () => {
      clearNode(statusHost);
      try {
        const res = await api.post(`/api/functions/${encodeURIComponent(functionName)}`, { args: paramValues });
        notify?.('success', t('ui.work.part2.actionDone'));
        statusHost.appendChild(el('pre', { className: 'mono', text: JSON.stringify(res, null, 2) }));
      } catch (err) {
        statusHost.appendChild(
          isUnavailable(err)
            ? renderNotAvailableCard({
                title,
                description: t('ui.work.part2.actionPendingDesc'),
                testId: 'action-not-available',
              })
            : renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
      }
    },
  });

  return el('div', { className: 'form-stack', 'data-testid': 'view-work-action' }, [
    el('div', { className: 'page-header' }, [
      el('h1', { className: 'page-title', text: title }),
    ]),
    el('section', { className: 'card form-stack' }, [
      statusHost,
      paramsHost,
      el('div', { className: 'row-actions' }, [runBtn]),
    ]),
  ]);
}

/**
 * 6. Embedded chart card (Emu EmbeddedChart.vue shape)
 */
export function renderEmbeddedChart({ chartConfig, charts = [] }) {
  const chartName = chartConfig?.chart || chartConfig?.name || '';
  const chartMeta = charts.find((c) => c && c.name === chartName) || null;
  const title = chartConfig?.label || chartMeta?.label || chartName || t('ui.work.part2.chartTitle');
  const host = el('section', { className: 'card work-group-card', 'data-testid': `embedded-chart-${chartName}` });
  const body = el('div');
  host.appendChild(el('h2', { className: 'card-title work-group-title', text: title }));
  host.appendChild(body);

  async function load() {
    clearNode(body);
    body.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get(`/api/charts/${encodeURIComponent(chartName)}/data`);
      clearNode(body);
      const rows = Array.isArray(res?.data) ? res.data : (Array.isArray(res) ? res : []);
      if (rows.length === 0) {
        body.appendChild(el('p', { className: 'muted-text', text: t('ui.work.part2.chartNoData') }));
        return;
      }
      body.appendChild(el('pre', { className: 'mono', text: JSON.stringify(rows, null, 2) }));
    } catch (err) {
      clearNode(body);
      if (isUnavailable(err)) {
        body.appendChild(
          renderNotAvailableCard({
            title,
            description: t('ui.work.part2.chartPendingDesc'),
            testId: `chart-not-available-${chartName}`,
          }),
        );
      } else {
        body.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
      }
    }
  }

  void load();
  return host;
}

/**
 * 7. Report launch page (Emu ReportLaunchPage.vue shape)
 */
export function renderReportLaunchPage({ reportName, reports = [] }) {
  const reportMeta = reports.find((r) => r && r.name === reportName) || null;
  const title = reportMeta?.label || reportName || t('ui.work.part2.reportTitle');
  const statusHost = el('div');

  const downloadBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    'data-testid': 'report-launch-btn',
    text: t('ui.work.part2.openReportPdf'),
    onClick: async () => {
      clearNode(statusHost);
      try {
        const res = await fetch(`/api/reports/${encodeURIComponent(reportName)}/pdf`, {
          credentials: 'same-origin',
        });
        if (res.status === 404 || res.status === 501 || res.status === 405) {
          statusHost.appendChild(
            renderNotAvailableCard({
              title,
              description: t('ui.work.part2.reportPendingDesc'),
              testId: 'report-not-available',
            }),
          );
          return;
        }
        if (!res.ok) {
          statusHost.appendChild(renderBanner({ type: 'error', text: t('ui.work.part2.reportFailed') }));
          return;
        }
        const blob = await res.blob();
        const url = URL.createObjectURL(blob);
        window.open(url, '_blank', 'noopener');
      } catch {
        statusHost.appendChild(renderBanner({ type: 'error', text: t('ui.work.part2.reportFailed') }));
      }
    },
  });

  return el('div', { className: 'form-stack', 'data-testid': 'view-work-report' }, [
    el('div', { className: 'page-header' }, [
      el('h1', { className: 'page-title', text: title }),
    ]),
    el('section', { className: 'card form-stack' }, [
      statusHost,
      el('div', { className: 'row-actions' }, [downloadBtn]),
    ]),
  ]);
}
