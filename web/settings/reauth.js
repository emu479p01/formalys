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
 * Resolves true if fresh sign-in succeeded, false if cancelled. An abort of `signal`
 * cancels it and closes the prompt.
 */
export function promptFreshSignIn(email, signal = null) {
  return new Promise((resolve) => {
    if (signal?.aborted) {
      resolve(false);
      return;
    }
    let settled = false;
    let abort = () => {};
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      signal?.removeEventListener('abort', abort);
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
    let busy = false;
    const confirmBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      'data-testid': 'reauth-submit',
      text: t('ui.auth.reauthConfirmBtn'),
      onClick: () => void submit(),
    });

    // One request at a time: Enter held down or pressed again adds no sign-in.
    async function submit() {
      if (busy || settled) return;
      busy = true;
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
        busy = false;
        confirmBtn.disabled = false;
      }
    }

    pwInput.addEventListener('keydown', (event) => {
      if (event.key !== 'Enter' || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) void submit();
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
    abort = () => {
      finish(false);
      closeModal('leave');
    };
    signal?.addEventListener('abort', abort);
    pwInput.focus();
  });
}

/**
 * Runs `action()`; if P1 replies with `reauth_required`, prompts for a fresh
 * password sign-in and retries `action()` once. After an abort of `signal` there is no
 * prompt and no retry: the first answer's error is thrown.
 */
export async function runWithReauth(email, action, { signal = null } = {}) {
  try {
    return await action();
  } catch (err) {
    if (!isReauthRequired(err) || !email) throw err;
    const ok = await promptFreshSignIn(email, signal);
    if (!ok || signal?.aborted) throw err;
    return action();
  }
}
