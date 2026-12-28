/**
 * My account screen (Identity v2):
 *  - Linked SSO identities (GET /api/account/identities)
 *  - Link an SSO identity after confirming password (POST /api/account/identities/link)
 *  - Unlink an identity (DELETE /api/account/identities/:id)
 *  - Change password (POST /api/account/change-password)
 */

import { el, clearNode, renderBanner, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { safeInternalRedirect } from '../core/router.js';

function providerDisplayName(provider) {
  if (provider === 'access') return t('ui.settings.signIn.accessTitle');
  if (provider === 'oidc') return t('ui.settings.signIn.oidcTitle');
  return String(provider || t('ui.common.unknown'));
}

export function mountMyAccountView(container, { state, notify, focusPassword = false }) {
  let cancelled = false;
  let identities = [];
  const signIn = state.setup?.signIn || { password: true, access: false, oidc: false };

  const idErrHost = el('div');
  const idListHost = el('div');
  const linkErrHost = el('div');

  const setIdErr = (err) => {
    clearNode(idErrHost);
    if (!err) return;
    idErrHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };
  const setLinkErr = (err) => {
    clearNode(linkErrHost);
    if (!err) return;
    linkErrHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };

  function renderIdentities() {
    clearNode(idListHost);
    if (identities.length === 0) {
      idListHost.appendChild(
        el('p', { className: 'muted-text', 'data-testid': 'account-identities-empty', text: t('ui.account.noLinkedIdentities') }),
      );
      return;
    }

    idListHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table', 'data-testid': 'account-identities-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.account.colProvider') }),
            el('th', { text: t('ui.auth.email') }),
            el('th', { text: t('ui.account.colIssuer') }),
            el('th', { text: t('ui.settings.users.colActions') }),
          ])),
          el('tbody', null, identities.map((item) => el('tr', { 'data-testid': `identity-row-${item.id}` }, [
            el('td', { 'data-label': t('ui.account.colProvider') }, el('strong', { text: providerDisplayName(item.provider) })),
            el('td', { 'data-label': t('ui.auth.email'), text: item.email || '—' }),
            el('td', { 'data-label': t('ui.account.colIssuer'), className: 'mono', text: item.issuer || '—' }),
            el('td', { 'data-label': t('ui.settings.users.colActions') }, [
              el('button', {
                type: 'button',
                className: 'btn btn-danger btn-sm',
                'data-testid': `btn-unlink-identity-${item.id}`,
                text: t('ui.account.unlinkBtn'),
                onClick: async () => {
                  const ok = await confirmDialog({
                    title: t('ui.account.unlinkBtn'),
                    message: t('ui.account.unlinkConfirm', { provider: providerDisplayName(item.provider) }),
                    confirmLabel: t('ui.account.unlinkBtn'),
                    cancelLabel: t('ui.common.cancel'),
                    danger: true,
                  });
                  if (!ok) return;
                  setIdErr(null);
                  try {
                    await api.delete(`/api/account/identities/${encodeURIComponent(item.id)}`);
                    notify('success', t('ui.account.unlinkedNotice'));
                    await loadIdentities();
                  } catch (err) {
                    setIdErr(err);
                  }
                },
              }),
            ]),
          ]))),
        ]),
      ]),
    );
  }

  async function loadIdentities() {
    setIdErr(null);
    clearNode(idListHost);
    idListHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get('/api/account/identities');
      if (cancelled) return;
      identities = Array.isArray(res?.identities) ? res.identities : [];
      renderIdentities();
    } catch (err) {
      if (cancelled) return;
      clearNode(idListHost);
      setIdErr(err);
    }
  }

  // Link new SSO identity form (requires password confirmation)
  const providerSel = el('select', {
    id: 'link-provider',
    className: 'select',
    'data-testid': 'link-provider-select',
  }, [
    el('option', { value: 'oidc', text: t('ui.settings.signIn.oidcTitle') }),
    el('option', { value: 'access', text: t('ui.settings.signIn.accessTitle') }),
  ]);
  if (signIn.access && !signIn.oidc) {
    providerSel.value = 'access';
  }

  const linkPasswordInput = el('input', {
    id: 'link-confirm-password',
    type: 'password',
    className: 'input',
    autocomplete: 'current-password',
    required: true,
    'data-testid': 'link-confirm-password',
  });
  const linkSubmitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary btn-sm',
    'data-testid': 'link-submit-btn',
    text: t('ui.account.linkStartBtn'),
  });

  const linkForm = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      setLinkErr(null);
      if (!linkPasswordInput.value) {
        setLinkErr(t('ui.auth.currentPassword'));
        linkPasswordInput.focus();
        return;
      }
      linkSubmitBtn.disabled = true;
      try {
        const provider = providerSel.value;
        // Matches P1 LinkBody { password, provider } with deny_unknown_fields
        const res = await api.post('/api/account/identities/link', {
          password: linkPasswordInput.value,
          provider,
        });
        linkPasswordInput.value = '';
        if (provider === 'oidc') {
          const next = safeInternalRedirect(res?.next, '/api/auth/oidc/start?link=1');
          window.location.assign(next);
          return;
        }
        // Complete Access linking immediately with empty object {}
        await api.post('/api/auth/access/session', {});
        notify('success', t('ui.account.linkedNotice'));
        await loadIdentities();
      } catch (err) {
        setLinkErr(err);
      } finally {
        linkSubmitBtn.disabled = false;
      }
    },
  }, [
    linkErrHost,
    el('div', { className: 'form-grid' }, [
      el('div', { className: 'field' }, [
        el('label', { for: 'link-provider', text: t('ui.account.colProvider') }),
        providerSel,
      ]),
      el('div', { className: 'field' }, [
        el('label', { for: 'link-confirm-password', text: t('ui.auth.currentPassword') }),
        linkPasswordInput,
      ]),
    ]),
    el('div', { className: 'row-actions' }, [linkSubmitBtn]),
  ]);

  // Change password card
  const cpErrorHost = el('div');
  const setCpErr = (msg) => {
    clearNode(cpErrorHost);
    if (msg) cpErrorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  const currentInput = el('input', {
    id: 'cp-current',
    type: 'password',
    className: 'input',
    autocomplete: 'current-password',
    required: true,
    'data-testid': 'cp-current',
  });
  const nextInput = el('input', {
    id: 'cp-next',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'cp-next',
  });
  const confirmInput = el('input', {
    id: 'cp-confirm',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    minlength: '12',
    required: true,
    'data-testid': 'cp-confirm',
  });
  const cpSubmitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary',
    'data-testid': 'cp-submit',
    text: t('ui.common.save'),
  });

  const markDirty = () => {
    const dirty = Boolean(currentInput.value || nextInput.value || confirmInput.value);
    state.scoped.setDirty({ app: '_settings', model: 'account', object: 'password' }, dirty, t('ui.auth.changePasswordTitle'));
  };
  currentInput.addEventListener('input', markDirty);
  nextInput.addEventListener('input', markDirty);
  confirmInput.addEventListener('input', markDirty);

  const cpForm = el('form', {
    className: 'form-stack panel-form',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      setCpErr('');
      if (nextInput.value.length < 12) {
        setCpErr(t('ui.auth.passwordTooShort'));
        return;
      }
      if (nextInput.value !== confirmInput.value) {
        setCpErr(t('ui.auth.passwordMismatch'));
        return;
      }
      cpSubmitBtn.disabled = true;
      try {
        await api.post('/api/account/change-password', {
          currentPassword: currentInput.value,
          newPassword: nextInput.value,
        });
        currentInput.value = '';
        nextInput.value = '';
        confirmInput.value = '';
        state.scoped.clearDirtyFor({ app: '_settings', model: 'account', object: 'password' });
        notify('success', t('ui.auth.changePasswordSaved'));
      } catch (err) {
        setCpErr(err instanceof ApiError ? err.message : String(err));
      } finally {
        cpSubmitBtn.disabled = false;
      }
    },
  }, [
    cpErrorHost,
    el('div', { className: 'field' }, [
      el('label', { for: 'cp-current', text: t('ui.auth.currentPassword') }),
      currentInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'cp-next', text: t('ui.auth.newPassword') }),
      nextInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'cp-confirm', text: t('ui.auth.confirmPassword') }),
      confirmInput,
    ]),
    el('div', { className: 'row-actions' }, [cpSubmitBtn]),
  ]);

  const identitiesCard = el('section', { className: 'card panel form-stack', 'data-testid': 'account-identities-card' }, [
    el('div', { className: 'panel-head' }, [
      el('div', null, [
        el('h2', { className: 'card-title', text: t('ui.account.identitiesTitle') }),
        el('p', { className: 'card-desc', text: t('ui.account.identitiesDesc') }),
      ]),
      el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: loadIdentities }),
    ]),
    idErrHost,
    idListHost,
    el('hr', { className: 'section-divider' }),
    el('h3', { className: 'card-title', text: t('ui.account.linkTitle') }),
    el('p', { className: 'card-desc', text: t('ui.account.linkDesc') }),
    linkForm,
  ]);

  const passwordCard = el('section', { className: 'card panel', 'data-testid': 'view-change-password' }, [
    el('h2', { className: 'card-title', text: t('ui.auth.changePasswordTitle') }),
    el('p', { className: 'card-desc', text: t('ui.auth.changePasswordSubtitle') }),
    cpForm,
  ]);

  const cards = focusPassword ? [passwordCard, identitiesCard] : [identitiesCard, passwordCard];

  container.appendChild(
    el('div', { 'data-testid': 'view-my-account' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('p', { className: 'page-eyebrow', text: t('ui.nav.myAccount') }),
          el('h1', { className: 'page-title', text: t('ui.account.title') }),
          el('p', { className: 'page-subtitle', text: t('ui.account.subtitle') }),
        ]),
      ]),
      el('div', { className: 'panel-grid panel-grid-wide' }, cards),
    ]),
  );

  void loadIdentities();
  return () => {
    cancelled = true;
    state.scoped.clearDirtyFor({ app: '_settings', model: 'account', object: 'password' });
  };
}
