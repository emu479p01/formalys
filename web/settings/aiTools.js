/**
 * AI Tools page (/account/ai-tools) for anyone who may design.
 * Matches contract B5 exactly:
 *   GET  /api/system/ai-tokens -> { data: [{ id, name, apps, scopes, createdAt, expiresAt, revokedAt, lastUsedAt, owner: { id, displayName }, mine }] }
 *   POST /api/system/ai-tokens { name, apps, scopes, expiresInDays } -> 201 { id, token }
 *   POST /api/system/ai-tokens/{id}/revoke -> { ok: true }
 * Never logs or persists raw tokens.
 */

import { el, clearNode, renderBanner, openModal, confirmDialog } from '../core/dom.js';
import { getLocale, t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { canAccessAiTools } from '../core/nav.js';
import { runWithReauth } from './reauth.js';
import {
  MAX_PERSONAL_CONNECTIONS,
  openAiConnectionModal,
  renderConnectionRow,
} from './ai.js';

export const AI_TOKEN_SCOPES = ['inspect', 'validate', 'propose'];
export const DEFAULT_EXPIRES_IN_DAYS = 30;
export const MAX_EXPIRES_IN_DAYS = 365;

export function availableAiApps(state) {
  const apps = Array.isArray(state?.meta?.apps) ? state.meta.apps : [];
  const customizeApps = Array.isArray(state?.meta?.customizeApps) ? state.meta.customizeApps : [];
  const isMasterAdmin = Boolean(state?.user?.isMasterAdmin);
  const byName = new Map();

  if (isMasterAdmin) {
    for (const app of apps) {
      if (app && app.name && app.name !== 'system') {
        byName.set(app.name, { name: app.name, label: app.label || app.name });
      }
    }
  }
  for (const app of apps) {
    if (app && app.name && app.name !== 'system' && app.canCustomize) {
      byName.set(app.name, { name: app.name, label: app.label || app.name });
    }
  }
  for (const name of customizeApps) {
    if (name && name !== 'system' && !byName.has(name)) {
      const found = apps.find((a) => a && a.name === name);
      byName.set(name, { name, label: found?.label || name });
    }
  }
  return Array.from(byName.values()).sort((a, b) => a.name.localeCompare(b.name));
}

export function parseExpiryDays(raw) {
  if (raw === undefined || raw === null) return DEFAULT_EXPIRES_IN_DAYS;
  const text = String(raw).trim();
  if (text === '') return DEFAULT_EXPIRES_IN_DAYS;
  if (!/^\d+$/.test(text)) return null;
  const parsed = Number(text);
  if (!Number.isSafeInteger(parsed) || parsed < 1 || parsed > MAX_EXPIRES_IN_DAYS) {
    return null;
  }
  return parsed;
}

export function buildAiTokenCreatePayload({ name, apps, scopes, expiresInDays }) {
  const cleanName = String(name || '').trim();
  const cleanApps = Array.isArray(apps) ? [...new Set(apps.filter(Boolean))] : [];
  const cleanScopes = Array.isArray(scopes) ? [...new Set(scopes.filter((s) => AI_TOKEN_SCOPES.includes(s)))] : [];
  const days = parseExpiryDays(expiresInDays);
  if (days === null) {
    return null;
  }
  return {
    name: cleanName,
    apps: cleanApps,
    scopes: cleanScopes,
    expiresInDays: days,
  };
}

export function formatTokenScopes(scopes, translate = t) {
  if (!Array.isArray(scopes) || scopes.length === 0) return translate('ui.common.none');
  return scopes
    .map((s) => (AI_TOKEN_SCOPES.includes(s) ? translate(`ui.aiTools.scope.${s}`) : String(s)))
    .join(', ');
}

export function mcpEndpointUrl(origin = '') {
  const base = origin || (typeof window !== 'undefined' && window.location?.origin ? window.location.origin : '');
  return base ? `${base}/mcp` : '/mcp';
}

/** The server sends Unix seconds. */
function toMs(raw) {
  return typeof raw === 'number' ? raw * 1000 : Date.parse(raw);
}

function formatDateTime(raw) {
  if (!raw) return '—';
  const ms = toMs(raw);
  if (Number.isNaN(ms)) return String(raw);
  return new Date(ms).toLocaleString(getLocale());
}

export function tokenStatus(tok) {
  if (tok.revokedAt) return { key: 'ui.aiTools.statusRevoked', cls: 'badge badge-danger' };
  const expMs = tok.expiresAt ? toMs(tok.expiresAt) : NaN;
  if (!Number.isNaN(expMs) && expMs <= Date.now()) {
    return { key: 'ui.aiTools.statusExpired', cls: 'badge badge-warning' };
  }
  return { key: 'ui.aiTools.statusActive', cls: 'badge badge-success' };
}

async function copyText(text, notify) {
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      notify('success', t('ui.aiTools.copied'));
      return true;
    }
  } catch {
    // Fallback below
  }
  notify('warning', t('ui.aiTools.copyFailed'));
  return false;
}

export function mountAiToolsView(container, { state, notify }) {
  let cancelled = false;
  let tokens = [];
  const mountedAccount = typeof state?.scoped?.activeAccount === 'function'
    ? state.scoped.activeAccount()
    : null;
  const activeModals = new Set();
  const secretClearers = new Set();

  const isAlive = () => {
    if (cancelled) return false;
    if (typeof state?.scoped?.activeAccount === 'function') {
      return state.scoped.activeAccount() === mountedAccount;
    }
    return true;
  };

  const trackModal = (closeFn, clearSecretFn = null) => {
    if (clearSecretFn) secretClearers.add(clearSecretFn);
    const wrapped = (reason) => {
      if (clearSecretFn) {
        clearSecretFn();
        secretClearers.delete(clearSecretFn);
      }
      activeModals.delete(wrapped);
      closeFn(reason);
    };
    activeModals.add(wrapped);
    return wrapped;
  };

  const teardownAll = () => {
    cancelled = true;
    for (const clearSecret of [...secretClearers]) {
      try { clearSecret(); } catch { /* ignore */ }
    }
    secretClearers.clear();
    for (const closeFn of [...activeModals]) {
      try { closeFn('teardown'); } catch { /* ignore */ }
    }
    activeModals.clear();
  };

  const unsubClear = typeof state?.scoped?.onClear === 'function'
    ? state.scoped.onClear(teardownAll)
    : () => {};

  const cleanup = () => {
    unsubClear();
    teardownAll();
  };

  const canUse = canAccessAiTools(state.user, state.meta);
  const isMasterAdmin = Boolean(state.user?.isMasterAdmin);
  const ownerEmail = state.user?.email || '';
  const mcpUrl = mcpEndpointUrl();

  const statusHost = el('div');
  const listHost = el('div');
  const personalErrHost = el('div');
  const personalListHost = el('div');
  let personalConns = [];

  const setError = (err) => {
    clearNode(statusHost);
    if (!err) return;
    statusHost.appendChild(
      renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
    );
  };

  function showTokenOnceModal(tokenValue, tokenName) {
    if (!isAlive()) return;
    let secret = String(tokenValue || '');
    const tokenInput = el('input', {
      type: 'text',
      className: 'input mono',
      readonly: true,
      value: secret,
      'aria-label': t('ui.aiTools.tokenValueLabel'),
      'data-testid': 'ai-token-once-value',
    });
    const mcpInput = el('input', {
      type: 'text',
      className: 'input mono',
      readonly: true,
      value: mcpUrl,
      'aria-label': t('ui.aiTools.mcpAddressLabel'),
      'data-testid': 'ai-token-mcp-url',
    });

    const clearSecret = () => {
      tokenInput.value = '';
      secret = '';
    };

    // Shown inside the dialog: a page notification draws the page again, which closes this dialog
    // and the token with it.
    const copyStatus = el('p', { className: 'muted-text', role: 'status', 'data-testid': 'ai-token-copy-status' });
    const showCopyResult = (_type, text) => { copyStatus.textContent = text; };

    let closeModal = () => {};
    const rawClose = openModal({
      title: t('ui.aiTools.tokenCreatedTitle', { name: tokenName }),
      closeLabel: t('ui.common.close'),
      onClose: () => {
        clearSecret();
        secretClearers.delete(clearSecret);
        activeModals.delete(closeModal);
      },
      body: el('div', { className: 'form-stack', 'data-testid': 'ai-token-once-modal' }, [
        renderBanner({ type: 'warning', text: t('ui.aiTools.tokenShownOnceWarning') }),
        el('div', { className: 'field' }, [
          el('label', { text: t('ui.aiTools.tokenValueLabel') }),
          el('div', { className: 'row-actions' }, [
            tokenInput,
            el('button', {
              type: 'button',
              className: 'btn btn-primary btn-sm',
              'data-testid': 'ai-token-copy-btn',
              text: t('ui.aiTools.copyToken'),
              onClick: () => { void copyText(secret, showCopyResult); },
            }),
          ]),
        ]),
        el('div', { className: 'field' }, [
          el('label', { text: t('ui.aiTools.mcpAddressLabel') }),
          el('div', { className: 'row-actions' }, [
            mcpInput,
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'ai-mcp-copy-btn',
              text: t('ui.aiTools.copyMcp'),
              onClick: () => { void copyText(mcpUrl, showCopyResult); },
            }),
          ]),
        ]),
        copyStatus,
      ]),
      footer: [
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'ai-token-once-done',
          text: t('ui.aiTools.doneBtn'),
          onClick: () => closeModal('done'),
        }),
      ],
    });
    closeModal = trackModal(rawClose, clearSecret);
  }

  function openCreateTokenModal() {
    const errBox = el('div');
    const setErr = (msg) => {
      clearNode(errBox);
      if (msg) errBox.appendChild(renderBanner({ type: 'error', text: msg }));
    };

    const nameInput = el('input', {
      id: 'ai-tok-name',
      type: 'text',
      className: 'input',
      required: true,
      placeholder: t('ui.aiTools.namePlaceholder'),
      'data-testid': 'ai-token-name',
    });

    const expiryInput = el('input', {
      id: 'ai-tok-expiry',
      type: 'number',
      className: 'input',
      min: '1',
      max: String(MAX_EXPIRES_IN_DAYS),
      value: String(DEFAULT_EXPIRES_IN_DAYS),
      'data-testid': 'ai-token-expiry',
    });

    const appChoices = availableAiApps(state);
    const selectedApps = new Set(appChoices.length === 1 ? [appChoices[0].name] : []);
    const selectedScopes = new Set(AI_TOKEN_SCOPES);

    let closeModal = () => {};
    const createBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary',
      'data-testid': 'ai-token-submit',
      text: t('ui.aiTools.createBtn'),
      onClick: async () => {
        setErr('');
        const expiryDays = parseExpiryDays(expiryInput.value);
        if (expiryDays === null) {
          setErr(t('ui.aiTools.errorExpiryInvalid', { max: MAX_EXPIRES_IN_DAYS }));
          expiryInput.focus();
          return;
        }
        const payload = buildAiTokenCreatePayload({
          name: nameInput.value,
          apps: [...selectedApps],
          scopes: [...selectedScopes],
          expiresInDays: expiryDays,
        });
        if (!payload || !payload.name) {
          setErr(t('ui.aiTools.errorNameRequired'));
          nameInput.focus();
          return;
        }
        if (payload.apps.length === 0) {
          setErr(t('ui.aiTools.errorAppsRequired'));
          return;
        }
        if (payload.scopes.length === 0) {
          setErr(t('ui.aiTools.errorScopesRequired'));
          return;
        }

        createBtn.disabled = true;
        try {
          const res = await runWithReauth(ownerEmail, () =>
            api.post('/api/system/ai-tokens', payload),
          );
          let tokenText = res?.token || '';
          if (!isAlive()) {
            tokenText = '';
            return;
          }
          closeModal('created');
          // Show the one-time token BEFORE refreshing the list so it is never lost
          // if the reload fails, navigates away, or expires the session.
          showTokenOnceModal(tokenText, payload.name);
          tokenText = '';
          if (isAlive()) {
            await load();
          }
        } catch (err) {
          if (isAlive()) {
            setErr(err instanceof ApiError ? err.message : String(err));
          }
        } finally {
          createBtn.disabled = false;
        }
      },
    });

    const appsField = el('div', { className: 'field' }, [
      el('label', { text: t('ui.aiTools.appsLabel') }),
      appChoices.length > 0
        ? el('div', { className: 'tag-list' }, appChoices.map((app) => {
            const cb = el('input', {
              type: 'checkbox',
              checked: selectedApps.has(app.name),
              'data-testid': `ai-token-app-${app.name}`,
              onChange: () => {
                if (cb.checked) selectedApps.add(app.name);
                else selectedApps.delete(app.name);
              },
            });
            return el('label', { className: 'checkbox-row' }, [
              cb,
              el('span', { text: `${app.label} ` }),
              el('span', { className: 'muted-text mono', text: app.name }),
            ]);
          }))
        : el('p', { className: 'field-hint', text: t('ui.aiTools.noCustomizableApps') }),
    ]);

    const scopesField = el('div', { className: 'field' }, [
      el('label', { text: t('ui.aiTools.scopesLabel') }),
      el('div', { className: 'tag-list' }, AI_TOKEN_SCOPES.map((scope) => {
        const cb = el('input', {
          type: 'checkbox',
          checked: selectedScopes.has(scope),
          'data-testid': `ai-token-scope-${scope}`,
          onChange: () => {
            if (cb.checked) selectedScopes.add(scope);
            else selectedScopes.delete(scope);
          },
        });
        return el('label', { className: 'checkbox-row' }, [
          cb,
          el('span', { text: t(`ui.aiTools.scope.${scope}`) }),
        ]);
      })),
    ]);

    const rawClose = openModal({
      title: t('ui.aiTools.createModalTitle'),
      closeLabel: t('ui.common.close'),
      onClose: () => {
        activeModals.delete(closeModal);
      },
      body: el('div', { className: 'form-stack' }, [
        el('p', { className: 'card-desc', text: t('ui.aiTools.createModalDesc') }),
        errBox,
        el('div', { className: 'field' }, [
          el('label', { for: 'ai-tok-name', text: t('ui.aiTools.nameLabel') }),
          nameInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'ai-tok-expiry', text: t('ui.aiTools.expiryDaysLabel') }),
          expiryInput,
          el('p', { className: 'field-hint', text: t('ui.aiTools.expiryDaysHint') }),
        ]),
        appsField,
        scopesField,
      ]),
      footer: [
        el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
        createBtn,
      ],
    });
    closeModal = trackModal(rawClose);
  }

  function renderTokens() {
    clearNode(listHost);
    if (tokens.length === 0) {
      listHost.appendChild(
        el('p', { className: 'muted-text', 'data-testid': 'ai-tokens-empty', text: t('ui.aiTools.empty') }),
      );
      return;
    }

    const tbody = el('tbody', null, tokens.map((tok) => {
      const st = tokenStatus(tok);
      const canRevoke = !tok.revokedAt && (tok.mine || isMasterAdmin);
      const ownerLabel = tok.owner?.displayName || tok.owner?.id || '—';
      const appList = Array.isArray(tok.apps) && tok.apps.length > 0 ? tok.apps.join(', ') : t('ui.common.none');
      const scopeList = formatTokenScopes(tok.scopes, t);

      return el('tr', { 'data-testid': `ai-token-row-${tok.id}` }, [
        el('td', { 'data-label': t('ui.aiTools.colName') }, [
          el('strong', { text: tok.name || '' }),
          isMasterAdmin && !tok.mine
            ? el('div', { className: 'muted-text', text: ownerLabel })
            : null,
        ]),
        el('td', { 'data-label': t('ui.aiTools.colApps'), text: appList }),
        el('td', { 'data-label': t('ui.aiTools.colScopes'), text: scopeList }),
        el('td', { 'data-label': t('ui.aiTools.colExpires'), text: formatDateTime(tok.expiresAt) }),
        el('td', { 'data-label': t('ui.aiTools.colLastUsed'), text: formatDateTime(tok.lastUsedAt) }),
        el('td', { 'data-label': t('ui.aiTools.colStatus') }, el('span', { className: st.cls, text: t(st.key) })),
        el('td', { 'data-label': t('ui.settings.users.colActions') }, canRevoke
          ? el('button', {
              type: 'button',
              className: 'btn btn-danger btn-sm',
              'data-testid': `ai-token-revoke-${tok.id}`,
              text: t('ui.aiTools.revokeBtn'),
              onClick: async () => {
                const ok = await confirmDialog({
                  title: t('ui.aiTools.revokeBtn'),
                  message: t('ui.aiTools.revokeConfirm', { name: tok.name || tok.id }),
                  confirmLabel: t('ui.aiTools.revokeBtn'),
                  cancelLabel: t('ui.common.cancel'),
                  danger: true,
                });
                if (!ok || !isAlive()) return;
                setError(null);
                try {
                  await api.post(`/api/system/ai-tokens/${encodeURIComponent(tok.id)}/revoke`, {});
                  if (!isAlive()) return;
                  notify('success', t('ui.aiTools.revokedNotice'));
                  await load();
                } catch (err) {
                  if (isAlive()) setError(err);
                }
              },
            })
          : el('span', { className: 'muted-text', text: '—' })),
      ]);
    }));

    listHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table', 'data-testid': 'ai-tokens-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.aiTools.colName') }),
            el('th', { text: t('ui.aiTools.colApps') }),
            el('th', { text: t('ui.aiTools.colScopes') }),
            el('th', { text: t('ui.aiTools.colExpires') }),
            el('th', { text: t('ui.aiTools.colLastUsed') }),
            el('th', { text: t('ui.aiTools.colStatus') }),
            el('th', { text: t('ui.settings.users.colActions') }),
          ])),
          tbody,
        ]),
      ]),
    );
  }

  async function load() {
    if (!canUse || !isAlive()) return;
    setError(null);
    clearNode(listHost);
    listHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get('/api/system/ai-tokens');
      if (!isAlive()) return;
      tokens = Array.isArray(res?.data) ? res.data : [];
      renderTokens();
    } catch (err) {
      if (!isAlive()) return;
      clearNode(listHost);
      setError(err);
    }
  }

  if (!canUse) {
    container.appendChild(
      el('section', { className: 'state-panel', role: 'alert', 'data-testid': 'ai-tools-no-permission' }, [
        el('h1', { text: t('ui.aiTools.noPermissionTitle') }),
        el('p', { text: t('ui.aiTools.noPermissionDesc') }),
        el('div', { className: 'state-panel-actions' }, [
          el('a', { href: '/', className: 'btn btn-primary', 'data-nav': 'true', text: t('ui.area.backHome') }),
        ]),
      ]),
    );
    return cleanup;
  }

  function renderPersonalConns() {
    clearNode(personalListHost);
    if (personalConns.length === 0) {
      personalListHost.appendChild(
        el('p', {
          className: 'muted-text',
          'data-testid': 'ai-personal-conns-empty',
          text: t('ui.aiSettings.emptyPersonalConns'),
        }),
      );
      return;
    }
    personalListHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table', 'data-testid': 'ai-personal-conns-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.aiSettings.colName') }),
            el('th', { text: t('ui.aiSettings.colProvider') }),
            el('th', { text: t('ui.aiSettings.colStatus') }),
            el('th', { text: t('ui.aiSettings.colUsage') }),
            el('th', { text: t('ui.settings.users.colActions') }),
          ])),
          el('tbody', null, personalConns.map((c) => renderConnectionRow(c, {
            isOrg: false,
            ownerEmail,
            cliStatus: null,
            state,
            isAlive,
            trackModal,
            notify,
            onChanged: loadPersonalConns,
            onError: (err) => {
              clearNode(personalErrHost);
              if (err) {
                personalErrHost.appendChild(
                  renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
                );
              }
            },
          }))),
        ]),
      ]),
    );
  }

  async function loadPersonalConns() {
    if (!canUse || !isAlive()) return;
    clearNode(personalErrHost);
    clearNode(personalListHost);
    personalListHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const res = await api.get('/api/ai/connections');
      if (!isAlive()) return;
      const all = Array.isArray(res?.data) ? res.data : [];
      personalConns = all.filter((c) => c.scope === 'personal');
      renderPersonalConns();
    } catch (err) {
      if (!isAlive()) return;
      clearNode(personalListHost);
      personalErrHost.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
    }
  }

  const addPersonalBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary btn-sm',
    'data-testid': 'btn-add-personal-ai-key',
    text: t('ui.aiSettings.addPersonalBtn'),
    onClick: () => {
      if (personalConns.length >= MAX_PERSONAL_CONNECTIONS) {
        clearNode(personalErrHost);
        personalErrHost.appendChild(
          renderBanner({ type: 'warning', text: t('ui.aiSettings.personalLimitReached', { max: MAX_PERSONAL_CONNECTIONS }) }),
        );
        return;
      }
      openAiConnectionModal({
        scope: 'personal',
        ownerEmail,
        cliStatus: null,
        state,
        isAlive,
        trackModal,
        onSaved: async () => {
          notify('success', t('ui.aiSettings.savedNotice'));
          await loadPersonalConns();
        },
      });
    },
  });

  const root = el('div', { className: 'form-stack', 'data-testid': 'view-ai-tools' }, [
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('p', { className: 'page-eyebrow', text: t('ui.nav.myAccount') }),
        el('h1', { className: 'page-title', text: t('ui.aiTools.title') }),
        el('p', { className: 'page-subtitle', text: t('ui.aiTools.subtitle') }),
      ]),
      el('div', { className: 'page-actions' }, [
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          text: t('ui.common.refresh'),
          onClick: () => { void load(); void loadPersonalConns(); },
        }),
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
          'data-testid': 'btn-create-ai-token',
          text: t('ui.aiTools.createBtn'),
          onClick: openCreateTokenModal,
        }),
      ]),
    ]),
    el('section', { className: 'card form-stack' }, [
      el('div', { className: 'field' }, [
        el('label', { text: t('ui.aiTools.mcpAddressLabel') }),
        el('div', { className: 'row-actions' }, [
          el('code', { className: 'mono', 'data-testid': 'ai-tools-mcp-endpoint', text: mcpUrl }),
          el('button', {
            type: 'button',
            className: 'btn btn-sm',
            text: t('ui.aiTools.copyMcp'),
            onClick: () => { void copyText(mcpUrl, notify); },
          }),
        ]),
      ]),
      statusHost,
      listHost,
    ]),
    el('section', { className: 'card form-stack', 'data-testid': 'ai-personal-keys-card' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: t('ui.aiSettings.personalKeysTitle') }),
          el('p', { className: 'card-desc', text: t('ui.aiSettings.personalKeysDesc', { max: MAX_PERSONAL_CONNECTIONS }) }),
        ]),
        el('div', { className: 'page-actions' }, [addPersonalBtn]),
      ]),
      personalErrHost,
      personalListHost,
    ]),
  ]);

  container.appendChild(root);
  void load();
  void loadPersonalConns();
  return cleanup;
}
