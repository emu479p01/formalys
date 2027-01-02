/**
 * System Settings -> Updates (P10 #7).
 * Matches the update routes in src/http/routes/updates.rs:
 *  - X-Formalys-Update-Id header: SECONDS-HEX (Unix seconds + 32 lowercase hex chars)
 *  - POST /api/updates/apply:    { version, if_current, confirm: true }
 *  - POST /api/updates/rollback: { version, if_current, confirm: true }
 *  - POST /api/updates/delete:   { version, if_current, confirm: true }
 *  - POST /api/updates/fetch:    { version }
 *  - POST /api/updates/check:    {}
 *  - GET  /api/updates?id=ID:    follows one job until it ends
 */

import { el, clearNode, renderBanner, confirmDialog, actionBar, sectionIntro, panel } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

export const UPDATE_POLL = Object.freeze({
  fastMs: 1500,
  slowMs: 5000,
  slowAfterMs: 30000,
  limitMs: 10 * 60 * 1000,
});

const ACTIVE_STATES = ['queued', 'running'];
const FAILED_STATES = ['failed', 'restored'];
const KNOWN_PHASES = [
  'queued', 'checking', 'downloading', 'verifying', 'stopping',
  'snapshot', 'trial', 'restoring', 'deleting', 'done',
];
const KNOWN_ERROR_CODES = [
  'forbidden', 'not_found', 'too_large', 'unsupported_media', 'bad_request',
  'id_expired', 'busy', 'id_conflict', 'stale_selection', 'timeout',
  'unavailable', 'unsupported_protocol', 'storage', 'network', 'verification',
  'incompatible', 'downgrade', 'legacy_target', 'no_space', 'interrupted',
  'snapshot_failed', 'trial_failed', 'recovery_failed', 'certificates', 'rate_limited', 'in_use',
];

export function randomUpdateId(nowMs = Date.now()) {
  const seconds = Math.floor(nowMs / 1000);
  const bytes = new Uint8Array(16);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256);
  }
  const hex = [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
  return `${seconds}-${hex}`;
}

export function buildUpdateSwitchPayload(targetVersion, currentVersion) {
  return {
    version: String(targetVersion),
    if_current: String(currentVersion),
    confirm: true,
  };
}

function normalizeStagedEntry(entry) {
  if (!entry || typeof entry !== 'object') return null;
  if (typeof entry.version !== 'string' || !entry.version) return null;
  return {
    version: entry.version,
    source: typeof entry.source === 'string' ? entry.source : '',
    eligible: entry.eligible === true,
    // Only staged entries carry it.
    ...(entry.removable === true ? { removable: true } : {}),
  };
}

/**
 * Returns the current job only when it is an update operation.
 * Runner restore jobs carry `op: "restore"` and must not be shown as updates.
 */
export function updateJobOf(statusData) {
  const job = statusData?.job ?? null;
  if (!job || job.op === 'restore') return null;
  return job;
}

/**
 * Reads the runner's exact UpdateStatus shape from src/http/routes/updates.rs
 * (`previous: Option<{version, source, eligible}>`, `staged: [{version, source, eligible}]`).
 */
export function normalizeUpdateStatus(statusData) {
  const staged = Array.isArray(statusData?.staged)
    ? statusData.staged.map(normalizeStagedEntry).filter(Boolean)
    : [];
  const current = typeof statusData?.current === 'string' ? statusData.current : '';
  const previous = normalizeStagedEntry(statusData?.previous);
  const latest = typeof statusData?.latest?.version === 'string' ? statusData.latest.version : '';
  const job = updateJobOf(statusData);
  const phase = job?.state || statusData?.last_switch?.state || 'idle';
  // The runner belongs to the image or kit, so an older one cannot delete.
  const canDelete = Array.isArray(statusData?.features) && statusData.features.includes('delete_staged');
  return { staged, current, previous, latest, phase, canDelete };
}

export function isActiveJob(job) {
  return ACTIVE_STATES.includes(job?.state);
}

export function pollDelay(elapsedMs) {
  return elapsedMs >= UPDATE_POLL.slowAfterMs ? UPDATE_POLL.slowMs : UPDATE_POLL.fastMs;
}

export function phaseKey(job) {
  const phase = KNOWN_PHASES.includes(job?.phase) ? job.phase : 'unknown';
  return `ui.settings.updates.phase.${phase}`;
}

export function statusKey(job) {
  if (isActiveJob(job)) return phaseKey(job);
  if (job?.state === 'succeeded') return 'ui.settings.updates.state.succeeded';
  if (job?.state === 'failed') return 'ui.settings.updates.state.failed';
  if (job?.state === 'restored') return 'ui.settings.updates.state.restored';
  return 'ui.settings.updates.state.idle';
}

/** The commands that give a Compose server a current image. Its version matches the running server. */
export function imageCommands(version) {
  return [
    `FORMALYS_IMAGE=ghcr.io/emu479p01/formalys:v${version}`,
    'docker compose pull formalys\ndocker compose up -d --no-build --wait formalys',
  ];
}

/** The message key for a failed job's error code. Unknown codes use the generic message. */
export function errorKey(code, op) {
  // A deletion that finds nothing is about the release, not about the job.
  if (op === 'delete' && code === 'not_found') return 'ui.settings.updates.err.release_not_found';
  return KNOWN_ERROR_CODES.includes(code)
    ? `ui.settings.updates.err.${code}`
    : 'ui.settings.updates.err.unknown';
}

export function compareVersions(a, b) {
  const left = String(a).split('.').map(Number);
  const right = String(b).split('.').map(Number);
  for (let i = 0; i < 3; i++) {
    const diff = (left[i] || 0) - (right[i] || 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

/** What the "Latest available" row shows: not checked, up to date, newer, or a plain version. */
export function latestState(current, latest) {
  if (!latest) return 'notChecked';
  if (current && compareVersions(latest, current) > 0) return 'newer';
  if (current && latest === current) return 'current';
  return 'plain';
}

/** True when the same request may well be answered a moment later. */
export function isPassingFailure(err) {
  return err.status === 0 || err.status === 408 || err.status >= 500;
}

/**
 * Follows one job by its receipt id until it is no longer queued or running.
 * Resolves 'ended', 'stopped' (the page was left) or 'timeout' (after 10 minutes).
 * Lost connections, HTTP timeouts and 5xx answers mean the service is restarting: keep trying.
 * Other API errors are thrown.
 */
export async function followUpdateJob({
  id,
  get = (url) => api.get(url),
  wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now = () => Date.now(),
  isStopped = () => false,
  onStatus = () => {},
  onRestarting = () => {},
}) {
  const started = now();
  for (;;) {
    await wait(pollDelay(now() - started));
    if (isStopped()) return 'stopped';
    if (now() - started >= UPDATE_POLL.limitMs) return 'timeout';
    let data;
    try {
      data = await get(`/api/updates?id=${encodeURIComponent(id)}`);
    } catch (err) {
      if (isStopped()) return 'stopped';
      if (err instanceof ApiError && !isPassingFailure(err)) throw err;
      onRestarting();
      continue;
    }
    if (isStopped()) return 'stopped';
    onStatus(data);
    if (!isActiveJob(data?.job)) return 'ended';
  }
}

function messageBanner(type, text, code = '') {
  const body = el('div', { className: 'banner-body' }, [el('span', { text })]);
  if (code) body.append(' ', el('small', { className: 'mono muted-text', text: code }));
  return el('div', { className: `banner banner-${type}` }, [body]);
}

function latestContent(current, latest) {
  const state = latestState(current, latest);
  if (state === 'notChecked') {
    return [el('span', { className: 'muted-text', text: t('ui.settings.updates.notChecked') })];
  }
  if (state === 'newer') {
    return [
      el('span', { className: 'mono', text: latest }),
      el('span', { className: 'badge badge-info', text: t('ui.settings.updates.newerAvailable') }),
    ];
  }
  if (state === 'current') {
    return [
      el('span', { className: 'mono', text: latest }),
      el('span', { className: 'muted-text', text: t('ui.settings.updates.upToDate') }),
    ];
  }
  return [el('span', { className: 'mono', text: latest })];
}

export function mountUpdatesSection(container, { state, notify }) {
  // The server answers every other account 403, so nothing is asked for them.
  if (!state?.user?.isPrimaryOwner) {
    container.appendChild(
      el('section', { className: 'card', 'data-testid': 'updates-primary-only' }, [
        renderBanner({ type: 'info', text: t('ui.settings.updates.ownerOnlyDesc') }),
      ]),
    );
    return () => {};
  }
  let cancelled = false;
  let statusData = null;
  const live = {
    token: 0,
    following: false,
    restarting: false,
    job: null,
    result: null,
    reload: false,
  };

  const errorHost = el('div');
  const progressHost = el('div', { 'aria-live': 'polite' });
  const summaryHost = el('div');
  const actionsHost = el('div', { className: 'action-bar-primary' });
  const riskHost = el('div', { className: 'action-bar-secondary-group' });

  const setErr = (err) => {
    clearNode(errorHost);
    if (!err) return;
    errorHost.appendChild(messageBanner('error', err instanceof ApiError ? err.message : String(err)));
  };

  const isBusy = () => live.following || isActiveJob(updateJobOf(statusData));

  function renderProgress() {
    clearNode(progressHost);
    const currentJob = updateJobOf(statusData);
    if (live.following) {
      progressHost.appendChild(messageBanner('info', t(phaseKey(live.job))));
      if (live.restarting) {
        progressHost.appendChild(messageBanner('info', t('ui.settings.updates.restarting')));
      }
    } else if (live.result?.kind === 'timeout') {
      progressHost.appendChild(messageBanner('info', t('ui.settings.updates.stillRunning')));
    } else if (live.result?.kind === 'ended') {
      appendResult(live.result.job);
    } else if (!live.result && FAILED_STATES.includes(currentJob?.state)) {
      appendResult(currentJob);
    }
    if (live.reload) {
      progressHost.appendChild(el('div', { className: 'banner banner-success' }, [
        el('div', { className: 'banner-body', text: t('ui.settings.updates.restartedReload') }),
        el('div', { className: 'banner-actions' }, [
          el('button', {
            type: 'button',
            className: 'btn btn-sm',
            'data-testid': 'btn-updates-reload',
            text: t('ui.settings.updates.reloadBtn'),
            onClick: () => window.location.reload(),
          }),
        ]),
      ]));
    }
  }

  function appendResult(job) {
    if (job?.state === 'succeeded') {
      progressHost.appendChild(messageBanner('success', t('ui.settings.updates.finished')));
    } else if (FAILED_STATES.includes(job?.state)) {
      progressHost.appendChild(messageBanner('error', t(errorKey(job.error, job.op)), job.error || ''));
      if (job.error === 'certificates') progressHost.appendChild(certificateHelp());
    }
  }

  function certificateHelp() {
    if (!statusData?.compose || !statusData.current) {
      return el('p', { 'data-testid': 'updates-certificate-help', text: t('ui.settings.updates.certificatesHome') });
    }
    const [setting, commands] = imageCommands(statusData.current);
    return el('div', { className: 'form-stack', 'data-testid': 'updates-certificate-help' }, [
      el('p', { text: t('ui.settings.updates.certificatesSetting') }),
      el('pre', { className: 'mono updates-command', text: setting }),
      el('p', { text: t('ui.settings.updates.certificatesRun') }),
      el('pre', { className: 'mono updates-command', text: commands }),
      el('p', { className: 'muted-text', text: t('ui.settings.updates.certificatesNote') }),
    ]);
  }

  function renderStatus() {
    clearNode(summaryHost);
    clearNode(actionsHost);
    clearNode(riskHost);

    const { staged, current, previous, latest, canDelete } = normalizeUpdateStatus(statusData);
    const busy = isBusy();
    // A release that cannot be installed may still be chosen to delete it.
    const selectable = (s) => s.eligible || (canDelete && s.removable);
    const selected = staged.find((s) => s.eligible) ?? staged.find(selectable);

    summaryHost.appendChild(
      el('dl', { className: 'kv-list' }, [
        el('dt', { text: t('ui.settings.updates.currentVersion') }),
        el('dd', { className: 'mono', text: current || '—' }),
        el('dt', { text: t('ui.settings.updates.previousVersion') }),
        el('dd', { className: 'mono', text: previous ? previous.version : t('ui.common.none') }),
        el('dt', { text: t('ui.settings.updates.latestVersion') }),
        el('dd', { 'data-testid': 'updates-latest' }, latestContent(current, latest)),
        el('dt', { text: t('ui.settings.updates.status') }),
        el('dd', { 'data-testid': 'updates-status', text: t(statusKey(updateJobOf(statusData) ?? statusData?.last_switch)) }),
        el('dt', { text: t('ui.settings.updates.stagedVersion') }),
        el('dd', { className: 'mono', text: staged.length ? staged.map((s) => s.version).join(', ') : t('ui.common.none') }),
      ]),
    );

    const stagedSelect = el('select', {
      className: 'header-select',
      'aria-label': t('ui.settings.updates.stagedVersion'),
      'data-testid': 'updates-staged-select',
      disabled: busy || staged.length === 0,
    }, staged.length
      ? staged.map((s) => el('option', {
          value: s.version,
          text: s.version,
          disabled: !selectable(s),
          selected: s === selected,
        }))
      : [el('option', { value: '', text: t('ui.common.none') })]);

    const uploadInput = el('input', {
      type: 'file',
      accept: '.tar.gz,.tgz',
      hidden: true,
      onChange: async () => {
        const file = uploadInput.files?.[0];
        if (!file) return;
        try {
          await startJob((id) => api.postBinary('/api/updates/upload', file, {
            'X-Formalys-Update-Id': id,
          }));
        } finally {
          uploadInput.value = '';
        }
      },
    });

    actionsHost.appendChild(stagedSelect);
    const chosen = () => staged.find((s) => s.version === stagedSelect.value);
    const applyButton = actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-primary btn-sm',
        disabled: busy || !current || !selected?.eligible,
        'data-testid': 'btn-updates-apply',
        text: t('ui.settings.updates.applyBtn'),
        onClick: async () => {
          const target = stagedSelect.value;
          const entry = staged.find((s) => s.version === target);
          if (!entry || !entry.eligible || !current) return;
          const ok = await confirmDialog({
            title: t('ui.settings.updates.applyBtn'),
            message: t('ui.settings.updates.applyConfirm', { version: entry.version }),
            confirmLabel: t('ui.settings.updates.applyBtn'),
            cancelLabel: t('ui.common.cancel'),
          });
          if (!ok) return;
          await startJob(postTo('/api/updates/apply', buildUpdateSwitchPayload(entry.version, current)));
        },
      }),
    );
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        disabled: busy,
        'data-testid': 'btn-updates-check',
        text: t('ui.settings.updates.checkBtn'),
        onClick: () => startJob(postTo('/api/updates/check', {})),
      }),
    );
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        disabled: busy || !latest,
        'data-testid': 'btn-updates-fetch',
        text: t('ui.settings.updates.fetchBtn'),
        onClick: () => startJob(postTo('/api/updates/fetch', { version: latest })),
      }),
    );
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        disabled: busy,
        text: t('ui.settings.updates.uploadBtn'),
        onClick: () => uploadInput.click(),
      }),
    );
    actionsHost.appendChild(uploadInput);
    const deleteButton = canDelete ? riskHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-danger btn-sm',
        disabled: busy || !current,
        hidden: !selected?.removable,
        'data-testid': 'btn-updates-delete',
        text: t('ui.settings.updates.deleteBtn'),
        onClick: async () => {
          const entry = chosen();
          if (!entry?.removable || !current) return;
          const ok = await confirmDialog({
            title: t('ui.settings.updates.deleteBtn'),
            message: t('ui.settings.updates.deleteConfirm', { version: entry.version }),
            confirmLabel: t('ui.settings.updates.deleteBtn'),
            cancelLabel: t('ui.common.cancel'),
            danger: true,
          });
          if (!ok) return;
          await startJob(postTo('/api/updates/delete', buildUpdateSwitchPayload(entry.version, current)));
        },
      }),
    ) : null;
    stagedSelect.addEventListener('change', () => {
      applyButton.disabled = busy || !current || !chosen()?.eligible;
      if (deleteButton) deleteButton.hidden = !chosen()?.removable;
    });
    const canRollback = Boolean(previous && previous.eligible && current && previous.version !== current);
    riskHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-danger btn-sm',
        disabled: busy || !canRollback,
        'data-testid': 'btn-updates-rollback',
        text: t('ui.settings.updates.rollbackBtn'),
        onClick: async () => {
          if (!canRollback) return;
          const ok = await confirmDialog({
            title: t('ui.settings.updates.rollbackBtn'),
            message: t('ui.settings.updates.rollbackConfirm', { version: previous.version }),
            confirmLabel: t('ui.settings.updates.rollbackBtn'),
            cancelLabel: t('ui.common.cancel'),
            danger: true,
          });
          if (!ok) return;
          await startJob(postTo('/api/updates/rollback', buildUpdateSwitchPayload(previous.version, current)));
        },
      }),
    );
  }

  function render() {
    renderStatus();
    renderProgress();
  }

  function postTo(path, body) {
    return (id) => api.post(path, body, { headers: { 'X-Formalys-Update-Id': id } });
  }

  function follow(id, startVersion) {
    const token = ++live.token;
    const stopped = () => cancelled || token !== live.token;
    Object.assign(live, { following: true, restarting: false, job: null, result: null, reload: false });
    render();
    followUpdateJob({
      id,
      isStopped: stopped,
      onRestarting: () => {
        if (live.restarting) return;
        live.restarting = true;
        renderProgress();
      },
      onStatus: (data) => {
        const same = !live.restarting && JSON.stringify(data) === JSON.stringify(statusData);
        // An unchanged answer must not redraw: it would move focus and repeat the announcement.
        if (same && live.job) return;
        statusData = data;
        live.restarting = false;
        live.job = updateJobOf(data);
        live.reload = Boolean(startVersion && data?.current && data.current !== startVersion);
        render();
      },
    }).then((outcome) => {
      if (stopped()) return;
      live.following = false;
      live.restarting = false;
      live.result = outcome === 'timeout' ? { kind: 'timeout' } : { kind: 'ended', job: live.job };
      render();
    }, (err) => {
      if (stopped()) return;
      live.following = false;
      live.restarting = false;
      setErr(err);
      render();
    });
  }

  async function startJob(send) {
    setErr(null);
    const id = randomUpdateId();
    const startVersion = statusData?.current || '';
    try {
      await send(id);
    } catch (err) {
      if (err instanceof ApiError) {
        setErr(err);
        return;
      }
      // The service may restart while the request is sent. Follow the job anyway.
    }
    follow(id, startVersion);
  }

  async function load() {
    live.token++;
    Object.assign(live, { following: false, restarting: false, job: null, result: null, reload: false });
    setErr(null);
    clearNode(progressHost);
    clearNode(summaryHost);
    clearNode(actionsHost);
    clearNode(riskHost);
    summaryHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      statusData = await api.get('/api/updates');
      if (cancelled) return;
      render();
      const activeJob = updateJobOf(statusData);
      if (isActiveJob(activeJob)) follow(activeJob.id, statusData.current || '');
    } catch (err) {
      if (cancelled) return;
      statusData = null;
      clearNode(summaryHost);
      clearNode(actionsHost);
      clearNode(riskHost);
      if (err instanceof ApiError && err.status === 503) {
        summaryHost.appendChild(
          el('div', { className: 'form-stack', 'data-testid': 'updates-not-connected' }, [
            renderBanner({ type: 'info', text: t('ui.settings.updates.notConnectedTitle') }),
            el('p', { className: 'muted-text', text: t('ui.settings.updates.notConnectedDesc') }),
          ]),
        );
      } else if (err instanceof ApiError && err.code === 'updates_not_granted') {
        summaryHost.appendChild(
          el('div', { className: 'form-stack', 'data-testid': 'updates-not-granted' }, [
            renderBanner({ type: 'info', text: t('ui.settings.updates.notGrantedTitle') }),
            el('p', { className: 'muted-text', text: t('ui.settings.updates.notGrantedDesc') }),
            el('p', { text: t('ui.settings.updates.grantHomeLabel') }),
            el('code', { className: 'mono', text: t('ui.settings.updates.grantHomeCommand') }),
            el('p', { text: t('ui.settings.updates.grantComposeLabel') }),
            el('code', { className: 'mono', text: t('ui.settings.updates.grantComposeCommand') }),
          ]),
        );
      } else if (err instanceof ApiError && err.status === 403) {
        summaryHost.appendChild(
          renderBanner({ type: 'info', text: t('ui.settings.updates.ownerOnlyDesc') }),
        );
      } else {
        render();
        setErr(err);
      }
    }
  }

  const bar = actionBar([actionsHost], [
    el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
    riskHost,
  ]);
  container.appendChild(
    el('section', null, [
      bar,
      sectionIntro(t('ui.settings.updates.runnerTitle'), t('ui.settings.updates.desc')),
      errorHost,
      progressHost,
      panel(null, [summaryHost]),
    ]),
  );

  container.appendChild(
    panel(t('ui.settings.updates.backupTitle'), [
      el('p', { className: 'muted-text', text: t('ui.settings.updates.backupDesc') }),
      el('a', {
        href: '/settings/backups',
        'data-nav': 'true',
        'data-testid': 'link-updates-backups',
        className: 'btn btn-sm',
        text: t('ui.settings.updates.downloadBackup'),
      }),
    ]),
  );

  void load();
  return () => {
    cancelled = true;
    live.token++;
  };
}
