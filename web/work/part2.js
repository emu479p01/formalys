/**
 * Part 2 screens built against exact Emu API shapes (commit 767906e, API.csv,
 * and notes/p7-emu.md) for routes that P6, P7, and P8 are still building:
 *   1. Attachments:
 *      - GET    /api/attachments/{table}/{id}
 *      - POST   /api/attachments/{table}/{id}/file  (optional ?function=...&uploadId=...)
 *      - POST   /api/attachments/{table}/{id}/note
 *      - POST   /api/attachments/{table}/{id}/url
 *      - GET    /api/attachments/{attachmentId}/download
 *      - GET    /api/attachments/{attachmentId}/preview
 *      - DELETE /api/attachments/{attachmentId}
 *   2. Generic table import:
 *      - POST   /api/data/{table}/import/preview    (multipart: file)
 *      - POST   /api/data/{table}/import/commit     (multipart: file, mapping, mode, keyField?)
 *   3. Data entity import:
 *      - POST   /api/data-entities/{name}/import/preview (multipart: file)
 *      - POST   /api/data-entities/{name}/import/commit  (JSON: { previewId })
 *      - GET    /api/data-entities/jobs/{jobId}/errors
 *   4. Export:
 *      - GET    /api/data/{table}/export?format=csv|xlsx
 *      - GET    /api/data-entities/{name}/export?format=csv|xlsx
 *   5. Function & image actions:
 *      - POST   /api/action/{name}
 *      - Image upload via POST /api/attachments/{table}/{recordId}/file?function={name}&uploadId={uuid}
 *   6. Embedded charts:
 *      - GET    /api/charts/{name}                  (returns chart definition with view)
 *      - GET    /api/views/{view}/data              (returns { data: [...] })
 *   7. Report launch:
 *      - GET    /api/report/{name}/pdf
 *
 * Until each backend route exists, the screen states plainly that this feature
 * is not available yet: NO fake data, NO fake success.
 */

import { el, clearNode, renderBanner, openModal, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { buildReportQuery, isDatetimeParameter, reportDatetimeValue, reportParameterKey } from './logic.js';
import { renderFieldControl } from './formRenderer.js';

/**
 * Exact backend routes declared in src/access/classes.rs for each Part 2 feature.
 * Used by tests/ui/work.test.mjs to ensure UNBUILT_PART2_FEATURES never contains
 * a feature whose routes are already marked `built(...)` in src/access/classes.rs.
 */
export const PART2_FEATURE_ROUTES = Object.freeze({
  attachments: [
    ['GET', '/api/attachments/{table}/{id}'],
    ['POST', '/api/attachments/{table}/{id}/file'],
    ['POST', '/api/attachments/{table}/{id}/note'],
    ['POST', '/api/attachments/{table}/{id}/url'],
    ['GET', '/api/attachments/{attachmentId}/download'],
    ['GET', '/api/attachments/{attachmentId}/preview'],
    ['DELETE', '/api/attachments/{attachmentId}'],
  ],
  tableImport: [
    ['POST', '/api/data/{table}/import/preview'],
    ['POST', '/api/data/{table}/import/commit'],
  ],
  dataEntityImport: [
    ['POST', '/api/data-entities/{name}/import/preview'],
    ['POST', '/api/data-entities/{name}/import/commit'],
    ['GET', '/api/data-entities/jobs/{jobId}/errors'],
  ],
  export: [
    ['GET', '/api/data/{table}/export'],
  ],
  dataEntityExport: [
    ['GET', '/api/data-entities/{name}/export'],
  ],
  action: [
    ['POST', '/api/action/{name}'],
  ],
  charts: [
    ['GET', '/api/charts/{name}'],
    ['GET', '/api/views/{name}/data'],
  ],
  reportPdf: [
    ['GET', '/api/report/{name}/pdf'],
  ],
});

/**
 * Single list of Part 2 features that are not built on this branch yet.
 * Empty this list once branch w2 is merged and its routes are `built(...)` in src/access/classes.rs.
 */
export const UNBUILT_PART2_FEATURES = Object.freeze([]);

export function isPart2FeatureBuilt(feature) {
  return !UNBUILT_PART2_FEATURES.includes(feature);
}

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

function formatBytes(bytes) {
  if (bytes == null || !Number.isFinite(Number(bytes))) return '';
  const n = Number(bytes);
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1073741824) return `${(n / 1048576).toFixed(1)} MB`;
  return `${(n / 1073741824).toFixed(2)} GB`;
}

/**
 * 1. Attachments panel (Emu AttachmentPanel.vue shape)
 * GET    /api/attachments/{table}/{id} -> { items: [...] }
 * POST   /api/attachments/{table}/{id}/file
 * POST   /api/attachments/{table}/{id}/note
 * POST   /api/attachments/{table}/{id}/url
 * GET    /api/attachments/{attachmentId}/download
 * GET    /api/attachments/{attachmentId}/preview
 * DELETE /api/attachments/{attachmentId}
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

  if (!isPart2FeatureBuilt('attachments')) {
    body.appendChild(
      renderNotAvailableCard({
        title: t('ui.work.part2.attachmentsTitle'),
        description: t('ui.work.part2.attachmentsPendingDesc'),
        testId: 'attachments-not-available',
      }),
    );
    return host;
  }

  async function load(bannerMsg = null) {
    clearNode(body);
    body.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get(`/api/attachments/${encodeURIComponent(tableName)}/${encodeURIComponent(recordId)}`);
      clearNode(body);
      const feedbackHost = el('div');
      if (bannerMsg) {
        feedbackHost.appendChild(renderBanner(bannerMsg));
      }
      const items = Array.isArray(res?.items) ? res.items : (Array.isArray(res?.data) ? res.data : []);
      if (items.length === 0) {
        body.appendChild(el('p', { className: 'muted-text', 'data-testid': 'attachments-empty', text: t('ui.work.part2.attachmentsEmpty') }));
      } else {
        body.appendChild(
          el('ul', { className: 'nav-list', 'data-testid': 'attachments-list' }, items.map((item) => {
            const isImage = item.kind === 'file'
              && ['image/png', 'image/jpeg', 'image/webp'].includes(item.mimeType);
            const downloadHref = `/api/attachments/${encodeURIComponent(item.id)}/download`;
            const previewHref = `/api/attachments/${encodeURIComponent(item.id)}/preview`;
            const kindLabel = item.kind === 'file'
              ? t('ui.work.part2.attachmentKindFile')
              : item.kind === 'url'
                ? t('ui.work.part2.attachmentKindUrl')
                : t('ui.work.part2.attachmentKindNote');

            const mainChildren = [
              el('span', { className: 'badge badge-neutral', text: kindLabel }),
            ];
            if (isImage) {
              mainChildren.push(
                el('img', {
                  src: previewHref,
                  alt: item.name || '',
                  className: 'attachment-thumb',
                  'data-testid': 'attachment-thumb',
                }),
              );
            }
            if (item.kind === 'file') {
              mainChildren.push(
                el('a', {
                  href: downloadHref,
                  download: item.name || '',
                  text: item.name || '',
                }),
              );
            } else if (item.kind === 'url' && item.url) {
              mainChildren.push(
                el('a', {
                  href: item.url,
                  target: '_blank',
                  rel: 'noopener noreferrer',
                  text: item.name || item.url,
                }),
              );
            } else {
              mainChildren.push(
                el('span', {
                  text: item.text ? item.text : (item.name || ''),
                }),
              );
            }

            const actionChildren = [];
            if (item.bytes != null) {
              actionChildren.push(el('span', { className: 'muted-text', text: formatBytes(item.bytes) }));
            }
            if (isImage) {
              actionChildren.push(
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  'data-testid': 'attachment-preview-btn',
                  text: t('ui.work.part2.previewImage'),
                  onClick: () => {
                    let closePreview = () => {};
                    closePreview = openModal({
                      title: item.name || t('ui.work.part2.previewImage'),
                      closeLabel: t('ui.common.close'),
                      body: el('img', {
                        src: previewHref,
                        alt: item.name || '',
                        className: 'attachment-preview-img',
                        'data-testid': 'attachment-preview-modal-img',
                      }),
                      footer: [
                        el('a', {
                          href: downloadHref,
                          download: item.name || '',
                          className: 'btn btn-sm',
                          text: t('ui.work.part2.downloadFile'),
                        }),
                        el('button', {
                          type: 'button',
                          className: 'btn btn-primary btn-sm',
                          text: t('ui.common.close'),
                          onClick: () => closePreview('close'),
                        }),
                      ],
                    });
                  },
                }),
              );
            }
            if (item.kind === 'file') {
              actionChildren.push(
                el('a', {
                  href: downloadHref,
                  download: item.name || '',
                  className: 'btn btn-sm',
                  'data-testid': 'attachment-download-link',
                  text: t('ui.work.part2.downloadFile'),
                }),
              );
            }
            const deleteBtn = el('button', {
              type: 'button',
              className: 'btn btn-sm btn-danger',
              'data-testid': 'attachment-delete-btn',
              text: t('ui.common.delete'),
              onClick: async () => {
                const confirmed = await confirmDialog({
                  title: t('ui.common.delete'),
                  message: t('ui.work.part2.deleteConfirm'),
                  confirmLabel: t('ui.common.delete'),
                  cancelLabel: t('ui.common.cancel'),
                  danger: true,
                });
                if (!confirmed) return;
                try {
                  await api.delete(`/api/attachments/${encodeURIComponent(item.id)}`);
                  await load({ type: 'success', text: t('ui.work.part2.attachmentDeleted') });
                } catch (err) {
                  clearNode(feedbackHost);
                  feedbackHost.appendChild(renderBanner({
                    type: isUnavailable(err) ? 'info' : 'error',
                    text: isUnavailable(err) ? t('ui.work.part2.notAvailableYet') : (err instanceof ApiError ? err.message : String(err)),
                  }));
                }
              },
            });
            actionChildren.push(deleteBtn);

            return el('li', { className: 'attachment-row', 'data-testid': `attachment-item-${item.kind}` }, [
              el('div', { className: 'attachment-main' }, mainChildren),
              el('div', { className: 'attachment-actions' }, actionChildren),
            ]);
          })),
        );
      }

      const fileInput = el('input', {
        type: 'file',
        className: 'input',
        'aria-label': t('ui.work.part2.uploadFile'),
        'data-testid': 'attachment-file-input',
      });
      const uploadBtn = el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': 'attachment-upload-btn',
        text: t('ui.work.part2.uploadFile'),
        onClick: async () => {
          clearNode(feedbackHost);
          const file = fileInput.files?.[0];
          if (!file) {
            feedbackHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.selectFileFirst') }));
            return;
          }
          const form = new FormData();
          form.append('file', file);
          uploadBtn.disabled = true;
          try {
            await api.postForm(
              `/api/attachments/${encodeURIComponent(tableName)}/${encodeURIComponent(recordId)}/file`,
              form,
            );
            await load({ type: 'success', text: t('ui.work.part2.attachmentAdded') });
          } catch (err) {
            feedbackHost.appendChild(renderBanner({
              type: isUnavailable(err) ? 'info' : 'error',
              text: isUnavailable(err) ? t('ui.work.part2.notAvailableYet') : (err instanceof ApiError ? err.message : String(err)),
            }));
            uploadBtn.disabled = false;
          }
        },
      });

      const noteInput = el('input', {
        type: 'text',
        className: 'input',
        placeholder: t('ui.work.part2.notePlaceholder'),
        'aria-label': t('ui.work.part2.notePlaceholder'),
        'data-testid': 'attachment-note-input',
      });
      const noteBtn = el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': 'attachment-note-btn',
        text: t('ui.work.part2.addNote'),
        onClick: async () => {
          clearNode(feedbackHost);
          const text = noteInput.value.trim();
          if (!text) {
            feedbackHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.noteRequired') }));
            return;
          }
          noteBtn.disabled = true;
          try {
            await api.post(
              `/api/attachments/${encodeURIComponent(tableName)}/${encodeURIComponent(recordId)}/note`,
              { text },
            );
            noteInput.value = '';
            await load({ type: 'success', text: t('ui.work.part2.attachmentAdded') });
          } catch (err) {
            feedbackHost.appendChild(renderBanner({
              type: isUnavailable(err) ? 'info' : 'error',
              text: isUnavailable(err) ? t('ui.work.part2.notAvailableYet') : (err instanceof ApiError ? err.message : String(err)),
            }));
            noteBtn.disabled = false;
          }
        },
      });

      const urlInput = el('input', {
        type: 'url',
        className: 'input',
        placeholder: t('ui.work.part2.urlPlaceholder'),
        'aria-label': t('ui.work.part2.urlPlaceholder'),
        'data-testid': 'attachment-url-input',
      });
      const urlBtn = el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': 'attachment-url-btn',
        text: t('ui.work.part2.addUrl'),
        onClick: async () => {
          clearNode(feedbackHost);
          const url = urlInput.value.trim();
          if (!url) {
            feedbackHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.urlRequired') }));
            return;
          }
          urlBtn.disabled = true;
          try {
            await api.post(
              `/api/attachments/${encodeURIComponent(tableName)}/${encodeURIComponent(recordId)}/url`,
              { url },
            );
            urlInput.value = '';
            await load({ type: 'success', text: t('ui.work.part2.attachmentAdded') });
          } catch (err) {
            feedbackHost.appendChild(renderBanner({
              type: isUnavailable(err) ? 'info' : 'error',
              text: isUnavailable(err) ? t('ui.work.part2.notAvailableYet') : (err instanceof ApiError ? err.message : String(err)),
            }));
            urlBtn.disabled = false;
          }
        },
      });

      body.appendChild(feedbackHost);
      body.appendChild(el('div', { className: 'attachment-input-row' }, [fileInput, uploadBtn]));
      body.appendChild(el('div', { className: 'attachment-input-row' }, [noteInput, noteBtn]));
      body.appendChild(el('div', { className: 'attachment-input-row' }, [urlInput, urlBtn]));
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

function csvCell(val) {
  const s = val == null ? '' : String(val);
  if (/[",\r\n]/.test(s)) return `"${s.replace(/"/g, '""')}"`;
  return s;
}

function downloadFailedRowsCsv(tableName, failed = []) {
  const lines = ['row,error'];
  for (const item of failed) {
    lines.push(`${csvCell(item?.row)},${csvCell(item?.error)}`);
  }
  const blob = new Blob([`\uFEFF${lines.join('\r\n')}\r\n`], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = `${tableName}-import-errors.csv`;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/**
 * 2. Generic table import dialog (Emu ImportDialog.vue shape)
 * POST /api/data/{table}/import/preview (multipart: file)
 *   -> { columns, suggestedMapping: [{ column, field }], rowCount, sampleRows }
 * POST /api/data/{table}/import/commit  (multipart: file, mapping, mode, keyField?)
 *   -> { inserted, updated, skipped, failed: [{ row, error }] }
 */
export function openImportDialog({ tableName, tableLabel, tableFields = [], onImported }) {
  if (!isPart2FeatureBuilt('tableImport')) {
    let closeModal = () => {};
    closeModal = openModal({
      title: `${t('ui.work.part2.importTitle')} — ${tableLabel || tableName}`,
      closeLabel: t('ui.common.close'),
      body: renderNotAvailableCard({
        title: t('ui.work.part2.importTitle'),
        description: t('ui.work.part2.importPendingDesc'),
        testId: 'import-not-available',
      }),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.close'), onClick: () => closeModal('close') }),
      ],
    });
    return;
  }
  const statusHost = el('div');
  const previewHost = el('div', { className: 'form-stack' });
  const errorsHost = el('div', { className: 'form-stack' });
  let selectedFile = null;
  let mapping = {};
  let mode = 'insert';
  let keyField = '';
  let closeModal = () => {};

  const usableFields = (tableFields || []).filter((f) => f && f.name && !f.readOnly);

  const fileInput = el('input', {
    id: 'work-import-file',
    type: 'file',
    className: 'input',
    accept: '.csv,.xlsx,.xls',
    'data-testid': 'work-import-file',
  });

  const applyBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    disabled: true,
    'data-testid': 'work-import-commit',
    text: t('ui.work.part2.importApply'),
    onClick: async () => {
      if (!selectedFile) return;
      clearNode(statusHost);
      clearNode(errorsHost);
      const activeMapping = {};
      for (const [col, fieldName] of Object.entries(mapping)) {
        if (fieldName) activeMapping[col] = fieldName;
      }
      if (Object.keys(activeMapping).length === 0) {
        statusHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.importNeedMapping') }));
        return;
      }
      if (mode === 'upsert' && !keyField) {
        statusHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.importNeedKeyField') }));
        return;
      }
      applyBtn.disabled = true;
      // A preview during the import would let a second import start beside it.
      previewBtn.disabled = true;
      const form = new FormData();
      form.append('file', selectedFile);
      form.append('mapping', JSON.stringify(activeMapping));
      form.append('mode', mode);
      if (mode === 'upsert' && keyField) {
        form.append('keyField', keyField);
      }
      try {
        const res = await api.postForm(`/api/data/${encodeURIComponent(tableName)}/import/commit`, form);
        const failed = Array.isArray(res?.failed) ? res.failed : [];
        statusHost.appendChild(
          renderBanner({
            type: failed.length > 0 ? 'warning' : 'success',
            text: t('ui.work.part2.importSummary', {
              valid: (res?.inserted ?? 0) + (res?.updated ?? 0),
              errors: failed.length,
            }),
          }),
        );
        if (failed.length > 0) {
          errorsHost.appendChild(
            el('div', { className: 'form-stack', 'data-testid': 'work-import-errors' }, [
              el('h3', { className: 'review-subheading', text: t('ui.work.part2.importBadRowsHeading') }),
              el('ul', { className: 'review-error-list' }, failed.map((item) =>
                el('li', {
                  text: `${t('ui.work.part2.importRowLabel', { row: item.row })}: ${item.error}`,
                }),
              )),
              el('div', { className: 'row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  'data-testid': 'work-import-download-errors',
                  text: t('ui.work.part2.downloadErrors'),
                  onClick: () => downloadFailedRowsCsv(tableName, failed),
                }),
              ]),
            ]),
          );
        } else {
          closeModal('done');
        }
        onImported?.();
      } catch (err) {
        statusHost.appendChild(renderBanner({
          type: isUnavailable(err) ? 'info' : 'error',
          text: isUnavailable(err) ? t('ui.work.part2.notAvailableYet') : (err instanceof ApiError ? err.message : String(err)),
        }));
      } finally {
        applyBtn.disabled = !selectedFile;
        previewBtn.disabled = false;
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
      clearNode(errorsHost);
      selectedFile = null;
      mapping = {};
      // The selectors are rebuilt at their first option.
      mode = 'insert';
      keyField = '';
      applyBtn.disabled = true;
      const file = fileInput.files?.[0];
      if (!file) {
        statusHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.selectFileFirst') }));
        return;
      }
      const form = new FormData();
      form.append('file', file);
      // A second click before the answer would draw a second set of selectors.
      previewBtn.disabled = true;
      try {
        const res = await api.postForm(`/api/data/${encodeURIComponent(tableName)}/import/preview`, form);
        selectedFile = file;
        const columns = Array.isArray(res?.columns) ? res.columns : [];
        const suggested = Array.isArray(res?.suggestedMapping) ? res.suggestedMapping : [];
        const sampleRows = Array.isArray(res?.sampleRows) ? res.sampleRows : [];
        mapping = {};
        for (const m of suggested) {
          if (m?.column && m?.field) {
            mapping[m.column] = m.field;
          }
        }
        const rowCount = Number(res?.rowCount ?? 0);
        const mappedCount = Object.keys(mapping).length;
        const summaryBannerHost = el('div');
        const refreshSummary = () => {
          clearNode(summaryBannerHost);
          const count = Object.values(mapping).filter(Boolean).length;
          summaryBannerHost.appendChild(
            renderBanner({
              type: 'info',
              text: t('ui.work.part2.importPreviewSummary', {
                rows: rowCount,
                mapped: count,
              }),
            }),
          );
        };
        refreshSummary();
        previewHost.appendChild(summaryBannerHost);

        // Mode selector (insert / upsert)
        const keyWrap = el('div', { className: 'field', hidden: mode !== 'upsert' });
        const keySelect = el('select', {
          id: 'work-import-key-field',
          className: 'select',
          'data-testid': 'work-import-key-field',
          onChange: () => { keyField = keySelect.value; },
        }, [
          el('option', { value: '', text: t('ui.work.part2.importSkipColumn') }),
          ...usableFields.map((f) => el('option', { value: f.name, text: f.label || f.name })),
        ]);
        keyWrap.appendChild(el('label', { for: 'work-import-key-field', text: t('ui.work.part2.importKeyFieldLabel') }));
        keyWrap.appendChild(keySelect);

        const modeSelect = el('select', {
          id: 'work-import-mode',
          className: 'select',
          'data-testid': 'work-import-mode',
          onChange: () => {
            mode = modeSelect.value;
            keyWrap.hidden = mode !== 'upsert';
          },
        }, [
          el('option', { value: 'insert', text: t('ui.work.part2.importModeInsert') }),
          el('option', { value: 'upsert', text: t('ui.work.part2.importModeUpsert') }),
        ]);
        previewHost.appendChild(el('div', { className: 'field' }, [
          el('label', { for: 'work-import-mode', text: t('ui.work.part2.importModeLabel') }),
          modeSelect,
        ]));
        previewHost.appendChild(keyWrap);

        // Column mapping table
        if (columns.length > 0) {
          const mapRows = columns.map((col) => {
            const select = el('select', {
              className: 'select',
              'aria-label': `${t('ui.work.part2.importTargetField')}: ${col}`,
              'data-testid': `work-import-map-${col}`,
              onChange: () => {
                if (select.value) mapping[col] = select.value;
                else delete mapping[col];
                refreshSummary();
              },
            }, [
              el('option', { value: '', text: t('ui.work.part2.importSkipColumn') }),
              ...usableFields.map((f) => el('option', {
                value: f.name,
                text: f.label || f.name,
                selected: mapping[col] === f.name,
              })),
            ]);
            // If suggested field isn't in usableFields (e.g. caller didn't pass tableFields), keep it selectable
            if (mapping[col] && !usableFields.some((f) => f.name === mapping[col])) {
              select.appendChild(el('option', {
                value: mapping[col],
                text: mapping[col],
                selected: true,
              }));
            }
            return el('tr', null, [
              el('td', { text: col }),
              el('td', null, select),
            ]);
          });

          previewHost.appendChild(el('div', { className: 'form-stack', 'data-testid': 'work-import-mapping' }, [
            el('h3', { className: 'review-subheading', text: t('ui.work.part2.importMapHeading') }),
            el('div', { className: 'table-scroll' }, [
              el('table', { className: 'data-table' }, [
                el('thead', null, el('tr', null, [
                  el('th', { text: t('ui.work.part2.importFileColumn') }),
                  el('th', { text: t('ui.work.part2.importTargetField') }),
                ])),
                el('tbody', null, mapRows),
              ]),
            ]),
          ]));
        }

        // Sample rows preview
        if (columns.length > 0 && sampleRows.length > 0) {
          previewHost.appendChild(el('div', { className: 'form-stack', 'data-testid': 'work-import-sample' }, [
            el('h3', { className: 'review-subheading', text: t('ui.work.part2.importSampleHeading') }),
            el('div', { className: 'table-scroll' }, [
              el('table', { className: 'data-table' }, [
                el('thead', null, el('tr', null, columns.map((c) => el('th', { text: c })))),
                el('tbody', null, sampleRows.slice(0, 5).map((row) =>
                  el('tr', null, columns.map((c) => el('td', { text: row?.[c] ?? '' }))),
                )),
              ]),
            ]),
          ]));
        }

        applyBtn.disabled = mappedCount === 0 && columns.length === 0;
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
      } finally {
        previewBtn.disabled = false;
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
      errorsHost,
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
 * POST /api/data-entities/{name}/import/preview (multipart: file)
 *   -> { previewId, documents, sources: [{ name, rows }], sample }
 * POST /api/data-entities/{name}/import/commit  (JSON: { previewId })
 *   -> { jobId, inserted, updated, linesInserted, linesUpdated, failed, errorFile }
 * Error CSV: GET /api/data-entities/jobs/{jobId}/errors (via res.errorFile)
 */
export function openDataEntityImportDialog({ entityName, entityLabel, onImported }) {
  if (!isPart2FeatureBuilt('dataEntityImport')) {
    let closeModal = () => {};
    closeModal = openModal({
      title: `${t('ui.work.part2.entityImportTitle')} — ${entityLabel || entityName}`,
      closeLabel: t('ui.common.close'),
      body: renderNotAvailableCard({
        title: t('ui.work.part2.entityImportTitle'),
        description: t('ui.work.part2.importPendingDesc'),
        testId: 'entity-import-not-available',
      }),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.close'), onClick: () => closeModal('close') }),
      ],
    });
    return;
  }
  const statusHost = el('div');
  const previewHost = el('div');
  let previewId = null;
  let closeModal = () => {};

  const fileInput = el('input', {
    id: 'work-entity-import-file',
    type: 'file',
    className: 'input',
    accept: '.zip,.xlsx',
  });

  const commitBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    disabled: true,
    'data-testid': 'work-entity-import-commit',
    text: t('ui.work.part2.importApply'),
    onClick: async () => {
      if (!previewId) return;
      clearNode(statusHost);
      commitBtn.disabled = true;
      try {
        const res = await api.post(
          `/api/data-entities/${encodeURIComponent(entityName)}/import/commit`,
          { previewId },
        );
        const failed = Number(res?.failed ?? 0);
        statusHost.appendChild(
          renderBanner({
            type: failed > 0 ? 'warning' : 'success',
            text: t('ui.work.part2.importSummary', {
              valid: (res?.inserted ?? 0) + (res?.updated ?? 0),
              errors: failed,
            }),
          }),
        );
        if (res?.errorFile) {
          statusHost.appendChild(
            el('a', {
              href: res.errorFile,
              className: 'btn btn-sm',
              download: `${res.jobId || 'entity'}-errors.csv`,
              text: t('ui.work.part2.downloadErrors'),
            }),
          );
        }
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

  const previewBtn = el('button', {
    type: 'button',
    className: 'btn',
    'data-testid': 'work-entity-import-preview',
    text: t('ui.work.part2.importPreview'),
    onClick: async () => {
      clearNode(statusHost);
      clearNode(previewHost);
      previewId = null;
      commitBtn.disabled = true;
      const file = fileInput.files?.[0];
      if (!file) {
        statusHost.appendChild(renderBanner({ type: 'warning', text: t('ui.work.part2.selectFileFirst') }));
        return;
      }
      const form = new FormData();
      form.append('file', file);
      try {
        const res = await api.postForm(
          `/api/data-entities/${encodeURIComponent(entityName)}/import/preview`,
          form,
        );
        previewId = res?.previewId || null;
        const docs = Number(res?.documents ?? 0);
        const sources = Array.isArray(res?.sources)
          ? res.sources.map((s) => `${s.name}: ${s.rows}`).join(' · ')
          : '';
        previewHost.appendChild(
          renderBanner({
            type: 'info',
            text: sources ? `${docs} documents · ${sources}` : `${docs} documents`,
          }),
        );
        commitBtn.disabled = !previewId;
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
      previewHost,
    ]),
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      previewBtn,
      commitBtn,
    ],
  });
}

/**
 * 4. Export helper (Emu CSV/XLSX export shape)
 * GET /api/data/{table}/export?format=csv|xlsx
 */
export async function triggerExport({ tableName, format = 'csv', queryParams = {}, notify }) {
  if (!isPart2FeatureBuilt('export')) {
    notify?.('info', t('ui.work.part2.exportNotAvailable'));
    return false;
  }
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
    const truncated = res.headers?.get?.('x-emu-export-truncated');
    if (truncated) {
      notify?.('warning', t('ui.work.part2.exportTruncated', { limit: truncated }));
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
 * 4b. Data entity export helper (Emu data entity export shape)
 * GET /api/data-entities/{name}/export?format=csv|xlsx
 */
export async function triggerDataEntityExport({ entityName, format = 'xlsx', notify }) {
  if (!isPart2FeatureBuilt('dataEntityExport')) {
    notify?.('info', t('ui.work.part2.exportNotAvailable'));
    return false;
  }
  const qs = new URLSearchParams({ format }).toString();
  try {
    const res = await fetch(`/api/data-entities/${encodeURIComponent(entityName)}/export?${qs}`, {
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
    const ext = format === 'csv' ? 'zip' : 'xlsx';
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${entityName}.${ext}`;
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

function safeUuid() {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  const bytes = new Uint8Array(16);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256);
  }
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const h = [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

/**
 * 5. Function & image action page (Emu ActionPage.vue & FunctionImages.vue shapes)
 * Image upload: POST /api/attachments/{table}/{recordId}/file?function={name}&uploadId={uuid}
 * Run action:   POST /api/action/{name} with { ...args, attachmentIds? }
 */
export function renderActionPage({ functionName, functions = [], notify }) {
  const fnMeta = functions.find((f) => f && f.name === functionName) || null;
  const title = fnMeta?.label || functionName || t('ui.work.part2.actionTitle');
  if (!isPart2FeatureBuilt('action')) {
    return el('div', { className: 'form-stack', 'data-testid': 'view-work-action' }, [
      el('div', { className: 'page-header' }, [
        el('h1', { className: 'page-title', text: title }),
      ]),
      renderNotAvailableCard({
        title,
        description: t('ui.work.part2.actionPendingDesc'),
        testId: 'action-not-available',
      }),
    ]);
  }
  const statusHost = el('div');
  const resultHost = el('div', { className: 'form-stack' });
  const paramsHost = el('div', { className: 'form-stack' });
  const paramValues = {};
  const params = Array.isArray(fnMeta?.parameters) ? fnMeta.parameters : [];

  if (params.length === 0 && !fnMeta?.imageInput) {
    paramsHost.appendChild(el('p', { className: 'muted-text', text: t('ui.work.part2.actionNoParams') }));
  }

  for (const param of params) {
    const pType = String(param.type || 'string').toLowerCase();
    const labelText = param.label || param.name;
    let input;
    if (pType === 'boolean') {
      paramValues[param.name] = Boolean(param.default);
      input = el('input', {
        id: `fn-param-${param.name}`,
        type: 'checkbox',
        checked: Boolean(param.default),
        'data-testid': `action-param-${param.name}`,
        onChange: () => { paramValues[param.name] = input.checked; },
      });
      paramsHost.appendChild(
        el('label', { className: 'checkbox-row', for: `fn-param-${param.name}` }, [
          input,
          el('span', { text: labelText }),
        ]),
      );
      continue;
    }

    const htmlType = pType === 'date'
      ? 'date'
      : pType === 'datetime'
        ? 'datetime-local'
        : (pType === 'int' || pType === 'real' || pType === 'number')
          ? 'text'
          : 'text';
    if (param.default !== undefined && param.default !== null) {
      paramValues[param.name] = String(param.default);
    }
    input = el('input', {
      id: `fn-param-${param.name}`,
      type: htmlType,
      inputmode: pType === 'int' ? 'numeric' : (pType === 'real' || pType === 'number') ? 'decimal' : undefined,
      className: 'input',
      required: Boolean(param.required),
      value: param.default !== undefined && param.default !== null ? String(param.default) : '',
      'data-testid': `action-param-${param.name}`,
      onInput: () => { paramValues[param.name] = input.value; },
    });
    paramsHost.appendChild(
      el('div', { className: 'field' }, [
        el('label', {
          for: `fn-param-${param.name}`,
          text: param.required ? `${labelText} *` : labelText,
        }),
        input,
      ]),
    );
  }

  let imageFiles = [];
  const imageListHost = el('div', { className: 'form-stack' });
  if (fnMeta?.imageInput) {
    const imageInputEl = el('input', {
      id: `fn-images-${functionName}`,
      type: 'file',
      className: 'input',
      accept: 'image/jpeg,image/png,image/webp',
      multiple: Boolean(fnMeta.imageInput.multiple),
      'data-testid': 'action-image-input',
      onChange: () => {
        imageFiles = Array.from(imageInputEl.files || []);
        clearNode(imageListHost);
        if (imageFiles.length > 0) {
          imageListHost.appendChild(
            el('ul', { className: 'nav-list' }, imageFiles.map((f) =>
              el('li', { className: 'muted-text', text: `${f.name} (${formatBytes(f.size)})` }),
            )),
          );
        }
      },
    });
    paramsHost.appendChild(
      el('div', { className: 'field' }, [
        el('label', { for: `fn-images-${functionName}`, text: t('ui.work.part2.actionImagesLabel') }),
        imageInputEl,
        imageListHost,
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
      clearNode(resultHost);
      for (const param of params) {
        if (param.required) {
          const val = paramValues[param.name];
          if (val === undefined || val === null || String(val).trim() === '') {
            statusHost.appendChild(
              renderBanner({
                type: 'warning',
                text: t('ui.work.part2.actionMissingParam', { name: param.label || param.name }),
              }),
            );
            return;
          }
        }
      }
      const body = {};
      for (const [k, v] of Object.entries(paramValues)) {
        const pMeta = params.find((p) => p.name === k);
        const pType = String(pMeta?.type || 'string').toLowerCase();
        if (pType === 'int' && v !== '' && v !== undefined && v !== null) {
          const n = Number(v);
          body[k] = Number.isSafeInteger(n) ? n : v;
        } else if ((pType === 'real' || pType === 'number') && v !== '' && v !== undefined && v !== null) {
          body[k] = String(v).trim();
        } else {
          body[k] = v;
        }
      }

      if (fnMeta?.imageInput && imageFiles.length > 0) {
        const recArg = fnMeta.imageInput.recordIdArgument;
        const recId = body[recArg];
        if (recId === undefined || recId === null || String(recId).trim() === '') {
          statusHost.appendChild(
            renderBanner({
              type: 'warning',
              text: t('ui.work.part2.actionNeedRecordId', { name: recArg }),
            }),
          );
          return;
        }
      }

      runBtn.disabled = true;
      runBtn.textContent = t('ui.work.part2.actionRunning');
      statusHost.appendChild(
        renderBanner({ type: 'info', text: t('ui.work.part2.actionRunning') }),
      );
      try {
        if (fnMeta?.imageInput && imageFiles.length > 0) {
          const recId = body[fnMeta.imageInput.recordIdArgument];
          const table = fnMeta.imageInput.table;
          const attachmentIds = [];
          for (const file of imageFiles) {
            const uploadId = safeUuid();
            const form = new FormData();
            form.append('file', file);
            const uploaded = await api.postForm(
              `/api/attachments/${encodeURIComponent(table)}/${encodeURIComponent(recId)}/file?function=${encodeURIComponent(functionName)}&uploadId=${encodeURIComponent(uploadId)}`,
              form,
            );
            if (uploaded?.id) attachmentIds.push(uploaded.id);
          }
          body.attachmentIds = attachmentIds;
        }
        const res = await api.post(`/api/action/${encodeURIComponent(functionName)}`, body);
        clearNode(statusHost);
        notify?.('success', t('ui.work.part2.actionDone'));
        statusHost.appendChild(
          renderBanner({ type: 'success', text: t('ui.work.part2.actionDone') }),
        );
        resultHost.appendChild(
          el('div', { className: 'form-stack', 'data-testid': 'action-result' }, [
            el('h2', { className: 'review-subheading', text: t('ui.work.part2.actionResultHeading') }),
            el('pre', { className: 'mono', text: typeof res === 'string' ? res : JSON.stringify(res, null, 2) }),
          ]),
        );
      } catch (err) {
        clearNode(statusHost);
        const isRefusal = err instanceof ApiError && (err.status === 403 || err.status === 404);
        statusHost.appendChild(
          renderBanner({
            type: 'error',
            text: isRefusal
              ? t('ui.work.part2.actionRefused')
              : (err instanceof ApiError ? err.message : String(err)),
          }),
        );
      } finally {
        runBtn.disabled = false;
        runBtn.textContent = t('ui.work.part2.runAction');
      }
    },
  });

  return el('div', { className: 'form-stack work-launch', 'data-testid': 'view-work-action' }, [
    el('div', { className: 'page-header' }, [
      el('h1', { className: 'page-title', text: title }),
    ]),
    el('section', { className: 'card form-stack' }, [
      statusHost,
      paramsHost,
      el('div', { className: 'row-actions' }, [runBtn]),
      resultHost,
    ]),
  ]);
}

/**
 * 6. Embedded chart card (Emu EmbeddedChart.vue shape)
 * GET /api/charts/{name} -> chart definition (includes `view`)
 * GET /api/views/{view}/data?limit=10000&param.* -> { data: [...] }
 */
export function renderEmbeddedChart({ chartConfig, charts = [] }) {
  const chartName = chartConfig?.chart || chartConfig?.name || '';
  const chartMeta = charts.find((c) => c && c.name === chartName) || null;
  const title = chartConfig?.label || chartMeta?.label || chartName || t('ui.work.part2.chartTitle');
  const host = el('section', { className: 'card work-group-card', 'data-testid': `embedded-chart-${chartName}` });
  const body = el('div');
  host.appendChild(el('h2', { className: 'card-title work-group-title', text: title }));
  host.appendChild(body);

  if (!isPart2FeatureBuilt('charts')) {
    body.appendChild(
      renderNotAvailableCard({
        title,
        description: t('ui.work.part2.chartPendingDesc'),
        testId: `chart-not-available-${chartName}`,
      }),
    );
    return host;
  }

  async function load() {
    clearNode(body);
    body.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const def = chartMeta?.view
        ? chartMeta
        : await api.get(`/api/charts/${encodeURIComponent(chartName)}`);
      const viewName = def?.view;
      if (!viewName) {
        clearNode(body);
        body.appendChild(
          renderNotAvailableCard({
            title,
            description: t('ui.work.part2.chartPendingDesc'),
            testId: `chart-not-available-${chartName}`,
          }),
        );
        return;
      }
      const res = await api.get(`/api/views/${encodeURIComponent(viewName)}/data?limit=10000`);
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
 * Inputs for the declared parameters of a report. The input type comes from the source
 * table field; a field the page knows nothing about gets a text input.
 */
function reportParameterInputs({ parameters, table, tables, enums }) {
  const items = new Map();
  const searchLookup = async (refTable, query) => {
    const qs = new URLSearchParams({ lookup: '1', limit: '25', ...(query ? { search: query } : {}) });
    const res = await api.get(`/api/data/${encodeURIComponent(refTable)}?${qs}`);
    return Array.isArray(res?.data) ? res.data : [];
  };

  for (const parameter of parameters) {
    const key = reportParameterKey(parameter);
    if (items.has(key)) continue;
    const field = (table?.fields || []).find((f) => f.name === parameter.field) || null;
    const id = `report-param-${items.size}`;
    let label = parameter.label || field?.label || parameter.field;
    if (parameter.operator === 'from' || parameter.operator === 'to') {
      if (!parameter.label) label = t(`ui.work.report.param_${parameter.operator}`, { label });
    }
    const item = { key, label, value: '', control: null, input: null };
    const set = (value) => { item.value = value === null || value === undefined ? '' : String(value); };
    const enumDef = field?.type === 'enum' ? (enums || []).find((e) => e.name === field.enumName) : null;
    const reference = field?.type === 'reference'
      && (tables || []).some((tb) => tb.name === field.reference?.table);

    if (field?.type === 'boolean' || enumDef) {
      const options = enumDef
        ? (enumDef.values || []).map((v) => [String(v.value), v.label || v.name])
        : [['true', t('ui.work.yes')], ['false', t('ui.work.no')]];
      item.input = el('select', { id, className: 'select', onChange: () => set(item.input.value) }, [
        el('option', { value: '', text: t('ui.work.chooseOption') }),
        ...options.map(([value, text]) => el('option', { value, text })),
      ]);
      item.control = item.input;
    } else if (reference) {
      item.control = renderFieldControl({
        field: { name: field.name, label, type: 'reference', reference: field.reference },
        value: '',
        inputId: id,
        onSearchLookup: searchLookup,
        onChange: set,
      });
      item.input = item.control.querySelector('input');
      // Typing over a chosen record drops the choice until another one is picked.
      item.input.addEventListener('input', () => { item.value = ''; });
    } else {
      const numeric = field?.type === 'int' || field?.type === 'real';
      const datetime = isDatetimeParameter(parameter, field);
      const read = () => set(datetime
        ? reportDatetimeValue(item.input.value, parameter.operator)
        : item.input.value);
      item.input = el('input', {
        id,
        className: 'input',
        type: datetime ? 'datetime-local' : field?.type === 'date' ? 'date' : numeric ? 'number' : 'text',
        step: numeric ? (field.type === 'int' ? '1' : 'any') : null,
        onInput: read,
        onChange: read,
      });
      item.control = item.input;
    }
    item.input.setAttribute('data-testid', `report-param-${key}`);
    item.required = parameters.some((p) => reportParameterKey(p) === key && p.required === true);
    if (item.required) item.input.setAttribute('aria-required', 'true');
    item.error = el('p', { id: `${id}-error`, className: 'field-error', hidden: true });
    item.node = el('div', { className: 'field' }, [
      el('label', { for: id }, [
        label,
        item.required ? el('span', { className: 'required-mark', 'aria-hidden': 'true', text: ' *' }) : null,
        item.required ? el('span', { className: 'sr-only', text: ` (${t('ui.work.required')})` }) : null,
      ]),
      item.control,
      item.error,
    ]);
    items.set(key, item);
  }
  return [...items.values()];
}

/** Marks or clears the message under one parameter input. */
function setParameterError(item, message) {
  item.error.hidden = !message;
  item.error.textContent = message;
  item.input.classList.toggle('is-invalid', Boolean(message));
  if (message) {
    item.input.setAttribute('aria-invalid', 'true');
    item.input.setAttribute('aria-describedby', item.error.id);
  } else {
    item.input.removeAttribute('aria-invalid');
    item.input.removeAttribute('aria-describedby');
  }
}

/**
 * 7. Report launch page (Emu ReportLaunchPage.vue shape)
 * GET /api/report/{name}/pdf
 */
export function renderReportLaunchPage({ reportName, reports = [], tables = [], enums = [] }) {
  const reportMeta = reports.find((r) => r && r.name === reportName) || null;
  const title = reportMeta?.label || reportName || t('ui.work.part2.reportTitle');
  if (!isPart2FeatureBuilt('reportPdf')) {
    return el('div', { className: 'form-stack', 'data-testid': 'view-work-report' }, [
      el('div', { className: 'page-header' }, [
        el('h1', { className: 'page-title', text: title }),
      ]),
      renderNotAvailableCard({
        title,
        description: t('ui.work.part2.reportPendingDesc'),
        testId: 'report-not-available',
      }),
    ]);
  }
  const statusHost = el('div');
  const parameters = Array.isArray(reportMeta?.parameters) ? reportMeta.parameters : [];
  const items = reportParameterInputs({
    parameters,
    table: tables.find((tb) => tb.name === reportMeta?.dataSource),
    tables,
    enums,
  });

  /** The query to send, or null after marking what has to be filled in first. */
  const readParameters = () => {
    const values = Object.fromEntries(items.map((item) => [item.key, item.value]));
    const { query, missing } = buildReportQuery(parameters, values);
    let first = null;
    for (const item of items) {
      let message = '';
      if (item.input.validity?.badInput) {
        message = t('ui.work.report.paramInvalid', { label: item.label });
      } else if (item.value === '' && item.control !== item.input && item.input.value.trim()) {
        message = t('ui.work.report.paramPickRecord', { label: item.label });
      } else if (missing.includes(item.key)) {
        message = t('ui.work.validation.required', { label: item.label });
      }
      setParameterError(item, message);
      if (message) first ||= item;
    }
    if (!first) return query;
    statusHost.appendChild(renderBanner({ type: 'error', text: t('ui.work.report.paramsIncomplete') }));
    first.input.focus();
    return null;
  };

  const downloadBtn = el('button', {
    type: items.length > 0 ? 'submit' : 'button',
    className: 'btn btn-primary',
    'data-testid': 'report-launch-btn',
    text: t('ui.work.part2.openReportPdf'),
    onClick: async (event) => {
      event.preventDefault();
      clearNode(statusHost);
      const query = readParameters();
      if (query === null) return;
      try {
        const res = await fetch(`/api/report/${encodeURIComponent(reportName)}/pdf${query ? `?${query}` : ''}`, {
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
          const body = res.status === 400 || res.status === 422 ? await res.json().catch(() => null) : null;
          const reason = body?.error?.message || body?.error || body?.message;
          statusHost.appendChild(renderBanner({
            type: 'error',
            text: typeof reason === 'string' ? reason : t('ui.work.part2.reportFailed'),
          }));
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

  return el('div', { className: 'form-stack work-launch', 'data-testid': 'view-work-report' }, [
    el('div', { className: 'page-header' }, [
      el('h1', { className: 'page-title', text: title }),
    ]),
    el(items.length > 0 ? 'form' : 'section', { className: 'card form-stack', noValidate: items.length > 0 ? true : null }, [
      statusHost,
      ...items.map((item) => item.node),
      el('div', { className: 'row-actions' }, [downloadBtn]),
    ]),
  ]);
}
