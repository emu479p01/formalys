/**
 * System Settings -> Backups (1.3.0, Master Admin only).
 * Uses the D4 backup routes (/api/system/backups/*) and D6 restore route
 * (POST /api/system/backups/{name}/restore, followed via GET /api/updates?id=ID).
 */

import { el, clearNode, renderBanner, confirmDialog, openModal, announce } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';
import {
  UPDATE_POLL, followUpdateJob, imageCommands, isActiveJob, isPassingFailure, randomUpdateId,
} from './updates.js';

const BACKUP_POLL_MS = 1500;
const BACKUP_PHASES = ['queued', 'database', 'files', 'verifying', 'done'];
const RESTORE_PHASES = [
  'queued', 'verifying', 'preparing', 'stopping',
  'safety_backup', 'snapshot', 'trial', 'restoring', 'done',
];
const KNOWN_ERROR_CODES = [
  'no_space', 'storage', 'incomplete', 'corrupt', 'wrong_instance',
  'key_mismatch', 'busy', 'ticket_invalid', 'confirm_mismatch',
  'backup_invalid', 'archive_conflict', 'trial_failed', 'interrupted',
  'forbidden', 'unsupported_protocol', 'timeout', 'recovery_failed', 'owner_setup_pending',
];
const WARNING_CODES = [
  'owner_differs', 'archives_missing', 'fonts_missing', 'field_key_mismatch',
  'sessions_end', 'sso_off', 'password_from_backup', 'owner_setup_pending',
];
const BLOCKING_WARNINGS = ['field_key_mismatch', 'owner_setup_pending'];
// From these phases on, a lost session is the normal end of a restore.
const DATABASE_SWAPPED_PHASES = ['trial', 'done'];
const COUNT_KEYS = ['accounts', 'apps', 'records', 'attachments', 'archived'];

export function formatBytes(bytes) {
  if (bytes === null || bytes === undefined || bytes === '') return '—';
  const n = Number(bytes);
  if (!Number.isFinite(n) || n < 0) return '—';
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

export function backupPhaseKey(job) {
  const phase = BACKUP_PHASES.includes(job?.phase) ? job.phase : 'unknown';
  return `ui.settings.backups.phase.${phase}`;
}

export function restorePhaseKey(job) {
  const phase = RESTORE_PHASES.includes(job?.phase) ? job.phase : 'unknown';
  return `ui.settings.backups.restorePhase.${phase}`;
}

export function backupErrorKey(code) {
  return KNOWN_ERROR_CODES.includes(code)
    ? `ui.settings.backups.err.${code}`
    : 'ui.settings.backups.err.unknown';
}

export function warningKey(code) {
  return WARNING_CODES.includes(code)
    ? `ui.settings.backups.warning.${code}`
    : null;
}

export function isRestoreBlocked(preview) {
  return Array.isArray(preview?.warnings)
    && preview.warnings.some((code) => BLOCKING_WARNINGS.includes(code));
}

/**
 * What the page can say when following a restore is over.
 * `result` is what followUpdateJob resolved to, or `error` what it threw; `phase` is the
 * last phase the runner reported and `lost` whether the last request got no answer.
 * A server that went away and came back without this session runs the restored database:
 * going back keeps the old database, and with it the session.
 */
export function restoreOutcome({ result, error, phase, lost, job }) {
  const swapped = DATABASE_SWAPPED_PHASES.includes(phase);
  if (error) {
    if (error.status === 401) return { kind: swapped || lost ? 'session_ended' : 'unknown' };
    return { kind: 'unknown' };
  }
  if (result === 'timeout') {
    if (!lost) return { kind: 'timeout' };
    return { kind: swapped ? 'session_ended' : 'unknown' };
  }
  if (job && !isActiveJob(job)) return { kind: 'ended', job };
  return { kind: 'unknown' };
}

function messageBanner(type, text, code = '') {
  const body = el('div', { className: 'banner-body' }, [el('span', { text })]);
  if (code) body.append(' ', el('small', { className: 'mono muted-text', text: code }));
  return el('div', {
    className: `banner banner-${type}`,
    role: type === 'error' ? 'alert' : 'status',
  }, [body]);
}

function renderRestoreUnavailable(reason, version) {
  const box = el('div', {
    className: 'card form-stack',
    'data-testid': 'backups-restore-unavailable',
  }, [
    renderBanner({ type: 'info', text: t('ui.settings.backups.restoreUnavailableTitle') }),
    el('p', { text: t(`ui.settings.backups.reason.${reason}`) || t('ui.settings.backups.reason.runner_missing') }),
  ]);

  if (reason === 'not_granted') {
    box.appendChild(el('p', { text: t('ui.settings.updates.grantHomeLabel') }));
    box.appendChild(el('pre', { className: 'mono updates-command', text: t('ui.settings.updates.grantHomeCommand') }));
    box.appendChild(el('p', { text: t('ui.settings.updates.grantComposeLabel') }));
    box.appendChild(el('pre', { className: 'mono updates-command', text: t('ui.settings.updates.grantComposeCommand') }));
  } else if (reason === 'runner_old') {
    if (version) {
      const [setting, commands] = imageCommands(version);
      box.appendChild(el('p', { text: t('ui.settings.backups.runnerOldComposeSetting') }));
      box.appendChild(el('pre', { className: 'mono updates-command', text: setting }));
      box.appendChild(el('p', { text: t('ui.settings.backups.runnerOldComposeRun') }));
      box.appendChild(el('pre', { className: 'mono updates-command', text: commands }));
    }
    box.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.backups.runnerOldHome') }));
  } else {
    box.appendChild(el('p', { text: t('ui.settings.backups.keysExportHomeLabel') }));
    box.appendChild(el('pre', { className: 'mono updates-command', text: t('ui.settings.backups.restoreHomeCmd') }));
    box.appendChild(el('p', { text: t('ui.settings.backups.keysExportComposeLabel') }));
    box.appendChild(el('pre', { className: 'mono updates-command', text: t('ui.settings.backups.restoreComposeCmd') }));
  }

  box.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.backups.restoreUnavailableNote') }));
  return box;
}

function triggerDownload(url) {
  const link = el('a', { href: url, rel: 'noopener' });
  link.hidden = true;
  document.body.appendChild(link);
  link.click();
  link.remove();
}

export function mountBackupsSection(container, { state, onSignedOut, endingSession = (work) => work(), notify }) {
  const isMasterAdmin = Boolean(state.user?.isMasterAdmin);
  if (!isMasterAdmin) {
    container.appendChild(
      el('section', { className: 'card', 'data-testid': 'backups-owner-only' }, [
        renderBanner({ type: 'info', text: t('ui.settings.backups.ownerOnlyDesc') }),
      ]),
    );
    return () => {};
  }

  let cancelled = false;
  let pollTimer = null;
  let data = null;
  let serverVersion = '';
  const ownerEmail = state.user?.email || '';
  const instanceName = state.context?.instance || '';

  const restoreState = {
    token: 0,
    following: false,
    restarting: false,
    job: null,
    outcome: null, // see restoreOutcome()
    last: null, // the runner's receipt of an earlier restore
  };

  let lastBackupJobId = null;

  const errorHost = el('div');
  const statusHost = el('div', { 'aria-live': 'polite', 'data-testid': 'backups-status' });
  const unavailableHost = el('div');
  const storageHost = el('p', { className: 'muted-text', 'data-testid': 'backups-storage' });
  const listHost = el('div');
  const createBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary btn-sm',
    'data-testid': 'btn-backups-create',
    text: t('ui.settings.backups.createBtn'),
    onClick: () => startCreate(),
  });
  const refreshBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'btn-backups-refresh',
    text: t('ui.common.refresh'),
    onClick: () => load(),
  });

  function clearPoll() {
    if (pollTimer !== null) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  }

  function setErr(err) {
    clearNode(errorHost);
    if (!err) return;
    const text = err instanceof ApiError
      ? (KNOWN_ERROR_CODES.includes(err.code) ? t(backupErrorKey(err.code)) : err.message)
      : String(err);
    const code = err instanceof ApiError ? err.code : '';
    errorHost.appendChild(messageBanner('error', text, code));
  }

  function isBackupRunning() {
    return data?.job?.state === 'running';
  }

  function isBusy() {
    return isBackupRunning() || restoreState.following;
  }

  function goToSignIn() {
    void endingSession(() => onSignedOut());
  }

  function signInButton() {
    return el('button', {
      type: 'button',
      className: 'btn btn-primary btn-sm',
      'data-testid': 'btn-backups-signin',
      text: t('ui.settings.backups.goToSignIn'),
      onClick: goToSignIn,
    });
  }

  function renderStatus() {
    clearNode(statusHost);
    let announcement = '';

    if (restoreState.following) {
      const phaseText = t(restorePhaseKey(restoreState.job));
      statusHost.appendChild(messageBanner('info', phaseText));
      announcement = phaseText;
      if (restoreState.restarting) {
        statusHost.appendChild(messageBanner('info', t('ui.settings.backups.restoreRestarting')));
      }
      announce(announcement);
      return;
    }

    if (restoreState.outcome) {
      const { kind, job } = restoreState.outcome;
      if (kind === 'session_ended' || kind === 'unknown') {
        const known = kind === 'session_ended';
        const text = t(known
          ? 'ui.settings.backups.restoreSessionEnded'
          : 'ui.settings.backups.restoreUnknown');
        statusHost.appendChild(el('div', {
          className: `banner banner-${known ? 'success' : 'warning'}`,
          role: 'status',
          'data-testid': known ? 'backups-restore-ended' : 'backups-restore-unknown',
        }, [
          el('div', { className: 'banner-body', text }),
          el('div', { className: 'banner-actions' }, [signInButton()]),
        ]));
        announce(text);
        return;
      }
      if (kind === 'timeout') {
        const text = t('ui.settings.backups.restoreStillRunning');
        statusHost.appendChild(messageBanner('info', text));
        announce(text);
        return;
      }
      if (job?.state === 'succeeded') {
        const text = t('ui.settings.backups.restoreSucceeded');
        const body = el('div', { className: 'banner-body' }, [
          el('span', { text }),
          job.safety_backup
            ? el('div', { className: 'mono muted-text', text: t('ui.settings.backups.restoreSafetyBackup', { name: job.safety_backup }) })
            : null,
        ]);
        statusHost.appendChild(el('div', {
          className: 'banner banner-success',
          role: 'status',
          'data-testid': 'backups-restore-ended',
        }, [
          body,
          el('div', { className: 'banner-actions' }, [signInButton()]),
        ]));
        announce(text);
        return;
      }
      if (job?.state === 'restored') {
        const text = t('ui.settings.backups.restoreRestored');
        const body = el('div', { className: 'banner-body' }, [
          el('span', { text }),
          job.error
            ? el('div', { className: 'muted-text', text: `${t(backupErrorKey(job.error))} (${job.error})` })
            : null,
        ]);
        statusHost.appendChild(el('div', {
          className: 'banner banner-warning',
          role: 'status',
          'data-testid': 'backups-restore-ended',
        }, [body]));
        announce(text);
        return;
      }
      if (job?.state === 'failed') {
        const text = job.error ? t(backupErrorKey(job.error)) : t('ui.settings.backups.restoreFailed');
        statusHost.appendChild(messageBanner('error', text, job.error || ''));
        announce(text);
        return;
      }
    }

    renderLastRestore();

    const job = data?.job;
    if (!job) return;
    if (job.state === 'running') {
      const phaseText = t(backupPhaseKey(job));
      statusHost.appendChild(messageBanner('info', phaseText));
      announce(phaseText);
    } else if (job.state === 'succeeded') {
      const text = job.op === 'verify'
        ? t('ui.settings.backups.jobSucceededVerify', { name: job.name })
        : t('ui.settings.backups.jobSucceededCreate', { name: job.name });
      statusHost.appendChild(messageBanner('success', text));
      if (lastBackupJobId !== job.id) {
        lastBackupJobId = job.id;
        announce(text);
      }
    } else if (job.state === 'failed') {
      const text = job.error ? t(backupErrorKey(job.error)) : t('ui.settings.backups.jobFailed');
      statusHost.appendChild(messageBanner('error', text, job.error || ''));
      if (lastBackupJobId !== job.id) {
        lastBackupJobId = job.id;
        announce(text);
      }
    }
  }

  function renderLastRestore() {
    const job = restoreState.last;
    if (!job || restoreState.outcome) return;
    const states = { succeeded: 'success', restored: 'warning', failed: 'error' };
    if (!states[job.state]) return;
    const at = new Date(job.at || '');
    const lines = [
      el('div', {
        text: t(`ui.settings.backups.lastRestore.${job.state}`, {
          name: job.name || '—',
          date: Number.isNaN(at.getTime()) ? '—' : at.toLocaleString(),
        }),
      }),
    ];
    if (job.state === 'restored') {
      lines.push(el('div', { text: t('ui.settings.backups.restoreRestored') }));
    }
    if (job.error) {
      lines.push(el('div', { className: 'muted-text', text: `${t(backupErrorKey(job.error))} (${job.error})` }));
    }
    if (job.safety_backup) {
      lines.push(el('div', { className: 'mono muted-text', text: t('ui.settings.backups.restoreSafetyBackup', { name: job.safety_backup }) }));
    }
    statusHost.appendChild(el('div', {
      className: `banner banner-${states[job.state]}`,
      role: 'status',
      'data-testid': 'backups-last-restore',
    }, [el('div', { className: 'banner-body' }, lines)]));
  }

  function renderUnavailable() {
    clearNode(unavailableHost);
    if (data?.restore && !data.restore.available) {
      unavailableHost.appendChild(renderRestoreUnavailable(data.restore.reason, serverVersion));
    }
  }

  function renderList() {
    clearNode(listHost);
    const busy = isBusy();
    createBtn.disabled = busy;
    refreshBtn.disabled = restoreState.following;

    if (!data) return;

    const fs = data.filesystem || {};
    if (fs.total != null && fs.free != null) {
      storageHost.textContent = t('ui.settings.backups.storageSummary', {
        free: formatBytes(fs.free),
        total: formatBytes(fs.total),
        estimate: formatBytes(data.estimateBytes ?? 0),
      });
    } else {
      storageHost.textContent = '';
    }

    const backups = Array.isArray(data.backups) ? data.backups : [];
    if (backups.length === 0) {
      listHost.appendChild(el('p', { className: 'muted-text', 'data-testid': 'backups-empty', text: t('ui.settings.backups.empty') }));
      return;
    }

    const restoreAvailable = data.restore?.available === true;

    const rows = backups.map((item) => {
      const name = item.name || '—';
      if (item.readable === false) {
        return el('tr', { 'data-testid': `backup-row-${name}` }, [
          el('td', { 'data-label': t('ui.settings.backups.colName') }, [
            el('div', { className: 'mono', text: name }),
          ]),
          el('td', { 'data-label': t('ui.settings.backups.colDate'), text: formatDate(item.createdAt) }),
          el('td', { 'data-label': t('ui.settings.backups.colSize'), text: '—' }),
          el('td', { 'data-label': t('ui.settings.backups.colState') }, [
            el('div', { className: 'tag-list' }, [
              el('span', { className: 'badge badge-danger', text: t('ui.settings.backups.stateUnreadable') }),
            ]),
          ]),
          el('td', { 'data-label': t('ui.settings.backups.colActions') }, [
            el('div', { className: 'row-actions' }, [
              el('button', {
                type: 'button',
                className: 'btn btn-danger btn-sm',
                disabled: busy,
                'data-testid': `btn-backup-delete-${name}`,
                text: t('ui.settings.backups.deleteBtn'),
                onClick: () => handleDelete(name),
              }),
            ]),
          ]),
        ]);
      }

      const badges = [];
      if (item.lastVerified?.ok === true) {
        badges.push(el('span', { className: 'badge badge-success', text: t('ui.settings.backups.stateVerified') }));
      } else if (item.lastVerified?.ok === false) {
        badges.push(el('span', { className: 'badge badge-danger', text: t('ui.settings.backups.stateVerifyFailed') }));
      } else {
        badges.push(el('span', { className: 'badge badge-neutral', text: t('ui.settings.backups.stateNotVerified') }));
      }
      if (item.sameInstance === false) {
        badges.push(el('span', { className: 'badge badge-warning', text: t('ui.settings.backups.stateOtherInstance') }));
      }
      if (item.keyMatches === false) {
        badges.push(el('span', { className: 'badge badge-warning', text: t('ui.settings.backups.stateKeyMismatch') }));
      }
      if (item.fieldKeyMatches === false) {
        badges.push(el('span', { className: 'badge badge-danger', text: t('ui.settings.backups.stateFieldKeyMismatch') }));
      }

      const canRestoreThis = restoreAvailable && item.sameInstance !== false && item.keyMatches !== false;

      return el('tr', { 'data-testid': `backup-row-${name}` }, [
        el('td', { 'data-label': t('ui.settings.backups.colName') }, [
          el('div', { className: 'mono', text: name }),
          item.format != null
            ? el('small', { className: 'muted-text', text: t('ui.settings.backups.formatLabel', { format: item.format }) })
            : null,
        ]),
        el('td', { 'data-label': t('ui.settings.backups.colDate'), text: formatDate(item.createdAt) }),
        el('td', { 'data-label': t('ui.settings.backups.colSize'), text: formatBytes(item.bytes) }),
        el('td', { 'data-label': t('ui.settings.backups.colState') }, [
          el('div', { className: 'tag-list' }, badges),
          item.lastVerified?.at
            ? el('div', null, el('small', { className: 'muted-text', text: t('ui.settings.backups.lastVerifiedAt', { date: formatDate(item.lastVerified.at) }) }))
            : null,
        ]),
        el('td', { 'data-label': t('ui.settings.backups.colActions') }, [
          el('div', { className: 'row-actions' }, [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              disabled: busy,
              'data-testid': `btn-backup-verify-${name}`,
              text: t('ui.settings.backups.verifyBtn'),
              onClick: () => startVerify(name),
            }),
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              disabled: busy,
              'data-testid': `btn-backup-download-${name}`,
              text: t('ui.settings.backups.downloadBtn'),
              onClick: () => handleDownload(name),
            }),
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              disabled: busy || !canRestoreThis,
              'data-testid': `btn-backup-restore-${name}`,
              text: t('ui.settings.backups.restoreBtn'),
              onClick: () => openRestoreDialog(name),
            }),
            el('button', {
              type: 'button',
              className: 'btn btn-danger btn-sm',
              disabled: busy,
              'data-testid': `btn-backup-delete-${name}`,
              text: t('ui.settings.backups.deleteBtn'),
              onClick: () => handleDelete(name),
            }),
          ]),
        ]),
      ]);
    });

    listHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table', 'data-testid': 'backups-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.settings.backups.colName') }),
            el('th', { text: t('ui.settings.backups.colDate') }),
            el('th', { text: t('ui.settings.backups.colSize') }),
            el('th', { text: t('ui.settings.backups.colState') }),
            el('th', { text: t('ui.settings.backups.colActions') }),
          ])),
          el('tbody', null, rows),
        ]),
      ]),
    );
  }

  function render() {
    renderUnavailable();
    renderStatus();
    renderList();
  }

  function schedulePoll() {
    clearPoll();
    if (cancelled || !isBackupRunning()) return;
    pollTimer = setTimeout(async () => {
      if (cancelled) return;
      try {
        const next = await api.get('/api/system/backups');
        if (cancelled) return;
        data = next;
        render();
        if (isBackupRunning()) schedulePoll();
      } catch (err) {
        if (cancelled) return;
        setErr(err);
      }
    }, BACKUP_POLL_MS);
  }

  async function startCreate() {
    setErr(null);
    createBtn.disabled = true;
    try {
      const res = await api.post('/api/system/backups', {});
      if (cancelled) return;
      if (data) data = { ...data, job: res?.job ?? null };
      render();
      schedulePoll();
    } catch (err) {
      if (cancelled) return;
      setErr(err);
      render();
    }
  }

  async function startVerify(name) {
    setErr(null);
    try {
      const res = await api.post(`/api/system/backups/${encodeURIComponent(name)}/verify`, {});
      if (cancelled) return;
      if (data) data = { ...data, job: res?.job ?? null };
      render();
      schedulePoll();
    } catch (err) {
      if (cancelled) return;
      setErr(err);
      render();
    }
  }

  async function handleDownload(name) {
    setErr(null);
    try {
      const res = await runWithReauth(ownerEmail, () => (
        api.post(`/api/system/backups/${encodeURIComponent(name)}/download-ticket`, {})
      ));
      if (cancelled) return;
      if (res?.url) {
        triggerDownload(res.url);
        notify('info', t('ui.settings.backups.downloadStarted'));
      }
    } catch (err) {
      if (cancelled) return;
      setErr(err);
    }
  }

  async function handleDelete(name) {
    setErr(null);
    const ok = await confirmDialog({
      title: t('ui.settings.backups.deleteConfirmTitle'),
      message: t('ui.settings.backups.deleteConfirmMsg', { name }),
      confirmLabel: t('ui.settings.backups.deleteBtn'),
      cancelLabel: t('ui.common.cancel'),
      danger: true,
    });
    if (!ok || cancelled) return;
    try {
      await runWithReauth(ownerEmail, () => (
        api.delete(`/api/system/backups/${encodeURIComponent(name)}`)
      ));
      if (cancelled) return;
      notify('success', t('ui.settings.backups.deleted'));
      await load();
    } catch (err) {
      if (cancelled) return;
      setErr(err);
    }
  }

  function followRestore(id, sendError = null) {
    const token = ++restoreState.token;
    const stopped = () => cancelled || token !== restoreState.token;
    clearPoll();
    Object.assign(restoreState, {
      following: true,
      restarting: false,
      job: { id, op: 'restore', state: 'queued', phase: 'queued' },
      outcome: null,
      last: null,
    });
    render();
    let phase = null;
    let lost = false;
    const finish = (end) => {
      if (stopped()) return;
      restoreState.following = false;
      restoreState.restarting = false;
      // The runner never heard of the request: the server did not accept it.
      if (sendError && !phase && end.error?.status === 404) {
        render();
        setErr(sendError);
        return;
      }
      restoreState.outcome = restoreOutcome({ ...end, phase, lost, job: restoreState.job });
      render();
    };
    followUpdateJob({
      id,
      get: (url) => api.get(url, { notifyUnauthorized: false }),
      // A small instance is back within two seconds: look often enough to see it go.
      wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms === UPDATE_POLL.fastMs ? 500 : ms)),
      isStopped: stopped,
      onRestarting: () => {
        lost = true;
        if (restoreState.restarting) return;
        restoreState.restarting = true;
        renderStatus();
      },
      onStatus: (status) => {
        lost = false;
        if (status?.job?.op === 'restore') {
          restoreState.job = status.job;
          phase = status.job.phase;
        }
        restoreState.restarting = false;
        renderStatus();
      },
    }).then((result) => finish({ result }), (error) => finish({ error }));
  }

  function openRestoreDialog(name) {
    setErr(null);
    const bodyHost = el('div', { className: 'form-stack', 'data-testid': 'restore-dialog-body' }, [
      el('p', { className: 'muted-text', text: t('ui.settings.backups.restoreLoading') }),
    ]);
    const dialogErrHost = el('div');

    const confirmBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger',
      disabled: true,
      'data-testid': 'btn-restore-confirm',
      text: t('ui.settings.backups.restoreConfirmBtn'),
    });

    let closeModal = () => {};
    let dialogClosed = false;

    closeModal = openModal({
      title: t('ui.settings.backups.restoreTitle'),
      closeLabel: t('ui.common.close'),
      body: el('div', { className: 'form-stack' }, [dialogErrHost, bodyHost]),
      onClose: () => { dialogClosed = true; },
      footer: [
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.common.cancel'),
          onClick: () => closeModal('cancel'),
        }),
        confirmBtn,
      ],
    });

    api.get(`/api/system/backups/${encodeURIComponent(name)}/preview`).then((preview) => {
      if (dialogClosed || cancelled) return;
      clearNode(bodyHost);

      const blocked = isRestoreBlocked(preview);
      confirmBtn.disabled = true;
      const counts = preview?.counts || {};
      const current = preview?.current || {};
      const warnings = Array.isArray(preview?.warnings) ? preview.warnings : [];

      bodyHost.appendChild(el('p', {
        className: 'card-desc',
        text: t('ui.settings.backups.restoreSummary', {
          name: preview?.name || name,
          date: formatDate(preview?.createdAt),
        }),
      }));

      // Key effects always stated clearly
      bodyHost.appendChild(el('div', { className: 'form-stack-tight' }, [
        el('h3', { className: 'card-title', text: t('ui.settings.backups.restoreKeyEffectsTitle') }),
        el('ul', null, [
          el('li', { text: t('ui.settings.backups.effectReplaced') }),
          el('li', { text: t('ui.settings.backups.effectSafetyBackup') }),
          el('li', { text: t('ui.settings.backups.effectSessionsEnd') }),
          el('li', { text: t('ui.settings.backups.effectSsoOff') }),
          el('li', { text: t('ui.settings.backups.effectPassword') }),
        ]),
      ]));

      // Warnings from the server in plain words. The list above already states these three.
      const stated = ['sessions_end', 'sso_off', 'password_from_backup'];
      for (const code of warnings.filter((item) => !stated.includes(item))) {
        const key = warningKey(code);
        if (!key) continue;
        const type = BLOCKING_WARNINGS.includes(code) ? 'error' : 'warning';
        bodyHost.appendChild(el('div', {
          className: `banner banner-${type}`,
          role: type === 'error' ? 'alert' : 'status',
          'data-testid': `restore-warning-${code}`,
        }, [el('div', { className: 'banner-body', text: t(key) })]));
      }

      // Counts beside current counts
      const countRows = COUNT_KEYS.map((key) => el('tr', null, [
        el('td', { 'data-label': t('ui.settings.backups.restoreColItem'), text: t(`ui.settings.backups.count.${key}`) }),
        el('td', { 'data-label': t('ui.settings.backups.restoreColBackup'), className: 'mono', text: String(counts[key] ?? '—') }),
        el('td', { 'data-label': t('ui.settings.backups.restoreColCurrent'), className: 'mono', text: String(current[key] ?? '—') }),
      ]));
      bodyHost.appendChild(el('div', { className: 'form-stack-tight' }, [
        el('h3', { className: 'card-title', text: t('ui.settings.backups.restoreCountsTitle') }),
        el('div', { className: 'table-scroll' }, [
          el('table', { className: 'data-table responsive-table', 'data-testid': 'restore-counts-table' }, [
            el('thead', null, el('tr', null, [
              el('th', { text: t('ui.settings.backups.restoreColItem') }),
              el('th', { text: t('ui.settings.backups.restoreColBackup') }),
              el('th', { text: t('ui.settings.backups.restoreColCurrent') }),
            ])),
            el('tbody', null, countRows),
          ]),
        ]),
      ]));

      if (blocked) {
        confirmBtn.disabled = true;
        return;
      }

      const confirmInput = el('input', {
        id: 'restore-confirm-instance',
        type: 'text',
        className: 'input mono',
        placeholder: t('ui.settings.backups.confirmPlaceholder'),
        autocomplete: 'off',
        'data-testid': 'restore-confirm-input',
      });

      const syncEnabled = () => {
        confirmBtn.disabled = !instanceName || confirmInput.value.trim() !== instanceName;
      };
      confirmInput.addEventListener('input', syncEnabled);

      confirmBtn.addEventListener('click', async () => {
        clearNode(dialogErrHost);
        const typed = confirmInput.value.trim();
        if (!instanceName || typed !== instanceName) return;
        confirmBtn.disabled = true;
        const id = randomUpdateId();
        let sendError = null;
        try {
          await runWithReauth(ownerEmail, () => (
            api.post(
              `/api/system/backups/${encodeURIComponent(name)}/restore`,
              { confirm: typed },
              { headers: { 'X-Formalys-Update-Id': id } },
            )
          ));
        } catch (err) {
          if (!(err instanceof ApiError) || !isPassingFailure(err)) {
            const text = err instanceof ApiError && !KNOWN_ERROR_CODES.includes(err.code)
              ? err.message
              : t(backupErrorKey(err?.code));
            dialogErrHost.appendChild(messageBanner('error', text, err?.code || ''));
            syncEnabled();
            return;
          }
          // No answer does not say that the server did not accept: ask for the job.
          sendError = err;
        }
        closeModal('restore-started');
        followRestore(id, sendError);
      });

      bodyHost.appendChild(el('div', { className: 'field' }, [
        el('label', { for: 'restore-confirm-instance', text: t('ui.settings.backups.confirmLabel', { instance: instanceName || '—' }) }),
        confirmInput,
      ]));
      // The field is below the warnings: focusing it would scroll past them.
    }, (err) => {
      if (dialogClosed || cancelled) return;
      clearNode(bodyHost);
      const text = err instanceof ApiError
        ? (KNOWN_ERROR_CODES.includes(err.code) ? t(backupErrorKey(err.code)) : err.message)
        : String(err);
      bodyHost.appendChild(messageBanner('error', text, err instanceof ApiError ? err.code : ''));
    });
  }

  async function load() {
    clearPoll();
    setErr(null);
    clearNode(listHost);
    listHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    const [backupsRes, infoRes] = await Promise.allSettled([
      api.get('/api/system/backups'),
      api.get('/api/system/info'),
    ]);
    if (cancelled) return;
    if (infoRes.status === 'fulfilled' && infoRes.value?.version) {
      serverVersion = String(infoRes.value.version);
    }
    if (backupsRes.status === 'rejected') {
      data = null;
      clearNode(listHost);
      setErr(backupsRes.reason);
      return;
    }
    data = backupsRes.value;
    render();
    if (isBackupRunning()) {
      schedulePoll();
    } else if (data?.restore?.available && !restoreState.following) {
      // Resume following an active restore if the page was reloaded mid-restore.
      try {
        const up = await api.get('/api/updates', { notifyUnauthorized: false });
        if (!cancelled && up?.job?.op === 'restore' && isActiveJob(up.job)) {
          followRestore(up.job.id);
        } else if (!cancelled && up?.job?.op === 'restore') {
          restoreState.last = up.job;
          renderStatus();
        }
      } catch {
        // Ignore: updates check is only to resume a running restore.
      }
    }
  }

  container.appendChild(
    el('section', { className: 'card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.backups.title') }),
          el('p', { className: 'card-desc', text: t('ui.settings.backups.desc') }),
        ]),
        el('div', { className: 'row-actions' }, [refreshBtn, createBtn]),
      ]),
      storageHost,
      errorHost,
      statusHost,
    ]),
  );

  container.appendChild(unavailableHost);

  container.appendChild(
    el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.backups.listTitle') }),
      listHost,
    ]),
  );

  container.appendChild(
    el('section', { className: 'card form-stack', 'data-testid': 'backups-keys-note' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.backups.keysNoteTitle') }),
      el('p', { className: 'card-desc', text: t('ui.settings.backups.keysNoteDesc') }),
      el('p', { text: t('ui.settings.backups.keysExportHomeLabel') }),
      el('pre', { className: 'mono updates-command', text: t('ui.settings.backups.keysExportHomeCmd') }),
      el('p', { text: t('ui.settings.backups.keysExportComposeLabel') }),
      el('pre', { className: 'mono updates-command', text: t('ui.settings.backups.keysExportComposeCmd') }),
    ]),
  );

  void load();
  return () => {
    cancelled = true;
    restoreState.token++;
    clearPoll();
  };
}
