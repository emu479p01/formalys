/**
 * System Settings -> Updates (P10 #7).
 * Matches the update routes in src/http/routes/updates.rs:
 *  - X-Formalys-Update-Id header: SECONDS-HEX (Unix seconds + 32 lowercase hex chars)
 *  - POST /api/updates/apply:    { version, if_current, confirm: true }
 *  - POST /api/updates/rollback: { version, if_current, confirm: true }
 *  - POST /api/updates/fetch:    { version }
 *  - POST /api/updates/check:    {}
 */

import { el, clearNode, renderBanner, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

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
  };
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
  const phase = statusData?.job?.state || statusData?.last_switch?.state || 'idle';
  return { staged, current, previous, latest, phase };
}

export function mountUpdatesSection(container, { notify }) {
  let cancelled = false;
  let statusData = null;

  const errorHost = el('div');
  const summaryHost = el('div');
  const actionsHost = el('div', { className: 'row-actions' });

  const setErr = (err) => {
    clearNode(errorHost);
    if (!err) return;
    errorHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };

  async function postUpdateAction(path, body = {}) {
    setErr(null);
    const id = randomUpdateId();
    try {
      const res = await api.post(path, body, {
        headers: { 'X-Formalys-Update-Id': id },
      });
      notify('info', res?.state || res?.status
        ? `${t('ui.settings.updates.status')}: ${res.state || res.status}`
        : t('ui.common.confirm'));
      await load();
    } catch (err) {
      setErr(err);
    }
  }

  function renderStatus() {
    clearNode(summaryHost);
    clearNode(actionsHost);

    const { staged, current, previous, latest, phase } = normalizeUpdateStatus(statusData);
    const eligibleStaged = staged.filter((s) => s.eligible);

    summaryHost.appendChild(
      el('dl', { className: 'kv-list' }, [
        el('dt', { text: t('ui.settings.updates.currentVersion') }),
        el('dd', { className: 'mono', text: current || '—' }),
        el('dt', { text: t('ui.settings.updates.previousVersion') }),
        el('dd', { className: 'mono', text: previous ? previous.version : t('ui.common.none') }),
        el('dt', { text: t('ui.settings.updates.latestVersion') }),
        el('dd', { className: 'mono', text: latest || '—' }),
        el('dt', { text: t('ui.settings.updates.status') }),
        el('dd', { text: String(phase) }),
        el('dt', { text: t('ui.settings.updates.stagedVersion') }),
        el('dd', { className: 'mono', text: staged.length ? staged.map((s) => s.version).join(', ') : t('ui.common.none') }),
      ]),
    );

    const stagedSelect = el('select', {
      className: 'header-select',
      'aria-label': t('ui.settings.updates.stagedVersion'),
      'data-testid': 'updates-staged-select',
      disabled: staged.length === 0,
    }, staged.length
      ? staged.map((s) => el('option', {
          value: s.version,
          text: s.version,
          disabled: !s.eligible,
          selected: s.eligible && s.version === eligibleStaged[0]?.version,
        }))
      : [el('option', { value: '', text: t('ui.common.none') })]);

    const uploadInput = el('input', {
      type: 'file',
      accept: '.tar.gz,.tgz',
      hidden: true,
      onChange: async () => {
        const file = uploadInput.files?.[0];
        if (!file) return;
        setErr(null);
        try {
          await api.postBinary('/api/updates/upload', file, {
            'X-Formalys-Update-Id': randomUpdateId(),
          });
          notify('success', t('ui.settings.updates.uploadBtn'));
          await load();
        } catch (err) {
          setErr(err);
        } finally {
          uploadInput.value = '';
        }
      },
    });

    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': 'btn-updates-check',
        text: t('ui.settings.updates.checkBtn'),
        onClick: () => postUpdateAction('/api/updates/check', {}),
      }),
    );
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        disabled: !latest,
        'data-testid': 'btn-updates-fetch',
        text: t('ui.settings.updates.fetchBtn'),
        onClick: () => postUpdateAction('/api/updates/fetch', { version: latest }),
      }),
    );
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        text: t('ui.settings.updates.uploadBtn'),
        onClick: () => uploadInput.click(),
      }),
    );
    actionsHost.appendChild(uploadInput);
    actionsHost.appendChild(stagedSelect);
    const canApply = eligibleStaged.length > 0 && Boolean(current);
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-primary btn-sm',
        disabled: !canApply,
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
          await postUpdateAction('/api/updates/apply', buildUpdateSwitchPayload(entry.version, current));
        },
      }),
    );
    const canRollback = Boolean(previous && previous.eligible && current && previous.version !== current);
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-danger btn-sm',
        disabled: !canRollback,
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
          await postUpdateAction('/api/updates/rollback', buildUpdateSwitchPayload(previous.version, current));
        },
      }),
    );
  }

  async function load() {
    setErr(null);
    clearNode(summaryHost);
    clearNode(actionsHost);
    summaryHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      statusData = await api.get('/api/updates');
      if (cancelled) return;
      renderStatus();
    } catch (err) {
      if (cancelled) return;
      statusData = null;
      clearNode(summaryHost);
      clearNode(actionsHost);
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
        renderStatus();
        setErr(err);
      }
    }
  }

  container.appendChild(
    el('section', { className: 'card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.updates.runnerTitle') }),
          el('p', { className: 'card-desc', text: t('ui.settings.updates.desc') }),
        ]),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
      ]),
      errorHost,
      summaryHost,
      actionsHost,
    ]),
  );

  container.appendChild(
    el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.updates.backupTitle') }),
      el('p', { className: 'card-desc', text: t('ui.settings.updates.backupDesc') }),
      el('a', {
        href: '/api/system/backup/export?component=full',
        className: 'btn btn-sm',
        text: t('ui.settings.updates.downloadBackup'),
      }),
    ]),
  );

  void load();
  return () => { cancelled = true; };
}
