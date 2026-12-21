/**
 * Unified Change-Set Review & Apply modal for the Designer.
 *
 * Every mutation (wizard, artifact create/edit/delete, package import) runs through:
 *   validate -> readable diff + schema effects + expiry + risk warnings -> confirm -> apply.
 *
 * Handles:
 *  - Validation diagnostics & registry errors (422)
 *  - Stale revision (409 or 422 stale_revision): NEVER overwrites; loads latest server
 *    artifact and renders a side-by-side comparison with Re-validate or Reload choices.
 *  - Preview expiry (410 preview_expired): explains 10-minute TTL / max 3 previews
 *    and offers one-click Re-validate.
 *  - Destructive changes & executable code: explains impact and requires explicit
 *    high-risk confirmation checkbox (`confirmHighRisk: true`).
 */

import { el, clearNode, renderBanner, openModal } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { ApiError } from '../core/api.js';
import { isExecutableKind } from './model.js';

function isStaleRevisionError(err) {
  if (!(err instanceof ApiError)) return false;
  if (err.status === 409 && err.code === 'stale_revision') return true;
  const diags = err.payload?.diagnostics;
  return Array.isArray(diags) && diags.some((d) => d?.code === 'stale_revision');
}

function isExpiredPreviewError(err) {
  return err instanceof ApiError && (err.status === 410 || err.code === 'preview_expired');
}

function formatExpiry(expiresAt) {
  if (!expiresAt) return '10 min';
  const ms = typeof expiresAt === 'number'
    ? (expiresAt > 1e12 ? expiresAt : expiresAt * 1000)
    : Date.parse(expiresAt);
  if (Number.isNaN(ms)) return String(expiresAt);
  return new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

function renderDiffTable(diff = []) {
  if (!diff.length) {
    return el('p', { className: 'muted-text', text: t('ui.designer.review.noChanges') });
  }
  return el('div', { className: 'table-scroll' }, [
    el('table', { className: 'data-table', 'data-testid': 'changeset-diff-table' }, [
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
          el('td', null, el('span', { className: opClass, text: item.op })),
          el('td', { className: 'mono', text: item.kind }),
          el('td', { className: 'mono', text: item.name }),
          el('td', null, item.highRisk
            ? el('span', { className: 'badge badge-warning', text: 'High risk' })
            : el('span', { className: 'badge badge-neutral', text: 'Standard' })),
        ]);
      })),
    ]),
  ]);
}

function renderEffects(effects = []) {
  if (!effects.length) return null;
  return el('div', { className: 'review-section' }, [
    el('h3', { className: 'review-subheading', text: t('ui.designer.review.effectsHeading') }),
    el('ul', { className: 'review-list', 'data-testid': 'changeset-effects-list' }, effects.map((eff) => {
      const badgeClass = eff.type === 'orphan-table'
        ? 'badge badge-danger'
        : eff.type === 'create-table' || eff.type === 'add-field'
          ? 'badge badge-owner'
          : 'badge badge-neutral';
      return el('li', { className: 'review-list-row' }, [
        el('span', { className: badgeClass, text: eff.type }),
        el('span', { className: 'mono', text: eff.target }),
      ]);
    })),
  ]);
}

function renderErrorsList(diagnostics = [], registryErrors = []) {
  const items = [
    ...diagnostics.map((d) => `${d.path || '/'}: ${d.message || d.code}`),
    ...registryErrors.map((e) => `${e.kind ? `${e.kind} ` : ''}${e.name || ''}: ${e.error}`),
  ];
  if (!items.length) return null;
  return el('ul', { className: 'review-error-list', 'data-testid': 'changeset-errors-list' }, items.map((line) =>
    el('li', { className: 'mono', text: line }),
  ));
}

function renderWarningsList(warnings = []) {
  if (!warnings.length) return null;
  return el('div', { className: 'review-section' }, [
    el('h3', { className: 'review-subheading', text: t('ui.designer.review.warningsHeading') }),
    el('ul', { className: 'review-list' }, warnings.map((w) =>
      el('li', { className: 'muted-text', text: `${w.path || ''}: ${w.message || w.code}` }),
    )),
  ]);
}

/**
 * Opens the unified Validate -> Diff -> Confirm -> Apply workflow modal.
 *
 * Options:
 *  - store: DesignerStore
 *  - baseRevision: string (revision loaded when user started editing)
 *  - description: string
 *  - operations: [{ op: 'upsert'|'delete', kind, name, artifact? }]
 *  - onApplied: async (result) => void
 *  - onReloadServer: async (latestArtifacts) => void (optional, used on stale revision)
 */
export async function openChangeReviewModal({
  store,
  baseRevision,
  description,
  operations,
  onApplied,
  onReloadServer = null,
}) {
  let currentBaseRevision = baseRevision || store.revision;
  let preview = null;
  let validationErr = null;
  let staleServerArtifacts = null;
  let expiredError = false;
  let highRiskConfirmed = false;
  let busy = false;
  let closeModal = () => {};

  const bodyHost = el('div', { className: 'form-stack', 'data-testid': 'change-review-modal' });
  const footerHost = el('div', { className: 'modal-footer-inline' });

  async function runValidate(overrideRevision = null) {
    busy = true;
    validationErr = null;
    staleServerArtifacts = null;
    expiredError = false;
    preview = null;
    highRiskConfirmed = false;
    if (overrideRevision) currentBaseRevision = overrideRevision;
    renderBody();

    try {
      const payload = {
        version: 1,
        baseRevision: currentBaseRevision,
        source: 'designer',
        description: description || 'Designer change set',
        operations,
      };
      preview = await store.validateChangeSet(payload);
    } catch (err) {
      if (isStaleRevisionError(err)) {
        validationErr = err;
        try {
          const snap = await store.snapshot();
          staleServerArtifacts = snap;
        } catch {
          staleServerArtifacts = { revision: '', artifacts: [] };
        }
      } else if (err instanceof ApiError && err.status === 422 && err.payload) {
        preview = err.payload;
      } else {
        validationErr = err;
      }
    } finally {
      busy = false;
      renderBody();
    }
  }

  async function runApply() {
    if (!preview?.previewId || busy) return;
    busy = true;
    validationErr = null;
    expiredError = false;
    renderBody();
    try {
      const needsHighRisk = Boolean(
        preview.destructive ||
        (preview.diff || []).some((d) => d.highRisk === true || isExecutableKind(d.kind)),
      );
      const res = await store.applyChangeSet(preview.previewId, {
        confirmHighRisk: needsHighRisk && highRiskConfirmed,
      });
      store.rememberOrphansFromEffects(preview.schemaEffects || []);
      closeModal('applied');
      if (onApplied) await onApplied(res, preview);
    } catch (err) {
      if (isExpiredPreviewError(err)) {
        expiredError = true;
        validationErr = err;
      } else if (isStaleRevisionError(err)) {
        validationErr = err;
        try {
          staleServerArtifacts = await store.snapshot();
        } catch {
          staleServerArtifacts = { revision: '', artifacts: [] };
        }
      } else {
        validationErr = err;
      }
      busy = false;
      renderBody();
    }
  }

  function renderStaleComparison() {
    const serverList = staleServerArtifacts?.artifacts || [];
    const blocks = operations.map((op) => {
      const serverArt = serverList.find((a) => a.name === op.name && a.kind === op.kind) || null;
      const draftText = op.op === 'delete'
        ? `DELETE ${op.kind} ${op.name}`
        : JSON.stringify(op.artifact, null, 2);
      const serverText = serverArt
        ? JSON.stringify(serverArt, null, 2)
        : '(not present on server)';
      return el('div', { className: 'stale-compare-grid', 'data-testid': 'stale-revision-compare' }, [
        el('div', { className: 'stale-col' }, [
          el('h4', { className: 'review-subheading', text: `${t('ui.designer.review.yourDraft')} (${op.name})` }),
          el('pre', { className: 'code-compare', text: draftText }),
        ]),
        el('div', { className: 'stale-col' }, [
          el('h4', { className: 'review-subheading', text: `${t('ui.designer.review.serverCurrent')} (${op.name})` }),
          el('pre', { className: 'code-compare', text: serverText }),
        ]),
      ]);
    });

    bodyHost.appendChild(
      renderBanner({
        type: 'warning',
        text: `${t('ui.designer.review.staleTitle')}: ${t('ui.designer.review.staleDesc')}`,
      }),
    );
    for (const b of blocks) bodyHost.appendChild(b);

    footerHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn',
        text: t('ui.designer.review.keepEditing'),
        onClick: () => closeModal('cancel'),
      }),
    );
    if (onReloadServer) {
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          'data-testid': 'btn-stale-reload-server',
          text: t('ui.designer.review.reloadServerBtn'),
          onClick: async () => {
            closeModal('reload');
            await store.load();
            await onReloadServer(staleServerArtifacts);
          },
        }),
      );
    }
    if (staleServerArtifacts?.revision) {
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'btn-stale-revalidate',
          text: t('ui.designer.review.rebaseBtn'),
          onClick: () => void runValidate(staleServerArtifacts.revision),
        }),
      );
    }
  }

  function renderBody() {
    clearNode(bodyHost);
    clearNode(footerHost);

    if (busy) {
      bodyHost.appendChild(el('p', { className: 'muted-text', text: t('ui.common.loading') }));
      return;
    }

    if (staleServerArtifacts) {
      renderStaleComparison();
      return;
    }

    if (expiredError) {
      bodyHost.appendChild(
        renderBanner({ type: 'warning', text: t('ui.designer.review.expiredBanner') }),
      );
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.designer.review.keepEditing'),
          onClick: () => closeModal('cancel'),
        }),
      );
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'btn-revalidate-expired',
          text: t('ui.designer.review.revalidateBtn'),
          onClick: async () => {
            const snap = await store.snapshot().catch(() => null);
            await runValidate(snap?.revision || currentBaseRevision);
          },
        }),
      );
      return;
    }

    if (validationErr && !preview) {
      bodyHost.appendChild(
        renderBanner({
          type: 'error',
          text: validationErr instanceof ApiError ? validationErr.message : String(validationErr),
        }),
      );
      footerHost.appendChild(
        el('button', {
          type: 'button',
          className: 'btn',
          text: t('ui.common.close'),
          onClick: () => closeModal('error'),
        }),
      );
      return;
    }

    if (!preview) return;

    const valid = preview.valid !== false;
    const diff = Array.isArray(preview.diff) ? preview.diff : [];
    const effects = Array.isArray(preview.schemaEffects) ? preview.schemaEffects : [];
    const diagnostics = Array.isArray(preview.diagnostics) ? preview.diagnostics : [];
    const registryErrors = Array.isArray(preview.registryErrors) ? preview.registryErrors : [];
    const warnings = Array.isArray(preview.warnings) ? preview.warnings : [];

    bodyHost.appendChild(
      renderBanner({
        type: valid ? 'success' : 'error',
        text: valid ? t('ui.designer.review.validBanner') : t('ui.designer.review.invalidBanner'),
      }),
    );

    if (validationErr) {
      bodyHost.appendChild(
        renderBanner({
          type: 'error',
          text: validationErr instanceof ApiError ? validationErr.message : String(validationErr),
        }),
      );
    }

    const errList = renderErrorsList(diagnostics, registryErrors);
    if (errList) bodyHost.appendChild(errList);

    const hasExec = diff.some((d) => isExecutableKind(d.kind));
    const hasDestructive = Boolean(preview.destructive || diff.some((d) => d.op === 'delete' && d.highRisk));
    const needsHighRisk = Boolean(hasDestructive || hasExec || diff.some((d) => d.highRisk === true));

    if (hasDestructive) {
      bodyHost.appendChild(
        renderBanner({ type: 'warning', text: t('ui.designer.review.destructiveBanner') }),
      );
    }
    if (hasExec) {
      bodyHost.appendChild(
        renderBanner({ type: 'warning', text: t('ui.designer.review.execBanner') }),
      );
    }

    bodyHost.appendChild(
      el('div', { className: 'review-section' }, [
        el('h3', { className: 'review-subheading', text: t('ui.designer.review.diffHeading') }),
        renderDiffTable(diff),
      ]),
    );

    const effNode = renderEffects(effects);
    if (effNode) bodyHost.appendChild(effNode);

    const warnNode = renderWarningsList(warnings);
    if (warnNode) bodyHost.appendChild(warnNode);

    if (valid && preview.expiresAt) {
      bodyHost.appendChild(
        el('p', {
          className: 'field-hint',
          'data-testid': 'preview-expiry-notice',
          text: t('ui.designer.review.expiryNotice', { time: formatExpiry(preview.expiresAt) }),
        }),
      );
    }

    const applyBtn = el('button', {
      type: 'button',
      className: hasDestructive ? 'btn btn-danger' : 'btn btn-primary',
      'data-testid': 'btn-confirm-apply',
      disabled: !valid || !preview.previewId || (needsHighRisk && !highRiskConfirmed),
      text: t('ui.designer.review.applyBtn'),
      onClick: () => void runApply(),
    });

    if (valid && needsHighRisk) {
      const cb = el('input', {
        type: 'checkbox',
        id: 'confirm-high-risk-cb',
        checked: highRiskConfirmed,
        'data-testid': 'confirm-high-risk',
        onChange: () => {
          highRiskConfirmed = cb.checked;
          applyBtn.disabled = !valid || !preview.previewId || !highRiskConfirmed;
        },
      });
      bodyHost.appendChild(
        el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
          cb,
          t('ui.designer.review.highRiskCheck'),
        ]),
      );
    }

    footerHost.appendChild(
      el('button', {
        type: 'button',
        className: 'btn',
        text: t('ui.designer.review.keepEditing'),
        onClick: () => closeModal('cancel'),
      }),
    );
    footerHost.appendChild(applyBtn);
  }

  closeModal = openModal({
    title: t('ui.designer.review.title'),
    closeLabel: t('ui.common.close'),
    body: bodyHost,
    footer: [footerHost],
  });

  await runValidate();
}

/**
 * Renders a pre-validated package preview (from /api/designer/packages/import/preview)
 * in the exact same Confirm & Apply modal flow.
 */
export function openPackagePreviewModal({ store, preview, onApplied }) {
  let highRiskConfirmed = false;
  let busy = false;
  let closeModal = () => {};
  const errHost = el('div');

  const diff = Array.isArray(preview?.diff) ? preview.diff : [];
  const effects = Array.isArray(preview?.schemaEffects) ? preview.schemaEffects : [];
  const valid = preview?.valid !== false;
  const hasExec = diff.some((d) => isExecutableKind(d.kind));
  const hasDestructive = Boolean(preview?.destructive || diff.some((d) => d.op === 'delete' && d.highRisk));
  const needsHighRisk = Boolean(hasDestructive || hasExec || diff.some((d) => d.highRisk === true));

  const applyBtn = el('button', {
    type: 'button',
    className: hasDestructive ? 'btn btn-danger' : 'btn btn-primary',
    'data-testid': 'pkg-confirm-apply',
    disabled: !valid || !preview?.previewId || (needsHighRisk && !highRiskConfirmed),
    text: t('ui.designer.review.applyBtn'),
    onClick: async () => {
      if (busy) return;
      busy = true;
      applyBtn.disabled = true;
      clearNode(errHost);
      try {
        const res = await store.applyChangeSet(preview.previewId, {
          confirmHighRisk: needsHighRisk && highRiskConfirmed,
        });
        store.rememberOrphansFromEffects(effects);
        closeModal('applied');
        if (onApplied) await onApplied(res);
      } catch (err) {
        errHost.appendChild(
          renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }),
        );
        busy = false;
        applyBtn.disabled = false;
      }
    },
  });

  const body = el('div', { className: 'form-stack' }, [
    renderBanner({
      type: valid ? 'success' : 'error',
      text: valid ? t('ui.designer.review.validBanner') : t('ui.designer.review.invalidBanner'),
    }),
    errHost,
    renderErrorsList(preview?.diagnostics || [], preview?.registryErrors || []),
    hasDestructive ? renderBanner({ type: 'warning', text: t('ui.designer.review.destructiveBanner') }) : null,
    hasExec ? renderBanner({ type: 'warning', text: t('ui.designer.review.execBanner') }) : null,
    renderDiffTable(diff),
    renderEffects(effects),
    valid && preview?.expiresAt
      ? el('p', {
          className: 'field-hint',
          text: t('ui.designer.review.expiryNotice', { time: formatExpiry(preview.expiresAt) }),
        })
      : null,
  ]);

  if (valid && needsHighRisk) {
    const cb = el('input', {
      type: 'checkbox',
      'data-testid': 'pkg-confirm-high-risk',
      onChange: () => {
        highRiskConfirmed = cb.checked;
        applyBtn.disabled = !valid || !preview?.previewId || !highRiskConfirmed;
      },
    });
    body.appendChild(
      el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
        cb,
        t('ui.designer.review.highRiskCheck'),
      ]),
    );
  }

  closeModal = openModal({
    title: t('ui.designer.packages.importTitle'),
    closeLabel: t('ui.common.close'),
    body,
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      applyBtn,
    ],
  });
}
