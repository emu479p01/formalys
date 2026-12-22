/**
 * Fresh password sign-in modal helper.
 * Used when a Master Admin mutation returns `reauth_required` from P1.
 */

import { el, clearNode, renderBanner, openModal } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

export function isReauthRequired(err) {
  return err instanceof ApiError && err.code === 'reauth_required';
}

/**
 * Prompts the signed-in user to confirm their password via POST /api/login.
 * Resolves true if fresh sign-in succeeded, false if cancelled.
 */
export function promptFreshSignIn(email) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      resolve(ok);
    };

    const errHost = el('div');
    const pwInput = el('input', {
      id: 'reauth-password',
      type: 'password',
      className: 'input',
      autocomplete: 'current-password',
      required: true,
      'data-testid': 'reauth-password',
    });

    let closeModal = () => {};
    const confirmBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      'data-testid': 'reauth-submit',
      text: t('ui.auth.reauthConfirmBtn'),
      onClick: async () => {
        clearNode(errHost);
        confirmBtn.disabled = true;
        try {
          await api.post(
            '/api/login',
            { email, password: pwInput.value },
            { notifyUnauthorized: false },
          );
          pwInput.value = '';
          finish(true);
          closeModal('done');
        } catch (err) {
          errHost.appendChild(
            renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
          );
        } finally {
          confirmBtn.disabled = false;
        }
      },
    });

    const body = el('div', { className: 'form-stack' }, [
      el('p', { className: 'card-desc', text: t('ui.auth.reauthDesc') }),
      errHost,
      el('div', { className: 'field' }, [
        el('label', { for: 'reauth-password', text: t('ui.auth.currentPassword') }),
        pwInput,
      ]),
    ]);

    closeModal = openModal({
      title: t('ui.auth.reauthTitle'),
      closeLabel: t('ui.common.close'),
      body,
      onClose: () => finish(false),
      footer: [
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.common.cancel'),
          onClick: () => {
            finish(false);
            closeModal('cancel');
          },
        }),
        confirmBtn,
      ],
    });
  });
}

/**
 * Runs `action()`; if P1 replies with `reauth_required`, prompts for a fresh
 * password sign-in and retries `action()` once.
 */
export async function runWithReauth(email, action) {
  try {
    return await action();
  } catch (err) {
    if (!isReauthRequired(err) || !email) throw err;
    const ok = await promptFreshSignIn(email);
    if (!ok) throw err;
    return action();
  }
}
