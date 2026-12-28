/**
 * System Settings -> AI chat (/settings/ai, Master Admin only)
 * and shared AI connection helpers reused by Account -> AI tools for personal keys.
 *
 * Contract routes:
 *  - GET    /api/ai/connections
 *  - POST   /api/ai/connections
 *  - PATCH  /api/ai/connections/{id}
 *  - DELETE /api/ai/connections/{id}
 *  - POST   /api/ai/connections/{id}/test
 *  - GET    /api/ai/settings
 *  - PUT    /api/ai/settings
 *  - GET    /api/ai/cli-status
 *
 * Secrets are strictly write-only: never prefilled, never logged, never sent as "".
 */

import { el, clearNode, renderBanner, openModal, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { runWithReauth } from './reauth.js';

export const ORG_PROVIDERS = ['anthropic', 'openai', 'openai_compatible', 'claude_cli', 'codex_cli'];
export const PERSONAL_PROVIDERS = ['anthropic', 'openai'];
export const MAX_PERSONAL_CONNECTIONS = 5;
export const CLI_PROVIDERS = new Set(['claude_cli', 'codex_cli']);

export function isCliProvider(provider) {
  return CLI_PROVIDERS.has(String(provider || ''));
}

export function providerLabel(provider, translate = t) {
  const key = `ui.aiSettings.provider.${provider}`;
  const label = translate(key);
  return label === key ? String(provider || '') : label;
}

export function unusableReasonLabel(reason, translate = t) {
  if (!reason) return '';
  const key = `ui.aiSettings.unusable.${reason}`;
  const label = translate(key);
  return label === key ? String(reason) : label;
}

export function cliCheckLabel(id, translate = t) {
  const key = `ui.aiSettings.cliCheck.${id}`;
  const label = translate(key);
  return label === key ? String(id || '') : label;
}

export function cliDetailCodeLabel(code, translate = t) {
  if (!code) return '';
  const key = `ui.aiSettings.cliDetail.${code}`;
  const label = translate(key);
  return label === key ? String(code) : label;
}

export function parsePositiveIntOrNull(raw) {
  const text = String(raw ?? '').trim();
  if (!text) return null;
  if (!/^\d+$/.test(text)) return NaN;
  const num = Number(text);
  if (!Number.isSafeInteger(num) || num < 1) return NaN;
  return num;
}

export function buildConnectionPayload({
  existing = null,
  scope = 'organization',
  provider,
  name,
  model,
  baseUrl = '',
  secret = '',
  enabled = false,
  acknowledgeWarning = false,
  dailyTokensPerson = '',
  dailyTokensTotal = '',
  dailyRuns = '',
}) {
  const cleanName = String(name || '').trim();
  const cleanModel = String(model || '').trim();
  const cleanBaseUrl = String(baseUrl || '').trim();
  const cleanSecret = String(secret || '');
  const isCli = isCliProvider(provider);

  if (!cleanName) {
    return { errorKey: 'ui.aiSettings.errorNameRequired' };
  }
  if (!cleanModel) {
    return { errorKey: 'ui.aiSettings.errorModelRequired' };
  }
  if (provider === 'openai_compatible' && !cleanBaseUrl) {
    return { errorKey: 'ui.aiSettings.errorBaseUrlRequired' };
  }
  if (isCli && enabled && !acknowledgeWarning && !existing?.warningAcknowledged) {
    return { errorKey: 'ui.aiSettings.errorWarningRequired' };
  }

  const prevBaseUrl = String(existing?.baseUrl || '').trim();
  const baseUrlChanged = Boolean(existing && cleanBaseUrl !== prevBaseUrl);
  if (baseUrlChanged && existing?.hasSecret && !cleanSecret) {
    return { errorKey: 'ui.aiSettings.errorBaseUrlNeedsSecret' };
  }

  const payload = existing
    ? {}
    : { scope, provider };

  if (!existing || provider !== existing.provider) {
    payload.provider = provider;
  }
  payload.name = cleanName;
  payload.model = cleanModel;
  payload.enabled = Boolean(enabled);

  if (scope === 'organization' && (provider === 'openai_compatible' || cleanBaseUrl || baseUrlChanged)) {
    payload.baseUrl = cleanBaseUrl || null;
  }

  // Write-only secret: never send empty string ""
  if (!isCli && cleanSecret.length > 0) {
    payload.secret = cleanSecret;
  }

  if (isCli && acknowledgeWarning) {
    payload.acknowledgeWarning = true;
  }

  if (scope === 'organization') {
    const tPerson = parsePositiveIntOrNull(dailyTokensPerson);
    const tTotal = parsePositiveIntOrNull(dailyTokensTotal);
    const dRuns = parsePositiveIntOrNull(dailyRuns);
    if (Number.isNaN(tPerson) || Number.isNaN(tTotal) || Number.isNaN(dRuns)) {
      return { errorKey: 'ui.aiSettings.errorLimitInvalid' };
    }
    if (tPerson !== null) payload.dailyTokensPerson = tPerson;
    if (tTotal !== null) payload.dailyTokensTotal = tTotal;
    if (dRuns !== null) payload.dailyRuns = dRuns;
  }

  return { payload };
}

export function openAiConnectionModal({
  scope = 'organization',
  existing = null,
  ownerEmail = '',
  cliStatus = null,
  state = null,
  isAlive: externalIsAlive = null,
  trackModal = null,
  onSaved,
}) {
  const isOrg = scope === 'organization';
  const isEdit = Boolean(existing);
  // The server's CLI connection belongs to the primary owner.
  const providers = !isOrg
    ? PERSONAL_PROVIDERS
    : ORG_PROVIDERS.filter((p) => state?.user?.isPrimaryOwner || !isCliProvider(p));
  const errHost = el('div');
  const expectedAccount = typeof state?.scoped?.activeAccount === 'function'
    ? state.scoped.activeAccount()
    : null;
  let modalClosed = false;

  const isAlive = () => {
    if (modalClosed) return false;
    if (typeof externalIsAlive === 'function' && !externalIsAlive()) return false;
    if (typeof state?.scoped?.activeAccount === 'function') {
      return state.scoped.activeAccount() === expectedAccount;
    }
    return true;
  };

  const clearSecret = () => {
    secretInput.value = '';
  };

  const setErr = (err) => {
    clearNode(errHost);
    if (!err) return;
    const text = typeof err === 'string'
      ? err
      : err instanceof ApiError
        ? err.message
        : String(err);
    errHost.appendChild(renderBanner({ type: 'error', text }));
  };

  const providerSel = el('select', {
    id: 'ai-conn-provider',
    className: 'select',
    disabled: isEdit,
    'data-testid': 'ai-conn-provider',
  }, providers.map((p) => {
    const codexBlocked = p === 'codex_cli' && cliStatus?.codex?.supported === false;
    return el('option', {
      value: p,
      selected: p === (existing?.provider || providers[0]),
      disabled: codexBlocked && existing?.provider !== p,
      text: codexBlocked
        ? `${providerLabel(p, t)} (${t('ui.aiSettings.unsupportedTag')})`
        : providerLabel(p, t),
    });
  }));

  const nameInput = el('input', {
    id: 'ai-conn-name',
    type: 'text',
    className: 'input',
    value: existing?.name || '',
    placeholder: t('ui.aiSettings.namePlaceholder'),
    'data-testid': 'ai-conn-name',
  });

  const modelInput = el('input', {
    id: 'ai-conn-model',
    type: 'text',
    className: 'input mono',
    value: existing?.model || '',
    placeholder: t('ui.aiSettings.modelPlaceholder'),
    'data-testid': 'ai-conn-model',
  });

  const baseUrlInput = el('input', {
    id: 'ai-conn-base-url',
    type: 'url',
    className: 'input mono',
    value: existing?.baseUrl || '',
    placeholder: t('ui.aiSettings.baseUrlPlaceholder'),
    'data-testid': 'ai-conn-base-url',
  });

  const secretInput = el('input', {
    id: 'ai-conn-secret',
    type: 'password',
    className: 'input',
    autocomplete: 'new-password',
    placeholder: existing?.hasSecret
      ? t('ui.aiSettings.secretSavedPlaceholder')
      : t('ui.aiSettings.secretPlaceholder'),
    'data-testid': 'ai-conn-secret',
  });

  const enabledCheck = el('input', {
    id: 'ai-conn-enabled',
    type: 'checkbox',
    checked: Boolean(existing?.enabled),
    'data-testid': 'ai-conn-enabled',
  });

  const warningCheck = el('input', {
    id: 'ai-conn-warning-ack',
    type: 'checkbox',
    checked: Boolean(existing?.warningAcknowledged),
    'data-testid': 'ai-conn-warning-ack',
  });

  const tokensPersonInput = el('input', {
    id: 'ai-conn-tokens-person',
    type: 'number',
    min: '1',
    className: 'input',
    value: existing?.dailyTokensPerson ? String(existing.dailyTokensPerson) : '',
    'data-testid': 'ai-conn-tokens-person',
  });

  const tokensTotalInput = el('input', {
    id: 'ai-conn-tokens-total',
    type: 'number',
    min: '1',
    className: 'input',
    value: existing?.dailyTokensTotal ? String(existing.dailyTokensTotal) : '',
    'data-testid': 'ai-conn-tokens-total',
  });

  const dailyRunsInput = el('input', {
    id: 'ai-conn-daily-runs',
    type: 'number',
    min: '1',
    className: 'input',
    value: existing?.dailyRuns ? String(existing.dailyRuns) : '',
    'data-testid': 'ai-conn-daily-runs',
  });

  const baseUrlField = el('div', { className: 'field' }, [
    el('label', { for: 'ai-conn-base-url', text: t('ui.aiSettings.baseUrlLabel') }),
    baseUrlInput,
    el('p', { className: 'field-hint', text: t('ui.aiSettings.baseUrlHint') }),
  ]);

  const secretField = el('div', { className: 'field' }, [
    el('label', { for: 'ai-conn-secret', text: t('ui.aiSettings.secretLabel') }),
    secretInput,
    el('p', { className: 'field-hint', text: t('ui.aiSettings.secretHint') }),
  ]);

  const warningBox = el('div', {
    className: 'ai-cli-warning-box form-stack-tight',
    'data-testid': 'ai-conn-cli-warning',
  }, [
    renderBanner({ type: 'warning', text: t('ui.aiSettings.cliSubscriptionWarning') }),
    el('label', { className: 'checkbox-row', for: 'ai-conn-warning-ack' }, [
      warningCheck,
      el('span', { text: t('ui.aiSettings.cliWarningAckLabel') }),
    ]),
  ]);

  const limitsGrid = isOrg
    ? el('div', { className: 'form-grid' }, [
        el('div', { className: 'field' }, [
          el('label', { for: 'ai-conn-tokens-person', text: t('ui.aiSettings.dailyTokensPersonLabel') }),
          tokensPersonInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'ai-conn-tokens-total', text: t('ui.aiSettings.dailyTokensTotalLabel') }),
          tokensTotalInput,
        ]),
        el('div', { className: 'field' }, [
          el('label', { for: 'ai-conn-daily-runs', text: t('ui.aiSettings.dailyRunsLabel') }),
          dailyRunsInput,
        ]),
      ])
    : null;

  const syncVisibility = () => {
    const prov = providerSel.value;
    const isCli = isCliProvider(prov);
    baseUrlField.hidden = !isOrg || isCli || (prov !== 'openai_compatible' && !existing?.baseUrl);
    secretField.hidden = isCli;
    warningBox.hidden = !isCli;
  };
  providerSel.addEventListener('change', syncVisibility);
  syncVisibility();

  let closeModal = () => {};
  const saveBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    'data-testid': 'ai-conn-save',
    text: t('ui.common.save'),
    onClick: async () => {
      setErr(null);
      const { payload, errorKey } = buildConnectionPayload({
        existing,
        scope,
        provider: providerSel.value,
        name: nameInput.value,
        model: modelInput.value,
        baseUrl: baseUrlInput.value,
        secret: secretInput.value,
        enabled: enabledCheck.checked,
        acknowledgeWarning: warningCheck.checked,
        dailyTokensPerson: tokensPersonInput.value,
        dailyTokensTotal: tokensTotalInput.value,
        dailyRuns: dailyRunsInput.value,
      });
      if (errorKey) {
        setErr(t(errorKey));
        return;
      }

      if (!isAlive()) {
        clearSecret();
        closeModal('account-changed');
        return;
      }
      saveBtn.disabled = true;
      try {
        const exec = () => {
          if (!isAlive()) throw new ApiError(0, 'aborted', 'Session changed.');
          return isEdit
            ? api.patch(`/api/ai/connections/${encodeURIComponent(existing.id)}`, payload)
            : api.post('/api/ai/connections', payload);
        };
        const saved = isOrg ? await runWithReauth(ownerEmail, exec) : await exec();
        clearSecret();
        if (!isAlive()) {
          closeModal('account-changed');
          return;
        }
        closeModal('saved');
        if (typeof onSaved === 'function') await onSaved(saved);
      } catch (err) {
        if (!isAlive()) {
          clearSecret();
          closeModal('account-changed');
          return;
        }
        setErr(err);
      } finally {
        saveBtn.disabled = false;
      }
    },
  });

  const body = el('div', { className: 'form-stack', 'data-testid': 'ai-conn-modal' }, [
    errHost,
    el('div', { className: 'form-grid' }, [
      el('div', { className: 'field' }, [
        el('label', { for: 'ai-conn-provider', text: t('ui.aiSettings.providerLabel') }),
        providerSel,
      ]),
      el('div', { className: 'field' }, [
        el('label', { for: 'ai-conn-name', text: t('ui.aiSettings.nameLabel') }),
        nameInput,
      ]),
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'ai-conn-model', text: t('ui.aiSettings.modelLabel') }),
      modelInput,
    ]),
    baseUrlField,
    secretField,
    warningBox,
    limitsGrid,
    el('label', { className: 'checkbox-row', for: 'ai-conn-enabled' }, [
      enabledCheck,
      el('span', { text: t('ui.aiSettings.enabledLabel') }),
    ]),
  ]);

  const rawClose = openModal({
    title: isEdit
      ? t('ui.aiSettings.editConnTitle')
      : isOrg
        ? t('ui.aiSettings.addOrgConnTitle')
        : t('ui.aiSettings.addPersonalConnTitle'),
    closeLabel: t('ui.common.close'),
    body,
    onClose: () => {
      modalClosed = true;
      clearSecret();
    },
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      saveBtn,
    ],
  });
  closeModal = typeof trackModal === 'function' ? trackModal(rawClose, clearSecret) : rawClose;
  return closeModal;
}

export function renderConnectionRow(conn, { isOrg, ownerEmail, cliStatus, state = null, isAlive = null, trackModal = null, notify, onChanged, onError }) {
  const usage = conn.usageToday || { runs: 0, inputTokens: 0, outputTokens: 0 };
  // Another Master Admin may only turn a CLI connection off.
  const primaryOnly = isCliProvider(conn.provider) && !state?.user?.isPrimaryOwner;
  const statusBadge = primaryOnly
    ? el('span', {
        className: 'muted-text', 'data-testid': `ai-conn-primary-only-${conn.id}`,
        text: t('ui.aiSettings.cliPrimaryOnly'),
      })
    : conn.usable
    ? el('span', { className: 'badge badge-success', text: t('ui.aiSettings.statusUsable') })
    : el('span', {
        className: conn.enabled ? 'badge badge-warning' : 'badge badge-neutral',
        text: conn.unusableReason
          ? unusableReasonLabel(conn.unusableReason, t)
          : conn.enabled
            ? t('ui.aiSettings.statusNotUsable')
            : t('ui.aiSettings.statusDisabled'),
      });

  const testBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': `ai-conn-test-${conn.id}`,
    text: t('ui.aiSettings.testBtn'),
    onClick: async () => {
      onError?.(null);
      testBtn.disabled = true;
      try {
        const res = await api.post(`/api/ai/connections/${encodeURIComponent(conn.id)}/test`, {});
        if (res?.ok) {
          notify?.('success', t('ui.aiSettings.testOk', { name: conn.name }));
        } else {
          const code = res?.code || 'provider_error';
          onError?.(t('ui.aiSettings.testFailed', { name: conn.name, code }));
        }
      } catch (err) {
        onError?.(err instanceof ApiError ? err.message : String(err));
      } finally {
        testBtn.disabled = false;
      }
    },
  });

  const toggleBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': `ai-conn-toggle-${conn.id}`,
    text: conn.enabled ? t('ui.aiSettings.disableBtn') : t('ui.aiSettings.enableBtn'),
    onClick: async () => {
      onError?.(null);
      if (!conn.enabled && isCliProvider(conn.provider) && !conn.warningAcknowledged) {
        openAiConnectionModal({
          scope: conn.scope || (isOrg ? 'organization' : 'personal'),
          existing: { ...conn, enabled: true },
          ownerEmail,
          cliStatus,
          state,
          isAlive,
          trackModal,
          onSaved: async () => {
            notify?.('success', t('ui.aiSettings.savedNotice'));
            await onChanged?.();
          },
        });
        return;
      }
      toggleBtn.disabled = true;
      try {
        const exec = () => api.patch(`/api/ai/connections/${encodeURIComponent(conn.id)}`, {
          enabled: !conn.enabled,
        });
        if (isOrg) await runWithReauth(ownerEmail, exec);
        else await exec();
        notify?.('success', t('ui.aiSettings.savedNotice'));
        await onChanged?.();
      } catch (err) {
        onError?.(err instanceof ApiError ? err.message : String(err));
      } finally {
        toggleBtn.disabled = false;
      }
    },
  });

  const editBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': `ai-conn-edit-${conn.id}`,
    text: t('ui.common.edit'),
    onClick: () => {
      openAiConnectionModal({
        scope: conn.scope || (isOrg ? 'organization' : 'personal'),
        existing: conn,
        ownerEmail,
        cliStatus,
        state,
        isAlive,
        trackModal,
        onSaved: async () => {
          notify?.('success', t('ui.aiSettings.savedNotice'));
          await onChanged?.();
        },
      });
    },
  });

  const deleteBtn = el('button', {
    type: 'button',
    className: 'btn btn-danger btn-sm',
    'data-testid': `ai-conn-delete-${conn.id}`,
    text: t('ui.common.delete'),
    onClick: async () => {
      const ok = await confirmDialog({
        title: t('ui.common.delete'),
        message: t('ui.aiSettings.deleteConfirm', { name: conn.name }),
        confirmLabel: t('ui.common.delete'),
        cancelLabel: t('ui.common.cancel'),
        danger: true,
      });
      if (!ok) return;
      onError?.(null);
      deleteBtn.disabled = true;
      try {
        const exec = () => api.delete(`/api/ai/connections/${encodeURIComponent(conn.id)}`);
        if (isOrg) await runWithReauth(ownerEmail, exec);
        else await exec();
        notify?.('success', t('ui.aiSettings.deletedNotice'));
        await onChanged?.();
      } catch (err) {
        onError?.(err instanceof ApiError ? err.message : String(err));
      } finally {
        deleteBtn.disabled = false;
      }
    },
  });

  const limitParts = [];
  if (conn.dailyTokensPerson) limitParts.push(t('ui.aiSettings.limitTokensPersonShort', { count: conn.dailyTokensPerson }));
  if (conn.dailyTokensTotal) limitParts.push(t('ui.aiSettings.limitTokensTotalShort', { count: conn.dailyTokensTotal }));
  if (conn.dailyRuns) limitParts.push(t('ui.aiSettings.limitRunsShort', { count: conn.dailyRuns }));

  return el('tr', { 'data-testid': `ai-conn-row-${conn.id}` }, [
    el('td', { 'data-label': t('ui.aiSettings.colName') }, [
      el('strong', { text: conn.name || '' }),
      conn.baseUrl ? el('div', { className: 'muted-text mono', text: conn.baseUrl }) : null,
    ]),
    el('td', { 'data-label': t('ui.aiSettings.colProvider') }, [
      el('div', { text: providerLabel(conn.provider, t) }),
      el('div', { className: 'muted-text mono', text: conn.model || '' }),
    ]),
    el('td', { 'data-label': t('ui.aiSettings.colStatus') }, [
      statusBadge,
      !isCliProvider(conn.provider)
        ? el('div', {
            className: 'muted-text',
            text: conn.hasSecret ? t('ui.aiSettings.secretSaved') : t('ui.aiSettings.secretMissing'),
          })
        : null,
    ]),
    el('td', { 'data-label': t('ui.aiSettings.colUsage') }, [
      el('div', {
        text: t('ui.aiSettings.usageSummary', {
          runs: usage.runs || 0,
          input: usage.inputTokens || 0,
          output: usage.outputTokens || 0,
        }),
      }),
      limitParts.length > 0
        ? el('div', { className: 'muted-text', text: limitParts.join(' · ') })
        : null,
    ]),
    el('td', { 'data-label': t('ui.settings.users.colActions') }, [
      el('div', { className: 'row-actions' }, primaryOnly
        ? [conn.enabled ? toggleBtn : null]
        : [testBtn, toggleBtn, editBtn, deleteBtn]),
    ]),
  ]);
}

async function copySignInCommand(cmd, notify) {
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(cmd);
      notify?.('success', t('ui.aiTools.copied'));
      return;
    }
  } catch {
    // Fallback below
  }
  notify?.('warning', t('ui.aiTools.copyFailed'));
}

export function mountAiSettingsSection(container, { state, notify }) {
  let cancelled = false;
  let connections = [];
  let settings = { retentionDays: 30, canManage: false };
  let cliStatus = null;
  const ownerEmail = state.user?.email || '';
  const isPrimaryOwner = Boolean(state.user?.isPrimaryOwner);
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
        try { clearSecretFn(); } catch { /* ignore */ }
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

  const errHost = el('div');
  const connHost = el('div');
  const retentionHost = el('div');
  const cliHost = el('div');

  const setError = (err) => {
    clearNode(errHost);
    if (!err) return;
    const text = typeof err === 'string'
      ? err
      : err instanceof ApiError
        ? err.message
        : String(err);
    errHost.appendChild(renderBanner({ type: 'error', text }));
  };

  function renderConnections() {
    clearNode(connHost);
    const orgConns = connections.filter((c) => c.scope === 'organization');
    if (orgConns.length === 0) {
      connHost.appendChild(
        el('p', { className: 'muted-text', 'data-testid': 'ai-org-conns-empty', text: t('ui.aiSettings.emptyOrgConns') }),
      );
      return;
    }
    connHost.appendChild(
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table', 'data-testid': 'ai-org-conns-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.aiSettings.colName') }),
            el('th', { text: t('ui.aiSettings.colProvider') }),
            el('th', { text: t('ui.aiSettings.colStatus') }),
            el('th', { text: t('ui.aiSettings.colUsage') }),
            el('th', { text: t('ui.settings.users.colActions') }),
          ])),
          el('tbody', null, orgConns.map((c) => renderConnectionRow(c, {
            isOrg: true,
            ownerEmail,
            cliStatus,
            state,
            isAlive,
            trackModal,
            notify,
            onChanged: load,
            onError: setError,
          }))),
        ]),
      ]),
    );
  }

  function renderRetention() {
    clearNode(retentionHost);
    const input = el('input', {
      id: 'ai-retention-days',
      type: 'number',
      min: '1',
      max: '3650',
      className: 'input ai-retention-input',
      value: String(settings.retentionDays ?? 30),
      'data-testid': 'ai-retention-days',
    });
    const saveBtn = el('button', {
      type: 'submit',
      className: 'btn btn-primary btn-sm',
      'data-testid': 'ai-retention-save',
      text: t('ui.common.save'),
    });
    const form = el('form', {
      className: 'form-stack-tight',
      novalidate: true,
      onSubmit: async (ev) => {
        ev.preventDefault();
        setError(null);
        const days = parsePositiveIntOrNull(input.value);
        if (days === null || Number.isNaN(days) || days > 3650) {
          setError(t('ui.aiSettings.errorRetentionInvalid'));
          return;
        }
        saveBtn.disabled = true;
        try {
          const updated = await runWithReauth(ownerEmail, () =>
            api.put('/api/ai/settings', { retentionDays: days }),
          );
          settings = { ...settings, ...(updated || { retentionDays: days }) };
          notify?.('success', t('ui.aiSettings.retentionSaved'));
          renderRetention();
        } catch (err) {
          setError(err);
        } finally {
          saveBtn.disabled = false;
        }
      },
    }, [
      el('div', { className: 'field' }, [
        el('label', { for: 'ai-retention-days', text: t('ui.aiSettings.retentionDaysLabel') }),
        el('div', { className: 'row-actions' }, [input, saveBtn]),
        el('p', { className: 'field-hint', text: t('ui.aiSettings.retentionDaysHint') }),
      ]),
    ]);
    retentionHost.appendChild(form);
  }

  function renderCliStatus() {
    clearNode(cliHost);
    if (!cliStatus) {
      cliHost.appendChild(el('p', { className: 'muted-text', text: t('ui.aiSettings.cliStatusUnavailable') }));
      return;
    }
    const claude = cliStatus.claude || {};
    const codex = cliStatus.codex || {};
    const checks = Array.isArray(claude.checks) ? claude.checks : [];

    const [signInClass, signInLabel] = claude.signedIn === true
      ? ['badge badge-success', t('ui.aiSettings.cliSignedInYes')]
      : claude.signedIn === false
        ? ['badge badge-warning', t('ui.aiSettings.cliSignedInNo')]
        : ['badge badge-neutral', t('ui.aiSettings.cliSignedInUnknown')];

    const claudeCard = el('div', { className: 'form-stack-tight', 'data-testid': 'ai-cli-claude-status' }, [
      el('div', { className: 'row-actions' }, [
        el('strong', { text: providerLabel('claude_cli', t) }),
        el('span', {
          className: claude.ready ? 'badge badge-success' : 'badge badge-warning',
          text: claude.ready ? t('ui.aiSettings.cliReady') : t('ui.aiSettings.cliNotReady'),
        }),
        claude.version
          ? el('span', { className: 'badge badge-neutral mono', text: String(claude.version) })
          : null,
      ]),
      el('p', {
        className: 'muted-text',
        text: t('ui.aiSettings.cliMetaSummary', {
          installed: claude.installed ? t('ui.common.yes') : t('ui.common.no'),
          supported: claude.supported ? t('ui.common.yes') : t('ui.common.no'),
        }),
      }),
      checks.length > 0
        ? el('ul', { className: 'ai-cli-check-list', 'data-testid': 'ai-cli-checks' }, checks.map((chk) =>
            el('li', { className: 'ai-cli-check-row', 'data-testid': `ai-cli-check-${chk.id}` }, [
              el('span', {
                className: chk.ok ? 'badge badge-success' : 'badge badge-danger',
                text: chk.ok ? t('ui.aiSettings.checkPass') : t('ui.aiSettings.checkFail'),
              }),
              el('span', { text: cliCheckLabel(chk.id, t) }),
              chk.detailCode
                ? el('span', { className: 'muted-text mono', text: cliDetailCodeLabel(chk.detailCode, t) })
                : null,
            ]),
          ))
        : null,
      claude.signInCommand
        ? el('div', { className: 'field' }, [
            el('label', { text: t('ui.aiSettings.cliSignInCommandLabel') }),
            el('div', { className: 'row-actions' }, [
              el('span', { className: signInClass, 'data-testid': 'ai-cli-signin-state', text: signInLabel }),
              el('button', {
                type: 'button',
                className: 'btn btn-sm',
                'data-testid': 'ai-cli-check-again',
                text: t('ui.aiSettings.cliCheckAgain'),
                onClick: (event) => {
                  event.currentTarget.disabled = true;
                  void loadCliStatus(true);
                },
              }),
            ]),
            el('div', { className: 'row-actions' }, [
              el('pre', { className: 'code-preview ai-cli-cmd', 'data-testid': 'ai-cli-signin-cmd' }, [
                el('code', { text: String(claude.signInCommand) }),
              ]),
              el('button', {
                type: 'button',
                className: 'btn btn-sm',
                'data-testid': 'ai-cli-copy-cmd',
                text: t('ui.aiSettings.copyCommandBtn'),
                onClick: () => { void copySignInCommand(String(claude.signInCommand), notify); },
              }),
            ]),
          ])
        : null,
    ]);

    const codexCard = el('div', { className: 'form-stack-tight ai-cli-codex-box', 'data-testid': 'ai-cli-codex-status' }, [
      el('div', { className: 'row-actions' }, [
        el('strong', { text: providerLabel('codex_cli', t) }),
        el('span', { className: 'badge badge-neutral', text: t('ui.aiSettings.unsupportedTag') }),
      ]),
      el('p', {
        className: 'muted-text',
        text: codex.reason
          ? cliDetailCodeLabel(codex.reason, t)
          : t('ui.aiSettings.codexOffNotice'),
      }),
    ]);

    cliHost.appendChild(claudeCard);
    cliHost.appendChild(codexCard);
  }

  // The server may ask the CLI, which takes a while: the page does not wait for it.
  async function loadCliStatus(again = false) {
    if (!isPrimaryOwner) return;
    const res = await api
      .get(again ? '/api/ai/cli-status?again=true' : '/api/ai/cli-status')
      .catch(() => null);
    if (cancelled) return;
    cliStatus = res;
    renderConnections();
    renderCliStatus();
  }

  async function load() {
    setError(null);
    clearNode(connHost);
    connHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
    try {
      const [connRes, settingsRes] = await Promise.all([
        api.get('/api/ai/connections'),
        api.get('/api/ai/settings'),
      ]);
      if (cancelled) return;
      connections = Array.isArray(connRes?.data) ? connRes.data : [];
      if (settingsRes && typeof settingsRes === 'object') {
        settings = settingsRes;
      }
      renderConnections();
      renderRetention();
      clearNode(cliHost);
      cliHost.appendChild(isPrimaryOwner
        ? el('p', { className: 'muted-text', text: t('ui.common.loading') })
        : el('p', {
          className: 'muted-text', 'data-testid': 'ai-cli-primary-only', text: t('ui.aiSettings.cliPrimaryOnly'),
        }));
      void loadCliStatus();
    } catch (err) {
      if (cancelled) return;
      clearNode(connHost);
      setError(err);
    }
  }

  container.appendChild(
    el('div', { className: 'form-stack', 'data-testid': 'settings-ai-view' }, [
      errHost,
      el('section', { className: 'card form-stack', 'data-testid': 'settings-ai-connections-card' }, [
        el('div', { className: 'page-header' }, [
          el('div', null, [
            el('h2', { className: 'card-title', text: t('ui.aiSettings.title') }),
            el('p', { className: 'card-desc', text: t('ui.aiSettings.subtitle') }),
          ]),
          el('div', { className: 'page-actions' }, [
            el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.refresh'), onClick: load }),
            el('button', {
              type: 'button',
              className: 'btn btn-primary btn-sm',
              'data-testid': 'btn-add-ai-connection',
              text: t('ui.aiSettings.addBtn'),
              onClick: () => {
                openAiConnectionModal({
                  scope: 'organization',
                  ownerEmail,
                  cliStatus,
                  state,
                  isAlive,
                  trackModal,
                  onSaved: async () => {
                    notify?.('success', t('ui.aiSettings.savedNotice'));
                    await load();
                  },
                });
              },
            }),
          ]),
        ]),
        connHost,
      ]),
      el('section', { className: 'card form-stack', 'data-testid': 'settings-ai-retention-card' }, [
        el('h2', { className: 'card-title', text: t('ui.aiSettings.retentionTitle') }),
        el('p', { className: 'card-desc', text: t('ui.aiSettings.retentionDesc') }),
        retentionHost,
      ]),
      el('section', { className: 'card form-stack', 'data-testid': 'settings-ai-cli-card' }, [
        el('div', { className: 'page-header' }, [
          el('div', null, [
            el('h2', { className: 'card-title', text: t('ui.aiSettings.cliStatusTitle') }),
            isPrimaryOwner ? el('p', { className: 'card-desc', text: t('ui.aiSettings.cliStatusDesc') }) : null,
          ]),
        ]),
        cliHost,
      ]),
    ]),
  );

  void load();
  return () => {
    unsubClear();
    teardownAll();
  };
}
