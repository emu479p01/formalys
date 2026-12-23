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
import { renderProposalCard, proposalFingerprint } from './aiProposals.js';

export const LONG_POLL_WAIT_SECONDS = 15;
export const HIDDEN_PAUSE_MS = 30_000;
export const MAX_POLL_ERRORS = 5;
export const POLL_BACKOFF_MS = [1000, 2000, 4000, 8000, 15000];
export const SHEET_BREAKPOINT_PX = 1024;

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

export const AI_TOOL_NAMES = [
  'get_capabilities',
  'get_artifact_schema',
  'get_change_set_schema',
  'list_artifacts',
  'validate_change_set',
  'propose_change_set',
  'get_proposal_status',
];

export function idKey(value) {
  if (value === null || value === undefined || value === '') return '';
  return String(value);
}

export function findById(list, rawId) {
  const key = idKey(rawId);
  if (!key || !Array.isArray(list)) return null;
  return list.find((item) => item && idKey(item.id) === key) || null;
}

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
 * Applies a long-poll batch using the server's exclusive `after` / `next` cursor.
 * Returns accepted (non-duplicate) events and the next cursor verbatim from `serverNext`.
 */
export function advanceRunCursor(prevCursor, events, serverNext, seenSeqs) {
  const accepted = [];
  let maxSeen = Number.isFinite(prevCursor) ? prevCursor : 0;
  for (const ev of Array.isArray(events) ? events : []) {
    if (!ev || typeof ev !== 'object') continue;
    const seq = typeof ev.seq === 'number' && Number.isFinite(ev.seq) ? ev.seq : null;
    if (seq !== null) {
      if (seenSeqs && seenSeqs.has(seq)) continue;
      if (seenSeqs) seenSeqs.add(seq);
      if (seq > maxSeen) maxSeen = seq;
    }
    accepted.push(ev);
  }
  const nextCursor =
    typeof serverNext === 'number' && Number.isFinite(serverNext) && serverNext >= prevCursor
      ? serverNext
      : maxSeen;
  return { accepted, nextCursor };
}

/**
 * Reconciles persisted tool messages with replayed live tool events so reopening
 * an active conversation never displays duplicate tool or proposal cards.
 */
export function reconcileToolSteps(savedMessages, liveTools, liveRunId = null) {
  const liveKeys = new Set();
  for (const step of Array.isArray(liveTools) ? liveTools : []) {
    if (step.callId) liveKeys.add(`${idKey(liveRunId)}:${step.callId}`);
    if (step.proposalId) liveKeys.add(`prop:${idKey(step.proposalId)}`);
  }
  const filteredSaved = [];
  for (const msg of Array.isArray(savedMessages) ? savedMessages : []) {
    if (msg?.role === 'tool') {
      const c = msg.content || {};
      const callKey = c.callId ? `${idKey(msg.runId)}:${c.callId}` : '';
      const propKey = c.proposalId ? `prop:${idKey(c.proposalId)}` : '';
      if ((callKey && liveKeys.has(callKey)) || (propKey && liveKeys.has(propKey))) {
        continue;
      }
    }
    filteredSaved.push(msg);
  }
  return { saved: filteredSaved, live: Array.isArray(liveTools) ? liveTools : [] };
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

function isSheetViewport() {
  return typeof window !== 'undefined' && window.innerWidth <= SHEET_BREAKPOINT_PX;
}

export function createAiChatPanel({
  state,
  store,
  appName,
  appLabel,
  notify,
  announce,
  reloadMetadata,
  onProposalApproved,
  onClose,
}) {
  let destroyed = false;
  let openState = true;
  let viewGen = 0;

  let connections = [];
  let conversations = [];
  let retentionDays = 30;
  let selectedConnectionId = null;
  let activeConversationId = null;
  let activeConversation = null;
  let proposalsById = new Map();
  let mountedProposalCards = new Map(); // propKey -> { fingerprint, node }
  let draftsByConv = new Map(); // convKey -> string

  let currentApp = appName || '';
  let currentAppLabel = appLabel || appName || '';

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

  function draftKeyFor(convId, app) {
    const ck = idKey(convId);
    return ck ? `conv:${ck}` : `new:${app || ''}`;
  }

  function currentDraftKey() {
    return draftKeyFor(activeConversationId, currentApp);
  }

  function syncModalSemantics() {
    const sheet = openState && isSheetViewport();
    if (sheet) {
      root.setAttribute('role', 'dialog');
      root.setAttribute('aria-modal', 'true');
    } else {
      root.setAttribute('role', 'region');
      root.removeAttribute('aria-modal');
    }
  }

  function stopPolling({ keepPausedRun = false } = {}) {
    pollToken += 1;
    if (pollTimer) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
    if (activeAbort) {
      try { activeAbort.abort(); } catch { /* ignore */ }
      activeAbort = null;
    }
    polling = false;
    pollErrorCount = 0;
    if (!keepPausedRun) {
      activeRunId = null;
      pausedRunId = null;
    }
  }

  function schedulePoll(runId, token, delayMs) {
    if (destroyed || !openState || hiddenPaused || activeRunId !== runId || token !== pollToken) return;
    if (pollTimer) clearTimeout(pollTimer);
    pollTimer = setTimeout(() => {
      pollTimer = null;
      void pollOnce(runId, token);
    }, delayMs);
  }

  function onVisibilityChange() {
    if (typeof document === 'undefined') return;
    if (document.hidden) {
      if (hiddenSince === null) hiddenSince = Date.now();
      return;
    }
    hiddenSince = null;
    if (hiddenPaused && pausedRunId && !destroyed && openState) {
      hiddenPaused = false;
      const resumeId = pausedRunId;
      pausedRunId = null;
      startPolling(resumeId, lastSeq, { keepBuffer: true });
    }
  }

  function onDocKeydown(event) {
    if (destroyed || !openState) return;
    const sheet = isSheetViewport();
    if (event.key === 'Escape' && (sheet || root.contains(document.activeElement))) {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (sheet && event.key === 'Tab') {
      const focusable = root.querySelectorAll(
        'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
      );
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (!root.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
      } else if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
  }

  function onResize() {
    syncModalSemantics();
  }

  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', onVisibilityChange);
    document.addEventListener('keydown', onDocKeydown);
  }
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', onResize);
  }
  syncModalSemantics();

  function usableConnections() {
    return connections.filter((c) => c.usable);
  }

  function effectiveConnection() {
    if (activeConversation && activeConversation.connectionId !== undefined && activeConversation.connectionId !== null) {
      return findById(connections, activeConversation.connectionId);
    }
    return findById(connections, selectedConnectionId);
  }

  function showInPlaceNotice(type, text) {
    if (type === 'error') {
      errorText = String(text || '');
      noticeText = '';
    } else {
      noticeText = String(text || '');
    }
    if (typeof announce === 'function') announce(text);
    renderBanners();
  }

  async function refreshProposals(expectedGen = viewGen) {
    try {
      const res = await api.get('/api/designer/ai-proposals');
      if (destroyed || !openState || expectedGen !== viewGen) return;
      const list = Array.isArray(res?.data) ? res.data : [];
      const next = new Map();
      for (const p of list) {
        if (p && p.id !== undefined && p.id !== null) next.set(idKey(p.id), p);
      }
      proposalsById = next;
    } catch {
      /* non-fatal for chat rendering */
    }
  }

  async function loadConnections(expectedGen = viewGen) {
    const res = await api.get('/api/ai/connections');
    if (destroyed || !openState || expectedGen !== viewGen) return;
    connections = Array.isArray(res?.data) ? res.data : [];
    const usable = usableConnections();
    if (!findById(connections, selectedConnectionId)) {
      selectedConnectionId = usable[0]?.id ?? connections[0]?.id ?? null;
    }
  }

  async function loadConversations(expectedGen = viewGen, targetApp = currentApp) {
    if (!targetApp) {
      if (expectedGen === viewGen) conversations = [];
      return;
    }
    const res = await api.get(`/api/ai/conversations?app=${encodeURIComponent(targetApp)}`);
    if (destroyed || !openState || expectedGen !== viewGen || targetApp !== currentApp) return;
    conversations = Array.isArray(res?.data) ? res.data : [];
    if (typeof res?.retentionDays === 'number' && res.retentionDays > 0) {
      retentionDays = res.retentionDays;
    }
  }

  async function openConversation(convId) {
    const gen = ++viewGen;
    stopPolling();
    streamingRunId = null;
    streamingText = '';
    streamingTools = [];
    streamingBubbleEl = null;
    lastEndReason = null;
    lastSeq = 0;
    seenSeqs = new Set();
    errorText = '';
    noticeText = '';
    mountedProposalCards.clear();

    const targetApp = currentApp;
    const targetConvKey = idKey(convId);
    activeConversationId = targetConvKey ? convId : null;

    if (!targetConvKey) {
      activeConversation = null;
      convLoading = false;
      render();
      return;
    }

    activeConversation = null;
    convLoading = true;
    render();

    try {
      const conv = await api.get(`/api/ai/conversations/${encodeURIComponent(convId)}`);
      if (destroyed || !openState || gen !== viewGen || targetApp !== currentApp || idKey(activeConversationId) !== targetConvKey) {
        return;
      }
      activeConversation = conv;
      activeConversationId = conv?.id ?? convId;
      if (conv?.connectionId !== undefined && conv?.connectionId !== null) {
        const bound = findById(connections, conv.connectionId);
        if (bound) selectedConnectionId = bound.id;
      }
      const needsProposals = (conv?.messages || []).some((m) => m?.role === 'tool' && m?.content?.proposalId);
      if (needsProposals) {
        await refreshProposals(gen);
        if (destroyed || !openState || gen !== viewGen) return;
      }
      convLoading = false;
      render();
      if (conv?.activeRunId) {
        startPolling(conv.activeRunId, 0);
      }
    } catch (err) {
      if (destroyed || !openState || gen !== viewGen) return;
      convLoading = false;
      errorText = err instanceof ApiError ? err.message : String(err);
      render();
    }
  }

  function startPolling(runId, afterSeq = 0, { keepBuffer = false } = {}) {
    if (!runId || destroyed || !openState) return;
    stopPolling();
    activeRunId = runId;
    const myToken = pollToken;
    lastSeq = afterSeq;
    if (!keepBuffer) {
      seenSeqs = new Set();
      streamingRunId = runId;
      streamingText = '';
      streamingTools = [];
      streamingBubbleEl = null;
    }
    pollErrorCount = 0;
    hiddenPaused = false;
    pausedRunId = null;
    renderComposer();
    void pollOnce(runId, myToken);
  }

  function updateStreamingBubbleInPlace() {
    if (!streamingText) return false;
    if (streamingBubbleEl && streamingBubbleEl.parentNode === messagesHost) {
      clearNode(streamingBubbleEl);
      streamingBubbleEl.appendChild(renderSafeMessageText(streamingText));
      messagesHost.scrollTop = messagesHost.scrollHeight;
      return true;
    }
    return false;
  }

  async function pollOnce(runId, myToken) {
    if (destroyed || !openState || polling || activeRunId !== runId || myToken !== pollToken) return;

    if (typeof document !== 'undefined' && document.hidden && hiddenSince !== null) {
      if (Date.now() - hiddenSince >= HIDDEN_PAUSE_MS) {
        hiddenPaused = true;
        pausedRunId = runId;
        polling = false;
        return;
      }
    }

    const myGen = viewGen;
    const myConvId = activeConversationId;
    const myConvKey = idKey(myConvId);
    const controller = typeof AbortController === 'function' ? new AbortController() : null;
    activeAbort = controller;
    polling = true;

    try {
      const url = `/api/ai/runs/${encodeURIComponent(runId)}?after=${encodeURIComponent(lastSeq)}&wait=${LONG_POLL_WAIT_SECONDS}`;
      const res = await api.get(url, controller ? { signal: controller.signal } : undefined);

      if (destroyed || !openState || myToken !== pollToken || activeRunId !== runId || myGen !== viewGen) {
        return;
      }

      if (activeAbort === controller) activeAbort = null;
      polling = false;
      pollErrorCount = 0;

      const { accepted, nextCursor } = advanceRunCursor(lastSeq, res?.events, res?.next, seenSeqs);
      lastSeq = nextCursor;

      let ended = false;
      let sawProposal = false;
      let sawText = false;
      let sawTool = false;

      for (const ev of accepted) {
        if (ev?.type === 'text' && typeof ev.text === 'string') {
          streamingText += ev.text;
          sawText = true;
        } else if (ev?.type === 'tool') {
          sawTool = true;
          const existingIdx = streamingTools.findIndex((x) => x.callId && x.callId === ev.callId);
          const item = {
            callId: ev.callId || `${ev.name}-${streamingTools.length}`,
            name: ev.name || '',
            state: ev.state || 'started',
            proposalId: ev.proposalId ?? null,
            code: ev.code || null,
          };
          if (existingIdx >= 0) {
            streamingTools[existingIdx] = { ...streamingTools[existingIdx], ...item };
          } else {
            streamingTools.push(item);
          }
          if (ev.proposalId !== undefined && ev.proposalId !== null) sawProposal = true;
        } else if (ev?.type === 'end') {
          ended = true;
          lastEndReason = ev.reason || res?.reason || null;
        }
      }

      if (sawProposal) {
        await refreshProposals(myGen);
        if (destroyed || !openState || myToken !== pollToken || myGen !== viewGen) return;
      }

      if (res?.status && res.status !== 'running') {
        ended = true;
        if (!lastEndReason && res.reason) lastEndReason = res.reason;
      }

      if (ended) {
        const finishedAnswer = streamingText.trim();
        stopPolling();
        if (finishedAnswer) {
          liveAnswerRegion.textContent = '';
          liveAnswerRegion.textContent = finishedAnswer;
        }
        // Only clear streaming buffer if the matching persisted transcript succeeds.
        let refreshedOk = false;
        if (myConvKey) {
          try {
            const conv = await api.get(`/api/ai/conversations/${encodeURIComponent(myConvId)}`);
            if (!destroyed && openState && myGen === viewGen && idKey(activeConversationId) === myConvKey) {
              activeConversation = conv;
              const needsProposals = (conv?.messages || []).some((m) => m?.role === 'tool' && m?.content?.proposalId);
              if (needsProposals) await refreshProposals(myGen);
              refreshedOk = true;
            }
          } catch {
            if (!destroyed && openState && myGen === viewGen) {
              errorText = t('ui.aiChat.pollFailed');
            }
          }
        }
        if (refreshedOk && !destroyed && openState && myGen === viewGen) {
          streamingRunId = null;
          streamingText = '';
          streamingTools = [];
          streamingBubbleEl = null;
        }
        render();
        return;
      }

      if (sawText && !sawTool && !sawProposal && updateStreamingBubbleInPlace()) {
        schedulePoll(runId, myToken, 0);
        return;
      }
      if (sawText || sawTool || sawProposal) {
        renderMessages();
      }
      schedulePoll(runId, myToken, 0);
    } catch (err) {
      if (activeAbort === controller) activeAbort = null;
      if (myToken !== pollToken || destroyed || !openState || activeRunId !== runId || myGen !== viewGen) {
        return;
      }
      polling = false;
      if (err instanceof ApiError && err.code === 'aborted') {
        return;
      }

      const status = err instanceof ApiError ? err.status : 0;
      if (status === 401 || status === 403 || status === 404) {
        // The server refuses the poll once a right or the session is gone.
        lastEndReason = status === 401 ? 'signed_out' : 'access_lost';
        streamingRunId = null;
        streamingText = '';
        streamingTools = [];
        streamingBubbleEl = null;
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
      schedulePoll(runId, myToken, nextPollBackoffMs(pollErrorCount));
    }
  }

  async function handleStopRun() {
    if (!activeRunId) return;
    const runId = activeRunId;
    try {
      await api.post(`/api/ai/runs/${encodeURIComponent(runId)}/stop`, {});
    } catch (err) {
      if (destroyed || !openState) return;
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    }
  }

  async function handleAcceptConsent(conn) {
    if (!conn) return;
    const myGen = viewGen;
    errorText = '';
    try {
      await api.post(`/api/ai/connections/${encodeURIComponent(conn.id)}/consent`, { accept: true });
      if (destroyed || !openState || myGen !== viewGen) return;
      conn.consented = true;
      render();
    } catch (err) {
      if (destroyed || !openState || myGen !== viewGen) return;
      errorText = err instanceof ApiError ? err.message : String(err);
      renderBanners();
    }
  }

  async function handleNewConversation() {
    if (!currentApp || convLoading) return;
    const conn = findById(connections, selectedConnectionId);
    if (!conn || !conn.usable) {
      errorText = t('ui.aiChat.noUsableConnectionTitle');
      renderBanners();
      return;
    }
    const gen = ++viewGen;
    const targetApp = currentApp;
    const targetConnId = conn.id;
    stopPolling();
    convLoading = true;
    errorText = '';
    noticeText = '';
    render();
    try {
      const created = await api.post('/api/ai/conversations', {
        app: targetApp,
        connectionId: targetConnId,
      });
      if (destroyed || !openState || gen !== viewGen || targetApp !== currentApp) return;
      await loadConversations(gen, targetApp);
      if (destroyed || !openState || gen !== viewGen) return;
      convLoading = false;
      if (created?.id !== undefined && created?.id !== null) {
        await openConversation(created.id);
      } else {
        render();
      }
    } catch (err) {
      if (destroyed || !openState || gen !== viewGen) return;
      convLoading = false;
      errorText = err instanceof ApiError ? err.message : String(err);
      render();
    }
  }

  async function handleDeleteConversation() {
    if (activeConversationId === null || activeConversationId === undefined || convLoading) return;
    const targetId = activeConversationId;
    const targetKey = idKey(targetId);
    const conv = findById(conversations, targetId) || activeConversation;
    const ok = await confirmDialog({
      title: t('ui.aiChat.deleteConvTitle'),
      message: t('ui.aiChat.deleteConvConfirm', { title: conv?.title || t('ui.aiChat.untitledConv') }),
      confirmLabel: t('ui.common.delete'),
      cancelLabel: t('ui.common.cancel'),
      danger: true,
    });
    if (!ok || destroyed || !openState || idKey(activeConversationId) !== targetKey) return;
    const gen = ++viewGen;
    stopPolling();
    convLoading = true;
    render();
    try {
      await api.delete(`/api/ai/conversations/${encodeURIComponent(targetId)}`);
      if (destroyed || !openState || gen !== viewGen) return;
      draftsByConv.delete(draftKeyFor(targetId, currentApp));
      activeConversationId = null;
      activeConversation = null;
      streamingRunId = null;
      streamingText = '';
      streamingTools = [];
      streamingBubbleEl = null;
      lastEndReason = null;
      await loadConversations(gen, currentApp);
      if (destroyed || !openState || gen !== viewGen) return;
      convLoading = false;
      if (conversations.length > 0) {
        await openConversation(conversations[0].id);
      } else {
        render();
      }
    } catch (err) {
      if (destroyed || !openState || gen !== viewGen) return;
      convLoading = false;
      errorText = err instanceof ApiError ? err.message : String(err);
      render();
    }
  }

  async function handleSend(textRaw) {
    const text = String(textRaw || '').trim();
    if (!text || sending || convLoading || activeRunId) return;
    if (!currentApp) {
      errorText = t('ui.aiChat.selectAppFirst');
      renderBanners();
      return;
    }

    const conn = effectiveConnection();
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

    const sendGen = viewGen;
    const targetApp = currentApp;
    const origDraftKey = currentDraftKey();
    draftsByConv.set(origDraftKey, String(textRaw || ''));

    sending = true;
    errorText = '';
    noticeText = '';
    lastEndReason = null;
    renderComposer();
    renderBanners();

    try {
      let targetConvId = activeConversationId;
      let targetConvObj = activeConversation;
      if (targetConvId === null || targetConvId === undefined) {
        const created = await api.post('/api/ai/conversations', {
          app: targetApp,
          connectionId: conn.id,
        });
        if (destroyed || !openState || sendGen !== viewGen || targetApp !== currentApp) return;
        targetConvId = created?.id ?? null;
        targetConvObj = created || null;
        activeConversationId = targetConvId;
        activeConversation = targetConvObj;
        draftsByConv.set(draftKeyFor(targetConvId, targetApp), String(textRaw || ''));
        await loadConversations(sendGen, targetApp);
        if (destroyed || !openState || sendGen !== viewGen || targetApp !== currentApp) return;
      }
      if (targetConvId === null || targetConvId === undefined) {
        return;
      }

      const targetConvKey = idKey(targetConvId);
      const res = await api.post(
        `/api/ai/conversations/${encodeURIComponent(targetConvId)}/messages`,
        { text },
      );

      // Clear draft ONLY after the server accepts the message.
      draftsByConv.delete(origDraftKey);
      draftsByConv.delete(draftKeyFor(targetConvId, targetApp));

      if (destroyed || !openState || sendGen !== viewGen || targetApp !== currentApp || idKey(activeConversationId) !== targetConvKey) {
        return;
      }

      if (activeConversation) {
        if (!Array.isArray(activeConversation.messages)) activeConversation.messages = [];
        activeConversation.messages.push({
          id: `local-${Date.now()}`,
          role: 'user',
          runId: res?.runId ?? null,
          content: { text },
          createdAt: Math.floor(Date.now() / 1000),
        });
      }

      streamingRunId = res?.runId ?? null;
      streamingText = '';
      streamingTools = [];
      streamingBubbleEl = null;

      if (res?.runId) {
        startPolling(res.runId, 0);
      }
      render();
    } catch (err) {
      if (destroyed || !openState || sendGen !== viewGen) return;
      if (err instanceof ApiError) {
        if (err.code === 'consent_required') {
          await loadConnections(sendGen).catch(() => {});
          errorText = t('ui.aiChat.consentRequiredNotice');
        } else if (err.code === 'busy') {
          errorText = t('ui.aiChat.errorBusy');
        } else if (err.code === 'connection_unavailable') {
          await loadConnections(sendGen).catch(() => {});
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
      if (sendGen === viewGen) {
        sending = false;
        if (!destroyed && openState) renderComposer();
      }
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

    const boundConn = activeConversation ? findById(connections, activeConversation.connectionId) : null;
    const isBound = Boolean(activeConversation && activeConversation.connectionId !== undefined && activeConversation.connectionId !== null);
    const connOptions = isBound && boundConn && !usable.some((c) => idKey(c.id) === idKey(boundConn.id))
      ? [boundConn, ...usable]
      : usable;

    const connSel = el('select', {
      className: 'select ai-chat-select',
      'aria-label': t('ui.aiChat.connectionLabel'),
      'data-testid': 'ai-chat-connection-select',
      disabled: isBound || convLoading || Boolean(activeRunId),
      onChange: (ev) => {
        const picked = findById(connections, ev.currentTarget.value);
        selectedConnectionId = picked ? picked.id : null;
        renderBanners();
        renderComposer();
      },
    }, connOptions.map((c) => el('option', {
      value: idKey(c.id),
      selected: isBound ? idKey(c.id) === idKey(activeConversation.connectionId) : idKey(c.id) === idKey(selectedConnectionId),
      text: `${c.name} (${c.model})`,
    })));

    const convSel = el('select', {
      className: 'select ai-chat-select',
      'aria-label': t('ui.aiChat.conversationLabel'),
      'data-testid': 'ai-chat-conversation-select',
      disabled: !currentApp || convLoading || conversations.length === 0,
      onChange: (ev) => {
        const picked = findById(conversations, ev.currentTarget.value);
        if (picked) void openConversation(picked.id);
      },
    }, conversations.length > 0
      ? conversations.map((c) => el('option', {
          value: idKey(c.id),
          selected: idKey(c.id) === idKey(activeConversationId),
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
          disabled: !currentApp || convLoading,
          'data-testid': 'ai-chat-new-conv-btn',
          text: t('ui.aiChat.newBtn'),
          onClick: () => { void handleNewConversation(); },
        }),
        el('button', {
          type: 'button',
          className: 'btn btn-quiet btn-sm',
          disabled: activeConversationId === null || activeConversationId === undefined || convLoading,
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
    const conn = effectiveConnection();

    if (!loading && usable.length === 0 && !conn) {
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

    if (noticeText) {
      bannerHost.appendChild(renderBanner({ type: 'success', text: noticeText }));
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

  function getOrBuildProposalCard(proposal) {
    const pKey = idKey(proposal.id);
    const fp = proposalFingerprint(proposal);
    const cached = mountedProposalCards.get(pKey);
    if (cached && cached.fingerprint === fp) {
      return cached.node;
    }
    const cardNode = renderProposalCard({
      proposal,
      notify,
      onNotice: showInPlaceNotice,
      store,
      reloadMetadata: (opts) => reloadMetadata?.(opts ?? { render: false }),
      onUpdated: async (action) => {
        await refreshProposals(viewGen);
        if (action === 'approved' && typeof onProposalApproved === 'function') {
          await onProposalApproved(proposal, { onNotice: showInPlaceNotice });
        }
        if (!destroyed && openState) renderMessages();
      },
    });
    if (cardNode) mountedProposalCards.set(pKey, { fingerprint: fp, node: cardNode });
    return cardNode;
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

    if (step.proposalId !== undefined && step.proposalId !== null) {
      const proposal = proposalsById.get(idKey(step.proposalId));
      if (proposal) {
        const card = getOrBuildProposalCard(proposal);
        if (card) nodes.push(card);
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
    streamingBubbleEl = null;
    if (loading || convLoading) {
      messagesHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
      return;
    }

    const { saved, live } = reconcileToolSteps(
      activeConversation?.messages || [],
      streamingTools,
      streamingRunId,
    );

    if (saved.length === 0 && !streamingText && live.length === 0) {
      messagesHost.appendChild(
        el('p', { className: 'muted-text ai-chat-empty-msg', text: t('ui.aiChat.emptyMessages') }),
      );
      return;
    }

    for (const msg of saved) {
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
            proposalId: msg.content?.proposalId ?? null,
          }),
        );
      }
    }

    for (const step of live) {
      messagesHost.appendChild(renderToolStep(step));
    }

    if (streamingText) {
      streamingBubbleEl = el('div', {
        className: 'ai-chat-bubble ai-chat-bubble-assistant is-streaming',
        'data-testid': 'ai-chat-streaming-bubble',
      }, [renderSafeMessageText(streamingText)]);
      messagesHost.appendChild(streamingBubbleEl);
    }

    if (activeRunId && !streamingText && live.length === 0) {
      messagesHost.appendChild(
        el('p', { className: 'muted-text ai-chat-thinking', text: t('ui.aiChat.thinking') }),
      );
    }

    messagesHost.scrollTop = messagesHost.scrollHeight;
  }

  function renderComposer() {
    clearNode(composerHost);
    const conn = effectiveConnection();
    const canSendNow = Boolean(currentApp && conn && conn.usable && conn.consented && !activeRunId && !sending && !convLoading);
    const draftKey = currentDraftKey();

    const textarea = el('textarea', {
      className: 'textarea ai-chat-textarea',
      rows: '2',
      placeholder: t('ui.aiChat.composerPlaceholder'),
      'aria-label': t('ui.aiChat.composerPlaceholder'),
      disabled: !currentApp || !conn || !conn.usable || !conn.consented || Boolean(activeRunId) || sending || convLoading,
      'data-testid': 'ai-chat-input',
      onInput: (ev) => {
        draftsByConv.set(draftKey, ev.currentTarget.value);
      },
      onKeydown: (ev) => {
        if (shouldSendOnComposerKey(ev)) {
          ev.preventDefault();
          void handleSend(textarea.value);
        }
      },
    });
    textarea.value = draftsByConv.get(draftKey) || '';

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
    const gen = ++viewGen;
    loading = true;
    render();
    try {
      await loadConnections(gen);
      if (destroyed || !openState || gen !== viewGen) return;
      await loadConversations(gen, currentApp);
      if (destroyed || !openState || gen !== viewGen) return;
      if (conversations.length > 0) {
        const prev = findById(conversations, activeConversationId);
        loading = false;
        await openConversation(prev ? prev.id : conversations[0].id);
        return;
      }
      activeConversationId = null;
      activeConversation = null;
    } catch (err) {
      if (destroyed || !openState || gen !== viewGen) return;
      errorText = err instanceof ApiError ? err.message : String(err);
    } finally {
      if (gen === viewGen) {
        loading = false;
        if (!destroyed && openState) render();
      }
    }
  }

  function setApp(nextApp, nextLabel) {
    if (nextApp === currentApp) return;
    const gen = ++viewGen;
    currentApp = nextApp || '';
    currentAppLabel = nextLabel || nextApp || '';
    activeConversationId = null;
    activeConversation = null;
    mountedProposalCards.clear();
    stopPolling();
    streamingRunId = null;
    streamingText = '';
    streamingTools = [];
    streamingBubbleEl = null;
    lastEndReason = null;
    errorText = '';
    noticeText = '';
    if (!openState) return;
    convLoading = true;
    render();
    void loadConversations(gen, currentApp).then(async () => {
      if (destroyed || !openState || gen !== viewGen) return;
      convLoading = false;
      if (conversations.length > 0) {
        await openConversation(conversations[0].id);
      } else {
        render();
      }
    }).catch(() => {
      if (gen === viewGen) {
        convLoading = false;
        if (!destroyed && openState) render();
      }
    });
  }

  function pause() {
    openState = false;
    viewGen += 1;
    stopPolling();
    syncModalSemantics();
  }

  function resume() {
    if (destroyed) return;
    openState = true;
    syncModalSemantics();
    void init();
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
    pause();
    if (typeof onClose === 'function') onClose();
  }

  function destroy() {
    destroyed = true;
    openState = false;
    viewGen += 1;
    stopPolling();
    if (typeof document !== 'undefined') {
      document.removeEventListener('visibilitychange', onVisibilityChange);
      document.removeEventListener('keydown', onDocKeydown);
    }
    if (typeof window !== 'undefined') {
      window.removeEventListener('resize', onResize);
    }
  }

  void init();

  return {
    element: root,
    setApp,
    pause,
    resume,
    focus,
    destroy,
  };
}
