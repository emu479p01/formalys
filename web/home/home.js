/**
 * Home workspace view: identity summary, app cards, Create application (DEV),
 * Import package (DEV/UAT/PROD), and three distinct states:
 *   1) Failed loading with retry (never simulates empty install)
 *   2) No permission
 *   3) No apps yet
 */

import { el, renderBanner, openModal, clearNode, actionBar } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { renderPackageVersions, renderOlderVersionCheck, goesBackToOlderVersion } from '../designer/changeFlow.js';
import { appMark, firstAccessibleFormInApp, canAccessDesigner } from '../core/nav.js';

export function canCreateApplication(user, meta, env) {
  const isDev = String(env || '').toUpperCase() === 'DEV';
  if (!isDev) return false;
  return Boolean(user?.isMasterAdmin || user?.capabilities?.designer || meta?.capabilities?.designer);
}

export function canImportPackage(user, meta) {
  return Boolean(user?.isMasterAdmin || user?.capabilities?.designer || meta?.capabilities?.designer);
}

function openImportPackageModal({ onImported, notify }) {
  const errorHost = el('div');
  const previewHost = el('div', { className: 'form-stack' });
  let previewData = null;
  let highRiskConfirmed = false;
  let olderConfirmed = false;
  let closeModal = () => {};

  const setErr = (msg) => {
    clearNode(errorHost);
    if (msg) errorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  const fileInput = el('input', {
    id: 'import-pkg-file',
    type: 'file',
    className: 'input',
    accept: '.json,.zip,.emupkg,.emuapp.json,.emumodel.json,application/json,application/zip',
    'data-testid': 'import-pkg-file',
  });

  const needsHighRiskCheck = (data) => {
    if (!data) return false;
    const diff = Array.isArray(data.diff) ? data.diff : [];
    return Boolean(data.destructive || diff.some((d) => d.highRisk === true));
  };

  const syncApplyEnabled = () => {
    if (!previewData || previewData.valid === false || !previewData.previewId) {
      applyBtn.disabled = true;
      return;
    }
    applyBtn.disabled = (needsHighRiskCheck(previewData) && !highRiskConfirmed)
      || (goesBackToOlderVersion(previewData) && !olderConfirmed);
  };

  const applyBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    disabled: true,
    'data-testid': 'import-pkg-apply',
    text: t('ui.home.importApplyBtn'),
    onClick: async () => {
      if (!previewData?.previewId) return;
      const hasHighRisk = needsHighRiskCheck(previewData);
      if (hasHighRisk && !highRiskConfirmed) return;
      const older = goesBackToOlderVersion(previewData);
      if (older && !olderConfirmed) return;
      setErr('');
      applyBtn.disabled = true;
      try {
        await api.post('/api/designer/change-sets/apply', {
          previewId: previewData.previewId,
          confirmation: true,
          confirmHighRisk: hasHighRisk && highRiskConfirmed,
          ...(older ? { confirmOlderVersion: true } : {}),
        });
        closeModal('applied');
        notify('success', t('ui.home.importApplied'));
        await onImported();
      } catch (err) {
        setErr(err instanceof ApiError ? err.message : String(err));
        syncApplyEnabled();
      }
    },
  });

  const previewBtn = el('button', {
    type: 'button',
    className: 'btn',
    'data-testid': 'import-pkg-preview',
    text: t('ui.home.importPreviewBtn'),
    onClick: async () => {
      setErr('');
      clearNode(previewHost);
      previewData = null;
      highRiskConfirmed = false;
      olderConfirmed = false;
      applyBtn.disabled = true;
      const file = fileInput.files?.[0];
      if (!file) {
        setErr(t('ui.home.importFile'));
        return;
      }
      previewBtn.disabled = true;
      try {
        const form = new FormData();
        form.append('file', file);
        const result = await api.postForm('/api/designer/packages/import/preview', form);
        previewData = result;
        const diff = Array.isArray(result?.diff) ? result.diff : [];
        const effects = Array.isArray(result?.schemaEffects) ? result.schemaEffects : [];
        const valid = result?.valid !== false;

        previewHost.appendChild(
          renderBanner({
            type: valid ? 'info' : 'warning',
            text: t('ui.home.importPreviewSummary', { count: diff.length }),
          }),
        );

        const diags = Array.isArray(result?.diagnostics) ? result.diagnostics : [];
        const regErrs = Array.isArray(result?.registryErrors) ? result.registryErrors : [];
        if (diags.length > 0 || regErrs.length > 0) {
          previewHost.appendChild(
            el('ul', { className: 'review-error-list' }, [
              ...diags.map((d) => el('li', { text: `${d.path || '/'}: ${d.message || d.code}` })),
              ...regErrs.map((e) => el('li', { text: `${e.name || ''}: ${e.error}` })),
            ]),
          );
        }

        const versions = renderPackageVersions(result);
        if (versions) previewHost.appendChild(versions);

        if (diff.length > 0) {
          previewHost.appendChild(
            el('div', { className: 'table-scroll' }, [
              el('table', { className: 'data-table', 'data-testid': 'home-pkg-diff-table' }, [
                el('thead', null, el('tr', null, [
                  el('th', { text: t('ui.designer.review.colOp') }),
                  el('th', { text: t('ui.designer.review.colKind') }),
                  el('th', { text: t('ui.designer.review.colName') }),
                  el('th', { text: t('ui.designer.review.colRisk') }),
                ])),
                el('tbody', null, diff.slice(0, 50).map((d) =>
                  el('tr', null, [
                    el('td', { text: d.op || '' }),
                    el('td', { text: d.kind || '' }),
                    el('td', { className: 'mono', text: d.name || '' }),
                    el('td', null, el('span', {
                      className: d.highRisk ? 'badge badge-warning' : 'badge badge-neutral',
                      text: d.highRisk ? t('ui.designer.review.riskHigh') : t('ui.designer.review.riskStandard'),
                    })),
                  ]),
                )),
              ]),
            ]),
          );
        }

        if (effects.length > 0) {
          previewHost.appendChild(
            el('div', { className: 'review-section' }, [
              el('h3', { className: 'review-subheading', text: t('ui.designer.review.effectsHeading') }),
              el('ul', { className: 'review-list' }, effects.map((eff) =>
                el('li', { className: 'review-list-row' }, [
                  el('span', { className: eff.type === 'orphan-table' ? 'badge badge-danger' : 'badge badge-owner', text: eff.type }),
                  el('span', { className: 'mono', text: eff.target }),
                ]),
              )),
            ]),
          );
        }

        if (valid && result.destructive) {
          previewHost.appendChild(
            renderBanner({ type: 'warning', text: t('ui.designer.review.destructiveBanner') }),
          );
        }

        if (valid && needsHighRiskCheck(result)) {
          const cb = el('input', {
            type: 'checkbox',
            checked: false,
            'data-testid': 'home-pkg-confirm-high-risk',
            onChange: () => {
              highRiskConfirmed = cb.checked;
              syncApplyEnabled();
            },
          });
          previewHost.appendChild(
            el('label', { className: 'checkbox-row high-risk-confirm-box' }, [
              cb,
              t('ui.designer.review.highRiskCheck'),
            ]),
          );
        }

        if (valid && goesBackToOlderVersion(result)) {
          previewHost.appendChild(renderOlderVersionCheck(false, (checked) => {
            olderConfirmed = checked;
            syncApplyEnabled();
          }));
        }

        syncApplyEnabled();
      } catch (err) {
        setErr(err instanceof ApiError ? err.message : String(err));
      } finally {
        previewBtn.disabled = false;
      }
    },
  });

  const body = el('div', { className: 'form-stack' }, [
    el('p', { className: 'card-desc', text: t('ui.home.importDialogDesc') }),
    errorHost,
    el('div', { className: 'field' }, [
      el('label', { for: 'import-pkg-file', text: t('ui.home.importFile') }),
      fileInput,
    ]),
    previewHost,
  ]);

  closeModal = openModal({
    title: t('ui.home.importDialogTitle'),
    closeLabel: t('ui.common.close'),
    body,
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      previewBtn,
      applyBtn,
    ],
  });
}

export function renderHomeView({ state, onRetryMetadata, onReloadMetadata, notify }) {
  const ctx = state.context ?? { instance: '—', env: '' };
  const user = state.user;
  const env = String(ctx.env || '').toUpperCase();
  const allowCreate = canCreateApplication(user, state.meta, env);
  const allowImport = canImportPackage(user, state.meta);
  const allowDesigner = canAccessDesigner(user, state.meta, env);

  const root = el('div', { 'data-testid': 'view-home' });

  // Page header with Create / Import buttons when apps exist, plus a single
  // non-repeating identity line (instance & environment already live in the header).
  const apps = state.meta?.apps ?? [];
  const headerActions = [];
  if (!state.metaError && apps.length > 0) {
    if (allowCreate) {
      headerActions.push(
        el('a', {
          href: '/designer/wizard',
          className: 'btn btn-primary',
          'data-nav': 'true',
          'data-testid': 'btn-create-app',
          text: t('ui.home.createApp'),
        }),
      );
    }
    if (allowImport) {
      headerActions.push(
        el('button', {
          type: 'button',
          className: allowCreate ? 'btn' : 'btn btn-primary',
          'data-testid': 'btn-import-package',
          text: t('ui.home.importPackage'),
          onClick: () => openImportPackageModal({ onImported: onReloadMetadata, notify }),
        }),
      );
    }
  }

  root.appendChild(
    el('div', { className: 'page-header' }, [
      el('div', null, [
        el('p', { className: 'page-eyebrow', text: t('ui.home.eyebrow') }),
        el('h1', { className: 'page-title', text: t('ui.home.title') }),
        el('p', { className: 'home-identity-line', 'data-testid': 'home-identity-summary' }, [
          el('span', { className: 'muted-text', text: t('ui.home.signedInAs') }),
          el('strong', { 'data-testid': 'home-email', text: user?.email || user?.username || '' }),
          user?.isMasterAdmin
            ? el('span', {
                className: 'badge badge-owner',
                'data-testid': 'master-admin-badge',
                text: t('ui.header.masterAdmin'),
              })
            : null,
        ]),
      ]),
    ]),
  );
  if (headerActions.length) root.appendChild(actionBar(headerActions));

  // State 1: Failed loading (distinct from empty install!)
  if (state.metaError) {
    root.appendChild(
      el('section', {
        className: 'state-panel',
        role: 'alert',
        'data-testid': 'home-state-error',
      }, [
        el('h2', { text: t('ui.home.loadFailedTitle') }),
        el('p', { text: t('ui.home.loadFailedDesc') }),
        renderBanner({ type: 'error', text: state.metaError }),
        el('div', { className: 'state-panel-actions' }, [
          el('button', {
            type: 'button',
            className: 'btn btn-primary',
            'data-testid': 'btn-retry-metadata',
            text: t('ui.common.retry'),
            onClick: onRetryMetadata,
          }),
        ]),
      ]),
    );
    return root;
  }

  if (state.metaLoading && !state.meta) {
    root.appendChild(
      el('section', { className: 'state-panel', role: 'status' }, [
        el('p', { text: t('ui.common.loading') }),
      ]),
    );
    return root;
  }

  // State 2 & 3 when apps.length === 0
  if (apps.length === 0) {
    // State 2: No permission (non-owner without create/import capability)
    if (!allowCreate && !allowImport) {
      root.appendChild(
        el('section', {
          className: 'state-panel',
          'data-testid': 'home-state-no-permission',
        }, [
          el('h2', { text: t('ui.home.noPermissionTitle') }),
          el('p', {
            text: t('ui.home.noPermissionDesc', { email: user?.email || user?.username || '' }),
          }),
        ]),
      );
      return root;
    }

    // State 3: No apps yet (owner / permitted manager)
    const actions = [];
    if (allowCreate) {
      actions.push(
        el('a', {
          href: '/designer/wizard',
          className: 'btn btn-primary',
          'data-nav': 'true',
          'data-testid': 'btn-create-app',
          text: t('ui.home.createApp'),
        }),
      );
    }
    if (allowImport) {
      actions.push(
        el('button', {
          type: 'button',
          className: allowCreate ? 'btn' : 'btn btn-primary',
          'data-testid': 'btn-import-package',
          text: t('ui.home.importPackage'),
          onClick: () => openImportPackageModal({ onImported: onReloadMetadata, notify }),
        }),
      );
    }

    root.appendChild(
      el('section', {
        className: 'state-panel',
        'data-testid': 'home-state-empty',
      }, [
        el('h2', { text: t('ui.home.emptyTitle') }),
        el('p', {
          text: env === 'DEV'
            ? t('ui.home.emptyDescDev')
            : t('ui.home.emptyDescNonDev', { env: env || t('ui.common.unknown') }),
        }),
        el('div', { className: 'state-panel-actions' }, actions),
      ]),
    );
    return root;
  }

  // App cards grid
  const grid = el('div', { className: 'app-grid', 'data-testid': 'home-app-grid' });
  for (const app of apps) {
    const label = app.label || app.name;
    const firstForm = firstAccessibleFormInApp(app);
    const workHref = firstForm
      ? `/app/${encodeURIComponent(app.name)}/form/${encodeURIComponent(firstForm)}`
      : `/app/${encodeURIComponent(app.name)}`;
    const menuCount = Array.isArray(app.menus) ? app.menus.length : 0;
    const metaText = Array.isArray(app.modules) && app.modules.length > 0
      ? app.modules.join(' · ')
      : menuCount === 1
        ? t('ui.home.menuCountOne')
        : menuCount > 1
          ? t('ui.home.menuCount', { count: menuCount })
        : t('ui.home.noMenusNote');

    const cardActions = [
      el('a', {
        href: workHref,
        className: 'btn btn-sm',
        'data-nav': 'true',
        'data-testid': `open-app-${app.name}`,
        text: t('ui.home.openWorkspace'),
      }),
    ];

    const canCustomizeApp = Boolean(
      app.canCustomize ||
      (Array.isArray(state.meta?.customizeApps) && state.meta.customizeApps.includes(app.name)),
    );
    if (allowDesigner || canCustomizeApp) {
      const firstModel = app.models?.[0]?.name;
      const designerHref = firstModel
        ? `/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(firstModel)}`
        : `/designer/app/${encodeURIComponent(app.name)}`;
      cardActions.push(
        el('a', {
          href: designerHref,
          className: 'btn btn-quiet btn-sm',
          'data-nav': 'true',
          'data-testid': `design-app-${app.name}`,
          text: t('ui.home.openDesigner'),
        }),
      );
    }

    grid.appendChild(
      el('article', { className: 'app-card', 'data-testid': `app-card-${app.name}` }, [
        el('div', { className: 'app-card-head' }, [
          el('div', { className: 'app-monogram', 'aria-hidden': 'true' }, appMark(app)),
          el('div', { className: 'app-card-info' }, [
            el('h2', { className: 'app-card-title', text: label }),
            el('p', { className: 'app-card-slug', text: app.name }),
            el('p', { className: 'app-card-meta', text: metaText }),
          ]),
        ]),
        el('div', { className: 'app-card-actions' }, cardActions),
      ]),
    );
  }

  root.appendChild(grid);
  return root;
}
