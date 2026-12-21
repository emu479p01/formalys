/**
 * Initial Master Admin setup screen (local one-time code claim, or SSO pending claim).
 */

import { el, renderBanner, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderAuthShell } from './chrome.js';

export function renderSetupView({ state, route, onChangeLocale, onSetupComplete, onSignedIn, onNavigate }) {
  const mode = state.setup?.mode || 'local';
  const errorHost = el('div');

  const showError = (msg) => {
    clearNode(errorHost);
    if (msg) errorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  if (mode === 'access' || mode === 'oidc') {
    const busyRef = { busy: false };
    const claimBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary btn-block',
      'data-testid': mode === 'access' ? 'btn-claim-access' : 'btn-claim-oidc',
      text: mode === 'access' ? t('ui.auth.continueAccess') : t('ui.auth.continueOidc'),
      onClick: async () => {
        if (busyRef.busy) return;
        showError('');
        if (mode === 'oidc') {
          const redirect = route.query.get('redirect');
          const url = redirect
            ? `/api/auth/oidc/start?redirect=${encodeURIComponent(redirect)}`
            : '/api/auth/oidc/start';
          window.location.assign(url);
          return;
        }
        busyRef.busy = true;
        claimBtn.disabled = true;
        try {
          await api.post('/api/auth/access/session', {}, { notifyUnauthorized: false });
          await onSignedIn(route.query.get('redirect'));
        } catch (err) {
          showError(err instanceof ApiError ? err.message : String(err));
        } finally {
          busyRef.busy = false;
          claimBtn.disabled = false;
        }
      },
    });

    return renderAuthShell({
      state,
      onChangeLocale,
      testId: 'view-setup',
      cardChildren: [
        el('p', { className: 'page-eyebrow', text: mode.toUpperCase() }),
        el('h1', { text: t('ui.auth.setupTitle') }),
        el('p', { className: 'auth-copy', text: t('ui.auth.setupSsoSubtitle') }),
        errorHost,
        claimBtn,
      ],
    });
  }

  // Local mode setup form
  const codeInput = el('input', {
    id: 'setup-code',
    name: 'code',
    type: 'text',
    className: 'input mono',
    autocomplete: 'one-time-code',
    required: true,
    'data-testid': 'setup-code',
  });
  const emailInput = el('input', {
    id: 'setup-email',
    name: 'email',
    type: 'email',
    className: 'input',
    autocomplete: 'username',
    required: true,
    'data-testid': 'setup-email',
  });
  const displayNameInput = el('input', {
    id: 'setup-display-name',
    name: 'displayName',
    type: 'text',
    className: 'input',
    autocomplete: 'name',
    'data-testid': 'setup-display-name',
  });
  const passwordInput = el('input', {
    id: 'setup-password',
    name: 'password',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'setup-password',
  });
  const confirmInput = el('input', {
    id: 'setup-confirm',
    name: 'confirmPassword',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'setup-confirm',
  });

  const submitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary btn-block',
    'data-testid': 'setup-submit',
    text: t('ui.auth.completeSetup'),
  });

  const form = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      showError('');
      const code = codeInput.value.trim();
      const email = emailInput.value.trim();
      const displayName = displayNameInput.value.trim();
      const password = passwordInput.value;
      const confirm = confirmInput.value;

      if (password.length < 12) {
        showError(t('ui.auth.passwordTooShort'));
        passwordInput.focus();
        return;
      }
      if (password !== confirm) {
        showError(t('ui.auth.passwordMismatch'));
        confirmInput.focus();
        return;
      }

      submitBtn.disabled = true;
      try {
        const body = { code, email, password };
        if (displayName) body.displayName = displayName;
        await api.post('/api/setup/complete', body, { notifyUnauthorized: false });
        codeInput.value = '';
        passwordInput.value = '';
        confirmInput.value = '';
        await onSetupComplete();
      } catch (err) {
        showError(err instanceof ApiError ? err.message : String(err));
      } finally {
        submitBtn.disabled = false;
      }
    },
  }, [
    errorHost,
    el('div', { className: 'field' }, [
      el('label', { for: 'setup-code', text: t('ui.auth.setupCode') }),
      codeInput,
      el('p', { className: 'field-hint', text: t('ui.auth.setupCodeHint') }),
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'setup-email', text: t('ui.auth.email') }),
      emailInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'setup-display-name', text: t('ui.auth.displayName') }),
      displayNameInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'setup-password', text: t('ui.auth.newPassword') }),
      passwordInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'setup-confirm', text: t('ui.auth.confirmPassword') }),
      confirmInput,
    ]),
    submitBtn,
  ]);

  return renderAuthShell({
    state,
    onChangeLocale,
    testId: 'view-setup',
    cardChildren: [
      el('h1', { text: t('ui.auth.setupTitle') }),
      el('p', { className: 'auth-copy', text: t('ui.auth.setupSubtitle') }),
      form,
    ],
  });
}
