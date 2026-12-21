/**
 * Formalys 1.0.0 Application Designer (P12).
 *
 * Registers as the 'designer' area in the shell registry.
 * Provides:
 *  - Designer tree: App -> Model -> kind -> artifact with search, layer badge, and origin
 *  - Create-application wizard (full or empty app, prefix-suggested names, no sample records)
 *  - Purpose-built editors + EMU-schema.json property editor + Advanced JSON tab for all 27 kinds
 *  - One unified change flow (draft -> validate -> diff -> confirm -> apply) with stale-revision
 *    comparison, preview expiry handling, destructive/executable warnings, and orphan table purge
 *  - UAT/PROD read-only mode with explanation and Import package
 *  - Package export/import screens showing real server errors
 */

import { el, clearNode, renderBanner, openModal } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { ApiError } from '../core/api.js';
import { registerArea } from '../core/registry.js';
import {
  ARTIFACT_KINDS,
  BASE_KINDS,
  EXTENSION_KINDS,
  LAYERS,
  EXT_TARGET_FIELD,
  BASE_KIND_FOR_EXT,
  CATALOG_KEY_FOR_KIND,
  KIND_BADGE_MAP,
  isExtensionKind,
  isExecutableKind,
  namePrefix,
  canonicalExtensionName,
  canExtendLayer,
  blankArtifact,
  prepareArtifactForSave,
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

let cachedAccount = null;
let sharedStore = createDesignerStore();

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

function openModelModal({ store, appName, existing = null, notify, reloadMetadata, onSaved }) {
  const errHost = el('div');
  const setErr = (err) => {
    clearNode(errHost);
    if (!err) return;
    errHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
  };

  const nameInput = el('input', {
    id: 'model-modal-name',
    type: 'text',
    className: 'input mono',
    disabled: Boolean(existing),
    placeholder: 'custom',
    value: existing?.name || '',
    'data-testid': 'model-modal-name',
  });
  const labelInput = el('input', {
    id: 'model-modal-label',
    type: 'text',
    className: 'input',
    placeholder: 'Custom Layer',
    value: existing?.label || '',
    'data-testid': 'model-modal-label',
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
    placeholder: 'vendor-id',
    value: existing?.license?.vendor || '',
    'data-testid': 'model-modal-vendor',
  });

  let close = () => {};
  const saveBtn = el('button', {
    type: 'button',
    className: 'btn btn-primary',
    'data-testid': 'model-modal-save',
    text: t('ui.common.save'),
    onClick: async () => {
      setErr(null);
      const modelName = existing ? existing.name : nameInput.value.trim();
      if (!modelName) {
        setErr(t('ui.designer.modelName'));
        return;
      }
      saveBtn.disabled = true;
      try {
        const body = {
          label: labelInput.value.trim() || modelName,
          layer: layerSel.value,
        };
        if (body.layer === 'ISV' && vendorInput.value.trim()) {
          body.license = { vendor: vendorInput.value.trim() };
        }
        await store.saveModel(appName, modelName, body);
        close('saved');
        notify('success', t('ui.designer.savedOk'));
        await reloadMetadata();
        if (onSaved) await onSaved(modelName);
      } catch (err) {
        setErr(err);
      } finally {
        saveBtn.disabled = false;
      }
    },
  });

  close = openModal({
    title: existing ? t('ui.designer.editModel') : t('ui.designer.newModel'),
    closeLabel: t('ui.common.close'),
    body: el('div', { className: 'form-stack' }, [
      errHost,
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-name', text: t('ui.designer.modelName') }), nameInput]),
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-label', text: t('ui.designer.modelLabel') }), labelInput]),
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-layer', text: t('ui.designer.layer') }), layerSel]),
      el('div', { className: 'field' }, [el('label', { for: 'model-modal-vendor', text: t('ui.designer.vendor') }), vendorInput]),
    ]),
    footer: [
      el('button', { type: 'button', className: 'btn', text: t('ui.common.cancel'), onClick: () => close('cancel') }),
      saveBtn,
    ],
  });
}

function renderDesignerTree({ store, route, searchQuery, onSearch, readOnly, router, notify, reloadMetadata, onRefresh }) {
  const q = searchQuery.trim().toLowerCase();
  const canExec = store.canChangeExecutables();
  const pane = el('aside', { className: 'designer-tree-pane', 'data-testid': 'designer-tree' });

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
  const apps = store.apps || [];

  if (apps.length === 0) {
    listWrap.appendChild(el('p', { className: 'muted-text tree-empty', text: t('ui.designer.treeEmpty') }));
    pane.appendChild(listWrap);
    return pane;
  }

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
        String(entry.artifact?.label || '').toLowerCase().includes(q) ||
        String(entry.artifact?.model || '').toLowerCase().includes(q)
      );
    });

    if (q && !appMatchesDirect && matchingArtifacts.length === 0) continue;
    matchedAny = true;

    const appActive = route.params?.app === app.name && !route.params?.model;
    const appNode = el('div', { className: 'tree-app-node', 'data-testid': `tree-app-${app.name}` });

    appNode.appendChild(
      el('div', { className: appActive ? 'tree-row tree-app-row is-active' : 'tree-row tree-app-row' }, [
        el('a', {
          href: `/designer/app/${encodeURIComponent(app.name)}`,
          className: 'tree-link',
          'data-nav': 'true',
          'data-testid': `tree-app-link-${app.name}`,
        }, [
          el('span', { className: 'kind-chip', text: 'APP' }),
          el('span', { className: 'tree-label', text: app.label || app.name }),
          el('span', { className: 'tree-slug mono', text: app.name }),
        ]),
        !readOnly && !isSystemApp
          ? el('div', { className: 'tree-row-actions' }, [
              el('a', {
                href: `/designer/app/${encodeURIComponent(app.name)}/model/_/app/${encodeURIComponent(app.name)}`,
                className: 'btn btn-quiet btn-xs',
                'data-nav': 'true',
                'data-testid': `tree-edit-app-${app.name}`,
                title: t('ui.common.edit'),
                text: '✎',
              }),
              el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-xs',
                'data-testid': `tree-add-model-${app.name}`,
                title: t('ui.designer.newModel'),
                text: '+M',
                onClick: () =>
                  openModelModal({
                    store,
                    appName: app.name,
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
    const modelsWrap = el('div', { className: 'tree-children' });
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

      modelNode.appendChild(
        el('div', { className: modelActive ? 'tree-row tree-model-row is-active' : 'tree-row tree-model-row' }, [
          el('a', {
            href: `/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(model.name)}`,
            className: 'tree-link',
            'data-nav': 'true',
            'data-testid': `tree-model-link-${app.name}-${model.name}`,
          }, [
            el('span', { className: 'tree-label', text: model.label || model.name }),
            el('span', { className: `${layerBadgeClass(model.layer)} tree-layer-badge`, text: model.layer }),
          ]),
          !readOnly && !isSystemApp
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-xs',
                title: t('ui.designer.editModel'),
                text: '✎',
                onClick: () =>
                  openModelModal({
                    store,
                    appName: app.name,
                    existing: model,
                    notify,
                    reloadMetadata,
                    onSaved: onRefresh,
                  }),
              })
            : null,
        ]),
      );

      // Kinds -> Artifacts under Model
      const byKind = new Map();
      for (const art of modelArtifacts) {
        if (!byKind.has(art.kind)) byKind.set(art.kind, []);
        byKind.get(art.kind).push(art);
      }

      const kindsWrap = el('div', { className: 'tree-children' });
      for (const kind of ARTIFACT_KINDS) {
        const list = byKind.get(kind);
        if (!list || list.length === 0) continue;
        const kindGroup = el('div', { className: 'tree-kind-group' }, [
          el('div', { className: 'tree-kind-heading' }, [
            el('span', { className: 'kind-chip', text: KIND_BADGE_MAP[kind] || kind.slice(0, 3).toUpperCase() }),
            el('span', { text: `${kind} (${list.length})` }),
          ]),
        ]);
        for (const item of list) {
          const isCur = route.params?.kind === item.kind && route.params?.name === item.name;
          const layer = item.artifact?.layer || model.layer || 'SYS';
          const origin = isSystemApp ? 'system' : 'db';
          const execBlocked = isExecutableKind(item.kind) && !canExec;
          kindGroup.appendChild(
            el('a', {
              href: `/designer/app/${encodeURIComponent(app.name)}/model/${encodeURIComponent(model.name)}/${encodeURIComponent(item.kind)}/${encodeURIComponent(item.name)}`,
              className: isCur ? 'tree-artifact-link is-active' : 'tree-artifact-link',
              'data-nav': 'true',
              'data-testid': `tree-artifact-${item.kind}-${item.name}`,
              title: `${item.kind}: ${item.name} (${layer}, ${origin})`,
            }, [
              el('span', { className: 'tree-art-name mono', text: item.name }),
              el('span', { className: 'tree-art-meta' }, [
                el('span', { className: `${layerBadgeClass(layer)} tree-layer-badge`, text: layer }),
                el('span', { className: 'origin-pill', text: origin }),
                execBlocked ? el('span', { className: 'origin-pill', text: 'RO' }) : null,
              ]),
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
    listWrap.appendChild(el('p', { className: 'muted-text tree-empty', text: t('ui.designer.treeNoMatch') }));
  }

  pane.appendChild(listWrap);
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
  const execBlocked = isExec && !store.canChangeExecutables();
  const isSystemTarget = appName === 'system' || artifactName.startsWith('FW_');
  const readOnly = isReadOnlyEnv || execBlocked || isSystemTarget;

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
  let activeTab = 'design';
  let chain = null;
  let jsonText = JSON.stringify(draft, null, 2);
  let jsonError = '';
  let dirty = false;

  const root = el('div', { className: 'form-stack', 'data-testid': 'designer-artifact-editor' });
  const tabBodyHost = el('div', { className: 'editor-tab-body' });
  const metaHeaderHost = el('div');

  const markDirty = () => {
    dirty = true;
    jsonText = JSON.stringify(draft, null, 2);
    state.scoped.setDirty(scopeKey, true, `${kind}: ${draft.name || 'new'}`);
  };

  const clearDirty = () => {
    dirty = false;
    state.scoped.clearDirtyFor(scopeKey);
  };

  async function fetchChainIfExtension() {
    chain = null;
    if (!isExt) return;
    const targetField = EXT_TARGET_FIELD[kind];
    const targetName = draft[targetField];
    if (!targetName) return;
    try {
      chain = await store.customization(BASE_KIND_FOR_EXT[kind], targetName, appName, modelName);
    } catch {
      chain = null;
    }
  }

  function renderPurposeBuiltEditor() {
    const common = { draft, store, chain, isExtension: isExt, kind, readOnly, onChange: markDirty };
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
        return renderSchemaEditor({ schema: store.getSchemaForKind(kind), draft, readOnly, onChange: markDirty });
    }
  }

  function renderTabBody() {
    clearNode(tabBodyHost);
    if (activeTab === 'design') {
      tabBodyHost.appendChild(renderPurposeBuiltEditor());
      return;
    }
    if (activeTab === 'schema') {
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
    // Advanced JSON tab (always an extra, never the only way)
    const errHost = el('div');
    if (jsonError) errHost.appendChild(renderBanner({ type: 'error', text: jsonError }));
    const area = el('textarea', {
      className: 'textarea mono json-textarea',
      rows: '18',
      disabled: readOnly,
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
            state.scoped.setDirty(scopeKey, true, `${kind}: ${draft.name || 'new'}`);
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
    if (readOnly) return;
    if (activeTab === 'json' && jsonError) {
      notify('error', jsonError);
      return;
    }
    const prepared = prepareArtifactForSave(draft, { app: appName, model: modelName, layer });
    await openChangeReviewModal({
      store,
      baseRevision,
      description: `${isNew ? 'Create' : 'Update'} ${kind} ${prepared.name}`,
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
    });
  }

  async function handleDelete() {
    if (readOnly || isNew) return;
    await openChangeReviewModal({
      store,
      baseRevision,
      description: `Delete ${kind} ${artifactName}`,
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
    });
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
        draft.name = kind === 'app'
          ? nameIn.value.toLowerCase().replace(/[^a-z0-9-]/g, '')
          : nameIn.value.trim();
        markDirty();
      },
    });

    const labelIn = el('input', {
      id: 'artifact-label-input',
      type: 'text',
      className: 'input',
      disabled: readOnly,
      placeholder: draft.name || 'Display label',
      value: draft.label || '',
      'data-testid': 'artifact-label-input',
      onInput: () => {
        draft.label = labelIn.value;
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
        el('option', { value: '', text: `— Select ${baseKind} —` }),
        ...pool.map((item) =>
          el('option', {
            value: item.name,
            text: `${item.label || item.name} (${item.name} · ${item.layer || 'SYS'})`,
            selected: item.name === draft[targetKey],
          }),
        ),
      ]);

      targetFieldNode = el('div', { className: 'field' }, [
        el('label', { for: 'extension-target-select', text: `${t('ui.designer.extensionTarget')} (${baseKind}) *` }),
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
            el('label', { for: 'artifact-name-input', text: `${t('ui.designer.artifactName')} *` }),
            nameIn,
            kind !== 'app' && isNew && !isExt
              ? el('p', { className: 'field-hint mono', text: t('ui.designer.prefixHint', { prefix }) })
              : null,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'artifact-label-input', text: t('ui.designer.artifactLabel') }),
            labelIn,
          ]),
          targetFieldNode,
        ]),
      ]),
    );
  }

  function renderFull() {
    clearNode(root);

    if (!isNew && !existingEntry) {
      root.appendChild(
        renderBanner({ type: 'error', text: `Artifact ${kind} '${artifactName}' was not found in the loaded workspace.` }),
      );
      return;
    }

    if (isReadOnlyEnv) {
      root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.readOnlyBanner', { env }) }));
    } else if (execBlocked) {
      root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.execReadOnly') }));
    }

    const headerBadges = [
      el('span', { className: 'kind-chip', text: KIND_BADGE_MAP[kind] || kind }),
      kind !== 'app' ? el('span', { className: layerBadgeClass(layer), text: layer }) : null,
      el('span', { className: 'origin-pill', text: isSystemTarget ? 'system' : 'db' }),
      kind !== 'app' ? el('span', { className: 'muted-text mono', text: `${appName} / ${modelName}` }) : null,
    ];

    const actions = [];
    if (!readOnly) {
      actions.push(
        el('button', {
          type: 'button',
          className: 'btn btn-primary btn-sm',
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

    root.appendChild(
      el('div', { className: 'editor-header-bar' }, [
        el('div', { className: 'editor-title-group' }, [
          el('h2', {
            className: 'editor-title',
            'data-testid': 'editor-heading',
            text: isNew ? `${t('ui.designer.newArtifact')}: ${kind}` : `${draft.label || draft.name}`,
          }),
          el('div', { className: 'tag-list' }, headerBadges),
        ]),
        el('div', { className: 'row-actions' }, actions),
      ]),
    );

    renderIdentityStrip();

    // Tabs: Design | All schema properties | Advanced JSON
    const tabsBar = el('div', { className: 'settings-tabs designer-editor-tabs', role: 'tablist' }, [
      ['design', 'ui.designer.tabDesign'],
      ['schema', 'ui.designer.tabSchema'],
      ['json', 'ui.designer.tabJson'],
    ].map(([tabId, labelKey]) =>
      el('button', {
        type: 'button',
        role: 'tab',
        className: activeTab === tabId ? 'settings-tab active' : 'settings-tab',
        'aria-selected': String(activeTab === tabId),
        'data-testid': `editor-tab-${tabId}`,
        text: t(labelKey),
        onClick: () => {
          if (activeTab === 'json' && jsonError) return;
          activeTab = tabId;
          if (tabId === 'json') jsonText = JSON.stringify(draft, null, 2);
          renderFull();
        },
      }),
    ));

    renderTabBody();

    root.appendChild(
      el('section', { className: 'card form-stack' }, [
        metaHeaderHost,
        tabsBar,
        tabBodyHost,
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

function renderOverviewView({ store, route, router, isReadOnlyEnv, env, notify, reloadMetadata, onRefresh }) {
  const root = el('div', { className: 'form-stack', 'data-testid': 'designer-overview' });
  const appName = route.params?.app || '';
  const modelName = route.params?.model || '';
  const appObj = appName ? store.apps.find((a) => a.name === appName) : null;
  const modelObj = appObj && modelName ? (appObj.models || []).find((m) => m.name === modelName) : null;
  const canExec = store.canChangeExecutables();

  if (isReadOnlyEnv) {
    root.appendChild(
      renderBanner({
        type: 'warning',
        text: t('ui.designer.readOnlyBanner', { env }),
        actions: [
          el('a', {
            href: '/designer/packages',
            className: 'btn btn-primary btn-sm',
            'data-nav': 'true',
            'data-testid': 'btn-readonly-import-pkg',
            text: t('ui.home.importPackage'),
          }),
        ],
      }),
    );
  }

  if (!appObj) {
    root.appendChild(
      el('section', { className: 'card form-stack' }, [
        el('h2', { className: 'card-title', text: t('ui.designer.title') }),
        el('p', { className: 'card-desc', text: t('ui.designer.subtitle') }),
        el('div', { className: 'row-actions' }, [
          !isReadOnlyEnv
            ? el('a', {
                href: '/designer/wizard',
                className: 'btn btn-primary',
                'data-nav': 'true',
                'data-testid': 'overview-launch-wizard',
                text: t('ui.designer.wizardBtn'),
              })
            : null,
          el('a', {
            href: '/designer/packages',
            className: isReadOnlyEnv ? 'btn btn-primary' : 'btn',
            'data-nav': 'true',
            'data-testid': 'overview-open-packages',
            text: t('ui.designer.packagesBtn'),
          }),
          !isReadOnlyEnv
            ? el('a', {
                href: '/designer/orphans',
                className: 'btn',
                'data-nav': 'true',
                'data-testid': 'overview-open-orphans',
                text: t('ui.designer.orphansBtn'),
              })
            : null,
        ]),
      ]),
    );
    return root;
  }

  // App or Model selected
  if (!modelObj) {
    const models = appObj.models || [];
    root.appendChild(
      el('section', { className: 'card form-stack' }, [
        el('div', { className: 'page-header' }, [
          el('div', null, [
            el('h2', { className: 'card-title', text: `${appObj.label || appObj.name} (${appObj.name})` }),
            el('p', { className: 'card-desc', text: `${models.length} model(s)` }),
          ]),
          !isReadOnlyEnv && appObj.name !== 'system'
            ? el('div', { className: 'row-actions' }, [
                el('a', {
                  href: `/designer/app/${encodeURIComponent(appObj.name)}/model/_/app/${encodeURIComponent(appObj.name)}`,
                  className: 'btn btn-sm',
                  'data-nav': 'true',
                  text: t('ui.common.edit'),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-primary btn-sm',
                  'data-testid': 'overview-add-model',
                  text: `+ ${t('ui.designer.newModel')}`,
                  onClick: () =>
                    openModelModal({
                      store,
                      appName: appObj.name,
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

  // Model selected: quick-create palette for all non-app kinds (26 kinds; app is via Wizard/New App)
  const createKinds = [...BASE_KINDS.filter((k) => k !== 'app'), ...EXTENSION_KINDS].filter(
    (k) => canExec || !isExecutableKind(k),
  );

  root.appendChild(
    el('section', { className: 'card form-stack', 'data-testid': 'designer-model-overview' }, [
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('h2', { className: 'card-title', text: `${appObj.label || appObj.name} / ${modelObj.label || modelObj.name}` }),
          el('div', { className: 'tag-list' }, [
            el('span', { className: layerBadgeClass(modelObj.layer), text: modelObj.layer }),
            el('span', { className: 'muted-text mono', text: `${t('ui.designer.prefixHint', { prefix: namePrefix(appObj.name) })}` }),
          ]),
        ]),
        !isReadOnlyEnv && appObj.name !== 'system'
          ? el('div', { className: 'row-actions' }, [
              el('button', {
                type: 'button',
                className: 'btn btn-sm',
                text: t('ui.designer.editModel'),
                onClick: () => openModelModal({ store, appName: appObj.name, existing: modelObj, notify, reloadMetadata, onSaved: onRefresh }),
              }),
            ])
          : null,
      ]),
      !isReadOnlyEnv && appObj.name !== 'system'
        ? el('div', { className: 'form-stack' }, [
            el('strong', { text: t('ui.designer.newArtifact') }),
            el('div', { className: 'kind-create-grid', 'data-testid': 'kind-create-grid' }, createKinds.map((kind) =>
              el('a', {
                href: `/designer/app/${encodeURIComponent(appObj.name)}/model/${encodeURIComponent(modelObj.name)}/new/${encodeURIComponent(kind)}`,
                className: 'kind-create-btn',
                'data-nav': 'true',
                'data-testid': `new-artifact-${kind}`,
              }, [
                el('span', { className: 'kind-chip', text: KIND_BADGE_MAP[kind] || kind }),
                el('span', { text: kind }),
              ]),
            )),
          ])
        : null,
    ]),
  );

  return root;
}

function mountDesignerArea(container, context) {
  const { route, state, router, notify, reloadMetadata } = context;
  const store = storeForAccount(state.scoped.activeAccount());
  const env = String(state.context?.env || 'DEV').toUpperCase();
  const isReadOnlyEnv = env !== 'DEV';
  const isOwner = Boolean(state.user?.isMasterAdmin);
  let cancelled = false;
  let searchQuery = '';
  let childCleanup = null;

  const wrapper = el('div', { className: 'designer-workspace', 'data-testid': 'view-designer' });
  container.appendChild(wrapper);

  function renderWorkspace() {
    if (cancelled) return;
    if (typeof childCleanup === 'function') {
      try { childCleanup(); } catch { /* ignore */ }
      childCleanup = null;
    }
    clearNode(wrapper);

    // Top designer toolbar
    const toolbar = el('div', { className: 'designer-toolbar', 'data-testid': 'designer-toolbar' }, [
      el('div', { className: 'designer-toolbar-left' }, [
        el('span', { className: 'page-eyebrow', text: t('ui.designer.eyebrow') }),
        store.revision
          ? el('span', {
              className: 'badge badge-neutral mono',
              'data-testid': 'designer-revision',
              title: store.revision,
              text: `${t('ui.designer.revision')}: ${store.revision.slice(0, 8)}`,
            })
          : null,
      ]),
      el('div', { className: 'row-actions' }, [
        !isReadOnlyEnv
          ? el('a', {
              href: '/designer/wizard',
              className: route.name === 'designer-wizard' ? 'btn btn-primary btn-sm' : 'btn btn-sm',
              'data-nav': 'true',
              'data-testid': 'toolbar-wizard-btn',
              text: t('ui.designer.wizardBtn'),
            })
          : null,
        el('a', {
          href: '/designer/packages',
          className: route.name === 'designer-packages' || isReadOnlyEnv ? 'btn btn-primary btn-sm' : 'btn btn-sm',
          'data-nav': 'true',
          'data-testid': 'toolbar-packages-btn',
          text: t('ui.designer.packagesBtn'),
        }),
        !isReadOnlyEnv
          ? el('a', {
              href: '/designer/orphans',
              className: route.name === 'designer-orphans' ? 'btn btn-primary btn-sm' : 'btn btn-sm',
              'data-nav': 'true',
              'data-testid': 'toolbar-orphans-btn',
              text: store.orphanTables.length
                ? `${t('ui.designer.orphansBtn')} (${store.orphanTables.length})`
                : t('ui.designer.orphansBtn'),
            })
          : null,
        !isReadOnlyEnv
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'toolbar-reload-btn',
              text: t('ui.designer.reloadBtn'),
              onClick: async () => {
                try {
                  await store.reload();
                  notify('success', t('ui.designer.reloadedOk'));
                  renderWorkspace();
                } catch (err) {
                  notify('error', err instanceof ApiError ? err.message : String(err));
                }
              },
            })
          : null,
      ]),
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
        route,
        searchQuery,
        onSearch: handleTreeSearch,
        readOnly: isReadOnlyEnv,
        router,
        notify,
        reloadMetadata,
        onRefresh: async () => { renderWorkspace(); },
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
      route,
      searchQuery,
      onSearch: handleTreeSearch,
      readOnly: isReadOnlyEnv,
      router,
      notify,
      reloadMetadata,
      onRefresh: async () => { renderWorkspace(); },
    });

    const contentPane = el('div', { className: 'designer-content-pane' });
    if (route.name === 'designer-wizard') {
      contentPane.appendChild(
        renderAppWizard({ store, router, notify, reloadMetadata, readOnly: isReadOnlyEnv }),
      );
    } else if (route.name === 'designer-packages') {
      contentPane.appendChild(
        renderPackagesView({ store, notify, reloadMetadata, readOnly: isReadOnlyEnv, env }),
      );
    } else if (route.name === 'designer-orphans') {
      contentPane.appendChild(
        renderOrphansView({ store, notify, readOnly: isReadOnlyEnv }),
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

    wrapper.appendChild(el('div', { className: 'designer-split' }, [treePane, contentPane]));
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
    renderWorkspace();
  }

  void init();

  return () => {
    cancelled = true;
    if (typeof childCleanup === 'function') childCleanup();
  };
}

registerArea('designer', {
  mount: mountDesignerArea,
});
