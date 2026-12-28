/**
 * Designer AI Proposals inbox (/designer/ai-proposals).
 * Matches contract B5 exactly:
 *   GET    /api/designer/ai-proposals -> { data: [{ id, tokenName, createdBy, status, createdAt, reviewedAt, reviewedBy, changeSet, preview, executableChanges, canApprove, stale }] }
 *   POST   /api/designer/ai-proposals/{id}/approve { confirmation: true, confirmHighRisk? }
 *   POST   /api/designer/ai-proposals/{id}/reject
 *   DELETE /api/designer/ai-proposals/{id} (only after review)
 *
 * Security rule (C5): All text from an AI is untrusted — rendered strictly via text nodes.
 */

import { el, clearNode, renderBanner, confirmDialog } from '../core/dom.js';
import { getLocale, t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { kindLabel } from './model.js';

const SECURITY_ARTIFACT_KINDS = new Set(['privilege', 'duty', 'role']);
const SENSITIVE_KEY_RE = /(permission|privilege|duty|duties|role|secret|encrypt|credential|password|token|key|auth|access|runas|timeout|exec|setting|security|grant|policy|scope|allowed)/i;

export function isSensitiveDiffKey(kind, key) {
  if (SECURITY_ARTIFACT_KINDS.has(String(kind || '').toLowerCase())) return true;
  if (SENSITIVE_KEY_RE.test(String(key || ''))) return true;
  return false;
}

export function formatDiffValue(val) {
  if (val === undefined) return '—';
  if (val === null) return 'null';
  if (typeof val === 'string') return val;
  if (typeof val === 'number' || typeof val === 'boolean') return String(val);
  try {
    return JSON.stringify(val, null, 2);
  } catch {
    return String(val);
  }
}

function stableJson(val) {
  if (val === undefined) return '__undefined__';
  if (val === null || typeof val !== 'object') return JSON.stringify(val);
  if (Array.isArray(val)) return `[${val.map(stableJson).join(',')}]`;
  const keys = Object.keys(val).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${stableJson(val[k])}`).join(',')}}`;
}

export function diffArtifactProperties(before, after, kind = '') {
  const b = before && typeof before === 'object' ? before : {};
  const a = after && typeof after === 'object' ? after : {};
  const keys = [...new Set([...Object.keys(b), ...Object.keys(a)])].sort();
  const diffs = [];
  for (const key of keys) {
    const bv = Object.prototype.hasOwnProperty.call(b, key) ? b[key] : undefined;
    const av = Object.prototype.hasOwnProperty.call(a, key) ? a[key] : undefined;
    if (stableJson(bv) === stableJson(av)) continue;
    diffs.push({
      key,
      before: bv,
      after: av,
      sensitive: isSensitiveDiffKey(kind, key),
    });
  }
  return diffs;
}

export function hasPendingArtifactDiffs(proposal) {
  if (!proposal || typeof proposal !== 'object') return false;
  if (proposal.status !== 'pending') return true;
  return Array.isArray(proposal.artifacts);
}

export function canApproveProposal(proposal) {
  if (!proposal || typeof proposal !== 'object') return false;
  if (proposal.status !== 'pending') return false;
  if (!proposal.canApprove || proposal.stale) return false;
  return Array.isArray(proposal.artifacts);
}

export function effectLabel(type, translate = t) {
  if (type === 'orphan-table') return translate('ui.designer.review.effect.orphanTable');
  if (type === 'create-table') return translate('ui.designer.review.effect.createTable');
  if (type === 'add-field') return translate('ui.designer.review.effect.addField');
  if (type === 'metadata-only') return translate('ui.designer.review.effect.metadataOnly');
  return String(type || '');
}

export function proposalNeedsHighRiskConfirm(proposal) {
  if (!proposal || typeof proposal !== 'object') return false;
  const preview = proposal.preview && typeof proposal.preview === 'object' ? proposal.preview : {};
  const diff = Array.isArray(preview.diff) ? preview.diff : [];
  const exec = Array.isArray(proposal.executableChanges) ? proposal.executableChanges : [];
  return Boolean(preview.destructive || diff.some((d) => d && d.highRisk === true) || exec.length > 0);
}

export function buildApproveProposalPayload(proposal, { confirmation, confirmHighRisk }) {
  if (!confirmation) return null;
  const needsHighRisk = proposalNeedsHighRiskConfirm(proposal);
  if (needsHighRisk && !confirmHighRisk) return null;
  const payload = { confirmation: true };
  if (needsHighRisk) {
    payload.confirmHighRisk = true;
  }
  return payload;
}

export function canDeleteProposal(proposal) {
  return Boolean(proposal && proposal.status && proposal.status !== 'pending');
}

function formatDateTime(raw) {
  if (!raw) return '—';
  const ms = typeof raw === 'number' ? (raw > 1e12 ? raw : raw * 1000) : Date.parse(raw);
  if (Number.isNaN(ms)) return String(raw);
  return new Date(ms).toLocaleString(getLocale());
}

export function statusBadge(status) {
  const s = String(status || 'pending').toLowerCase();
  if (s === 'approved') return { cls: 'badge badge-success', text: t('ui.designer.aiProposals.statusApproved') };
  if (s === 'rejected') return { cls: 'badge badge-danger', text: t('ui.designer.aiProposals.statusRejected') };
  if (s === 'pending') return { cls: 'badge badge-warning', text: t('ui.designer.aiProposals.statusPending') };
  return { cls: 'badge badge-neutral', text: s };
}

export function opLabel(op) {
  if (op === 'create') return t('ui.designer.review.opCreate');
  if (op === 'delete') return t('ui.designer.review.opDelete');
  return t('ui.designer.review.opUpdate');
}

export function renderDiffSection(preview) {
  const diff = Array.isArray(preview?.diff) ? preview.diff : [];
  if (diff.length === 0) {
    return el('p', { className: 'muted-text', text: t('ui.designer.review.noChanges') });
  }
  return el('div', { className: 'table-scroll' }, [
    el('table', { className: 'data-table responsive-table', 'data-testid': 'ai-proposal-diff-table' }, [
      el('thead', null, el('tr', null, [
        el('th', { text: t('ui.designer.review.colOp') }),
        el('th', { text: t('ui.designer.review.colKind') }),
        el('th', { text: t('ui.designer.review.colName') }),
        el('th', { text: t('ui.designer.review.colRisk') }),
      ])),
      el('tbody', null, diff.map((item) => {
        const opClass = item.op === 'delete'
          ? 'badge badge-danger'
          : item.op === 'create'
            ? 'badge badge-success'
            : 'badge badge-owner';
        return el('tr', null, [
          el('td', { 'data-label': t('ui.designer.review.colOp') }, el('span', { className: opClass, text: opLabel(item.op) })),
          el('td', { 'data-label': t('ui.designer.review.colKind'), text: kindLabel(item.kind, t) }),
          el('td', { 'data-label': t('ui.designer.review.colName'), className: 'mono', text: String(item.name || '') }),
          el('td', { 'data-label': t('ui.designer.review.colRisk') }, item.highRisk
            ? el('span', { className: 'badge badge-warning', text: t('ui.designer.review.riskHigh') })
            : el('span', { className: 'badge badge-neutral', text: t('ui.designer.review.riskStandard') })),
        ]);
      })),
    ]),
  ]);
}

export function renderArtifactChangesSection(proposal) {
  const isPending = proposal.status === 'pending';
  const artifacts = Array.isArray(proposal.artifacts) ? proposal.artifacts : null;

  if (artifacts !== null) {
    if (artifacts.length === 0) return null;
    return el('div', { className: 'review-section form-stack-tight', 'data-testid': 'ai-proposal-artifact-changes' }, [
      el('h3', { className: 'review-subheading', text: t('ui.designer.aiProposals.artifactChangesHeading') }),
      ...artifacts.map((entry) => {
        const placement = [entry.app, entry.model].filter(Boolean).join(' / ') || '—';
        const opClass = entry.op === 'delete'
          ? 'badge badge-danger'
          : entry.op === 'create'
            ? 'badge badge-success'
            : 'badge badge-owner';
        const propDiffs = diffArtifactProperties(entry.before, entry.after, entry.kind);
        const hasSensitive = propDiffs.some((d) => d.sensitive) || SECURITY_ARTIFACT_KINDS.has(String(entry.kind || '').toLowerCase());
        return el('div', {
          className: `form-stack-tight${hasSensitive ? ' high-risk-confirm-box' : ''}`,
          'data-testid': `ai-proposal-artifact-${entry.kind}-${entry.name}`,
        }, [
          el('div', { className: 'row-actions' }, [
            el('span', { className: opClass, text: opLabel(entry.op) }),
            el('strong', { text: `${kindLabel(entry.kind, t)}: ` }),
            el('span', { className: 'mono', text: String(entry.name || '') }),
            el('span', { className: 'muted-text mono', text: `(${t('ui.designer.aiProposals.colPlacement')}: ${placement})` }),
            hasSensitive
              ? el('span', { className: 'badge badge-warning', text: t('ui.designer.aiProposals.sensitiveBadge') })
              : null,
          ]),
          propDiffs.length > 0
            ? el('div', { className: 'table-scroll' }, [
                el('table', { className: 'data-table responsive-table' }, [
                  el('thead', null, el('tr', null, [
                    el('th', { text: t('ui.designer.aiProposals.colProperty') }),
                    el('th', { text: t('ui.designer.aiProposals.colBefore') }),
                    el('th', { text: t('ui.designer.aiProposals.colAfter') }),
                  ])),
                  el('tbody', null, propDiffs.map((d) => el('tr', {
                    className: d.sensitive ? 'is-selected' : '',
                  }, [
                    el('td', { 'data-label': t('ui.designer.aiProposals.colProperty') }, [
                      el('span', { className: 'mono', text: d.key }),
                      d.sensitive ? ' ' : null,
                      d.sensitive
                        ? el('span', { className: 'badge badge-warning', text: t('ui.designer.aiProposals.sensitiveBadge') })
                        : null,
                    ]),
                    el('td', { 'data-label': t('ui.designer.aiProposals.colBefore') },
                      el('pre', { className: 'code-preview' }, el('code', { text: formatDiffValue(d.before) })),
                    ),
                    el('td', { 'data-label': t('ui.designer.aiProposals.colAfter') },
                      el('pre', { className: 'code-preview' }, el('code', { text: formatDiffValue(d.after) })),
                    ),
                  ]))),
                ]),
              ])
            : el('p', { className: 'muted-text', text: t('ui.designer.aiProposals.noPropertyDiff') }),
        ]);
      }),
    ]);
  }

  if (isPending) {
    return el('div', { className: 'review-section', 'data-testid': 'ai-proposal-artifacts-missing' }, [
      renderBanner({ type: 'warning', text: t('ui.designer.aiProposals.artifactsMissingPending') }),
    ]);
  }

  // Reviewed proposal without computed live artifacts: show submitted changeSet.operations.
  const ops = Array.isArray(proposal.changeSet?.operations) ? proposal.changeSet.operations : [];
  if (ops.length === 0) return null;
  return el('div', { className: 'review-section form-stack-tight', 'data-testid': 'ai-proposal-submitted-ops' }, [
    el('h3', { className: 'review-subheading', text: t('ui.designer.aiProposals.submittedOpsHeading') }),
    ...ops.map((op) => {
      const art = op?.artifact && typeof op.artifact === 'object' ? op.artifact : null;
      const placement = art ? ([art.app, art.model].filter(Boolean).join(' / ') || '—') : '—';
      const opKind = op?.op === 'delete' ? 'delete' : 'update';
      const opClass = opKind === 'delete' ? 'badge badge-danger' : 'badge badge-owner';
      return el('div', { className: 'form-stack-tight' }, [
        el('div', { className: 'row-actions' }, [
          el('span', { className: opClass, text: String(op?.op || '') }),
          el('strong', { text: `${kindLabel(op?.kind, t)}: ` }),
          el('span', { className: 'mono', text: String(op?.name || '') }),
          el('span', { className: 'muted-text mono', text: `(${t('ui.designer.aiProposals.colPlacement')}: ${placement})` }),
        ]),
        art
          ? el('pre', { className: 'code-preview' }, el('code', { text: formatDiffValue(art) }))
          : null,
      ]);
    }),
  ]);
}

export function renderWarningsAndEffects(preview) {
  const warnings = Array.isArray(preview?.warnings) ? preview.warnings : [];
  const effects = Array.isArray(preview?.schemaEffects) ? preview.schemaEffects : [];
  const nodes = [];

  if (warnings.length > 0) {
    nodes.push(
      el('div', { className: 'review-section' }, [
        el('h3', { className: 'review-subheading', text: t('ui.designer.review.warningsHeading') }),
        el('ul', { className: 'review-list', 'data-testid': 'ai-proposal-warnings' }, warnings.map((w) => {
          const line = typeof w === 'string'
            ? w
            : `${w?.path || ''}${w?.path ? ': ' : ''}${w?.message || w?.code || ''}`;
          return el('li', { className: 'muted-text', text: line });
        })),
      ]),
    );
  }

  if (effects.length > 0) {
    nodes.push(
      el('div', { className: 'review-section' }, [
        el('h3', { className: 'review-subheading', text: t('ui.designer.review.effectsHeading') }),
        el('ul', { className: 'review-list', 'data-testid': 'ai-proposal-effects' }, effects.map((eff) =>
          el('li', { className: 'review-list-row' }, [
            el('span', {
              className: eff?.type === 'orphan-table' ? 'badge badge-danger' : 'badge badge-owner',
              text: effectLabel(eff?.type, t),
            }),
            el('span', { className: 'mono', text: String(eff?.target || '') }),
          ]),
        )),
      ]),
    );
  }

  return nodes;
}

export function renderCodeChanges(executableChanges) {
  const items = Array.isArray(executableChanges) ? executableChanges : [];
  if (items.length === 0) return null;

  return el('div', { className: 'review-section', 'data-testid': 'ai-proposal-code-changes' }, [
    el('h3', { className: 'review-subheading', text: t('ui.designer.aiProposals.codeChangesHeading') }),
    renderBanner({ type: 'warning', text: t('ui.designer.aiProposals.codeChangesWarning') }),
    ...items.map((item) => {
      if (typeof item === 'string') {
        return el('p', { className: 'mono', text: item });
      }
      const title = [item?.kind ? kindLabel(item.kind, t) : '', item?.name || ''].filter(Boolean).join(': ');
      const beforeText = typeof item?.before === 'string' ? item.before : '';
      const afterText = typeof item?.after === 'string' ? item.after : '';
      return el('div', { className: 'form-stack-tight' }, [
        title ? el('div', { className: 'mono' }, el('strong', { text: title })) : null,
        beforeText || afterText
          ? el('div', { className: 'form-grid' }, [
              el('div', { className: 'field' }, [
                el('label', { text: t('ui.designer.aiProposals.codeBefore') }),
                el('pre', { className: 'code-preview' }, el('code', { text: beforeText || t('ui.common.none') })),
              ]),
              el('div', { className: 'field' }, [
                el('label', { text: t('ui.designer.aiProposals.codeAfter') }),
                el('pre', { className: 'code-preview' }, el('code', { text: afterText || t('ui.common.none') })),
              ]),
            ])
          : null,
      ]);
    }),
  ]);
}

export function proposalFingerprint(proposal) {
  if (!proposal || typeof proposal !== 'object') return '';
  return JSON.stringify({
    id: proposal.id,
    status: proposal.status,
    stale: Boolean(proposal.stale),
    canApprove: Boolean(proposal.canApprove),
    diff: proposal.preview?.diff || null,
    warnings: proposal.preview?.warnings || null,
    effects: proposal.preview?.schemaEffects || null,
    artifacts: proposal.artifacts || null,
    exec: proposal.executableChanges || null,
  });
}

export function renderProposalCard({ proposal, notify, onNotice, store, reloadMetadata, onUpdated }) {
  if (!proposal || typeof proposal !== 'object') return null;

  const st = statusBadge(proposal.status);
  const preview = proposal.preview && typeof proposal.preview === 'object' ? proposal.preview : {};
  const changeSet = proposal.changeSet && typeof proposal.changeSet === 'object' ? proposal.changeSet : {};
  const isPending = proposal.status === 'pending';
  const hasArtifactsForApproval = hasPendingArtifactDiffs(proposal);
  const approveAllowed = canApproveProposal(proposal);
  const needsHighRisk = proposalNeedsHighRiskConfirm(proposal);

  const errHost = el('div');
  let busy = false;
  let confirmChecked = false;
  let highRiskChecked = false;

  const approveBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary btn-sm',
    disabled: true,
    'data-testid': `ai-chat-proposal-approve-${proposal.id}`,
    text: t('ui.designer.aiProposals.approveBtn'),
  });

  const rejectBtn = el('button', {
    type: 'button',
    className: 'btn btn-danger btn-sm',
    disabled: !isPending,
    'data-testid': `ai-chat-proposal-reject-${proposal.id}`,
    text: t('ui.designer.aiProposals.rejectBtn'),
  });

  const syncActionState = () => {
    approveBtn.disabled = busy || !approveAllowed || !confirmChecked || (needsHighRisk && !highRiskChecked);
    rejectBtn.disabled = busy || !isPending;
  };

  approveBtn.addEventListener('click', async () => {
    const payload = buildApproveProposalPayload(proposal, {
      confirmation: confirmChecked,
      confirmHighRisk: highRiskChecked,
    });
    if (!payload || !approveAllowed) return;
    busy = true;
    syncActionState();
    clearNode(errHost);
    try {
      await api.post(`/api/designer/ai-proposals/${encodeURIComponent(proposal.id)}/approve`, payload);
      const noticeMsg = t('ui.designer.aiProposals.approvedNotice');
      if (typeof onNotice === 'function') onNotice('success', noticeMsg);
      else notify?.('success', noticeMsg);
      if (typeof onUpdated === 'function') {
        await onUpdated('approved', proposal);
      } else {
        if (typeof store?.reload === 'function') {
          try { await store.reload(); } catch { /* ignore */ }
        }
        if (typeof reloadMetadata === 'function') {
          try { await reloadMetadata(); } catch { /* ignore */ }
        }
      }
    } catch (err) {
      errHost.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
    } finally {
      busy = false;
      syncActionState();
    }
  });

  rejectBtn.addEventListener('click', async () => {
    const ok = await confirmDialog({
      title: t('ui.designer.aiProposals.rejectBtn'),
      message: t('ui.designer.aiProposals.rejectConfirm'),
      confirmLabel: t('ui.designer.aiProposals.rejectBtn'),
      cancelLabel: t('ui.common.cancel'),
      danger: true,
    });
    if (!ok) return;
    busy = true;
    syncActionState();
    clearNode(errHost);
    try {
      await api.post(`/api/designer/ai-proposals/${encodeURIComponent(proposal.id)}/reject`, {});
      const noticeMsg = t('ui.designer.aiProposals.rejectedNotice');
      if (typeof onNotice === 'function') onNotice('success', noticeMsg);
      else notify?.('success', noticeMsg);
      if (typeof onUpdated === 'function') {
        await onUpdated('rejected', proposal);
      }
    } catch (err) {
      errHost.appendChild(
        renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
      );
    } finally {
      busy = false;
      syncActionState();
    }
  });

  const confirmControls = isPending && proposal.canApprove && !proposal.stale && hasArtifactsForApproval
    ? el('div', { className: 'form-stack-tight' }, [
        el('label', { className: 'checkbox-row' }, [
          el('input', {
            type: 'checkbox',
            'data-testid': `ai-chat-proposal-confirm-${proposal.id}`,
            onChange: (ev) => {
              confirmChecked = Boolean(ev.currentTarget.checked);
              syncActionState();
            },
          }),
          t('ui.designer.aiProposals.confirmCheck'),
        ]),
        needsHighRisk
          ? el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
              el('input', {
                type: 'checkbox',
                'data-testid': `ai-chat-proposal-high-risk-${proposal.id}`,
                onChange: (ev) => {
                  highRiskChecked = Boolean(ev.currentTarget.checked);
                  syncActionState();
                },
              }),
              t('ui.designer.review.highRiskCheck'),
            ])
          : null,
      ])
    : null;

  return el('div', {
    className: 'ai-chat-proposal form-stack-tight',
    'data-testid': `ai-chat-proposal-${proposal.id}`,
  }, [
    el('div', { className: 'row-actions ai-chat-proposal-head' }, [
      el('strong', { text: String(changeSet.description || t('ui.designer.aiProposals.title')) }),
      el('span', { className: st.cls, text: st.text }),
      proposal.stale
        ? el('span', { className: 'badge badge-danger', text: t('ui.designer.aiProposals.staleBadge') })
        : null,
    ]),
    errHost,
    proposal.stale
      ? renderBanner({ type: 'warning', text: t('ui.designer.aiProposals.staleWarning') })
      : null,
    isPending && !proposal.canApprove
      ? renderBanner({ type: 'info', text: t('ui.designer.aiProposals.cannotApproveNotice') })
      : null,
    renderDiffSection(preview),
    renderArtifactChangesSection(proposal),
    ...renderWarningsAndEffects(preview),
    renderCodeChanges(proposal.executableChanges),
    confirmControls,
    isPending
      ? el('div', { className: 'row-actions' }, [approveBtn, rejectBtn])
      : null,
  ]);
}

export function renderAiProposalsView({ store, notify, reloadMetadata, readOnly = false, env = 'DEV' }) {
  let proposals = [];
  let selectedId = null;
  let loading = true;
  let loadError = null;
  let busy = false;
  let focusDetailHeading = false;

  const root = el('div', { className: 'form-stack', 'data-testid': 'designer-ai-proposals-view' });

  async function load() {
    if (readOnly) {
      loading = false;
      render();
      return;
    }
    loading = true;
    loadError = null;
    render();
    try {
      const res = await api.get('/api/designer/ai-proposals');
      proposals = Array.isArray(res?.data) ? res.data : [];
      if (!proposals.some((p) => p.id === selectedId)) {
        selectedId = proposals[0]?.id ?? null;
      }
    } catch (err) {
      loadError = err;
    } finally {
      loading = false;
      render();
    }
  }

  function renderDetail(proposal) {
    if (!proposal) {
      return el('section', { className: 'card' }, [
        el('p', { className: 'muted-text', text: t('ui.designer.aiProposals.selectPrompt') }),
      ]);
    }

    const st = statusBadge(proposal.status);
    const preview = proposal.preview && typeof proposal.preview === 'object' ? proposal.preview : {};
    const changeSet = proposal.changeSet && typeof proposal.changeSet === 'object' ? proposal.changeSet : {};
    const isPending = proposal.status === 'pending';
    const hasArtifactsForApproval = hasPendingArtifactDiffs(proposal);
    const approveAllowed = canApproveProposal(proposal);
    const needsHighRisk = proposalNeedsHighRiskConfirm(proposal);
    const deletable = canDeleteProposal(proposal);

    const errHost = el('div');
    let confirmChecked = false;
    let highRiskChecked = false;

    const approveBtn = el('button', {
      type: 'button',
      className: 'btn btn-primary btn-sm',
      disabled: true,
      'data-testid': 'ai-proposal-approve-btn',
      text: t('ui.designer.aiProposals.approveBtn'),
    });

    const rejectBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger btn-sm',
      disabled: busy || !isPending,
      'data-testid': 'ai-proposal-reject-btn',
      text: t('ui.designer.aiProposals.rejectBtn'),
    });

    const deleteBtn = deletable
      ? el('button', {
          type: 'button',
          className: 'btn btn-sm',
          disabled: busy,
          'data-testid': 'ai-proposal-delete-btn',
          text: t('ui.common.delete'),
        })
      : null;

    const syncActionState = () => {
      approveBtn.disabled = busy || !approveAllowed || !confirmChecked || (needsHighRisk && !highRiskChecked);
      rejectBtn.disabled = busy || !isPending;
      if (deleteBtn) deleteBtn.disabled = busy;
    };

    approveBtn.addEventListener('click', async () => {
      const payload = buildApproveProposalPayload(proposal, {
        confirmation: confirmChecked,
        confirmHighRisk: highRiskChecked,
      });
      if (!payload || !approveAllowed) return;
      busy = true;
      syncActionState();
      clearNode(errHost);
      try {
        await api.post(`/api/designer/ai-proposals/${encodeURIComponent(proposal.id)}/approve`, payload);
        notify('success', t('ui.designer.aiProposals.approvedNotice'));
        if (typeof store?.reload === 'function') {
          try { await store.reload(); } catch { /* ignore reload error after apply */ }
        }
        if (typeof reloadMetadata === 'function') {
          try { await reloadMetadata(); } catch { /* ignore */ }
        }
        // Clear busy BEFORE reloading/re-rendering so freshly rendered actions are enabled.
        busy = false;
        await load();
      } catch (err) {
        errHost.appendChild(
          renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
      } finally {
        busy = false;
        syncActionState();
      }
    });

    rejectBtn.addEventListener('click', async () => {
      const ok = await confirmDialog({
        title: t('ui.designer.aiProposals.rejectBtn'),
        message: t('ui.designer.aiProposals.rejectConfirm'),
        confirmLabel: t('ui.designer.aiProposals.rejectBtn'),
        cancelLabel: t('ui.common.cancel'),
        danger: true,
      });
      if (!ok) return;
      busy = true;
      syncActionState();
      clearNode(errHost);
      try {
        await api.post(`/api/designer/ai-proposals/${encodeURIComponent(proposal.id)}/reject`, {});
        notify('success', t('ui.designer.aiProposals.rejectedNotice'));
        // Clear busy BEFORE reloading/re-rendering so the Delete button is immediately enabled.
        busy = false;
        await load();
      } catch (err) {
        errHost.appendChild(
          renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
      } finally {
        busy = false;
        syncActionState();
      }
    });

    if (deleteBtn) {
      deleteBtn.addEventListener('click', async () => {
        const ok = await confirmDialog({
          title: t('ui.common.delete'),
          message: t('ui.designer.aiProposals.deleteConfirm'),
          confirmLabel: t('ui.common.delete'),
          cancelLabel: t('ui.common.cancel'),
          danger: true,
        });
        if (!ok) return;
        busy = true;
        syncActionState();
        clearNode(errHost);
        try {
          await api.delete(`/api/designer/ai-proposals/${encodeURIComponent(proposal.id)}`);
          notify('success', t('ui.designer.aiProposals.deletedNotice'));
          // Clear busy BEFORE reloading/re-rendering so actions on the next proposal are enabled.
          busy = false;
          await load();
        } catch (err) {
          errHost.appendChild(
            renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
          );
        } finally {
          busy = false;
          syncActionState();
        }
      });
    }

    const confirmControls = isPending && proposal.canApprove && !proposal.stale && hasArtifactsForApproval
      ? el('div', { className: 'form-stack-tight' }, [
          el('label', { className: 'checkbox-row' }, [
            el('input', {
              type: 'checkbox',
              'data-testid': 'ai-proposal-confirm-check',
              onChange: (ev) => {
                confirmChecked = Boolean(ev.currentTarget.checked);
                syncActionState();
              },
            }),
            t('ui.designer.aiProposals.confirmCheck'),
          ]),
          needsHighRisk
            ? el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
                el('input', {
                  type: 'checkbox',
                  'data-testid': 'ai-proposal-high-risk-check',
                  onChange: (ev) => {
                    highRiskChecked = Boolean(ev.currentTarget.checked);
                    syncActionState();
                  },
                }),
                t('ui.designer.review.highRiskCheck'),
              ])
            : null,
        ])
      : null;

    const metaParts = [
      `${t('ui.designer.aiProposals.colToken')}: ${String(proposal.tokenName || '—')}`,
      `${t('ui.designer.aiProposals.colAuthor')}: ${String(proposal.createdBy || '—')}`,
      `${t('ui.designer.aiProposals.colCreated')}: ${formatDateTime(proposal.createdAt)}`,
    ];
    if (proposal.reviewedAt) {
      metaParts.push(
        `${t('ui.designer.aiProposals.colReviewed')}: ${formatDateTime(proposal.reviewedAt)} (${String(proposal.reviewedBy || '—')})`,
      );
    }

    const detailHeading = el('h2', {
      className: 'card-title',
      tabindex: '-1',
      'data-testid': 'ai-proposal-detail-heading',
      text: String(changeSet.description || proposal.tokenName || proposal.id),
    });

    return el('section', { className: 'card form-stack', 'data-testid': `ai-proposal-detail-${proposal.id}` }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          changeSet.description
            ? el('p', { className: 'page-eyebrow', text: t('ui.designer.aiProposals.aiDescriptionLabel') })
            : null,
          el('div', { className: 'row-actions' }, [
            detailHeading,
            el('span', { className: st.cls, text: st.text }),
            proposal.stale
              ? el('span', { className: 'badge badge-danger', text: t('ui.designer.aiProposals.staleBadge') })
              : null,
          ]),
          el('p', { className: 'card-desc', text: metaParts.join(' · ') }),
        ]),
      ]),
      errHost,
      proposal.stale
        ? renderBanner({ type: 'warning', text: t('ui.designer.aiProposals.staleWarning') })
        : null,
      isPending && !proposal.canApprove
        ? renderBanner({ type: 'info', text: t('ui.designer.aiProposals.cannotApproveNotice') })
        : null,
      renderDiffSection(preview),
      renderArtifactChangesSection(proposal),
      ...renderWarningsAndEffects(preview),
      renderCodeChanges(proposal.executableChanges),
      confirmControls,
      el('div', { className: 'row-actions' }, [
        isPending ? approveBtn : null,
        isPending ? rejectBtn : null,
        deleteBtn,
      ]),
    ]);
  }

  function render() {
    clearNode(root);
    root.appendChild(
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('p', { className: 'page-eyebrow', text: t('ui.designer.eyebrow') }),
          el('h1', { className: 'page-title', text: t('ui.designer.aiProposals.title') }),
          el('p', { className: 'page-subtitle', text: t('ui.designer.aiProposals.subtitle') }),
        ]),
      ]),
    );
    if (!readOnly) {
      root.appendChild(
        el('div', { className: 'action-bar' }, [
          el('div', { className: 'action-bar-primary' }, [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: t('ui.common.refresh'),
              onClick: () => { void load(); },
            }),
          ]),
        ]),
      );
    }

    if (readOnly) {
      root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.readOnlyBanner', { env }) }));
      return;
    }

    if (loading) {
      root.appendChild(el('section', { className: 'card' }, [el('p', { className: 'muted-text', text: t('ui.common.loading') })]));
      return;
    }

    if (loadError) {
      root.appendChild(
        renderBanner({
          type: 'error',
          text: loadError instanceof ApiError ? loadError.message : String(loadError),
          actions: [
            el('button', { type: 'button', className: 'btn btn-sm', text: t('ui.common.retry'), onClick: () => { void load(); } }),
          ],
        }),
      );
      return;
    }

    if (proposals.length === 0) {
      root.appendChild(
        el('section', { className: 'card', 'data-testid': 'ai-proposals-empty' }, [
          el('p', { className: 'muted-text', text: t('ui.designer.aiProposals.empty') }),
        ]),
      );
      return;
    }

    const listCard = el('section', { className: 'card' }, [
      el('div', { className: 'table-scroll' }, [
        el('table', { className: 'data-table responsive-table', 'data-testid': 'ai-proposals-table' }, [
          el('thead', null, el('tr', null, [
            el('th', { text: t('ui.designer.aiProposals.colSummary') }),
            el('th', { text: t('ui.designer.aiProposals.colToken') }),
            el('th', { text: t('ui.designer.aiProposals.colAuthor') }),
            el('th', { text: t('ui.designer.aiProposals.colStatus') }),
            el('th', { text: t('ui.designer.aiProposals.colCreated') }),
          ])),
          el('tbody', null, proposals.map((p) => {
            const st = statusBadge(p.status);
            const selected = p.id === selectedId;
            const summary = String(p.changeSet?.description || p.tokenName || p.id);
            const hasExec = Array.isArray(p.executableChanges) && p.executableChanges.length > 0;
            return el('tr', {
              className: selected ? 'is-selected' : '',
              'data-testid': `ai-proposal-row-${p.id}`,
            }, [
              el('td', { 'data-label': t('ui.designer.aiProposals.colSummary') }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm btn-wrap',
                  'aria-pressed': String(selected),
                  text: summary,
                  onClick: () => {
                    selectedId = p.id;
                    focusDetailHeading = true;
                    render();
                  },
                }),
                hasExec
                  ? el('span', { className: 'badge badge-warning', text: t('ui.designer.aiProposals.execBadge') })
                  : null,
                p.stale
                  ? el('span', { className: 'badge badge-danger', text: t('ui.designer.aiProposals.staleBadge') })
                  : null,
              ]),
              el('td', { 'data-label': t('ui.designer.aiProposals.colToken'), text: String(p.tokenName || '—') }),
              el('td', { 'data-label': t('ui.designer.aiProposals.colAuthor'), text: String(p.createdBy || '—') }),
              el('td', { 'data-label': t('ui.designer.aiProposals.colStatus') }, el('span', { className: st.cls, text: st.text })),
              el('td', { 'data-label': t('ui.designer.aiProposals.colCreated'), text: formatDateTime(p.createdAt) }),
            ]);
          })),
        ]),
      ]),
    ]);

    root.appendChild(listCard);
    const activeProposal = proposals.find((p) => p.id === selectedId) || proposals[0];
    root.appendChild(renderDetail(activeProposal));
    if (focusDetailHeading) {
      focusDetailHeading = false;
      const heading = root.querySelector('[data-testid="ai-proposal-detail-heading"]');
      if (heading && typeof heading.focus === 'function') {
        heading.focus();
      }
    }
  }

  void load();
  return root;
}
