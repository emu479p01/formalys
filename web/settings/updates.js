/**
 * System Settings -> Updates.
 * Calls Formalys signed runner routes (/api/updates, /api/updates/check,
 * /api/updates/fetch, /api/updates/upload, /api/updates/apply, /api/updates/rollback)
 * and backup export (/api/system/backup/export).
 */

import { el, clearNode, renderBanner, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

function randomUpdateId() {
  const bytes = new Uint8Array(16);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256);
  }
  return [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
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
      notify('info', res?.status ? `${t('ui.settings.updates.status')}: ${res.status}` : t('ui.common.confirm'));
      await load();
    } catch (err) {
      setErr(err);
    }
  }

  function renderStatus() {
    clearNode(summaryHost);
    clearNode(actionsHost);

    const staged = Array.isArray(statusData?.staged) ? statusData.staged : [];
    const current = statusData?.current || statusData?.currentVersion || '—';
    const latest = statusData?.latest?.version || statusData?.latestVersion || '—';
    const phase = statusData?.state || statusData?.status || '—';

    summaryHost.appendChild(
      el('dl', { className: 'kv-list' }, [
        el('dt', { text: t('ui.settings.updates.currentVersion') }),
        el('dd', { className: 'mono', text: String(current) }),
        el('dt', { text: t('ui.settings.updates.latestVersion') }),
        el('dd', { className: 'mono', text: String(latest) }),
        el('dt', { text: t('ui.settings.updates.status') }),
        el('dd', { text: String(phase) }),
        el('dt', { text: t('ui.settings.updates.stagedVersion') }),
        el('dd', { className: 'mono', text: staged.length ? staged.join(', ') : t('ui.common.none') }),
      ]),
    );

    const stagedSelect = el('select', {
      className: 'header-select',
      'aria-label': t('ui.settings.updates.stagedVersion'),
      'data-testid': 'updates-staged-select',
      disabled: staged.length === 0,
    }, staged.length
      ? staged.map((v) => el('option', { value: v, text: v }))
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
        'data-testid': 'btn-updates-fetch',
        text: t('ui.settings.updates.fetchBtn'),
        onClick: () => postUpdateAction('/api/updates/fetch', latest !== '—' ? { version: latest } : {}),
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
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-primary btn-sm',
        disabled: staged.length === 0,
        'data-testid': 'btn-updates-apply',
        text: t('ui.settings.updates.applyBtn'),
        onClick: async () => {
          const target = stagedSelect.value;
          if (!target) return;
          const ok = await confirmDialog({
            title: t('ui.settings.updates.applyBtn'),
            message: t('ui.settings.updates.applyConfirm', { version: target }),
            confirmLabel: t('ui.settings.updates.applyBtn'),
            cancelLabel: t('ui.common.cancel'),
          });
          if (!ok) return;
          await postUpdateAction('/api/updates/apply', { version: target });
        },
      }),
    );
    actionsHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-danger btn-sm',
        'data-testid': 'btn-updates-rollback',
        text: t('ui.settings.updates.rollbackBtn'),
        onClick: async () => {
          const ok = await confirmDialog({
            title: t('ui.settings.updates.rollbackBtn'),
            message: t('ui.settings.updates.rollbackConfirm'),
            confirmLabel: t('ui.settings.updates.rollbackBtn'),
            cancelLabel: t('ui.common.cancel'),
            danger: true,
          });
          if (!ok) return;
          await postUpdateAction('/api/updates/rollback', {});
        },
      }),
    );
  }

  async function load() {
    setErr(null);
    clearNode(summaryHost);
    summaryHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      statusData = await api.get('/api/updates');
      if (cancelled) return;
      renderStatus();
    } catch (err) {
      if (cancelled) return;
      statusData = null;
      renderStatus();
      setErr(err);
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
