/**
 * Create-Application Wizard (C1, C9, P12 #16):
 *   App -> Model -> Table -> Fields -> Page -> Menu -> Review & Create.
 *
 * - Label-first inputs auto-suggest valid technical names (slug, table name, field names).
 * - Validates field names against schema regex `^[A-Za-z_][A-Za-z0-9_.-]*$` (P12 #16).
 * - Registers dirty guard on `state.scoped` so unsaved wizard edits warn before leaving.
 * - Supports full starter apps and empty apps. Never generates sample records.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t, supportedLocales, localeDisplayName } from '../core/i18n.js';
import {
  LAYERS,
  ICON_NAMES,
  FIELD_TYPES,
  namePrefix,
  metadataNamePart,
  isValidFieldName,
  suggestSlugFromLabel,
  suggestFieldNameFromLabel,
  labelToPascal,
  findWizardNameCollisions,
  buildWizardArtifacts,
} from './model.js';
import { openChangeReviewModal } from './changeFlow.js';

const WIZARD_FIELD_TYPES = FIELD_TYPES.filter((ft) => ft !== 'enum' && ft !== 'reference');

export function renderAppWizard({ store, state, router, notify, reloadMetadata, readOnly, env = 'UAT' }) {
  const scopeKey = { app: '_designer', model: '_wizard', object: 'create-app' };
  const wizard = {
    step: 1,
    appName: '',
    appLabel: '',
    manualAppName: false,
    defaultLocale: 'en',
    appIcon: 'app',
    modelName: 'core',
    modelLabel: 'Core',
    modelLayer: 'DEV',
    modelVersion: '',
    emptyApp: false,
    entityName: '',
    entityLabel: '',
    manualEntityName: false,
    fields: [{ name: 'name', label: 'Name', type: 'string', mandatory: true, manualName: true }],
    pageLabel: '',
    navigationLabel: '',
    navigationIcon: 'table',
  };

  let errorMsg = '';
  const root = el('div', { className: 'designer-wizard form-stack', 'data-testid': 'designer-wizard' });

  const markDirty = () => {
    const hasInput = Boolean(wizard.appLabel.trim() || wizard.appName.trim() || wizard.entityLabel.trim());
    state?.scoped?.setDirty(scopeKey, hasInput, t('ui.designer.wizard.title'));
  };

  const clearDirty = () => {
    state?.scoped?.clearDirtyFor(scopeKey);
  };

  const stepsMeta = [
    { num: 1, key: 'ui.designer.wizard.stepApp' },
    { num: 2, key: 'ui.designer.wizard.stepModel' },
    { num: 3, key: 'ui.designer.wizard.stepData' },
    { num: 4, key: 'ui.designer.wizard.stepFields' },
    { num: 5, key: 'ui.designer.wizard.stepPage' },
    { num: 6, key: 'ui.designer.wizard.stepNav' },
  ];

  function validateStep(stepNum) {
    if (stepNum === 1) {
      const slug = wizard.appName.trim();
      if (!/^[a-z][a-z0-9-]{1,40}$/.test(slug)) {
        return t('ui.home.appNameHint');
      }
      if (!wizard.appLabel.trim()) return t('ui.home.appLabel');
    }
    if (stepNum === 2) {
      if (!wizard.modelName.trim()) return t('ui.designer.modelName');
      if (!LAYERS.includes(wizard.modelLayer)) return t('ui.designer.layer');
    }
    if (!wizard.emptyApp && stepNum === 3) {
      if (!metadataNamePart(wizard.entityName)) return t('ui.designer.wizard.entityName');
      const collisions = findWizardNameCollisions(wizard);
      if (collisions.length > 0) {
        return t('ui.designer.wizard.nameCollisionError', { name: collisions[0] });
      }
    }
    if (!wizard.emptyApp && stepNum === 4) {
      if (wizard.fields.length === 0) return t('ui.designer.editor.fields');
      for (const f of wizard.fields) {
        if (!isValidFieldName(f.name)) {
          return t('ui.designer.wizard.invalidFieldName');
        }
      }
    }
    return '';
  }

  async function launchReview() {
    for (const s of wizard.emptyApp ? [1, 2] : [1, 2, 3, 4]) {
      const err = validateStep(s);
      if (err) {
        errorMsg = err;
        wizard.step = s;
        render();
        return;
      }
    }
    errorMsg = '';
    const artifacts = buildWizardArtifacts(wizard);
    let snap;
    try {
      snap = await store.snapshot();
    } catch (err) {
      errorMsg = err?.message || String(err);
      render();
      return;
    }

    await openChangeReviewModal({
      store,
      baseRevision: snap.revision,
      description: `${t('ui.designer.wizard.title')}: ${wizard.appLabel || wizard.appName}`,
      operations: artifacts.map((artifact) => ({
        op: 'upsert',
        kind: artifact.kind,
        name: artifact.name,
        artifact,
      })),
      onApplied: async () => {
        clearDirty();
        notify('success', t('ui.designer.wizard.created'));
        await reloadMetadata();
        await router.navigate(
          `/designer/app/${encodeURIComponent(wizard.appName.trim().toLowerCase())}/model/${encodeURIComponent(wizard.modelName.trim())}`,
        );
      },
    });
  }

  function render() {
    clearNode(root);

    root.appendChild(
      el('div', { className: 'page-header' }, [
        el('div', null, [
          el('p', { className: 'page-eyebrow', text: t('ui.designer.eyebrow') }),
          el('h1', { className: 'page-title', text: t('ui.designer.wizard.title') }),
          el('p', { className: 'page-subtitle', text: t('ui.designer.wizard.subtitle') }),
        ]),
      ]),
    );
    root.appendChild(
      el('div', { className: 'action-bar' }, [
        el('div', { className: 'action-bar-primary' }, [
          el('a', {
            href: '/designer',
            className: 'btn btn-sm',
            'data-nav': 'true',
            text: t('ui.common.back'),
          }),
        ]),
      ]),
    );

    if (readOnly) {
      root.appendChild(
        renderBanner({ type: 'warning', text: t('ui.designer.readOnlyBanner', { env }) }),
      );
      return;
    }

    const visibleSteps = wizard.emptyApp ? stepsMeta.slice(0, 2) : stepsMeta;
    const stepBar = el('ol', { className: 'wizard-steps', 'data-testid': 'wizard-steps' }, visibleSteps.map((s) => {
      const cls = s.num === wizard.step
        ? 'wizard-step is-current'
        : s.num < wizard.step
          ? 'wizard-step is-done'
          : 'wizard-step';
      return el('li', { className: cls }, [
        el('button', {
          type: 'button',
          className: 'wizard-step-btn',
          onClick: () => {
            if (s.num <= wizard.step) {
              wizard.step = s.num;
              errorMsg = '';
              render();
            }
          },
        }, [
          el('span', { className: 'wizard-step-num', text: String(s.num) }),
          el('span', { text: t(s.key) }),
        ]),
      ]);
    }));

    const body = el('div', { className: 'form-stack wizard-step-body' });
    if (errorMsg) body.appendChild(renderBanner({ type: 'error', text: errorMsg }));

    const prefix = namePrefix(wizard.appName.trim().toLowerCase());
    const cleanEntity = metadataNamePart(wizard.entityName || 'Item') || 'Item';

    if (wizard.step === 1) {
      const nameInput = el('input', {
        id: 'wiz-app-name',
        type: 'text',
        className: 'input mono',
        placeholder: t('ui.designer.wizard.appNamePlaceholder'),
        value: wizard.appName,
        'data-testid': 'wizard-app-name',
        onInput: () => {
          wizard.manualAppName = true;
          wizard.appName = nameInput.value.toLowerCase().replace(/[^a-z0-9-]/g, '');
          if (nameInput.value !== wizard.appName) nameInput.value = wizard.appName;
          markDirty();
        },
      });
      const labelInput = el('input', {
        id: 'wiz-app-label',
        type: 'text',
        className: 'input',
        placeholder: t('ui.designer.wizard.appLabelPlaceholder'),
        value: wizard.appLabel,
        'data-testid': 'wizard-app-label',
        onInput: () => {
          wizard.appLabel = labelInput.value;
          if (!wizard.manualAppName) {
            const slug = suggestSlugFromLabel(labelInput.value);
            if (slug) {
              wizard.appName = slug;
              nameInput.value = slug;
            }
          }
          markDirty();
        },
      });
      const localeSel = el('select', {
        id: 'wiz-app-locale',
        className: 'select',
        'data-testid': 'wizard-app-locale',
        onChange: () => { wizard.defaultLocale = localeSel.value; },
      }, supportedLocales().map((code) =>
        el('option', { value: code, text: localeDisplayName(code), selected: code === wizard.defaultLocale }),
      ));
      const iconSel = el('select', {
        id: 'wiz-app-icon',
        className: 'select',
        'data-testid': 'wizard-app-icon',
        onChange: () => { wizard.appIcon = iconSel.value; },
      }, ICON_NAMES.map((ic) =>
        el('option', { value: ic, text: ic, selected: ic === wizard.appIcon }),
      ));
      const emptyCb = el('input', {
        type: 'checkbox',
        id: 'wiz-empty-app',
        checked: wizard.emptyApp,
        'data-testid': 'wizard-empty-app',
        onChange: () => {
          wizard.emptyApp = emptyCb.checked;
          render();
        },
      });

      body.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-app-label', text: t('ui.home.appLabel') }),
            labelInput,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-app-name', text: t('ui.home.appName') }),
            nameInput,
            el('p', { className: 'field-hint', text: t('ui.home.appNameHint') }),
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-app-locale', text: t('ui.home.appLocale') }),
            localeSel,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-app-icon', text: t('ui.designer.editor.icon') }),
            iconSel,
          ]),
        ]),
      );
      body.appendChild(
        el('label', { className: 'checkbox-row' }, [
          emptyCb,
          t('ui.designer.wizard.emptyAppToggle'),
        ]),
      );
    } else if (wizard.step === 2) {
      const mLabel = el('input', {
        id: 'wiz-model-label',
        type: 'text',
        className: 'input',
        value: wizard.modelLabel,
        'data-testid': 'wizard-model-label',
        onInput: () => { wizard.modelLabel = mLabel.value; },
      });
      const mName = el('input', {
        id: 'wiz-model-name',
        type: 'text',
        className: 'input mono',
        value: wizard.modelName,
        'data-testid': 'wizard-model-name',
        onInput: () => { wizard.modelName = mName.value; },
      });
      const mLayer = el('select', {
        id: 'wiz-model-layer',
        className: 'select',
        'data-testid': 'wizard-model-layer',
        onChange: () => { wizard.modelLayer = mLayer.value; },
      }, LAYERS.map((l) =>
        el('option', { value: l, text: l, selected: l === wizard.modelLayer }),
      ));
      const mVersion = el('input', {
        id: 'wiz-model-version',
        type: 'text',
        className: 'input mono',
        maxlength: 64,
        placeholder: '1.0.0',
        value: wizard.modelVersion || '',
        'data-testid': 'wizard-model-version',
        onInput: () => { wizard.modelVersion = mVersion.value; },
      });
      const emptyCb = el('input', {
        type: 'checkbox',
        id: 'wiz-empty-app-2',
        checked: wizard.emptyApp,
        'data-testid': 'wizard-empty-app',
        onChange: () => {
          wizard.emptyApp = emptyCb.checked;
          render();
        },
      });
      body.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-model-label', text: t('ui.designer.modelLabel') }),
            mLabel,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-model-name', text: t('ui.designer.modelName') }),
            mName,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-model-layer', text: t('ui.designer.layer') }),
            mLayer,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-model-version', text: t('ui.designer.version') }),
            mVersion,
            el('p', { className: 'field-hint', text: t('ui.designer.versionHelp') }),
          ]),
        ]),
      );
      body.appendChild(
        el('label', { className: 'checkbox-row' }, [
          emptyCb,
          t('ui.designer.wizard.emptyAppToggle'),
        ]),
      );
    } else if (wizard.step === 3) {
      const updatePreviewText = () => {
        const prevEl = root.querySelector('[data-testid="wizard-suggested-preview"]');
        if (prevEl) {
          const c = metadataNamePart(wizard.entityName || 'Item') || 'Item';
          prevEl.textContent = `${prefix}${c} · ${prefix}${c}Form · ${prefix}MainMenu`;
        }
      };

      const eName = el('input', {
        id: 'wiz-entity-name',
        type: 'text',
        className: 'input mono',
        placeholder: t('ui.designer.wizard.entityNamePlaceholder'),
        value: wizard.entityName,
        'data-testid': 'wizard-entity-name',
        onInput: () => {
          wizard.manualEntityName = true;
          wizard.entityName = eName.value;
          updatePreviewText();
          markDirty();
        },
      });
      const eLabel = el('input', {
        id: 'wiz-entity-label',
        type: 'text',
        className: 'input',
        placeholder: t('ui.designer.wizard.entityLabelPlaceholder'),
        value: wizard.entityLabel,
        'data-testid': 'wizard-entity-label',
        onInput: () => {
          wizard.entityLabel = eLabel.value;
          if (!wizard.manualEntityName) {
            const suggested = labelToPascal(eLabel.value);
            if (suggested) {
              wizard.entityName = suggested;
              eName.value = suggested;
            }
          }
          updatePreviewText();
          markDirty();
        },
      });
      body.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-entity-label', text: t('ui.designer.wizard.entityLabel') }),
            eLabel,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-entity-name', text: t('ui.designer.wizard.entityName') }),
            eName,
          ]),
        ]),
      );
      body.appendChild(
        el('div', { className: 'prefix-preview-box' }, [
          el('span', { className: 'muted-text', text: `${t('ui.designer.wizard.suggestedNames')}: ` }),
          el('strong', {
            className: 'mono',
            'data-testid': 'wizard-suggested-preview',
            text: `${prefix}${cleanEntity} · ${prefix}${cleanEntity}Form · ${prefix}MainMenu`,
          }),
        ]),
      );
    } else if (wizard.step === 4) {
      wizard.fields.forEach((f, idx) => {
        const fName = el('input', {
          type: 'text',
          className: 'input mono',
          placeholder: t('ui.designer.wizard.fieldNamePlaceholder'),
          'aria-label': t('ui.designer.wizard.fieldNamePlaceholder'),
          value: f.name,
          'data-testid': `wizard-field-name-${idx}`,
          onInput: () => { f.manualName = true; f.name = fName.value.trim(); },
        });
        const fLabel = el('input', {
          type: 'text',
          className: 'input',
          placeholder: t('ui.designer.wizard.fieldLabelPlaceholder'),
          'aria-label': t('ui.designer.wizard.fieldLabelPlaceholder'),
          value: f.label,
          'data-testid': `wizard-field-label-${idx}`,
          onInput: () => {
            f.label = fLabel.value;
            if (!f.manualName) {
              const suggested = suggestFieldNameFromLabel(fLabel.value);
              if (suggested) {
                f.name = suggested;
                fName.value = suggested;
              }
            }
          },
        });
        const fType = el('select', {
          className: 'select',
          'aria-label': t('ui.designer.editor.fieldType'),
          'data-testid': `wizard-field-type-${idx}`,
          onChange: () => { f.type = fType.value; },
        }, WIZARD_FIELD_TYPES.map((ft) =>
          el('option', { value: ft, text: t(`ui.designer.editor.type.${ft}`), selected: ft === f.type }),
        ));
        const fReq = el('input', {
          type: 'checkbox',
          checked: Boolean(f.mandatory),
          onChange: () => { f.mandatory = fReq.checked; },
        });
        body.appendChild(
          el('div', { className: 'wizard-field-row' }, [
            fLabel,
            fName,
            fType,
            el('label', { className: 'checkbox-row' }, [fReq, t('ui.common.required')]),
            el('button', {
              type: 'button',
              className: 'btn btn-quiet btn-sm',
              disabled: wizard.fields.length === 1,
              text: '×',
              'aria-label': t('ui.designer.editor.remove'),
              onClick: () => {
                wizard.fields.splice(idx, 1);
                render();
              },
            }),
          ]),
        );
      });
      body.appendChild(
        el('div', null, [
          el('button', {
            type: 'button',
            className: 'btn btn-sm',
            'data-testid': 'wizard-add-field',
            text: `+ ${t('ui.designer.wizard.addField')}`,
            onClick: () => {
              wizard.fields.push({ name: '', label: '', type: 'string', mandatory: false, manualName: false });
              render();
            },
          }),
        ]),
      );
    } else if (wizard.step === 5) {
      const pLabel = el('input', {
        id: 'wiz-page-label',
        type: 'text',
        className: 'input',
        placeholder: wizard.entityLabel || cleanEntity,
        value: wizard.pageLabel,
        'data-testid': 'wizard-page-label',
        onInput: () => { wizard.pageLabel = pLabel.value; },
      });
      body.appendChild(
        el('div', { className: 'field' }, [
          el('label', { for: 'wiz-page-label', text: t('ui.designer.wizard.pageLabel') }),
          pLabel,
          el('p', { className: 'field-hint mono', text: `${prefix}${cleanEntity}Form` }),
        ]),
      );
    } else {
      const nLabel = el('input', {
        id: 'wiz-nav-label',
        type: 'text',
        className: 'input',
        placeholder: wizard.entityLabel || cleanEntity,
        value: wizard.navigationLabel,
        'data-testid': 'wizard-nav-label',
        onInput: () => { wizard.navigationLabel = nLabel.value; },
      });
      const nIcon = el('select', {
        id: 'wiz-nav-icon',
        className: 'select',
        'data-testid': 'wizard-nav-icon',
        onChange: () => { wizard.navigationIcon = nIcon.value; },
      }, ICON_NAMES.map((ic) =>
        el('option', { value: ic, text: ic, selected: ic === wizard.navigationIcon }),
      ));
      body.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-nav-label', text: t('ui.designer.wizard.navLabel') }),
            nLabel,
          ]),
          el('div', { className: 'field' }, [
            el('label', { for: 'wiz-nav-icon', text: t('ui.designer.wizard.navIcon') }),
            nIcon,
          ]),
        ]),
      );
      body.appendChild(
        el('div', { className: 'prefix-preview-box', 'data-testid': 'wizard-starter-access-preview' }, [
          el('div', null, [
            el('span', { className: 'muted-text', text: `${t('ui.designer.wizard.suggestedNames')}: ` }),
            el('strong', {
              className: 'mono',
              text: `${prefix}${cleanEntity} · ${prefix}${cleanEntity}Form · ${prefix}MainMenu`,
            }),
          ]),
          el('div', null, [
            el('span', { className: 'muted-text', text: `${t('ui.designer.wizard.starterPrivilegeLabel')}: ` }),
            el('strong', { className: 'mono', text: `${prefix}${cleanEntity}Use` }),
            ' · ',
            el('span', { className: 'muted-text', text: `${t('ui.designer.wizard.starterRoleLabel')}: ` }),
            el('strong', { className: 'mono', text: `${prefix}User` }),
            ' ',
            el('span', { className: 'muted-text', text: `(${(wizard.appLabel || wizard.appName || '').trim()} User)` }),
          ]),
          el('p', {
            className: 'field-hint',
            text: t('ui.designer.wizard.starterAccessNote'),
          }),
        ]),
      );
    }

    const isLastStep = (wizard.emptyApp && wizard.step === 2) || (!wizard.emptyApp && wizard.step === 6);
    const navBar = el('div', { className: 'wizard-footer' }, [
      el('button', {
        type: 'button',
        className: 'btn',
        disabled: wizard.step === 1,
        'data-testid': 'wizard-back',
        text: t('ui.common.back'),
        onClick: () => {
          wizard.step = Math.max(1, wizard.step - 1);
          errorMsg = '';
          render();
        },
      }),
      el('button', {
        type: 'button',
        className: 'btn btn-primary',
        'data-testid': isLastStep ? 'wizard-review' : 'wizard-next',
        text: isLastStep ? t('ui.designer.wizard.review') : t('ui.designer.wizard.continue'),
        onClick: () => {
          const err = validateStep(wizard.step);
          if (err) {
            errorMsg = err;
            render();
            return;
          }
          errorMsg = '';
          if (isLastStep) {
            void launchReview();
          } else {
            wizard.step += 1;
            render();
          }
        },
      }),
    ]);

    root.appendChild(el('section', { className: 'card' }, [stepBar, body, navBar]));
  }

  render();
  return {
    element: root,
    cleanup: () => { clearDirty(); },
  };
}
