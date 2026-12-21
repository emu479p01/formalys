/**
 * Home workspace view: identity summary, app cards, Create application (DEV),
 * Import package (DEV/UAT/PROD), and three distinct states:
 *   1) Failed loading with retry (never simulates empty install)
 *   2) No permission
 *   3) No apps yet
 */

import { el, envBadgeClass, renderBanner, openModal, clearNode } from '../core/dom.js';
import { t, supportedLocales, localeDisplayName } from '../core/i18n.js';
import { api, ApiError } from '../core/api.js';
import { firstAccessibleFormInApp, canAccessDesigner } from '../core/nav.js';

export function canCreateApplication(user, meta, env) {
  const isDev = String(env || '').toUpperCase() === 'DEV';
  if (!isDev) return false;
  return Boolean(user?.isMasterAdmin || user?.capabilities?.designer || meta?.capabilities?.designer);
}

export function canImportPackage(user, meta) {
  return Boolean(user?.isMasterAdmin || user?.capabilities?.designer || meta?.capabilities?.designer);
}

function openCreateAppModal({ onCreated, notify }) {
  const errorHost = el('div');
  const setErr = (msg) => {
    clearNode(errorHost);
    if (msg) errorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  const nameInput = el('input', {
    id: 'new-app-name',
    type: 'text',
    className: 'input mono',
    required: true,
    pattern: '[a-z][a-z0-9-]{1,40}',
    placeholder: 'billing',
    'data-testid': 'create-app-name',
  });
  const labelInput = el('input', {
    id: 'new-app-label',
    type: 'text',
    className: 'input',
    required: true,
    placeholder: 'Billing',
    'data-testid': 'create-app-label',
  });
  const localeSelect = el('select', {
    id: 'new-app-locale',
    className: 'select',
    'data-testid': 'create-app-locale',
  }, supportedLocales().map((code) => el('option', { value: code, text: localeDisplayName(code) })));

  let closeModal = () => {};
  const submitBtn = el('button', {
    type: 'submit',
    className: 'btn btn-primary',
    'data-testid': 'create-app-submit',
    text: t('ui.home.createSubmit'),
  });

  const form = el('form', {
    id: 'create-app-form',
    className: 'form-stack',
    novalidate: true,
    onSubmit: async (event) => {
      event.preventDefault();
      setErr('');
      const name = nameInput.value.trim();
      const label = labelInput.value.trim() || name;
      const defaultLocale = localeSelect.value || 'en';
      submitBtn.disabled = true;
      try {
        await api.post('/api/designer/artifacts', {
          kind: 'app',
          artifact: {
            name,
            label,
            defaultLocale,
            availableLocales: [defaultLocale],
          },
        });
        closeModal('created');
        notify('success', t('ui.home.appCreated'));
        await onCreated();
      } catch (err) {
        setErr(err instanceof ApiError ? err.message : String(err));
      } finally {
        submitBtn.disabled = false;
      }
    },
  }, [
    el('p', { className: 'card-desc', text: t('ui.home.createDialogDesc') }),
    errorHost,
    el('div', { className: 'field' }, [
      el('label', { for: 'new-app-name', text: t('ui.home.appName') }),
      nameInput,
      el('p', { className: 'field-hint', text: t('ui.home.appNameHint') }),
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'new-app-label', text: t('ui.home.appLabel') }),
      labelInput,
    ]),
    el('div', { className: 'field' }, [
      el('label', { for: 'new-app-locale', text: t('ui.home.appLocale') }),
      localeSelect,
    ]),
  ]);

  closeModal = openModal({
    title: t('ui.home.createDialogTitle'),
    closeLabel: t('ui.common.close'),
    body: form,
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => closeModal('cancel') }),
      el('button', {
        type: 'button',
        className: 'btn btn-primary',
        'data-testid': 'create-app-confirm',
        text: t('ui.home.createSubmit'),
        onClick: () => form.requestSubmit(),
      }),
    ],
  });
}

function openImportPackageModal({ onImported, notify }) {
  const errorHost = el('div');
  const previewHost = el('div');
  let previewData = null;
  let closeModal = () => {};

  const setErr = (msg) => {
    clearNode(errorHost);
    if (msg) errorHost.appendChild(renderBanner({ type: 'error', text: msg }));
  };

  const fileInput = el('input', {
    id: 'import-pkg-file',
    type: 'file',
    className: 'input',
    accept: '.json,.zip,.emupkg,application/json,application/zip',
    'data-testid': 'import-pkg-file',
  });

  const applyBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    disabled: true,
    'data-testid': 'import-pkg-apply',
    text: t('ui.home.importApplyBtn'),
    onClick: async () => {
      if (!previewData?.previewId) return;
      setErr('');
      applyBtn.disabled = true;
      try {
        await api.post('/api/designer/change-sets/apply', {
          previewId: previewData.previewId,
          confirmed: true,
        });
        closeModal('applied');
        notify('success', t('ui.home.importApplied'));
        await onImported();
      } catch (err) {
        setErr(err instanceof ApiError ? err.message : String(err));
        applyBtn.disabled = false;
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
        const diffCount = Array.isArray(result?.diff) ? result.diff.length : 0;
        previewHost.appendChild(
          renderBanner({
            type: result?.valid === false ? 'warning' : 'info',
            text: t('ui.home.importPreviewSummary', { count: diffCount }),
          }),
        );
        if (Array.isArray(result?.diff) && result.diff.length > 0) {
          const list = el('ul', { className: 'nav-list' }, result.diff.slice(0, 20).map((d) =>
            el('li', { className: 'mono', text: `${d.op} ${d.kind} ${d.name}` }),
          ));
          previewHost.appendChild(list);
        }
        applyBtn.disabled = result?.valid === false || !result?.previewId;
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

  // Identity summary bar (D12: email, Master Admin badge, instance, environment)
  root.appendChild(
    el('div', { className: 'identity-summary', 'data-testid': 'home-identity-summary' }, [
      el('div', { className: 'identity-summary-meta' }, [
        el('span', { className: 'muted-text', text: t('ui.home.signedInAs') }),
        el('strong', { 'data-testid': 'home-email', text: user?.email || user?.username || '' }),
        user?.isMasterAdmin
          ? el('span', { className: 'badge badge-owner', text: t('ui.header.masterAdmin') })
          : null,
      ]),
      el('div', { className: 'identity-summary-meta' }, [
        el('span', { className: 'muted-text', text: `${t('ui.header.instance')}:` }),
        el('strong', { text: ctx.instance || '—' }),
        el('span', { className: envBadgeClass(env), text: env || 'ENV' }),
      ]),
    ]),
  );

  // Page header with Create / Import buttons when apps exist
  const apps = state.meta?.apps ?? [];
  const headerActions = [];
  if (!state.metaError && apps.length > 0) {
    if (allowCreate) {
      headerActions.push(
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'btn-create-app',
          text: t('ui.home.createApp'),
          onClick: () => openCreateAppModal({ onCreated: onReloadMetadata, notify }),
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
        el('p', { className: 'page-subtitle', text: t('ui.home.subtitle') }),
      ]),
      headerActions.length ? el('div', { className: 'page-actions' }, headerActions) : null,
    ]),
  );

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
        el('button', {
          type: 'button',
          className: 'btn btn-primary',
          'data-testid': 'btn-create-app',
          text: t('ui.home.createApp'),
          onClick: () => openCreateAppModal({ onCreated: onReloadMetadata, notify }),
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
            : t('ui.home.emptyDescNonDev', { env: env || 'PROD' }),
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
    const monogram = label.trim().slice(0, 1).toUpperCase() || 'A';
    const firstForm = firstAccessibleFormInApp(app);
    const workHref = firstForm
      ? `/app/${encodeURIComponent(app.name)}/form/${encodeURIComponent(firstForm)}`
      : `/app/${encodeURIComponent(app.name)}`;
    const menuCount = Array.isArray(app.menus) ? app.menus.length : 0;
    const metaText = Array.isArray(app.modules) && app.modules.length > 0
      ? app.modules.join(' · ')
      : menuCount > 0
        ? t('ui.home.menuCount', { count: menuCount })
        : t('ui.home.noMenusNote');

    const cardActions = [
      el('a', {
        href: workHref,
        className: 'btn btn-primary btn-sm',
        'data-nav': 'true',
        'data-testid': `open-app-${app.name}`,
        text: t('ui.home.openWorkspace'),
      }),
    ];

    if (allowDesigner || app.canCustomize) {
      const firstModel = app.models?.[0]?.name;
      const designerHref = firstModel
        ? `/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(firstModel)}`
        : `/designer/app/${encodeURIComponent(app.name)}`;
      cardActions.push(
        el('a', {
          href: designerHref,
          className: 'btn btn-sm',
          'data-nav': 'true',
          'data-testid': `design-app-${app.name}`,
          text: t('ui.home.openDesigner'),
        }),
      );
    }

    grid.appendChild(
      el('article', { className: 'app-card', 'data-testid': `app-card-${app.name}` }, [
        el('div', null, [
          el('div', { className: 'app-card-head' }, [
            el('div', { className: 'app-monogram', 'aria-hidden': 'true', text: monogram }),
            el('div', null, [
              el('h2', { className: 'app-card-title', text: label }),
              el('p', { className: 'app-card-slug', text: app.name }),
            ]),
          ]),
          el('p', { className: 'app-card-meta', text: metaText }),
        ]),
        el('div', { className: 'app-card-actions' }, cardActions),
      ]),
    );
  }

  root.appendChild(grid);
  return root;
}
