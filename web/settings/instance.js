/**
 * System Settings -> Instance (Identity v2 + P10 #3).
 * Displays instance identity, active sign-in methods, system info, storage/database diagnostics,
 * and Master Admin ownership transfer (POST /api/owner/transfer with strictly `{ email }` + fresh sign-in).
 */

import { el, clearNode, renderBanner, envBadgeClass } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';

function formatBytesPlain(bytes) {
  const n = Number(bytes);
  if (!Number.isFinite(n) || n < 0) return String(bytes ?? '—');
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1073741824) return `${(n / 1048576).toFixed(1)} MB`;
  return `${(n / 1073741824).toFixed(2)} GB`;
}

const STORAGE_LABEL_KEYS = {
  dataDb: 'ui.settings.instance.storageDataDb',
  dataWal: 'ui.settings.instance.storageDataWal',
  backups: 'ui.settings.instance.storageBackups',
  liveFiles: 'ui.settings.instance.storageLiveFiles',
  archive: 'ui.settings.instance.storageArchive',
};

export function mountInstanceSection(container, { state, onSignedOut, endingSession = (work) => work(), notify }) {
  let cancelled = false;
  const diagHost = el('div');
  const ctx = state.context ?? { instance: '—', env: '', origin: window.location.origin };
  const signIn = state.setup?.signIn || { password: true, access: false, oidc: false };
  const ownerEmail = state.user?.email || '';

  const enabledSignInSummary = () => {
    const methods = [t('ui.settings.signIn.passwordMethod')];
    if (signIn.access) methods.push(t('ui.settings.signIn.accessTitle'));
    if (signIn.oidc) methods.push(t('ui.settings.signIn.oidcTitle'));
    return methods.join(' · ');
  };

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
        el('dd', null, el('span', { className: envBadgeClass(ctx.env), text: ctx.env || t('ui.common.unknown') })),
        el('dt', { text: t('ui.header.origin') }),
        el('dd', { className: 'mono', text: ctx.origin || window.location.origin }),
        el('dt', { text: t('ui.settings.instance.authMode') }),
        el('dd', { text: enabledSignInSummary() }),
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
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
    } else if (storageRes.value?.usage) {
      const dl = el('dl', { className: 'kv-list' });
      for (const [k, v] of Object.entries(storageRes.value.usage)) {
        const label = STORAGE_LABEL_KEYS[k] ? t(STORAGE_LABEL_KEYS[k]) : k;
        dl.appendChild(el('dt', { text: label }));
        dl.appendChild(el('dd', { text: formatBytesPlain(v) }));
      }
      const dataSpace = storageRes.value?.filesystem?.data;
      if (dataSpace && dataSpace.free != null) {
        dl.appendChild(el('dt', { text: t('ui.settings.instance.storageFreeSpace') }));
        dl.appendChild(el('dd', { text: formatBytesPlain(dataSpace.free) }));
      }
      storageCard.appendChild(dl);
    }
    if (dbRes.status === 'rejected') {
      const err = dbRes.reason;
      storageCard.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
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
