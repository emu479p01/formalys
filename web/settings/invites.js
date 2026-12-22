/**
 * System Settings -> Invites (Identity v2 + P10 #4, #19).
 *
 * - POST /api/invites with strictly `{ email }` (matches P1 InviteBody with deny_unknown_fields).
 * - Displays the one-time token ONLY in the page (never puts the token in a URL).
 * - Loads pending and accepted invitations from GET /api/invites.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';

function formatInviteExpiry(raw) {
  if (!raw) return '—';
  const ms = typeof raw === 'number' ? (raw > 1e12 ? raw : raw * 1000) : Date.parse(raw);
  if (Number.isNaN(ms)) return String(raw);
  return new Date(ms).toLocaleDateString();
}

export function mountInvitesSection(container, { notify }) {
  let cancelled = false;
  const formErrorHost = el('div');
  const issuedHost = el('div');
  const listErrorHost = el('div');
  const recentHost = el('div');
  let invites = [];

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

  function renderInvites() {
    clearNode(recentHost);
    if (invites.length === 0) {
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
          el('tbody', null, invites.map((inv) => {
            const accepted = Boolean(inv.accepted);
            const expired = !accepted && typeof inv.expiresAt === 'number' && (inv.expiresAt * 1000) <= Date.now();
            const statusText = accepted
              ? t('ui.settings.invites.statusAccepted')
              : expired
                ? t('ui.settings.invites.statusExpired')
                : t('ui.settings.invites.statusIssued');
            const badgeClass = accepted ? 'badge badge-success' : expired ? 'badge badge-neutral' : 'badge badge-info';
            return el('tr', null, [
              el('td', { 'data-label': t('ui.settings.invites.colEmail'), text: inv.email }),
              el('td', { 'data-label': t('ui.settings.invites.colStatus') }, [
                el('span', { className: badgeClass, text: statusText }),
                inv.expiresAt && !accepted
                  ? el('span', { className: 'muted-text', text: ` · ${formatInviteExpiry(inv.expiresAt)}` })
                  : null,
              ]),
            ]);
          })),
        ]),
      ]),
    );
  }

  async function loadInvites() {
    clearNode(listErrorHost);
    try {
      const res = await api.get('/api/invites');
      if (cancelled) return;
      invites = Array.isArray(res?.data) ? res.data : [];
      renderInvites();
    } catch (err) {
      if (cancelled) return;
      if (err instanceof ApiError && err.status === 404) {
        renderInvites();
        return;
      }
      listErrorHost.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
      renderInvites();
    }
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
        invites.unshift({ email: res?.email || email, accepted: false });
        renderInvites();
        void loadInvites();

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
      listErrorHost,
      recentHost,
    ]),
  );

  renderInvites();
  void loadInvites();
  return () => { cancelled = true; };
}
