/**
 * System Settings -> Invites.
 * Calls POST /api/invites and GET /api/invites, displaying real server errors if missing.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

export function mountInvitesSection(container, { notify }) {
  let cancelled = false;
  const formErrorHost = el('div');
  const issuedHost = el('div');
  const listErrorHost = el('div');
  const listHost = el('div');

  const emailInput = el('input', {
    id: 'invite-create-email',
    type: 'email',
    className: 'input',
    required: true,
    placeholder: 'member@example.test',
    'data-testid': 'invite-create-email',
  });
  const displayNameInput = el('input', {
    id: 'invite-create-name',
    type: 'text',
    className: 'input',
    'data-testid': 'invite-create-name',
  });
  const sendBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary',
    'data-testid': 'invite-create-submit',
    text: t('ui.settings.invites.send'),
  });

  async function loadInvites() {
    clearNode(listErrorHost);
    clearNode(listHost);
    listHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get('/api/invites');
      if (cancelled) return;
      clearNode(listHost);
      const items = Array.isArray(res?.data) ? res.data : Array.isArray(res) ? res : [];
      if (items.length === 0) {
        listHost.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.invites.empty') }));
        return;
      }
      listHost.appendChild(
        el('div', { className: 'table-scroll' }, [
          el('table', { className: 'data-table', 'data-testid': 'invites-table' }, [
            el('thead', null, el('tr', null, [
              el('th', { text: t('ui.settings.invites.colEmail') }),
              el('th', { text: t('ui.settings.invites.colExpires') }),
              el('th', { text: t('ui.settings.invites.colStatus') }),
            ])),
            el('tbody', null, items.map((inv) => el('tr', null, [
              el('td', { text: inv.email || '—' }),
              el('td', { className: 'mono', text: inv.expiresAt || '—' }),
              el('td', null, el('span', { className: 'badge badge-neutral', text: inv.status || t('ui.common.active') })),
            ]))),
          ]),
        ]),
      );
    } catch (err) {
      if (cancelled) return;
      clearNode(listHost);
      listErrorHost.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
    }
  }

  const createForm = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      clearNode(formErrorHost);
      clearNode(issuedHost);
      sendBtn.disabled = true;
      try {
        const body = { email: emailInput.value.trim() };
        if (displayNameInput.value.trim()) body.displayName = displayNameInput.value.trim();
        const res = await api.post('/api/invites', body);
        emailInput.value = '';
        displayNameInput.value = '';
        const inviteUrl =
          res?.url ||
          (res?.token ? `${window.location.origin}/invite?token=${encodeURIComponent(res.token)}` : null);
        if (inviteUrl || res?.token) {
          issuedHost.appendChild(
            el('div', { className: 'banner banner-warning', role: 'status', 'data-testid': 'invite-issued-box' }, [
              el('div', { className: 'banner-body' }, [
                el('strong', { text: t('ui.settings.invites.createdTitle') }),
                el('code', { className: 'secret-box', text: inviteUrl || res.token }),
              ]),
            ]),
          );
        } else {
          notify('success', t('ui.settings.invites.send'));
        }
        await loadInvites();
      } catch (err) {
        formErrorHost.appendChild(
          renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
      } finally {
        sendBtn.disabled = false;
      }
    },
  }, [
    formErrorHost,
    issuedHost,
    el('div', { className: 'form-grid' }, [
      el('div', { className: 'field' }, [
        el('label', { for: 'invite-create-email', text: t('ui.auth.email') }),
        emailInput,
      ]),
      el('div', { className: 'field' }, [
        el('label', { for: 'invite-create-name', text: t('ui.auth.displayName') }),
        displayNameInput,
      ]),
    ]),
    el('div', { className: 'row-actions' }, [sendBtn]),
  ]);

  container.appendChild(
    el('section', { className: 'card' }, [
      el('h2', { className: 'card-title', text: t('ui.settings.invites.title') }),
      el('p', { className: 'card-desc', text: t('ui.settings.invites.desc') }),
      createForm,
    ]),
  );

  container.appendChild(
    el('section', { className: 'card' }, [
      el('div', { className: 'page-header' }, [
        el('h2', { className: 'card-title', text: t('ui.settings.invites.pendingTitle') }),
        el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: loadInvites }),
      ]),
      listErrorHost,
      listHost,
    ]),
  );

  void loadInvites();
  return () => { cancelled = true; };
}
