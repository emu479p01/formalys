/**
 * Shared AI chat helpers reused by Designer AI chat (1.2.0) and
 * Work Assistant (1.4.0).
 *
 * Security rule: All AI text is untrusted — rendered strictly via text nodes.
 * No HTML, no clickable links from AI text.
 */

import { el } from './dom.js';
import { t } from './i18n.js';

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
  'access_changed',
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

export const AI_DATA_TOOL_NAMES = [
  'describe_data',
  'search_records',
  'get_record',
  'summarize_records',
  'propose_record_create',
  'propose_record_update',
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
 * The line under a finished tool step. The server's `name: ok` says nothing the badge
 * does not; a failed step shows why when the server kept a reason.
 */
export function toolStepNote(content) {
  const summary = String(content?.summary ?? '');
  if (summary === `${content?.name}: ok`) return '';
  if (summary === `${content?.name}: failed`) return String(content?.diagnostics ?? '').slice(0, 200);
  return summary;
}

/** Names a listed conversation that has none yet, as the server does: 60 characters of the first message. */
export function titleConversation(conversations, id, text) {
  const entry = findById(conversations, id);
  if (entry && !entry.title) entry.title = Array.from(String(text ?? '')).slice(0, 60).join('');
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
    if (step.recordProposalId) liveKeys.add(`recprop:${idKey(step.recordProposalId)}`);
  }
  const filteredSaved = [];
  for (const msg of Array.isArray(savedMessages) ? savedMessages : []) {
    if (msg?.role === 'tool') {
      const c = msg.content || {};
      const callKey = c.callId ? `${idKey(msg.runId)}:${c.callId}` : '';
      const propKey = c.proposalId ? `prop:${idKey(c.proposalId)}` : '';
      const recPropKey = c.recordProposalId ? `recprop:${idKey(c.recordProposalId)}` : '';
      if (
        (callKey && liveKeys.has(callKey)) ||
        (propKey && liveKeys.has(propKey)) ||
        (recPropKey && liveKeys.has(recPropKey))
      ) {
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

export function isSheetViewport() {
  return typeof window !== 'undefined' && window.innerWidth <= SHEET_BREAKPOINT_PX;
}

/**
 * Traps Tab focus inside a dialog/sheet root and closes on Escape.
 */
export function createSheetKeyHandler(root, { isSheet, isOpen, onClose }) {
  return (event) => {
    if (!isOpen()) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }
    if (event.key === 'Tab' && isSheet()) {
      const focusable = [...root.querySelectorAll(
        'button:not([disabled]), select:not([disabled]), textarea:not([disabled]), input:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
      )].filter((node) => node.offsetParent !== null);
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
  };
}
