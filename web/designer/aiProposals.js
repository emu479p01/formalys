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
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { kindLabel } from './model.js';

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
  return new Date(ms).toLocaleString();
}

function statusBadge(status) {
  const s = String(status || 'pending').toLowerCase();
  if (s === 'approved') return { cls: 'badge badge-success', text: t('ui.designer.aiProposals.statusApproved') };
  if (s === 'rejected') return { cls: 'badge badge-danger', text: t('ui.designer.aiProposals.statusRejected') };
  if (s === 'pending') return { cls: 'badge badge-warning', text: t('ui.designer.aiProposals.statusPending') };
  return { cls: 'badge badge-neutral', text: s };
}

function opLabel(op) {
  if (op === 'create') return t('ui.designer.review.opCreate');
  if (op === 'delete') return t('ui.designer.review.opDelete');
  return t('ui.designer.review.opUpdate');
}

function renderDiffSection(preview) {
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

function renderWarningsAndEffects(preview) {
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
              text: String(eff?.type || ''),
            }),
            el('span', { className: 'mono', text: String(eff?.target || '') }),
          ]),
        )),
      ]),
    );
  }

  return nodes;
}

function renderCodeChanges(executableChanges) {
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

export function renderAiProposalsView({ store, notify, reloadMetadata, readOnly = false, env = 'DEV' }) {
  let proposals = [];
  let selectedId = null;
  let loading = true;
  let loadError = null;
  let busy = false;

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

    const syncApproveState = () => {
      if (busy || !isPending || !proposal.canApprove || proposal.stale) {
        approveBtn.disabled = true;
        return;
      }
      approveBtn.disabled = !confirmChecked || (needsHighRisk && !highRiskChecked);
    };

    approveBtn.addEventListener('click', async () => {
      const payload = buildApproveProposalPayload(proposal, {
        confirmation: confirmChecked,
        confirmHighRisk: highRiskChecked,
      });
      if (!payload) return;
      busy = true;
      syncApproveState();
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
        await load();
      } catch (err) {
        errHost.appendChild(
          renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
      } finally {
        busy = false;
        syncApproveState();
      }
    });

    const rejectBtn = el('button', {
      type: 'button',
      className: 'btn btn-danger btn-sm',
      disabled: busy || !isPending,
      'data-testid': 'ai-proposal-reject-btn',
      text: t('ui.designer.aiProposals.rejectBtn'),
      onClick: async () => {
        const ok = await confirmDialog({
          title: t('ui.designer.aiProposals.rejectBtn'),
          message: t('ui.designer.aiProposals.rejectConfirm'),
          confirmLabel: t('ui.designer.aiProposals.rejectBtn'),
          cancelLabel: t('ui.common.cancel'),
          danger: true,
        });
        if (!ok) return;
        busy = true;
        clearNode(errHost);
        try {
          await api.post(`/api/designer/ai-proposals/${encodeURIComponent(proposal.id)}/reject`, {});
          notify('success', t('ui.designer.aiProposals.rejectedNotice'));
          await load();
        } catch (err) {
          errHost.appendChild(
            renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
          );
        } finally {
          busy = false;
        }
      },
    });

    const deleteBtn = deletable
      ? el('button', {
          type: 'button',
          className: 'btn btn-sm',
          disabled: busy,
          'data-testid': 'ai-proposal-delete-btn',
          text: t('ui.common.delete'),
          onClick: async () => {
            const ok = await confirmDialog({
              title: t('ui.common.delete'),
              message: t('ui.designer.aiProposals.deleteConfirm'),
              confirmLabel: t('ui.common.delete'),
              cancelLabel: t('ui.common.cancel'),
              danger: true,
            });
            if (!ok) return;
            busy = true;
            clearNode(errHost);
            try {
              await api.delete(`/api/designer/ai-proposals/${encodeURIComponent(proposal.id)}`);
              notify('success', t('ui.designer.aiProposals.deletedNotice'));
              await load();
            } catch (err) {
              errHost.appendChild(
                renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
              );
            } finally {
              busy = false;
            }
          },
        })
      : null;

    const confirmControls = isPending && proposal.canApprove && !proposal.stale
      ? el('div', { className: 'form-stack-tight' }, [
          el('label', { className: 'checkbox-row' }, [
            el('input', {
              type: 'checkbox',
              'data-testid': 'ai-proposal-confirm-check',
              onChange: (ev) => {
                confirmChecked = Boolean(ev.currentTarget.checked);
                syncApproveState();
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
                    syncApproveState();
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

    return el('section', { className: 'card form-stack', 'data-testid': `ai-proposal-detail-${proposal.id}` }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('div', { className: 'row-actions' }, [
            el('h2', { className: 'card-title', text: String(changeSet.description || proposal.tokenName || proposal.id) }),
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
        el('div', { className: 'page-actions' }, [
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-sm',
                text: t('ui.common.refresh'),
                onClick: () => { void load(); },
              })
            : null,
        ]),
      ]),
    );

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
                  className: 'btn btn-quiet btn-sm',
                  'aria-pressed': String(selected),
                  text: summary,
                  onClick: () => {
                    selectedId = p.id;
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
              el('td', { 'data-label': t('ui.designer.aiProposals.colToken'), className: 'mono', text: String(p.tokenName || '—') }),
              el('td', { 'data-label': t('ui.designer.aiProposals.colAuthor'), text: String(p.createdBy || '—') }),
              el('td', { 'data-label': t('ui.designer.aiProposals.colStatus') }, el('span', { className: st.cls, text: st.text })),
              el('td', { 'data-label': t('ui.designer.aiProposals.colCreated'), className: 'mono', text: formatDateTime(p.createdAt) }),
            ]);
          })),
        ]),
      ]),
    ]);

    root.appendChild(listCard);
    const activeProposal = proposals.find((p) => p.id === selectedId) || proposals[0];
    root.appendChild(renderDetail(activeProposal));
  }

  void load();
  return root;
}
