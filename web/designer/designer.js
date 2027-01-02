/**
 * Formalys 1.0.0 Application Designer (P12 + C1–C9 + P12c).
 *
 * Plain-language business Designer:
 *  - C1: 100% localized strings (en & th)
 *  - C2: Human labels first, plain kind names (Table, Page, Menu, Customization of ...),
 *        technical details (revision hash, origin, layer, IDs) tucked in a Details disclosure
 *  - C3: Clean 2-tab layout (Design | Advanced containing All properties + Raw JSON)
 *  - C5: Distinct DEV/UAT/PROD start pages with ONE main action and no repeated Packages buttons
 *  - C6: Obvious "+ Add" action grouped into Data, Pages, Navigation, Access, Logic, Reports
 *  - C8: 360px phone list view / editor view with clear "<- Back to list" navigation
 *  - C9: Label-first naming that auto-suggests valid prefixed technical names
 *  - P12 #6: Confirm before discarding dirty edits on refresh/model update
 *  - P12 #8: In-flight lock on Review & Save / Delete buttons
 *  - P12 #9: Model create/edit goes through the review modal
 *  - P12 #15: Non-owner forbidden gate for apps without Customize access
 *  - P12 #18: Accessible names on icon buttons + arrow-key roving tabs
 *  - Master Admin only for executable kinds AND security kinds (role/duty/privilege & extensions)
 *  - Principles #8: Plain-language "Who can access this?" summary card
 */

import { el, clearNode, renderBanner, openModal, confirmDialog } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { ApiError } from '../core/api.js';
import { registerArea } from '../core/registry.js';
import { menuGroupState } from '../core/nav.js';
import {
  ARTIFACT_KINDS,
  KIND_GROUPS,
  LAYERS,
  EXT_TARGET_FIELD,
  BASE_KIND_FOR_EXT,
  CATALOG_KEY_FOR_KIND,
  KIND_BADGE_MAP,
  kindLabel,
  isExtensionKind,
  isExecutableKind,
  isSecurityKind,
  namePrefix,
  ensureAppPrefix,
  canonicalExtensionName,
  canExtendLayer,
  suggestTechnicalNameFromLabel,
  blankArtifact,
  prepareArtifactForSave,
  buildModelManifestUpdate,
} from './model.js';
import { createDesignerStore } from './store.js';
import { openChangeReviewModal } from './changeFlow.js';
import { renderSchemaEditor } from './schemaEditor.js';
import {
  renderAppEditor,
  renderTableEditor,
  renderEnumEditor,
  renderFormEditor,
  renderMenuEditor,
  renderPrivilegeEditor,
  renderDutyEditor,
  renderRoleEditor,
} from './editorsCore.js';
import {
  renderViewEditor,
  renderChartEditor,
  renderDataEntityEditor,
  renderCodeEditor,
  renderTranslationEditor,
  renderReportEditor,
} from './editorsSecondary.js';
import { renderAppWizard } from './wizard.js';
import { renderPackagesView, renderOrphansView } from './packages.js';
import { renderAiProposalsView } from './aiProposals.js';
import { createAiChatPanel } from './aiChat.js';

let cachedAccount = null;
let sharedStore = createDesignerStore();
let chatPanelOpen = false;

export function clearDesignerStore() {
  cachedAccount = null;
  sharedStore = createDesignerStore();
  chatPanelOpen = false;
}

function storeForAccount(accountKey) {
  if (cachedAccount !== accountKey) {
    cachedAccount = accountKey;
    sharedStore = createDesignerStore();
  }
  return sharedStore;
}

function layerBadgeClass(layer) {
  const l = String(layer || 'SYS').toUpperCase();
  if (l === 'CUS') return 'badge badge-success';
  if (l === 'DEV') return 'badge badge-warning';
  if (l === 'ISV') return 'badge badge-owner';
  if (l === 'LOC') return 'badge badge-info';
  return 'badge badge-neutral';
}

function canEditApp(state, appName) {
  if (state.user?.isMasterAdmin) return true;
  if (!appName) return true;
  if (Array.isArray(state.meta?.customizeApps) && state.meta.customizeApps.includes(appName)) {
    return true;
  }
  const appMeta = (state.meta?.apps || []).find((a) => a.name === appName);
  return Boolean(appMeta?.canCustomize);
}

/**
 * Plain-language access explanation card (principles.md #8):
 * explains who can see/use this artifact, warns if nobody except Master Admin can reach it,
 * and warns if a privilege/role references items outside the current app.
 */
function renderAccessSummaryCard({ kind, draft, store, appName }) {
  const explainable = new Set(['table', 'form', 'view', 'report', 'function', 'privilege', 'duty', 'role']);
  if (!explainable.has(kind) || !draft.name) return null;

  const privileges = store.artifacts.filter((a) => a.kind === 'privilege').map((a) => a.artifact);
  const duties = store.artifacts.filter((a) => a.kind === 'duty').map((a) => a.artifact);
  const roles = store.artifacts.filter((a) => a.kind === 'role').map((a) => a.artifact);

  const notes = [el('p', { className: 'muted-text', text: t('ui.designer.access.masterAdminAlways') })];

  if (kind === 'privilege' || kind === 'duty' || kind === 'role') {
    // Check for cross-app references (wider than this app)
    const appArtifacts = new Set(
      store.artifacts.filter((a) => a.artifact?.app === appName).map((a) => a.name),
    );
    const foreign = [];
    if (kind === 'privilege') {
      const refs = [
        ...(draft.tablePermissions || []).map((tp) => tp.table),
        ...(draft.forms || []),
        ...(draft.functions || []),
        ...(draft.reports || []),
        ...(draft.views || []),
      ];
      for (const r of refs) {
        if (r && !appArtifacts.has(r) && !r.startsWith('FW_')) foreign.push(r);
      }
    } else if (kind === 'duty') {
      for (const p of draft.privileges || []) {
        if (p && !appArtifacts.has(p) && !p.startsWith('FW_')) foreign.push(p);
      }
    } else if (kind === 'role') {
      for (const r of [...(draft.duties || []), ...(draft.privileges || [])]) {
        if (r && !appArtifacts.has(r) && !r.startsWith('FW_')) foreign.push(r);
      }
    }
    if (foreign.length > 0) {
      notes.push(
        renderBanner({
          type: 'warning',
          text: t('ui.designer.access.crossAppWarning', { targets: [...new Set(foreign)].join(', ') }),
        }),
      );
    }
  } else {
    // Find privileges granting access to this object
    const matchingPrivs = privileges.filter((p) => {
      if (kind === 'table') return (p.tablePermissions || []).some((tp) => tp.table === draft.name);
      if (kind === 'form') return (p.forms || []).includes(draft.name);
      if (kind === 'view') return (p.views || []).includes(draft.name);
      if (kind === 'report') return (p.reports || []).includes(draft.name);
      if (kind === 'function') return (p.functions || []).includes(draft.name);
      return false;
    });
    const privNames = new Set(matchingPrivs.map((p) => p.name));
    const matchingDuties = duties.filter((d) => (d.privileges || []).some((p) => privNames.has(p)));
    const dutyNames = new Set(matchingDuties.map((d) => d.name));
    const matchingRoles = roles.filter(
      (r) =>
        (r.privileges || []).some((p) => privNames.has(p)) ||
        (r.duties || []).some((d) => dutyNames.has(d)),
    );

    const grantedLabels = [
      ...matchingRoles.map((r) => `${kindLabel('role', t)}: ${r.label || r.name}`),
      ...matchingPrivs.map((p) => `${kindLabel('privilege', t)}: ${p.label || p.name}`),
    ];

    if (grantedLabels.length > 0) {
      notes.push(el('p', { text: t('ui.designer.access.grantedVia', { names: grantedLabels.join(', ') }) }));
    } else {
      notes.push(renderBanner({ type: 'warning', text: t('ui.designer.access.nobodyWarning') }));
    }
  }

  return el('div', { className: 'access-summary-card', 'data-testid': 'designer-access-summary' }, [
    el('strong', { className: 'section-mini-title', text: t('ui.designer.access.title') }),
    ...notes,
  ]);
}

function renderGroupedAddPalette({ appName, modelName, canExec, isOwner, onSelectHref }) {
  const groupsWrap = el('div', { className: 'add-groups-grid', 'data-testid': 'kind-create-grid' });

  for (const grp of KIND_GROUPS) {
    const allowedBase = grp.base.filter((k) => {
      if (isExecutableKind(k) && !canExec) return false;
      if (isSecurityKind(k) && !isOwner) return false;
      return true;
    });
    const allowedExt = grp.extensions.filter((k) => {
      if (isExecutableKind(k) && !canExec) return false;
      if (isSecurityKind(k) && !isOwner) return false;
      return true;
    });
    if (allowedBase.length === 0 && allowedExt.length === 0) continue;

    const mkBtn = (kind) => {
      const href = `/designer/app/${encodeURIComponent(appName)}/model/${encodeURIComponent(modelName)}/new/${encodeURIComponent(kind)}`;
      return el('a', {
        href,
        className: 'kind-create-btn',
        'data-nav': 'true',
        'data-testid': `new-artifact-${kind}`,
        onClick: onSelectHref ? () => onSelectHref(href) : null,
      }, [
        el('span', { className: 'kind-chip', text: KIND_BADGE_MAP[kind] || kind }),
        el('span', { text: kindLabel(kind, t) }),
      ]);
    };

    const cardChildren = [
      el('h3', { className: 'add-group-title', text: t(grp.labelKey) }),
      el('div', { className: 'add-group-list' }, allowedBase.map(mkBtn)),
    ];

    if (allowedExt.length > 0) {
      cardChildren.push(
        el('details', { className: 'add-ext-disclosure', 'data-testid': `add-ext-group-${grp.id}` }, [
          el('summary', { className: 'details-summary', text: `${t('ui.designer.customizationsSubgroup')} (${allowedExt.length})` }),
          el('div', { className: 'add-group-list add-ext-list' }, allowedExt.map(mkBtn)),
        ]),
      );
    }

    groupsWrap.appendChild(el('div', { className: 'add-group-card', 'data-testid': `add-group-${grp.id}` }, cardChildren));
  }

  return groupsWrap;
}

function openAddArtifactModal({ appObj, modelObj, canExec, isOwner }) {
  let closeModal = () => {};
  const body = el('div', { className: 'form-stack', 'data-testid': 'add-artifact-modal' }, [
    el('p', { className: 'card-desc', text: t('ui.designer.addDialogDesc') }),
    renderGroupedAddPalette({
      appName: appObj.name,
      modelName: modelObj.name,
      canExec,
      isOwner,
      onSelectHref: () => closeModal('picked'),
    }),
  ]);
  closeModal = openModal({
    title: t('ui.designer.addDialogTitle', { model: modelObj.label || modelObj.name }),
    closeLabel: t('ui.common.close'),
    body,
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.close'), onClick: () => closeModal('cancel') }),
    ],
  });
}

function openModelModal({ store, appName, existing = null, state, notify, reloadMetadata, onSaved }) {
  const errHost = el('div');
  const setErr = (err) => {
    clearNode(errHost);
    if (!err) return;
    errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
  };

  const labelInput = el('input', {
    id: 'model-modal-label',
    type: 'text',
    className: 'input',
    placeholder: t('ui.designer.modelLabelPlaceholder'),
    value: existing?.label || '',
    'data-testid': 'model-modal-label',
  });
  const nameInput = el('input', {
    id: 'model-modal-name',
    type: 'text',
    className: 'input mono',
    disabled: Boolean(existing),
    placeholder: t('ui.designer.modelNamePlaceholder'),
    value: existing?.name || '',
    'data-testid': 'model-modal-name',
  });
  const layerSel = el('select', {
    id: 'model-modal-layer',
    className: 'select',
    'data-testid': 'model-modal-layer',
  }, LAYERS.map((l) => el('option', { value: l, text: l, selected: l === (existing?.layer || 'CUS') })));
  const vendorInput = el('input', {
    id: 'model-modal-vendor',
    type: 'text',
    className: 'input',
    placeholder: t('ui.settings.apps.vendorPlaceholder'),
    value: existing?.license?.vendor || '',
    'data-testid': 'model-modal-vendor',
  });

  const versionInput = el('input', {
    id: 'model-modal-version',
    type: 'text',
    className: 'input mono',
    maxlength: 64,
    placeholder: '1.0.0',
    value: existing?.version || '',
    'data-testid': 'model-modal-version',
  });

  let close = () => {};
  const saveBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    'data-testid': 'model-modal-save',
    text: t('ui.designer.validateAndSave'),
    onClick: async () => {
      setErr(null);
      const modelName = existing ? existing.name : nameInput.value.trim();
      if (!modelName) {
        setErr(t('ui.designer.modelName'));
        return;
      }
      let confirmedDiscard = false;
      if (state.scoped.hasDirty()) {
        const proceed = await confirmDialog({
          title: t('ui.dirty.title'),
          message: t('ui.designer.discardConfirm'),
          confirmLabel: t('ui.dirty.leave'),
          cancelLabel: t('ui.dirty.stay'),
          danger: true,
        });
        if (!proceed) return;
        confirmedDiscard = true;
      }
      const body = {
        label: labelInput.value.trim() || modelName,
        layer: layerSel.value,
        version: versionInput.value.trim(),
      };
      if (body.layer === 'ISV' && vendorInput.value.trim()) {
        body.license = { vendor: vendorInput.value.trim() };
      }
      const appEntry = store.artifacts.find((a) => a.kind === 'app' && a.name === appName);
      const appArtifact = appEntry?.artifact || appEntry;
      if (!appArtifact) {
        setErr(t('ui.designer.notFound'));
        return;
      }
      const nextManifest = buildModelManifestUpdate(appArtifact, modelName, body);
      const baseRevision = store.revision;
      close('review');
      // Finding 2 + P12 #9: Model create/edit goes through the unified revision-bound change-set review flow.
      await openChangeReviewModal({
        store,
        baseRevision,
        description: existing
          ? t('ui.designer.review.modelUpdateDesc', { name: modelName, layer: body.layer, app: appName })
          : t('ui.designer.review.modelCreateDesc', { name: modelName, layer: body.layer, app: appName }),
        operations: [{ op: 'upsert', kind: 'app', name: appName, artifact: nextManifest }],
        onApplied: async () => {
          if (confirmedDiscard) state.scoped._dirtyGuards.clear();
          notify('success', t('ui.designer.savedOk'));
          await reloadMetadata();
          if (onSaved) await onSaved(modelName);
        },
      });
    },
  });

  close = openModal({
    title: existing ? t('ui.designer.editModel') : t('ui.designer.newModel'),
    closeLabel: t('ui.common.close'),
    body: el('div', { className: 'form-stack' }, [
      errHost,
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-label', text: t('ui.designer.modelLabel') }), labelInput]),
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-name', text: t('ui.designer.modelName') }), nameInput]),
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-layer', text: t('ui.designer.layer') }), layerSel]),
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-vendor', text: t('ui.designer.vendor') }), vendorInput]),
      el('div', { className: 'field' }, [
        el('label', { for: 'model-modal-version', text: t('ui.designer.version') }),
        versionInput,
        el('p', { className: 'field-hint', text: t('ui.designer.versionHelp') }),
      ]),
    ]),
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => close('cancel') }),
      saveBtn,
    ],
  });
}

/** A tree with more items than this starts closed around the open one. */
const TREE_OPEN_LIMIT = 30;

let lastTreePlace = null;
// Where each tree was left (one per person and application): without a search, and while searching.
const treeScrolls = new Map();
let treeGroupSeq = 0;

/**
 * A button that opens and closes `list`. While searching everything starts open and what is
 * closed is not remembered.
 */
function treeToggle({ groups, id, fallback, searching, list, controls, ...attrs }, children) {
  const open = searching || groups.isOpen(id, fallback);
  treeGroupSeq += 1;
  list.setAttribute('id', `tree-group-${treeGroupSeq}`);
  list.hidden = !open;
  const button = el('button', {
    type: 'button',
    'aria-expanded': String(open),
    'aria-controls': `tree-group-${treeGroupSeq}`,
    ...attrs,
    onClick: () => set(list.hidden),
  }, [el('span', { className: 'nav-chevron', 'aria-hidden': 'true' }), children]);
  const set = (next) => {
    list.hidden = !next;
    button.setAttribute('aria-expanded', String(next));
    if (!searching) groups.setClosed(id, !next);
  };
  controls.push(set);
  return button;
}

/** Puts the tree back where it was once it is on the page; on arrival the open item is shown. */
function restoreTreeScroll(list, top, navigated) {
  requestAnimationFrame(() => {
    list.scrollTop = top;
    const link = navigated ? list.querySelector('.tree-artifact-link.is-active') : null;
    if (!link) return;
    const box = list.getBoundingClientRect();
    const at = link.getBoundingClientRect();
    if (at.top < box.top || at.bottom > box.bottom) list.scrollTop += at.top - box.top - box.height / 2;
  });
}

// Set while the switcher changes the page, so that the keyboard stays on it.
let focusScopeSwitcher = false;

/**
 * Names the application the address points at and leads to the others. It only navigates: the
 * address alone decides what the tree shows.
 */
function renderAppSwitcher({ apps, state, current, router }) {
  const listed = apps.filter((a) => a.name === current || canEditApp(state, a.name));
  if (current && !listed.some((a) => a.name === current)) listed.push({ name: current });
  const select = el('select', {
    className: 'select',
    'data-testid': 'designer-app-switcher',
    onChange: async () => {
      const next = select.value;
      focusScopeSwitcher = true;
      const moved = await router.navigate(next ? `/designer/app/${encodeURIComponent(next)}` : '/designer');
      if (moved === false) {
        focusScopeSwitcher = false;
        select.value = current;
      }
    },
  }, [
    el('option', { value: '', text: t('ui.designer.allApps') }),
    ...listed.map((a) => el('option', { value: a.name, text: a.label || a.name })),
  ]);
  select.value = current;
  if (focusScopeSwitcher && typeof requestAnimationFrame === 'function') {
    requestAnimationFrame(() => {
      if (!select.isConnected) return;
      focusScopeSwitcher = false;
      select.focus();
      // On a phone the page of the application covers the tree.
      if (document.activeElement !== select) document.querySelector('[data-testid="designer-mobile-back"]')?.focus();
    });
  }
  return el('label', { className: 'tree-scope' }, [
    el('span', { className: 'tree-scope-label', text: t('ui.designer.appSwitcher') }),
    select,
  ]);
}

export function renderDesignerTree({ store, state, route, searchQuery, onSearch, readOnly, env, router, notify, reloadMetadata, onRefresh, onPickMobileItem }) {
  const q = searchQuery.trim().toLowerCase();
  const canExec = store.canChangeExecutables();
  const isOwner = Boolean(state.user?.isMasterAdmin);
  const pane = el('aside', { className: 'designer-tree-pane', 'data-testid': 'designer-tree' });

  const allApps = store.apps || [];
  // An address that names an application limits the tree and its search to that one.
  const scope = route.params?.app || '';
  const apps = scope ? allApps.filter((a) => a.name === scope) : allApps;
  if (allApps.length > 0) {
    pane.appendChild(renderAppSwitcher({ apps: allApps, state, current: scope, router }));
  }

  const searchInput = el('input', {
    type: 'search',
    className: 'input designer-tree-search',
    placeholder: t('ui.designer.treeSearch'),
    'aria-label': t('ui.designer.treeSearch'),
    value: searchQuery,
    'data-testid': 'designer-tree-search',
    onInput: () => onSearch(searchInput.value),
  });
  pane.appendChild(el('div', { className: 'tree-search-wrap' }, [searchInput]));

  const listWrap = el('div', { className: 'tree-scroll' });

  if (allApps.length === 0) {
    listWrap.appendChild(
      el('p', {
        className: 'muted-text tree-empty',
        text: readOnly ? t('ui.designer.treeEmptyReadOnly', { env }) : t('ui.designer.treeEmptyDev'),
      }),
    );
    pane.appendChild(listWrap);
    return pane;
  }

  const userId = state.user?.id;
  const searching = Boolean(q);
  const scrollKey = `${userId}\0${scope}`;
  if (!treeScrolls.has(scrollKey)) treeScrolls.set(scrollKey, { top: 0, searchTop: 0 });
  const treeScroll = treeScrolls.get(scrollKey);
  if (!searching) treeScroll.searchTop = 0;
  listWrap.addEventListener('scroll', () => {
    treeScroll[searching ? 'searchTop' : 'top'] = listWrap.scrollTop;
  });

  // Arrival opens the way to the open item once: a redraw of the same page leaves a closed group alone.
  const place = `${userId}\0${route.path}`;
  const navigated = place !== lastTreePlace;
  lastTreePlace = place;
  const shownApps = new Set(apps.map((a) => a.name));
  const large = store.artifacts
    .filter((a) => a.kind !== 'app' && shownApps.has(a.artifact?.app)).length > TREE_OPEN_LIMIT;
  const controls = [];
  const count = (n) => el('span', { className: 'tree-count', text: String(n) });

  let matchedAny = false;

  for (const app of apps) {
    const isSystemApp = app.name === 'system';
    const appModels = Array.isArray(app.models) ? app.models : [];
    const appArtifacts = store.artifacts.filter(
      (a) => a.kind !== 'app' && a.artifact?.app === app.name,
    );

    const appMatchesDirect = !q ||
      app.name.toLowerCase().includes(q) ||
      String(app.label || '').toLowerCase().includes(q);

    const matchingArtifacts = appArtifacts.filter((entry) => {
      if (!q || appMatchesDirect) return true;
      return (
        entry.name.toLowerCase().includes(q) ||
        entry.kind.toLowerCase().includes(q) ||
        kindLabel(entry.kind, t).toLowerCase().includes(q) ||
        String(entry.artifact?.label || '').toLowerCase().includes(q) ||
        String(entry.artifact?.model || '').toLowerCase().includes(q)
      );
    });

    if (q && !appMatchesDirect && matchingArtifacts.length === 0) continue;
    matchedAny = true;

    const groups = menuGroupState(userId, `designer:${app.name}`);
    if (navigated && scope === app.name) {
      const { model, kind, name } = route.params;
      const way = !model || model === '_' ? ['app'] : ['app', ...(name ? [`model:${model}`, `kind:${model}:${kind}`] : [])];
      for (const id of way) groups.setClosed(id, false);
    }
    const appActive = route.params?.app === app.name && !route.params?.model;
    const appEditable = !readOnly && !isSystemApp && canEditApp(state, app.name);
    const appNode = el('div', { className: 'tree-app-node', 'data-testid': `tree-app-${app.name}` });

    const modelsWrap = el('div', { className: 'tree-children' });
    const shownCount = matchingArtifacts.filter((a) => appModels.some((m) => m.name === a.artifact?.model)).length;
    appNode.appendChild(
      el('div', { className: appActive ? 'tree-row tree-app-row is-active' : 'tree-row tree-app-row' }, [
        treeToggle({
          groups, id: 'app', fallback: !large || apps.length === 1, searching, list: modelsWrap, controls,
          className: 'tree-toggle',
          'data-testid': `tree-toggle-app-${app.name}`,
          'aria-label': t('ui.designer.treeToggle', { name: app.label || app.name }),
        }),
        el('a', {
          href: `/designer/app/${encodeURIComponent(app.name)}`,
          className: 'tree-link',
          'data-nav': 'true',
          'data-testid': `tree-app-link-${app.name}`,
          onClick: onPickMobileItem,
        }, [
          el('span', { className: 'tree-label-col' }, [
            el('span', { className: 'tree-label', text: app.label || app.name }),
            app.label && app.label !== app.name
              ? el('span', { className: 'tree-slug mono', text: app.name })
              : null,
          ]),
        ]),
        count(shownCount),
        appEditable
          ? el('div', { className: 'tree-row-actions' }, [
              el('a', {
                href: `/designer/app/${encodeURIComponent(app.name)}/model/_/app/${encodeURIComponent(app.name)}`,
                className: 'btn btn-quiet btn-xs',
                'data-nav': 'true',
                'data-testid': `tree-edit-app-${app.name}`,
                'aria-label': `${t('ui.designer.editApp')}: ${app.label || app.name}`,
                title: t('ui.designer.editApp'),
                text: '✎',
                onClick: onPickMobileItem,
              }),
              el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-xs',
                'data-testid': `tree-add-model-${app.name}`,
                'aria-label': `${t('ui.designer.newModel')}: ${app.label || app.name}`,
                title: t('ui.designer.newModel'),
                text: '+',
                onClick: () =>
                  openModelModal({
                    store,
                    appName: app.name,
                    state,
                    notify,
                    reloadMetadata,
                    onSaved: async (mName) => {
                      await onRefresh();
                      await router.navigate(`/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(mName)}`);
                    },
                  }),
              }),
            ])
          : null,
      ]),
    );

    // Models under App
    for (const model of appModels) {
      const modelArtifacts = matchingArtifacts.filter((a) => a.artifact?.model === model.name);
      const modelMatches = !q ||
        appMatchesDirect ||
        model.name.toLowerCase().includes(q) ||
        String(model.label || '').toLowerCase().includes(q) ||
        modelArtifacts.length > 0;
      if (!modelMatches) continue;

      const modelActive = route.params?.app === app.name && route.params?.model === model.name && !route.params?.name;
      const modelNode = el('div', { className: 'tree-model-node', 'data-testid': `tree-model-${app.name}-${model.name}` });

      const kindsWrap = el('div', { className: 'tree-children' });
      modelNode.appendChild(
        el('div', { className: modelActive ? 'tree-row tree-model-row is-active' : 'tree-row tree-model-row' }, [
          treeToggle({
            groups, id: `model:${model.name}`, fallback: !large, searching, list: kindsWrap, controls,
            className: 'tree-toggle',
            'data-testid': `tree-toggle-model-${app.name}-${model.name}`,
            'aria-label': t('ui.designer.treeToggle', { name: model.label || model.name }),
          }),
          el('a', {
            href: `/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(model.name)}`,
            className: 'tree-link',
            'data-nav': 'true',
            'data-testid': `tree-model-link-${app.name}-${model.name}`,
            onClick: onPickMobileItem,
          }, [
            el('span', { className: 'tree-label', text: model.label || model.name }),
            el('span', { className: `${layerBadgeClass(model.layer)} tree-layer-badge`, text: model.layer }),
          ]),
          count(modelArtifacts.length),
          appEditable
            ? el('div', { className: 'tree-row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-xs',
                  'data-testid': `tree-add-item-${app.name}-${model.name}`,
                  'aria-label': `${t('ui.designer.addItemBtn')}: ${model.label || model.name}`,
                  title: t('ui.designer.addItemBtn'),
                  text: '+',
                  onClick: () => openAddArtifactModal({ appObj: app, modelObj: model, canExec, isOwner }),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-xs',
                  'aria-label': `${t('ui.designer.editModel')}: ${model.label || model.name}`,
                  title: t('ui.designer.editModel'),
                  text: '✎',
                  onClick: () =>
                    openModelModal({
                      store,
                      appName: app.name,
                      existing: model,
                      state,
                      notify,
                      reloadMetadata,
                      onSaved: onRefresh,
                    }),
                }),
              ])
            : null,
        ]),
      );

      // Kinds -> Artifacts under Model (plain kind headings, human label first, no raw `db` pill!)
      const byKind = new Map();
      for (const art of modelArtifacts) {
        if (!byKind.has(art.kind)) byKind.set(art.kind, []);
        byKind.get(art.kind).push(art);
      }

      for (const kind of ARTIFACT_KINDS) {
        const list = byKind.get(kind);
        if (!list || list.length === 0) continue;
        const items = el('div', { className: 'tree-kind-items' });
        const kindGroup = el('div', { className: 'tree-kind-group' }, [
          treeToggle({
            groups, id: `kind:${model.name}:${kind}`, fallback: !large, searching, list: items, controls,
            className: 'tree-kind-heading',
            'data-testid': `tree-toggle-kind-${app.name}-${model.name}-${kind}`,
          }, el('span', { text: `${kindLabel(kind, t)} (${list.length})` })),
          items,
        ]);
        for (const item of list) {
          const isCur = route.params?.kind === item.kind && route.params?.name === item.name;
          const displayLabel = item.artifact?.label || item.name;
          const restricted =
            (isExecutableKind(item.kind) && !canExec) ||
            (isSecurityKind(item.kind) && !isOwner);
          items.appendChild(
            el('a', {
              href: `/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(model.name)}/${encodeURIComponent(item.kind)}/${encodeURIComponent(item.name)}`,
              className: isCur ? 'tree-artifact-link is-active' : 'tree-artifact-link',
              'data-nav': 'true',
              'data-testid': `tree-artifact-${item.kind}-${item.name}`,
              onClick: onPickMobileItem,
            }, [
              el('span', { className: 'tree-art-stack' }, [
                el('span', { className: 'tree-art-label', text: displayLabel }),
                displayLabel !== item.name
                  ? el('span', { className: 'tree-slug mono', text: item.name })
                  : null,
              ]),
              restricted ? el('span', { className: 'origin-pill', text: t('ui.designer.readOnlyTag') }) : null,
            ]),
          );
        }
        kindsWrap.appendChild(kindGroup);
      }
      modelNode.appendChild(kindsWrap);
      modelsWrap.appendChild(modelNode);
    }

    appNode.appendChild(modelsWrap);
    listWrap.appendChild(appNode);
  }

  if (!matchedAny) {
    listWrap.appendChild(el('p', { className: 'muted-text tree-empty', text: t(apps.length ? 'ui.designer.treeNoMatch' : 'ui.designer.notFound') }));
  }

  const all = (testId, key, open) => {
    const button = el('button', {
      type: 'button',
      className: 'nav-mini-btn',
      'data-testid': testId,
      text: t(key),
      onClick: () => { for (const set of controls) set(open); },
    });
    button.disabled = searching;
    return button;
  };
  pane.appendChild(el('div', { className: 'tree-tools' }, [
    all('tree-expand-all', 'ui.nav.expandAll', true),
    all('tree-collapse-all', 'ui.nav.collapseAll', false),
  ]));
  pane.appendChild(listWrap);
  restoreTreeScroll(listWrap, searching ? treeScroll.searchTop : treeScroll.top, navigated);
  return pane;
}

function renderArtifactEditorView({
  store,
  route,
  state,
  router,
  notify,
  reloadMetadata,
  isReadOnlyEnv,
  env,
  onTreeRefresh,
}) {
  const isNew = route.name === 'designer-new';
  const kind = route.params.kind;
  const appName = route.params.app;
  const modelName = route.params.model === '_' ? '' : route.params.model;
  const artifactName = route.params.name || '';
  const appObj = store.apps.find((a) => a.name === appName) || null;
  const modelObj = appObj?.models?.find((m) => m.name === modelName) || null;
  const layer = modelObj?.layer || 'DEV';
  const isExt = isExtensionKind(kind);
  const isExec = isExecutableKind(kind);
  const isSec = isSecurityKind(kind);
  const isOwner = Boolean(state.user?.isMasterAdmin);
  const execBlocked = isExec && !store.canChangeExecutables();
  const secBlocked = isSec && !isOwner;
  const isSystemTarget = appName === 'system' || artifactName.startsWith('FW_');
  const appAllowed = canEditApp(state, appName);
  const readOnly = isReadOnlyEnv || execBlocked || secBlocked || isSystemTarget || !appAllowed;

  // P12 #15: do not mount an editor for a forbidden app deep link.
  if (!appAllowed && !isReadOnlyEnv && appName) {
    const denied = el('section', { className: 'card', 'data-testid': 'designer-forbidden-app' }, [
      renderBanner({ type: 'error', text: t('ui.designer.appReadOnly') }),
      el('div', { className: 'row-actions' }, [
        el('a', {
          href: '/designer',
          className: 'btn btn-sm',
          'data-nav': 'true',
          text: t('ui.designer.backToList'),
        }),
      ]),
    ]);
    return { element: denied, cleanup: () => {} };
  }

  const existingEntry = isNew ? null : store.getArtifact(kind, artifactName, appName, modelName);
  const scopeKey = {
    app: appName || '_designer',
    model: modelName || '_root',
    object: `designer:${kind}:${isNew ? '_new' : artifactName}`,
  };

  let draft = existingEntry
    ? JSON.parse(JSON.stringify(existingEntry.artifact))
    : blankArtifact(kind, {
        app: appName,
        model: modelName,
        layer,
        target: route.query?.get('target') || '',
      });
  let baseRevision = store.revision;
  let activeTab = 'design'; // 'design' | 'advanced'
  let advancedSubTab = 'schema'; // 'schema' | 'json'
  let chain = null;
  let chainError = null;
  let jsonText = JSON.stringify(draft, null, 2);
  let jsonError = '';
  let dirty = false;
  let manualTechName = !isNew;
  let reviewInFlight = false;

  const root = el('div', { className: 'form-stack', 'data-testid': 'designer-artifact-editor' });
  const tabBodyHost = el('div', { className: 'editor-tab-body' });
  const metaHeaderHost = el('div');

  const markDirty = () => {
    dirty = true;
    jsonText = JSON.stringify(draft, null, 2);
    state.scoped.setDirty(scopeKey, true, `${kindLabel(kind, t)}: ${draft.label || draft.name || t('ui.designer.newItemPrefix')}`);
  };

  const clearDirty = () => {
    dirty = false;
    state.scoped.clearDirtyFor(scopeKey);
  };

  async function fetchChainIfExtension() {
    chain = null;
    chainError = null;
    if (!isExt) return;
    const targetField = EXT_TARGET_FIELD[kind];
    const targetName = draft[targetField];
    if (!targetName) return;
    try {
      chain = await store.customization(BASE_KIND_FOR_EXT[kind], targetName, appName, modelName);
    } catch (err) {
      chain = null;
      chainError = err;
    }
  }

  function renderPurposeBuiltEditor() {
    const extReadOnly = readOnly || Boolean(isExt && chainError);
    const common = { draft, store, chain, isExtension: isExt, kind, readOnly: extReadOnly, onChange: markDirty };
    const wrapWithChainError = (node) => {
      if (!isExt || !chainError) return node;
      return el('div', { className: 'form-stack', 'data-testid': 'chain-error-wrap' }, [
        renderBanner({
          type: 'error',
          text: chainError instanceof ApiError ? chainError.message : String(chainError),
          actions: [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'chain-retry-btn',
              text: t('ui.common.retry'),
              onClick: async () => {
                await fetchChainIfExtension();
                renderFull();
              },
            }),
          ],
        }),
        node,
      ]);
    };
    const build = () => {
    switch (kind) {
      case 'app':
        return renderAppEditor(common);
      case 'table':
      case 'tableExtension':
        return renderTableEditor(common);
      case 'enum':
      case 'enumExtension':
        return renderEnumEditor(common);
      case 'form':
      case 'formExtension':
        return renderFormEditor(common);
      case 'menu':
      case 'menuExtension':
        return renderMenuEditor(common);
      case 'privilege':
      case 'privilegeExtension':
        return renderPrivilegeEditor(common);
      case 'duty':
      case 'dutyExtension':
        return renderDutyEditor(common);
      case 'role':
      case 'roleExtension':
        return renderRoleEditor(common);
      case 'view':
      case 'viewExtension':
        return renderViewEditor(common);
      case 'chart':
      case 'chartExtension':
        return renderChartEditor(common);
      case 'dataEntity':
      case 'dataEntityExtension':
        return renderDataEntityEditor(common);
      case 'script':
      case 'scriptExtension':
      case 'function':
      case 'functionExtension':
        return renderCodeEditor(common);
      case 'translation':
        return renderTranslationEditor(common);
      case 'report':
        return renderReportEditor(common);
      default:
        return renderSchemaEditor({ schema: store.getSchemaForKind(kind), draft, readOnly: extReadOnly, onChange: markDirty });
    }
    };
    return wrapWithChainError(build());
  }

  function renderTabBody() {
    clearNode(tabBodyHost);
    if (activeTab === 'design') {
      tabBodyHost.appendChild(renderPurposeBuiltEditor());
      const accessCard = renderAccessSummaryCard({ kind, draft, store, appName });
      if (accessCard) tabBodyHost.appendChild(accessCard);
      return;
    }

    // Single "Advanced" tab containing both "All properties" (schema) and "Raw JSON" (C3)
    const subSwitcher = el('div', { className: 'row-actions advanced-subtabs' }, [
      el('button', {
        type: 'button',
        className: advancedSubTab === 'schema' ? 'btn btn-sm is-current' : 'btn btn-sm',
        'data-testid': 'editor-tab-schema',
        text: t('ui.designer.subTabSchema'),
        onClick: () => {
          if (advancedSubTab === 'json' && jsonError) return;
          advancedSubTab = 'schema';
          renderTabBody();
        },
      }),
      el('button', {
        type: 'button',
        className: advancedSubTab === 'json' ? 'btn btn-sm is-current' : 'btn btn-sm',
        'data-testid': 'editor-tab-json',
        text: t('ui.designer.subTabJson'),
        onClick: () => {
          advancedSubTab = 'json';
          jsonText = JSON.stringify(draft, null, 2);
          renderTabBody();
        },
      }),
    ]);

    tabBodyHost.appendChild(subSwitcher);

    if (advancedSubTab === 'schema') {
      tabBodyHost.appendChild(
        renderSchemaEditor({
          schema: store.getSchemaForKind(kind),
          draft,
          readOnly,
          onChange: markDirty,
        }),
      );
      return;
    }

    const errHost = el('div');
    if (jsonError) errHost.appendChild(renderBanner({ type: 'error', text: jsonError }));
    const area = el('textarea', {
      className: 'textarea mono json-textarea',
      rows: '18',
      disabled: readOnly,
      'aria-label': t('ui.designer.subTabJson'),
      'data-testid': 'editor-json-textarea',
      onInput: () => {
        jsonText = area.value;
        try {
          const parsed = JSON.parse(jsonText);
          if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
            draft = parsed;
            jsonError = '';
            clearNode(errHost);
            dirty = true;
            state.scoped.setDirty(scopeKey, true, `${kindLabel(kind, t)}: ${draft.label || draft.name || t('ui.designer.newItemPrefix')}`);
          }
        } catch (e) {
          jsonError = t('ui.designer.invalidJson', { error: e.message });
          clearNode(errHost);
          errHost.appendChild(renderBanner({ type: 'error', text: jsonError }));
        }
      },
    });
    area.value = jsonText;
    tabBodyHost.appendChild(el('div', { className: 'form-stack' }, [errHost, area]));
  }

  async function handleValidateAndSave() {
    if (readOnly || reviewInFlight) return;
    if (activeTab === 'advanced' && advancedSubTab === 'json' && jsonError) {
      notify('error', jsonError);
      return;
    }
    reviewInFlight = true;
    const saveBtnEl = root.querySelector('[data-testid="btn-validate-save"]');
    if (saveBtnEl) saveBtnEl.disabled = true;

    const prepared = prepareArtifactForSave(draft, { app: appName, model: modelName, layer, isNew });
    if (isNew && prepared.name && prepared.name !== draft.name) {
      draft.name = prepared.name;
    }

    try {
      await openChangeReviewModal({
        store,
        baseRevision,
        description: `${isNew ? t('ui.designer.review.opCreate') : t('ui.designer.review.opUpdate')} ${kindLabel(kind, t)} ${prepared.label || prepared.name}`,
        operations: [{ op: 'upsert', kind: prepared.kind, name: prepared.name, artifact: prepared }],
        onApplied: async () => {
          clearDirty();
          baseRevision = store.revision;
          notify('success', t('ui.designer.savedOk'));
          await reloadMetadata();
          await onTreeRefresh();
          if (prepared.kind === 'app') {
            await router.navigate(
              `/designer/app/${encodeURIComponent(prepared.name)}/model/_/app/${encodeURIComponent(prepared.name)}`,
            );
          } else {
            await router.navigate(
              `/designer/app/${encodeURIComponent(prepared.app)}/model/${encodeURIComponent(prepared.model)}/${encodeURIComponent(prepared.kind)}/${encodeURIComponent(prepared.name)}`,
            );
          }
        },
        onReloadServer: async () => {
          clearDirty();
          baseRevision = store.revision;
          const latest = store.getArtifact(kind, artifactName, appName, modelName);
          if (latest) {
            draft = JSON.parse(JSON.stringify(latest.artifact));
            jsonText = JSON.stringify(draft, null, 2);
            await fetchChainIfExtension();
            renderFull();
          }
        },
        onClosed: () => {
          reviewInFlight = false;
          const btn = root.querySelector('[data-testid="btn-validate-save"]');
          if (btn) btn.disabled = false;
        },
      });
    } catch {
      reviewInFlight = false;
      if (saveBtnEl) saveBtnEl.disabled = false;
    }
  }

  async function handleDelete() {
    if (readOnly || isNew || reviewInFlight) return;
    reviewInFlight = true;
    const delBtnEl = root.querySelector('[data-testid="btn-delete-artifact"]');
    if (delBtnEl) delBtnEl.disabled = true;

    try {
      await openChangeReviewModal({
        store,
        baseRevision,
        description: `${t('ui.designer.review.opDelete')} ${kindLabel(kind, t)} ${draft.label || artifactName}`,
        operations: [{ op: 'delete', kind, name: artifactName }],
        onApplied: async () => {
          clearDirty();
          baseRevision = store.revision;
          notify('success', t('ui.designer.deletedOk'));
          await reloadMetadata();
          await onTreeRefresh();
          if (kind === 'app') {
            await router.navigate('/designer');
          } else {
            await router.navigate(`/designer/app/${encodeURIComponent(appName)}/model/${encodeURIComponent(modelName)}`);
          }
        },
        onClosed: () => {
          reviewInFlight = false;
          const btn = root.querySelector('[data-testid="btn-delete-artifact"]');
          if (btn) btn.disabled = false;
        },
      });
    } catch {
      reviewInFlight = false;
      if (delBtnEl) delBtnEl.disabled = false;
    }
  }

  function renderIdentityStrip() {
    clearNode(metaHeaderHost);
    const prefix = namePrefix(appName);

    const nameIn = el('input', {
      id: 'artifact-name-input',
      type: 'text',
      className: 'input mono',
      disabled: readOnly || !isNew,
      value: draft.name || '',
      'data-testid': 'artifact-name-input',
      onInput: () => {
        manualTechName = true;
        draft.name = kind === 'app'
          ? nameIn.value.toLowerCase().replace(/[^a-z0-9-]/g, '')
          : nameIn.value.trim();
        markDirty();
      },
      onBlur: () => {
        if (isNew && !isExt && kind !== 'app' && draft.name) {
          draft.name = ensureAppPrefix(appName, draft.name);
          nameIn.value = draft.name;
        }
      },
    });

    // Label FIRST — automatically suggests valid prefixed technical name (C9)
    const labelIn = el('input', {
      id: 'artifact-label-input',
      type: 'text',
      className: 'input',
      disabled: readOnly,
      placeholder: t('ui.designer.displayNamePlaceholder'),
      value: draft.label || '',
      'data-testid': 'artifact-label-input',
      onInput: () => {
        draft.label = labelIn.value;
        if (isNew && !isExt && !manualTechName) {
          const suggested = suggestTechnicalNameFromLabel(kind, labelIn.value, appName, modelName);
          if (suggested) {
            draft.name = suggested;
            nameIn.value = suggested;
          }
        }
        markDirty();
      },
    });

    let targetFieldNode = null;
    let legacyWarnNode = null;

    if (isExt) {
      const targetKey = EXT_TARGET_FIELD[kind];
      const baseKind = BASE_KIND_FOR_EXT[kind];
      const catKey = CATALOG_KEY_FOR_KIND[baseKind];
      const pool = (store.catalog[catKey] || []).filter((item) => {
        if (!isNew && item.name === draft[targetKey]) return true;
        return canExtendLayer(layer, item.layer || 'SYS');
      });

      const tgtSel = el('select', {
        id: 'extension-target-select',
        className: 'select',
        disabled: readOnly || !isNew,
        'data-testid': 'extension-target-select',
        onChange: async () => {
          draft[targetKey] = tgtSel.value;
          if (isNew && tgtSel.value) {
            draft.name = canonicalExtensionName(appName, modelName, tgtSel.value);
            nameIn.value = draft.name;
          }
          markDirty();
          await fetchChainIfExtension();
          renderIdentityStrip();
          renderTabBody();
        },
      }, [
        el('option', { value: '', text: t('ui.designer.selectTarget', { kind: kindLabel(baseKind, t) }) }),
        ...pool.map((item) =>
          el('option', {
            value: item.name,
            text: item.label ? `${item.label} (${item.name} · ${item.layer || 'SYS'})` : `${item.name} (${item.layer || 'SYS'})`,
            selected: item.name === draft[targetKey],
          }),
        ),
      ]);

      targetFieldNode = el('div', { className: 'field' }, [
        el('label', { for: 'extension-target-select', text: `${t('ui.designer.extensionTarget')} (${kindLabel(baseKind, t)}) *` }),
        tgtSel,
        pool.length === 0
          ? el('p', { className: 'field-hint', text: t('ui.designer.noExtendableTargets', { layer }) })
          : draft[targetKey]
            ? el('p', {
                className: 'field-hint mono',
                text: t('ui.designer.canonicalNameHint', { name: canonicalExtensionName(appName, modelName, draft[targetKey]) }),
              })
            : null,
      ]);

      if (!isNew && draft[targetKey]) {
        const expected = canonicalExtensionName(appName, modelName, draft[targetKey]);
        if (expected && draft.name !== expected) {
          legacyWarnNode = renderBanner({
            type: 'warning',
            text: t('ui.designer.legacyNameWarn', { name: expected }),
          });
        }
      }
    }

    metaHeaderHost.appendChild(
      el('div', { className: 'form-stack' }, [
        legacyWarnNode,
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'artifact-label-input', text: t('ui.designer.displayName') }),
            labelIn,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'artifact-name-input', text: `${t('ui.designer.technicalName')} *` }),
            nameIn,
            kind !== 'app' && isNew && !isExt
              ? el('p', { className: 'field-hint', text: t('ui.designer.technicalNameHint', { prefix }) })
              : null,
          ]),
          targetFieldNode,
        ]),
      ]),
    );
  }

  function renderFull() {
    clearNode(root);

    // P12 #15: Non-owner without Customize access to this app gets forbidden
    if (!appAllowed) {
      root.appendChild(renderBanner({ type: 'error', text: t('ui.designer.forbiddenApp') }));
      return;
    }

    if (!isNew && !existingEntry) {
      root.appendChild(renderBanner({ type: 'error', text: t('ui.designer.notFound') }));
      return;
    }

    if (isReadOnlyEnv) {
      root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.readOnlyBanner', { env }) }));
    } else if (execBlocked) {
      root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.execReadOnly') }));
    } else if (secBlocked) {
      root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.securityReadOnly') }));
    }

    const actions = [];
    if (!readOnly) {
      actions.push(
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
          disabled: reviewInFlight,
          'data-testid': 'btn-validate-save',
          text: t('ui.designer.validateAndSave'),
          onClick: () => void handleValidateAndSave(),
        }),
      );
      if (!isNew) {
        actions.push(
          el('button', {
            type: 'button',
            className: 'btn btn-danger btn-sm',
            disabled: reviewInFlight,
            'data-testid': 'btn-delete-artifact',
            text: t('ui.designer.deleteArtifact'),
            onClick: () => void handleDelete(),
          }),
        );
      }
      if (dirty) {
        actions.push(
          el('button', {
            type: 'button',
            className: 'btn btn-sm',
            text: t('ui.designer.discardDraft'),
            onClick: () => {
              clearDirty();
              draft = existingEntry
                ? JSON.parse(JSON.stringify(existingEntry.artifact))
                : blankArtifact(kind, { app: appName, model: modelName, layer });
              jsonText = JSON.stringify(draft, null, 2);
              jsonError = '';
              renderFull();
            },
          }),
        );
      }
    }

    const primaryTitle = isNew
      ? `${t('ui.designer.newItemPrefix')} ${kindLabel(kind, t)}`
      : (draft.label || draft.name);

    // C2: Technical metadata (revision, origin, layer, technical name) tucked into a Details disclosure
    const techDetails = el('details', { className: 'tech-details', 'data-testid': 'editor-tech-details' }, [
      el('summary', { className: 'details-summary', text: t('ui.designer.detailsDisclosure') }),
      el('dl', { className: 'kv-list tech-details-kv' }, [
        el('dt', { text: t('ui.designer.technicalName') }),
        el('dd', { className: 'mono', text: draft.name || '—' }),
        el('dt', { text: t('ui.designer.review.colKind') }),
        el('dd', { text: `${kindLabel(kind, t)} (${kind})` }),
        kind !== 'app' ? el('dt', { text: t('ui.designer.appPlacement') }) : null,
        kind !== 'app' ? el('dd', { className: 'mono', text: `${appName} / ${modelName}` }) : null,
        kind !== 'app' ? el('dt', { text: t('ui.designer.layer') }) : null,
        kind !== 'app' ? el('dd', null, el('span', { className: layerBadgeClass(layer), text: layer })) : null,
        el('dt', { text: t('ui.designer.origin') }),
        el('dd', { text: isSystemTarget ? t('ui.designer.originSystem') : t('ui.designer.originDb') }),
        store.revision ? el('dt', { text: t('ui.designer.revision') }) : null,
        store.revision ? el('dd', { className: 'mono', 'data-testid': 'designer-revision', text: store.revision.slice(0, 12) }) : null,
      ]),
    ]);

    root.appendChild(
      el('div', { className: 'editor-header-bar' }, [
        el('div', { className: 'editor-title-group' }, [
          el('div', { className: 'editor-title-line' }, [
            el('h2', {
              className: 'editor-title',
              'data-testid': 'editor-heading',
              text: primaryTitle,
            }),
            el('span', { className: 'badge badge-neutral', text: kindLabel(kind, t) }),
          ]),
          !isNew && draft.label && draft.label !== draft.name
            ? el('span', { className: 'tech-sub mono', text: draft.name })
            : null,
        ]),
      ]),
    );
    if (actions.length > 0) {
      const isDelete = (node) => node.getAttribute('data-testid') === 'btn-delete-artifact';
      root.appendChild(
        el('div', { className: 'action-bar', 'data-testid': 'editor-action-bar' }, [
          el('div', { className: 'action-bar-primary' }, actions.filter((node) => !isDelete(node))),
          el('div', { className: 'action-bar-secondary' }, actions.filter(isDelete)),
        ]),
      );
    }

    renderIdentityStrip();

    // C3 + P12 #18: Clean 2-tab bar (Design | Advanced) with keyboard arrow-key roving
    const tabSpecs = [
      ['design', 'ui.designer.tabDesign'],
      ['advanced', 'ui.designer.tabAdvanced'],
    ];
    const tabButtons = [];
    const tabsBar = el('div', { className: 'settings-tabs designer-editor-tabs', role: 'tablist' }, tabSpecs.map(([tabId, labelKey], idx) => {
      const btn = el('button', {
        type: 'button',
        role: 'tab',
        className: activeTab === tabId ? 'settings-tab active' : 'settings-tab',
        'aria-selected': String(activeTab === tabId),
        tabindex: activeTab === tabId ? '0' : '-1',
        'data-testid': `editor-tab-${tabId}`,
        text: t(labelKey),
        onClick: () => {
          if (activeTab === 'advanced' && advancedSubTab === 'json' && jsonError) return;
          activeTab = tabId;
          if (tabId === 'advanced' && advancedSubTab === 'json') jsonText = JSON.stringify(draft, null, 2);
          renderFull();
        },
        onKeydown: (event) => {
          let nextIdx = -1;
          if (event.key === 'ArrowRight') nextIdx = (idx + 1) % tabSpecs.length;
          else if (event.key === 'ArrowLeft') nextIdx = (idx - 1 + tabSpecs.length) % tabSpecs.length;
          else if (event.key === 'Home') nextIdx = 0;
          else if (event.key === 'End') nextIdx = tabSpecs.length - 1;
          if (nextIdx >= 0) {
            event.preventDefault();
            activeTab = tabSpecs[nextIdx][0];
            renderFull();
            const nextEl = root.querySelector(`[data-testid="editor-tab-${activeTab}"]`);
            nextEl?.focus();
          }
        },
      });
      tabButtons.push(btn);
      return btn;
    }));

    renderTabBody();

    root.appendChild(
      el('section', { className: 'card form-stack' }, [
        metaHeaderHost,
        tabsBar,
        tabBodyHost,
        techDetails,
      ]),
    );
  }

  if (isExt) {
    renderFull();
    void fetchChainIfExtension().then(() => renderFull());
  } else {
    renderFull();
  }
  return {
    element: root,
    cleanup: () => { clearDirty(); },
  };
}

function renderOverviewView({ store, state, route, router, isReadOnlyEnv, env, notify, reloadMetadata, onRefresh }) {
  const root = el('div', { className: 'form-stack', 'data-testid': 'designer-overview' });
  const appName = route.params?.app || '';
  const modelName = route.params?.model || '';
  const appObj = appName ? store.apps.find((a) => a.name === appName) : null;
  const modelObj = appObj && modelName ? (appObj.models || []).find((m) => m.name === modelName) : null;
  const canExec = store.canChangeExecutables();
  const isOwner = Boolean(state.user?.isMasterAdmin);

  // C5: Start page (no app selected) — distinct copy & ONE main action per environment!
  if (!appObj) {
    const startSubtitle = env === 'PROD'
      ? t('ui.designer.subtitleProd')
      : env === 'UAT'
        ? t('ui.designer.subtitleUat')
        : t('ui.designer.subtitleDev');

    const primaryAction = isReadOnlyEnv
      ? el('a', {
          href: '/designer/packages',
          className: 'btn btn-primary',
          'data-nav': 'true',
          'data-testid': 'btn-readonly-import-pkg',
          text: t('ui.home.importPackage'),
        })
      : isOwner
        ? el('a', {
            href: '/designer/wizard',
            className: 'btn btn-primary',
            'data-nav': 'true',
            'data-testid': 'overview-launch-wizard',
            text: t('ui.designer.wizardBtn'),
          })
        : el('a', {
            href: '/designer/ai-proposals',
            className: 'btn btn-primary',
            'data-nav': 'true',
            'data-testid': 'overview-ai-proposals',
            text: t('ui.designer.aiProposalsBtn'),
          });

    root.appendChild(
      el('section', { className: 'card form-stack', 'data-testid': 'designer-start-card' }, [
        el('h1', { className: 'page-title', text: t('ui.designer.title') }),
        el('p', { className: 'card-desc', text: startSubtitle }),
        el('div', { className: 'row-actions' }, [primaryAction]),
      ]),
    );
    return root;
  }

  // P12 #15: Non-owner without Customize access to this app
  if (!canEditApp(state, appObj.name)) {
    root.appendChild(renderBanner({ type: 'error', text: t('ui.designer.forbiddenApp') }));
    return root;
  }

  if (isReadOnlyEnv) {
    root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.readOnlyBanner', { env }) }));
  }

  // App selected (no model yet)
  if (!modelObj) {
    const models = appObj.models || [];
    const firstModel = models[0] || null;
    const appEditable = !isReadOnlyEnv && appObj.name !== 'system';

    root.appendChild(
      el('section', { className: 'card form-stack' }, [
        el('div', { className: 'page-header' }, [
          el('div', null, [
            el('h2', { className: 'card-title', text: appObj.label || appObj.name }),
            el('p', { className: 'card-desc', text: t('ui.designer.modelsCount', { count: models.length }) }),
          ]),
          appEditable
            ? el('div', { className: 'row-actions' }, [
                firstModel
                  ? el('button', {
                      type: 'button',
                      className: 'btn btn-primary btn-sm',
                      'data-testid': 'btn-add-artifact',
                      text: t('ui.designer.addItemBtn'),
                      onClick: () => openAddArtifactModal({ appObj, modelObj: firstModel, canExec, isOwner }),
                    })
                  : null,
                el('a', {
                  href: `/designer/app/${encodeURIComponent(appObj.name)}/model/_/app/${encodeURIComponent(appObj.name)}`,
                  className: 'btn btn-sm',
                  'data-nav': 'true',
                  text: t('ui.designer.editApp'),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  'data-testid': 'overview-add-model',
                  text: `+ ${t('ui.designer.newModel')}`,
                  onClick: () =>
                    openModelModal({
                      store,
                      appName: appObj.name,
                      state,
                      notify,
                      reloadMetadata,
                      onSaved: async (mName) => {
                        await onRefresh();
                        await router.navigate(`/designer/app/${encodeURIComponent(appObj.name)}/model/${encodeURIComponent(mName)}`);
                      },
                    }),
                }),
              ])
            : null,
        ]),
        el('div', { className: 'model-cards-grid' }, models.map((m) =>
          el('a', {
            href: `/designer/app/${encodeURIComponent(appObj.name)}/model/${encodeURIComponent(m.name)}`,
            className: 'model-summary-card',
            'data-nav': 'true',
          }, [
            el('strong', { text: m.label || m.name }),
            el('span', { className: layerBadgeClass(m.layer), text: m.layer }),
          ]),
        )),
      ]),
    );
    return root;
  }

  // Model selected: C6 obvious "+ Add" button + 6 plain categories
  const modelEditable = !isReadOnlyEnv && appObj.name !== 'system';

  root.appendChild(
    el('section', { className: 'card form-stack', 'data-testid': 'designer-model-overview' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: `${appObj.label || appObj.name} — ${modelObj.label || modelObj.name}` }),
          el('div', { className: 'tag-list' }, [
            el('span', { className: layerBadgeClass(modelObj.layer), text: modelObj.layer }),
          ]),
        ]),
        modelEditable
          ? el('div', { className: 'row-actions' }, [
              el('button', {
                type: 'button',
                className: 'btn btn-primary btn-sm',
                'data-testid': 'btn-add-artifact',
                text: t('ui.designer.addItemBtn'),
                onClick: () => openAddArtifactModal({ appObj, modelObj, canExec, isOwner }),
              }),
              el('button', {
                type: 'button',
                className: 'btn btn-sm',
                text: t('ui.designer.editModel'),
                onClick: () => openModelModal({ store, appName: appObj.name, existing: modelObj, state, notify, reloadMetadata, onSaved: onRefresh }),
              }),
            ])
          : null,
      ]),
      modelEditable
        ? el('div', { className: 'form-stack' }, [
            el('strong', { text: t('ui.designer.newArtifact') }),
            renderGroupedAddPalette({
              appName: appObj.name,
              modelName: modelObj.name,
              canExec,
              isOwner,
            }),
          ])
        : null,
    ]),
  );

  return root;
}

function mountDesignerArea(container, context) {
  const { route, state, router, notify, announce, reloadMetadata } = context;
  // Finding 5: clear cached Designer store on session teardown, identity change,
  // and before mounting so a revoked grant never leaves stale design data visible.
  clearDesignerStore();
  const store = storeForAccount(state.scoped.activeAccount());
  const unsubClear = typeof state.scoped?.onClear === 'function'
    ? state.scoped.onClear(clearDesignerStore)
    : () => {};
  const env = String(state.context?.env || 'DEV').toUpperCase();
  const isReadOnlyEnv = env !== 'DEV';
  const isOwner = Boolean(state.user?.isMasterAdmin);
  let cancelled = false;
  let searchQuery = '';
  let childCleanup = null;
  let chatPanel = null;
  let chatBtnEl = null;

  const wrapper = el('div', { className: 'designer-workspace', 'data-testid': 'view-designer' });
  container.appendChild(wrapper);

  function resolveChatApp() {
    const paramApp = route.params?.app || '';
    if (paramApp) {
      const obj = (store.apps || []).find((a) => a.name === paramApp);
      return { name: paramApp, label: obj?.label || paramApp };
    }
    const first = (store.apps || []).find((a) => a && a.name && a.name !== 'system');
    if (first) return { name: first.name, label: first.label || first.name };
    return { name: '', label: '' };
  }

  function destroyChatPanel() {
    if (chatPanel) {
      try { chatPanel.destroy(); } catch { /* ignore */ }
      chatPanel = null;
    }
  }

  function syncChatPanel(layoutEl) {
    if (!layoutEl) return;
    if (chatBtnEl) {
      chatBtnEl.setAttribute('aria-expanded', String(chatPanelOpen));
      chatBtnEl.className = chatPanelOpen ? 'btn btn-sm is-current' : 'btn btn-sm';
    }
    if (!chatPanelOpen || isReadOnlyEnv) {
      if (chatPanel) {
        chatPanel.pause();
        if (chatPanel.element.parentNode) {
          chatPanel.element.parentNode.removeChild(chatPanel.element);
        }
      }
      layoutEl.classList.remove('has-ai-chat');
      return;
    }
    const appInfo = resolveChatApp();
    if (!chatPanel) {
      chatPanel = createAiChatPanel({
        state,
        store,
        appName: appInfo.name,
        appLabel: appInfo.label,
        notify,
        announce,
        reloadMetadata: (opts) => reloadMetadata(opts ?? { render: false }),
        onProposalApproved: async (_proposal, { onNotice } = {}) => {
          const hadDirtyBefore = Boolean(state.scoped?.hasDirty?.());
          if (typeof store?.reload === 'function') {
            try { await store.reload(); } catch { /* ignore */ }
          }
          if (typeof reloadMetadata === 'function') {
            try { await reloadMetadata({ render: false }); } catch { /* ignore */ }
          }
          const hasDirtyNow = Boolean(state.scoped?.hasDirty?.());
          if (hadDirtyBefore || hasDirtyNow) {
            const msg = t('ui.aiChat.approvedKeepDraft');
            if (typeof onNotice === 'function') onNotice('success', msg);
            else if (typeof announce === 'function') announce(msg);
            return;
          }
          renderWorkspace();
        },
        onClose: () => {
          chatPanelOpen = false;
          const activeLayout = wrapper.querySelector('.designer-chat-layout');
          syncChatPanel(activeLayout);
          if (chatBtnEl && typeof chatBtnEl.focus === 'function') {
            chatBtnEl.focus();
          }
        },
      });
    } else {
      chatPanel.setApp(appInfo.name, appInfo.label);
      chatPanel.resume();
    }
    if (chatPanel.element.parentNode !== layoutEl) {
      layoutEl.appendChild(chatPanel.element);
    }
    layoutEl.classList.add('has-ai-chat');
  }

  // C8: Mobile view mode ('list' vs 'editor')
  const isSubView = route.name !== 'designer-root';
  let mobileView = isSubView ? 'editor' : 'list';

  function renderWorkspace() {
    if (cancelled) return;
    if (typeof childCleanup === 'function') {
      try { childCleanup(); } catch { /* ignore */ }
      childCleanup = null;
    }
    clearNode(wrapper);

    // C2 & C5: Clean toolbar with NO raw revision hash and NO repeated Packages button on start page
    const toolbarActions = [];
    if (!isReadOnlyEnv) {
      if (isSubView && isOwner) {
        toolbarActions.push(
          el('a', {
            href: '/designer/wizard',
            className: route.name === 'designer-wizard' ? 'btn btn-sm is-current' : 'btn btn-sm',
            'data-nav': 'true',
            'data-testid': 'toolbar-wizard-btn',
            text: t('ui.designer.wizardBtn'),
          }),
        );
      }
      chatBtnEl = el('button', {
        type: 'button',
        className: chatPanelOpen ? 'btn btn-sm is-current' : 'btn btn-sm',
        'aria-expanded': String(chatPanelOpen),
        'data-testid': 'toolbar-ai-chat-btn',
        text: t('ui.aiChat.toolbarBtn'),
        onClick: () => {
          chatPanelOpen = !chatPanelOpen;
          const activeLayout = wrapper.querySelector('.designer-chat-layout');
          syncChatPanel(activeLayout);
          if (chatPanelOpen && chatPanel) {
            chatPanel.focus();
          }
        },
      });
      toolbarActions.push(
        chatBtnEl,
        el('a', {
          href: '/designer/packages',
          className: route.name === 'designer-packages' ? 'btn btn-sm is-current' : 'btn btn-sm',
          'data-nav': 'true',
          'data-testid': 'toolbar-packages-btn',
          text: t('ui.designer.packagesBtn'),
        }),
        el('a', {
          href: '/designer/orphans',
          className: route.name === 'designer-orphans' ? 'btn btn-sm is-current' : 'btn btn-sm',
          'data-nav': 'true',
          'data-testid': 'toolbar-orphans-btn',
          text: store.orphanTables.length
            ? `${t('ui.designer.orphansBtn')} (${store.orphanTables.length})`
            : t('ui.designer.orphansBtn'),
        }),
        el('a', {
          href: '/designer/ai-proposals',
          className: route.name === 'designer-ai-proposals' ? 'btn btn-sm is-current' : 'btn btn-sm',
          'data-nav': 'true',
          'data-testid': 'toolbar-ai-proposals-btn',
          text: t('ui.designer.aiProposalsBtn'),
        }),
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          'data-testid': 'toolbar-reload-btn',
          text: t('ui.designer.reloadBtn'),
          onClick: async () => {
            // P12 #6: Confirm before discarding unsaved editor work on refresh!
            let shouldClearDirty = false;
            if (state.scoped.hasDirty()) {
              const ok = await confirmDialog({
                title: t('ui.dirty.title'),
                message: t('ui.designer.discardConfirm'),
                confirmLabel: t('ui.dirty.leave'),
                cancelLabel: t('ui.dirty.stay'),
                danger: true,
              });
              if (!ok) return;
              shouldClearDirty = true;
            }
            try {
              await store.reload();
              syncBreadcrumbLabels();
              // Finding 8: clear dirty guards only after reload succeeds.
              if (shouldClearDirty) state.scoped._dirtyGuards.clear();
              notify('success', t('ui.designer.reloadedOk'));
              renderWorkspace();
            } catch (err) {
              notify('error', err instanceof ApiError ? err.message : String(err));
            }
          },
        }),
      );
    } else if (route.name !== 'designer-root' && route.name !== 'designer-packages') {
      // In UAT/PROD, show Packages button in toolbar ONLY when not already on the start/packages page
      toolbarActions.push(
        el('a', {
          href: '/designer/packages',
          className: 'btn btn-primary btn-sm',
          'data-nav': 'true',
          'data-testid': 'toolbar-packages-btn',
          text: t('ui.home.importPackage'),
        }),
      );
    }

    const toolbar = el('div', { className: 'designer-toolbar', 'data-testid': 'designer-toolbar' }, [
      el('div', { className: 'designer-toolbar-left' }, [
        el('span', { className: 'page-eyebrow', text: t('ui.designer.eyebrow') }),
        ...toolbarActions.filter((node) => node.getAttribute('data-testid') !== 'toolbar-reload-btn'),
      ]),
      // What only refreshes the view sits at the far end of the bar.
      el('div', { className: 'row-actions' }, toolbarActions.filter((node) => node.getAttribute('data-testid') === 'toolbar-reload-btn')),
    ]);

    wrapper.appendChild(toolbar);

    if (!isOwner) {
      wrapper.appendChild(renderBanner({ type: 'info', text: t('ui.designer.nonOwnerNotice') }));
    }

    if (!store.loaded) {
      wrapper.appendChild(el('section', { className: 'card' }, [el('p', { className: 'muted-text', text: t('ui.common.loading') })]));
      return;
    }

    if (store.loadError) {
      wrapper.appendChild(
        renderBanner({
          type: 'error',
          text: store.loadError instanceof ApiError ? store.loadError.message : String(store.loadError),
          actions: [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: t('ui.common.retry'),
              onClick: () => void init(),
            }),
          ],
        }),
      );
      return;
    }

    const handleTreeSearch = (val) => {
      searchQuery = val;
      const existingTree = wrapper.querySelector('[data-testid="designer-tree"]');
      const nextTree = renderDesignerTree({
        store,
        state,
        route,
        searchQuery,
        onSearch: handleTreeSearch,
        readOnly: isReadOnlyEnv,
        env,
        router,
        notify,
        reloadMetadata,
        onRefresh: async () => { renderWorkspace(); },
        onPickMobileItem: () => { mobileView = 'editor'; },
      });
      if (existingTree) existingTree.replaceWith(nextTree);
      const nextInput = nextTree.querySelector('[data-testid="designer-tree-search"]');
      if (nextInput) {
        nextInput.focus();
        nextInput.setSelectionRange(val.length, val.length);
      }
    };

    const treePane = renderDesignerTree({
      store,
      state,
      route,
      searchQuery,
      onSearch: handleTreeSearch,
      readOnly: isReadOnlyEnv,
      env,
      router,
      notify,
      reloadMetadata,
      onRefresh: async () => { renderWorkspace(); },
      onPickMobileItem: () => { mobileView = 'editor'; },
    });

    const contentPane = el('div', { className: 'designer-content-pane' });

    // C8: On 360px phone, show clear "<- Back to list" bar when viewing an editor/sub-view
    if (isSubView) {
      contentPane.appendChild(
        el('div', { className: 'designer-mobile-bar' }, [
          el('button', {
            type: 'button',
            className: 'btn btn-sm',
            'data-testid': 'designer-mobile-back',
            text: t('ui.designer.backToList'),
            onClick: (ev) => {
              mobileView = 'list';
              const splitEl = ev.currentTarget.closest('.designer-split') || wrapper.querySelector('.designer-split');
              if (splitEl) {
                splitEl.classList.remove('mobile-show-content');
                splitEl.classList.add('mobile-show-tree');
                splitEl.querySelector('.tree-artifact-link.is-active')?.scrollIntoView({ block: 'center' });
              }
            },
          }),
        ]),
      );
      treePane.insertBefore(
        el('div', { className: 'designer-mobile-bar designer-mobile-tree-bar' }, [
          el('button', {
            type: 'button',
            className: 'btn btn-primary btn-sm',
            'data-testid': 'designer-mobile-return-editor',
            text: t('ui.designer.showItem'),
            onClick: (ev) => {
              mobileView = 'editor';
              const splitEl = ev.currentTarget.closest('.designer-split') || wrapper.querySelector('.designer-split');
              if (splitEl) {
                splitEl.classList.remove('mobile-show-tree');
                splitEl.classList.add('mobile-show-content');
              }
            },
          }),
        ]),
        treePane.firstChild,
      );
    }

    if (route.name === 'designer-wizard') {
      if (!isOwner) {
        context.setTitle?.(t('ui.auth.forbiddenTitle'));
        contentPane.appendChild(
          el('section', { className: 'state-panel', role: 'alert', 'data-testid': 'designer-wizard-forbidden' }, [
            el('h1', { text: t('ui.auth.forbiddenTitle') }),
            el('p', { text: t('ui.designer.wizard.masterAdminOnly') }),
            el('div', { className: 'state-panel-actions' }, [
              el('a', { href: '/designer', className: 'btn btn-primary', 'data-nav': 'true', text: t('ui.common.back') }),
            ]),
          ]),
        );
      } else {
        const wiz = renderAppWizard({ store, state, router, notify, reloadMetadata, readOnly: isReadOnlyEnv, env });
        contentPane.appendChild(wiz.element);
        childCleanup = wiz.cleanup;
      }
    } else if (route.name === 'designer-packages') {
      contentPane.appendChild(
        renderPackagesView({ store, notify, reloadMetadata, readOnly: isReadOnlyEnv, env }),
      );
    } else if (route.name === 'designer-orphans') {
      contentPane.appendChild(
        renderOrphansView({ store, notify, readOnly: isReadOnlyEnv }),
      );
    } else if (route.name === 'designer-ai-proposals') {
      contentPane.appendChild(
        renderAiProposalsView({ store, notify, reloadMetadata, readOnly: isReadOnlyEnv, env }),
      );
    } else if (route.name === 'designer-new' || route.name === 'designer-artifact') {
      const editor = renderArtifactEditorView({
        store,
        route,
        state,
        router,
        notify,
        reloadMetadata,
        isReadOnlyEnv,
        env,
        onTreeRefresh: async () => { renderWorkspace(); },
      });
      contentPane.appendChild(editor.element);
      childCleanup = editor.cleanup;
    } else {
      contentPane.appendChild(
        renderOverviewView({
          store,
          state,
          route,
          router,
          isReadOnlyEnv,
          env,
          notify,
          reloadMetadata,
          onRefresh: async () => { renderWorkspace(); },
        }),
      );
    }

    const splitClass = !isSubView
      ? 'designer-split mobile-start-view'
      : mobileView === 'editor'
        ? 'designer-split mobile-show-content'
        : 'designer-split mobile-show-tree';

    const layoutEl = el('div', { className: 'designer-chat-layout' }, [
      el('div', { className: splitClass }, [treePane, contentPane]),
    ]);
    wrapper.appendChild(layoutEl);
    syncChatPanel(layoutEl);
  }

  function syncBreadcrumbLabels() {
    if (!state.designerArtifactLabels) state.designerArtifactLabels = new Map();
    const map = state.designerArtifactLabels;
    map.clear();
    for (const entry of store.artifacts || []) {
      const a = entry?.artifact;
      if (entry?.kind && entry?.name && a?.label) {
        map.set(`${entry.kind}:${entry.name}`, a.label);
      }
    }
    if (route.area === 'designer' && route.params?.kind && route.params?.name) {
      const display = map.get(`${route.params.kind}:${route.params.name}`);
      if (display) {
        context.setTitle?.(`${kindLabel(route.params.kind, t)}: ${display}`);
        const current = document.querySelector?.('[data-testid="breadcrumbs"] .breadcrumb-current');
        if (current) {
          current.textContent = `${kindLabel(route.params.kind, t)}: ${display}`;
        }
      }
    }
  }

  async function init() {
    if (!store.loaded) {
      renderWorkspace();
      try {
        await store.load();
      } catch {
        /* loadError captured on store */
      }
    }
    syncBreadcrumbLabels();
    renderWorkspace();
  }

  void init();

  return () => {
    cancelled = true;
    unsubClear();
    destroyChatPanel();
    if (typeof childCleanup === 'function') childCleanup();
  };
}

registerArea('designer', {
  mount: mountDesignerArea,
});
