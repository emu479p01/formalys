/**
 * System Settings -> Sign-in (Identity v2, Master Admin only).
 *
 * Uses exact P1 routes & structs (`deny_unknown_fields`):
 *  - GET /api/system/sign-in-policy
 *  - PUT /api/system/sign-in-policy
 *  - POST /api/system/sign-in-policy/test  { provider: "access" | "oidc" }
 *
 * Flow: configure -> save -> test -> enable.
 * Enabling is impossible before a successful test on the current saved settings.
 * Password sign-in ALWAYS stays available in 1.0.0.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';

export function mountSignInSection(container, { state, notify, refreshSetupStatus }) {
  let cancelled = false;
  let policy = null;
  let accessDirty = false;
  let oidcDirty = false;

  const statusHost = el('div');
  const contentHost = el('div', { className: 'form-stack' });
  const ownerEmail = state.user?.email || '';

  const setError = (err) => {
    clearNode(statusHost);
    if (!err) return;
    statusHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };

  function renderPolicy() {
    clearNode(contentHost);
    if (!policy) return;

    // Prominent permanent notice: password sign-in stays available
    contentHost.appendChild(
      renderBanner({
        type: 'info',
        text: t('ui.settings.signIn.passwordAlwaysOn'),
      }),
    );

    // ---- Cloudflare Access Card ----
    const acc = policy.access || { enabled: false, issuer: '', aud: '', tested: false };
    const accErr = el('div');
    const setAccErr = (err) => {
      clearNode(accErr);
      if (err) accErr.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    };

    const accIssuer = el('input', {
      id: 'signin-access-issuer',
      type: 'url',
      className: 'input mono',
      placeholder: t('ui.settings.signIn.accessIssuerPlaceholder'),
      value: acc.issuer || '',
      'data-testid': 'signin-access-issuer',
    });
    const accAud = el('input', {
      id: 'signin-access-aud',
      type: 'text',
      className: 'input mono',
      placeholder: t('ui.settings.signIn.accessAudPlaceholder'),
      value: acc.aud || '',
      'data-testid': 'signin-access-aud',
    });

    const accSaveBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      'data-testid': 'signin-access-save',
      text: t('ui.settings.signIn.saveConfig'),
    });
    const accTestBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      'data-testid': 'signin-access-test',
      text: t('ui.settings.signIn.testConnection'),
    });
    const accToggleBtn = el('button', {
      type: 'button',
      className: acc.enabled ? 'btn btn-danger btn-sm' : 'btn btn-primary btn-sm',
      'data-testid': 'signin-access-toggle',
      text: acc.enabled ? t('ui.settings.signIn.disableProvider') : t('ui.settings.signIn.enableProvider'),
    });
    const accEnableHint = el('p', { className: 'field-hint', 'data-testid': 'signin-access-hint' });

    const syncAccButtons = () => {
      const hasSaved = Boolean(acc.issuer && acc.aud) && !accessDirty;
      accTestBtn.disabled = !hasSaved;
      if (acc.enabled) {
        accToggleBtn.disabled = false;
        accEnableHint.textContent = t('ui.settings.signIn.disableHint');
      } else {
        const canEnable = Boolean(acc.tested) && hasSaved;
        accToggleBtn.disabled = !canEnable;
        accEnableHint.textContent = canEnable
          ? t('ui.settings.signIn.readyToEnable')
          : t('ui.settings.signIn.testBeforeEnable');
      }
    };

    accIssuer.addEventListener('input', () => {
      accessDirty = accIssuer.value.trim() !== (acc.issuer || '') || accAud.value.trim() !== (acc.aud || '');
      syncAccButtons();
    });
    accAud.addEventListener('input', () => {
      accessDirty = accIssuer.value.trim() !== (acc.issuer || '') || accAud.value.trim() !== (acc.aud || '');
      syncAccButtons();
    });

    accSaveBtn.addEventListener('click', async () => {
      setAccErr(null);
      accSaveBtn.disabled = true;
      try {
        const updated = await runWithReauth(ownerEmail, () =>
          api.put('/api/system/sign-in-policy', {
            access: {
              issuer: accIssuer.value.trim(),
              aud: accAud.value.trim(),
            },
          }),
        );
        policy = updated;
        accessDirty = false;
        notify('success', t('ui.settings.signIn.savedNeedTest'));
        renderPolicy();
      } catch (err) {
        setAccErr(err);
      } finally {
        accSaveBtn.disabled = false;
      }
    });

    accTestBtn.addEventListener('click', async () => {
      setAccErr(null);
      accTestBtn.disabled = true;
      try {
        await runWithReauth(ownerEmail, () =>
          api.post('/api/system/sign-in-policy/test', { provider: 'access' }),
        );
        policy = await api.get('/api/system/sign-in-policy');
        notify('success', t('ui.settings.signIn.testPassed'));
        renderPolicy();
      } catch (err) {
        setAccErr(err);
        syncAccButtons();
      }
    });

    accToggleBtn.addEventListener('click', async () => {
      setAccErr(null);
      accToggleBtn.disabled = true;
      const nextEnabled = !acc.enabled;
      try {
        policy = await runWithReauth(ownerEmail, () =>
          api.put('/api/system/sign-in-policy', {
            access: { enabled: nextEnabled },
          }),
        );
        if (refreshSetupStatus) await refreshSetupStatus();
        notify('success', nextEnabled ? t('ui.settings.signIn.enabledNotice') : t('ui.settings.signIn.disabledNotice'));
        renderPolicy();
      } catch (err) {
        setAccErr(err);
        syncAccButtons();
      }
    });

    syncAccButtons();

    contentHost.appendChild(
      el('section', { className: 'card form-stack', 'data-testid': 'signin-card-access' }, [
        el('div', { className: 'page-header' }, [
          el('div', null, [
            el('h2', { className: 'card-title', text: t('ui.settings.signIn.accessTitle') }),
            el('p', { className: 'card-desc', text: t('ui.settings.signIn.accessDesc') }),
          ]),
          el('div', { className: 'tag-list' }, [
            el('span', {
              className: acc.enabled ? 'badge badge-success' : 'badge badge-neutral',
              'data-testid': 'signin-access-status',
              text: acc.enabled ? t('ui.common.enabled') : t('ui.common.disabled'),
            }),
            el('span', {
              className: acc.tested && !accessDirty ? 'badge badge-info' : 'badge badge-warning',
              'data-testid': 'signin-access-tested',
              text: acc.tested && !accessDirty
                ? t('ui.settings.signIn.statusTested')
                : t('ui.settings.signIn.statusUntested'),
            }),
          ]),
        ]),
        accErr,
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'signin-access-issuer', text: t('ui.settings.signIn.issuerUrl') }),
            accIssuer,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'signin-access-aud', text: t('ui.settings.signIn.accessAud') }),
            accAud,
          ]),
        ]),
        el('div', { className: 'row-actions' }, [accSaveBtn, accTestBtn, accToggleBtn]),
        accEnableHint,
      ]),
    );

    // ---- OIDC Card ----
    const oidc = policy.oidc || { enabled: false, issuer: '', clientId: '', secretSet: false, tested: false };
    const oidcErr = el('div');
    const setOidcErr = (err) => {
      clearNode(oidcErr);
      if (err) oidcErr.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
    };

    const oidcIssuer = el('input', {
      id: 'signin-oidc-issuer',
      type: 'url',
      className: 'input mono',
      placeholder: t('ui.settings.signIn.oidcIssuerPlaceholder'),
      value: oidc.issuer || '',
      'data-testid': 'signin-oidc-issuer',
    });
    const oidcClientId = el('input', {
      id: 'signin-oidc-client-id',
      type: 'text',
      className: 'input mono',
      value: oidc.clientId || '',
      'data-testid': 'signin-oidc-client-id',
    });
    const oidcSecret = el('input', {
      id: 'signin-oidc-secret',
      type: 'password',
      className: 'input mono',
      autocomplete: 'new-password',
      placeholder: oidc.secretSet
        ? t('ui.settings.signIn.secretSetPlaceholder')
        : t('ui.settings.signIn.secretEmptyPlaceholder'),
      'data-testid': 'signin-oidc-secret',
    });

    const oidcSaveBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      'data-testid': 'signin-oidc-save',
      text: t('ui.settings.signIn.saveConfig'),
    });
    const oidcTestBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      'data-testid': 'signin-oidc-test',
      text: t('ui.settings.signIn.testConnection'),
    });
    const oidcToggleBtn = el('button', {
      type: 'button',
      className: oidc.enabled ? 'btn btn-danger btn-sm' : 'btn btn-primary btn-sm',
      'data-testid': 'signin-oidc-toggle',
      text: oidc.enabled ? t('ui.settings.signIn.disableProvider') : t('ui.settings.signIn.enableProvider'),
    });
    const oidcEnableHint = el('p', { className: 'field-hint', 'data-testid': 'signin-oidc-hint' });

    const syncOidcButtons = () => {
      const hasSaved = Boolean(oidc.issuer && oidc.clientId) && !oidcDirty;
      oidcTestBtn.disabled = !hasSaved;
      if (oidc.enabled) {
        oidcToggleBtn.disabled = false;
        oidcEnableHint.textContent = t('ui.settings.signIn.disableHint');
      } else {
        const canEnable = Boolean(oidc.tested) && hasSaved;
        oidcToggleBtn.disabled = !canEnable;
        oidcEnableHint.textContent = canEnable
          ? t('ui.settings.signIn.readyToEnable')
          : t('ui.settings.signIn.testBeforeEnable');
      }
    };

    const markOidcDirty = () => {
      oidcDirty =
        oidcIssuer.value.trim() !== (oidc.issuer || '') ||
        oidcClientId.value.trim() !== (oidc.clientId || '') ||
        oidcSecret.value.length > 0;
      syncOidcButtons();
    };
    oidcIssuer.addEventListener('input', markOidcDirty);
    oidcClientId.addEventListener('input', markOidcDirty);
    oidcSecret.addEventListener('input', markOidcDirty);

    oidcSaveBtn.addEventListener('click', async () => {
      setOidcErr(null);
      oidcSaveBtn.disabled = true;
      try {
        const oidcBody = {
          issuer: oidcIssuer.value.trim(),
          clientId: oidcClientId.value.trim(),
        };
        if (oidcSecret.value) {
          oidcBody.clientSecret = oidcSecret.value;
        }
        policy = await runWithReauth(ownerEmail, () =>
          api.put('/api/system/sign-in-policy', { oidc: oidcBody }),
        );
        oidcSecret.value = '';
        oidcDirty = false;
        notify('success', t('ui.settings.signIn.savedNeedTest'));
        renderPolicy();
      } catch (err) {
        setOidcErr(err);
      } finally {
        oidcSaveBtn.disabled = false;
      }
    });

    oidcTestBtn.addEventListener('click', async () => {
      setOidcErr(null);
      oidcTestBtn.disabled = true;
      try {
        await runWithReauth(ownerEmail, () =>
          api.post('/api/system/sign-in-policy/test', { provider: 'oidc' }),
        );
        policy = await api.get('/api/system/sign-in-policy');
        notify('success', t('ui.settings.signIn.testPassed'));
        renderPolicy();
      } catch (err) {
        setOidcErr(err);
        syncOidcButtons();
      }
    });

    oidcToggleBtn.addEventListener('click', async () => {
      setOidcErr(null);
      oidcToggleBtn.disabled = true;
      const nextEnabled = !oidc.enabled;
      try {
        policy = await runWithReauth(ownerEmail, () =>
          api.put('/api/system/sign-in-policy', {
            oidc: { enabled: nextEnabled },
          }),
        );
        if (refreshSetupStatus) await refreshSetupStatus();
        notify('success', nextEnabled ? t('ui.settings.signIn.enabledNotice') : t('ui.settings.signIn.disabledNotice'));
        renderPolicy();
      } catch (err) {
        setOidcErr(err);
        syncOidcButtons();
      }
    });

    syncOidcButtons();

    contentHost.appendChild(
      el('section', { className: 'card form-stack', 'data-testid': 'signin-card-oidc' }, [
        el('div', { className: 'page-header' }, [
          el('div', null, [
            el('h2', { className: 'card-title', text: t('ui.settings.signIn.oidcTitle') }),
            el('p', { className: 'card-desc', text: t('ui.settings.signIn.oidcDesc') }),
          ]),
          el('div', { className: 'tag-list' }, [
            el('span', {
              className: oidc.enabled ? 'badge badge-success' : 'badge badge-neutral',
              'data-testid': 'signin-oidc-status',
              text: oidc.enabled ? t('ui.common.enabled') : t('ui.common.disabled'),
            }),
            el('span', {
              className: oidc.tested && !oidcDirty ? 'badge badge-info' : 'badge badge-warning',
              'data-testid': 'signin-oidc-tested',
              text: oidc.tested && !oidcDirty
                ? t('ui.settings.signIn.statusTested')
                : t('ui.settings.signIn.statusUntested'),
            }),
          ]),
        ]),
        oidcErr,
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'signin-oidc-issuer', text: t('ui.settings.signIn.issuerUrl') }),
            oidcIssuer,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'signin-oidc-client-id', text: t('ui.settings.signIn.oidcClientId') }),
            oidcClientId,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'signin-oidc-secret', text: t('ui.settings.signIn.oidcClientSecret') }),
            oidcSecret,
            el('p', {
              className: 'field-hint',
              text: oidc.secretSet
                ? t('ui.settings.signIn.secretStoredHint')
                : t('ui.settings.signIn.secretNeverShownHint'),
            }),
          ]),
        ]),
        el('div', { className: 'row-actions' }, [oidcSaveBtn, oidcTestBtn, oidcToggleBtn]),
        oidcEnableHint,
      ]),
    );
  }

  async function load() {
    setError(null);
    clearNode(contentHost);
    contentHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      policy = await api.get('/api/system/sign-in-policy');
      if (cancelled) return;
      accessDirty = false;
      oidcDirty = false;
      renderPolicy();
    } catch (err) {
      if (cancelled) return;
      clearNode(contentHost);
      setError(err);
    }
  }

  container.appendChild(
    el('section', { className: 'card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.settings.signIn.title') }),
          el('p', { className: 'card-desc', text: t('ui.settings.signIn.desc') }),
        ]),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
      ]),
      statusHost,
    ]),
  );
  container.appendChild(contentHost);

  void load();
  return () => { cancelled = true; };
}
