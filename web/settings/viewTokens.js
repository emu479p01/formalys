/**
 * System Settings -> View Tokens (/settings/view-tokens, Master Admin only), and the section
 * that functionTokens.js builds from the same parts.
 * Uses GET and POST /api/system/view-tokens and POST /api/system/view-tokens/{id}/revoke.
 * The secret of a new token lives only in the dialog that shows it: never in state, the
 * URL, browser storage, the console or a later request.
 */

import { el, clearNode, renderBanner, confirmDialog, openModal, announce, actionBar, sectionIntro } from '../core/dom.js';
import { t, getLocale } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';
import { formatDateLocale } from '../work/format.js';

const MAX_CHOSEN = 100;
const DAY_MS = 86400000;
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

/**
 * What this section names. `words` gives the text key, `items` what a token can name
 * (from `state.meta` or from the last list answer), `extra` one more field of a new token.
 */
const VIEW_TOKENS = {
  url: '/api/system/view-tokens',
  slug: 'view-tokens',
  titleKey: 'ui.settings.tabViewTokens',
  item: 'view',
  field: 'views',
  words: (name) => `ui.settings.viewTokens.${name}`,
  columns: ['colViews'],
  items: ({ state }) => {
    const apps = Array.isArray(state.meta?.apps) ? state.meta.apps : [];
    return (Array.isArray(state.meta?.views) ? state.meta.views : []).map((view) => ({
      name: view.name,
      label: view.label || view.name,
      app: view.app ? apps.find((a) => a.name === view.app)?.label || view.app : '',
    }));
  },
};

export function mountViewTokensSection(container, context) {
  return mountTokenSection(VIEW_TOKENS, container, context);
}

export function mountTokenSection(kind, container, { state, notify }) {
  const key = kind.words;
  if (!state.user?.isMasterAdmin) {
    container.appendChild(
      el('section', { className: 'card', 'data-testid': 'tokens-owner-only' }, [
        renderBanner({ type: 'info', text: t(key('ownerOnly')) }),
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
  // The last list answer; a new token may need what it names.
  let listed = null;
  const items = () => kind.items({ state, listed });
  const itemLabel = (name) => items().find((v) => v.name === name)?.label || name;
  const createButton = button(key('create'), 'btn-token-create', () => openCreate(), 'btn btn-primary btn-sm', { disabled: Boolean(kind.waits) });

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
      const res = await api.get(kind.url);
      if (cancelled || request !== listRequest) return;
      listed = res;
      createButton.disabled = false;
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
      listHost.appendChild(el('p', { className: 'muted-text', 'data-testid': 'tokens-empty', text: t(key('empty')) }));
      return;
    }
    const columns = ['colName', ...kind.columns, 'colCreatedBy', 'colCreated', 'colLastUsed', 'colExpiry', 'colStatus', 'colActions']
      .map((name) => t(key(name)));
    const rows = tokens.map((token) => {
      const status = tokenStatus(token);
      const values = [
        token.name,
        (token[kind.field] ?? []).map(itemLabel).join(', '),
        ...(kind.cells?.(token) ?? []),
        token.createdBy || '—',
        formatDate(token.createdAt, key('never')),
        formatDate(token.lastUsedAt, key('never')),
        formatDate(token.expiresAt, key('noExpiry')),
      ];
      const cells = [
        ...values.map((text) => el('div', { text })),
        el('span', { className: 'status-pill', text: t(key(status)) }),
        status === 'revoked' || token.canRevoke === false ? '—' : el('div', { className: 'row-actions' }, [
          button(key('revoke'), `btn-token-revoke-${token.id}`, () => void revoke(token), 'btn btn-danger btn-sm btn-xs'),
        ]),
      ];
      return el('tr', { 'data-testid': `token-row-${token.id}` },
        cells.map((children, index) => el('td', { 'data-label': columns[index] }, children)));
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
        title: t(key('revokeTitle')),
        message: t(key('revokeMessage'), { name: token.name }),
        confirmLabel: t(key('revoke')),
        cancelLabel: t('ui.common.cancel'),
        danger: true,
      });
      if (!ok || cancelled) return;
      setNotice('info', '');
      await runWithReauth(
        email,
        () => api.post(`${kind.url}/${encodeURIComponent(token.id)}/revoke`, {}),
        { signal: left.signal },
      );
      if (cancelled) return;
      notify?.('success', t(key('revokedDone'), { name: token.name }));
      await load();
    } catch (err) {
      if (cancelled) return;
      if (err instanceof ApiError && err.status === 404) {
        setNotice('info', t(key('alreadyRevoked'), { name: token.name }));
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
      id: `token-${kind.item}-search`, type: 'search', className: 'input', autocomplete: 'off', 'data-testid': `token-${kind.item}-search`,
      onInput: () => renderChoices(),
    });
    const count = el('span', { className: 'muted-text', 'aria-live': 'polite' });
    const choices = el('ul', { className: 'switcher-list' });

    function renderChoices() {
      clearNode(choices);
      count.textContent = t(key('selected'), { count: chosen.size, max: MAX_CHOSEN });
      const query = search.value.trim().toLocaleLowerCase();
      const all = items();
      const shown = all.filter((v) => `${v.label} ${v.name} ${v.app ?? ''}`.toLocaleLowerCase().includes(query));
      if (shown.length === 0) {
        choices.appendChild(el('li', { className: 'muted-text', text: t(key(all.length ? 'noMatch' : 'noItems')) }));
        return;
      }
      for (const view of shown) {
        const id = `token-${kind.item}-${view.name}`;
        const box = el('input', {
          id,
          type: 'checkbox',
          checked: chosen.has(view.name),
          disabled: !chosen.has(view.name) && chosen.size >= MAX_CHOSEN,
          'data-testid': id,
          onChange: () => {
            if (box.checked) chosen.add(view.name);
            else chosen.delete(view.name);
            // Redraw only at the limit: otherwise the box keeps the focus.
            if (chosen.size >= MAX_CHOSEN - 1) renderChoices();
            else count.textContent = t(key('selected'), { count: chosen.size, max: MAX_CHOSEN });
          },
        });
        choices.appendChild(el('li', null, el('label', { className: 'checkbox-row', for: id }, [
          box,
          el('span', null, [
            view.label,
            view.app ? el('span', { className: 'muted-text', text: ` · ${view.app}` }) : null,
          ]),
        ])));
      }
    }

    const dateInput = el('input', {
      id: 'token-date', type: 'date', className: 'input', min: localDay(Date.now()), 'data-testid': 'token-date',
    });
    const dateField = el('div', { className: 'field', hidden: true }, [
      el('label', { for: 'token-date', text: t(key('date')) }),
      dateInput,
    ]);
    const noExpiry = el('div', { hidden: true, 'data-testid': 'token-no-expiry-warning' }, [
      renderBanner({ type: 'warning', text: t(key('noExpiryWarning')) }),
    ]);
    const expiry = el('select', {
      id: 'token-expiry', className: 'select', 'data-testid': 'token-expiry',
      onChange: () => {
        dateField.hidden = expiry.value !== 'date';
        noExpiry.hidden = expiry.value !== 'none';
      },
    }, [
      ...['30', '90', '365'].map((days) => el('option', { value: days, text: t(key('days'), { days }) })),
      el('option', { value: 'date', text: t(key('onDate')) }),
      el('option', { value: 'none', text: t(key('noExpiry')) }),
    ]);
    expiry.value = '90';

    const extra = kind.extra?.(listed);

    const fail = (text) => {
      clearNode(errHost);
      errHost.appendChild(renderBanner({ type: 'error', text }));
      errHost.scrollIntoView?.({ block: 'nearest' });
    };

    let close = () => {};
    const submit = button(key('createSubmit'), 'btn-token-submit', () => void send(), 'btn btn-primary');
    const cancel = button('ui.common.cancel', 'btn-token-cancel', () => close('cancel'));

    async function send() {
      if (creating) return;
      clearNode(errHost);
      const expiresAt = expiryValue(expiry.value, dateInput.value);
      if (expiresAt === undefined) {
        fail(t(key('dateInvalid')));
        return;
      }
      const missing = extra?.missing();
      if (missing) {
        fail(missing);
        return;
      }
      creating = true;
      submit.disabled = true;
      cancel.disabled = true;
      const body = { name: nameInput.value, [kind.field]: [...chosen], ...extra?.body(), expiresAt };
      try {
        const res = await runWithReauth(email, () => {
          // A secret nobody can see is of no use: send nothing once the page is left.
          if (cancelled) throw new ApiError(0, 'aborted', t('ui.api.aborted'));
          return api.post(kind.url, body);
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
      title: t(key('createTitle')),
      // Kept open while the request runs, so the secret has somewhere to appear.
      canClose: () => !creating,
      body: el('div', { className: 'form-stack' }, [
        el('p', { className: 'card-desc', text: t(key('rights')) }),
        errHost,
        el('div', { className: 'field' }, [
          el('label', { for: 'token-name', text: t(key('colName')) }),
          nameInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: `token-${kind.item}-search`, text: t(key('search')) }),
          search,
          count,
          choices,
        ]),
        extra?.node ?? null,
        el('div', { className: 'field' }, [
          el('label', { for: 'token-expiry', text: t(key('colExpiry')) }),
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
        say(key('copied'));
      } catch {
        field.focus();
        field.select?.();
        say(key('copyByHand'));
      }
    }

    let asked = null;
    /** Asks whether to give up the secret; true once it is closed. One question at a time. */
    function askDiscard() {
      asked ??= new Promise((resolve) => {
        let discard = false;
        let back = () => {};
        back = dialog({
          title: t(key('discardTitle')),
          body: el('p', { className: 'card-desc', 'data-testid': 'token-discard-confirm', text: t(key('discardMessage')) }),
          footer: [
            button(key('discardBack'), 'btn-token-discard-back', () => back('cancel')),
            button(key('discardConfirm'), 'btn-token-discard', () => {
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
      title: t(key('secretTitle'), { name: res?.name ?? '' }),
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
        renderBanner({ type: 'warning', text: t(key('secretOnce')) }),
        el('div', { className: 'field' }, [
          el('label', { for: 'token-secret', text: t(key('secretLabel')) }),
          field,
        ]),
        button(key('copy'), 'btn-token-copy', () => void copy(), 'btn btn-primary'),
        status,
      ]),
      footer: [button(key('done'), 'btn-token-secret-done', () => close('button'))],
    });
  }

  container.appendChild(el('div', { 'data-testid': `settings-${kind.slug}` }, [
    sectionIntro(t(kind.titleKey), t(key('intro'))),
    actionBar(
      [createButton],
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
