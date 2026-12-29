/**
 * System Settings -> View Tokens (/settings/view-tokens, Master Admin only).
 * Uses GET and POST /api/system/view-tokens and POST /api/system/view-tokens/{id}/revoke.
 * The secret of a new token lives only in the dialog that shows it: never in state, the
 * URL, browser storage, the console or a later request.
 */

import { el, clearNode, renderBanner, confirmDialog, openModal, announce, actionBar, sectionIntro } from '../core/dom.js';
import { t, getLocale } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';
import { formatDateLocale } from '../work/format.js';

const MAX_VIEWS = 100;
const DAY_MS = 86400000;
const URL_TOKENS = '/api/system/view-tokens';
const STATUS_KEYS = {
  active: 'ui.settings.viewTokens.active',
  expired: 'ui.settings.viewTokens.expired',
  revoked: 'ui.settings.viewTokens.revoked',
};

export function tokenStatus(token, now = Date.now()) {
  if (token?.revokedAt) return 'revoked';
  if (token?.enabled === false || (token?.expiresAt && Date.parse(token.expiresAt) <= now)) {
    return 'expired';
  }
  return 'active';
}

const isoSeconds = (date) => `${date.toISOString().slice(0, 19)}Z`;

/** `YYYY-MM-DD` of a time in this person's time zone. */
function localDay(time) {
  const d = new Date(time);
  const two = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/**
 * What to send as `expiresAt`: ISO UTC, `null` for no expiry, `undefined` when the chosen
 * date is missing, not a date or in the past. A date means the end of that day here.
 */
export function expiryValue(choice, dateText, now = Date.now()) {
  if (choice === 'none') return null;
  if (choice !== 'date') return isoSeconds(new Date(now + Number(choice) * DAY_MS));
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(dateText ?? ''));
  if (!match) return undefined;
  const end = new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]), 23, 59, 59);
  if (localDay(end.getTime()) !== match[0] || end.getTime() <= now) return undefined;
  return isoSeconds(end);
}

function formatDate(iso, emptyKey) {
  const time = Date.parse(iso ?? '');
  return Number.isNaN(time) ? t(emptyKey) : formatDateLocale(iso, getLocale(), true);
}

const errorText = (err) => (err instanceof ApiError ? err.message : String(err));

export function mountViewTokensSection(container, { state, notify }) {
  if (!state.user?.isMasterAdmin) {
    container.appendChild(
      el('section', { className: 'card', 'data-testid': 'tokens-owner-only' }, [
        renderBanner({ type: 'info', text: t('ui.settings.viewTokens.ownerOnly') }),
      ]),
    );
    return () => {};
  }

  let cancelled = false;
  let listRequest = 0;
  let revoking = false;
  let creating = false;
  // While a secret is on screen: asks before the page may go. Resolves to the answer.
  let secretLeave = null;
  // Ends a password prompt that belongs to this section.
  const left = new AbortController();
  const dialogs = new Set();
  const email = state.user.email || '';
  const views = Array.isArray(state.meta?.views) ? state.meta.views : [];
  const apps = Array.isArray(state.meta?.apps) ? state.meta.apps : [];
  const viewLabel = (name) => views.find((v) => v.name === name)?.label || name;
  const appLabel = (name) => apps.find((a) => a.name === name)?.label || name || '';

  const noticeHost = el('div');
  const listHost = el('div');

  /** A dialog that is closed when the section is left. */
  function dialog({ onClose, ...options }) {
    let close = () => {};
    close = openModal({
      closeLabel: t('ui.common.close'),
      ...options,
      onClose: (reason) => {
        dialogs.delete(close);
        onClose?.(reason);
      },
    });
    dialogs.add(close);
    return close;
  }

  function button(key, testid, onClick, className = 'btn', extra = {}) {
    return el('button', {
      type: 'button', className, 'data-testid': testid, text: t(key), onClick, ...extra,
    });
  }

  function setNotice(type, text, testid = 'tokens-notice') {
    clearNode(noticeHost);
    if (!text) return;
    noticeHost.appendChild(el('div', { 'data-testid': testid }, [renderBanner({ type, text })]));
  }

  async function load() {
    const request = ++listRequest;
    clearNode(listHost);
    listHost.appendChild(el('p', { className: 'muted-text', 'data-testid': 'tokens-loading', text: t('ui.common.loading') }));
    try {
      const res = await api.get(URL_TOKENS);
      if (cancelled || request !== listRequest) return;
      renderList(Array.isArray(res?.data) ? res.data : []);
    } catch (err) {
      if (cancelled || request !== listRequest) return;
      clearNode(listHost);
      listHost.appendChild(el('div', { 'data-testid': 'tokens-error' }, [
        renderBanner({
          type: 'error',
          text: errorText(err),
          actions: [button('ui.common.retry', 'btn-tokens-retry', () => load(), 'btn btn-sm')],
        }),
      ]));
    }
  }

  function renderList(tokens) {
    clearNode(listHost);
    if (tokens.length === 0) {
      listHost.appendChild(el('p', { className: 'muted-text', 'data-testid': 'tokens-empty', text: t('ui.settings.viewTokens.empty') }));
      return;
    }
    const columns = ['colName', 'colViews', 'colCreatedBy', 'colCreated', 'colLastUsed', 'colExpiry', 'colStatus', 'colActions']
      .map((key) => t(`ui.settings.viewTokens.${key}`));
    const rows = tokens.map((token) => {
      const status = tokenStatus(token);
      const cell = (index, children) => el('td', { 'data-label': columns[index] }, children);
      return el('tr', { 'data-testid': `token-row-${token.id}` }, [
        cell(0, el('div', { text: token.name })),
        cell(1, el('div', { text: (token.views ?? []).map(viewLabel).join(', ') })),
        cell(2, el('div', { text: token.createdBy || '—' })),
        cell(3, el('div', { text: formatDate(token.createdAt, 'ui.settings.viewTokens.never') })),
        cell(4, el('div', { text: formatDate(token.lastUsedAt, 'ui.settings.viewTokens.never') })),
        cell(5, el('div', { text: formatDate(token.expiresAt, 'ui.settings.viewTokens.noExpiry') })),
        cell(6, el('span', { className: 'status-pill', text: t(STATUS_KEYS[status]) })),
        cell(7, status === 'revoked' || token.canRevoke === false ? '—' : el('div', { className: 'row-actions' }, [
          button('ui.settings.viewTokens.revoke', `btn-token-revoke-${token.id}`, () => void revoke(token), 'btn btn-danger btn-sm btn-xs'),
        ])),
      ]);
    });
    listHost.appendChild(el('div', { className: 'table-scroll' }, [
      el('table', { className: 'data-table responsive-table', 'data-testid': 'tokens-table' }, [
        el('thead', null, el('tr', null, columns.map((text) => el('th', { text })))),
        el('tbody', null, rows),
      ]),
    ]));
  }

  async function revoke(token) {
    if (revoking) return;
    revoking = true;
    try {
      const ok = await confirmDialog({
        title: t('ui.settings.viewTokens.revokeTitle'),
        message: t('ui.settings.viewTokens.revokeMessage', { name: token.name }),
        confirmLabel: t('ui.settings.viewTokens.revoke'),
        cancelLabel: t('ui.common.cancel'),
        danger: true,
      });
      if (!ok || cancelled) return;
      setNotice('info', '');
      await runWithReauth(
        email,
        () => api.post(`${URL_TOKENS}/${encodeURIComponent(token.id)}/revoke`, {}),
        { signal: left.signal },
      );
      if (cancelled) return;
      notify?.('success', t('ui.settings.viewTokens.revokedDone', { name: token.name }));
      await load();
    } catch (err) {
      if (cancelled) return;
      if (err instanceof ApiError && err.status === 404) {
        setNotice('info', t('ui.settings.viewTokens.alreadyRevoked', { name: token.name }));
        await load();
      } else {
        setNotice('error', errorText(err));
      }
    } finally {
      revoking = false;
    }
  }

  function openCreate() {
    const chosen = new Set();
    const errHost = el('div', { 'data-testid': 'token-create-error' });
    const nameInput = el('input', {
      id: 'token-name', className: 'input', maxlength: '120', autocomplete: 'off', 'data-testid': 'token-name',
    });
    const search = el('input', {
      id: 'token-view-search', type: 'search', className: 'input', autocomplete: 'off', 'data-testid': 'token-view-search',
      onInput: () => renderChoices(),
    });
    const count = el('span', { className: 'muted-text', 'aria-live': 'polite' });
    const choices = el('ul', { className: 'switcher-list' });

    function renderChoices() {
      clearNode(choices);
      count.textContent = t('ui.settings.viewTokens.selected', { count: chosen.size, max: MAX_VIEWS });
      const query = search.value.trim().toLocaleLowerCase();
      const shown = views.filter((v) => `${v.label || ''} ${v.name} ${appLabel(v.app)}`.toLocaleLowerCase().includes(query));
      if (shown.length === 0) {
        choices.appendChild(el('li', { className: 'muted-text', text: t(views.length ? 'ui.settings.viewTokens.noMatch' : 'ui.settings.viewTokens.noViews') }));
        return;
      }
      for (const view of shown) {
        const id = `token-view-${view.name}`;
        const box = el('input', {
          id,
          type: 'checkbox',
          checked: chosen.has(view.name),
          disabled: !chosen.has(view.name) && chosen.size >= MAX_VIEWS,
          'data-testid': id,
          onChange: () => {
            if (box.checked) chosen.add(view.name);
            else chosen.delete(view.name);
            // Redraw only at the limit: otherwise the box keeps the focus.
            if (chosen.size >= MAX_VIEWS - 1) renderChoices();
            else count.textContent = t('ui.settings.viewTokens.selected', { count: chosen.size, max: MAX_VIEWS });
          },
        });
        choices.appendChild(el('li', null, el('label', { className: 'checkbox-row', for: id }, [
          box,
          el('span', null, [
            view.label || view.name,
            view.app ? el('span', { className: 'muted-text', text: ` · ${appLabel(view.app)}` }) : null,
          ]),
        ])));
      }
    }

    const dateInput = el('input', {
      id: 'token-date', type: 'date', className: 'input', min: localDay(Date.now()), 'data-testid': 'token-date',
    });
    const dateField = el('div', { className: 'field', hidden: true }, [
      el('label', { for: 'token-date', text: t('ui.settings.viewTokens.date') }),
      dateInput,
    ]);
    const noExpiry = el('div', { hidden: true, 'data-testid': 'token-no-expiry-warning' }, [
      renderBanner({ type: 'warning', text: t('ui.settings.viewTokens.noExpiryWarning') }),
    ]);
    const expiry = el('select', {
      id: 'token-expiry', className: 'select', 'data-testid': 'token-expiry',
      onChange: () => {
        dateField.hidden = expiry.value !== 'date';
        noExpiry.hidden = expiry.value !== 'none';
      },
    }, [
      ...['30', '90', '365'].map((days) => el('option', { value: days, text: t('ui.settings.viewTokens.days', { days }) })),
      el('option', { value: 'date', text: t('ui.settings.viewTokens.onDate') }),
      el('option', { value: 'none', text: t('ui.settings.viewTokens.noExpiry') }),
    ]);
    expiry.value = '90';

    const fail = (text) => {
      clearNode(errHost);
      errHost.appendChild(renderBanner({ type: 'error', text }));
      errHost.scrollIntoView?.({ block: 'nearest' });
    };

    let close = () => {};
    const submit = button('ui.settings.viewTokens.createSubmit', 'btn-token-submit', () => void send(), 'btn btn-primary');
    const cancel = button('ui.common.cancel', 'btn-token-cancel', () => close('cancel'));

    async function send() {
      if (creating) return;
      clearNode(errHost);
      const expiresAt = expiryValue(expiry.value, dateInput.value);
      if (expiresAt === undefined) {
        fail(t('ui.settings.viewTokens.dateInvalid'));
        return;
      }
      creating = true;
      submit.disabled = true;
      cancel.disabled = true;
      const body = { name: nameInput.value, views: [...chosen], expiresAt };
      try {
        const res = await runWithReauth(email, () => {
          // A secret nobody can see is of no use: send nothing once the page is left.
          if (cancelled) throw new ApiError(0, 'aborted', t('ui.api.aborted'));
          return api.post(URL_TOKENS, body);
        }, { signal: left.signal });
        if (cancelled) return;
        creating = false;
        close('done');
        setNotice('info', '');
        showSecret(res);
        void load();
      } catch (err) {
        if (cancelled) return;
        fail(errorText(err));
      } finally {
        creating = false;
        submit.disabled = false;
        cancel.disabled = false;
      }
    }

    close = dialog({
      title: t('ui.settings.viewTokens.createTitle'),
      // Kept open while the request runs, so the secret has somewhere to appear.
      canClose: () => !creating,
      body: el('div', { className: 'form-stack' }, [
        el('p', { className: 'card-desc', text: t('ui.settings.viewTokens.rights') }),
        errHost,
        el('div', { className: 'field' }, [
          el('label', { for: 'token-name', text: t('ui.settings.viewTokens.colName') }),
          nameInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'token-view-search', text: t('ui.settings.viewTokens.searchViews') }),
          search,
          count,
          choices,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'token-expiry', text: t('ui.settings.viewTokens.colExpiry') }),
          expiry,
        ]),
        dateField,
        noExpiry,
      ]),
      footer: [cancel, submit],
    });
    renderChoices();
    nameInput.focus();
  }

  function showSecret(res) {
    let copied = false;
    let close = () => {};
    const status = el('p', { className: 'muted-text', 'aria-live': 'polite', 'data-testid': 'token-copy-status' });
    const field = el('input', {
      id: 'token-secret', className: 'input mono', readonly: true, autocomplete: 'off',
      spellcheck: 'false', 'data-testid': 'token-secret',
      onCopy: () => { copied = true; },
      onFocus: () => field.select?.(),
    });
    // Set as a property only: the secret is in no attribute of the page.
    field.value = String(res?.token ?? '');

    const say = (key) => {
      status.textContent = t(key);
      announce(status.textContent);
    };

    async function copy() {
      try {
        await navigator.clipboard.writeText(field.value);
        copied = true;
        say('ui.settings.viewTokens.copied');
      } catch {
        field.focus();
        field.select?.();
        say('ui.settings.viewTokens.copyByHand');
      }
    }

    let asked = null;
    /** Asks whether to give up the secret; true once it is closed. One question at a time. */
    function askDiscard() {
      asked ??= new Promise((resolve) => {
        let discard = false;
        let back = () => {};
        back = dialog({
          title: t('ui.settings.viewTokens.discardTitle'),
          body: el('p', { className: 'card-desc', 'data-testid': 'token-discard-confirm', text: t('ui.settings.viewTokens.discardMessage') }),
          footer: [
            button('ui.settings.viewTokens.discardBack', 'btn-token-discard-back', () => back('cancel')),
            button('ui.settings.viewTokens.discardConfirm', 'btn-token-discard', () => {
              discard = true;
              back('confirm');
              close('discard');
            }, 'btn btn-danger'),
          ],
          onClose: () => {
            asked = null;
            resolve(discard);
          },
        });
      });
      return asked;
    }
    secretLeave = () => copied || askDiscard();

    close = dialog({
      title: t('ui.settings.viewTokens.secretTitle', { name: res?.name ?? '' }),
      canClose: (reason) => {
        if (copied || reason === 'discard') return true;
        void askDiscard();
        return false;
      },
      onClose: () => {
        field.value = '';
        secretLeave = null;
      },
      body: el('div', { className: 'form-stack' }, [
        renderBanner({ type: 'warning', text: t('ui.settings.viewTokens.secretOnce') }),
        el('div', { className: 'field' }, [
          el('label', { for: 'token-secret', text: t('ui.settings.viewTokens.secretLabel') }),
          field,
        ]),
        button('ui.settings.viewTokens.copy', 'btn-token-copy', () => void copy(), 'btn btn-primary'),
        status,
      ]),
      footer: [button('ui.settings.viewTokens.done', 'btn-token-secret-done', () => close('button'))],
    });
  }

  container.appendChild(el('div', { 'data-testid': 'settings-view-tokens' }, [
    sectionIntro(t('ui.settings.tabViewTokens'), t('ui.settings.viewTokens.intro')),
    actionBar(
      [button('ui.settings.viewTokens.create', 'btn-token-create', () => openCreate(), 'btn btn-primary btn-sm')],
      [button('ui.common.refresh', 'btn-tokens-refresh', () => { setNotice('info', ''); void load(); }, 'btn btn-sm')],
    ),
    noticeHost,
    listHost,
  ]));
  void load();

  const cleanup = () => {
    cancelled = true;
    left.abort();
    for (const close of [...dialogs]) close('leave');
  };
  // The shell asks this before going to another page; signing out does not.
  cleanup.canLeave = async () => {
    if (creating) return false;
    return secretLeave ? secretLeave() : true;
  };
  return cleanup;
}
