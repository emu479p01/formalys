/**
 * Sign-in, signed-out, and session-expired views (Identity v2).
 *
 * - Email + password sign-in is ALWAYS available in 1.0.0.
 * - "Continue with Cloudflare" appears only when `signIn.access` is true.
 * - "Sign in with SSO" appears only when `signIn.oidc` is true.
 * - Unlinked SSO identities receive a clear message to sign in with password
 *   and link their identity, without revealing whether an account exists.
 */

import { el, renderBanner, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderAuthShell } from './chrome.js';

export function renderLoginView({ state, route, variant = 'login', onChangeLocale, onSignedIn, onNavigate }) {
  const signIn = state.setup?.signIn || { password: true, access: false, oidc: false };
  const showAccess = signIn.access === true;
  const showOidc = signIn.oidc === true;
  const errorHost = el('div');
  const noticeHost = el('div');

  const showError = (msg) => {
    clearNode(errorHost);
    if (msg) errorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  if (route.query.get('notice') === 'setup-complete') {
    noticeHost.appendChild(renderBanner({ type: 'success', text: t('ui.auth.setupDoneNotice') }));
  } else if (route.query.get('notice') === 'invite-accepted') {
    noticeHost.appendChild(renderBanner({ type: 'success', text: t('ui.auth.inviteAccepted') }));
  }

  if (route.query.get('error') === 'sso_unlinked') {
    showError(t('ui.auth.ssoUnlinkedMessage'));
  }

  // Dedicated signed-out and expired states require explicit sign-in action
  if (variant === 'signed-out' || variant === 'expired') {
    const isExpired = variant === 'expired';
    const children = [
      el('h1', { text: isExpired ? t('ui.auth.expiredTitle') : t('ui.auth.signedOutTitle') }),
      el('p', {
        className: 'auth-copy',
        text: isExpired ? t('ui.auth.expiredBody') : t('ui.auth.signedOutBody'),
      }),
    ];
    if (!isExpired && showAccess) {
      children.push(renderBanner({ type: 'info', text: t('ui.auth.signedOutAccessNote') }));
    }
    children.push(
      el('button', {
        type: 'button',
        className: 'btn btn-primary btn-block',
        'data-testid': 'btn-return-sign-in',
        text: t('ui.auth.returnToSignIn'),
        onClick: () => onNavigate('/login'),
      }),
    );

    return renderAuthShell({
      state,
      onChangeLocale,
      testId: isExpired ? 'view-expired' : 'view-signed-out',
      cardChildren: children,
    });
  }

  // Email + password form (always available in 1.0.0)
  const emailInput = el('input', {
    id: 'login-email',
    name: 'email',
    type: 'email',
    className: 'input',
    autocomplete: 'username',
    required: true,
    'data-testid': 'login-email',
  });
  const passwordInput = el('input', {
    id: 'login-password',
    name: 'password',
    type: 'password',
    className: 'input',
    autocomplete: 'current-password',
    required: true,
    'data-testid': 'login-password',
  });
  const toggleBtn = el('button', {
    type: 'button',
    className: 'btn btn-quiet btn-sm',
    'aria-pressed': 'false',
    text: t('ui.common.show'),
    onClick: () => {
      const showing = passwordInput.type === 'text';
      passwordInput.type = showing ? 'password' : 'text';
      toggleBtn.setAttribute('aria-pressed', String(!showing));
      toggleBtn.textContent = showing ? t('ui.common.show') : t('ui.common.hide');
    },
  });
  const submitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary btn-block',
    'data-testid': 'login-submit',
    text: t('ui.auth.signIn'),
  });

  const form = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      showError('');
      submitBtn.disabled = true;
      try {
        await api.post(
          '/api/login',
          { email: emailInput.value.trim(), password: passwordInput.value },
          { notifyUnauthorized: false },
        );
        passwordInput.value = '';
        await onSignedIn(route.query.get('redirect'));
      } catch (err) {
        showError(err instanceof ApiError ? err.message : String(err));
      } finally {
        submitBtn.disabled = false;
      }
    },
  }, [
    el('div', { className: 'field' }, [
      el('label', { for: 'login-email', text: t('ui.auth.email') }),
      emailInput,
    ]),
    el('div', { className: 'field' }, [
      el('div', { className: 'field-label-row' }, [
        el('label', { for: 'login-password', text: t('ui.auth.password') }),
        toggleBtn,
      ]),
      passwordInput,
    ]),
    submitBtn,
  ]);

  const cardChildren = [
    el('h1', { text: t('ui.auth.loginTitle') }),
    el('p', { className: 'auth-copy', text: t('ui.auth.loginSubtitleLocal') }),
    noticeHost,
    errorHost,
    form,
  ];

  // Optional SSO buttons: shown ONLY when enabled in GET /api/setup/status -> signIn
  if (showAccess || showOidc) {
    const ssoButtons = [];
    if (showAccess) {
      const accessBtn = el('button', {
        type: 'button',
        className: 'btn btn-block',
        'data-testid': 'btn-login-access',
        text: t('ui.auth.continueAccess'),
        onClick: async () => {
          showError('');
          accessBtn.disabled = true;
          try {
            await api.post('/api/auth/access/session', {}, { notifyUnauthorized: false });
            await onSignedIn(route.query.get('redirect'));
          } catch (err) {
            if (err instanceof ApiError && err.code === 'sso_unlinked') {
              showError(t('ui.auth.ssoUnlinkedMessage'));
            } else {
              showError(err instanceof ApiError ? err.message : String(err));
            }
          } finally {
            accessBtn.disabled = false;
          }
        },
      });
      ssoButtons.push(accessBtn);
    }

    if (showOidc) {
      const oidcBtn = el('button', {
        type: 'button',
        className: 'btn btn-block',
        'data-testid': 'btn-login-oidc',
        text: t('ui.auth.continueOidc'),
        onClick: () => {
          // Do not forward raw redirect query (P10 #24)
          window.location.assign('/api/auth/oidc/start');
        },
      });
      ssoButtons.push(oidcBtn);
    }

    cardChildren.push(
      el('div', { className: 'auth-divider', role: 'separator' }, [
        el('span', { text: t('ui.auth.orContinueWith') }),
      ]),
      el('div', { className: 'form-stack', 'data-testid': 'login-sso-options' }, ssoButtons),
    );
  }

  cardChildren.push(
    el('p', { className: 'auth-footer-link' }, [
      `${t('ui.auth.haveInvite')} `,
      el('a', {
        href: '/invite',
        'data-nav': 'true',
        'data-testid': 'link-accept-invite',
        text: t('ui.auth.acceptInviteLink'),
      }),
    ]),
  );

  return renderAuthShell({
    state,
    onChangeLocale,
    testId: 'view-login',
    cardChildren,
  });
}
