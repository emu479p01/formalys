/**
 * Purpose-built plain-language Designer editors for:
 *   app, table, tableExtension, enum, enumExtension, form, formExtension
 *   (with live page preview + visual layout drag-and-drop & keyboard moves),
 *   menu, menuExtension (with inherited tree + deep folder insertions),
 *   privilege, duty, role, privilegeExtension, dutyExtension, roleExtension.
 *
 * Implements:
 *  - C1: 100% localized (zero hardcoded visible strings)
 *  - C2: Human labels first, technical names secondary in small text, no raw grp-... IDs
 *  - C3: "Show system fields" toggle hiding id/createdAt/createdBy/modifiedAt/modifiedBy by default
 *  - C4: Live Form preview rendering page sections, field labels, list view, actions & lines
 *  - C9: Label-first field editing with automatic camelCase technical name suggestion
 *  - P12 #3: Form actions match schema (`function` | `report` | `picker` with picker table/columns)
 *  - P12 #4: Form-extension list/filter fields mark inherited fields disabled & never duplicate them
 *  - P12 #11: Form-extension overrides cover groups, actions, lines, AND charts
 *  - P12 #12: Menu-extension shows inherited tree, honors `hidden`, and edits deep `insertions`
 */

import { el, clearNode } from '../core/dom.js';
import { t, getLocale, supportedLocales, localeDisplayName } from '../core/i18n.js';
import { formatRealLocale, realDecimals } from '../work/format.js';
import { renderFormLayout, renderListLayout } from '../work/formRenderer.js';
import {
  LAYERS,
  ICON_NAMES,
  FIELD_TYPES,
  ON_DELETE_ACTIONS,
  SYSTEM_FIELDS,
  stableId,
  suggestFieldNameFromLabel,
  createRenderDraft,
} from './model.js';

function tagBadge(kind, layer) {
  if (kind === 'inherited') {
    return el('span', { className: 'badge badge-info', text: t('ui.designer.inheritedTag', { layer: layer || 'SYS' }) });
  }
  if (kind === 'changed') {
    return el('span', { className: 'badge badge-warning', text: t('ui.designer.changedTag') });
  }
  return el('span', { className: 'badge badge-success', text: t('ui.designer.ownTag', { layer: layer || 'DEV' }) });
}

function getInheritedLayers(chain, currentName) {
  if (!chain || !Array.isArray(chain.layers)) return [];
  const idx = currentName ? chain.layers.findIndex((l) => l.artifactName === currentName) : -1;
  return idx >= 0 ? chain.layers.slice(0, idx) : chain.layers;
}

function renderChainSummary(chain) {
  if (!chain || !Array.isArray(chain.layers) || chain.layers.length === 0) return null;
  return el('div', { className: 'chain-strip', 'data-testid': 'customization-chain' }, [
    el('span', { className: 'muted-text', text: `${t('ui.designer.customizationChain')}: ` }),
    ...chain.layers.map((l) =>
      el('span', {
        className: l.editable ? 'badge badge-success' : 'badge badge-info',
        text: `${l.layer}: ${l.artifact?.label || l.artifactName}`,
      }),
    ),
  ]);
}

function fieldTypeLabel(ft) {
  return t(`ui.designer.editor.type.${ft}`);
}

function onDeleteLabel(action) {
  return t(`ui.designer.editor.onDelete.${action}`);
}

/**
 * Returns rich field metadata for a table, with human labels first.
 * System fields are hidden unless `showSystem` is true OR already referenced in `alwaysInclude`.
 */
function buildTableFieldOptions(catalog, tableName, { showSystem = false, alwaysInclude = [] } = {}) {
  const tbl = (catalog.tables || []).find((x) => x.name === tableName);
  const keepSet = new Set(alwaysInclude || []);
  const custom = Array.isArray(tbl?.fields)
    ? tbl.fields.map((f) => ({
        value: f.name,
        label: f.label || f.name,
        technicalName: f.name,
        field: f,
        isSystem: false,
      }))
    : [];
  const customNames = new Set(custom.map((c) => c.value));
  const sys = SYSTEM_FIELDS
    .filter((sf) => !customNames.has(sf) && (showSystem || keepSet.has(sf)))
    .map((sf) => ({
      value: sf,
      label: sf,
      technicalName: sf,
      field: { name: sf, label: sf, type: sf === 'id' ? 'int' : 'string', readOnly: true },
      isSystem: true,
    }));
  return [...custom, ...sys];
}

function fieldDisplayLabel(fieldMap, fieldName) {
  const info = fieldMap.get(fieldName);
  return info?.label || fieldName;
}

/**
 * "Decimal places" of a `real` field: `emptyLabel` (the property is absent) or 0 to 30,
 * with how 1234.5 then shows.
 */
function decimalsControl({ value, emptyLabel, readOnly, testId, onChange }) {
  const chosen = realDecimals({ decimals: value });
  const select = el('select', {
    id: testId,
    className: 'select',
    disabled: readOnly,
    'aria-describedby': `${testId}-help`,
    'data-testid': testId,
    onChange: () => onChange(select.value === '' ? undefined : Number(select.value)),
  }, [
    el('option', { value: '', text: emptyLabel, selected: chosen === null }),
    ...Array.from({ length: 31 }, (_, n) => el('option', { value: String(n), text: String(n), selected: n === chosen })),
  ]);
  select.value = chosen === null ? '' : String(chosen);
  return el('div', { className: 'field designer-decimals' }, [
    el('label', { for: testId, text: t('ui.designer.editor.decimals') }),
    select,
    el('p', {
      className: 'designer-decimals-example mono',
      'data-testid': `${testId}-example`,
      text: t('ui.designer.editor.decimalsExample', { value: formatRealLocale('1234.5', getLocale(), chosen) }),
    }),
    el('p', { id: `${testId}-help`, className: 'field-hint', text: t('ui.designer.editor.decimalsHelp') }),
  ]);
}

/** Draws again and puts focus back on the control with the same test id. */
function keepFocus(host, redraw) {
  const testId = host.contains(document.activeElement) ? document.activeElement.getAttribute('data-testid') : null;
  redraw();
  if (testId) host.querySelector(`[data-testid="${testId}"]`)?.focus();
}

/**
 * Ordered field picker showing human labels, preserving exact order, and keeping
 * unknown fields visible with a warning badge instead of dropping them (P12 #13).
 */
export function renderOrderedFieldPicker({
  values,
  options = [],
  readOnly = false,
  testId = '',
  onChange,
  onMutate,
}) {
  const list = Array.isArray(values) ? values : [];
  const optionMap = new Map(options.map((o) => [o.value, o]));
  const wrap = el('div', {
    className: 'ordered-field-picker',
    'data-testid': testId || undefined,
  });

  const redraw = () => {
    clearNode(wrap);
    if (list.length === 0) {
      wrap.appendChild(el('p', { className: 'muted-text', text: t('ui.designer.editor.noFieldsSelected') }));
    } else {
      const rows = el('div', { className: 'ordered-field-list' });
      list.forEach((val, idx) => {
        const opt = optionMap.get(val);
        const isUnknown = !opt;
        const row = el('div', {
          className: isUnknown ? 'ordered-field-row is-unknown' : 'ordered-field-row',
          'data-testid': testId ? `${testId}-row-${idx}` : undefined,
        }, [
          el('span', { className: 'ordered-field-label', text: opt ? opt.label : val }),
          isUnknown
            ? el('span', {
                className: 'badge badge-warning',
                'data-testid': testId ? `${testId}-unknown-${idx}` : undefined,
                text: t('ui.designer.editor.unknownField'),
              })
            : null,
          !readOnly
            ? el('div', { className: 'row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: idx === 0,
                  'aria-label': t('ui.designer.editor.moveUp'),
                  text: '↑',
                  onClick: () => {
                    const next = [...list];
                    [next[idx - 1], next[idx]] = [next[idx], next[idx - 1]];
                    list.splice(0, list.length, ...next);
                    onChange(next);
                    if (onMutate) onMutate();
                    redraw();
                  },
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: idx === list.length - 1,
                  'aria-label': t('ui.designer.editor.moveDown'),
                  text: '↓',
                  onClick: () => {
                    const next = [...list];
                    [next[idx], next[idx + 1]] = [next[idx + 1], next[idx]];
                    list.splice(0, list.length, ...next);
                    onChange(next);
                    if (onMutate) onMutate();
                    redraw();
                  },
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  text: t('ui.designer.editor.remove'),
                  onClick: () => {
                    const next = list.filter((_, j) => j !== idx);
                    list.splice(0, list.length, ...next);
                    onChange(next);
                    if (onMutate) onMutate();
                    redraw();
                  },
                }),
              ])
            : null,
        ]);
        rows.appendChild(row);
      });
      wrap.appendChild(rows);
    }

    if (!readOnly) {
      const selectedSet = new Set(list);
      const available = options.filter((o) => !selectedSet.has(o.value));
      const addSel = el('select', {
        className: 'select',
        'data-testid': testId ? `${testId}-select` : undefined,
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectField') }),
        ...available.map((o) => el('option', { value: o.value, text: o.label })),
      ]);
      const addBtn = el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': testId ? `${testId}-add` : undefined,
        text: `+ ${t('ui.designer.editor.addFieldToList')}`,
        onClick: () => {
          const v = addSel.value;
          if (!v || list.includes(v)) return;
          const next = [...list, v];
          list.push(v);
          onChange(next);
          if (onMutate) onMutate();
          redraw();
        },
      });
      wrap.appendChild(el('div', { className: 'row-actions ordered-field-add-row' }, [addSel, addBtn]));
    }
  };

  redraw();
  return wrap;
}

function multiCheckGroup({ title, options, selected, inheritedSet = new Set(), readOnly, testIdPrefix, onChange }) {
  const selSet = new Set((selected || []).filter((v) => !inheritedSet.has(v)));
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
    const tech = typeof opt === 'object' && opt.technicalName && opt.technicalName !== lbl ? opt.technicalName : '';
    const isInherited = inheritedSet.has(val);
    const cb = el('input', {
      type: 'checkbox',
      checked: selSet.has(val) || isInherited,
      disabled: readOnly || isInherited,
      'data-testid': testIdPrefix ? `${testIdPrefix}-${val}` : null,
      onChange: () => {
        if (isInherited) return;
        if (cb.checked) selSet.add(val);
        else selSet.delete(val);
        onChange([...selSet]);
      },
    });
    list.appendChild(
      el('label', { className: isInherited ? 'checkbox-pill is-inherited' : 'checkbox-pill' }, [
        cb,
        el('span', { className: 'pill-label-stack' }, [
          el('span', { text: lbl }),
          tech ? el('span', { className: 'tech-sub mono', text: tech }) : null,
        ]),
        isInherited ? el('span', { className: 'badge badge-info', text: t('ui.designer.baseTag') }) : null,
      ]),
    );
  }
  box.appendChild(list);
  return box;
}

// ============================================================================
// 1. APP EDITOR
// ============================================================================
export function renderAppEditor({ draft: rawDraft, store, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['models', 'dependsOn'] });
  const root = el('div', { className: 'form-stack', 'data-testid': 'editor-app' });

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
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.icon') }), iconSel]),
    ]),
  );

  // Dependencies on other apps
  const otherApps = store.apps
    .filter((a) => a.name !== draft.name && a.name !== 'system')
    .map((a) => ({ value: a.name, label: a.label || a.name, technicalName: a.name }));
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
        el('strong', { text: t('ui.designer.modelsHeading', { count: draft.models.length }) }),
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
      const mLabel = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        placeholder: t('ui.designer.modelLabelPlaceholder'),
        value: m.label || '',
        onInput: () => { m.label = mLabel.value; onChange(); },
      });
      const mName = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        placeholder: t('ui.designer.modelNamePlaceholder'),
        value: m.name || '',
        onInput: () => { m.name = mName.value.trim(); onChange(); },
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

      modelsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.modelLabel') }), mLabel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.modelName') }), mName]),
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
        ]),
      );
    });
  };
  redrawModels();
  root.appendChild(modelsHost);
  return root;
}

// ============================================================================
// 2. TABLE & TABLE EXTENSION EDITOR
// ============================================================================
export function renderTableEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['fields', 'indexes', 'fieldOverrides'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-tableExtension' : 'editor-table' });

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
  }

  // Title field (base table only)
  const titleHost = el('div', { className: 'field' });
  const redrawTitle = () => {
    if (isExtension) return;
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
        el('option', {
          value: f.name,
          text: f.label ? `${f.label} (${f.name})` : f.name,
          selected: f.name === draft.titleField,
        }),
      ),
    ]);
    titleHost.appendChild(el('label', { text: t('ui.designer.editor.titleField') }));
    titleHost.appendChild(sel);
  };
  if (!isExtension) {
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

      inheritedHost.appendChild(el('h3', { className: 'review-subheading', text: t('ui.designer.editor.inheritedFields') }));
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
        // Absent means as in the original; an override that says nothing else is dropped.
        const setDecimals = (decimals) => {
          const idx = draft.fieldOverrides.findIndex((o) => o.field === field.name);
          if (decimals !== undefined) {
            upsertOverride({ decimals });
          } else if (idx >= 0) {
            delete draft.fieldOverrides[idx].decimals;
            if (Object.keys(draft.fieldOverrides[idx]).length === 1) draft.fieldOverrides.splice(idx, 1);
            onChange();
            redrawInherited();
          }
        };

        const roCb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: effectiveReadOnly,
          onChange: () => upsertOverride({ readOnly: roCb.checked }),
        });

        inheritedHost.appendChild(
          el('div', { className: override ? 'editor-row-card is-changed' : 'editor-row-card is-inherited' }, [
            el('div', { className: 'editor-row-head' }, [
              el('div', { className: 'item-heading-stack' }, [
                el('strong', { text: field.label || field.name }),
                el('span', { className: 'tech-sub mono', text: `${field.name} · ${fieldTypeLabel(field.type)}` }),
              ]),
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
              el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.labelOverride') }), lblInput]),
              el('label', { className: 'checkbox-row' }, [roCb, t('ui.designer.editor.readOnlyOverride')]),
              field.type === 'real'
                ? decimalsControl({
                    value: override?.decimals,
                    emptyLabel: t('ui.designer.editor.decimalsInherit'),
                    readOnly,
                    testId: `field-override-decimals-${field.name}`,
                    onChange: (next) => keepFocus(inheritedHost, () => setDecimals(next)),
                  })
                : null,
            ]),
          ]),
        );
      }
    };
    redrawInherited();
    root.appendChild(inheritedHost);
  }

  // Own fields (label first + auto-suggest technical name, C9)
  const fieldsHost = el('div', { className: 'form-stack', 'data-testid': 'table-fields-editor' });
  const enums = store.catalog.enums || [];
  const tables = store.catalog.tables || [];
  const manualFieldNames = new WeakSet();
  // The field whose properties the side panel holds.
  let selected = 0;

  const fieldRules = (field) => [
    field.mandatory ? t('ui.designer.editor.mandatory') : null,
    field.readOnly ? t('ui.designer.editor.readOnly') : null,
    field.multiline ? t('ui.designer.editor.multiline') : null,
    field.encrypted ? t('ui.designer.editor.encrypted') : null,
  ].filter(Boolean).join(', ');

  const fieldDecimals = (field) => {
    if (field.type !== 'real') return '';
    const n = realDecimals(field);
    return n === null ? t('ui.designer.editor.decimalsAutoShort') : String(n);
  };

  // Puts what the panel holds into the selected field's line of the list.
  let syncRow = () => {};

  const selectField = (idx) => {
    selected = idx;
    redrawFields();
    fieldsHost.querySelector(`[data-testid="table-field-row-${idx}"]`)?.focus();
    fieldsHost.querySelector('[data-testid="table-field-panel"]')?.scrollIntoView?.({ block: 'nearest' });
  };

  const fieldList = () => el('div', { className: 'table-scroll designer-field-list' }, [
    el('table', { className: 'data-table' }, [
      el('thead', null, el('tr', null, [
        el('th', { text: t('ui.designer.editor.colField') }),
        el('th', { text: t('ui.designer.editor.fieldType') }),
        el('th', { text: t('ui.designer.editor.colRules') }),
        el('th', { className: 'col-num', text: t('ui.designer.editor.colDecimals') }),
      ])),
      el('tbody', null, draft.fields.map((field, idx) => {
        const current = idx === selected;
        const label = el('strong', { text: field.label || field.name || `#${idx + 1}` });
        const name = el('span', { className: 'tech-sub mono', text: field.name || '' });
        const rules = el('td', { text: fieldRules(field) || '—' });
        if (current) {
          syncRow = () => {
            label.textContent = field.label || field.name || `#${idx + 1}`;
            name.textContent = field.name || '';
            rules.textContent = fieldRules(field) || '—';
          };
        }
        return el('tr', { className: current ? 'is-selected' : null, onClick: () => { if (selected !== idx) selectField(idx); } }, [
          el('td', null, el('button', {
            type: 'button',
            className: 'designer-field-select',
            'aria-pressed': String(current),
            'data-testid': `table-field-row-${idx}`,
          }, [label, name])),
          el('td', { text: fieldTypeLabel(field.type) }),
          rules,
          el('td', { className: 'col-num', text: fieldDecimals(field) }),
        ]);
      })),
    ]),
  ]);

  const redrawFields = () => {
    clearNode(fieldsHost);
    selected = Math.max(0, Math.min(selected, draft.fields.length - 1));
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
                selected = draft.fields.length - 1;
                onChange();
                redrawFields();
                redrawTitle();
              },
            })
          : null,
      ]),
    );

    const drawPanel = (field, idx) => {
      const fName = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        placeholder: t('ui.designer.wizard.fieldNamePlaceholder'),
        value: field.name || '',
        'data-testid': `table-field-name-${idx}`,
        onInput: () => {
          manualFieldNames.add(field);
          field.name = fName.value.trim();
          syncRow();
          onChange();
          redrawTitle();
        },
      });
      const fLabel = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        placeholder: t('ui.designer.wizard.fieldLabelPlaceholder'),
        value: field.label || '',
        'data-testid': `table-field-label-${idx}`,
        onInput: () => {
          field.label = fLabel.value;
          if (!manualFieldNames.has(field) && /^field\d+$/.test(field.name || '')) {
            const suggested = suggestFieldNameFromLabel(fLabel.value);
            if (suggested) {
              field.name = suggested;
              fName.value = suggested;
            }
          }
          syncRow();
          onChange();
          redrawTitle();
        },
      });
      const fType = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': `table-field-type-${idx}`,
        onChange: () => {
          field.type = fType.value;
          if (field.type === 'enum') {
            field.mandatory = false;
            field.enumName = field.enumName || enums[0]?.name || '';
          } else {
            delete field.enumName;
          }
          if (field.type === 'reference') {
            field.reference = field.reference || { table: tables[0]?.name || '', onDelete: 'restrict' };
          } else {
            delete field.reference;
          }
          if (field.type !== 'string') {
            delete field.multiline;
            delete field.encrypted;
            delete field.maxLength;
          }
          if (field.type !== 'real') delete field.decimals;
          onChange();
          keepFocus(fieldsHost, redrawFields);
        },
      }, FIELD_TYPES.map((ft) => el('option', { value: ft, text: fieldTypeLabel(ft), selected: ft === field.type })));

      const mandCb = el('input', {
        type: 'checkbox',
        'data-testid': `table-field-required-${idx}`,
        disabled: readOnly || field.type === 'enum' || Boolean(field.readOnly),
        checked: Boolean(field.mandatory),
        onChange: () => { field.mandatory = mandCb.checked; syncRow(); onChange(); },
      });
      const roCb = el('input', {
        type: 'checkbox',
        'data-testid': `table-field-readonly-${idx}`,
        disabled: readOnly,
        checked: Boolean(field.readOnly),
        onChange: () => {
          field.readOnly = roCb.checked;
          if (field.readOnly) field.mandatory = false;
          onChange();
          keepFocus(fieldsHost, redrawFields);
        },
      });
      const multiCb = field.type === 'string'
        ? el('input', {
            type: 'checkbox',
            disabled: readOnly,
            checked: Boolean(field.multiline),
            onChange: () => { field.multiline = multiCb.checked; syncRow(); onChange(); },
          })
        : null;
      const encCb = field.type === 'string'
        ? el('input', {
            type: 'checkbox',
            'data-testid': `table-field-encrypted-${idx}`,
            disabled: readOnly,
            checked: Boolean(field.encrypted),
            onChange: () => {
              field.encrypted = encCb.checked;
              if (field.encrypted) delete field.default;
              onChange();
              keepFocus(fieldsHost, redrawFields);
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
          el('option', { value: '', text: t('ui.designer.editor.selectChoiceList') }),
          ...enums.map((en) => el('option', { value: en.name, text: en.label ? `${en.label} (${en.name})` : en.name, selected: en.name === field.enumName })),
        ]);
        extraNodes.push(el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.choiceList') }), enumSel]));
      }
      if (field.type === 'reference') {
        field.reference = field.reference || { table: '', onDelete: 'restrict' };
        const refTbl = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => { field.reference.table = refTbl.value; onChange(); },
        }, [
          el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
          ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === field.reference.table })),
        ]);
        const onDel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => { field.reference.onDelete = onDel.value; onChange(); },
        }, ON_DELETE_ACTIONS.map((a) =>
          el('option', { value: a, text: onDeleteLabel(a), selected: a === (field.reference.onDelete || 'restrict') }),
        ));
        extraNodes.push(
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.refTable') }), refTbl]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.onDelete') }), onDel]),
        );
      }
      if (field.type === 'real') {
        extraNodes.push(decimalsControl({
          value: field.decimals,
          emptyLabel: t('ui.designer.editor.decimalsAuto'),
          readOnly,
          testId: `table-field-decimals-${idx}`,
          onChange: (next) => {
            if (next === undefined) delete field.decimals;
            else field.decimals = next;
            onChange();
            keepFocus(fieldsHost, redrawFields);
          },
        }));
      }
      if (field.type === 'string') {
        const maxLen = el('input', {
          type: 'number',
          className: 'input',
          disabled: readOnly,
          placeholder: t('ui.designer.editor.maxLength'),
          value: field.maxLength ?? '',
          onInput: () => { field.maxLength = maxLen.value ? Number(maxLen.value) : undefined; onChange(); },
        });
        extraNodes.push(el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.maxLength') }), maxLen]));
      }

      return el('section', {
        className: 'designer-field-panel',
        'aria-label': t('ui.designer.editor.fieldProperties'),
        'data-testid': 'table-field-panel',
      }, [
          el('div', { className: 'editor-row-head' }, [
            el('h3', { className: 'section-mini-title', text: t('ui.designer.editor.fieldProperties') }),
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
                      fieldsHost.querySelector(`[data-testid="table-field-row-${selected}"]`)?.focus();
                      redrawTitle();
                    },
                  })
                : null,
            ]),
          ]),
          el('div', { className: 'form-stack designer-field-props' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.fieldLabel') }), fLabel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.fieldName') }), fName]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.fieldType') }), fType]),
            ...extraNodes,
          ]),
          el('div', { className: 'checkbox-group' }, [
            el('label', { className: 'checkbox-row' }, [mandCb, t('ui.designer.editor.mandatory')]),
            el('label', { className: 'checkbox-row' }, [roCb, t('ui.designer.editor.readOnly')]),
            multiCb ? el('label', { className: 'checkbox-row' }, [multiCb, t('ui.designer.editor.multiline')]) : null,
            encCb ? el('label', { className: 'checkbox-row' }, [encCb, t('ui.designer.editor.encrypted')]) : null,
          ]),
      ]);
    };

    if (draft.fields.length > 0) {
      fieldsHost.appendChild(
        el('div', { className: 'designer-field-split' }, [fieldList(), drawPanel(draft.fields[selected], selected)]),
      );
    }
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
      const tableFieldOptions = (draft.fields || [])
        .filter((f) => f && f.name)
        .map((f) => ({ value: f.name, label: f.label || f.name, technicalName: f.name }));
      if (!Array.isArray(indexObj.fields)) indexObj.fields = [];
      const iFields = renderOrderedFieldPicker({
        values: [...indexObj.fields],
        options: tableFieldOptions,
        readOnly,
        testId: `table-index-fields-${i}`,
        onChange: (next) => {
          indexObj.fields = next;
        },
        onMutate: onChange,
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
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.indexName') }), iName]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.indexFields') }), iFields]),
          ]),
          el('div', { className: 'row-actions' }, [
            el('label', { className: 'checkbox-row' }, [iUnique, t('ui.designer.editor.unique')]),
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
export function renderEnumEditor({ draft: rawDraft, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['values', 'valueOverrides'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-enumExtension' : 'editor-enum' });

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
      inhHost.appendChild(el('h3', { className: 'review-subheading', text: t('ui.designer.editor.inheritedValues') }));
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
              el('div', { className: 'item-heading-stack' }, [
                el('strong', { text: val.label || val.name }),
                el('span', { className: 'tech-sub mono', text: `${val.name} = ${val.value}` }),
              ]),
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
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.labelOverride') }), lbl]),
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
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), lIn]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.technicalName') }), nIn]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.numericValue') }), vIn]),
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
// 4. FORM & FORM EXTENSION EDITOR (with Live Preview C4 + P12 #3, #4, #11)
// ============================================================================
function renderFormPreviewPanel({ draft, tableName, fieldMap, catalog, previewMode, onChangeMode }) {
  const panel = el('aside', {
    className: 'form-live-preview',
    'data-testid': 'form-live-preview',
    'aria-label': t('ui.designer.preview.title'),
  });

  const modeTabs = el('div', { className: 'preview-mode-bar' }, [
    el('button', {
      type: 'button',
      className: previewMode === 'record' ? 'btn btn-primary btn-sm' : 'btn btn-sm',
      'data-testid': 'preview-mode-record',
      text: t('ui.designer.preview.recordTab'),
      onClick: () => onChangeMode('record'),
    }),
    el('button', {
      type: 'button',
      className: previewMode === 'list' ? 'btn btn-primary btn-sm' : 'btn btn-sm',
      'data-testid': 'preview-mode-list',
      text: t('ui.designer.preview.listTab'),
      onClick: () => onChangeMode('list'),
    }),
  ]);

  panel.appendChild(
    el('div', { className: 'preview-header' }, [
      el('div', null, [
        el('h3', { className: 'preview-title', text: t('ui.designer.preview.title') }),
        el('p', { className: 'field-hint', text: t('ui.designer.preview.subtitle') }),
      ]),
      modeTabs,
    ]),
  );

  if (!tableName) {
    panel.appendChild(el('p', { className: 'muted-text', text: t('ui.designer.preview.noTable') }));
    return panel;
  }

  const screen = el('div', { className: 'preview-screen' });
  const pageTitle = draft.label || draft.name || t('ui.designer.kind.form');

  // Action bar
  const actionButtons = [
    el('span', { className: 'preview-btn preview-btn-primary', text: previewMode === 'list' ? t('ui.designer.preview.newRecordBtn') : t('ui.designer.preview.saveRecordBtn') }),
    ...(draft.actions || []).filter((a) => !a.hidden).map((a) =>
      el('span', { className: 'preview-btn', text: a.label || a.action || a.target || t('ui.designer.editor.elementKind.action') }),
    ),
  ];

  screen.appendChild(
    el('div', { className: 'preview-screen-head' }, [
      el('strong', { className: 'preview-page-heading', text: pageTitle }),
      el('div', { className: 'preview-btn-row' }, actionButtons),
    ]),
  );

  const tableDef = {
    name: tableName,
    fields: [...fieldMap.values()].map((entry) => entry.field),
  };

  if (previewMode === 'list') {
    const filterFields = draft.filterFields || [];
    if (filterFields.length > 0) {
      screen.appendChild(
        el('div', { className: 'preview-filter-bar' }, filterFields.map((fn) =>
          el('span', {
            className: 'preview-filter-chip',
            text: t('ui.designer.preview.filterPlaceholder', { label: fieldDisplayLabel(fieldMap, fn) }),
          }),
        )),
      );
    }

    screen.appendChild(
      renderListLayout({
        form: draft,
        table: tableDef,
        enums: catalog?.enums || [],
        preview: true,
      }),
    );
  } else {
    screen.appendChild(
      renderFormLayout({
        form: draft,
        table: tableDef,
        enums: catalog?.enums || [],
        preview: true,
        linesRenderer: () => {
          const lines = draft.lines || [];
          if (lines.length === 0) return null;
          const wrap = el('div', { className: 'preview-lines-wrap' });
          for (const ln of lines) {
            const lnOpts = buildTableFieldOptions(catalog, ln.table, { showSystem: false });
            const lnMap = new Map(lnOpts.map((o) => [o.value, o]));
            const cols = (ln.fields || []).length ? ln.fields : lnOpts.slice(0, 3).map((o) => o.value);
            wrap.appendChild(
              el('div', { className: 'preview-section-card' }, [
                el('div', { className: 'preview-section-title', text: ln.label || ln.table || t('ui.designer.editor.elementKind.line') }),
                cols.length
                  ? el('div', { className: 'table-scroll' }, [
                      el('table', { className: 'data-table preview-table' }, [
                        el('thead', null, el('tr', null, cols.map((c) => el('th', { text: fieldDisplayLabel(lnMap, c) })))),
                        el('tbody', null, el('tr', null, cols.map(() => el('td', { className: 'muted-text', text: '—' })))),
                      ]),
                    ])
                  : el('p', { className: 'muted-text', text: t('ui.common.none') }),
              ]),
            );
          }
          return wrap;
        },
      }),
    );
  }

  panel.appendChild(screen);
  return panel;
}

export function renderFormEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, {
    arrays: ['listFields', 'filterFields', 'groups', 'lines', 'actions', 'charts', 'elementOverrides', 'lineOverrides'],
  });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-formExtension' : 'editor-form' });

  const tables = store.catalog.tables || [];
  const functions = store.catalog.functions || [];
  const reports = store.catalog.reports || [];
  const chartsCatalog = store.catalog.charts || [];
  const privilegesCatalog = store.catalog.privileges || [];

  let showSystemFields = false;
  let previewMode = 'record';

  const resolveBaseTable = () => {
    if (!isExtension) return draft.table || '';
    const baseForm = (store.catalog.forms || []).find((f) => f.name === draft.form);
    return baseForm?.table || chain?.effective?.table || '';
  };

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
  }

  const dynamicHost = el('div', { className: 'form-stack' });
  const previewHost = el('div', { className: 'form-preview-col' });

  // Phone-friendly Preview action right near the top of the Design tab
  root.appendChild(
    el('div', { className: 'row-actions form-preview-jump-bar' }, [
      el('button', {
        type: 'button',
        className: 'btn btn-sm',
        'data-testid': 'form-jump-preview',
        text: t('ui.designer.preview.title'),
        onClick: () => {
          if (typeof previewHost.scrollIntoView === 'function') {
            previewHost.scrollIntoView({ behavior: 'smooth', block: 'start' });
          }
        },
      }),
    ]),
  );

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
      el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
      ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === draft.table })),
    ]);
    root.appendChild(el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.tableRequired') }), tblSel]));
  }

  let dragPayload = null;

  function redrawPreview() {
    clearNode(previewHost);
    const tableName = resolveBaseTable();
    const allOpts = buildTableFieldOptions(store.catalog, tableName, { showSystem: true });
    const fieldMap = new Map(allOpts.map((o) => [o.value, o]));
    previewHost.appendChild(
      renderFormPreviewPanel({
        draft,
        tableName,
        fieldMap,
        catalog: store.catalog,
        previewMode,
        onChangeMode: (m) => {
          previewMode = m;
          redrawPreview();
        },
      }),
    );
  }

  function redrawDynamic() {
    clearNode(dynamicHost);
    const tableName = resolveBaseTable();
    const usedFields = [
      ...(draft.listFields || []),
      ...(draft.filterFields || []),
      ...(draft.groups || []).flatMap((g) => g.fields || []),
    ];
    const fieldOptions = buildTableFieldOptions(store.catalog, tableName, {
      showSystem: showSystemFields,
      alwaysInclude: usedFields,
    });
    const fieldMap = new Map(
      buildTableFieldOptions(store.catalog, tableName, { showSystem: true }).map((o) => [o.value, o]),
    );

    // P12 #4: Inherited list & filter fields on formExtension are marked inherited & disabled
    const inhListFields = new Set();
    const inhFilterFields = new Set();
    if (isExtension && chain) {
      for (const l of getInheritedLayers(chain, draft.name)) {
        (l.artifact?.listFields || []).forEach((f) => inhListFields.add(f));
        (l.artifact?.filterFields || []).forEach((f) => inhFilterFields.add(f));
      }
    }

    // C3: Show system fields toggle
    const sysCb = el('input', {
      type: 'checkbox',
      checked: showSystemFields,
      'data-testid': 'toggle-system-fields',
      onChange: () => {
        showSystemFields = sysCb.checked;
        redrawDynamic();
      },
    });
    dynamicHost.appendChild(
      el('label', { className: 'checkbox-row' }, [sysCb, t('ui.designer.showSystemFields')]),
    );

    // List fields & filter fields (human labels first)
    dynamicHost.appendChild(
      multiCheckGroup({
        title: t('ui.designer.editor.listFields'),
        options: fieldOptions,
        selected: draft.listFields,
        inheritedSet: inhListFields,
        readOnly,
        testIdPrefix: 'form-list-field',
        onChange: (vals) => { draft.listFields = vals; onChange(); redrawPreview(); },
      }),
    );
    dynamicHost.appendChild(
      multiCheckGroup({
        title: t('ui.designer.editor.filterFields'),
        options: fieldOptions,
        selected: draft.filterFields,
        inheritedSet: inhFilterFields,
        readOnly,
        testIdPrefix: 'form-filter-field',
        onChange: (vals) => { draft.filterFields = vals; onChange(); redrawPreview(); },
      }),
    );

    // Extension: Inherited elements & overrides covering groups, actions, lines, AND charts (P12 #11)
    if (isExtension && chain) {
      const inhElements = [];
      const pushUnique = (id, label, kind, layer) => {
        if (id && !inhElements.some((x) => x.id === id && x.kind === kind)) {
          inhElements.push({ id, label: label || id, kind, layer });
        }
      };
      for (const l of getInheritedLayers(chain, draft.name)) {
        for (const grp of l.artifact?.groups || []) pushUnique(grp.id, grp.label, 'group', l.layer);
        for (const act of l.artifact?.actions || []) pushUnique(act.id, act.label, 'action', l.layer);
        for (const ln of l.artifact?.lines || []) pushUnique(ln.id, ln.label || ln.table, 'line', l.layer);
        for (const ch of l.artifact?.charts || []) pushUnique(ch.id, ch.label || ch.chart, 'chart', l.layer);
      }
      if (inhElements.length > 0) {
        const ovBox = el('div', { className: 'form-stack', 'data-testid': 'form-ext-overrides' }, [
          el('h3', { className: 'review-subheading', text: t('ui.designer.editor.inheritedElements') }),
        ]);
        for (const item of inhElements) {
          const isLine = item.kind === 'line';
          const listRef = isLine ? draft.lineOverrides : draft.elementOverrides;
          const ovIdx = listRef.findIndex((o) => o.targetId === item.id);
          const ov = ovIdx >= 0 ? listRef[ovIdx] : null;
          const upsertOv = (patch) => {
            const idx = listRef.findIndex((o) => o.targetId === item.id);
            if (idx >= 0) Object.assign(listRef[idx], patch);
            else listRef.push({ targetId: item.id, ...patch });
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
                el('div', { className: 'item-heading-stack' }, [
                  el('strong', { text: `${t(`ui.designer.editor.elementKind.${item.kind}`)}: ${item.label}` }),
                ]),
                el('div', { className: 'tag-list' }, [
                  tagBadge('inherited', item.layer),
                  ov ? tagBadge('changed') : null,
                  ov && !readOnly
                    ? el('button', {
                        type: 'button',
                        className: 'btn btn-quiet btn-sm',
                        text: t('ui.designer.resetOverride'),
                        onClick: () => { listRef.splice(ovIdx, 1); onChange(); redrawDynamic(); },
                      })
                    : null,
                ]),
              ]),
              el('div', { className: 'form-grid' }, [
                el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.labelOverride') }), lbl]),
                el('label', { className: 'checkbox-row' }, [hid, t('ui.designer.editor.hidden')]),
              ]),
            ]),
          );
        }
        dynamicHost.appendChild(ovBox);
      }
    }

    // Visual Form Layout Editor (Groups + Fields with Drag-and-Drop & Keyboard moves)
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
                draft.groups.push({
                  id: stableId('grp'),
                  label: t('ui.designer.editor.sectionNumber', { num: draft.groups.length + 1 }),
                  fields: [],
                });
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
        onInput: () => { grp.label = gLabel.value; onChange(); redrawPreview(); },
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
        el('option', { value: '', text: t('ui.designer.editor.chooseFieldToAdd') }),
        ...fieldOptions
          .filter((opt) => !grp.fields.includes(opt.value))
          .map((opt) => el('option', {
            value: opt.value,
            text: opt.label !== opt.value ? `${opt.label} (${opt.value})` : opt.label,
          })),
      ]);

      const chips = el('div', { className: 'layout-field-list', 'data-testid': `form-group-fields-${gIdx}` });
      grp.fields.forEach((fname, fIdx) => {
        const displayLbl = fieldDisplayLabel(fieldMap, fname);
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
          el('span', { className: 'layout-field-text' }, [
            el('span', { className: 'layout-field-label', text: displayLbl }),
            displayLbl !== fname ? el('span', { className: 'tech-sub mono', text: fname }) : null,
          ]),
          !readOnly
            ? el('span', { className: 'chip-btns' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: fIdx === 0,
                  'aria-label': t('ui.designer.editor.moveFieldUp', { field: displayLbl }),
                  'data-testid': `form-field-up-${gIdx}-${fname}`,
                  text: '↑',
                  onClick: () => moveField(gIdx, fIdx, gIdx, fIdx - 1),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: fIdx === grp.fields.length - 1,
                  'aria-label': t('ui.designer.editor.moveFieldDown', { field: displayLbl }),
                  'data-testid': `form-field-down-${gIdx}-${fname}`,
                  text: '↓',
                  onClick: () => moveField(gIdx, fIdx, gIdx, fIdx + 1),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  'aria-label': t('ui.designer.editor.removeField', { field: displayLbl }),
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
          el('strong', { text: grp.label || t('ui.designer.editor.sectionNumber', { num: gIdx + 1 }) }),
          !readOnly
            ? el('div', { className: 'row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  disabled: gIdx === 0,
                  'aria-label': t('ui.designer.editor.moveUp'),
                  'data-testid': `form-group-up-${gIdx}`,
                  text: '↑',
                  onClick: () => moveGroup(gIdx, gIdx - 1),
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  disabled: gIdx === draft.groups.length - 1,
                  'aria-label': t('ui.designer.editor.moveDown'),
                  'data-testid': `form-group-down-${gIdx}`,
                  text: '↓',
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
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.groupLabel') }), gLabel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.addFieldToGroup') }), addFieldSel]),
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
                draft.lines.push({ id: stableId('line'), label: t('ui.designer.editor.elementKind.line'), table: '', refField: '', fields: [] });
                onChange();
                redrawDynamic();
              },
            })
          : null,
      ]),
    ]);
    draft.lines.forEach((ln, li) => {
      const lLbl = el('input', { type: 'text', className: 'input', disabled: readOnly, value: ln.label || '', onInput: () => { ln.label = lLbl.value; onChange(); redrawPreview(); } });
      const lTbl = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { ln.table = lTbl.value; onChange(); redrawDynamic(); },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === ln.table })),
      ]);
      const lineOpts = buildTableFieldOptions(store.catalog, ln.table, { showSystem: showSystemFields });
      const lRef = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { ln.refField = lRef.value; onChange(); },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectRefField') }),
        ...lineOpts.map((opt) => el('option', { value: opt.value, text: opt.label !== opt.value ? `${opt.label} (${opt.value})` : opt.label, selected: opt.value === ln.refField })),
      ]);
      linesHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), lLbl]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.lineTable') }), lTbl]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.refField') }), lRef]),
          ]),
          multiCheckGroup({
            title: t('ui.designer.editor.visibleLineColumns'),
            options: lineOpts.filter((o) => o.value !== ln.refField),
            selected: ln.fields,
            readOnly,
            onChange: (vals) => { ln.fields = vals; onChange(); redrawPreview(); },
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

    // Embedded charts
    const chartsHost = el('div', { className: 'form-stack' }, [
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.charts')} (${draft.charts.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'form-add-chart',
              text: `+ ${t('ui.designer.editor.addChart')}`,
              onClick: () => {
                draft.charts.push({ id: stableId('cht'), chart: chartsCatalog[0]?.name || '', label: '' });
                onChange();
                redrawDynamic();
              },
            })
          : null,
      ]),
    ]);
    draft.charts.forEach((ch, ci) => {
      const cSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { ch.chart = cSel.value; onChange(); },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectChart') }),
        ...chartsCatalog.map((item) => el('option', { value: item.name, text: item.label ? `${item.label} (${item.name})` : item.name, selected: item.name === ch.chart })),
      ]);
      const cLbl = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        value: ch.label || '',
        onInput: () => { ch.label = cLbl.value; onChange(); },
      });
      chartsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.kind.chart') }), cSel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), cLbl]),
          ]),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => { draft.charts.splice(ci, 1); onChange(); redrawDynamic(); },
              })
            : null,
        ]),
      );
    });
    dynamicHost.appendChild(chartsHost);

    // Actions (P12 #3: exact schema types `function` | `report` | `picker`)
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
                draft.actions.push({ id: stableId('act'), label: t('ui.designer.editor.elementKind.action'), type: 'function', action: '' });
                onChange();
                redrawDynamic();
              },
            })
          : null,
      ]),
    ]);
    draft.actions.forEach((act, ai) => {
      const actType = act.type || (act.picker ? 'picker' : act.target && !act.action ? 'report' : 'function');
      const aLbl = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        value: act.label || '',
        'data-testid': `form-action-label-${ai}`,
        onInput: () => { act.label = aLbl.value; onChange(); redrawPreview(); },
      });
      const aType = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': `form-action-type-${ai}`,
        onChange: () => {
          act.type = aType.value;
          if (act.type === 'function') {
            delete act.target;
            delete act.picker;
            act.action = act.action || '';
          } else if (act.type === 'report') {
            delete act.action;
            delete act.picker;
            act.target = act.target || '';
          } else if (act.type === 'picker') {
            delete act.target;
            act.action = act.action || '';
            act.picker = act.picker || { table: tables[0]?.name || '', columns: ['name'] };
          }
          onChange();
          redrawDynamic();
        },
      }, ['function', 'report', 'picker'].map((tp) =>
        el('option', { value: tp, text: t(`ui.designer.editor.actionType.${tp}`), selected: tp === actType }),
      ));

      const extraActionFields = [];
      if (actType === 'report') {
        const repSel = el('select', {
          className: 'select',
          disabled: readOnly,
          'data-testid': `form-action-target-${ai}`,
          onChange: () => { act.target = repSel.value; onChange(); },
        }, [
          el('option', { value: '', text: t('ui.designer.editor.selectActionTarget') }),
          ...reports.map((r) => el('option', { value: r.name, text: r.label ? `${r.label} (${r.name})` : r.name, selected: r.name === act.target })),
        ]);
        extraActionFields.push(el('div', { className: 'field' }, [el('label', { text: t('ui.designer.kind.report') }), repSel]));
      } else {
        const fnSel = el('select', {
          className: 'select',
          disabled: readOnly,
          'data-testid': `form-action-target-${ai}`,
          onChange: () => { act.action = fnSel.value; onChange(); },
        }, [
          el('option', { value: '', text: t('ui.designer.editor.selectActionTarget') }),
          ...functions.map((f) => el('option', { value: f.name, text: f.label ? `${f.label} (${f.name})` : f.name, selected: f.name === act.action })),
        ]);
        extraActionFields.push(el('div', { className: 'field' }, [el('label', { text: t('ui.designer.kind.function') }), fnSel]));
      }

      const privSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => {
          if (privSel.value) act.privilege = privSel.value;
          else delete act.privilege;
          onChange();
        },
      }, [
        el('option', { value: '', text: t('ui.common.none') }),
        ...privilegesCatalog.map((p) => el('option', { value: p.name, text: p.label ? `${p.label} (${p.name})` : p.name, selected: p.name === act.privilege })),
      ]);
      extraActionFields.push(el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.actionPrivilege') }), privSel]));

      let pickerBox = null;
      if (actType === 'picker') {
        act.picker = act.picker || { table: '', columns: [] };
        const pTblSel = el('select', {
          className: 'select',
          disabled: readOnly,
          'data-testid': `form-action-picker-table-${ai}`,
          onChange: () => {
            act.picker.table = pTblSel.value;
            onChange();
            redrawDynamic();
          },
        }, [
          el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
          ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === act.picker.table })),
        ]);
        const pOpts = buildTableFieldOptions(store.catalog, act.picker.table, { showSystem: showSystemFields });
        const pMultCb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: Boolean(act.picker.multiple),
          onChange: () => { act.picker.multiple = pMultCb.checked; onChange(); },
        });
        pickerBox = el('div', { className: 'form-stack' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.pickerTable') }), pTblSel]),
            el('label', { className: 'checkbox-row' }, [pMultCb, t('ui.designer.editor.pickerMultiple')]),
          ]),
          multiCheckGroup({
            title: t('ui.designer.editor.pickerColumns'),
            options: pOpts,
            selected: act.picker.columns || [],
            readOnly,
            onChange: (vals) => { act.picker.columns = vals; onChange(); },
          }),
        ]);
      }

      actionsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), aLbl]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.actionType') }), aType]),
            ...extraActionFields,
          ]),
          pickerBox,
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

    redrawPreview();
  }

  redrawDynamic();
  root.appendChild(
    el('div', { className: 'form-editor-split' }, [
      el('div', { className: 'form-builder-col' }, [dynamicHost]),
      previewHost,
    ]),
  );
  return root;
}

// ============================================================================
// 5. MENU & MENU EXTENSION EDITOR (P12 #12: inherited tree + deep insertions)
// ============================================================================
export function renderMenuEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['items', 'itemOverrides', 'insertions'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-menuExtension' : 'editor-menu' });

  const forms = store.catalog.forms || [];
  const reports = store.catalog.reports || [];
  const functions = store.catalog.functions || [];

  const inheritedFolderPaths = [];

  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
    const inhHost = el('div', { className: 'form-stack', 'data-testid': 'menu-ext-inherited' });
    const collectItems = (list, layer, pathIds, pathLabels, acc) => {
      for (const it of list || []) {
        const nextIds = it.id ? [...pathIds, it.id] : pathIds;
        const nextLabels = [...pathLabels, it.label || it.id || '—'];
        if (it.id && !acc.some((x) => x.item.id === it.id)) {
          acc.push({ item: it, layer, depth: pathIds.length, pathIds: nextIds, pathLabel: nextLabels.join(' / ') });
          const isGroup = it.target?.type === 'group' || (!it.target && !it.form && !it.action) || Array.isArray(it.items);
          if (isGroup && !inheritedFolderPaths.some((p) => p.key === nextIds.join('/'))) {
            inheritedFolderPaths.push({ key: nextIds.join('/'), path: nextIds, label: nextLabels.join(' / ') });
          }
        }
        if (Array.isArray(it.items)) collectItems(it.items, layer, nextIds, nextLabels, acc);
      }
    };
    const redrawInh = () => {
      clearNode(inhHost);
      inheritedFolderPaths.length = 0;
      const inhItems = [];
      for (const l of getInheritedLayers(chain, draft.name)) {
        collectItems(l.artifact?.items, l.layer, [], [], inhItems);
        // P12 #12: include folders contributed by other layers' insertions.
        for (const ins of (l.artifact?.insertions || [])) {
          const parentPath = Array.isArray(ins?.path)
            ? ins.path
            : (Array.isArray(ins?.parentPath) ? ins.parentPath : (ins?.parentId ? [ins.parentId] : []));
          const insItems = Array.isArray(ins?.items) ? ins.items : (ins?.item ? [ins.item] : []);
          if (insItems.length > 0) {
            const parentLabels = parentPath.map((pid) => inhItems.find((x) => x.item.id === pid)?.item.label || pid);
            collectItems(insItems, l.layer, parentPath, parentLabels, inhItems);
          }
        }
      }
      if (Array.isArray(chain.effective?.items)) {
        collectItems(chain.effective.items, 'effective', [], [], inhItems);
      }
      if (!inhItems.length) return;
      inhHost.appendChild(el('h3', { className: 'review-subheading', text: t('ui.designer.editor.inheritedMenuItems') }));
      for (const { item, layer, depth } of inhItems) {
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
          'data-testid': `menu-override-label-${item.id}`,
          onChange: () => upsertOv({ label: lbl.value }),
        });
        // Honor both `visible` and `hidden` like base menu editor (P12 #12)
        const baseVisible = item.visible !== false && item.hidden !== true;
        const effVisible = ov?.visible !== undefined ? Boolean(ov.visible) : (ov?.hidden !== undefined ? !ov.hidden : baseVisible);
        const vis = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: effVisible,
          'data-testid': `menu-override-visible-${item.id}`,
          onChange: () => upsertOv({ visible: vis.checked }),
        });
        inhHost.appendChild(
          el('div', {
            className: `${ov ? 'editor-row-card is-changed' : 'editor-row-card is-inherited'}${depth > 0 ? ' is-nested-card' : ''}`,
          }, [
            el('div', { className: 'editor-row-head' }, [
              el('strong', { text: item.label || item.id }),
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
              el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.labelOverride') }), lbl]),
              el('label', { className: 'checkbox-row' }, [vis, t('ui.designer.editor.visible')]),
            ]),
          ]),
        );
      }
    };
    redrawInh();
    root.appendChild(inhHost);

    // Deep insertions into inherited folders (P12 #12)
    const insHost = el('div', { className: 'form-stack', 'data-testid': 'menu-ext-insertions' });
    const redrawInsertions = () => {
      clearNode(insHost);
      insHost.appendChild(
        el('div', { className: 'schema-section-head' }, [
          el('strong', { text: `${t('ui.designer.editor.menuInsertions')} (${draft.insertions.length})` }),
          !readOnly && inheritedFolderPaths.length > 0
            ? el('button', {
                type: 'button',
                className: 'btn btn-sm',
                'data-testid': 'menu-ext-add-insertion',
                text: `+ ${t('ui.designer.editor.addInsertion')}`,
                onClick: () => {
                  draft.insertions.push({
                    path: [...inheritedFolderPaths[0].path],
                    items: [{ id: stableId('menu'), label: '', icon: 'table', visible: true, target: { type: 'group' } }],
                  });
                  onChange();
                  redrawInsertions();
                },
              })
            : null,
        ]),
      );
      draft.insertions.forEach((ins, ii) => {
        const curKey = (ins.path || []).join('/');
        const folderSel = el('select', {
          className: 'select',
          disabled: readOnly,
          'data-testid': `menu-ins-folder-${ii}`,
          onChange: () => {
            const match = inheritedFolderPaths.find((p) => p.key === folderSel.value);
            if (match) ins.path = [...match.path];
            onChange();
          },
        }, [
          el('option', { value: '', text: t('ui.designer.editor.selectFolder') }),
          ...inheritedFolderPaths.map((p) => el('option', { value: p.key, text: p.label, selected: p.key === curKey })),
        ]);
        insHost.appendChild(
          el('div', { className: 'editor-row-card' }, [
            el('div', { className: 'editor-row-head' }, [
              el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.insertFolder') }), folderSel]),
              !readOnly
                ? el('button', {
                    type: 'button',
                    className: 'btn btn-quiet btn-sm',
                    text: t('ui.designer.editor.remove'),
                    onClick: () => { draft.insertions.splice(ii, 1); onChange(); redrawInsertions(); },
                  })
                : null,
            ]),
            renderLevel(ins.items, 1, redrawInsertions),
          ]),
        );
      });
    };
    redrawInsertions();
    root.appendChild(insHost);
  }

  const treeHost = el('div', { className: 'form-stack', 'data-testid': 'menu-items-editor' });

  function renderLevel(list, depth = 0, redrawCb = redrawTree) {
    const wrap = el('div', { className: depth > 0 ? 'menu-level is-nested' : 'menu-level' });
    list.forEach((item, idx) => {
      if (!item.id) item.id = stableId('menu');
      const curType = item.target?.type || (item.form ? 'form' : item.action ? 'function' : 'group');
      const curTarget = item.target?.name || item.form || item.action || '';

      const lblIn = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        placeholder: t('ui.designer.editor.menuLabelPlaceholder'),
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
          redrawCb();
        },
      }, ['group', 'form', 'function', 'report'].map((tp) =>
        el('option', { value: tp, text: t(`ui.designer.editor.targetType.${tp}`), selected: tp === curType }),
      ));

      let targetField = null;
      if (curType !== 'group') {
        const pool = curType === 'form' ? forms : curType === 'report' ? reports : functions;
        const tgtSel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => {
            item.target = { type: curType, name: tgtSel.value };
            onChange();
          },
        }, [
          el('option', { value: '', text: t('ui.designer.editor.selectTargetItem') }),
          ...pool.map((x) => el('option', { value: x.name, text: x.label ? `${x.label} (${x.name})` : x.name, selected: x.name === curTarget })),
        ]);
        targetField = el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.targetItem') }), tgtSel]);
      }

      const visCb = el('input', {
        type: 'checkbox',
        disabled: readOnly,
        checked: item.visible !== false && item.hidden !== true,
        onChange: () => { item.visible = visCb.checked; delete item.hidden; onChange(); },
      });

      wrap.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), lblIn]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.icon') }), iconSel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.targetType') }), typeSel]),
            targetField,
          ]),
          el('div', { className: 'row-actions' }, [
            el('label', { className: 'checkbox-row' }, [visCb, t('ui.designer.editor.visible')]),
            !readOnly
              ? el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  text: `+ ${t('ui.designer.editor.addSubItem')}`,
                  onClick: () => {
                    item.items = Array.isArray(item.items) ? item.items : [];
                    item.items.push({ id: stableId('menu'), label: '', icon: 'grid', visible: true, target: { type: 'group' } });
                    onChange();
                    redrawCb();
                  },
                })
              : null,
            !readOnly
              ? el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  disabled: idx === 0,
                  'aria-label': t('ui.designer.editor.moveUp'),
                  text: '↑',
                  onClick: () => { [list[idx - 1], list[idx]] = [list[idx], list[idx - 1]]; onChange(); redrawCb(); },
                })
              : null,
            !readOnly
              ? el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  disabled: idx === list.length - 1,
                  'aria-label': t('ui.designer.editor.moveDown'),
                  text: '↓',
                  onClick: () => { [list[idx + 1], list[idx]] = [list[idx], list[idx + 1]]; onChange(); redrawCb(); },
                })
              : null,
            !readOnly
              ? el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  text: t('ui.designer.editor.remove'),
                  onClick: () => { list.splice(idx, 1); onChange(); redrawCb(); },
                })
              : null,
          ]),
          Array.isArray(item.items) && item.items.length > 0 ? renderLevel(item.items, depth + 1, redrawCb) : null,
        ]),
      );
    });

    if (!readOnly) {
      wrap.appendChild(
        el('button', {
          type: 'button',
          className: 'btn btn-sm',
          'data-testid': depth === 0 ? 'menu-add-item' : null,
          text: `+ ${t('ui.designer.editor.addMenuItem')}`,
          onClick: () => {
            list.push({ id: stableId('menu'), label: '', icon: 'table', visible: true, target: { type: 'group' } });
            onChange();
            redrawCb();
          },
        }),
      );
    }
    return wrap;
  }

  function redrawTree() {
    clearNode(treeHost);
    treeHost.appendChild(el('strong', { text: t('ui.designer.editor.menuItems') }));
    treeHost.appendChild(renderLevel(draft.items, 0, redrawTree));
  }
  redrawTree();
  root.appendChild(treeHost);
  return root;
}

// ============================================================================
// 6. PRIVILEGE / DUTY / ROLE & THEIR EXTENSIONS
// ============================================================================
export function renderPrivilegeEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['tablePermissions', 'forms', 'functions', 'reports', 'views'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-privilegeExtension' : 'editor-privilege' });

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
          el('strong', { text: t('ui.designer.editor.inheritedTablePerms') }),
          el('div', { className: 'tag-list' }, inhPerms.map(({ perm, layer }) =>
            el('span', {
              className: 'badge badge-info',
              text: `${layer}: ${perm.table} [${[perm.read ? t('ui.designer.editor.permRead') : '', perm.create ? t('ui.designer.editor.permCreate') : '', perm.update ? t('ui.designer.editor.permUpdate') : '', perm.delete ? t('ui.designer.editor.permDelete') : ''].filter(Boolean).join(', ') || t('ui.common.none')}]`,
            }),
          )),
        ]),
      );
    }
  }

  const tables = store.catalog.tables || [];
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
                draft.tablePermissions.push({ table: tables[0]?.name || '', read: true, create: false, update: false, delete: false });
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
        'data-testid': `priv-table-select-${idx}`,
        onChange: () => { tp.table = tSel.value; onChange(); },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === tp.table })),
      ]);
      const mkCb = (prop, labelKey) => {
        const cb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: Boolean(tp[prop]),
          'data-testid': `priv-table-${prop}-${idx}`,
          onChange: () => { tp[prop] = cb.checked; onChange(); },
        });
        return el('label', { className: 'checkbox-row' }, [cb, t(labelKey)]);
      };
      permHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.kind.table') }), tSel]),
            el('div', { className: 'checkbox-group' }, [
              mkCb('read', 'ui.designer.editor.permRead'),
              mkCb('create', 'ui.designer.editor.permCreate'),
              mkCb('update', 'ui.designer.editor.permUpdate'),
              mkCb('delete', 'ui.designer.editor.permDelete'),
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

  const namedOpts = (arr) => (arr || []).map((x) => ({ value: x.name, label: x.label || x.name, technicalName: x.name }));

  root.appendChild(
    multiCheckGroup({
      title: t('ui.designer.editor.formsAccess'),
      options: namedOpts(store.catalog.forms),
      selected: draft.forms,
      inheritedSet: inhForms,
      readOnly,
      testIdPrefix: 'priv-form',
      onChange: (vals) => { draft.forms = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: t('ui.designer.editor.functionsAccess'),
      options: namedOpts(store.catalog.functions),
      selected: draft.functions,
      inheritedSet: inhFuncs,
      readOnly,
      testIdPrefix: 'priv-fn',
      onChange: (vals) => { draft.functions = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: t('ui.designer.editor.reportsAccess'),
      options: namedOpts(store.catalog.reports),
      selected: draft.reports,
      inheritedSet: inhReports,
      readOnly,
      testIdPrefix: 'priv-report',
      onChange: (vals) => { draft.reports = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: t('ui.designer.editor.viewsAccess'),
      options: namedOpts(store.catalog.views),
      selected: draft.views,
      inheritedSet: inhViews,
      readOnly,
      testIdPrefix: 'priv-view',
      onChange: (vals) => { draft.views = vals; onChange(); },
    }),
  );

  return root;
}

export function renderDutyEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['privileges'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-dutyExtension' : 'editor-duty' });
  const inhPrivs = new Set();
  if (isExtension && chain) {
    root.appendChild(renderChainSummary(chain));
    for (const l of getInheritedLayers(chain, draft.name)) {
      (l.artifact?.privileges || []).forEach((p) => inhPrivs.add(p));
    }
  }
  root.appendChild(
    multiCheckGroup({
      title: t('ui.designer.editor.privilegesAccess'),
      options: (store.catalog.privileges || []).map((p) => ({ value: p.name, label: p.label || p.name, technicalName: p.name })),
      selected: draft.privileges,
      inheritedSet: inhPrivs,
      readOnly,
      testIdPrefix: 'duty-priv',
      onChange: (vals) => { draft.privileges = vals; onChange(); },
    }),
  );
  return root;
}

export function renderRoleEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['duties', 'privileges'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-roleExtension' : 'editor-role' });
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
      title: t('ui.designer.editor.dutiesAccess'),
      options: (store.catalog.duties || []).map((d) => ({ value: d.name, label: d.label || d.name, technicalName: d.name })),
      selected: draft.duties,
      inheritedSet: inhDuties,
      readOnly,
      testIdPrefix: 'role-duty',
      onChange: (vals) => { draft.duties = vals; onChange(); },
    }),
  );
  root.appendChild(
    multiCheckGroup({
      title: t('ui.designer.editor.directPrivileges'),
      options: (store.catalog.privileges || []).map((p) => ({ value: p.name, label: p.label || p.name, technicalName: p.name })),
      selected: draft.privileges,
      inheritedSet: inhPrivs,
      readOnly,
      testIdPrefix: 'role-priv',
      onChange: (vals) => { draft.privileges = vals; onChange(); },
    }),
  );
  return root;
}
