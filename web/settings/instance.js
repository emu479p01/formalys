/**
 * System Settings -> Instance.
 * Displays instance identity, system info, storage/database diagnostics,
 * and Master Admin ownership transfer (POST /api/owner/transfer).
 */

import { el, clearNode, renderBanner, envBadgeClass } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

export function mountInstanceSection(container, { state, onSignedOut, notify }) {
  let cancelled = false;
  const diagHost = el('div');
  const ctx = state.context ?? { instance: '—', env: '', origin: window.location.origin };
  const mode = state.setup?.mode || 'local';

  async function load() {
    clearNode(diagHost);
    diagHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    const [infoRes, storageRes, dbRes] = await Promise.allSettled([
      api.get('/api/system/info'),
      api.get('/api/system/storage'),
      api.get('/api/system/database/diagnostics'),
    ]);
    if (cancelled) return;
    clearNode(diagHost);

    // System info card
    const infoCard = el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.instance.detailsTitle') }),
      el('dl', { className: 'kv-list' }, [
        el('dt', { text: t('ui.header.instance') }),
        el('dd', { text: ctx.instance || '—' }),
        el('dt', { text: t('ui.header.environment') }),
        el('dd', null, el('span', { className: envBadgeClass(ctx.env), text: ctx.env || 'ENV' })),
        el('dt', { text: t('ui.header.origin') }),
        el('dd', { className: 'mono', text: ctx.origin || window.location.origin }),
        el('dt', { text: t('ui.settings.instance.authMode') }),
        el('dd', { className: 'mono', text: mode }),
        infoRes.status === 'fulfilled' && infoRes.value?.version
          ? el('dt', { text: t('ui.settings.instance.version') })
          : null,
        infoRes.status === 'fulfilled' && infoRes.value?.version
          ? el('dd', { className: 'mono', text: String(infoRes.value.version) })
          : null,
        infoRes.status === 'fulfilled' && infoRes.value?.backupSchemaVersion !== undefined
          ? el('dt', { text: t('ui.settings.instance.schema') })
          : null,
        infoRes.status === 'fulfilled' && infoRes.value?.backupSchemaVersion !== undefined
          ? el('dd', { className: 'mono', text: String(infoRes.value.backupSchemaVersion) })
          : null,
      ]),
    ]);
    if (infoRes.status === 'rejected') {
      const err = infoRes.reason;
      infoCard.appendChild(
        renderBanner({ type: 'error', text: `/api/system/info — ${err instanceof ApiError ? err.message : String(err)}` }),
      );
    }
    diagHost.appendChild(infoCard);

    // Diagnostics & storage card
    const storageCard = el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.instance.diagnosticsTitle') }),
    ]);
    if (storageRes.status === 'rejected') {
      const err = storageRes.reason;
      storageCard.appendChild(
        renderBanner({ type: 'error', text: `/api/system/storage — ${err instanceof ApiError ? err.message : String(err)}` }),
      );
    } else if (storageRes.value?.usage) {
      const dl = el('dl', { className: 'kv-list' });
      for (const [k, v] of Object.entries(storageRes.value.usage)) {
        dl.appendChild(el('dt', { text: k }));
        dl.appendChild(el('dd', { className: 'mono', text: String(v) }));
      }
      storageCard.appendChild(dl);
    }
    if (dbRes.status === 'rejected') {
      const err = dbRes.reason;
      storageCard.appendChild(
        renderBanner({ type: 'error', text: `/api/system/database/diagnostics — ${err instanceof ApiError ? err.message : String(err)}` }),
      );
    } else if (dbRes.value) {
      storageCard.appendChild(el('pre', { className: 'mono', text: JSON.stringify(dbRes.value, null, 2) }));
    }
    diagHost.appendChild(storageCard);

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
      const passwordInput = el('input', {
        id: 'transfer-password',
        type: 'password',
        className: 'input',
        autocomplete: 'current-password',
        'data-testid': 'transfer-password',
      });
      const confirmInput = el('input', {
        id: 'transfer-confirm',
        type: 'text',
        className: 'input mono',
        placeholder: 'TRANSFER',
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
            const payload = {
              email: targetEmailInput.value.trim(),
              confirmation: confirmInput.value.trim(),
            };
            if (mode === 'local') {
              payload.currentPassword = passwordInput.value;
            }
            await api.post('/api/owner/transfer', payload);
            passwordInput.value = '';
            notify('success', t('ui.settings.instance.transferDone'));
            await onSignedOut();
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
        mode === 'local'
          ? el('div', { className: 'field' }, [
              el('label', { for: 'transfer-password', text: t('ui.auth.currentPassword') }),
              passwordInput,
            ])
          : null,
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
