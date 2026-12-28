/**
 * System Settings -> App Data, Archive & Jobs.
 * Plain language, clear warnings before anything destructive, and typed confirmation
 * matching the app name for both Replace and Delete.
 */

import { el, clearNode, renderBanner, openModal, actionBar, sectionIntro, panel } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

function formatUnixTime(seconds) {
  if (!seconds) return '—';
  const ms = Number(seconds) > 1e12 ? Number(seconds) : Number(seconds) * 1000;
  const d = new Date(ms);
  return Number.isNaN(d.getTime()) ? String(seconds) : d.toLocaleString();
}

export function mountDataSection(container, { notify }) {
  let cancelled = false;
  const appDataHost = el('div', { className: 'form-stack' });
  const archiveHost = el('div', { className: 'panel-grid' });

  function openDeleteAppDataModal(app, onDone) {
    const errHost = el('div');
    const confirmInput = el('input', {
      id: 'app-data-delete-confirm',
      type: 'text',
      className: 'input',
      placeholder: app.name,
      'data-testid': 'app-data-delete-confirm',
    });
    const deleteBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger',
      disabled: true,
      'data-testid': 'app-data-delete-submit',
      text: t('ui.settings.data.deleteBtn'),
      onClick: async () => {
        if (confirmInput.value.trim() !== app.name) return;
        clearNode(errHost);
        deleteBtn.disabled = true;
        try {
          await api.delete(`/api/system/app-data/${encodeURIComponent(app.name)}`, {
            confirmation: app.name,
          });
          closeModal('deleted');
          notify?.('success', t('ui.settings.data.deleteDone', { app: app.label || app.name }));
          await onDone();
        } catch (err) {
          errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
          deleteBtn.disabled = false;
        }
      },
    });
    confirmInput.addEventListener('input', () => {
      deleteBtn.disabled = confirmInput.value.trim() !== app.name;
    });

    let closeModal = () => {};
    closeModal = openModal({
      title: t('ui.settings.data.deleteTitle', { app: app.label || app.name }),
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack' }, [
        renderBanner({ type: 'warning', text: t('ui.settings.data.deleteWarning', { rows: app.totalRows || 0 }) }),
        errHost,
        el('div', { className: 'field' }, [
          el('label', { for: 'app-data-delete-confirm', text: t('ui.settings.data.typeToConfirm', { name: app.name }) }),
          confirmInput,
        ]),
      ]),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        deleteBtn,
      ],
    });
  }

  function openReplaceAppDataModal(app, onDone) {
    const errHost = el('div');
    const previewHost = el('div', { className: 'form-stack' });
    let previewId = '';
    let closeModal = () => {};

    const fileInput = el('input', {
      id: 'app-data-replace-file',
      type: 'file',
      className: 'input',
      accept: '.emuappdata,.zip,application/zip',
      'data-testid': 'app-data-replace-file',
    });
    const confirmInput = el('input', {
      id: 'app-data-replace-confirm',
      type: 'text',
      className: 'input',
      placeholder: app.name,
      'data-testid': 'app-data-replace-confirm',
    });
    const replaceBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger',
      disabled: true,
      'data-testid': 'app-data-replace-submit',
      text: t('ui.settings.data.replaceBtn'),
      onClick: async () => {
        if (!previewId || confirmInput.value.trim() !== app.name) return;
        clearNode(errHost);
        replaceBtn.disabled = true;
        try {
          await api.post(`/api/system/app-data/${encodeURIComponent(app.name)}/import/replace`, {
            previewId,
            confirmation: app.name,
          });
          closeModal('replaced');
          notify?.('success', t('ui.settings.data.replaceDone', { app: app.label || app.name }));
          await onDone();
        } catch (err) {
          errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
          replaceBtn.disabled = false;
        }
      },
    });
    const syncReplace = () => {
      replaceBtn.disabled = !previewId || confirmInput.value.trim() !== app.name;
    };
    confirmInput.addEventListener('input', syncReplace);

    const previewBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      text: t('ui.settings.data.previewBtn'),
      onClick: async () => {
        clearNode(errHost);
        clearNode(previewHost);
        previewId = '';
        syncReplace();
        const file = fileInput.files?.[0];
        if (!file) {
          errHost.appendChild(renderBanner({ type: 'warning', text: t('ui.settings.data.selectFileFirst') }));
          return;
        }
        const form = new FormData();
        form.append('file', file);
        previewBtn.disabled = true;
        try {
          const res = await api.postForm(`/api/system/app-data/${encodeURIComponent(app.name)}/import/preview`, form);
          previewId = res?.previewId || '';
          const tables = Array.isArray(res?.tables) ? res.tables : [];
          previewHost.appendChild(
            renderBanner({ type: 'warning', text: t('ui.settings.data.replaceWarning') }),
          );
          if (tables.length > 0) {
            previewHost.appendChild(
              el('ul', { className: 'nav-list' }, tables.map((tb) =>
                el('li', { text: `${tb.label || tb.name}: ${tb.incomingRows ?? tb.rows ?? 0}` }),
              )),
            );
          }
          syncReplace();
        } catch (err) {
          errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
        } finally {
          previewBtn.disabled = false;
        }
      },
    });

    closeModal = openModal({
      title: t('ui.settings.data.replaceTitle', { app: app.label || app.name }),
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack' }, [
        errHost,
        el('div', { className: 'field' }, [
          el('label', { for: 'app-data-replace-file', text: t('ui.settings.data.choosePackage') }),
          fileInput,
        ]),
        el('div', { className: 'row-actions' }, [previewBtn]),
        previewHost,
        el('div', { className: 'field' }, [
          el('label', { for: 'app-data-replace-confirm', text: t('ui.settings.data.typeToConfirm', { name: app.name }) }),
          confirmInput,
        ]),
      ]),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        replaceBtn,
      ],
    });
  }

  async function loadAppData() {
    clearNode(appDataHost);
    appDataHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get('/api/system/app-data');
      if (cancelled) return;
      clearNode(appDataHost);
      const apps = Array.isArray(res?.apps) ? res.apps : [];
      if (apps.length === 0) {
        appDataHost.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.data.noApps') }));
        return;
      }
      appDataHost.appendChild(el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.header.appsGroup') }),
            el('th', { text: t('ui.settings.instance.tableRows') }),
            el('th', { text: t('ui.settings.users.colActions') }),
          ])),
          el('tbody', null, apps.map((app) => el('tr', { 'data-testid': `app-data-row-${app.name}` }, [
            el('td', { 'data-label': t('ui.header.appsGroup') }, el('strong', { text: app.label || app.name })),
            el('td', {
              'data-label': t('ui.settings.instance.tableRows'),
              text: t('ui.settings.data.rowCountSummary', { count: app.totalRows ?? 0 }),
            }),
            el('td', { 'data-label': t('ui.settings.users.colActions') }, el('div', { className: 'row-actions row-actions-split' }, [
              el('a', {
                href: `/api/system/app-data/${encodeURIComponent(app.name)}/export`,
                className: 'btn btn-quiet btn-sm btn-xs',
                text: t('ui.settings.data.exportBtn'),
              }),
              el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm btn-xs',
                'data-testid': `app-data-replace-${app.name}`,
                text: t('ui.settings.data.replaceBtn'),
                onClick: () => openReplaceAppDataModal(app, loadAppData),
              }),
              el('button', {
                type: 'button',
                className: 'btn btn-danger btn-sm btn-xs',
                'data-testid': `app-data-delete-${app.name}`,
                text: t('ui.settings.data.deleteBtn'),
                onClick: () => openDeleteAppDataModal(app, loadAppData),
              }),
            ])),
          ]))),
        ]),
      ]));
    } catch (err) {
      if (cancelled) return;
      clearNode(appDataHost);
      appDataHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    }
  }

  async function loadArchiveAndJobs() {
    clearNode(archiveHost);
    archiveHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    const [policiesRes, jobsRes, docsRes] = await Promise.allSettled([
      api.get('/api/system/archive/policies'),
      api.get('/api/system/data-jobs?limit=25'),
      api.get('/api/system/archive/documents?limit=25'),
    ]);
    if (cancelled) return;
    clearNode(archiveHost);

    // Policies
    const policiesCard = el('div', { className: 'card panel' }, [
      el('h3', { className: 'review-subheading', text: t('ui.settings.data.policiesTitle') }),
    ]);
    if (policiesRes.status === 'rejected') {
      policiesCard.appendChild(renderBanner({ type: 'error', text: policiesRes.reason?.message || String(policiesRes.reason) }));
    } else {
      const policies = Array.isArray(policiesRes.value?.policies) ? policiesRes.value.policies : [];
      if (policies.length === 0) {
        policiesCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.data.noPolicies') }));
      } else {
        policiesCard.appendChild(
          el('ul', { className: 'nav-list' }, policies.map((p) =>
            el('li', { text: `${p.entityName} — ${p.retentionDays || 0}` }),
          )),
        );
      }
    }
    archiveHost.appendChild(policiesCard);

    // Archived documents
    const docsCard = el('div', { className: 'card panel' }, [
      el('h3', { className: 'review-subheading', text: t('ui.settings.data.archivedDocsTitle') }),
    ]);
    if (docsRes.status === 'rejected') {
      docsCard.appendChild(renderBanner({ type: 'error', text: docsRes.reason?.message || String(docsRes.reason) }));
    } else {
      const docs = Array.isArray(docsRes.value?.items) ? docsRes.value.items : [];
      if (docs.length === 0) {
        docsCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.data.noArchivedDocs') }));
      } else {
        docsCard.appendChild(
          el('ul', { className: 'nav-list' }, docs.map((d) =>
            el('li', { className: 'attachment-row' }, [
              el('span', { text: `${d.entityName || ''} #${d.recordId || ''}` }),
              el('button', {
                type: 'button',
                className: 'btn btn-sm btn-xs',
                text: t('ui.settings.data.restoreBtn'),
                onClick: async () => {
                  try {
                    await api.post(`/api/system/archive/documents/${encodeURIComponent(d.archiveId)}/restore`, {});
                    notify?.('success', t('ui.settings.data.restoreDone'));
                    await loadArchiveAndJobs();
                  } catch (err) {
                    notify?.('error', err instanceof ApiError ? err.message : String(err));
                  }
                },
              }),
            ]),
          )),
        );
      }
    }
    archiveHost.appendChild(docsCard);

    // Recent jobs
    const jobsCard = el('div', { className: 'card panel' }, [
      el('h3', { className: 'review-subheading', text: t('ui.settings.data.jobsTitle') }),
    ]);
    if (jobsRes.status === 'rejected') {
      jobsCard.appendChild(renderBanner({ type: 'error', text: jobsRes.reason?.message || String(jobsRes.reason) }));
    } else {
      const items = Array.isArray(jobsRes.value?.items) ? jobsRes.value.items : [];
      if (items.length === 0) {
        jobsCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.data.noJobs') }));
      } else {
        jobsCard.appendChild(
          el('div', { className: 'table-scroll' }, [
            el('table', { className: 'data-table responsive-table' }, [
              el('thead', null, el('tr', null, [
                el('th', { text: t('ui.settings.data.colJobType') }),
                el('th', { text: t('ui.settings.data.colJobStatus') }),
                el('th', { text: t('ui.settings.data.colJobWhen') }),
              ])),
              el('tbody', null, items.map((j) =>
                el('tr', null, [
                  el('td', { 'data-label': t('ui.settings.data.colJobType'), text: j.entityName || j.type || '' }),
                  el('td', { 'data-label': t('ui.settings.data.colJobStatus'), text: j.status || '' }),
                  el('td', { 'data-label': t('ui.settings.data.colJobWhen'), text: formatUnixTime(j.createdAt) }),
                ]),
              )),
            ]),
          ]),
        );
      }
    }
    archiveHost.appendChild(jobsCard);
  }

  container.appendChild(
    el('section', { 'data-testid': 'settings-app-data-card' }, [
      actionBar([], [
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: loadAppData }),
      ]),
      sectionIntro(t('ui.settings.data.appDataTitle'), t('ui.settings.data.appDataDesc')),
      appDataHost,
    ]),
  );

  container.appendChild(
    el('section', { className: 'settings-subsection', 'data-testid': 'settings-archive-card' }, [
      el('div', { className: 'panel-head' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.data.archiveTitle') }),
          el('p', { className: 'section-desc', text: t('ui.settings.data.archiveDesc') }),
        ]),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: loadArchiveAndJobs }),
      ]),
      archiveHost,
    ]),
  );

  void loadAppData();
  void loadArchiveAndJobs();
  return () => { cancelled = true; };
}
