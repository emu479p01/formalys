/**
 * Purpose-built plain-language structured editors for:
 *   view, viewExtension, chart, chartExtension, dataEntity, dataEntityExtension,
 *   script, scriptExtension, function, functionExtension, translation, report.
 *
 * Implements:
 *  - C1: 100% localized (zero hardcoded English strings)
 *  - C3: "Show system fields" toggle in Data Entity
 *  - P12 #5: Data-entity extension marks inherited fields disabled & never duplicates them
 *  - P12 #10: Chart-extension never writes untouched `legend`/`stacked` & shows inherited measures + measureOverrides
 *  - P12 #13: Design tabs cover View parameters/filters/groupBy/orderBy, Data Entity lines,
 *             Function privileges & imageInput args, Report margins/parameters/lineSources/privileges
 *  - P12 #19: Report page size `Custom` reveals numeric width & height inputs with valid defaults
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { renderFunctionDefinition } from './functionEditor.js';
import { t } from '../core/i18n.js';
import { ApiError } from '../core/api.js';
import {
  CHART_TYPES,
  EXECUTION_MODES,
  REPORT_BAND_KINDS,
  SYSTEM_FIELDS,
  stableId,
  createRenderDraft,
} from './model.js';
import { renderOrderedFieldPicker } from './editorsCore.js';
import { renderReportDesigner } from '../report/designer.js';

const VIEW_OPERATORS = ['eq', 'ne', 'gt', 'gte', 'lt', 'lte', 'contains', 'in'];
const PARAM_TYPES = ['string', 'int', 'real', 'boolean', 'date', 'datetime'];

function buildTableFieldOptions(catalog, tableName, { showSystem = false, alwaysInclude = [] } = {}) {
  const tbl = (catalog.tables || []).find((x) => x.name === tableName);
  const keepSet = new Set(alwaysInclude || []);
  const custom = Array.isArray(tbl?.fields)
    ? tbl.fields.map((f) => ({ value: f.name, label: f.label || f.name, technicalName: f.name }))
    : [];
  const customNames = new Set(custom.map((c) => c.value));
  const sys = SYSTEM_FIELDS
    .filter((sf) => !customNames.has(sf) && (showSystem || keepSet.has(sf)))
    .map((sf) => ({ value: sf, label: sf, technicalName: sf }));
  return [...custom, ...sys];
}

function getInheritedLayers(chain, currentName) {
  if (!chain || !Array.isArray(chain.layers)) return [];
  const idx = currentName ? chain.layers.findIndex((l) => l.artifactName === currentName) : -1;
  return idx >= 0 ? chain.layers.slice(0, idx) : chain.layers;
}

function renderChainPills(chain) {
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

function detectFilterValueKind(val) {
  if (val === null) return 'null';
  if (typeof val === 'number') return 'number';
  if (typeof val === 'boolean') return 'boolean';
  if (Array.isArray(val)) return 'list';
  if (val && typeof val === 'object' && 'parameter' in val) return 'parameter';
  return 'text';
}

// ============================================================================
// 1. VIEW & VIEW EXTENSION EDITOR (P12 #13: parameters, filters, groupBy, orderBy)
// ============================================================================
export function renderViewEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, {
    arrays: ['parameters', 'groupBy', 'columnOverrides', 'joins', 'columns', 'filters', 'orderBy'],
    objects: isExtension ? {} : { source: () => ({ table: '', alias: 't' }) },
  });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-viewExtension' : 'editor-view' });
  const tables = store.catalog.tables || [];
  if (isExtension && chain) {
    root.appendChild(renderChainPills(chain));
  }

  // Source table + alias (base view)
  if (!isExtension) {
    const srcTbl = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'view-source-table',
      onChange: () => { draft.source.table = srcTbl.value; onChange(); },
    }, [
      el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
      ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === draft.source.table })),
    ]);
    const srcAlias = el('input', {
      type: 'text',
      className: 'input mono',
      disabled: readOnly,
      value: draft.source.alias || 't',
      onInput: () => { draft.source.alias = srcAlias.value.trim() || 't'; onChange(); },
    });
    root.appendChild(
      el('div', { className: 'form-grid' }, [
        el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.sourceTable') }), srcTbl]),
        el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.sourceAlias') }), srcAlias]),
      ]),
    );
  }

  // Joins
  const joinsHost = el('div', { className: 'form-stack' });
  const redrawJoins = () => {
    clearNode(joinsHost);
    joinsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.joins')} (${draft.joins.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'view-add-join',
              text: `+ ${t('ui.designer.editor.addJoin')}`,
              onClick: () => {
                const alias = `j${draft.joins.length + 1}`;
                draft.joins.push({ type: 'left', table: tables[0]?.name || '', alias, on: { left: 't.id', right: `${alias}.id` } });
                onChange();
                redrawJoins();
              },
            })
          : null,
      ]),
    );
    draft.joins.forEach((jn, i) => {
      jn.on = jn.on || { left: '', right: '' };
      const jType = el('select', { className: 'select', disabled: readOnly, onChange: () => { jn.type = jType.value; onChange(); } }, ['inner', 'left'].map((tp) => el('option', { value: tp, text: t(`ui.designer.editor.joinType.${tp}`), selected: tp === jn.type })));
      const jTbl = el('select', { className: 'select', disabled: readOnly, onChange: () => { jn.table = jTbl.value; onChange(); } }, [
        el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === jn.table })),
      ]);
      const jAlias = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: jn.alias || '', onInput: () => { jn.alias = jAlias.value.trim(); onChange(); } });
      const jLeft = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: jn.on.left || '', onInput: () => { jn.on.left = jLeft.value.trim(); onChange(); } });
      const jRight = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: jn.on.right || '', onInput: () => { jn.on.right = jRight.value.trim(); onChange(); } });
      joinsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.joinType') }), jType]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.kind.table') }), jTbl]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.alias') }), jAlias]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.onLeft') }), jLeft]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.onRight') }), jRight]),
          ]),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: t('ui.designer.editor.remove'), onClick: () => { draft.joins.splice(i, 1); onChange(); redrawJoins(); } })
            : null,
        ]),
      );
    });
  };
  redrawJoins();
  root.appendChild(joinsHost);

  // Columns
  const colsHost = el('div', { className: 'form-stack' });
  const redrawCols = () => {
    clearNode(colsHost);
    colsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.columns')} (${draft.columns.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'view-add-column',
              text: `+ ${t('ui.designer.editor.addColumn')}`,
              onClick: () => {
                draft.columns.push({ name: `col${draft.columns.length + 1}`, label: '', expression: { type: 'field', ref: `${draft.source?.alias || 't'}.name` } });
                onChange();
                redrawCols();
              },
            })
          : null,
      ]),
    );
    draft.columns.forEach((col, i) => {
      col.expression = col.expression || { type: 'field', ref: 't.id' };
      const cName = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: col.name || '', 'data-testid': `view-col-name-${i}`, onInput: () => { col.name = cName.value.trim(); onChange(); } });
      const cLabel = el('input', { type: 'text', className: 'input', disabled: readOnly, value: col.label || '', onInput: () => { col.label = cLabel.value; onChange(); } });
      const eType = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => {
          if (eType.value === 'field') col.expression = { type: 'field', ref: 't.id' };
          else col.expression = { type: 'aggregate', fn: 'count', ref: 't.id' };
          onChange();
          redrawCols();
        },
      }, ['field', 'aggregate'].map((tp) => el('option', { value: tp, text: t(`ui.designer.editor.exprType.${tp}`), selected: tp === (col.expression.type || 'field') })));
      const eRef = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: col.expression.ref || '', 'data-testid': `view-col-ref-${i}`, onInput: () => { col.expression.ref = eRef.value.trim(); onChange(); } });
      const fnField = col.expression.type === 'aggregate'
        ? el('div', { className: 'field' }, [
            el('label', { text: t('ui.designer.editor.aggregateFn') }),
            (() => {
              const s = el('select', { className: 'select', disabled: readOnly, onChange: () => { col.expression.fn = s.value; onChange(); } }, ['count', 'sum', 'avg', 'min', 'max'].map((f) => el('option', { value: f, text: t(`ui.designer.editor.agg.${f}`), selected: f === col.expression.fn })));
              return s;
            })(),
          ])
        : null;
      colsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), cLabel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.columnName') }), cName]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.exprType') }), eType]),
            fnField,
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.fieldRef') }), eRef]),
          ]),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', disabled: !isExtension && draft.columns.length === 1, text: t('ui.designer.editor.remove'), onClick: () => { draft.columns.splice(i, 1); onChange(); redrawCols(); } })
            : null,
        ]),
      );
    });
  };
  redrawCols();
  root.appendChild(colsHost);

  // Parameters (base view, P12 #13)
  if (!isExtension) {
    const paramsHost = el('div', { className: 'form-stack', 'data-testid': 'view-params-editor' });
    const redrawParams = () => {
      clearNode(paramsHost);
      paramsHost.appendChild(
        el('div', { className: 'schema-section-head' }, [
          el('strong', { text: `${t('ui.designer.editor.parameters')} (${draft.parameters.length})` }),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-sm',
                'data-testid': 'view-add-param',
                text: `+ ${t('ui.designer.editor.addParam')}`,
                onClick: () => {
                  draft.parameters.push({ name: `param${draft.parameters.length + 1}`, type: 'string', required: false });
                  onChange();
                  redrawParams();
                },
              })
            : null,
        ]),
      );
      draft.parameters.forEach((p, idx) => {
        const pName = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: p.name || '', 'data-testid': `view-param-name-${idx}`, onInput: () => { p.name = pName.value.trim(); onChange(); } });
        const pType = el('select', { className: 'select', disabled: readOnly, onChange: () => { p.type = pType.value; onChange(); } }, PARAM_TYPES.map((pt) => el('option', { value: pt, text: t(`ui.designer.editor.type.${pt}`), selected: pt === p.type })));
        const pReq = el('input', { type: 'checkbox', disabled: readOnly, checked: Boolean(p.required), onChange: () => { p.required = pReq.checked; onChange(); } });
        paramsHost.appendChild(
          el('div', { className: 'editor-row-card' }, [
            el('div', { className: 'form-grid' }, [
              el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.paramName') }), pName]),
              el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.fieldType') }), pType]),
            ]),
            el('div', { className: 'row-actions' }, [
              el('label', { className: 'checkbox-row' }, [pReq, t('ui.common.required')]),
              !readOnly
                ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: t('ui.designer.editor.remove'), onClick: () => { draft.parameters.splice(idx, 1); onChange(); redrawParams(); } })
                : null,
            ]),
          ]),
        );
      });
    };
    redrawParams();
    root.appendChild(paramsHost);
  }

  // Filters (base view & extension, P12 #13)
  const filtersHost = el('div', { className: 'form-stack', 'data-testid': 'view-filters-editor' });
  const redrawFilters = () => {
    clearNode(filtersHost);
    filtersHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.filters')} (${draft.filters.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'view-add-filter',
              text: `+ ${t('ui.designer.editor.addFilter')}`,
              onClick: () => {
                draft.filters.push({ ref: `${draft.source?.alias || 't'}.name`, operator: 'eq', value: '' });
                onChange();
                redrawFilters();
              },
            })
          : null,
      ]),
    );
    draft.filters.forEach((flt, idx) => {
      const fRef = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: flt.ref || '', 'data-testid': `view-filter-ref-${idx}`, onInput: () => { flt.ref = fRef.value.trim(); onChange(); } });
      const fOp = el('select', { className: 'select', disabled: readOnly, onChange: () => { flt.operator = fOp.value; onChange(); } }, VIEW_OPERATORS.map((op) => el('option', { value: op, text: t(`ui.designer.editor.op.${op}`), selected: op === flt.operator })));
      const valKind = detectFilterValueKind(flt.value);
      const kindSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => {
          const nk = kindSel.value;
          if (nk === 'number') flt.value = 0;
          else if (nk === 'boolean') flt.value = true;
          else if (nk === 'null') flt.value = null;
          else if (nk === 'list') flt.value = [];
          else if (nk === 'parameter') flt.value = { parameter: '' };
          else flt.value = '';
          onChange();
          redrawFilters();
        },
      }, ['text', 'number', 'boolean', 'null', 'list', 'parameter'].map((k) => el('option', { value: k, text: t(`ui.designer.editor.valueKind.${k}`), selected: k === valKind })));

      let valCtrl;
      if (valKind === 'null') {
        valCtrl = el('span', { className: 'muted-text mono', text: t('ui.designer.editor.valueKind.null') });
      } else if (valKind === 'boolean') {
        const bSel = el('select', { className: 'select', disabled: readOnly, onChange: () => { flt.value = bSel.value === 'true'; onChange(); } }, [
          el('option', { value: 'true', text: t('ui.common.yes'), selected: flt.value === true }),
          el('option', { value: 'false', text: t('ui.common.no'), selected: flt.value === false }),
        ]);
        valCtrl = bSel;
      } else if (valKind === 'number') {
        const nIn = el('input', { type: 'number', step: 'any', className: 'input', disabled: readOnly, value: String(flt.value ?? 0), onInput: () => { const n = Number(nIn.value); if (!Number.isNaN(n)) { flt.value = n; onChange(); } } });
        valCtrl = nIn;
      } else if (valKind === 'list') {
        const items = Array.isArray(flt.value) ? flt.value : [];
        flt.value = items;
        const listHost = el('div', { className: 'typed-list-editor', 'data-testid': `view-filter-list-${idx}` });
        const redrawList = () => {
          clearNode(listHost);
          if (items.length === 0) {
            listHost.appendChild(el('p', { className: 'muted-text', text: t('ui.designer.editor.listEmpty') }));
          }
          items.forEach((item, ii) => {
            const iKind = detectFilterValueKind(item);
            const iKindSel = el('select', {
              className: 'select',
              disabled: readOnly,
              'aria-label': t('ui.designer.editor.listItemKind'),
              'data-testid': `view-filter-list-${idx}-kind-${ii}`,
              onChange: () => {
                const nk = iKindSel.value;
                if (nk === 'number') items[ii] = 0;
                else if (nk === 'boolean') items[ii] = true;
                else if (nk === 'null') items[ii] = null;
                else if (nk === 'parameter') items[ii] = { parameter: '' };
                else items[ii] = '';
                onChange();
                redrawList();
              },
            }, ['text', 'number', 'boolean', 'null', 'parameter'].map((k) =>
              el('option', { value: k, text: t(`ui.designer.editor.valueKind.${k}`), selected: k === iKind }),
            ));

            let iValCtrl;
            if (iKind === 'null') {
              iValCtrl = el('span', { className: 'muted-text mono', text: t('ui.designer.editor.valueKind.null') });
            } else if (iKind === 'boolean') {
              const bSel = el('select', {
                className: 'select',
                disabled: readOnly,
                'data-testid': `view-filter-list-${idx}-val-${ii}`,
                onChange: () => { items[ii] = bSel.value === 'true'; onChange(); },
              }, [
                el('option', { value: 'true', text: t('ui.common.yes'), selected: item === true }),
                el('option', { value: 'false', text: t('ui.common.no'), selected: item === false }),
              ]);
              iValCtrl = bSel;
            } else if (iKind === 'number') {
              const nIn = el('input', {
                type: 'number',
                step: 'any',
                className: 'input',
                disabled: readOnly,
                value: String(item ?? 0),
                'data-testid': `view-filter-list-${idx}-val-${ii}`,
                onInput: () => {
                  const n = Number(nIn.value);
                  if (!Number.isNaN(n)) { items[ii] = n; onChange(); }
                },
              });
              iValCtrl = nIn;
            } else if (iKind === 'parameter') {
              const pIn = el('input', {
                type: 'text',
                className: 'input mono',
                disabled: readOnly,
                value: item?.parameter || '',
                'data-testid': `view-filter-list-${idx}-val-${ii}`,
                onInput: () => { items[ii] = { parameter: pIn.value.trim() }; onChange(); },
              });
              iValCtrl = pIn;
            } else {
              const sIn = el('input', {
                type: 'text',
                className: 'input',
                disabled: readOnly,
                value: String(item ?? ''),
                'data-testid': `view-filter-list-${idx}-val-${ii}`,
                onInput: () => { items[ii] = sIn.value; onChange(); },
              });
              iValCtrl = sIn;
            }

            listHost.appendChild(
              el('div', { className: 'typed-list-row', 'data-testid': `view-filter-list-${idx}-row-${ii}` }, [
                iKindSel,
                iValCtrl,
                !readOnly
                  ? el('div', { className: 'row-actions' }, [
                      el('button', {
                        type: 'button',
                        className: 'btn btn-quiet btn-sm',
                        disabled: ii === 0,
                        'aria-label': t('ui.designer.editor.moveUp'),
                        text: '↑',
                        onClick: () => { [items[ii - 1], items[ii]] = [items[ii], items[ii - 1]]; onChange(); redrawList(); },
                      }),
                      el('button', {
                        type: 'button',
                        className: 'btn btn-quiet btn-sm',
                        disabled: ii === items.length - 1,
                        'aria-label': t('ui.designer.editor.moveDown'),
                        text: '↓',
                        onClick: () => { [items[ii], items[ii + 1]] = [items[ii + 1], items[ii]]; onChange(); redrawList(); },
                      }),
                      el('button', {
                        type: 'button',
                        className: 'btn btn-quiet btn-sm',
                        text: t('ui.designer.editor.remove'),
                        onClick: () => { items.splice(ii, 1); onChange(); redrawList(); },
                      }),
                    ])
                  : null,
              ]),
            );
          });
          if (!readOnly) {
            listHost.appendChild(
              el('button', {
                type: 'button',
                className: 'btn btn-sm',
                'data-testid': `view-filter-list-${idx}-add`,
                text: `+ ${t('ui.designer.editor.addListItem')}`,
                onClick: () => { items.push(''); onChange(); redrawList(); },
              }),
            );
          }
        };
        redrawList();
        valCtrl = listHost;
      } else if (valKind === 'parameter') {
        const pIn = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: flt.value?.parameter || '', onInput: () => { flt.value = { parameter: pIn.value.trim() }; onChange(); } });
        valCtrl = pIn;
      } else {
        const sIn = el('input', { type: 'text', className: 'input', disabled: readOnly, value: String(flt.value ?? ''), 'data-testid': `view-filter-val-${idx}`, onInput: () => { flt.value = sIn.value; onChange(); } });
        valCtrl = sIn;
      }

      filtersHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.fieldRef') }), fRef]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.operator') }), fOp]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.filterValueKind') }), kindSel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.filterValue') }), valCtrl]),
          ]),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: t('ui.designer.editor.remove'), onClick: () => { draft.filters.splice(idx, 1); onChange(); redrawFilters(); } })
            : null,
        ]),
      );
    });
  };
  redrawFilters();
  root.appendChild(filtersHost);

  // GroupBy (base view, P12 #13) — ordered field picker with labels & unknown-field warnings
  if (!isExtension) {
    const groupByOptions = [];
    const seenGb = new Set();
    const addSourceOpts = (tableName, alias) => {
      if (!tableName) return;
      const tblOpts = buildTableFieldOptions(store.catalog, tableName, { showSystem: true });
      for (const o of tblOpts) {
        const refVal = alias ? `${alias}.${o.value}` : o.value;
        if (seenGb.has(refVal)) continue;
        seenGb.add(refVal);
        groupByOptions.push({
          value: refVal,
          label: alias ? `${o.label} (${alias})` : o.label,
        });
      }
    };
    addSourceOpts(draft.source?.table, draft.source?.alias || '');
    for (const jn of draft.joins || []) {
      addSourceOpts(jn?.table, jn?.alias || '');
    }
    for (const col of draft.columns || []) {
      const refVal = col.ref || col.name;
      if (refVal && !seenGb.has(refVal)) {
        seenGb.add(refVal);
        groupByOptions.push({ value: refVal, label: col.label || refVal });
      }
    }
    if (!Array.isArray(draft.groupBy)) draft.groupBy = [];
    const gbPicker = renderOrderedFieldPicker({
      values: [...draft.groupBy],
      options: groupByOptions,
      readOnly,
      testId: 'view-groupby-picker',
      onChange: (next) => { draft.groupBy = next; },
      onMutate: onChange,
    });
    root.appendChild(el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.groupBy') }), gbPicker]));
  }

  // OrderBy (base view & extension, P12 #13)
  const orderHost = el('div', { className: 'form-stack', 'data-testid': 'view-orderby-editor' });
  const redrawOrder = () => {
    clearNode(orderHost);
    orderHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.orderBy')} (${draft.orderBy.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'view-add-order',
              text: `+ ${t('ui.designer.editor.addOrder')}`,
              onClick: () => {
                draft.orderBy.push({ column: draft.columns[0]?.name || '', direction: 'asc' });
                onChange();
                redrawOrder();
              },
            })
          : null,
      ]),
    );
    draft.orderBy.forEach((ord, idx) => {
      const colIn = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: ord.column || '', 'data-testid': `view-order-col-${idx}`, onInput: () => { ord.column = colIn.value.trim(); onChange(); } });
      const dirSel = el('select', { className: 'select', disabled: readOnly, onChange: () => { ord.direction = dirSel.value; onChange(); } }, [
        el('option', { value: 'asc', text: t('ui.designer.editor.sortAsc'), selected: (ord.direction || 'asc') === 'asc' }),
        el('option', { value: 'desc', text: t('ui.designer.editor.sortDesc'), selected: ord.direction === 'desc' }),
      ]);
      orderHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.sortColumn') }), colIn]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.sortDirection') }), dirSel]),
          ]),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: t('ui.designer.editor.remove'), onClick: () => { draft.orderBy.splice(idx, 1); onChange(); redrawOrder(); } })
            : null,
        ]),
      );
    });
  };
  redrawOrder();
  root.appendChild(orderHost);

  return root;
}

// ============================================================================
// 2. CHART & CHART EXTENSION EDITOR (P12 #10: tri-state legend/stacked + inherited measures)
// ============================================================================
export function renderChartEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['measures', 'measureOverrides'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-chartExtension' : 'editor-chart' });
  const views = store.catalog.views || [];
  if (isExtension && chain) {
    root.appendChild(renderChainPills(chain));
  }

  const getViewColumns = () => {
    const viewName = isExtension
      ? ((store.catalog.charts || []).find((c) => c.name === draft.chart)?.view || chain?.effective?.view || '')
      : (draft.view || '');
    const vw = views.find((v) => v.name === viewName);
    return Array.isArray(vw?.columns) ? vw.columns.map((c) => ({ value: c.name, label: c.label || c.name })) : [];
  };

  const bodyHost = el('div', { className: 'form-stack' });
  const redraw = () => {
    clearNode(bodyHost);
    const cols = getViewColumns();

    if (!isExtension) {
      const typeSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': 'chart-type-select',
        onChange: () => {
          draft.type = typeSel.value;
          if (draft.type === 'kpi' && draft.measures.length > 1) draft.measures = draft.measures.slice(0, 1);
          onChange();
          redraw();
        },
      }, CHART_TYPES.map((ct) => el('option', { value: ct, text: t(`ui.designer.editor.chartType.${ct}`), selected: ct === draft.type })));

      const viewSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': 'chart-view-select',
        onChange: () => {
          draft.view = viewSel.value;
          onChange();
          redraw();
        },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectQuery') }),
        ...views.map((v) => el('option', { value: v.name, text: v.label ? `${v.label} (${v.name})` : v.name, selected: v.name === draft.view })),
      ]);

      const dimSel = el('select', {
        className: 'select',
        disabled: readOnly || draft.type === 'kpi',
        'data-testid': 'chart-dimension-select',
        onChange: () => { draft.dimension = dimSel.value; onChange(); },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectColumn') }),
        ...cols.map((c) => el('option', { value: c.value, text: c.label !== c.value ? `${c.label} (${c.value})` : c.label, selected: c.value === draft.dimension })),
      ]);

      bodyHost.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.chartType') }), typeSel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.dataQuery') }), viewSel]),
          draft.type !== 'kpi' ? el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.dimension') }), dimSel]) : null,
        ]),
      );

      const legCb = el('input', { type: 'checkbox', disabled: readOnly, checked: draft.legend !== false, onChange: () => { draft.legend = legCb.checked; onChange(); } });
      const stkCb = el('input', { type: 'checkbox', disabled: readOnly, checked: Boolean(draft.stacked), onChange: () => { draft.stacked = stkCb.checked; onChange(); } });
      bodyHost.appendChild(
        el('div', { className: 'checkbox-group' }, [
          el('label', { className: 'checkbox-row' }, [legCb, t('ui.designer.editor.showLegend')]),
          el('label', { className: 'checkbox-row' }, [stkCb, t('ui.designer.editor.stacked')]),
        ]),
      );
    } else {
      // P12 #10: On chartExtension, tri-state selectors NEVER write `legend`/`stacked` unless explicitly chosen
      const mkTri = (prop, labelKey, testId) => {
        const cur = draft[prop] === true ? 'true' : draft[prop] === false ? 'false' : 'inherit';
        const sel = el('select', {
          className: 'select',
          disabled: readOnly,
          'data-testid': testId,
          onChange: () => {
            if (sel.value === 'inherit') delete draft[prop];
            else draft[prop] = sel.value === 'true';
            onChange();
          },
        }, [
          el('option', { value: 'inherit', text: t('ui.designer.editor.inheritedOptionDefault'), selected: cur === 'inherit' }),
          el('option', { value: 'true', text: t('ui.common.yes'), selected: cur === 'true' }),
          el('option', { value: 'false', text: t('ui.common.no'), selected: cur === 'false' }),
        ]);
        return el('div', { className: 'field' }, [el('label', { text: t(labelKey) }), sel]);
      };
      bodyHost.appendChild(
        el('div', { className: 'form-grid' }, [
          mkTri('legend', 'ui.designer.editor.showLegend', 'chart-ext-legend'),
          mkTri('stacked', 'ui.designer.editor.stacked', 'chart-ext-stacked'),
        ]),
      );

      // Show inherited measures + measureOverrides (P12 #10)
      if (chain) {
        const inhMeasures = [];
        for (const l of getInheritedLayers(chain, draft.name)) {
          for (const m of l.artifact?.measures || []) {
            if (m.field && !inhMeasures.some((x) => x.measure.field === m.field)) {
              inhMeasures.push({ measure: m, layer: l.layer });
            }
          }
        }
        if (inhMeasures.length > 0) {
          bodyHost.appendChild(el('h3', { className: 'review-subheading', text: t('ui.designer.editor.inheritedMeasures') }));
          for (const { measure, layer } of inhMeasures) {
            const ovIdx = draft.measureOverrides.findIndex((o) => o.field === measure.field);
            const ov = ovIdx >= 0 ? draft.measureOverrides[ovIdx] : null;
            const upsertOv = (patch) => {
              const idx = draft.measureOverrides.findIndex((o) => o.field === measure.field);
              if (idx >= 0) Object.assign(draft.measureOverrides[idx], patch);
              else draft.measureOverrides.push({ field: measure.field, ...patch });
              onChange();
              redraw();
            };
            const lblIn = el('input', { type: 'text', className: 'input', disabled: readOnly, value: ov?.label ?? measure.label ?? '', 'data-testid': `chart-measure-override-label-${measure.field}`, onChange: () => upsertOv({ label: lblIn.value }) });
            const colIn = el('input', { type: 'text', className: 'input mono', disabled: readOnly, placeholder: t('ui.designer.editor.colorPlaceholder'), value: ov?.color ?? measure.color ?? '', onChange: () => upsertOv({ color: colIn.value.trim() }) });
            bodyHost.appendChild(
              el('div', { className: ov ? 'editor-row-card is-changed' : 'editor-row-card is-inherited' }, [
                el('div', { className: 'editor-row-head' }, [
                  el('strong', { text: measure.label || measure.field }),
                  el('div', { className: 'tag-list' }, [
                    el('span', { className: 'badge badge-info', text: t('ui.designer.inheritedTag', { layer }) }),
                    ov ? el('span', { className: 'badge badge-warning', text: t('ui.designer.changedTag') }) : null,
                    ov && !readOnly
                      ? el('button', {
                          type: 'button',
                          className: 'btn btn-quiet btn-sm',
                          text: t('ui.designer.resetOverride'),
                          onClick: () => { draft.measureOverrides.splice(ovIdx, 1); onChange(); redraw(); },
                        })
                      : null,
                  ]),
                ]),
                el('div', { className: 'form-grid' }, [
                  el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.labelOverride') }), lblIn]),
                  el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.color') }), colIn]),
                ]),
              ]),
            );
          }
        }
      }
    }

    // P12 #10: exclude fields already defined on inherited chart measures so Add never duplicates them.
    const inheritedMeasureFields = new Set();
    if (isExtension && chain) {
      for (const l of (Array.isArray(chain.layers) ? chain.layers : [])) {
        if (l?.artifact?.name === draft.name) continue;
        for (const im of (l?.artifact?.measures || [])) {
          if (im?.field) inheritedMeasureFields.add(im.field);
        }
      }
    }
    const availableOwnCols = cols.filter((c) => !inheritedMeasureFields.has(c.value));
    const colsForPicker = isExtension ? availableOwnCols : cols;

    // Own measures
    bodyHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.measures')} (${draft.measures.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'chart-add-measure',
              disabled: isExtension && colsForPicker.length === 0,
              text: `+ ${t('ui.designer.editor.addMeasure')}`,
              onClick: () => {
                draft.measures.push({ field: colsForPicker[0]?.value || '', label: '', color: '' });
                onChange();
                redraw();
              },
            })
          : null,
      ]),
    );
    draft.measures.forEach((m, i) => {
      const mField = colsForPicker.length
        ? el('select', {
            className: 'select',
            disabled: readOnly,
            'data-testid': `chart-measure-field-${i}`,
            onChange: () => { m.field = mField.value; onChange(); },
          }, [
            el('option', { value: '', text: t('ui.designer.editor.selectColumn') }),
            ...cols.map((c) => el('option', { value: c.value, text: c.label !== c.value ? `${c.label} (${c.value})` : c.label, selected: c.value === m.field })),
          ])
        : el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: m.field || '', 'data-testid': `chart-measure-field-${i}`, onInput: () => { m.field = mField.value.trim(); onChange(); } });
      const mLabel = el('input', { type: 'text', className: 'input', disabled: readOnly, value: m.label || '', onInput: () => { m.label = mLabel.value; onChange(); } });
      const mColor = el('input', { type: 'text', className: 'input mono', disabled: readOnly, placeholder: t('ui.designer.editor.colorPlaceholder'), value: m.color || '', onInput: () => { m.color = mColor.value.trim(); onChange(); } });
      bodyHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.sortColumn') }), mField]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), mLabel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.color') }), mColor]),
          ]),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', disabled: !isExtension && draft.measures.length === 1, text: t('ui.designer.editor.remove'), onClick: () => { draft.measures.splice(i, 1); onChange(); redraw(); } })
            : null,
        ]),
      );
    });
  };
  redraw();
  root.appendChild(bodyHost);
  return root;
}

// ============================================================================
// 3. DATA ENTITY & DATA ENTITY EXTENSION EDITOR (P12 #5 + #13 + C3)
// ============================================================================
export function renderDataEntityEditor({ draft: rawDraft, store, chain, isExtension, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['fields', 'lines', 'businessKey', 'lineExtensions'] });
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-dataEntityExtension' : 'editor-dataEntity' });
  const tables = store.catalog.tables || [];
  if (isExtension && chain) {
    root.appendChild(renderChainPills(chain));
  }

  let showSystemFields = false;

  const getRootTable = () => {
    if (!isExtension) return draft.rootTable || '';
    return (store.catalog.dataEntities || []).find((e) => e.name === draft.dataEntity)?.rootTable || chain?.effective?.rootTable || '';
  };

  const bodyHost = el('div', { className: 'form-stack' });
  const redraw = () => {
    clearNode(bodyHost);
    const rootTable = getRootTable();

    // P12 #5: Inherited fields on dataEntityExtension are marked inherited & disabled
    const inhFields = new Set();
    if (isExtension && chain) {
      for (const l of getInheritedLayers(chain, draft.name)) {
        (l.artifact?.fields || []).forEach((f) => inhFields.add(f));
      }
    }

    const fieldOpts = buildTableFieldOptions(store.catalog, rootTable, {
      showSystem: showSystemFields,
      alwaysInclude: [...(draft.fields || []), ...(draft.businessKey || []), ...inhFields],
    });

    if (!isExtension) {
      const rtSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': 'entity-root-table',
        onChange: () => {
          draft.rootTable = rtSel.value;
          const nextOpts = buildTableFieldOptions(store.catalog, draft.rootTable, { showSystem: false });
          if (nextOpts.length && draft.fields.length === 0) {
            draft.fields = [nextOpts[0].value];
            draft.businessKey = [nextOpts[0].value];
          }
          onChange();
          redraw();
        },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === draft.rootTable })),
      ]);

      const archCb = el('input', {
        type: 'checkbox',
        disabled: readOnly,
        checked: Boolean(draft.archiveEligible),
        'data-testid': 'entity-archive-eligible',
        onChange: () => { draft.archiveEligible = archCb.checked; onChange(); },
      });
      const dateSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': 'entity-business-date',
        onChange: () => { draft.businessDateField = dateSel.value || undefined; onChange(); },
      }, [
        el('option', { value: '', text: t('ui.common.none') }),
        ...fieldOpts.map((opt) => el('option', { value: opt.value, text: opt.label !== opt.value ? `${opt.label} (${opt.value})` : opt.label, selected: opt.value === draft.businessDateField })),
      ]);

      bodyHost.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.rootTable') }), rtSel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.businessDateField') }), dateSel]),
        ]),
      );
      bodyHost.appendChild(el('label', { className: 'checkbox-row' }, [archCb, t('ui.designer.editor.archiveEligible')]));
    }

    const sysCb = el('input', {
      type: 'checkbox',
      checked: showSystemFields,
      'data-testid': 'toggle-system-fields',
      onChange: () => {
        showSystemFields = sysCb.checked;
        redraw();
      },
    });
    bodyHost.appendChild(el('label', { className: 'checkbox-row' }, [sysCb, t('ui.designer.showSystemFields')]));

    if (!isExtension) {
      const bkBox = el('div', { className: 'multi-check-box' }, [
        el('strong', { className: 'section-mini-title', text: t('ui.designer.editor.businessKey') }),
        el('div', { className: 'tag-list' }, fieldOpts.map((opt) => {
          const cb = el('input', {
            type: 'checkbox',
            disabled: readOnly,
            checked: draft.businessKey.includes(opt.value),
            'data-testid': `entity-bk-${opt.value}`,
            onChange: () => {
              if (cb.checked) {
                if (!draft.businessKey.includes(opt.value)) draft.businessKey.push(opt.value);
                if (!draft.fields.includes(opt.value)) draft.fields.push(opt.value);
              } else {
                draft.businessKey = draft.businessKey.filter((x) => x !== opt.value);
              }
              onChange();
              redraw();
            },
          });
          return el('label', { className: 'checkbox-pill' }, [cb, el('span', { text: opt.label })]);
        })),
      ]);
      bodyHost.appendChild(bkBox);
    }

    // Exported/imported fields (P12 #5: inherited fields are disabled!)
    const fBox = el('div', { className: 'multi-check-box' }, [
      el('strong', { className: 'section-mini-title', text: t('ui.designer.editor.includedFields') }),
      el('div', { className: 'tag-list' }, fieldOpts.map((opt) => {
        const isInh = inhFields.has(opt.value);
        const cb = el('input', {
          type: 'checkbox',
          disabled: readOnly || isInh,
          checked: isInh || draft.fields.includes(opt.value),
          'data-testid': `entity-field-${opt.value}`,
          onChange: () => {
            if (isInh) return;
            if (cb.checked) {
              if (!draft.fields.includes(opt.value)) draft.fields.push(opt.value);
            } else {
              draft.fields = draft.fields.filter((x) => x !== opt.value);
            }
            onChange();
          },
        });
        return el('label', { className: isInh ? 'checkbox-pill is-inherited' : 'checkbox-pill' }, [
          cb,
          el('span', { text: opt.label }),
          isInh ? el('span', { className: 'badge badge-info', text: t('ui.designer.baseTag') }) : null,
        ]);
      })),
    ]);
    bodyHost.appendChild(fBox);

    // Child line tables (P12 #13)
    const linesHost = el('div', { className: 'form-stack', 'data-testid': 'entity-lines-editor' }, [
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.entityLines')} (${draft.lines.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'entity-add-line',
              text: `+ ${t('ui.designer.editor.addEntityLine')}`,
              onClick: () => {
                draft.lines.push({ name: `lines${draft.lines.length + 1}`, table: '', parentReference: '', fields: [], lineKeys: [] });
                onChange();
                redraw();
              },
            })
          : null,
      ]),
    ]);
    draft.lines.forEach((ln, li) => {
      const lnName = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: ln.name || '', onInput: () => { ln.name = lnName.value.trim(); onChange(); } });
      const lnTbl = el('select', { className: 'select', disabled: readOnly, onChange: () => { ln.table = lnTbl.value; onChange(); redraw(); } }, [
        el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === ln.table })),
      ]);
      const lnOpts = buildTableFieldOptions(store.catalog, ln.table, { showSystem: true });
      const lnRef = el('select', { className: 'select', disabled: readOnly, onChange: () => { ln.parentReference = lnRef.value; onChange(); } }, [
        el('option', { value: '', text: t('ui.designer.editor.selectRefField') }),
        ...lnOpts.map((o) => el('option', { value: o.value, text: o.label, selected: o.value === ln.parentReference })),
      ]);
      if (!Array.isArray(ln.fields)) ln.fields = [];
      if (!Array.isArray(ln.lineKeys)) ln.lineKeys = [];
      const lnFieldsIn = renderOrderedFieldPicker({
        values: [...ln.fields],
        options: lnOpts,
        readOnly,
        testId: `entity-line-${li}-fields`,
        onChange: (next) => { ln.fields = next; },
        onMutate: onChange,
      });
      const lnKeysIn = renderOrderedFieldPicker({
        values: [...ln.lineKeys],
        options: lnOpts,
        readOnly,
        testId: `entity-line-${li}-keys`,
        onChange: (next) => { ln.lineKeys = next; },
        onMutate: onChange,
      });

      linesHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.lineName') }), lnName]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.lineTable') }), lnTbl]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.refField') }), lnRef]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.includedFields') }), lnFieldsIn]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.lineKeys') }), lnKeysIn]),
          ]),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: t('ui.designer.editor.remove'), onClick: () => { draft.lines.splice(li, 1); onChange(); redraw(); } })
            : null,
        ]),
      );
    });
    bodyHost.appendChild(linesHost);
  };
  redraw();
  root.appendChild(bodyHost);
  return root;
}

// ============================================================================
// 4. SCRIPT, SCRIPT EXTENSION, FUNCTION, FUNCTION EXTENSION EDITOR (P12 #13)
// ============================================================================
export function renderCodeEditor({ draft: rawDraft, store, chain, kind, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { arrays: ['privileges'] });
  const root = el('div', { className: 'form-stack', 'data-testid': `editor-${kind}` });
  const isFn = kind === 'function';
  const isExt = kind.endsWith('Extension');

  root.appendChild(renderBanner({ type: 'warning', text: t('ui.designer.review.execBanner') }));
  if (isExt && chain) root.appendChild(renderChainPills(chain));

  if (isFn) {
    const modeSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'function-exec-mode',
      onChange: () => { draft.executionMode = modeSel.value; onChange(); },
    }, EXECUTION_MODES.map((m) =>
      el('option', { value: m, text: t(`ui.designer.editor.execMode.${m}`), selected: m === (draft.executionMode || 'transactional') }),
    ));
    root.appendChild(
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.execMode') }), modeSel]),
    );

    // Function privileges (P12 #13)
    const privs = store.catalog.privileges || [];
    const privBox = el('div', { className: 'multi-check-box', 'data-testid': 'function-privileges-box' }, [
      el('strong', { className: 'section-mini-title', text: t('ui.designer.editor.privilegesAccess') }),
      privs.length
        ? el('div', { className: 'tag-list' }, privs.map((p) => {
            const cb = el('input', {
              type: 'checkbox',
              disabled: readOnly,
              checked: draft.privileges.includes(p.name),
              'data-testid': `fn-priv-${p.name}`,
              onChange: () => {
                if (cb.checked) {
                  if (!draft.privileges.includes(p.name)) draft.privileges.push(p.name);
                } else {
                  draft.privileges = draft.privileges.filter((x) => x !== p.name);
                }
                onChange();
              },
            });
            return el('label', { className: 'checkbox-pill' }, [cb, el('span', { text: p.label || p.name })]);
          }))
        : el('p', { className: 'muted-text', text: t('ui.common.none') }),
    ]);
    root.appendChild(privBox);

    // Image input configuration (table, recordIdArgument, multiple — P12 #13)
    const tables = store.catalog.tables || [];
    const imgHost = el('div', { className: 'form-stack' });
    const redrawImg = () => {
      clearNode(imgHost);
      const imgTbl = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': 'function-image-table',
        onChange: () => {
          if (!imgTbl.value) delete draft.imageInput;
          else draft.imageInput = { recordIdArgument: 'id', multiple: false, ...(draft.imageInput || {}), table: imgTbl.value };
          onChange();
          redrawImg();
        },
      }, [
        el('option', { value: '', text: t('ui.designer.editor.noImageInput') }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === draft.imageInput?.table })),
      ]);
      const fields = [el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.imageInputTable') }), imgTbl])];
      if (draft.imageInput?.table) {
        const argIn = el('input', {
          type: 'text',
          className: 'input mono',
          disabled: readOnly,
          value: draft.imageInput.recordIdArgument || 'id',
          'data-testid': 'function-image-arg',
          onInput: () => { draft.imageInput.recordIdArgument = argIn.value.trim() || 'id'; onChange(); },
        });
        const multCb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: Boolean(draft.imageInput.multiple),
          onChange: () => { draft.imageInput.multiple = multCb.checked; onChange(); },
        });
        fields.push(
          el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.recordIdArg') }), argIn]),
          el('label', { className: 'checkbox-row' }, [multCb, t('ui.designer.editor.allowMultipleImages')]),
        );
      }
      imgHost.appendChild(el('div', { className: 'form-grid' }, fields));
    };
    redrawImg();
    root.appendChild(imgHost);
    root.appendChild(renderFunctionDefinition({ draft: rawDraft, catalog: store.catalog, readOnly, onChange }));
  }

  const codeArea = el('textarea', {
    className: 'textarea mono code-textarea',
    disabled: readOnly,
    rows: '12',
    'data-testid': 'artifact-code-textarea',
    onInput: () => { draft.code = codeArea.value; onChange(); },
  });
  codeArea.value = draft.code || '';

  root.appendChild(
    el('div', { className: 'field' }, [
      el('label', { text: t('ui.designer.editor.codeLabel') }),
      codeArea,
    ]),
  );
  return root;
}

// ============================================================================
// 5. TRANSLATION EDITOR (with live diagnostics)
// ============================================================================
export function renderTranslationEditor({ draft: rawDraft, store, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, { objects: { resources: () => ({}) } });
  const root = el('div', { className: 'form-stack', 'data-testid': 'editor-translation' });
  let filterText = '';

  const localeIn = el('input', {
    type: 'text',
    className: 'input mono',
    disabled: readOnly,
    placeholder: t('ui.designer.editor.localePlaceholder'),
    value: draft.locale || '',
    'data-testid': 'translation-locale-input',
    onInput: () => { draft.locale = localeIn.value.trim(); onChange(); },
  });

  const diagHost = el('div');
  const diagBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'translation-diag-btn',
    text: t('ui.designer.editor.translationDiag'),
    onClick: async () => {
      clearNode(diagHost);
      diagBtn.disabled = true;
      try {
        const res = await store.translationDiagnostics();
        const items = Array.isArray(res?.diagnostics) ? res.diagnostics : [];
        if (items.length === 0) {
          diagHost.appendChild(renderBanner({ type: 'success', text: t('ui.designer.editor.translationDiagOk') }));
        } else {
          diagHost.appendChild(
            renderBanner({
              type: 'warning',
              text: items.map((d) => `${d.code || ''}: ${d.message || JSON.stringify(d)}`).join('\n'),
            }),
          );
        }
      } catch (err) {
        diagHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
      } finally {
        diagBtn.disabled = false;
      }
    },
  });

  root.appendChild(
    el('div', { className: 'form-grid' }, [
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.localeTag') }), localeIn]),
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.diagnostics') }), diagBtn]),
    ]),
  );
  root.appendChild(diagHost);

  const searchIn = el('input', {
    type: 'search',
    className: 'input',
    placeholder: t('ui.designer.editor.filterResources'),
    'aria-label': t('ui.designer.editor.filterResources'),
    onInput: () => { filterText = searchIn.value.toLowerCase(); redrawTable(); },
  });
  const tableHost = el('div', { className: 'form-stack' });

  const redrawTable = () => {
    clearNode(tableHost);
    const entries = Object.entries(draft.resources).filter(([k, v]) =>
      !filterText || k.toLowerCase().includes(filterText) || String(v).toLowerCase().includes(filterText),
    );
    tableHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: t('ui.designer.editor.resourcesHeading', { count: Object.keys(draft.resources).length }) }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'translation-add-key',
              text: `+ ${t('ui.designer.editor.addResource')}`,
              onClick: () => {
                const key = `label.item_${Object.keys(draft.resources).length + 1}`;
                draft.resources[key] = '';
                onChange();
                redrawTable();
              },
            })
          : null,
      ]),
    );
    for (const [k, v] of entries) {
      let curKey = k;
      const kIn = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        value: k,
        'data-testid': `translation-key-${k}`,
        onChange: () => {
          const nk = kIn.value.trim();
          if (!nk || nk === curKey) return;
          const old = draft.resources[curKey];
          delete draft.resources[curKey];
          draft.resources[nk] = old;
          curKey = nk;
          onChange();
          redrawTable();
        },
      });
      const vIn = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        value: String(v ?? ''),
        'data-testid': `translation-val-${k}`,
        onInput: () => { draft.resources[curKey] = vIn.value; onChange(); },
      });
      tableHost.appendChild(
        el('div', { className: 'schema-kv-row' }, [
          kIn,
          vIn,
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                'aria-label': t('ui.designer.editor.remove'),
                text: '×',
                onClick: () => { delete draft.resources[curKey]; onChange(); redrawTable(); },
              })
            : null,
        ]),
      );
    }
  };

  root.appendChild(searchIn);
  redrawTable();
  root.appendChild(tableHost);
  return root;
}

// ============================================================================
// 6. REPORT STRUCTURED EDITOR (P12 #13 & #19: margins, custom size, params, lineSources)
// ============================================================================
export function renderReportEditor({ draft: rawDraft, store, readOnly, onChange }) {
  return renderReportDesigner({ draft: rawDraft, store, readOnly, onChange });
}

function _legacyReportEditorUnused({ draft: rawDraft, store, readOnly, onChange }) {
  const draft = createRenderDraft(rawDraft, {
    arrays: ['bands', 'lineSources', 'parameters', 'privileges'],
    objects: { page: () => ({ size: 'A4', orientation: 'portrait', margins: [20, 20, 20, 20] }) },
  });
  const root = el('div', { className: 'form-stack', 'data-testid': 'editor-report' });
  const tables = store.catalog.tables || [];
  if (rawDraft.page && typeof rawDraft.page === 'object' && (!Array.isArray(rawDraft.page.margins) || rawDraft.page.margins.length !== 4)) {
    // Rendering fallback only — do not mutate untouched page.margins on open.
  }

  root.appendChild(renderBanner({ type: 'info', text: t('ui.designer.editor.reportCanvasNote') }));

  const valHost = el('div');
  const valBtn = el('button', {
    type: 'button',
    className: 'btn btn-sm',
    'data-testid': 'report-validate-btn',
    text: t('ui.designer.editor.validateReport'),
    onClick: async () => {
      clearNode(valHost);
      valBtn.disabled = true;
      try {
        const res = await store.validateReport(draft);
        if (res?.valid) {
          valHost.appendChild(
            renderBanner({
              type: 'success',
              text: t('ui.designer.editor.reportValidSummary', {
                bands: res.summary?.bands ?? 0,
                elements: res.summary?.elements ?? 0,
              }),
            }),
          );
        } else {
          const msg = (res?.diagnostics || []).map((d) => `${d.path || '/'}: ${d.message}`).join('\n');
          valHost.appendChild(renderBanner({ type: 'error', text: msg || t('ui.designer.editor.reportInvalid') }));
        }
      } catch (err) {
        valHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
      } finally {
        valBtn.disabled = false;
      }
    },
  });

  const pageConfigHost = el('div', { className: 'form-stack' });
  const redrawPageConfig = () => {
    clearNode(pageConfigHost);

    const dsSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'report-datasource-select',
      onChange: () => { draft.dataSource = dsSel.value; onChange(); },
    }, [
      el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
      ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === draft.dataSource })),
    ]);

    const fontIn = el('input', {
      type: 'text',
      className: 'input',
      disabled: readOnly,
      value: draft.defaultFont || 'NotoSansThai',
      onInput: () => { draft.defaultFont = fontIn.value.trim(); onChange(); },
    });

    const unitSel = el('select', {
      className: 'select',
      disabled: readOnly,
      onChange: () => { draft.designUnit = unitSel.value; onChange(); },
    }, ['cm', 'in', 'px'].map((u) => el('option', { value: u, text: u, selected: u === (draft.designUnit || 'cm') })));

    const sizeSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'report-page-size',
      onChange: () => {
        draft.page.size = sizeSel.value;
        if (draft.page.size === 'Custom') {
          if (!draft.page.width) draft.page.width = 210;
          if (!draft.page.height) draft.page.height = 297;
        } else {
          delete draft.page.width;
          delete draft.page.height;
        }
        onChange();
        redrawPageConfig();
      },
    }, ['A3', 'A4', 'A5', 'Letter', 'Legal', 'Custom'].map((sz) => el('option', { value: sz, text: sz, selected: sz === (draft.page.size || 'A4') })));

    const orientSel = el('select', {
      className: 'select',
      disabled: readOnly,
      onChange: () => { draft.page.orientation = orientSel.value; onChange(); },
    }, ['portrait', 'landscape'].map((o) => el('option', { value: o, text: t(`ui.designer.editor.orient.${o}`), selected: o === (draft.page.orientation || 'portrait') })));

    const gridItems = [
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.sourceTable') }), dsSel]),
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.defaultFont') }), fontIn]),
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.designUnit') }), unitSel]),
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.pageSize') }), sizeSel]),
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.orientation') }), orientSel]),
      el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.validateReport') }), valBtn]),
    ];

    // P12 #19: Custom page size exposes width & height; fallback matches src/meta/report_layout.rs (595 × 842).
    if (draft.page.size === 'Custom') {
      const wIn = el('input', {
        type: 'number',
        step: 'any',
        min: '1',
        className: 'input',
        disabled: readOnly,
        value: String(draft.page.width ?? 595),
        'data-testid': 'report-custom-width',
        onInput: () => { const n = Number(wIn.value); if (n > 0) { draft.page.width = n; onChange(); } },
      });
      const hIn = el('input', {
        type: 'number',
        step: 'any',
        min: '1',
        className: 'input',
        disabled: readOnly,
        value: String(draft.page.height ?? 842),
        'data-testid': 'report-custom-height',
        onInput: () => { const n = Number(hIn.value); if (n > 0) { draft.page.height = n; onChange(); } },
      });
      gridItems.push(
        el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.customWidth') }), wIn]),
        el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.customHeight') }), hIn]),
      );
    }

    pageConfigHost.appendChild(el('div', { className: 'form-grid' }, gridItems));

    // P12 #13: Margins (4 numeric inputs)
    const marginLabels = [
      'ui.designer.editor.marginTop',
      'ui.designer.editor.marginRight',
      'ui.designer.editor.marginBottom',
      'ui.designer.editor.marginLeft',
    ];
    const currentMargins = Array.isArray(draft.page.margins) && draft.page.margins.length === 4
      ? draft.page.margins
      : [20, 20, 20, 20];
    pageConfigHost.appendChild(
      el('div', { className: 'editor-row-card' }, [
        el('strong', { text: t('ui.designer.editor.margins') }),
        el('div', { className: 'form-grid' }, marginLabels.map((lblKey, mi) => {
          const mIn = el('input', {
            type: 'number',
            step: 'any',
            className: 'input',
            disabled: readOnly,
            value: String(currentMargins[mi] ?? 20),
            'data-testid': `report-margin-${mi}`,
            onInput: () => {
              const n = Number(mIn.value);
              if (!Number.isNaN(n)) {
                if (!Array.isArray(draft.page.margins) || draft.page.margins.length !== 4) {
                  draft.page.margins = [...currentMargins];
                }
                draft.page.margins[mi] = n;
                onChange();
              }
            },
          });
          return el('div', { className: 'field' }, [el('label', { text: t(lblKey) }), mIn]);
        })),
      ]),
    );
  };
  redrawPageConfig();
  root.appendChild(pageConfigHost);
  root.appendChild(valHost);

  // Report parameters (P12 #13)
  const rParamsHost = el('div', { className: 'form-stack', 'data-testid': 'report-params-editor' });
  const redrawRParams = () => {
    clearNode(rParamsHost);
    rParamsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.reportParams')} (${draft.parameters.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'report-add-param',
              text: `+ ${t('ui.designer.editor.addParam')}`,
              onClick: () => {
                draft.parameters.push({ field: 'name', operator: 'eq', label: '', required: false });
                onChange();
                redrawRParams();
              },
            })
          : null,
      ]),
    );
    draft.parameters.forEach((p, pi) => {
      const pField = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: p.field || '', onInput: () => { p.field = pField.value.trim(); onChange(); } });
      const pOp = el('select', { className: 'select', disabled: readOnly, onChange: () => { p.operator = pOp.value; onChange(); } }, ['eq', 'from', 'to'].map((op) => el('option', { value: op, text: t(`ui.designer.editor.op.${op}`), selected: op === (p.operator || 'eq') })));
      const pLbl = el('input', { type: 'text', className: 'input', disabled: readOnly, value: p.label || '', onInput: () => { p.label = pLbl.value; onChange(); } });
      const pReq = el('input', { type: 'checkbox', disabled: readOnly, checked: Boolean(p.required), onChange: () => { p.required = pReq.checked; onChange(); } });
      rParamsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.fieldName') }), pField]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.operator') }), pOp]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.displayName') }), pLbl]),
          ]),
          el('div', { className: 'row-actions' }, [
            el('label', { className: 'checkbox-row' }, [pReq, t('ui.common.required')]),
            !readOnly
              ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: t('ui.designer.editor.remove'), onClick: () => { draft.parameters.splice(pi, 1); onChange(); redrawRParams(); } })
              : null,
          ]),
        ]),
      );
    });
  };
  redrawRParams();
  root.appendChild(rParamsHost);

  // Report lineSources (P12 #13)
  const rLinesHost = el('div', { className: 'form-stack', 'data-testid': 'report-linesources-editor' });
  const redrawRLines = () => {
    clearNode(rLinesHost);
    rLinesHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.reportLineSources')} (${draft.lineSources.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'report-add-linesource',
              text: `+ ${t('ui.designer.editor.addLineSource')}`,
              onClick: () => {
                draft.lineSources.push({ table: '', refField: '', bands: [{ kind: 'detail', height: 12, elements: [] }] });
                onChange();
                redrawRLines();
              },
            })
          : null,
      ]),
    );
    draft.lineSources.forEach((ls, lsi) => {
      const lsTbl = el('select', { className: 'select', disabled: readOnly, onChange: () => { ls.table = lsTbl.value; onChange(); redrawRLines(); } }, [
        el('option', { value: '', text: t('ui.designer.editor.selectTable') }),
        ...tables.map((tb) => el('option', { value: tb.name, text: tb.label ? `${tb.label} (${tb.name})` : tb.name, selected: tb.name === ls.table })),
      ]);
      const lsOpts = buildTableFieldOptions(store.catalog, ls.table, { showSystem: true });
      const lsRef = el('select', { className: 'select', disabled: readOnly, onChange: () => { ls.refField = lsRef.value; onChange(); } }, [
        el('option', { value: '', text: t('ui.designer.editor.selectRefField') }),
        ...lsOpts.map((o) => el('option', { value: o.value, text: o.label, selected: o.value === ls.refField })),
      ]);
      rLinesHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.lineTable') }), lsTbl]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.refField') }), lsRef]),
          ]),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: t('ui.designer.editor.remove'), onClick: () => { draft.lineSources.splice(lsi, 1); onChange(); redrawRLines(); } })
            : null,
        ]),
      );
    });
  };
  redrawRLines();
  root.appendChild(rLinesHost);

  // Bands editor
  const bandsHost = el('div', { className: 'form-stack' });
  const redrawBands = () => {
    clearNode(bandsHost);
    bandsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.designer.editor.bands')} (${draft.bands.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'report-add-band',
              text: `+ ${t('ui.designer.editor.addBand')}`,
              onClick: () => {
                draft.bands.push({ kind: 'detail', height: 15, elements: [] });
                onChange();
                redrawBands();
              },
            })
          : null,
      ]),
    );
    draft.bands.forEach((b, bi) => {
      b.elements = Array.isArray(b.elements) ? b.elements : [];
      const bKind = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { b.kind = bKind.value; onChange(); },
      }, REPORT_BAND_KINDS.map((k) => el('option', { value: k, text: t(`ui.designer.editor.band.${k}`), selected: k === b.kind })));
      const bHeight = el('input', {
        type: 'number',
        className: 'input',
        disabled: readOnly,
        value: String(b.height ?? 15),
        onInput: () => { b.height = Number(bHeight.value) || 10; onChange(); },
      });

      const elList = el('div', { className: 'form-stack' });
      b.elements.forEach((elem, ei) => {
        const eType = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => {
            elem.type = eType.value;
            if (elem.type === 'text') { elem.text = elem.text || t('ui.designer.editor.textPlaceholder'); delete elem.field; }
            else if (elem.type === 'field') { elem.field = elem.field || 'name'; delete elem.text; }
            onChange();
            redrawBands();
          },
        }, ['text', 'field', 'line'].map((tp) => el('option', { value: tp, text: t(`ui.designer.editor.elemType.${tp}`), selected: tp === elem.type })));
        const valInput = elem.type === 'field'
          ? el('input', { type: 'text', className: 'input mono', disabled: readOnly, placeholder: t('ui.designer.editor.fieldName'), value: elem.field || '', onInput: () => { elem.field = valInput.value.trim(); onChange(); } })
          : elem.type === 'text'
            ? el('input', { type: 'text', className: 'input', disabled: readOnly, placeholder: t('ui.designer.editor.textPlaceholder'), value: elem.text || '', onInput: () => { elem.text = valInput.value; onChange(); } })
            : null;
        elList.appendChild(
          el('div', { className: 'schema-kv-row' }, [
            eType,
            valInput || el('span', { className: 'muted-text', text: t('ui.designer.editor.horizontalLine') }),
            !readOnly
              ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', 'aria-label': t('ui.designer.editor.remove'), text: '×', onClick: () => { b.elements.splice(ei, 1); onChange(); redrawBands(); } })
              : null,
          ]),
        );
      });

      bandsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.bandKind') }), bKind]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.height') }), bHeight]),
          ]),
          elList,
          !readOnly
            ? el('div', { className: 'row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  text: `+ ${t('ui.designer.editor.addElement')}`,
                  onClick: () => {
                    b.elements.push({ id: stableId('el'), type: 'text', text: t('ui.designer.editor.textPlaceholder'), x: 0, y: 0, width: 60, height: 8 });
                    onChange();
                    redrawBands();
                  },
                }),
                el('button', {
                  type: 'button',
                  className: 'btn btn-quiet btn-sm',
                  disabled: draft.bands.length === 1,
                  text: t('ui.designer.editor.remove'),
                  onClick: () => { draft.bands.splice(bi, 1); onChange(); redrawBands(); },
                }),
              ])
            : null,
        ]),
      );
    });
  };
  redrawBands();
  root.appendChild(bandsHost);
  return root;
}
