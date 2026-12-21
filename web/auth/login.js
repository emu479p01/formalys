/**
 * Sign-in, signed-out, and session-expired views.
 * Enforces one configured sign-in mode (local, access, or oidc) with no local fallback in SSO modes.
 */

import { el, renderBanner, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderAuthShell } from './chrome.js';

export function renderLoginView({ state, route, variant = 'login', onChangeLocale, onSignedIn, onNavigate }) {
  const mode = state.setup?.mode || 'local';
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
    if (!isExpired && mode === 'access') {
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

  const cardChildren = [
    el('h1', { text: t('ui.auth.loginTitle') }),
  ];

  if (mode === 'access') {
    const accessBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary btn-block',
      'data-testid': 'btn-login-access',
      text: t('ui.auth.continueAccess'),
      onClick: async () => {
        showError('');
        accessBtn.disabled = true;
        try {
          await api.post('/api/auth/access/session', {}, { notifyUnauthorized: false });
          await onSignedIn(route.query.get('redirect'));
        } catch (err) {
          showError(err instanceof ApiError ? err.message : String(err));
        } finally {
          accessBtn.disabled = false;
        }
      },
    });

    cardChildren.push(
      el('p', { className: 'auth-copy', text: t('ui.auth.loginSubtitleAccess') }),
      noticeHost,
      errorHost,
      accessBtn,
    );
  } else if (mode === 'oidc') {
    const oidcBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary btn-block',
      'data-testid': 'btn-login-oidc',
      text: t('ui.auth.continueOidc'),
      onClick: () => {
        const redirect = route.query.get('redirect');
        const target = redirect
          ? `/api/auth/oidc/start?redirect=${encodeURIComponent(redirect)}`
          : '/api/auth/oidc/start';
        window.location.assign(target);
      },
    });

    cardChildren.push(
      el('p', { className: 'auth-copy', text: t('ui.auth.loginSubtitleOidc') }),
      noticeHost,
      errorHost,
      oidcBtn,
    );
  } else {
    // Local mode: email + password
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

    cardChildren.push(
      el('p', { className: 'auth-copy', text: t('ui.auth.loginSubtitleLocal') }),
      noticeHost,
      errorHost,
      form,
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
