/**
 * Invite acceptance view (/invite).
 *
 * Security & P1 contract:
 *  - Collects token, invited email, and password; POSTs strictly `{ token, email, password }`.
 *  - If a token was passed in URL query or hash, reads it once into memory and immediately
 *    strips it from the URL and history via `history.replaceState` so tokens never remain
 *    in the address bar or browser history (P10 #4).
 */

import { el, renderBanner, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderAuthShell } from './chrome.js';

function consumeInviteTokenFromUrl(route) {
  let token = route.query.get('token') || '';
  if (!token && typeof window !== 'undefined' && window.location.hash) {
    const hashParams = new URLSearchParams(window.location.hash.replace(/^#/, ''));
    token = hashParams.get('token') || '';
  }
  if (typeof window !== 'undefined' && (window.location.search.includes('token=') || window.location.hash.includes('token='))) {
    try {
      window.history.replaceState({}, '', '/invite');
    } catch {
      /* ignore history API restriction */
    }
  }
  return token;
}

export function renderInviteView({ state, route, onChangeLocale, onNavigate }) {
  const initialToken = consumeInviteTokenFromUrl(route);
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
    value: initialToken,
    'data-testid': 'invite-token',
  });
  const emailInput = el('input', {
    id: 'invite-email',
    name: 'email',
    type: 'email',
    className: 'input',
    autocomplete: 'username',
    required: true,
    'data-testid': 'invite-email',
  });
  const passwordInput = el('input', {
    id: 'invite-password',
    name: 'password',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'invite-password',
  });
  const confirmInput = el('input', {
    id: 'invite-confirm',
    name: 'confirmPassword',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'invite-confirm',
  });

  const submitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary btn-block',
    'data-testid': 'invite-submit',
    text: t('ui.auth.acceptInviteBtn'),
  });

  const form = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      showError('');
      const token = tokenInput.value.trim();
      const email = emailInput.value.trim();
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

      submitBtn.disabled = true;
      try {
        // Matches P1 AcceptInvite { token, email, password } with deny_unknown_fields
        await api.post('/api/invites/accept', { token, email, password }, { notifyUnauthorized: false });
        tokenInput.value = '';
        emailInput.value = '';
        passwordInput.value = '';
        confirmInput.value = '';
        await onNavigate('/login?notice=invite-accepted');
      } catch (err) {
        showError(err instanceof ApiError ? err.message : String(err));
      } finally {
        submitBtn.disabled = false;
      }
    },
  }, [
    errorHost,
    el('div', { className: 'field' }, [
      el('label', { for: 'invite-token', text: t('ui.auth.inviteToken') }),
      tokenInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'invite-email', text: t('ui.auth.email') }),
      emailInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'invite-password', text: t('ui.auth.newPassword') }),
      passwordInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'invite-confirm', text: t('ui.auth.confirmPassword') }),
      confirmInput,
    ]),
    submitBtn,
  ]);

  return renderAuthShell({
    state,
    onChangeLocale,
    testId: 'view-invite',
    cardChildren: [
      el('h1', { text: t('ui.auth.inviteTitle') }),
      el('p', { className: 'auth-copy', text: t('ui.auth.inviteSubtitleLocal') }),
      form,
      el('p', { className: 'auth-footer-link' }, [
        el('a', { href: '/login', 'data-nav': 'true', text: t('ui.auth.backToSignIn') }),
      ]),
    ],
  });
}
