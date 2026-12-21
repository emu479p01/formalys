/**
 * Purpose-built Designer editors for:
 *   app, table, tableExtension, enum, enumExtension, form, formExtension
 *   (with visual layout drag-and-drop + keyboard moves), menu, menuExtension,
 *   privilege, duty, role, privilegeExtension, dutyExtension, roleExtension.
 *
 * Extension editors clearly show Inherited (from lower layers), Changed (overrides
 * with reset), and Own (added in this extension) values.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t, supportedLocales, localeDisplayName } from '../core/i18n.js';
import {
  LAYERS,
  ICON_NAMES,
  FIELD_TYPES,
  ON_DELETE_ACTIONS,
  SYSTEM_FIELDS,
  stableId,
} from './model.js';

function tagBadge(kind, layer) {
  if (kind === 'inherited') {
    return el('span', { className: 'badge badge-info', text: t('ui.designer.inheritedTag', { layer: layer || 'BASE' }) });
  }
  if (kind === 'changed') {
    return el('span', { className: 'badge badge-warning', text: t('ui.designer.changedTag') });
  }
  return el('span', { className: 'badge badge-success', text: t('ui.designer.ownTag', { layer: layer || 'OWN' }) });
}

function getInheritedLayers(chain, currentName) {
  if (!chain || !Array.isArray(chain.layers)) return [];
  return chain.layers.filter((l) => l.artifactName !== currentName && !l.editable);
}

function renderChainSummary(chain) {
  if (!chain || !Array.isArray(chain.layers) || chain.layers.length === 0) return null;
  return el('div', { className: 'chain-strip', 'data-testid': 'customization-chain' }, [
    el('span', { className: 'muted-text', text: `${t('ui.designer.customizationChain')}: ` }),
    ...chain.layers.map((l) =>
      el('span', {
        className: l.editable ? 'badge badge-success mono' : 'badge badge-info mono',
        text: `${l.layer}: ${l.artifactName}`,
      }),
    ),
  ]);
}

function multiCheckGroup({ title, options, selected, inheritedSet = new Set(), readOnly, testIdPrefix, onChange }) {
  const selSet = new Set(selected || []);
  const box = el('div', { className: 'multi-check-box' });
  box.appendChild(el('strong', { className: 'section-mini-title', text: title }));

  if (!options.length) {
    box.appendChild(el('p', { className: 'muted-text', text: t('ui.common.none') }));
    return box;
  }

  const list = el('div', { className: 'tag-list' });
  for (const opt of options) {
    const val = typeof opt === 'string' ? opt : opt.value;
    const lbl = typeof opt === 'string' ? opt : opt.label;
    const isInherited = inheritedSet.has(val);
    const cb = el('input', {
      type: 'checkbox',
      checked: selSet.has(val) || isInherited,
      disabled: readOnly || isInherited,
      'data-testid': testIdPrefix ? `${testIdPrefix}-${val}` : null,
      onChange: () => {
        if (cb.checked) selSet.add(val);
        else selSet.delete(val);
        onChange([...selSet]);
      },
    });
    list.appendChild(
      el('label', { className: isInherited ? 'checkbox-pill is-inherited' : 'checkbox-pill' }, [
        cb,
        el('span', { text: lbl }),
        isInherited ? el('span', { className: 'badge badge-info', text: 'base' }) : null,
      ]),
    );
  }
  box.appendChild(list);
  return box;
}

function tableFieldsFor(catalog, tableName) {
  const tbl = (catalog.tables || []).find((x) => x.name === tableName);
  const custom = Array.isArray(tbl?.fields) ? tbl.fields.map((f) => f.name) : [];
  return [...custom, ...SYSTEM_FIELDS.filter((sf) => !custom.includes(sf))];
}

// ============================================================================
// 1. APP EDITOR
// ============================================================================
export function renderAppEditor({ draft, store, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': 'editor-app' });
  draft.models = Array.isArray(draft.models) ? draft.models : [];
  draft.dependsOn = Array.isArray(draft.dependsOn) ? draft.dependsOn : [];

  const localeSel = el('select', {
    className: 'select',
    disabled: readOnly,
    'data-testid': 'app-default-locale',
    onChange: () => {
      draft.defaultLocale = localeSel.value;
      onChange();
    },
  }, supportedLocales().map((code) =>
    el('option', { value: code, text: localeDisplayName(code), selected: code === (draft.defaultLocale || 'en') }),
  ));

  const iconSel = el('select', {
    className: 'select',
    disabled: readOnly,
    'data-testid': 'app-icon',
    onChange: () => {
      draft.icon = iconSel.value;
      onChange();
    },
  }, ICON_NAMES.map((ic) => el('option', { value: ic, text: ic, selected: ic === (draft.icon || 'app') })));

  root.appendChild(
    el('div', { className: 'form-grid' }, [
      el('div', { className: 'field' }, [el('label', { text: t('ui.home.appLocale') }), localeSel]),
      el('div', { className: 'field' }, [el('label', { text: 'Icon' }), iconSel]),
    ]),
  );

  // Dependencies on other apps
  const otherApps = store.apps
    .filter((a) => a.name !== draft.name && a.name !== 'system')
    .map((a) => ({ value: a.name, label: `${a.label || a.name} (${a.name})` }));
  root.appendChild(
    multiCheckGroup({
      title: t('ui.settings.apps.dependencies'),
      options: otherApps,
      selected: draft.dependsOn,
      readOnly,
      testIdPrefix: 'app-dep',
      onChange: (vals) => {
        draft.dependsOn = vals;
        onChange();
      },
    }),
  );

  // Models list
  const modelsHost = el('div', { className: 'form-stack' });
  const redrawModels = () => {
    clearNode(modelsHost);
    modelsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `Models (${draft.models.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'app-add-model',
              text: `+ ${t('ui.designer.newModel')}`,
              onClick: () => {
                draft.models.push({ name: `model${draft.models.length + 1}`, label: '', layer: 'DEV' });
                onChange();
                redrawModels();
              },
            })
          : null,
      ]),
    );
    draft.models.forEach((m, idx) => {
      const mName = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        placeholder: 'core',
        value: m.name || '',
        onInput: () => { m.name = mName.value.trim(); onChange(); },
      });
      const mLabel = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        placeholder: 'Core',
        value: m.label || '',
        onInput: () => { m.label = mLabel.value; onChange(); },
      });
      const mLayer = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => {
          m.layer = mLayer.value;
          if (m.layer !== 'ISV') delete m.license;
          onChange();
          redrawModels();
        },
      }, LAYERS.map((l) => el('option', { value: l, text: l, selected: l === (m.layer || 'DEV') })));

      const row = el('div', { className: 'editor-row-card' }, [
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.modelName') }), mName]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.modelLabel') }), mLabel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.layer') }), mLayer]),
        ]),
        !readOnly
          ? el('div', { className: 'row-actions' }, [
              el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => {
                  draft.models.splice(idx, 1);
                  onChange();
                  redrawModels();
                },
              }),
            ])
          : null,
      ]);
      modelsHost.appendChild(row);
    });
  };
  redrawModels();
  root.appendChild(modelsHost);
  return root;
}

// ============================================================================
// 2. TABLE & TABLE EXTENSION EDITOR
// ============================================================================
export function renderTableEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-tableExtension' : 'editor-table' });
  draft.fields = Array.isArray(draft.fields) ? draft.fields : [];
  draft.indexes = Array.isArray(draft.indexes) ? draft.indexes : [];
  if (isExtension) draft.fieldOverrides = Array.isArray(draft.fieldOverrides) ? draft.fieldOverrides : [];

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
  }

  // Title field (base table only)
  if (!isExtension) {
    const titleHost = el('div', { className: 'field' });
    const redrawTitle = () => {
      clearNode(titleHost);
      const sel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': 'table-title-field',
        onChange: () => {
          draft.titleField = sel.value || undefined;
          onChange();
        },
      }, [
        el('option', { value: '', text: '—' }),
        ...draft.fields.filter((f) => f.name).map((f) =>
          el('option', { value: f.name, text: f.name, selected: f.name === draft.titleField }),
        ),
      ]);
      titleHost.appendChild(el('label', { text: 'Title field' }));
      titleHost.appendChild(sel);
    };
    redrawTitle();
    root.appendChild(titleHost);
  }

  // Extension: Inherited fields & overrides
  if (isExtension && chain) {
    const inheritedHost = el('div', { className: 'form-stack', 'data-testid': 'table-ext-inherited' });
    const redrawInherited = () => {
      clearNode(inheritedHost);
      const inheritedFields = [];
      for (const layerEntry of getInheritedLayers(chain, draft.name)) {
        for (const f of layerEntry.artifact?.fields || []) {
          if (!inheritedFields.some((x) => x.field.name === f.name)) {
            inheritedFields.push({ field: f, layer: layerEntry.layer });
          }
        }
      }
      if (inheritedFields.length === 0) return;

      inheritedHost.appendChild(el('h3', { className: 'review-subheading', text: 'Inherited fields & overrides' }));
      for (const { field, layer } of inheritedFields) {
        const overrideIdx = draft.fieldOverrides.findIndex((o) => o.field === field.name);
        const override = overrideIdx >= 0 ? draft.fieldOverrides[overrideIdx] : null;
        const effectiveLabel = override?.label ?? field.label ?? '';
        const effectiveReadOnly = override?.readOnly ?? Boolean(field.readOnly);

        const upsertOverride = (patch) => {
          const idx = draft.fieldOverrides.findIndex((o) => o.field === field.name);
          if (idx >= 0) Object.assign(draft.fieldOverrides[idx], patch);
          else draft.fieldOverrides.push({ field: field.name, ...patch });
          onChange();
          redrawInherited();
        };

        const lblInput = el('input', {
          type: 'text',
          className: 'input',
          disabled: readOnly,
          value: effectiveLabel,
          'data-testid': `field-override-label-${field.name}`,
          onChange: () => upsertOverride({ label: lblInput.value }),
        });
        const roCb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: effectiveReadOnly,
          onChange: () => upsertOverride({ readOnly: roCb.checked }),
        });

        inheritedHost.appendChild(
          el('div', { className: override ? 'editor-row-card is-changed' : 'editor-row-card is-inherited' }, [
            el('div', { className: 'editor-row-head' }, [
              el('strong', { className: 'mono', text: `${field.name} (${field.type})` }),
              el('div', { className: 'tag-list' }, [
                tagBadge('inherited', layer),
                override ? tagBadge('changed') : null,
                override && !readOnly
                  ? el('button', {
                      type: 'button',
                      className: 'btn btn-quiet btn-sm',
                      'data-testid': `reset-field-override-${field.name}`,
                      text: t('ui.designer.resetOverride'),
                      onClick: () => {
                        draft.fieldOverrides.splice(overrideIdx, 1);
                        onChange();
                        redrawInherited();
                      },
                    })
                  : null,
              ]),
            ]),
            el('div', { className: 'form-grid' }, [
              el('div', { className: 'field' }, [el('label', { text: 'Label override' }), lblInput]),
              el('label', { className: 'checkbox-row' }, [roCb, 'Read-only override']),
            ]),
          ]),
        );
      }
    };
    redrawInherited();
    root.appendChild(inheritedHost);
  }

  // Own fields
  const fieldsHost = el('div', { className: 'form-stack', 'data-testid': 'table-fields-editor' });
  const enumNames = (store.catalog.enums || []).map((e) => e.name);
  const tableNames = (store.catalog.tables || []).map((tb) => tb.name);

  const redrawFields = () => {
    clearNode(fieldsHost);
    fieldsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.fields')} (${draft.fields.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'table-add-field',
              text: `+ ${t('ui.designer.editor.addField')}`,
              onClick: () => {
                draft.fields.push({ name: `field${draft.fields.length + 1}`, type: 'string', label: '' });
                onChange();
                redrawFields();
              },
            })
          : null,
      ]),
    );

    draft.fields.forEach((field, idx) => {
      const fName = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        placeholder: 'fieldName',
        value: field.name || '',
        'data-testid': `table-field-name-${idx}`,
        onInput: () => { field.name = fName.value.trim(); onChange(); },
      });
      const fLabel = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        placeholder: 'Display label',
        value: field.label || '',
        'data-testid': `table-field-label-${idx}`,
        onInput: () => { field.label = fLabel.value; onChange(); },
      });
      const fType = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': `table-field-type-${idx}`,
        onChange: () => {
          field.type = fType.value;
          if (field.type === 'enum') {
            field.mandatory = false;
            field.enumName = field.enumName || enumNames[0] || '';
          } else {
            delete field.enumName;
          }
          if (field.type === 'reference') {
            field.reference = field.reference || { table: tableNames[0] || '', onDelete: 'restrict' };
          } else {
            delete field.reference;
          }
          if (field.type !== 'string') {
            delete field.multiline;
            delete field.encrypted;
            delete field.maxLength;
          }
          onChange();
          redrawFields();
        },
      }, FIELD_TYPES.map((ft) => el('option', { value: ft, text: ft, selected: ft === field.type })));

      const mandCb = el('input', {
        type: 'checkbox',
        disabled: readOnly || field.type === 'enum' || Boolean(field.readOnly),
        checked: Boolean(field.mandatory),
        onChange: () => { field.mandatory = mandCb.checked; onChange(); },
      });
      const roCb = el('input', {
        type: 'checkbox',
        disabled: readOnly,
        checked: Boolean(field.readOnly),
        onChange: () => {
          field.readOnly = roCb.checked;
          if (field.readOnly) field.mandatory = false;
          onChange();
          redrawFields();
        },
      });
      const multiCb = field.type === 'string'
        ? el('input', {
            type: 'checkbox',
            disabled: readOnly,
            checked: Boolean(field.multiline),
            onChange: () => { field.multiline = multiCb.checked; onChange(); },
          })
        : null;
      const encCb = field.type === 'string'
        ? el('input', {
            type: 'checkbox',
            disabled: readOnly,
            checked: Boolean(field.encrypted),
            onChange: () => {
              field.encrypted = encCb.checked;
              if (field.encrypted) delete field.default;
              onChange();
              redrawFields();
            },
          })
        : null;

      const extraNodes = [];
      if (field.type === 'enum') {
        const enumSel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => { field.enumName = enumSel.value; onChange(); },
        }, [
          el('option', { value: '', text: '— Select enum —' }),
          ...enumNames.map((en) => el('option', { value: en, text: en, selected: en === field.enumName })),
        ]);
        extraNodes.push(el('div', { className: 'field' }, [el('label', { text: 'Enum' }), enumSel]));
      }
      if (field.type === 'reference') {
        field.reference = field.reference || { table: '', onDelete: 'restrict' };
        const refTbl = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => { field.reference.table = refTbl.value; onChange(); },
        }, [
          el('option', { value: '', text: '— Select table —' }),
          ...tableNames.map((tn) => el('option', { value: tn, text: tn, selected: tn === field.reference.table })),
        ]);
        const onDel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => { field.reference.onDelete = onDel.value; onChange(); },
        }, ON_DELETE_ACTIONS.map((a) =>
          el('option', { value: a, text: a, selected: a === (field.reference.onDelete || 'restrict') }),
        ));
        extraNodes.push(
          el('div', { className: 'field' }, [el('label', { text: 'Reference table' }), refTbl]),
          el('div', { className: 'field' }, [el('label', { text: 'On delete' }), onDel]),
        );
      }
      if (field.type === 'string') {
        const maxLen = el('input', {
          type: 'number',
          className: 'input',
          disabled: readOnly,
          placeholder: 'Max length',
          value: field.maxLength ?? '',
          onInput: () => { field.maxLength = maxLen.value ? Number(maxLen.value) : undefined; onChange(); },
        });
        extraNodes.push(el('div', { className: 'field' }, [el('label', { text: 'Max length' }), maxLen]));
      }

      fieldsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'editor-row-head' }, [
            el('span', { className: 'muted-text mono', text: `#${idx + 1}` }),
            el('div', { className: 'row-actions' }, [
              isExtension ? tagBadge('own', draft.layer) : null,
              !readOnly
                ? el('button', {
                    type: 'button',
                    className: 'btn btn-quiet btn-sm',
                    disabled: !isExtension && draft.fields.length === 1,
                    text: t('ui.designer.editor.remove'),
                    onClick: () => {
                      draft.fields.splice(idx, 1);
                      onChange();
                      redrawFields();
                    },
                  })
                : null,
            ]),
          ]),
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Name' }), fName]),
            el('div', { className: 'field' }, [el('label', { text: 'Label' }), fLabel]),
            el('div', { className: 'field' }, [el('label', { text: 'Type' }), fType]),
            ...extraNodes,
          ]),
          el('div', { className: 'tag-list' }, [
            el('label', { className: 'checkbox-row' }, [mandCb, 'Mandatory']),
            el('label', { className: 'checkbox-row' }, [roCb, 'Read-only']),
            multiCb ? el('label', { className: 'checkbox-row' }, [multiCb, 'Multiline']) : null,
            encCb ? el('label', { className: 'checkbox-row' }, [encCb, 'Encrypted']) : null,
          ]),
        ]),
      );
    });
  };
  redrawFields();
  root.appendChild(fieldsHost);

  // Indexes
  const idxHost = el('div', { className: 'form-stack' });
  const redrawIndexes = () => {
    clearNode(idxHost);
    idxHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.indexes')} (${draft.indexes.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'table-add-index',
              text: `+ ${t('ui.designer.editor.addIndex')}`,
              onClick: () => {
                draft.indexes.push({ name: `idx_${draft.indexes.length + 1}`, fields: [], unique: false });
                onChange();
                redrawIndexes();
              },
            })
          : null,
      ]),
    );
    draft.indexes.forEach((indexObj, i) => {
      const iName = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        value: indexObj.name || '',
        onInput: () => { indexObj.name = iName.value.trim(); onChange(); },
      });
      const iFields = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        placeholder: 'field1, field2',
        value: (indexObj.fields || []).join(', '),
        onInput: () => {
          indexObj.fields = iFields.value.split(',').map((s) => s.trim()).filter(Boolean);
          onChange();
        },
      });
      const iUnique = el('input', {
        type: 'checkbox',
        disabled: readOnly,
        checked: Boolean(indexObj.unique),
        onChange: () => { indexObj.unique = iUnique.checked; onChange(); },
      });
      idxHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Index name' }), iName]),
            el('div', { className: 'field' }, [el('label', { text: 'Fields (comma separated)' }), iFields]),
          ]),
          el('div', { className: 'row-actions' }, [
            el('label', { className: 'checkbox-row' }, [iUnique, 'Unique']),
            !readOnly
              ? el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  text: t('ui.designer.editor.remove'),
                  onClick: () => { draft.indexes.splice(i, 1); onChange(); redrawIndexes(); },
                })
              : null,
          ]),
        ]),
      );
    });
  };
  redrawIndexes();
  root.appendChild(idxHost);
  return root;
}

// ============================================================================
// 3. ENUM & ENUM EXTENSION EDITOR
// ============================================================================
export function renderEnumEditor({ draft, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-enumExtension' : 'editor-enum' });
  draft.values = Array.isArray(draft.values) ? draft.values : [];
  if (isExtension) draft.valueOverrides = Array.isArray(draft.valueOverrides) ? draft.valueOverrides : [];

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
    const inhHost = el('div', { className: 'form-stack', 'data-testid': 'enum-ext-inherited' });
    const redrawInh = () => {
      clearNode(inhHost);
      const inhVals = [];
      for (const l of getInheritedLayers(chain, draft.name)) {
        for (const v of l.artifact?.values || []) {
          if (!inhVals.some((x) => x.val.name === v.name)) inhVals.push({ val: v, layer: l.layer });
        }
      }
      if (!inhVals.length) return;
      inhHost.appendChild(el('h3', { className: 'review-subheading', text: 'Inherited values & label overrides' }));
      for (const { val, layer } of inhVals) {
        const ovIdx = draft.valueOverrides.findIndex((o) => o.name === val.name);
        const ov = ovIdx >= 0 ? draft.valueOverrides[ovIdx] : null;
        const lbl = el('input', {
          type: 'text',
          className: 'input',
          disabled: readOnly,
          value: ov?.label ?? val.label ?? val.name,
          'data-testid': `enum-override-${val.name}`,
          onChange: () => {
            if (ovIdx >= 0) draft.valueOverrides[ovIdx].label = lbl.value;
            else draft.valueOverrides.push({ name: val.name, label: lbl.value });
            onChange();
            redrawInh();
          },
        });
        inhHost.appendChild(
          el('div', { className: ov ? 'editor-row-card is-changed' : 'editor-row-card is-inherited' }, [
            el('div', { className: 'editor-row-head' }, [
              el('strong', { className: 'mono', text: `${val.name} = ${val.value}` }),
              el('div', { className: 'tag-list' }, [
                tagBadge('inherited', layer),
                ov ? tagBadge('changed') : null,
                ov && !readOnly
                  ? el('button', {
                      type: 'button',
                      className: 'btn btn-quiet btn-sm',
                      text: t('ui.designer.resetOverride'),
                      onClick: () => { draft.valueOverrides.splice(ovIdx, 1); onChange(); redrawInh(); },
                    })
                  : null,
              ]),
            ]),
            el('div', { className: 'field' }, [el('label', { text: 'Label override' }), lbl]),
          ]),
        );
      }
    };
    redrawInh();
    root.appendChild(inhHost);
  }

  const host = el('div', { className: 'form-stack' });
  const redraw = () => {
    clearNode(host);
    host.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.values')} (${draft.values.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'enum-add-value',
              text: `+ ${t('ui.designer.editor.addValue')}`,
              onClick: () => {
                const maxVal = draft.values.reduce((m, v) => Math.max(m, Number(v.value) || 0), -1);
                const nextNum = isExtension ? Math.max(100, maxVal + 1) : maxVal + 1;
                draft.values.push({ name: `Value${nextNum}`, value: nextNum, label: '' });
                onChange();
                redraw();
              },
            })
          : null,
      ]),
    );
    draft.values.forEach((v, idx) => {
      const nIn = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        value: v.name || '',
        'data-testid': `enum-val-name-${idx}`,
        onInput: () => { v.name = nIn.value.trim(); onChange(); },
      });
      const vIn = el('input', {
        type: 'number',
        className: 'input mono',
        disabled: readOnly,
        value: String(v.value ?? idx),
        'data-testid': `enum-val-num-${idx}`,
        onInput: () => { v.value = Number(vIn.value); onChange(); },
      });
      const lIn = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        value: v.label || '',
        'data-testid': `enum-val-label-${idx}`,
        onInput: () => { v.label = lIn.value; onChange(); },
      });
      host.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Name' }), nIn]),
            el('div', { className: 'field' }, [el('label', { text: 'Numeric value' }), vIn]),
            el('div', { className: 'field' }, [el('label', { text: 'Label' }), lIn]),
          ]),
          !readOnly
            ? el('div', { className: 'row-actions' }, [
                isExtension ? tagBadge('own', draft.layer) : null,
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: !isExtension && draft.values.length === 1,
                  text: t('ui.designer.editor.remove'),
                  onClick: () => { draft.values.splice(idx, 1); onChange(); redraw(); },
                }),
              ])
            : null,
        ]),
      );
    });
  };
  redraw();
  root.appendChild(host);
  return root;
}

// ============================================================================
// 4. FORM & FORM EXTENSION EDITOR (with visual layout drag + keyboard moves)
// ============================================================================
export function renderFormEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-formExtension' : 'editor-form' });
  draft.listFields = Array.isArray(draft.listFields) ? draft.listFields : [];
  draft.filterFields = Array.isArray(draft.filterFields) ? draft.filterFields : [];
  draft.groups = Array.isArray(draft.groups) ? draft.groups : [];
  draft.lines = Array.isArray(draft.lines) ? draft.lines : [];
  draft.actions = Array.isArray(draft.actions) ? draft.actions : [];
  draft.charts = Array.isArray(draft.charts) ? draft.charts : [];
  if (isExtension) {
    draft.elementOverrides = Array.isArray(draft.elementOverrides) ? draft.elementOverrides : [];
    draft.lineOverrides = Array.isArray(draft.lineOverrides) ? draft.lineOverrides : [];
  }

  const tables = store.catalog.tables || [];
  const resolveBaseTable = () => {
    if (!isExtension) return draft.table || '';
    const baseForm = (store.catalog.forms || []).find((f) => f.name === draft.form);
    return baseForm?.table || chain?.effective?.table || '';
  };

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
  }

  const dynamicHost = el('div', { className: 'form-stack' });

  if (!isExtension) {
    const tblSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'form-table-select',
      onChange: () => {
        draft.table = tblSel.value;
        onChange();
        redrawDynamic();
      },
    }, [
      el('option', { value: '', text: '— Select table —' }),
      ...tables.map((tb) => el('option', { value: tb.name, text: `${tb.label || tb.name} (${tb.name})`, selected: tb.name === draft.table })),
    ]);
    root.appendChild(el('div', { className: 'field' }, [el('label', { text: 'Table *' }), tblSel]));
  }

  let dragPayload = null;

  function redrawDynamic() {
    clearNode(dynamicHost);
    const tableName = resolveBaseTable();
    const fieldChoices = tableFieldsFor(store.catalog, tableName);

    // List fields & filter fields
    dynamicHost.appendChild(
      multiCheckGroup({
        title: t('ui.designer.editor.listFields'),
        options: fieldChoices,
        selected: draft.listFields,
        readOnly,
        testIdPrefix: 'form-list-field',
        onChange: (vals) => { draft.listFields = vals; onChange(); },
      }),
    );
    dynamicHost.appendChild(
      multiCheckGroup({
        title: t('ui.designer.editor.filterFields'),
        options: fieldChoices,
        selected: draft.filterFields,
        readOnly,
        testIdPrefix: 'form-filter-field',
        onChange: (vals) => { draft.filterFields = vals; onChange(); },
      }),
    );

    // Extension: Inherited elements & elementOverrides
    if (isExtension && chain) {
      const inhElements = [];
      for (const l of getInheritedLayers(chain, draft.name)) {
        for (const grp of l.artifact?.groups || []) {
          if (grp.id && !inhElements.some((x) => x.id === grp.id)) {
            inhElements.push({ id: grp.id, label: grp.label || grp.id, kind: 'group', layer: l.layer });
          }
        }
        for (const act of l.artifact?.actions || []) {
          if (act.id && !inhElements.some((x) => x.id === act.id)) {
            inhElements.push({ id: act.id, label: act.label || act.id, kind: 'action', layer: l.layer });
          }
        }
      }
      if (inhElements.length > 0) {
        const ovBox = el('div', { className: 'form-stack', 'data-testid': 'form-ext-overrides' }, [
          el('h3', { className: 'review-subheading', text: 'Inherited elements & overrides (by stable ID)' }),
        ]);
        for (const item of inhElements) {
          const ovIdx = draft.elementOverrides.findIndex((o) => o.targetId === item.id);
          const ov = ovIdx >= 0 ? draft.elementOverrides[ovIdx] : null;
          const upsertOv = (patch) => {
            const idx = draft.elementOverrides.findIndex((o) => o.targetId === item.id);
            if (idx >= 0) Object.assign(draft.elementOverrides[idx], patch);
            else draft.elementOverrides.push({ targetId: item.id, ...patch });
            onChange();
            redrawDynamic();
          };
          const lbl = el('input', {
            type: 'text',
            className: 'input',
            disabled: readOnly,
            value: ov?.label ?? item.label,
            'data-testid': `form-el-override-label-${item.id}`,
            onChange: () => upsertOv({ label: lbl.value }),
          });
          const hid = el('input', {
            type: 'checkbox',
            disabled: readOnly,
            checked: Boolean(ov?.hidden),
            'data-testid': `form-el-override-hidden-${item.id}`,
            onChange: () => upsertOv({ hidden: hid.checked }),
          });
          ovBox.appendChild(
            el('div', { className: ov ? 'editor-row-card is-changed' : 'editor-row-card is-inherited' }, [
              el('div', { className: 'editor-row-head' }, [
                el('strong', { className: 'mono', text: `${item.kind}: ${item.id}` }),
                el('div', { className: 'tag-list' }, [
                  tagBadge('inherited', item.layer),
                  ov ? tagBadge('changed') : null,
                  ov && !readOnly
                    ? el('button', {
                        type: 'button',
                        className: 'btn btn-quiet btn-sm',
                        text: t('ui.designer.resetOverride'),
                        onClick: () => { draft.elementOverrides.splice(ovIdx, 1); onChange(); redrawDynamic(); },
                      })
                    : null,
                ]),
              ]),
              el('div', { className: 'form-grid' }, [
                el('div', { className: 'field' }, [el('label', { text: 'Label' }), lbl]),
                el('label', { className: 'checkbox-row' }, [hid, 'Hidden']),
              ]),
            ]),
          );
        }
        dynamicHost.appendChild(ovBox);
      }
    }

    // Visual Form Layout Editor (Groups + Fields with Drag-and-Drop & Keyboard moves!)
    const layoutSection = el('div', { className: 'form-layout-canvas', 'data-testid': 'form-visual-layout' });
    layoutSection.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: t('ui.designer.editor.layout') }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'form-add-group',
              text: `+ ${t('ui.designer.editor.addGroup')}`,
              onClick: () => {
                draft.groups.push({ id: stableId('grp'), label: `Section ${draft.groups.length + 1}`, fields: [] });
                onChange();
                redrawDynamic();
              },
            })
          : null,
      ]),
    );

    const moveGroup = (fromIdx, toIdx) => {
      if (toIdx < 0 || toIdx >= draft.groups.length || fromIdx === toIdx) return;
      const [moved] = draft.groups.splice(fromIdx, 1);
      draft.groups.splice(toIdx, 0, moved);
      onChange();
      redrawDynamic();
    };

    const moveField = (fromG, fromF, toG, toF) => {
      const src = draft.groups[fromG]?.fields;
      const dst = draft.groups[toG]?.fields;
      if (!src || !dst || fromF < 0 || fromF >= src.length) return;
      const [item] = src.splice(fromF, 1);
      const bounded = Math.max(0, Math.min(toF, dst.length));
      dst.splice(bounded, 0, item);
      onChange();
      redrawDynamic();
    };

    draft.groups.forEach((grp, gIdx) => {
      grp.fields = Array.isArray(grp.fields) ? grp.fields : [];
      if (!grp.id) grp.id = stableId('grp');

      const gLabel = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        value: grp.label || '',
        'data-testid': `form-group-label-${gIdx}`,
        onInput: () => { grp.label = gLabel.value; onChange(); },
      });

      const addFieldSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': `form-group-add-field-${gIdx}`,
        onChange: () => {
          if (addFieldSel.value && !grp.fields.includes(addFieldSel.value)) {
            grp.fields.push(addFieldSel.value);
            onChange();
            redrawDynamic();
          }
        },
      }, [
        el('option', { value: '', text: '+ Add field to group…' }),
        ...fieldChoices.filter((f) => !grp.fields.includes(f)).map((f) => el('option', { value: f, text: f })),
      ]);

      const chips = el('div', { className: 'layout-field-list', 'data-testid': `form-group-fields-${gIdx}` });
      grp.fields.forEach((fname, fIdx) => {
        const chip = el('div', {
          className: 'layout-field-chip',
          draggable: readOnly ? 'false' : 'true',
          tabindex: '0',
          'data-testid': `form-field-chip-${gIdx}-${fname}`,
          onDragstart: (e) => {
            e.stopPropagation();
            dragPayload = { type: 'field', fromG: gIdx, fromF: fIdx };
            e.dataTransfer?.setData('text/plain', `field:${gIdx}:${fIdx}`);
          },
          onDragover: (e) => {
            if (dragPayload?.type === 'field') e.preventDefault();
          },
          onDrop: (e) => {
            e.preventDefault();
            e.stopPropagation();
            if (dragPayload?.type === 'field') {
              moveField(dragPayload.fromG, dragPayload.fromF, gIdx, fIdx);
              dragPayload = null;
            }
          },
          onKeydown: (e) => {
            if (readOnly) return;
            if (e.altKey && (e.key === 'ArrowUp' || e.key === 'ArrowLeft')) {
              e.preventDefault();
              moveField(gIdx, fIdx, gIdx, fIdx - 1);
            } else if (e.altKey && (e.key === 'ArrowDown' || e.key === 'ArrowRight')) {
              e.preventDefault();
              moveField(gIdx, fIdx, gIdx, fIdx + 1);
            }
          },
        }, [
          el('span', { className: 'drag-handle', 'aria-hidden': 'true', text: '⠿' }),
          el('span', { className: 'mono', text: fname }),
          !readOnly
            ? el('span', { className: 'chip-btns' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: fIdx === 0,
                  'aria-label': `Move ${fname} up`,
                  'data-testid': `form-field-up-${gIdx}-${fname}`,
                  text: '↑',
                  onClick: () => moveField(gIdx, fIdx, gIdx, fIdx - 1),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: fIdx === grp.fields.length - 1,
                  'aria-label': `Move ${fname} down`,
                  'data-testid': `form-field-down-${gIdx}-${fname}`,
                  text: '↓',
                  onClick: () => moveField(gIdx, fIdx, gIdx, fIdx + 1),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  'aria-label': `Remove ${fname}`,
                  text: '×',
                  onClick: () => { grp.fields.splice(fIdx, 1); onChange(); redrawDynamic(); },
                }),
              ])
            : null,
        ]);
        chips.appendChild(chip);
      });

      const groupCard = el('div', {
        className: 'layout-group-card',
        draggable: readOnly ? 'false' : 'true',
        tabindex: '0',
        'data-testid': `form-group-card-${gIdx}`,
        onDragstart: (e) => {
          if (dragPayload?.type === 'field') return;
          dragPayload = { type: 'group', fromG: gIdx };
          e.dataTransfer?.setData('text/plain', `group:${gIdx}`);
        },
        onDragover: (e) => {
          if (dragPayload) e.preventDefault();
        },
        onDrop: (e) => {
          e.preventDefault();
          if (!dragPayload) return;
          if (dragPayload.type === 'group') {
            moveGroup(dragPayload.fromG, gIdx);
          } else if (dragPayload.type === 'field') {
            moveField(dragPayload.fromG, dragPayload.fromF, gIdx, grp.fields.length);
          }
          dragPayload = null;
        },
        onKeydown: (e) => {
          if (readOnly || e.target !== groupCard) return;
          if (e.altKey && e.key === 'ArrowUp') {
            e.preventDefault();
            moveGroup(gIdx, gIdx - 1);
          } else if (e.altKey && e.key === 'ArrowDown') {
            e.preventDefault();
            moveGroup(gIdx, gIdx + 1);
          }
        },
      }, [
        el('div', { className: 'editor-row-head' }, [
          el('span', { className: 'muted-text mono', text: `Group ${gIdx + 1} · ${grp.id}` }),
          !readOnly
            ? el('div', { className: 'row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  disabled: gIdx === 0,
                  'data-testid': `form-group-up-${gIdx}`,
                  text: `↑ ${t('ui.designer.editor.moveUp')}`,
                  onClick: () => moveGroup(gIdx, gIdx - 1),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  disabled: gIdx === draft.groups.length - 1,
                  'data-testid': `form-group-down-${gIdx}`,
                  text: `↓ ${t('ui.designer.editor.moveDown')}`,
                  onClick: () => moveGroup(gIdx, gIdx + 1),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  text: t('ui.designer.editor.remove'),
                  onClick: () => { draft.groups.splice(gIdx, 1); onChange(); redrawDynamic(); },
                }),
              ])
            : null,
        ]),
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: 'Group label' }), gLabel]),
          el('div', { className: 'field' }, [el('label', { text: 'Add field' }), addFieldSel]),
        ]),
        chips,
      ]);

      layoutSection.appendChild(groupCard);
    });
    dynamicHost.appendChild(layoutSection);

    // Line grids
    const linesHost = el('div', { className: 'form-stack' }, [
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.lines')} (${draft.lines.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'form-add-line',
              text: `+ ${t('ui.designer.editor.addLine')}`,
              onClick: () => {
                draft.lines.push({ id: stableId('line'), label: 'Lines', table: '', refField: '', fields: [] });
                onChange();
                redrawDynamic();
              },
            })
          : null,
      ]),
    ]);
    draft.lines.forEach((ln, li) => {
      const lLbl = el('input', { type: 'text', className: 'input', disabled: readOnly, value: ln.label || '', onInput: () => { ln.label = lLbl.value; onChange(); } });
      const lTbl = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { ln.table = lTbl.value; onChange(); redrawDynamic(); },
      }, [
        el('option', { value: '', text: '— Line table —' }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.name, selected: tb.name === ln.table })),
      ]);
      const lineFields = tableFieldsFor(store.catalog, ln.table);
      const lRef = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { ln.refField = lRef.value; onChange(); },
      }, [
        el('option', { value: '', text: '— Reference field —' }),
        ...lineFields.map((fn) => el('option', { value: fn, text: fn, selected: fn === ln.refField })),
      ]);
      linesHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Label' }), lLbl]),
            el('div', { className: 'field' }, [el('label', { text: 'Line table' }), lTbl]),
            el('div', { className: 'field' }, [el('label', { text: 'Ref field' }), lRef]),
          ]),
          multiCheckGroup({
            title: 'Visible line columns',
            options: lineFields.filter((fn) => fn !== ln.refField),
            selected: ln.fields,
            readOnly,
            onChange: (vals) => { ln.fields = vals; onChange(); },
          }),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => { draft.lines.splice(li, 1); onChange(); redrawDynamic(); },
              })
            : null,
        ]),
      );
    });
    dynamicHost.appendChild(linesHost);

    // Actions
    const actionsHost = el('div', { className: 'form-stack' }, [
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.actions')} (${draft.actions.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'form-add-action',
              text: `+ ${t('ui.designer.editor.addAction')}`,
              onClick: () => {
                draft.actions.push({ id: stableId('act'), label: 'Action', type: 'function', action: '' });
                onChange();
                redrawDynamic();
              },
            })
          : null,
      ]),
    ]);
    draft.actions.forEach((act, ai) => {
      const aLbl = el('input', { type: 'text', className: 'input', disabled: readOnly, value: act.label || '', onInput: () => { act.label = aLbl.value; onChange(); } });
      const aType = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { act.type = aType.value; onChange(); },
      }, ['function', 'report', 'form'].map((tp) => el('option', { value: tp, text: tp, selected: tp === (act.type || 'function') })));
      const aTarget = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        placeholder: 'Target name',
        value: act.action || act.target || '',
        onInput: () => { act.action = aTarget.value.trim(); onChange(); },
      });
      actionsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Label' }), aLbl]),
            el('div', { className: 'field' }, [el('label', { text: 'Type' }), aType]),
            el('div', { className: 'field' }, [el('label', { text: 'Action / Target' }), aTarget]),
          ]),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => { draft.actions.splice(ai, 1); onChange(); redrawDynamic(); },
              })
            : null,
        ]),
      );
    });
    dynamicHost.appendChild(actionsHost);
  }

  redrawDynamic();
  root.appendChild(dynamicHost);
  return root;
}

// ============================================================================
// 5. MENU & MENU EXTENSION EDITOR
// ============================================================================
export function renderMenuEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-menuExtension' : 'editor-menu' });
  draft.items = Array.isArray(draft.items) ? draft.items : [];
  if (isExtension) {
    draft.itemOverrides = Array.isArray(draft.itemOverrides) ? draft.itemOverrides : [];
    draft.insertions = Array.isArray(draft.insertions) ? draft.insertions : [];
  }

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
    const inhHost = el('div', { className: 'form-stack', 'data-testid': 'menu-ext-inherited' });
    const collectItems = (list, layer, acc) => {
      for (const it of list || []) {
        if (it.id && !acc.some((x) => x.item.id === it.id)) acc.push({ item: it, layer });
        if (Array.isArray(it.items)) collectItems(it.items, layer, acc);
      }
    };
    const redrawInh = () => {
      clearNode(inhHost);
      const inhItems = [];
      for (const l of getInheritedLayers(chain, draft.name)) {
        collectItems(l.artifact?.items, l.layer, inhItems);
      }
      if (!inhItems.length) return;
      inhHost.appendChild(el('h3', { className: 'review-subheading', text: 'Inherited menu items & overrides' }));
      for (const { item, layer } of inhItems) {
        const ovIdx = draft.itemOverrides.findIndex((o) => o.targetId === item.id);
        const ov = ovIdx >= 0 ? draft.itemOverrides[ovIdx] : null;
        const upsertOv = (patch) => {
          const idx = draft.itemOverrides.findIndex((o) => o.targetId === item.id);
          if (idx >= 0) Object.assign(draft.itemOverrides[idx], patch);
          else draft.itemOverrides.push({ targetId: item.id, ...patch });
          onChange();
          redrawInh();
        };
        const lbl = el('input', {
          type: 'text',
          className: 'input',
          disabled: readOnly,
          value: ov?.label ?? item.label ?? '',
          onChange: () => upsertOv({ label: lbl.value }),
        });
        const vis = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: ov?.visible !== undefined ? Boolean(ov.visible) : item.visible !== false,
          onChange: () => upsertOv({ visible: vis.checked }),
        });
        inhHost.appendChild(
          el('div', { className: ov ? 'editor-row-card is-changed' : 'editor-row-card is-inherited' }, [
            el('div', { className: 'editor-row-head' }, [
              el('strong', { className: 'mono', text: item.id }),
              el('div', { className: 'tag-list' }, [
                tagBadge('inherited', layer),
                ov ? tagBadge('changed') : null,
                ov && !readOnly
                  ? el('button', {
                      type: 'button',
                      className: 'btn btn-quiet btn-sm',
                      text: t('ui.designer.resetOverride'),
                      onClick: () => { draft.itemOverrides.splice(ovIdx, 1); onChange(); redrawInh(); },
                    })
                  : null,
              ]),
            ]),
            el('div', { className: 'form-grid' }, [
              el('div', { className: 'field' }, [el('label', { text: 'Label override' }), lbl]),
              el('label', { className: 'checkbox-row' }, [vis, 'Visible']),
            ]),
          ]),
        );
      }
    };
    redrawInh();
    root.appendChild(inhHost);
  }

  const formNames = (store.catalog.forms || []).map((f) => f.name);
  const reportNames = (store.catalog.reports || []).map((r) => r.name);
  const funcNames = (store.catalog.functions || []).map((fn) => fn.name);

  const treeHost = el('div', { className: 'form-stack', 'data-testid': 'menu-items-editor' });

  function renderLevel(list, depth = 0) {
    const wrap = el('div', { className: depth > 0 ? 'menu-level is-nested' : 'menu-level' });
    list.forEach((item, idx) => {
      if (!item.id) item.id = stableId('menu');
      const curType = item.target?.type || (item.form ? 'form' : item.action ? 'function' : 'group');
      const curTarget = item.target?.name || item.form || item.action || '';

      const lblIn = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        placeholder: 'Menu label',
        value: item.label || '',
        'data-testid': `menu-item-label-${depth}-${idx}`,
        onInput: () => { item.label = lblIn.value; onChange(); },
      });
      const iconSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { item.icon = iconSel.value || undefined; onChange(); },
      }, [
        el('option', { value: '', text: '—' }),
        ...ICON_NAMES.map((ic) => el('option', { value: ic, text: ic, selected: ic === item.icon })),
      ]);
      const typeSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => {
          delete item.form;
          delete item.action;
          const nt = typeSel.value;
          item.target = nt === 'group' ? { type: 'group' } : { type: nt, name: '' };
          onChange();
          redrawTree();
        },
      }, ['group', 'form', 'function', 'report'].map((tp) =>
        el('option', { value: tp, text: tp, selected: tp === curType }),
      ));

      let targetField = null;
      if (curType !== 'group') {
        const pool = curType === 'form' ? formNames : curType === 'report' ? reportNames : funcNames;
        const tgtSel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => {
            item.target = { type: curType, name: tgtSel.value };
            onChange();
          },
        }, [
          el('option', { value: '', text: `— Select ${curType} —` }),
          ...pool.map((n) => el('option', { value: n, text: n, selected: n === curTarget })),
        ]);
        targetField = el('div', { className: 'field' }, [el('label', { text: `Target ${curType}` }), tgtSel]);
      }

      const visCb = el('input', {
        type: 'checkbox',
        disabled: readOnly,
        checked: item.visible !== false && item.hidden !== true,
        onChange: () => { item.visible = visCb.checked; delete item.hidden; onChange(); },
      });

      const card = el('div', { className: 'editor-row-card' }, [
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: 'Label' }), lblIn]),
          el('div', { className: 'field' }, [el('label', { text: 'Icon' }), iconSel]),
          el('div', { className: 'field' }, [el('label', { text: 'Target type' }), typeSel]),
          targetField,
        ]),
        el('div', { className: 'row-actions' }, [
          el('label', { className: 'checkbox-row' }, [visCb, 'Visible']),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-sm',
                text: `+ ${t('ui.designer.editor.addSubItem')}`,
                onClick: () => {
                  item.items = Array.isArray(item.items) ? item.items : [];
                  item.items.push({ id: stableId('menu'), label: 'Sub-item', icon: 'grid', visible: true, target: { type: 'group' } });
                  onChange();
                  redrawTree();
                },
              })
            : null,
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-sm',
                disabled: idx === 0,
                text: '↑',
                onClick: () => { [list[idx - 1], list[idx]] = [list[idx], list[idx - 1]]; onChange(); redrawTree(); },
              })
            : null,
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-sm',
                disabled: idx === list.length - 1,
                text: '↓',
                onClick: () => { [list[idx + 1], list[idx]] = [list[idx], list[idx + 1]]; onChange(); redrawTree(); },
              })
            : null,
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => { list.splice(idx, 1); onChange(); redrawTree(); },
              })
            : null,
        ]),
        Array.isArray(item.items) && item.items.length > 0 ? renderLevel(item.items, depth + 1) : null,
      ]);
      wrap.appendChild(card);
    });

    if (!readOnly) {
      wrap.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          'data-testid': depth === 0 ? 'menu-add-item' : null,
          text: `+ ${t('ui.designer.editor.addMenuItem')}`,
          onClick: () => {
            list.push({ id: stableId('menu'), label: 'New Item', icon: 'table', visible: true, target: { type: 'group' } });
            onChange();
            redrawTree();
          },
        }),
      );
    }
    return wrap;
  }

  function redrawTree() {
    clearNode(treeHost);
    treeHost.appendChild(el('strong', { text: t('ui.designer.editor.menuItems') }));
    treeHost.appendChild(renderLevel(draft.items, 0));
  }
  redrawTree();
  root.appendChild(treeHost);
  return root;
}

// ============================================================================
// 6. PRIVILEGE / DUTY / ROLE & THEIR EXTENSIONS
// ============================================================================
export function renderPrivilegeEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-privilegeExtension' : 'editor-privilege' });
  draft.tablePermissions = Array.isArray(draft.tablePermissions) ? draft.tablePermissions : [];
  draft.forms = Array.isArray(draft.forms) ? draft.forms : [];
  draft.functions = Array.isArray(draft.functions) ? draft.functions : [];
  draft.reports = Array.isArray(draft.reports) ? draft.reports : [];
  draft.views = Array.isArray(draft.views) ? draft.views : [];

  const inhForms = new Set();
  const inhFuncs = new Set();
  const inhReports = new Set();
  const inhViews = new Set();
  const inhPerms = [];

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
    for (const l of getInheritedLayers(chain, draft.name)) {
      const a = l.artifact || {};
      (a.forms || []).forEach((x) => inhForms.add(x));
      (a.functions || []).forEach((x) => inhFuncs.add(x));
      (a.reports || []).forEach((x) => inhReports.add(x));
      (a.views || []).forEach((x) => inhViews.add(x));
      (a.tablePermissions || []).forEach((p) => inhPerms.push({ perm: p, layer: l.layer }));
    }
    if (inhPerms.length > 0) {
      root.appendChild(
        el('div', { className: 'editor-row-card is-inherited' }, [
          el('strong', { text: 'Inherited table permissions' }),
          el('div', { className: 'tag-list' }, inhPerms.map(({ perm, layer }) =>
            el('span', {
              className: 'badge badge-info mono',
              text: `${layer}: ${perm.table} [${[perm.read ? 'R' : '', perm.create ? 'C' : '', perm.update ? 'U' : '', perm.delete ? 'D' : ''].filter(Boolean).join('') || 'none'}]`,
            }),
          )),
        ]),
      );
    }
  }

  const tables = (store.catalog.tables || []).map((tb) => tb.name);
  const permHost = el('div', { className: 'form-stack' });
  const redrawPerms = () => {
    clearNode(permHost);
    permHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.tablePerms')} (${draft.tablePermissions.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'priv-add-table-perm',
              text: `+ ${t('ui.designer.editor.addTablePerm')}`,
              onClick: () => {
                draft.tablePermissions.push({ table: tables[0] || '', read: true, create: false, update: false, delete: false });
                onChange();
                redrawPerms();
              },
            })
          : null,
      ]),
    );
    draft.tablePermissions.forEach((tp, idx) => {
      const tSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { tp.table = tSel.value; onChange(); },
      }, [
        el('option', { value: '', text: '— Select table —' }),
        ...tables.map((n) => el('option', { value: n, text: n, selected: n === tp.table })),
      ]);
      const mkCb = (prop, lbl) => {
        const cb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: Boolean(tp[prop]),
          onChange: () => { tp[prop] = cb.checked; onChange(); },
        });
        return el('label', { className: 'checkbox-row' }, [cb, lbl]);
      };
      permHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Table' }), tSel]),
            el('div', { className: 'tag-list' }, [
              mkCb('read', 'Read'),
              mkCb('create', 'Create'),
              mkCb('update', 'Update'),
              mkCb('delete', 'Delete'),
            ]),
          ]),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => { draft.tablePermissions.splice(idx, 1); onChange(); redrawPerms(); },
              })
            : null,
        ]),
      );
    });
  };
  redrawPerms();
  root.appendChild(permHost);

  root.appendChild(
    multiCheckGroup({
      title: 'Forms',
      options: (store.catalog.forms || []).map((f) => f.name),
      selected: draft.forms,
      inheritedSet: inhForms,
      readOnly,
      onChange: (vals) => { draft.forms = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: 'Functions',
      options: (store.catalog.functions || []).map((f) => f.name),
      selected: draft.functions,
      inheritedSet: inhFuncs,
      readOnly,
      onChange: (vals) => { draft.functions = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: 'Reports',
      options: (store.catalog.reports || []).map((r) => r.name),
      selected: draft.reports,
      inheritedSet: inhReports,
      readOnly,
      onChange: (vals) => { draft.reports = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: 'Views',
      options: (store.catalog.views || []).map((v) => v.name),
      selected: draft.views,
      inheritedSet: inhViews,
      readOnly,
      onChange: (vals) => { draft.views = vals; onChange(); },
    }),
  );

  return root;
}

export function renderDutyEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-dutyExtension' : 'editor-duty' });
  draft.privileges = Array.isArray(draft.privileges) ? draft.privileges : [];
  const inhPrivs = new Set();
  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
    for (const l of getInheritedLayers(chain, draft.name)) {
      (l.artifact?.privileges || []).forEach((p) => inhPrivs.add(p));
    }
  }
  root.appendChild(
    multiCheckGroup({
      title: 'Privileges',
      options: (store.catalog.privileges || []).map((p) => ({ value: p.name, label: `${p.label || p.name} (${p.name})` })),
      selected: draft.privileges,
      inheritedSet: inhPrivs,
      readOnly,
      testIdPrefix: 'duty-priv',
      onChange: (vals) => { draft.privileges = vals; onChange(); },
    }),
  );
  return root;
}

export function renderRoleEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-roleExtension' : 'editor-role' });
  draft.duties = Array.isArray(draft.duties) ? draft.duties : [];
  draft.privileges = Array.isArray(draft.privileges) ? draft.privileges : [];
  const inhDuties = new Set();
  const inhPrivs = new Set();
  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
    for (const l of getInheritedLayers(chain, draft.name)) {
      (l.artifact?.duties || []).forEach((d) => inhDuties.add(d));
      (l.artifact?.privileges || []).forEach((p) => inhPrivs.add(p));
    }
  }
  root.appendChild(
    multiCheckGroup({
      title: 'Duties',
      options: (store.catalog.duties || []).map((d) => ({ value: d.name, label: `${d.label || d.name} (${d.name})` })),
      selected: draft.duties,
      inheritedSet: inhDuties,
      readOnly,
      testIdPrefix: 'role-duty',
      onChange: (vals) => { draft.duties = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: 'Direct privileges',
      options: (store.catalog.privileges || []).map((p) => ({ value: p.name, label: `${p.label || p.name} (${p.name})` })),
      selected: draft.privileges,
      inheritedSet: inhPrivs,
      readOnly,
      testIdPrefix: 'role-priv',
      onChange: (vals) => { draft.privileges = vals; onChange(); },
    }),
  );
  return root;
}
