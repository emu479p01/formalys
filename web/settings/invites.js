/**
 * System Settings -> Invites (Identity v2 + P10 #4, #19).
 *
 * - POST /api/invites with strictly `{ email }` (matches P1 InviteBody with deny_unknown_fields).
 * - Displays the one-time token ONLY in the page (never puts the token in a URL).
 * - Does not call undocumented GET /api/invites; shows invitations created in this session.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

export function mountInvitesSection(container, { notify }) {
  const formErrorHost = el('div');
  const issuedHost = el('div');
  const recentHost = el('div');
  const sessionInvites = [];

  const emailInput = el('input', {
    id: 'invite-create-email',
    type: 'email',
    className: 'input',
    required: true,
    placeholder: t('ui.settings.invites.emailPlaceholder'),
    'data-testid': 'invite-create-email',
  });
  const sendBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary',
    'data-testid': 'invite-create-submit',
    text: t('ui.settings.invites.send'),
  });

  function renderSessionInvites() {
    clearNode(recentHost);
    if (sessionInvites.length === 0) {
      recentHost.appendChild(el('p', { className: 'muted-text', text: t('ui.settings.invites.sessionEmpty') }));
      return;
    }
    recentHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table', 'data-testid': 'invites-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.settings.invites.colEmail') }),
            el('th', { text: t('ui.settings.invites.colStatus') }),
          ])),
          el('tbody', null, sessionInvites.map((inv) => el('tr', null, [
            el('td', { 'data-label': t('ui.settings.invites.colEmail'), text: inv.email }),
            el('td', { 'data-label': t('ui.settings.invites.colStatus') }, el('span', { className: 'badge badge-info', text: t('ui.settings.invites.statusIssued') })),
          ]))),
        ]),
      ]),
    );
  }

  const createForm = el('form', {
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      clearNode(formErrorHost);
      clearNode(issuedHost);
      const email = emailInput.value.trim();
      sendBtn.disabled = true;
      try {
        // Matches P1 InviteBody { email } with deny_unknown_fields
        const res = await api.post('/api/invites', { email });
        emailInput.value = '';
        sessionInvites.unshift({ email: res?.email || email });
        renderSessionInvites();

        if (res?.token) {
          const invitePageUrl = `${window.location.origin}/invite`;
          const copyBtn = navigator.clipboard?.writeText
            ? el('button', {
                type: 'button',
                className: 'btn btn-sm',
                'data-testid': 'btn-copy-invite-token',
                text: t('ui.settings.invites.copyToken'),
                onClick: async () => {
                  try {
                    await navigator.clipboard.writeText(res.token);
                    notify('success', t('ui.settings.invites.tokenCopied'));
                  } catch {
                    /* clipboard denied */
                  }
                },
              })
            : null;

          // Show the one-time token directly in the page — NEVER in a URL (P10 #4)
          issuedHost.appendChild(
            el('div', { className: 'banner banner-warning', role: 'status', 'data-testid': 'invite-issued-box' }, [
              el('div', { className: 'banner-body' }, [
                el('strong', { text: t('ui.settings.invites.createdTitle') }),
                el('p', {
                  className: 'field-hint',
                  text: t('ui.settings.invites.shareInstructions', { url: invitePageUrl }),
                }),
                el('code', { className: 'secret-box', 'data-testid': 'invite-issued-token', text: res.token }),
                copyBtn ? el('div', { className: 'row-actions' }, [copyBtn]) : null,
              ]),
            ]),
          );
        } else {
          notify('success', t('ui.settings.invites.send'));
        }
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
    el('div', { className: 'field' }, [
      el('label', { for: 'invite-create-email', text: t('ui.auth.email') }),
      emailInput,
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
      el('h2', { className: 'card-title', text: t('ui.settings.invites.sessionTitle') }),
      recentHost,
    ]),
  );

  renderSessionInvites();
}
