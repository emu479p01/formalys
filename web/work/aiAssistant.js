/**
 * Work Assistant panel (1.4.0) for the running app.
 *
 * Contract routes:
 *  - GET    /api/ai/assistant?app=
 *  - POST   /api/ai/connections/{id}/consent { accept: true, scope: "records" }
 *  - GET    /api/ai/conversations?app=&mode=assistant
 *  - POST   /api/ai/conversations { app, connectionId, mode: "assistant" }
 *  - GET    /api/ai/conversations/{id}
 *  - DELETE /api/ai/conversations/{id}
 *  - POST   /api/ai/conversations/{id}/messages { text } -> 202 { runId }
 *  - GET    /api/ai/runs/{id}?after=SEQ&wait=15
 *  - POST   /api/ai/runs/{id}/stop
 *  - GET    /api/ai/record-proposals/{id}
 *  - POST   /api/ai/record-proposals/{id}/confirm
 *  - POST   /api/ai/record-proposals/{id}/discard
 *
 * Security rule: All AI text is untrusted — rendered strictly via text nodes.
 */

import { el, clearNode, renderBanner, confirmDialog } from '../core/dom.js';
import { t, getLocale } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderRichText } from '../core/richText.js';
import {
  LONG_POLL_WAIT_SECONDS,
  HIDDEN_PAUSE_MS,
  MAX_POLL_ERRORS,
  idKey,
  findById,
  endReasonLabel,
  toolDisplayName,
  advanceRunCursor,
  reconcileToolSteps,
  renderSafeMessageText,
  toolStepNote,
  titleConversation,
  shouldSendOnComposerKey,
  nextPollBackoffMs,
  isSheetViewport,
  createSheetKeyHandler,
} from '../core/aiChatShared.js';

export const RECORD_SAVED_EVENT = 'formalys:record-saved';

export const PROPOSAL_STATUSES = [
  'pending',
  'saving',
  'confirmed',
  'discarded',
  'stale',
  'expired',
  'failed',
];

export function formatProposalValue(val) {
  if (val === null || val === undefined || val === '') return '—';
  if (typeof val === 'boolean') return val ? t('ui.common.yes') : t('ui.common.no');
  if (typeof val === 'object') {
    try {
      return JSON.stringify(val);
    } catch {
      return String(val);
    }
  }
  return String(val);
}

/** Values longer than this start folded; the whole text is one click away. */
const FOLD_AFTER = 300;

function proposalValueCell({ attrs, text, open = false, onToggle }) {
  if (text.length <= FOLD_AFTER) return el('td', { ...attrs, text });
  const details = el('details', { className: 'ai-rec-long', open: open || undefined }, [
    el('summary', null, [
      el('span', { text: `${text.slice(0, FOLD_AFTER)}… ` }),
      el('span', {
        className: 'ai-rec-long-more',
        text: t('ui.aiAssistant.showFullValue', { count: text.length }),
      }),
    ]),
    el('div', { className: 'ai-rec-long-text', text }),
  ]);
  details.addEventListener('toggle', () => onToggle?.(details.open));
  return el('td', attrs, [details]);
}

export function findRecordHref(meta, appName, tableName, recordId) {
  if (!tableName || recordId === null || recordId === undefined || recordId === '') return null;
  const forms = Array.isArray(meta?.forms) ? meta.forms : [];
  const match = forms.find((f) => f && f.table === tableName && (!f.app || f.app === appName));
  if (!match) return null;
  const app = appName || match.app;
  if (!app) return null;
  return `/app/${encodeURIComponent(app)}/form/${encodeURIComponent(match.name)}/${encodeURIComponent(String(recordId))}`;
}

export function proposalStatusBadgeClass(status) {
  if (status === 'confirmed') return 'badge badge-success';
  if (status === 'saving' || status === 'pending') return 'badge badge-info';
  if (status === 'stale' || status === 'expired') return 'badge badge-warning';
  if (status === 'failed') return 'badge badge-danger';
  return 'badge badge-neutral';
}

export function proposalStatusLabel(status, translate = t) {
  const key = `ui.aiAssistant.proposalStatus.${status}`;
  const label = translate(key);
  return label === key ? String(status || '') : label;
}

export function recordProposalFingerprint(prop) {
  if (!prop) return '';
  return JSON.stringify({
    id: prop.id,
    status: prop.status,
    errorCode: prop.errorCode || null,
    resultRecordId: prop.resultRecordId || null,
    fields: prop.fields || [],
  });
}

export function normalizeAssistantAvailability(payload) {
  const available = Boolean(payload?.available);
  const reason = typeof payload?.reason === 'string' && payload.reason ? payload.reason : null;
  const connections = Array.isArray(payload?.connections) ? payload.connections : [];
  return { available, reason, connections };
}

export function dispatchRecordSaved({ app, table, recordId, op }) {
  if (typeof window === 'undefined' || typeof window.dispatchEvent !== 'function') return;
  window.dispatchEvent(
    new CustomEvent(RECORD_SAVED_EVENT, {
      detail: { app, table, recordId, op },
    }),
  );
}

export function renderRecordProposalCard({
  proposal,
  meta,
  appName,
  busy = false,
  onConfirm,
  onDiscard,
  onRetryLoad,
  openValues = new Set(),
}) {
  if (!proposal) {
    return el('div', {
      className: 'ai-chat-proposal ai-rec-proposal',
      'data-testid': 'ai-record-proposal-loading',
    }, [el('p', { className: 'muted-text', text: t('ui.common.loading') })]);
  }

  const propId = idKey(proposal.id);
  const status = busy ? 'saving' : String(proposal.status || 'pending');
  const isUpdate = proposal.op === 'update';
  const titleText = isUpdate
    ? t('ui.aiAssistant.proposalUpdateTitle', {
        table: proposal.tableLabel || proposal.table || '',
        id: proposal.recordId ?? '',
      })
    : t('ui.aiAssistant.proposalCreateTitle', {
        table: proposal.tableLabel || proposal.table || '',
      });

  const fields = Array.isArray(proposal.fields) ? proposal.fields : [];
  const rows = fields.map((f) => {
    const cell = (side, label) => {
      const key = `${propId}:${f.name}:${side}`;
      return proposalValueCell({
        attrs: { 'data-label': label, className: `ai-rec-${side}` },
        text: formatProposalValue(f[side]),
        open: openValues.has(key),
        onToggle: (open) => (open ? openValues.add(key) : openValues.delete(key)),
      });
    };
    return el('tr', { 'data-testid': `ai-rec-prop-field-${propId}-${f.name}` }, [
      el('td', { 'data-label': t('ui.aiAssistant.colField'), text: f.label || f.name || '' }),
      isUpdate ? cell('before', t('ui.aiAssistant.colBefore')) : null,
      cell('after', t('ui.aiAssistant.colAfter')),
    ]);
  });

  const linkTargetId = proposal.resultRecordId ?? (isUpdate ? proposal.recordId : null);
  const recordHref = status === 'confirmed'
    ? findRecordHref(meta, proposal.app || appName, proposal.table, linkTargetId)
    : null;

  const card = el('article', {
    className: `ai-chat-proposal ai-rec-proposal ai-rec-status-${status}`,
    'data-testid': `ai-record-proposal-${propId}`,
    'data-status': status,
  }, [
    el('div', { className: 'ai-chat-proposal-head' }, [
      el('strong', { 'data-testid': `ai-rec-prop-title-${propId}`, text: titleText }),
      el('span', {
        className: proposalStatusBadgeClass(status),
        'data-testid': `ai-rec-prop-status-${propId}`,
        text: proposalStatusLabel(status),
      }),
    ]),
    fields.length > 0
      ? el('table', { className: 'data-table ai-rec-diff-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.aiAssistant.colField') }),
            isUpdate ? el('th', { text: t('ui.aiAssistant.colBefore') }) : null,
            el('th', { text: t('ui.aiAssistant.colAfter') }),
          ])),
          el('tbody', null, rows),
        ])
      : el('p', { className: 'muted-text', text: t('ui.aiAssistant.proposalNoFields') }),
    el('p', {
      className: 'field-hint ai-rec-rules-note',
      'data-testid': `ai-rec-prop-note-${propId}`,
      text: t('ui.aiAssistant.proposalRulesNote'),
    }),
  ]);

  if (status === 'stale') {
    card.appendChild(renderBanner({ type: 'warning', text: t('ui.aiAssistant.proposalStaleDesc') }));
  } else if (status === 'expired') {
    card.appendChild(renderBanner({ type: 'warning', text: t('ui.aiAssistant.proposalExpiredDesc') }));
  } else if (status === 'failed') {
    const code = proposal.errorCode ? ` (${proposal.errorCode})` : '';
    card.appendChild(renderBanner({
      type: 'error',
      text: `${t('ui.aiAssistant.proposalFailedDesc')}${code}`,
    }));
  }

  if (status === 'confirmed' && recordHref) {
    card.appendChild(
      el('div', { className: 'row-actions' }, [
        el('a', {
          href: recordHref,
          className: 'btn btn-sm btn-primary',
          'data-nav': 'true',
          'data-testid': `ai-rec-prop-open-${propId}`,
          text: t('ui.aiAssistant.openSavedRecord'),
        }),
      ]),
    );
  }

  if (status === 'pending' || status === 'saving') {
    card.appendChild(
      el('div', { className: 'row-actions ai-rec-actions' }, [
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
          disabled: busy,
          'data-testid': `ai-rec-prop-confirm-${propId}`,
          text: busy ? t('ui.aiAssistant.proposalStatus.saving') : t('ui.aiAssistant.confirmBtn'),
          onClick: () => onConfirm?.(proposal),
        }),
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          disabled: busy,
          'data-testid': `ai-rec-prop-discard-${propId}`,
          text: t('ui.aiAssistant.discardBtn'),
          onClick: () => onDiscard?.(proposal),
        }),
      ]),
    );
  } else if (status === 'failed' && onRetryLoad) {
    card.appendChild(
      el('div', { className: 'row-actions ai-rec-actions' }, [
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          'data-testid': `ai-rec-prop-retry-${propId}`,
          text: t('ui.common.retry'),
          onClick: () => onRetryLoad(proposal),
        }),
      ]),
    );
  }

  return card;
}

/**
 * Checks assistant availability for an app via GET /api/ai/assistant?app=.
 * Never throws; returns a safe unavailable object on errors.
 */
export async function fetchAssistantAvailability(appName) {
  if (!appName) return { available: false, reason: 'no_access', connections: [] };
  try {
    const res = await api.get(`/api/ai/assistant?app=${encodeURIComponent(appName)}`);
    const avail = normalizeAssistantAvailability(res);
    // Without a connection the panel is still the way to delete what was said before.
    if (avail.reason === 'no_connection') {
      const list = await api.get(`/api/ai/conversations?app=${encodeURIComponent(appName)}&mode=assistant`);
      avail.hasHistory = Array.isArray(list?.data) && list.data.length > 0;
    }
    return avail;
  } catch {
    return { available: false, reason: null, connections: [] };
  }
}

function destinationLabel(conn) {
  if (conn.provider === 'openai_compatible') {
    return t('ui.aiAssistant.destinationCompatible', { host: conn.destinationHost || '' });
  }
  if (conn.provider === 'anthropic') return 'Anthropic';
  if (conn.provider === 'openai') return 'OpenAI';
  return t('ui.aiAssistant.destinationCli');
}

/** The server no longer lets this person see it, or no longer has it. */
function isDenied(err) {
  return err instanceof ApiError && (err.status === 403 || err.status === 404);
}

export function createWorkAssistantPanel({
  state,
  appName,
  appLabel,
  initialConnections = [],
  notify,
  announce,
  onClose,
  onUnavailable,
}) {
  let destroyed = false;
  let openState = true;
  let viewGen = 0;

  let connections = Array.isArray(initialConnections) ? [...initialConnections] : [];
  let conversations = [];
  let selectedConnectionId = null;
  let activeConversationId = null;
  let activeConversation = null;
  let proposalsById = new Map();
  let busyProposalIds = new Set();
  // The load in flight for each card. Removing an entry discards that load's answer.
  const proposalLoads = new Map();
  let accessGen = 0;
  let deleting = false;
  const openValues = new Set();
  let draftsByConv = new Map();

  let activeRunId = null;
  let lastSeq = 0;
  let seenSeqs = new Set();
  let polling = false;
  let pollToken = 0;
  let activeAbort = null;
  let pollErrorCount = 0;
  let pollTimer = null;

  let streamingRunId = null;
  let streamingText = '';
  let streamingTools = [];
  let streamingBubbleEl = null;

  let lastEndReason = null;
  let sending = false;
  let loading = false;
  let convLoading = false;
  let errorText = '';
  let noticeText = '';
  let hiddenSince = null;
  let hiddenPaused = false;
  let pausedRunId = null;

  const isMasterAdmin = Boolean(state?.user?.isMasterAdmin);
  const currentApp = appName || '';
  const currentAppLabel = appLabel || currentApp;

  const root = el('aside', {
    className: 'ai-chat-panel ai-assistant-panel',
    'aria-label': t('ui.aiAssistant.title'),
    'data-testid': 'ai-assistant-panel',
  });

  const headerHost = el('div', { className: 'ai-chat-header' });
  const controlsHost = el('div', { className: 'ai-chat-controls' });
  const bannerHost = el('div', { className: 'ai-chat-banners', 'aria-live': 'polite' });
  const bodyHost = el('div', {
    className: 'ai-chat-messages',
    'aria-live': 'polite',
    'data-testid': 'ai-assistant-messages',
  });
  const footerHost = el('div', { className: 'ai-chat-composer' });

  root.appendChild(headerHost);
  root.appendChild(controlsHost);
  root.appendChild(bannerHost);
  root.appendChild(bodyHost);
  root.appendChild(footerHost);

  function draftKeyForCurrent() {
    return activeConversationId !== null ? `conv:${idKey(activeConversationId)}` : `new:${currentApp}`;
  }

  function effectiveConnection() {
    if (activeConversation?.connectionId !== undefined && activeConversation?.connectionId !== null) {
      return findById(connections, activeConversation.connectionId);
    }
    if (selectedConnectionId !== null) {
      return findById(connections, selectedConnectionId);
    }
    return connections[0] || null;
  }

  function updateModalSemantics() {
    if (openState && isSheetViewport()) {
      root.setAttribute('role', 'dialog');
      root.setAttribute('aria-modal', 'true');
      root.classList.add('is-sheet');
    } else {
      root.setAttribute('role', 'complementary');
      root.removeAttribute('aria-modal');
      root.classList.remove('is-sheet');
    }
  }

  function renderBanners() {
    clearNode(bannerHost);
    if (errorText) {
      bannerHost.appendChild(renderBanner({ type: 'error', text: errorText }));
    }
    if (noticeText) {
      bannerHost.appendChild(renderBanner({ type: 'info', text: noticeText }));
    }
  }

  function renderHeader() {
    clearNode(headerHost);
    headerHost.appendChild(
      el('div', { className: 'ai-chat-title-wrap' }, [
        el('h2', { className: 'ai-chat-title', text: t('ui.aiAssistant.title') }),
        el('span', { className: 'badge badge-neutral', text: currentAppLabel }),
      ]),
    );
    headerHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        'aria-label': t('ui.aiAssistant.closeLabel'),
        'data-testid': 'ai-assistant-close-btn',
        text: '×',
        onClick: () => onClose?.(),
      }),
    );
  }

  function renderControls() {
    clearNode(controlsHost);
    if (connections.length === 0 && conversations.length === 0) return;
    const locked = convLoading || Boolean(activeRunId) || sending || deleting;

    const connSelect = el('select', {
      className: 'input input-sm ai-chat-select',
      'aria-label': t('ui.aiAssistant.connectionLabel'),
      'data-testid': 'ai-assistant-connection-select',
      disabled: Boolean(activeConversation) || locked,
      onChange: (ev) => {
        const picked = findById(connections, ev.target.value);
        selectedConnectionId = picked ? picked.id : null;
        renderBody();
        renderComposer();
      },
    }, connections.map((c) => el('option', {
      value: idKey(c.id),
      selected: idKey(c.id) === idKey(effectiveConnection()?.id),
      text: `${c.name || c.provider} (${c.model || ''})`,
    })));

    const convSelect = el('select', {
      className: 'input input-sm ai-chat-select',
      'aria-label': t('ui.aiAssistant.conversationLabel'),
      'data-testid': 'ai-assistant-conversation-select',
      disabled: locked,
      onChange: (ev) => {
        const raw = ev.target.value;
        if (!raw) {
          startNewDraft();
          return;
        }
        const picked = findById(conversations, raw);
        if (picked) void selectConversation(picked.id);
      },
    }, [
      el('option', {
        value: '',
        selected: activeConversationId === null,
        text: t('ui.aiAssistant.newConversationOption'),
      }),
      ...conversations.map((c) => el('option', {
        value: idKey(c.id),
        selected: idKey(c.id) === idKey(activeConversationId),
        text: c.available === false
          ? t('ui.aiAssistant.unavailableConversation', {
              date: new Date(c.updatedAt * 1000).toLocaleDateString(getLocale()),
            })
          : c.title || t('ui.aiAssistant.untitledConversation'),
      })),
    ]);

    const newBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      'data-testid': 'ai-assistant-new-btn',
      disabled: locked || connections.length === 0,
      text: t('ui.aiAssistant.newBtn'),
      onClick: () => startNewDraft(),
    });

    const delBtn = activeConversationId !== null
      ? el('button', {
          type: 'button',
          className: 'btn btn-quiet btn-sm',
          'data-testid': 'ai-assistant-delete-btn',
          'aria-label': t('ui.aiAssistant.deleteBtn'),
          disabled: locked,
          text: t('ui.common.delete'),
          onClick: () => void deleteActiveConversation(),
        })
      : null;

    if (connections.length > 0) {
      controlsHost.appendChild(el('div', { className: 'ai-chat-control-row' }, [connSelect]));
    }
    controlsHost.appendChild(
      el('div', { className: 'ai-chat-control-row' }, [convSelect, newBtn, delBtn]),
    );
  }

  function renderToolCard({ name, state: stepState, ok, summary, recordProposalId }) {
    const running = stepState === 'running' || stepState === 'started';
    const badgeClass =
      running
        ? 'badge badge-info'
        : ok === false || stepState === 'failed'
          ? 'badge badge-danger'
          : 'badge badge-success';
    const badgeText =
      running
        ? t('ui.aiChat.toolStarted')
        : ok === false || stepState === 'failed'
          ? t('ui.aiChat.toolFailed')
          : t('ui.aiChat.toolDone');

    const card = el('div', {
      className: 'ai-chat-tool-card',
      'data-testid': `ai-assistant-tool-${name || 'step'}`,
    }, [
      el('div', { className: 'ai-chat-tool-row' }, [
        el('span', { className: 'ai-chat-tool-name', text: toolDisplayName(name) }),
        el('span', { className: badgeClass, text: badgeText }),
      ]),
      summary ? el('div', { className: 'ai-chat-tool-summary', text: String(summary) }) : null,
    ]);

    if (recordProposalId !== undefined && recordProposalId !== null && recordProposalId !== '') {
      const propKey = idKey(recordProposalId);
      const prop = proposalsById.get(propKey) || null;
      if (!prop) {
        void loadRecordProposal(recordProposalId);
      }
      card.appendChild(
        renderRecordProposalCard({
          proposal: prop,
          meta: state?.meta,
          appName: currentApp,
          busy: busyProposalIds.has(propKey),
          onConfirm: (p) => void confirmRecordProposal(p),
          onDiscard: (p) => void discardRecordProposal(p),
          onRetryLoad: (p) => void loadRecordProposal(p.id),
          openValues,
        }),
      );
    }

    return card;
  }

  function renderConsentCard(conn) {
    const targetName = conn.name || conn.provider || '';
    const providerModel = `${conn.provider || ''}${conn.model ? ` · ${conn.model}` : ''}`;
    const card = el('section', {
      className: 'ai-chat-consent-card',
      'data-testid': 'ai-assistant-consent-card',
    }, [
      el('h3', { text: t('ui.aiAssistant.consentTitle') }),
      el('p', {
        className: 'ai-chat-consent-body',
        text: t('ui.aiAssistant.consentBody', { app: currentAppLabel }),
      }),
      el('ul', { className: 'ai-consent-list' }, [
        el('li', { text: t('ui.aiAssistant.consentWhat') }),
        el('li', { text: t('ui.aiAssistant.consentTo', { name: targetName, model: providerModel }) }),
        el('li', { text: t('ui.aiAssistant.consentDestination', { destination: destinationLabel(conn) }) }),
        el('li', { text: t('ui.aiAssistant.consentScope') }),
      ]),
      el('div', { className: 'row-actions' }, [
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
          'data-testid': 'ai-assistant-consent-accept',
          text: t('ui.aiAssistant.consentAcceptBtn'),
          onClick: async () => {
            errorText = '';
            try {
              await api.post(`/api/ai/connections/${encodeURIComponent(conn.id)}/consent`, {
                accept: true,
                scope: 'records',
                destinationRevision: conn.destinationRevision,
              });
              if (destroyed) return;
              conn.dataConsented = true;
              noticeText = t('ui.aiAssistant.consentAcceptedNotice');
              renderBanners();
              renderBody();
              renderComposer();
              announce?.(t('ui.aiAssistant.consentAcceptedNotice'));
            } catch (err) {
              if (destroyed) return;
              if (err instanceof ApiError && err.code === 'destination_changed') {
                await reloadConnections();
                errorText = t('ui.aiChat.destinationChanged');
                renderBanners();
                renderControls();
                renderBody();
                renderComposer();
                return;
              }
              errorText = err instanceof ApiError ? err.message : String(err);
              renderBanners();
            }
          },
        }),
      ]),
    ]);
    return card;
  }

  function renderBody() {
    clearNode(bodyHost);
    streamingBubbleEl = null;

    if (loading || convLoading) {
      bodyHost.appendChild(el('p', { className: 'ai-chat-empty-msg', text: t('ui.common.loading') }));
      return;
    }

    if (activeConversation?.available === false) {
      bodyHost.appendChild(
        el('div', { className: 'ai-chat-empty-state', 'data-testid': 'ai-assistant-unavailable' }, [
          el('p', { text: t('ui.aiAssistant.unavailableDesc') }),
        ]),
      );
      return;
    }

    if (connections.length === 0) {
      const empty = el('div', { className: 'ai-chat-empty-state', 'data-testid': 'ai-assistant-no-connection' }, [
        el('p', { text: t('ui.aiAssistant.noConnectionDesc') }),
        isMasterAdmin
          ? el('a', {
              href: '/settings/ai',
              className: 'btn btn-primary btn-sm',
              'data-nav': 'true',
              'data-testid': 'ai-assistant-link-settings',
              text: t('ui.aiAssistant.openAiSettings'),
            })
          : null,
      ]);
      bodyHost.appendChild(empty);
      return;
    }

    const conn = effectiveConnection();
    if (conn && !conn.dataConsented) {
      bodyHost.appendChild(renderConsentCard(conn));
      return;
    }

    const savedMessages = Array.isArray(activeConversation?.messages) ? activeConversation.messages : [];
    const { saved, live } = reconcileToolSteps(savedMessages, streamingTools, streamingRunId);

    if (saved.length === 0 && live.length === 0 && !streamingText && !activeRunId) {
      bodyHost.appendChild(
        el('div', { className: 'ai-chat-empty-state', 'data-testid': 'ai-assistant-empty' }, [
          el('p', { text: t('ui.aiAssistant.emptyPrompt', { app: currentAppLabel }) }),
        ]),
      );
      return;
    }

    for (const msg of saved) {
      if (msg.role === 'user') {
        bodyHost.appendChild(
          el('div', { className: 'ai-chat-bubble ai-chat-bubble-user', 'data-testid': 'ai-assistant-msg-user' }, [
            renderSafeMessageText(msg.content?.text ?? msg.text ?? ''),
          ]),
        );
      } else if (msg.role === 'assistant') {
        bodyHost.appendChild(
          el('div', { className: 'ai-chat-bubble ai-chat-bubble-assistant', 'data-testid': 'ai-assistant-msg-assistant' }, [
            renderRichText(msg.content?.text ?? msg.text ?? ''),
          ]),
        );
      } else if (msg.role === 'tool') {
        const c = msg.content || {};
        bodyHost.appendChild(
          renderToolCard({
            name: c.name,
            state: c.ok === false ? 'failed' : 'done',
            ok: c.ok,
            summary: toolStepNote(c),
            recordProposalId: c.recordProposalId ?? msg.recordProposalId,
          }),
        );
      }
    }

    for (const step of live) {
      bodyHost.appendChild(
        renderToolCard({
          name: step.name,
          state: step.state,
          ok: step.ok,
          summary: step.summary,
          recordProposalId: step.recordProposalId,
        }),
      );
    }

    if (streamingText) {
      streamingBubbleEl = el('div', {
        className: 'ai-chat-bubble ai-chat-bubble-assistant',
        'data-testid': 'ai-assistant-msg-streaming',
      }, [renderRichText(streamingText)]);
      bodyHost.appendChild(streamingBubbleEl);
    } else if (activeRunId && live.length === 0) {
      bodyHost.appendChild(
        el('p', { className: 'ai-chat-thinking', 'data-testid': 'ai-assistant-thinking', text: t('ui.aiAssistant.thinking') }),
      );
    }

    if (lastEndReason && lastEndReason !== 'completed') {
      bodyHost.appendChild(
        renderBanner({ type: 'warning', text: endReasonLabel(lastEndReason) }),
      );
    }

    bodyHost.scrollTop = bodyHost.scrollHeight;
  }

  function renderComposer() {
    clearNode(footerHost);
    const conn = effectiveConnection();
    const canChat = Boolean(conn && conn.dataConsented) && !loading && !convLoading && !deleting
      && activeConversation?.available !== false;

    const key = draftKeyForCurrent();
    const input = el('textarea', {
      className: 'input ai-chat-input',
      rows: '2',
      placeholder: t('ui.aiAssistant.inputPlaceholder'),
      'aria-label': t('ui.aiAssistant.inputLabel'),
      'data-testid': 'ai-assistant-input',
      disabled: !canChat || Boolean(activeRunId) || sending,
      value: draftsByConv.get(key) || '',
      onInput: (ev) => {
        draftsByConv.set(draftKeyForCurrent(), ev.target.value);
      },
      onKeydown: (ev) => {
        if (shouldSendOnComposerKey(ev)) {
          ev.preventDefault();
          void sendMessage();
        }
      },
    });

    const actions = [];
    if (activeRunId) {
      actions.push(
        el('button', {
          type: 'button',
          className: 'btn btn-danger btn-sm',
          'data-testid': 'ai-assistant-stop-btn',
          text: t('ui.aiAssistant.stopBtn'),
          onClick: () => void stopActiveRun(),
        }),
      );
    } else {
      actions.push(
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
          'data-testid': 'ai-assistant-send-btn',
          disabled: !canChat || sending,
          text: sending ? t('ui.aiAssistant.sending') : t('ui.aiAssistant.sendBtn'),
          onClick: () => void sendMessage(),
        }),
      );
    }

    footerHost.appendChild(
      el('div', { className: 'ai-chat-composer-row' }, [input, ...actions]),
    );
  }

  function stopPollingLoop() {
    pollToken += 1;
    polling = false;
    if (pollTimer) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
    if (activeAbort) {
      try { activeAbort.abort(); } catch { /* ignore */ }
      activeAbort = null;
    }
  }

  function startNewDraft() {
    stopPollingLoop();
    activeConversationId = null;
    activeConversation = null;
    activeRunId = null;
    lastSeq = 0;
    seenSeqs = new Set();
    streamingRunId = null;
    streamingText = '';
    streamingTools = [];
    lastEndReason = null;
    errorText = '';
    noticeText = '';
    renderControls();
    renderBanners();
    renderBody();
    renderComposer();
  }

  async function reloadConnections() {
    const gen = viewGen;
    try {
      const avail = normalizeAssistantAvailability(
        await api.get(`/api/ai/assistant?app=${encodeURIComponent(currentApp)}`),
      );
      if (destroyed || gen !== viewGen) return;
      connections = avail.connections;
      if (!avail.available && avail.reason !== 'no_connection') onUnavailable?.(avail);
    } catch {
      if (!destroyed && gen === viewGen) connections = [];
    }
  }

  /** Forgets everything shown or cached, then asks the server what is still this person's. */
  function dropDenied() {
    stopPollingLoop();
    accessGen += 1;
    connections = [];
    conversations = [];
    selectedConnectionId = null;
    activeConversationId = null;
    activeConversation = null;
    activeRunId = null;
    proposalsById = new Map();
    proposalLoads.clear();
    busyProposalIds = new Set();
    openValues.clear();
    draftsByConv = new Map();
    streamingRunId = null;
    streamingText = '';
    streamingTools = [];
    lastEndReason = null;
    convLoading = false;
    noticeText = '';
    errorText = t('ui.aiAssistant.accessLost');
    void init();
  }

  async function loadRecordProposal(rawId) {
    const propKey = idKey(rawId);
    if (!propKey || destroyed || proposalLoads.has(propKey)) return;
    const load = {};
    proposalLoads.set(propKey, load);
    const current = () => !destroyed && proposalLoads.get(propKey) === load;
    try {
      const data = await api.get(`/api/ai/record-proposals/${encodeURIComponent(rawId)}`);
      if (!current() || !data) return;
      // The server closes a changed record's proposal as failed; the card says why.
      const stale = data.status === 'failed' && data.errorCode === 'stale';
      proposalsById.set(propKey, stale ? { ...data, status: 'stale' } : data);
      renderBody();
    } catch (err) {
      if (!current()) return;
      if (err instanceof ApiError && err.status === 403) {
        dropDenied();
      } else if (err instanceof ApiError && (err.status === 404 || err.status === 409)) {
        // A single card can be out of reach while its conversation is not.
        proposalsById.set(propKey, {
          id: rawId,
          status: err.code === 'expired' ? 'expired' : err.code === 'stale' ? 'stale' : 'failed',
          errorCode: err.code,
          fields: [],
        });
        renderBody();
      }
    } finally {
      if (proposalLoads.get(propKey) === load) proposalLoads.delete(propKey);
    }
  }

  async function confirmRecordProposal(proposal) {
    const propKey = idKey(proposal.id);
    if (busyProposalIds.has(propKey)) return;
    const access = accessGen;
    busyProposalIds.add(propKey);
    proposalLoads.delete(propKey);
    errorText = '';
    renderBanners();
    renderBody();
    try {
      const updated = await api.post(`/api/ai/record-proposals/${encodeURIComponent(proposal.id)}/confirm`, {});
      if (destroyed || access !== accessGen) return;
      const merged = updated && typeof updated === 'object'
        ? { ...proposal, ...updated, status: updated.status || 'confirmed' }
        : { ...proposal, status: 'confirmed' };
      proposalLoads.delete(propKey);
      proposalsById.set(propKey, merged);
      notify?.('success', t('ui.aiAssistant.savedNotice'));
      announce?.(t('ui.aiAssistant.savedNotice'));
      dispatchRecordSaved({
        app: merged.app || currentApp,
        table: merged.table,
        recordId: merged.resultRecordId ?? merged.recordId,
        op: merged.op,
      });
    } catch (err) {
      if (destroyed || access !== accessGen) return;
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
      // The server says what became of it; a refused save usually leaves it pending.
      proposalLoads.delete(propKey);
      await loadRecordProposal(proposal.id);
    } finally {
      busyProposalIds.delete(propKey);
      if (!destroyed) renderBody();
    }
  }

  async function discardRecordProposal(proposal) {
    const propKey = idKey(proposal.id);
    if (busyProposalIds.has(propKey)) return;
    const access = accessGen;
    busyProposalIds.add(propKey);
    proposalLoads.delete(propKey);
    errorText = '';
    renderBanners();
    renderBody();
    try {
      const updated = await api.post(`/api/ai/record-proposals/${encodeURIComponent(proposal.id)}/discard`, {});
      if (destroyed || access !== accessGen) return;
      const merged = updated && typeof updated === 'object'
        ? { ...proposal, ...updated, status: updated.status || 'discarded' }
        : { ...proposal, status: 'discarded' };
      proposalLoads.delete(propKey);
      proposalsById.set(propKey, merged);
      noticeText = t('ui.aiAssistant.discardedNotice');
      renderBanners();
    } catch (err) {
      if (destroyed || access !== accessGen) return;
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    } finally {
      busyProposalIds.delete(propKey);
      if (!destroyed) renderBody();
    }
  }

  async function refreshConversation(convId, myGen) {
    try {
      const detail = await api.get(`/api/ai/conversations/${encodeURIComponent(convId)}`);
      if (destroyed || myGen !== viewGen) return false;
      activeConversation = detail;
      activeConversationId = detail?.id ?? convId;
      return true;
    } catch (err) {
      if (destroyed || myGen !== viewGen) return false;
      if (isDenied(err)) {
        dropDenied();
        return false;
      }
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
      return false;
    }
  }

  async function selectConversation(convId) {
    stopPollingLoop();
    const myGen = ++viewGen;
    const unavailable = findById(conversations, convId)?.available === false;
    convLoading = !unavailable;
    errorText = '';
    noticeText = '';
    lastEndReason = null;
    streamingRunId = null;
    streamingText = '';
    streamingTools = [];
    lastSeq = 0;
    seenSeqs = new Set();
    if (unavailable) {
      activeConversationId = convId;
      activeConversation = { id: convId, available: false };
      activeRunId = null;
    }
    renderControls();
    renderBanners();
    renderBody();
    renderComposer();
    if (unavailable) return;

    const ok = await refreshConversation(convId, myGen);
    if (destroyed || myGen !== viewGen) return;
    convLoading = false;
    if (ok && activeConversation?.activeRunId) {
      activeRunId = activeConversation.activeRunId;
      streamingRunId = activeRunId;
      startPollingRun(activeRunId, myGen);
    } else {
      activeRunId = null;
    }
    renderControls();
    renderBody();
    renderComposer();
  }

  async function deleteActiveConversation() {
    const delId = activeConversationId;
    if (delId === null || deleting) return;
    const confirmed = await confirmDialog({
      title: t('ui.aiAssistant.deleteConfirmTitle'),
      message: t('ui.aiAssistant.deleteConfirmBody'),
      confirmLabel: t('ui.common.delete'),
      cancelLabel: t('ui.common.cancel'),
      danger: true,
    });
    if (!confirmed || destroyed || idKey(activeConversationId) !== idKey(delId) || sending || activeRunId) return;
    const access = accessGen;
    deleting = true;
    renderControls();
    renderComposer();
    try {
      await api.delete(`/api/ai/conversations/${encodeURIComponent(delId)}`);
      if (destroyed || access !== accessGen) return;
      conversations = conversations.filter((c) => idKey(c.id) !== idKey(delId));
      if (idKey(activeConversationId) === idKey(delId)) startNewDraft();
      notify?.('success', t('ui.aiAssistant.deletedNotice'));
    } catch (err) {
      if (destroyed || access !== accessGen) return;
      if (isDenied(err)) {
        dropDenied();
      } else {
        errorText = err instanceof ApiError ? err.message : String(err);
        renderBanners();
      }
    } finally {
      deleting = false;
      if (!destroyed) {
        renderControls();
        renderComposer();
      }
    }
  }

  function applyRunEvents(events) {
    let textChanged = false;
    let toolsChanged = false;
    for (const ev of events) {
      if (ev.type === 'text' && typeof ev.text === 'string') {
        streamingText += ev.text;
        textChanged = true;
      } else if (ev.type === 'tool') {
        const callId = ev.callId || '';
        const existing = callId ? streamingTools.find((s) => s.callId === callId) : null;
        if (existing) {
          existing.state = ev.state || existing.state;
          existing.ok = ev.ok !== undefined ? ev.ok : existing.ok;
          existing.summary = ev.summary ?? existing.summary;
          if (ev.recordProposalId !== undefined) existing.recordProposalId = ev.recordProposalId;
        } else {
          streamingTools.push({
            callId,
            name: ev.name || '',
            state: ev.state || 'running',
            ok: ev.ok,
            summary: ev.summary || '',
            recordProposalId: ev.recordProposalId ?? null,
          });
        }
        if (ev.recordProposalId !== undefined && ev.recordProposalId !== null) {
          void loadRecordProposal(ev.recordProposalId);
        }
        toolsChanged = true;
      } else if (ev.type === 'end') {
        lastEndReason = ev.reason || 'completed';
      }
    }
    if (toolsChanged || !streamingBubbleEl) {
      renderBody();
    } else if (textChanged && streamingBubbleEl) {
      clearNode(streamingBubbleEl);
      streamingBubbleEl.appendChild(renderRichText(streamingText));
      bodyHost.scrollTop = bodyHost.scrollHeight;
    }
  }

  function startPollingRun(runId, myGen) {
    stopPollingLoop();
    const myToken = ++pollToken;
    polling = true;
    pollErrorCount = 0;
    const convId = activeConversationId;

    const tick = async () => {
      if (destroyed || !polling || myToken !== pollToken || myGen !== viewGen) return;
      if (hiddenPaused) {
        pausedRunId = runId;
        return;
      }
      const controller = new AbortController();
      activeAbort = controller;
      try {
        const res = await api.get(
          `/api/ai/runs/${encodeURIComponent(runId)}?after=${lastSeq}&wait=${LONG_POLL_WAIT_SECONDS}`,
          { signal: controller.signal },
        );
        if (destroyed || !polling || myToken !== pollToken || myGen !== viewGen) return;
        pollErrorCount = 0;
        const { accepted, nextCursor } = advanceRunCursor(lastSeq, res?.events, res?.next, seenSeqs);
        lastSeq = nextCursor;
        if (accepted.length > 0) applyRunEvents(accepted);

        if (res?.status && res.status !== 'running') {
          lastEndReason = res.reason || lastEndReason || 'completed';
          polling = false;
          const refreshedOk = convId !== null ? await refreshConversation(convId, myGen) : false;
          if (destroyed || myToken !== pollToken || myGen !== viewGen) return;
          if (refreshedOk && openState) {
            streamingText = '';
            streamingTools = [];
            streamingRunId = null;
          }
          activeRunId = null;
          renderControls();
          renderBody();
          renderComposer();
          return;
        }
        pollTimer = setTimeout(() => void tick(), 50);
      } catch (err) {
        if (destroyed || !polling || myToken !== pollToken || myGen !== viewGen) return;
        if (err instanceof ApiError && err.code === 'aborted') return;
        if (isDenied(err)) {
          dropDenied();
          return;
        }
        pollErrorCount += 1;
        if (pollErrorCount >= MAX_POLL_ERRORS) {
          polling = false;
          activeRunId = null;
          errorText = err instanceof ApiError ? err.message : String(err);
          renderBanners();
          renderControls();
          renderComposer();
          return;
        }
        pollTimer = setTimeout(() => void tick(), nextPollBackoffMs(pollErrorCount));
      } finally {
        if (activeAbort === controller) activeAbort = null;
      }
    };

    void tick();
  }

  async function stopActiveRun() {
    if (!activeRunId) return;
    const runId = activeRunId;
    try {
      await api.post(`/api/ai/runs/${encodeURIComponent(runId)}/stop`, {});
      if (destroyed || activeRunId !== runId) return;
      noticeText = t('ui.aiChat.reason.stopped_by_user');
      renderBanners();
    } catch (err) {
      if (destroyed || activeRunId !== runId) return;
      if (isDenied(err)) {
        dropDenied();
        return;
      }
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    }
  }

  async function sendMessage() {
    const origDraftKey = draftKeyForCurrent();
    const rawText = (draftsByConv.get(origDraftKey) || '').trim();
    if (!rawText || sending || deleting || convLoading || activeRunId) return;
    const conn = effectiveConnection();
    if (!conn || !conn.dataConsented) return;

    const myGen = ++viewGen;
    sending = true;
    errorText = '';
    noticeText = '';
    lastEndReason = null;
    renderBanners();
    renderControls();
    renderComposer();

    try {
      let convId = activeConversationId;
      if (convId === null) {
        const created = await api.post('/api/ai/conversations', {
          app: currentApp,
          connectionId: conn.id,
          mode: 'assistant',
        });
        if (destroyed || myGen !== viewGen) return;
        convId = created?.id;
        activeConversationId = convId;
        activeConversation = { ...created, messages: [] };
        conversations = [created, ...conversations.filter((c) => idKey(c.id) !== idKey(convId))];
      }

      const res = await api.post(`/api/ai/conversations/${encodeURIComponent(convId)}/messages`, {
        text: rawText,
      });
      if (destroyed || myGen !== viewGen) return;
      draftsByConv.delete(origDraftKey);
      titleConversation(conversations, convId, rawText);

      if (!Array.isArray(activeConversation.messages)) activeConversation.messages = [];
      activeConversation.messages.push({ role: 'user', content: { text: rawText } });

      activeRunId = res?.runId ?? null;
      streamingRunId = activeRunId;
      streamingText = '';
      streamingTools = [];
      lastSeq = 0;
      seenSeqs = new Set();

      renderControls();
      renderBody();
      renderComposer();
      if (activeRunId !== null) {
        startPollingRun(activeRunId, myGen);
      }
    } catch (err) {
      if (destroyed || myGen !== viewGen) return;
      if (isDenied(err)) {
        dropDenied();
        return;
      }
      if (err instanceof ApiError && (err.code === 'consent_required' || err.code === 'connection_unavailable')) {
        await reloadConnections();
        if (destroyed || myGen !== viewGen) return;
        renderBody();
      }
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    } finally {
      sending = false;
      if (!destroyed) {
        renderControls();
        renderComposer();
      }
    }
  }

  async function init() {
    const myGen = ++viewGen;
    loading = true;
    renderHeader();
    renderControls();
    renderBody();
    renderComposer();

    try {
      const [availRes, convRes] = await Promise.all([
        api.get(`/api/ai/assistant?app=${encodeURIComponent(currentApp)}`),
        api.get(`/api/ai/conversations?app=${encodeURIComponent(currentApp)}&mode=assistant`).catch(() => ({ data: [] })),
      ]);
      if (destroyed || myGen !== viewGen) return;
      const avail = normalizeAssistantAvailability(availRes);
      connections = avail.connections;
      conversations = Array.isArray(convRes?.data)
        ? convRes.data
        : Array.isArray(convRes)
          ? convRes
          : [];
      selectedConnectionId = connections[0]?.id ?? null;
      if (!avail.available && avail.reason !== 'no_connection') onUnavailable?.(avail);
    } catch (err) {
      if (destroyed || myGen !== viewGen) return;
      errorText = err instanceof ApiError ? err.message : String(err);
    } finally {
      loading = false;
      if (!destroyed && myGen === viewGen) {
        renderControls();
        renderBanners();
        renderBody();
        renderComposer();
      }
    }
  }

  const keyHandler = createSheetKeyHandler(root, {
    isSheet: isSheetViewport,
    isOpen: () => openState && !destroyed,
    onClose: () => onClose?.(),
  });

  const onVisibilityChange = () => {
    if (typeof document === 'undefined') return;
    if (document.hidden) {
      hiddenSince = Date.now();
    } else if (hiddenSince !== null) {
      const elapsed = Date.now() - hiddenSince;
      hiddenSince = null;
      if (hiddenPaused && pausedRunId !== null && !destroyed) {
        hiddenPaused = false;
        const r = pausedRunId;
        pausedRunId = null;
        startPollingRun(r, viewGen);
      } else if (elapsed > HIDDEN_PAUSE_MS && activeRunId !== null && !destroyed) {
        hiddenPaused = false;
        startPollingRun(activeRunId, viewGen);
      }
    }
  };

  const onResize = () => updateModalSemantics();

  if (typeof document !== 'undefined') {
    document.addEventListener('keydown', keyHandler);
    document.addEventListener('visibilitychange', onVisibilityChange);
  }
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', onResize);
  }

  updateModalSemantics();
  void init();

  return {
    element: root,
    destroy() {
      destroyed = true;
      openState = false;
      stopPollingLoop();
      if (typeof document !== 'undefined') {
        document.removeEventListener('keydown', keyHandler);
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      if (typeof window !== 'undefined') {
        window.removeEventListener('resize', onResize);
      }
    },
    pause() {
      hiddenPaused = true;
      stopPollingLoop();
    },
    resume() {
      hiddenPaused = false;
      if (activeRunId !== null && !destroyed) {
        startPollingRun(activeRunId, viewGen);
      }
    },
  };
}
