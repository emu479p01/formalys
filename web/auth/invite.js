/**
 * Invite acceptance view (/invite?token=...).
 */

import { el, renderBanner, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderAuthShell } from './chrome.js';

export function renderInviteView({ state, route, onChangeLocale, onNavigate }) {
  const mode = state.setup?.mode || 'local';
  const isLocal = mode === 'local';
  const errorHost = el('div');

  const showError = (msg) => {
    clearNode(errorHost);
    if (msg) errorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  const tokenInput = el('input', {
    id: 'invite-token',
    name: 'token',
    type: 'text',
    className: 'input mono',
    autocomplete: 'off',
    required: true,
    value: route.query.get('token') || '',
    'data-testid': 'invite-token',
  });
  const displayNameInput = el('input', {
    id: 'invite-display-name',
    name: 'displayName',
    type: 'text',
    className: 'input',
    autocomplete: 'name',
    'data-testid': 'invite-display-name',
  });
  const passwordInput = el('input', {
    id: 'invite-password',
    name: 'password',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: isLocal,
    'data-testid': 'invite-password',
  });
  const confirmInput = el('input', {
    id: 'invite-confirm',
    name: 'confirmPassword',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: isLocal,
    'data-testid': 'invite-confirm',
  });

  const submitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary btn-block',
    'data-testid': 'invite-submit',
    text: t('ui.auth.acceptInviteBtn'),
  });

  const fields = [
    errorHost,
    el('div', { className: 'field' }, [
      el('label', { for: 'invite-token', text: t('ui.auth.inviteToken') }),
      tokenInput,
    ]),
  ];

  if (isLocal) {
    fields.push(
      el('div', { className: 'field' }, [
        el('label', { for: 'invite-display-name', text: t('ui.auth.displayName') }),
        displayNameInput,
      ]),
      el('div', { className: 'field' }, [
        el('label', { for: 'invite-password', text: t('ui.auth.newPassword') }),
        passwordInput,
      ]),
      el('div', { className: 'field' }, [
        el('label', { for: 'invite-confirm', text: t('ui.auth.confirmPassword') }),
        confirmInput,
      ]),
    );
  }

  fields.push(submitBtn);

  const form = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      showError('');
      const token = tokenInput.value.trim();
      const body = { token };
      if (isLocal) {
        const password = passwordInput.value;
        if (password.length < 12) {
          showError(t('ui.auth.passwordTooShort'));
          passwordInput.focus();
          return;
        }
        if (password !== confirmInput.value) {
          showError(t('ui.auth.passwordMismatch'));
          confirmInput.focus();
          return;
        }
        body.password = password;
        if (displayNameInput.value.trim()) {
          body.displayName = displayNameInput.value.trim();
        }
      }
      submitBtn.disabled = true;
      try {
        await api.post('/api/invites/accept', body, { notifyUnauthorized: false });
        tokenInput.value = '';
        passwordInput.value = '';
        confirmInput.value = '';
        await onNavigate('/login?notice=invite-accepted');
      } catch (err) {
        showError(err instanceof ApiError ? err.message : String(err));
      } finally {
        submitBtn.disabled = false;
      }
    },
  }, fields);

  return renderAuthShell({
    state,
    onChangeLocale,
    testId: 'view-invite',
    cardChildren: [
      el('h1', { text: t('ui.auth.inviteTitle') }),
      el('p', {
        className: 'auth-copy',
        text: isLocal ? t('ui.auth.inviteSubtitleLocal') : t('ui.auth.inviteSubtitleSso'),
      }),
      form,
      el('p', { className: 'auth-footer-link' }, [
        el('a', { href: '/login', 'data-nav': 'true', text: t('ui.auth.backToSignIn') }),
      ]),
    ],
  });
}
