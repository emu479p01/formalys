/**
 * System Settings -> Instance (Identity v2 + P10 #3 + 1.3.0 D7 readable cards).
 * Displays instance identity, active sign-in methods, system info, memory,
 * storage, database health diagnostics, largest tables, and Master Admin ownership transfer
 * (POST /api/owner/transfer with strictly `{ email }` + fresh sign-in).
 */

import { el, clearNode, renderBanner, envBadgeClass } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';

function formatBytesPlain(bytes) {
  if (bytes === null || bytes === undefined || bytes === '') return '—';
  const n = Number(bytes);
  if (!Number.isFinite(n) || n < 0) return String(bytes ?? '—');
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1073741824) return `${(n / 1048576).toFixed(1)} MB`;
  return `${(n / 1073741824).toFixed(2)} GB`;
}

function formatDate(unixSeconds) {
  const n = Number(unixSeconds);
  if (!Number.isFinite(n) || n <= 0) return '—';
  return new Date(n * 1000).toLocaleString();
}

export function formatUptime(seconds) {
  const total = Math.max(0, Math.floor(Number(seconds) || 0));
  const days = Math.floor(total / 86400);
  const hours = Math.floor((total % 86400) / 3600);
  const mins = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  if (days > 0) return `${days}d ${hours}h ${mins}m`;
  if (hours > 0) return `${hours}h ${mins}m`;
  if (mins > 0) return `${mins}m ${secs}s`;
  return `${secs}s`;
}

function deploymentLabel(dep) {
  if (dep === 'compose') return t('ui.settings.instance.deploymentCompose');
  if (dep === 'home') return t('ui.settings.instance.deploymentHome');
  return t('ui.settings.instance.deploymentOther');
}

/** 'ok', 'partial' (some tables were not checked) or 'problem'. */
export function dbHealth(diag) {
  const data = diag?.data;
  if (!data) return 'problem';
  const quickOk = Array.isArray(data.quickCheck)
    && data.quickCheck.length > 0
    && data.quickCheck.every((row) => String(row).toLowerCase() === 'ok');
  const fkOk = Number(data.foreignKeyViolations ?? 0) === 0;
  if (!quickOk || !fkOk) return 'problem';
  return diag.notChecked?.length ? 'partial' : 'ok';
}

export function isDbHealthy(diag) {
  return dbHealth(diag) === 'ok';
}

const STORAGE_LABEL_KEYS = {
  dataDb: 'ui.settings.instance.storageDataDb',
  dataWal: 'ui.settings.instance.storageDataWal',
  backups: 'ui.settings.instance.storageBackups',
  liveFiles: 'ui.settings.instance.storageLiveFiles',
  archive: 'ui.settings.instance.storageArchive',
};

function kvRow(label, value, className = null) {
  return [
    el('dt', { text: label }),
    el('dd', className ? { className, text: String(value ?? '—') } : { text: String(value ?? '—') }),
  ];
}

export function mountInstanceSection(container, { state, onSignedOut, endingSession = (work) => work(), notify }) {
  let cancelled = false;
  const diagHost = el('div');
  const dbHost = el('div');
  const ctx = state.context ?? { instance: '—', env: '', origin: window.location.origin };
  const signIn = state.setup?.signIn || { password: true, access: false, oidc: false };
  const ownerEmail = state.user?.email || '';

  const enabledSignInSummary = () => {
    const methods = [t('ui.settings.signIn.passwordMethod')];
    if (signIn.access) methods.push(t('ui.settings.signIn.accessTitle'));
    if (signIn.oidc) methods.push(t('ui.settings.signIn.oidcTitle'));
    return methods.join(' · ');
  };

  function renderDbSection(dbRes) {
    clearNode(dbHost);

    if (dbRes.status === 'rejected') {
      const err = dbRes.reason;
      const isBusy = err instanceof ApiError && err.status === 409 && err.code === 'busy';
      const card = el('section', { className: 'card form-stack', 'data-testid': 'instance-db-health-card' }, [
        el('h2', { className: 'card-title', text: t('ui.settings.instance.dbHealthTitle') }),
        renderBanner({
          type: isBusy ? 'warning' : 'error',
          text: isBusy
            ? t('ui.settings.instance.dbBusy')
            : (err instanceof ApiError ? err.message : String(err)),
          actions: isBusy
            ? [
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  'data-testid': 'btn-diagnostics-retry',
                  text: t('ui.settings.instance.tryAgain'),
                  onClick: () => retryDiagnostics(),
                }),
              ]
            : [],
        }),
      ]);
      dbHost.appendChild(card);
      return;
    }

    const diag = dbRes.value;
    if (!diag) return;

    const d = diag.data || {};
    const health = dbHealth(diag);
    const notChecked = Array.isArray(diag.notChecked) ? diag.notChecked : [];
    const badge = {
      ok: ['badge badge-success', 'ui.settings.instance.healthOk'],
      partial: ['badge badge-warning', 'ui.settings.instance.healthPartial'],
      problem: ['badge badge-danger', 'ui.settings.instance.healthProblem'],
    }[health];
    const quickText = Array.isArray(d.quickCheck) && d.quickCheck.length
      ? d.quickCheck.join(', ')
      : '—';

    const healthCard = el('section', { className: 'card form-stack', 'data-testid': 'instance-db-health-card' }, [
      el('div', { className: 'row-actions' }, [
        el('h2', { className: 'card-title', text: t('ui.settings.instance.dbHealthTitle') }),
        el('span', {
          className: badge[0],
          'data-testid': 'instance-db-health-badge',
          text: t(badge[1]),
        }),
      ]),
      notChecked.length
        ? el('p', {
          'data-testid': 'instance-db-not-checked',
          text: t('ui.settings.instance.notChecked', { names: notChecked.join(', ') }),
        })
        : null,
      el('dl', { className: 'kv-list' }, [
        ...kvRow(t('ui.settings.instance.quickCheck'), quickText, 'mono'),
        ...kvRow(t('ui.settings.instance.fkViolations'), d.foreignKeyViolations ?? '—', 'mono'),
        ...kvRow(t('ui.settings.instance.journalMode'), d.journalMode ?? '—', 'mono'),
        d.busyTimeoutMs != null ? kvRow(t('ui.settings.instance.busyTimeout'), `${d.busyTimeoutMs} ms`, 'mono') : null,
        d.bytes != null ? kvRow(t('ui.settings.instance.dbSize'), formatBytesPlain(d.bytes), 'mono') : null,
        d.reclaimableBytes != null ? kvRow(t('ui.settings.instance.reclaimable'), formatBytesPlain(d.reclaimableBytes), 'mono') : null,
        d.walBytes != null ? kvRow(t('ui.settings.instance.walSize'), formatBytesPlain(d.walBytes), 'mono') : null,
        d.pageCount != null ? kvRow(t('ui.settings.instance.pages'), String(d.pageCount), 'mono') : null,
        d.pageSize != null ? kvRow(t('ui.settings.instance.pageSize'), formatBytesPlain(d.pageSize), 'mono') : null,
        d.freelistCount != null ? kvRow(t('ui.settings.instance.freelistPages'), String(d.freelistCount), 'mono') : null,
        diag.checkedAt != null ? kvRow(t('ui.settings.instance.checkedAt'), formatDate(diag.checkedAt)) : null,
        diag.durationMs != null ? kvRow(t('ui.settings.instance.checkDuration'), `${diag.durationMs} ms`, 'mono') : null,
      ].flat().filter(Boolean)),
    ]);
    dbHost.appendChild(healthCard);

    // Largest tables card
    const tables = Array.isArray(diag.tables) ? diag.tables : [];
    const tablesCard = el('section', { className: 'card form-stack', 'data-testid': 'instance-largest-tables-card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.instance.largestTablesTitle') }),
    ]);
    if (tables.length === 0) {
      tablesCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.instance.noTables') }));
    } else {
      tablesCard.appendChild(
        el('div', { className: 'table-scroll' }, [
          el('table', { className: 'data-table responsive-table', 'data-testid': 'instance-tables' }, [
            el('thead', null, el('tr', null, [
              el('th', { text: t('ui.settings.instance.tableName') }),
              el('th', { text: t('ui.settings.instance.tableRows') }),
              el('th', { text: t('ui.settings.instance.tableBytes') }),
            ])),
            el('tbody', null, tables.map((row) => el('tr', null, [
              el('td', { 'data-label': t('ui.settings.instance.tableName'), className: 'mono', text: row.name || '—' }),
              el('td', { 'data-label': t('ui.settings.instance.tableRows'), className: 'mono', text: row.rows != null ? String(row.rows) : '—' }),
              el('td', { 'data-label': t('ui.settings.instance.tableBytes'), className: 'mono', text: formatBytesPlain(row.bytes) }),
            ]))),
          ]),
        ]),
      );
    }
    dbHost.appendChild(tablesCard);
  }

  async function retryDiagnostics() {
    clearNode(dbHost);
    dbHost.appendChild(el('section', { className: 'card' }, [
      el('p', { className: 'muted-text', text: t('ui.common.loading') }),
    ]));
    try {
      const value = await api.get('/api/system/database/diagnostics');
      if (cancelled) return;
      renderDbSection({ status: 'fulfilled', value });
    } catch (reason) {
      if (cancelled) return;
      renderDbSection({ status: 'rejected', reason });
    }
  }

  async function load() {
    clearNode(diagHost);
    clearNode(dbHost);
    diagHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    const [infoRes, storageRes, dbRes] = await Promise.allSettled([
      api.get('/api/system/info'),
      api.get('/api/system/storage'),
      api.get('/api/system/database/diagnostics'),
    ]);
    if (cancelled) return;
    clearNode(diagHost);

    // Instance details card
    const info = infoRes.status === 'fulfilled' ? infoRes.value : null;
    const infoCard = el('section', { className: 'card', 'data-testid': 'instance-details-card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.instance.detailsTitle') }),
      el('dl', { className: 'kv-list' }, [
        ...kvRow(t('ui.header.instance'), ctx.instance || '—'),
        el('dt', { text: t('ui.header.environment') }),
        el('dd', null, el('span', { className: envBadgeClass(ctx.env), text: ctx.env || t('ui.common.unknown') })),
        ...kvRow(t('ui.header.origin'), ctx.origin || window.location.origin, 'mono'),
        ...kvRow(t('ui.settings.instance.authMode'), enabledSignInSummary()),
        info?.version ? kvRow(t('ui.settings.instance.version'), info.version, 'mono') : null,
        info?.backupSchemaVersion !== undefined ? kvRow(t('ui.settings.instance.schema'), info.backupSchemaVersion, 'mono') : null,
      ].flat().filter(Boolean)),
    ]);
    if (infoRes.status === 'rejected') {
      const err = infoRes.reason;
      infoCard.appendChild(
        renderBanner({ type: 'error', text: `/api/system/info — ${err instanceof ApiError ? err.message : String(err)}` }),
      );
    }
    diagHost.appendChild(infoCard);

    // System card (from D7 /api/system/info)
    if (info) {
      const platform = [info.os, info.arch].filter(Boolean).join(' / ') || '—';
      diagHost.appendChild(
        el('section', { className: 'card', 'data-testid': 'instance-system-card' }, [
          el('h2', { className: 'card-title', text: t('ui.settings.instance.systemTitle') }),
          el('dl', { className: 'kv-list' }, [
            info.deployment ? kvRow(t('ui.settings.instance.deployment'), deploymentLabel(info.deployment)) : null,
            (info.os || info.arch) ? kvRow(t('ui.settings.instance.osArch'), platform, 'mono') : null,
            info.cpus != null ? kvRow(t('ui.settings.instance.cpus'), info.cpus, 'mono') : null,
            info.sqliteVersion ? kvRow(t('ui.settings.instance.sqliteVersion'), info.sqliteVersion, 'mono') : null,
            info.timezone ? kvRow(t('ui.settings.instance.timezone'), info.timezone, 'mono') : null,
            info.startedAt != null ? kvRow(t('ui.settings.instance.startedAt'), formatDate(info.startedAt)) : null,
            info.uptimeSeconds != null ? kvRow(t('ui.settings.instance.uptime'), formatUptime(info.uptimeSeconds), 'mono') : null,
          ].flat().filter(Boolean)),
        ]),
      );

      // Memory card
      const mem = info.memory;
      const memCard = el('section', { className: 'card', 'data-testid': 'instance-memory-card' }, [
        el('h2', { className: 'card-title', text: t('ui.settings.instance.memoryTitle') }),
      ]);
      // In a container these figures are not the container's own limit.
      if (info.deployment === 'compose') {
        memCard.appendChild(el('p', {
          className: 'muted-text',
          'data-testid': 'instance-memory-host',
          text: t('ui.settings.instance.memoryOfHost'),
        }));
      }
      if (mem && mem.total != null && mem.available != null) {
        const used = Math.max(0, Number(mem.total) - Number(mem.available));
        const pct = Number(mem.total) > 0 ? Math.round((used / Number(mem.total)) * 100) : 0;
        memCard.appendChild(
          el('dl', { className: 'kv-list' }, [
            ...kvRow(t('ui.settings.instance.memoryTotal'), formatBytesPlain(mem.total), 'mono'),
            ...kvRow(t('ui.settings.instance.memoryAvailable'), formatBytesPlain(mem.available), 'mono'),
            ...kvRow(t('ui.settings.instance.memoryUsed'), `${formatBytesPlain(used)} (${pct}%)`, 'mono'),
          ]),
        );
      } else {
        memCard.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.instance.memoryUnavailable') }));
      }
      diagHost.appendChild(memCard);
    }

    // Storage card
    const storageCard = el('section', { className: 'card', 'data-testid': 'instance-storage-card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.instance.diagnosticsTitle') }),
    ]);
    if (storageRes.status === 'rejected') {
      const err = storageRes.reason;
      storageCard.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
    } else if (storageRes.value?.usage) {
      const dl = el('dl', { className: 'kv-list' });
      for (const [k, v] of Object.entries(storageRes.value.usage)) {
        const label = STORAGE_LABEL_KEYS[k] ? t(STORAGE_LABEL_KEYS[k]) : k;
        dl.appendChild(el('dt', { text: label }));
        dl.appendChild(el('dd', { className: 'mono', text: formatBytesPlain(v) }));
      }
      const dataSpace = storageRes.value?.filesystem?.data;
      if (dataSpace && dataSpace.free != null) {
        dl.appendChild(el('dt', { text: t('ui.settings.instance.storageFreeSpace') }));
        dl.appendChild(el('dd', { className: 'mono', text: formatBytesPlain(dataSpace.free) }));
      }
      storageCard.appendChild(dl);
    }
    diagHost.appendChild(storageCard);

    // Database health + largest tables
    renderDbSection(dbRes);
    diagHost.appendChild(dbHost);

    // Owner transfer card (Master Admin only)
    if (state.user?.isMasterAdmin) {
      const errBox = el('div');
      const targetEmailInput = el('input', {
        id: 'transfer-email',
        type: 'email',
        className: 'input',
        required: true,
        'data-testid': 'transfer-email',
      });
      const confirmInput = el('input', {
        id: 'transfer-confirm',
        type: 'text',
        className: 'input mono',
        placeholder: t('ui.settings.instance.transferKeyword'),
        required: true,
        'data-testid': 'transfer-confirm',
      });
      const transferBtn = el('button', {
        type: 'submit',
        className: 'btn btn-danger',
        disabled: true,
        'data-testid': 'transfer-submit',
        text: t('ui.settings.instance.transferBtn'),
      });

      const syncEnabled = () => {
        transferBtn.disabled = confirmInput.value.trim() !== 'TRANSFER' || !targetEmailInput.value.trim();
      };
      confirmInput.addEventListener('input', syncEnabled);
      targetEmailInput.addEventListener('input', syncEnabled);

      const transferForm = el('form', {
        className: 'form-stack',
        novalidate: true,
        onSubmit: async (event) => {
          event.preventDefault();
          clearNode(errBox);
          transferBtn.disabled = true;
          try {
            const email = targetEmailInput.value.trim();
            // Matches P1 TransferBody { email } with deny_unknown_fields + fresh_sign_in (P10 #3)
            // Not around the sign-in prompt: an expiry while it waits must still clear the page.
            await runWithReauth(ownerEmail, () => endingSession(async () => {
              await api.post('/api/owner/transfer', { email });
              notify('success', t('ui.settings.instance.transferDone'));
              await onSignedOut();
            }));
          } catch (err) {
            errBox.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
            syncEnabled();
          }
        },
      }, [
        errBox,
        el('div', { className: 'field' }, [
          el('label', { for: 'transfer-email', text: t('ui.settings.instance.targetEmail') }),
          targetEmailInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'transfer-confirm', text: t('ui.settings.instance.transferConfirmInput') }),
          confirmInput,
        ]),
        el('div', { className: 'row-actions' }, [transferBtn]),
      ]);

      diagHost.appendChild(
        el('section', { className: 'card', 'data-testid': 'owner-transfer-card' }, [
          el('h2', { className: 'card-title', text: t('ui.settings.instance.transferTitle') }),
          el('p', { className: 'card-desc', text: t('ui.settings.instance.transferDesc') }),
          transferForm,
        ]),
      );
    }
  }

  container.appendChild(
    el('section', { className: 'card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.instance.title') }),
          el('p', { className: 'card-desc', text: t('ui.settings.instance.desc') }),
        ]),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
      ]),
    ]),
  );
  container.appendChild(diagHost);

  void load();
  return () => { cancelled = true; };
}
