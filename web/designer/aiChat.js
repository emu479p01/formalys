/**
 * Designer AI Chat panel (1.2.0).
 *
 * Contract routes:
 *  - GET    /api/ai/connections
 *  - POST   /api/ai/connections/{id}/consent { accept: true }
 *  - GET    /api/ai/conversations?app=
 *  - POST   /api/ai/conversations { app, connectionId }
 *  - GET    /api/ai/conversations/{id}
 *  - DELETE /api/ai/conversations/{id}
 *  - POST   /api/ai/conversations/{id}/messages { text } -> 202 { runId }
 *  - GET    /api/ai/runs/{id}?after=SEQ&wait=15
 *  - POST   /api/ai/runs/{id}/stop
 *  - GET    /api/designer/ai-proposals
 *
 * Security rule: All AI text is untrusted — rendered strictly via text nodes.
 * No HTML, no clickable links from AI text.
 */

import { el, clearNode, renderBanner, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderProposalCard } from './aiProposals.js';

export const LONG_POLL_WAIT_SECONDS = 15;
export const HIDDEN_PAUSE_MS = 30_000;
export const MAX_POLL_ERRORS = 5;
export const POLL_BACKOFF_MS = [1000, 2000, 4000, 8000, 15000];

export const AI_END_REASONS = [
  'completed',
  'stopped_by_user',
  'signed_out',
  'access_lost',
  'connection_disabled',
  'limit_calls',
  'limit_time',
  'limit_tokens',
  'provider_auth',
  'provider_rate_limit',
  'provider_unavailable',
  'provider_refused',
  'provider_error',
  'boundary_violation',
  'server_restart',
];

export function endReasonLabel(reason, translate = t) {
  if (!reason) return '';
  const key = `ui.aiChat.reason.${reason}`;
  const label = translate(key);
  return label === key ? String(reason) : label;
}

export function toolDisplayName(name, translate = t) {
  if (!name) return '';
  const key = `ui.aiChat.tool.${name}`;
  const label = translate(key);
  return label === key ? String(name) : label;
}

/**
 * Splits untrusted AI text into plain text segments and fenced code blocks.
 * Never produces HTML or links.
 */
export function parseSafeTextSegments(raw) {
  const text = String(raw ?? '');
  const segments = [];
  const fenceRe = /```([a-zA-Z0-9_-]*)\r?\n([\s\S]*?)```/g;
  let lastIndex = 0;
  let match;
  while ((match = fenceRe.exec(text)) !== null) {
    if (match.index > lastIndex) {
      segments.push({ type: 'text', value: text.slice(lastIndex, match.index) });
    }
    segments.push({ type: 'code', lang: match[1] || '', value: match[2] });
    lastIndex = fenceRe.lastIndex;
  }
  if (lastIndex < text.length) {
    segments.push({ type: 'text', value: text.slice(lastIndex) });
  }
  if (segments.length === 0 && text.length > 0) {
    segments.push({ type: 'text', value: text });
  }
  return segments;
}

export function renderSafeMessageText(raw) {
  const wrap = el('div', { className: 'ai-chat-text-body' });
  const segments = parseSafeTextSegments(raw);
  for (const seg of segments) {
    if (seg.type === 'code') {
      wrap.appendChild(
        el('pre', { className: 'ai-chat-code' }, [
          el('code', { text: seg.value }),
        ]),
      );
    } else if (seg.value) {
      wrap.appendChild(el('div', { className: 'ai-chat-plain-text', text: seg.value }));
    }
  }
  return wrap;
}

/**
 * Checks whether a keydown event on the composer should send the message.
 * Enter sends, Shift+Enter adds a newline, and IME composition (Thai/CJK) is ignored.
 */
export function shouldSendOnComposerKey(event) {
  if (!event || event.key !== 'Enter') return false;
  if (event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) return false;
  if (event.isComposing || event.keyCode === 229) return false;
  return true;
}

export function nextPollBackoffMs(errorCount) {
  const idx = Math.max(0, Math.min(errorCount - 1, POLL_BACKOFF_MS.length - 1));
  return POLL_BACKOFF_MS[idx];
}

export function createAiChatPanel({
  state,
  store,
  appName,
  appLabel,
  notify,
  reloadMetadata,
  onProposalApproved,
  onClose,
}) {
  let destroyed = false;
  let connections = [];
  let conversations = [];
  let retentionDays = 30;
  let selectedConnectionId = null;
  let activeConversationId = null;
  let activeConversation = null;
  let proposalsById = new Map();

  let currentApp = appName || '';
  let currentAppLabel = appLabel || appName || '';

  let activeRunId = null;
  let lastSeq = 0;
  let polling = false;
  let pollErrorCount = 0;
  let pollTimer = null;
  let streamingText = '';
  let streamingTools = [];
  let lastEndReason = null;
  let sending = false;
  let loading = false;
  let errorText = '';
  let hiddenSince = null;
  let hiddenPaused = false;
  let pausedRunId = null;

  const isMasterAdmin = Boolean(state?.user?.isMasterAdmin);
  const canCustomize = Boolean(
    isMasterAdmin ||
    state?.user?.capabilities?.designer ||
    (Array.isArray(state?.meta?.customizeApps) && state.meta.customizeApps.length > 0) ||
    (Array.isArray(state?.meta?.apps) && state.meta.apps.some((a) => a && a.canCustomize)),
  );

  const root = el('aside', {
    className: 'ai-chat-panel',
    role: 'region',
    'aria-label': t('ui.aiChat.panelTitle'),
    'data-testid': 'ai-chat-panel',
  });

  // Dedicated polite live region updated ONLY when an answer finishes (never per token).
  const liveAnswerRegion = el('div', {
    className: 'sr-only',
    'aria-live': 'polite',
    'aria-atomic': 'true',
    'data-testid': 'ai-chat-live-region',
  });

  const headerHost = el('div', { className: 'ai-chat-header' });
  const controlsHost = el('div', { className: 'ai-chat-controls' });
  const bannerHost = el('div', { className: 'ai-chat-banners' });
  const messagesHost = el('div', {
    className: 'ai-chat-messages',
    'data-testid': 'ai-chat-messages',
  });
  const composerHost = el('div', { className: 'ai-chat-composer' });

  root.appendChild(headerHost);
  root.appendChild(controlsHost);
  root.appendChild(bannerHost);
  root.appendChild(messagesHost);
  root.appendChild(composerHost);
  root.appendChild(liveAnswerRegion);

  function stopPolling({ keepPausedRun = false } = {}) {
    if (pollTimer) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
    polling = false;
    pollErrorCount = 0;
    if (!keepPausedRun) {
      activeRunId = null;
      pausedRunId = null;
    }
  }

  function schedulePoll(runId, delayMs) {
    if (destroyed || hiddenPaused || activeRunId !== runId) return;
    if (pollTimer) clearTimeout(pollTimer);
    pollTimer = setTimeout(() => {
      pollTimer = null;
      void pollOnce(runId);
    }, delayMs);
  }

  function onVisibilityChange() {
    if (typeof document === 'undefined') return;
    if (document.hidden) {
      if (hiddenSince === null) hiddenSince = Date.now();
      return;
    }
    hiddenSince = null;
    if (hiddenPaused && pausedRunId && !destroyed) {
      hiddenPaused = false;
      const resumeId = pausedRunId;
      pausedRunId = null;
      activeRunId = resumeId;
      void pollOnce(resumeId);
    }
  }

  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', onVisibilityChange);
  }

  function onKeydown(event) {
    if (event.key === 'Escape') {
      event.stopPropagation();
      close();
    }
  }
  root.addEventListener('keydown', onKeydown);

  function selectedConnection() {
    if (!selectedConnectionId) return null;
    return connections.find((c) => c.id === selectedConnectionId) || null;
  }

  function usableConnections() {
    return connections.filter((c) => c.usable);
  }

  async function refreshProposals() {
    try {
      const res = await api.get('/api/designer/ai-proposals');
      const list = Array.isArray(res?.data) ? res.data : [];
      const next = new Map();
      for (const p of list) {
        if (p && p.id) next.set(String(p.id), p);
      }
      proposalsById = next;
    } catch {
      /* non-fatal for chat rendering */
    }
  }

  async function loadConnections() {
    const res = await api.get('/api/ai/connections');
    connections = Array.isArray(res?.data) ? res.data : [];
    const usable = usableConnections();
    if (!selectedConnectionId || !connections.some((c) => c.id === selectedConnectionId)) {
      selectedConnectionId = usable[0]?.id ?? connections[0]?.id ?? null;
    }
  }

  async function loadConversations() {
    if (!currentApp) {
      conversations = [];
      return;
    }
    const res = await api.get(`/api/ai/conversations?app=${encodeURIComponent(currentApp)}`);
    conversations = Array.isArray(res?.data) ? res.data : [];
    if (typeof res?.retentionDays === 'number' && res.retentionDays > 0) {
      retentionDays = res.retentionDays;
    }
  }

  async function openConversation(convId) {
    stopPolling();
    streamingText = '';
    streamingTools = [];
    lastEndReason = null;
    lastSeq = 0;
    errorText = '';
    activeConversationId = convId;
    if (!convId) {
      activeConversation = null;
      render();
      return;
    }
    try {
      const conv = await api.get(`/api/ai/conversations/${encodeURIComponent(convId)}`);
      if (destroyed || activeConversationId !== convId) return;
      activeConversation = conv;
      if (conv?.connectionId && connections.some((c) => c.id === conv.connectionId)) {
        selectedConnectionId = conv.connectionId;
      }
      const needsProposals = (conv?.messages || []).some((m) => m?.role === 'tool' && m?.content?.proposalId);
      if (needsProposals) {
        await refreshProposals();
      }
      if (conv?.activeRunId) {
        startPolling(conv.activeRunId, 0);
      }
    } catch (err) {
      if (destroyed) return;
      errorText = err instanceof ApiError ? err.message : String(err);
    }
    render();
  }

  function startPolling(runId, afterSeq = 0) {
    if (!runId || destroyed) return;
    stopPolling();
    activeRunId = runId;
    lastSeq = afterSeq;
    pollErrorCount = 0;
    hiddenPaused = false;
    pausedRunId = null;
    renderComposer();
    void pollOnce(runId);
  }

  async function pollOnce(runId) {
    if (destroyed || polling || activeRunId !== runId) return;

    // Pause long-polling when the tab/page has been hidden for a long time.
    if (typeof document !== 'undefined' && document.hidden && hiddenSince !== null) {
      if (Date.now() - hiddenSince >= HIDDEN_PAUSE_MS) {
        hiddenPaused = true;
        pausedRunId = runId;
        polling = false;
        return;
      }
    }

    polling = true;
    try {
      const url = `/api/ai/runs/${encodeURIComponent(runId)}?after=${encodeURIComponent(lastSeq)}&wait=${LONG_POLL_WAIT_SECONDS}`;
      const res = await api.get(url);
      if (destroyed || activeRunId !== runId) {
        polling = false;
        return;
      }
      pollErrorCount = 0;

      const events = Array.isArray(res?.events) ? res.events : [];
      let ended = false;
      let sawProposal = false;

      for (const ev of events) {
        if (typeof ev?.seq === 'number' && ev.seq >= lastSeq) {
          lastSeq = ev.seq + 1;
        }
        if (ev?.type === 'text' && typeof ev.text === 'string') {
          streamingText += ev.text;
        } else if (ev?.type === 'tool') {
          const existingIdx = streamingTools.findIndex((x) => x.callId && x.callId === ev.callId);
          const item = {
            callId: ev.callId || `${ev.name}-${streamingTools.length}`,
            name: ev.name || '',
            state: ev.state || 'started',
            proposalId: ev.proposalId || null,
            code: ev.code || null,
          };
          if (existingIdx >= 0) {
            streamingTools[existingIdx] = { ...streamingTools[existingIdx], ...item };
          } else {
            streamingTools.push(item);
          }
          if (ev.proposalId) sawProposal = true;
        } else if (ev?.type === 'end') {
          ended = true;
          lastEndReason = ev.reason || res?.reason || null;
        }
      }

      if (typeof res?.next === 'number' && res.next > lastSeq) {
        lastSeq = res.next;
      }

      if (sawProposal) {
        await refreshProposals();
      }

      if (res?.status && res.status !== 'running') {
        ended = true;
        if (!lastEndReason && res.reason) lastEndReason = res.reason;
      }

      polling = false;

      if (ended) {
        const finishedAnswer = streamingText.trim();
        stopPolling();
        if (finishedAnswer) {
          liveAnswerRegion.textContent = '';
          liveAnswerRegion.textContent = finishedAnswer;
        }
        // Refresh full conversation so persisted messages replace the streaming buffer.
        if (activeConversationId) {
          const convId = activeConversationId;
          try {
            const conv = await api.get(`/api/ai/conversations/${encodeURIComponent(convId)}`);
            if (!destroyed && activeConversationId === convId) {
              activeConversation = conv;
              const needsProposals = (conv?.messages || []).some((m) => m?.role === 'tool' && m?.content?.proposalId);
              if (needsProposals) await refreshProposals();
            }
          } catch {
            /* keep displayed buffer */
          }
        }
        streamingText = '';
        streamingTools = [];
        render();
        return;
      }

      renderMessages();
      schedulePoll(runId, 0);
    } catch (err) {
      polling = false;
      if (destroyed || activeRunId !== runId) return;

      const status = err instanceof ApiError ? err.status : 0;
      if (status === 401 || status === 403 || status === 404) {
        errorText = err instanceof ApiError ? err.message : String(err);
        stopPolling();
        render();
        return;
      }

      pollErrorCount += 1;
      if (pollErrorCount >= MAX_POLL_ERRORS) {
        errorText = t('ui.aiChat.pollFailed');
        stopPolling();
        render();
        return;
      }
      schedulePoll(runId, nextPollBackoffMs(pollErrorCount));
    }
  }

  async function handleStopRun() {
    if (!activeRunId) return;
    const runId = activeRunId;
    try {
      await api.post(`/api/ai/runs/${encodeURIComponent(runId)}/stop`, {});
    } catch (err) {
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    }
  }

  async function handleAcceptConsent(conn) {
    if (!conn) return;
    errorText = '';
    try {
      await api.post(`/api/ai/connections/${encodeURIComponent(conn.id)}/consent`, { accept: true });
      conn.consented = true;
      render();
    } catch (err) {
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    }
  }

  async function handleNewConversation() {
    if (!currentApp) return;
    const conn = selectedConnection();
    if (!conn || !conn.usable) {
      errorText = t('ui.aiChat.noUsableConnectionTitle');
      renderBanners();
      return;
    }
    errorText = '';
    try {
      const created = await api.post('/api/ai/conversations', {
        app: currentApp,
        connectionId: conn.id,
      });
      await loadConversations();
      if (created?.id) {
        await openConversation(created.id);
      } else {
        render();
      }
    } catch (err) {
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    }
  }

  async function handleDeleteConversation() {
    if (!activeConversationId) return;
    const conv = conversations.find((c) => c.id === activeConversationId) || activeConversation;
    const ok = await confirmDialog({
      title: t('ui.aiChat.deleteConvTitle'),
      message: t('ui.aiChat.deleteConvConfirm', { title: conv?.title || t('ui.aiChat.untitledConv') }),
      confirmLabel: t('ui.common.delete'),
      cancelLabel: t('ui.common.cancel'),
      danger: true,
    });
    if (!ok || destroyed) return;
    const id = activeConversationId;
    stopPolling();
    try {
      await api.delete(`/api/ai/conversations/${encodeURIComponent(id)}`);
      activeConversationId = null;
      activeConversation = null;
      streamingText = '';
      streamingTools = [];
      lastEndReason = null;
      await loadConversations();
      if (conversations.length > 0) {
        await openConversation(conversations[0].id);
      } else {
        render();
      }
    } catch (err) {
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    }
  }

  async function handleSend(textRaw) {
    const text = String(textRaw || '').trim();
    if (!text || sending || activeRunId) return;
    if (!currentApp) {
      errorText = t('ui.aiChat.selectAppFirst');
      renderBanners();
      return;
    }

    const conn = selectedConnection();
    if (!conn || !conn.usable) {
      errorText = t('ui.aiChat.noUsableConnectionTitle');
      renderBanners();
      return;
    }
    if (!conn.consented) {
      errorText = t('ui.aiChat.consentRequiredNotice');
      renderBanners();
      return;
    }

    sending = true;
    errorText = '';
    lastEndReason = null;
    renderComposer();
    renderBanners();

    try {
      if (!activeConversationId) {
        const created = await api.post('/api/ai/conversations', {
          app: currentApp,
          connectionId: conn.id,
        });
        activeConversationId = created?.id || null;
        activeConversation = created || null;
        await loadConversations();
      }
      if (!activeConversationId) {
        sending = false;
        renderComposer();
        return;
      }

      const res = await api.post(
        `/api/ai/conversations/${encodeURIComponent(activeConversationId)}/messages`,
        { text },
      );

      // Optimistically show the user's message immediately.
      if (activeConversation) {
        if (!Array.isArray(activeConversation.messages)) activeConversation.messages = [];
        activeConversation.messages.push({
          id: `local-${Date.now()}`,
          role: 'user',
          content: { text },
          createdAt: Math.floor(Date.now() / 1000),
        });
      }

      streamingText = '';
      streamingTools = [];
      const composerEl = composerHost.querySelector('textarea');
      if (composerEl) composerEl.value = '';

      if (res?.runId) {
        startPolling(res.runId, 0);
      }
      render();
    } catch (err) {
      if (err instanceof ApiError) {
        if (err.code === 'consent_required') {
          await loadConnections().catch(() => {});
          errorText = t('ui.aiChat.consentRequiredNotice');
        } else if (err.code === 'busy') {
          errorText = t('ui.aiChat.errorBusy');
        } else if (err.code === 'connection_unavailable') {
          await loadConnections().catch(() => {});
          errorText = t('ui.aiChat.errorConnectionUnavailable');
        } else if (err.code === 'daily_limit') {
          errorText = t('ui.aiChat.errorDailyLimit');
        } else {
          errorText = err.message;
        }
      } else {
        errorText = String(err);
      }
      render();
    } finally {
      sending = false;
      renderComposer();
    }
  }

  function renderHeader() {
    clearNode(headerHost);
    headerHost.appendChild(
      el('div', { className: 'ai-chat-title-wrap' }, [
        el('strong', { className: 'ai-chat-title', text: t('ui.aiChat.panelTitle') }),
        currentApp
          ? el('span', {
              className: 'badge badge-neutral mono',
              'data-testid': 'ai-chat-app-badge',
              text: currentAppLabel || currentApp,
            })
          : el('span', {
              className: 'badge badge-warning',
              'data-testid': 'ai-chat-no-app-badge',
              text: t('ui.aiChat.noAppSelected'),
            }),
      ]),
    );
    headerHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn btn-quiet btn-sm',
        'aria-label': t('ui.common.close'),
        'data-testid': 'ai-chat-close-btn',
        text: '×',
        onClick: close,
      }),
    );
  }

  function renderControls() {
    clearNode(controlsHost);
    const usable = usableConnections();
    if (usable.length === 0) return;

    const connSel = el('select', {
      className: 'select ai-chat-select',
      'aria-label': t('ui.aiChat.connectionLabel'),
      'data-testid': 'ai-chat-connection-select',
      onChange: (ev) => {
        selectedConnectionId = ev.currentTarget.value || null;
        renderBanners();
        renderComposer();
      },
    }, usable.map((c) => el('option', {
      value: c.id,
      selected: c.id === selectedConnectionId,
      text: `${c.name} (${c.model})`,
    })));

    const convSel = el('select', {
      className: 'select ai-chat-select',
      'aria-label': t('ui.aiChat.conversationLabel'),
      'data-testid': 'ai-chat-conversation-select',
      disabled: !currentApp || conversations.length === 0,
      onChange: (ev) => {
        const nextId = ev.currentTarget.value || null;
        void openConversation(nextId);
      },
    }, conversations.length > 0
      ? conversations.map((c) => el('option', {
          value: c.id,
          selected: c.id === activeConversationId,
          text: c.title || t('ui.aiChat.untitledConv'),
        }))
      : [el('option', { value: '', text: t('ui.aiChat.noConversations') })]);

    controlsHost.appendChild(
      el('div', { className: 'ai-chat-control-row' }, [connSel]),
    );
    controlsHost.appendChild(
      el('div', { className: 'ai-chat-control-row' }, [
        convSel,
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          disabled: !currentApp,
          'data-testid': 'ai-chat-new-conv-btn',
          text: t('ui.aiChat.newBtn'),
          onClick: () => { void handleNewConversation(); },
        }),
        el('button', {
          type: 'button',
          className: 'btn btn-quiet btn-sm',
          disabled: !activeConversationId,
          'data-testid': 'ai-chat-delete-conv-btn',
          'aria-label': t('ui.common.delete'),
          text: t('ui.common.delete'),
          onClick: () => { void handleDeleteConversation(); },
        }),
      ]),
    );
    controlsHost.appendChild(
      el('div', {
        className: 'muted-text ai-chat-retention-note',
        text: t('ui.aiChat.retentionNote', { days: retentionDays }),
      }),
    );
  }

  function renderBanners() {
    clearNode(bannerHost);
    const usable = usableConnections();

    if (!loading && usable.length === 0) {
      const links = [];
      if (isMasterAdmin) {
        links.push(el('a', {
          href: '/settings/ai',
          className: 'btn btn-primary btn-sm',
          'data-nav': 'true',
          'data-testid': 'ai-chat-link-settings',
          text: t('ui.aiChat.goToAiSettings'),
        }));
      }
      if (canCustomize) {
        links.push(el('a', {
          href: '/account/ai-tools',
          className: 'btn btn-sm',
          'data-nav': 'true',
          'data-testid': 'ai-chat-link-personal-keys',
          text: t('ui.aiChat.goToPersonalKeys'),
        }));
      }
      bannerHost.appendChild(
        el('div', { className: 'ai-chat-empty-state', 'data-testid': 'ai-chat-no-connection' }, [
          el('strong', { text: t('ui.aiChat.noUsableConnectionTitle') }),
          el('p', { className: 'muted-text', text: t('ui.aiChat.noUsableConnectionBody') }),
          links.length > 0 ? el('div', { className: 'row-actions' }, links) : null,
        ]),
      );
      return;
    }

    const conn = selectedConnection();
    if (conn && conn.usable && !conn.consented) {
      bannerHost.appendChild(
        el('div', { className: 'ai-chat-consent-card form-stack-tight', 'data-testid': 'ai-chat-consent-card' }, [
          el('strong', { text: t('ui.aiChat.consentTitle') }),
          el('p', {
            className: 'ai-chat-consent-body',
            text: t('ui.aiChat.consentBody', {
              provider: conn.dataTo || conn.provider || conn.name,
              app: currentAppLabel || currentApp || t('ui.aiChat.noAppSelected'),
            }),
          }),
          el('div', { className: 'row-actions' }, [
            el('button', {
              type: 'button',
              className: 'btn btn-primary btn-sm',
              'data-testid': 'ai-chat-consent-accept',
              text: t('ui.aiChat.consentAcceptBtn'),
              onClick: () => { void handleAcceptConsent(conn); },
            }),
          ]),
        ]),
      );
    }

    if (errorText) {
      bannerHost.appendChild(renderBanner({ type: 'error', text: errorText }));
    }

    if (lastEndReason && lastEndReason !== 'completed') {
      bannerHost.appendChild(
        el('div', { 'data-testid': 'ai-chat-end-reason' }, [
          renderBanner({ type: 'warning', text: endReasonLabel(lastEndReason, t) }),
        ]),
      );
    }
  }

  function renderToolStep(step) {
    const stateCls = step.state === 'failed'
      ? 'badge badge-danger'
      : step.state === 'done'
        ? 'badge badge-success'
        : 'badge badge-info';
    const stateKey = step.state === 'failed'
      ? 'ui.aiChat.toolFailed'
      : step.state === 'done'
        ? 'ui.aiChat.toolDone'
        : 'ui.aiChat.toolStarted';

    const nodes = [
      el('div', { className: 'row-actions ai-chat-tool-row' }, [
        el('span', { className: stateCls, text: t(stateKey) }),
        el('span', { className: 'ai-chat-tool-name', text: toolDisplayName(step.name, t) }),
      ]),
    ];

    if (step.summary) {
      nodes.push(el('div', { className: 'muted-text ai-chat-tool-summary', text: String(step.summary) }));
    }

    if (step.proposalId) {
      const proposal = proposalsById.get(String(step.proposalId));
      if (proposal) {
        nodes.push(
          renderProposalCard({
            proposal,
            notify,
            store,
            reloadMetadata,
            onUpdated: async (action) => {
              await refreshProposals();
              if (action === 'approved' && typeof onProposalApproved === 'function') {
                await onProposalApproved(proposal);
              }
              renderMessages();
            },
          }),
        );
      } else {
        nodes.push(
          el('a', {
            href: '/designer/ai-proposals',
            className: 'btn btn-sm',
            'data-nav': 'true',
            text: t('ui.aiChat.openProposalInbox'),
          }),
        );
      }
    }

    return el('div', {
      className: 'ai-chat-tool-card',
      'data-testid': `ai-chat-tool-${step.name || 'step'}`,
    }, nodes);
  }

  function renderMessages() {
    clearNode(messagesHost);
    if (loading) {
      messagesHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
      return;
    }

    const msgs = Array.isArray(activeConversation?.messages) ? activeConversation.messages : [];
    if (msgs.length === 0 && !streamingText && streamingTools.length === 0) {
      messagesHost.appendChild(
        el('p', { className: 'muted-text ai-chat-empty-msg', text: t('ui.aiChat.emptyMessages') }),
      );
      return;
    }

    for (const msg of msgs) {
      if (msg.role === 'user') {
        messagesHost.appendChild(
          el('div', { className: 'ai-chat-bubble ai-chat-bubble-user', 'data-testid': 'ai-chat-msg-user' }, [
            el('div', { className: 'ai-chat-plain-text', text: String(msg.content?.text ?? '') }),
          ]),
        );
      } else if (msg.role === 'assistant') {
        messagesHost.appendChild(
          el('div', { className: 'ai-chat-bubble ai-chat-bubble-assistant', 'data-testid': 'ai-chat-msg-assistant' }, [
            renderSafeMessageText(msg.content?.text ?? ''),
          ]),
        );
      } else if (msg.role === 'tool') {
        messagesHost.appendChild(
          renderToolStep({
            name: msg.content?.name || '',
            state: msg.content?.ok === false ? 'failed' : 'done',
            summary: msg.content?.summary || '',
            proposalId: msg.content?.proposalId || null,
          }),
        );
      }
    }

    for (const step of streamingTools) {
      messagesHost.appendChild(renderToolStep(step));
    }

    if (streamingText) {
      messagesHost.appendChild(
        el('div', {
          className: 'ai-chat-bubble ai-chat-bubble-assistant is-streaming',
          'data-testid': 'ai-chat-streaming-bubble',
        }, [renderSafeMessageText(streamingText)]),
      );
    }

    if (activeRunId && !streamingText && streamingTools.length === 0) {
      messagesHost.appendChild(
        el('p', { className: 'muted-text ai-chat-thinking', text: t('ui.aiChat.thinking') }),
      );
    }

    messagesHost.scrollTop = messagesHost.scrollHeight;
  }

  function renderComposer() {
    clearNode(composerHost);
    const conn = selectedConnection();
    const canSendNow = Boolean(currentApp && conn && conn.usable && conn.consented && !activeRunId && !sending);

    const textarea = el('textarea', {
      className: 'textarea ai-chat-textarea',
      rows: '2',
      placeholder: t('ui.aiChat.composerPlaceholder'),
      'aria-label': t('ui.aiChat.composerPlaceholder'),
      disabled: !currentApp || !conn || !conn.usable || !conn.consented || Boolean(activeRunId) || sending,
      'data-testid': 'ai-chat-input',
      onKeydown: (ev) => {
        if (shouldSendOnComposerKey(ev)) {
          ev.preventDefault();
          void handleSend(textarea.value);
        }
      },
    });

    const sendBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary btn-sm',
      disabled: !canSendNow,
      'data-testid': 'ai-chat-send-btn',
      text: t('ui.aiChat.sendBtn'),
      onClick: () => { void handleSend(textarea.value); },
    });

    const stopBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger btn-sm',
      disabled: !activeRunId,
      hidden: !activeRunId,
      'data-testid': 'ai-chat-stop-btn',
      text: t('ui.aiChat.stopBtn'),
      onClick: () => { void handleStopRun(); },
    });

    composerHost.appendChild(textarea);
    composerHost.appendChild(
      el('div', { className: 'ai-chat-composer-actions' }, [
        el('span', { className: 'muted-text ai-chat-hint', text: t('ui.aiChat.composerHint') }),
        el('div', { className: 'row-actions' }, [stopBtn, sendBtn]),
      ]),
    );
  }

  function render() {
    renderHeader();
    renderControls();
    renderBanners();
    renderMessages();
    renderComposer();
  }

  async function init() {
    loading = true;
    render();
    try {
      await loadConnections();
      await loadConversations();
      if (conversations.length > 0) {
        await openConversation(conversations[0].id);
      }
    } catch (err) {
      errorText = err instanceof ApiError ? err.message : String(err);
    } finally {
      loading = false;
      render();
    }
  }

  function setApp(nextApp, nextLabel) {
    if (nextApp === currentApp) return;
    currentApp = nextApp || '';
    currentAppLabel = nextLabel || nextApp || '';
    activeConversationId = null;
    activeConversation = null;
    stopPolling();
    streamingText = '';
    streamingTools = [];
    lastEndReason = null;
    void loadConversations().then(async () => {
      if (conversations.length > 0) {
        await openConversation(conversations[0].id);
      } else {
        render();
      }
    }).catch(() => render());
  }

  function focus() {
    const input = composerHost.querySelector('textarea:not(:disabled)');
    if (input) {
      input.focus();
      return;
    }
    const closeBtn = headerHost.querySelector('[data-testid="ai-chat-close-btn"]');
    if (closeBtn) closeBtn.focus();
  }

  function close() {
    stopPolling();
    if (typeof onClose === 'function') onClose();
  }

  function destroy() {
    destroyed = true;
    stopPolling();
    if (typeof document !== 'undefined') {
      document.removeEventListener('visibilitychange', onVisibilityChange);
    }
    root.removeEventListener('keydown', onKeydown);
  }

  void init();

  return {
    element: root,
    setApp,
    focus,
    destroy,
  };
}
