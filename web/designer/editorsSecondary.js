/**
 * Purpose-built structured editors for:
 *   view, viewExtension, chart, chartExtension, dataEntity, dataEntityExtension,
 *   script, scriptExtension, function, functionExtension, translation, report.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { ApiError } from '../core/api.js';
import {
  CHART_TYPES,
  EXECUTION_MODES,
  REPORT_BAND_KINDS,
  SYSTEM_FIELDS,
  stableId,
} from './model.js';

function tableFieldsFor(catalog, tableName) {
  const tbl = (catalog.tables || []).find((x) => x.name === tableName);
  const custom = Array.isArray(tbl?.fields) ? tbl.fields.map((f) => f.name) : [];
  return [...custom, ...SYSTEM_FIELDS.filter((sf) => !custom.includes(sf))];
}

function renderChainPills(chain) {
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

// ============================================================================
// 1. VIEW & VIEW EXTENSION EDITOR
// ============================================================================
export function renderViewEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-viewExtension' : 'editor-view' });
  const tables = (store.catalog.tables || []).map((tb) => tb.name);
  if (!isExtension) {
    draft.source = draft.source && typeof draft.source === 'object' ? draft.source : { table: '', alias: 't' };
  }
  draft.joins = Array.isArray(draft.joins) ? draft.joins : [];
  draft.columns = Array.isArray(draft.columns) ? draft.columns : [];
  draft.filters = Array.isArray(draft.filters) ? draft.filters : [];
  draft.orderBy = Array.isArray(draft.orderBy) ? draft.orderBy : [];
  if (!isExtension) {
    draft.parameters = Array.isArray(draft.parameters) ? draft.parameters : [];
    draft.groupBy = Array.isArray(draft.groupBy) ? draft.groupBy : [];
  } else {
    draft.columnOverrides = Array.isArray(draft.columnOverrides) ? draft.columnOverrides : [];
    if (chain) root.appendChild(renderChainPills(chain));
  }

  // Source table + alias (base view)
  if (!isExtension) {
    const srcTbl = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'view-source-table',
      onChange: () => { draft.source.table = srcTbl.value; onChange(); },
    }, [
      el('option', { value: '', text: '— Select source table —' }),
      ...tables.map((n) => el('option', { value: n, text: n, selected: n === draft.source.table })),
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
        el('div', { className: 'field' }, [el('label', { text: 'Source table *' }), srcTbl]),
        el('div', { className: 'field' }, [el('label', { text: 'Source alias *' }), srcAlias]),
      ]),
    );
  }

  // Joins
  const joinsHost = el('div', { className: 'form-stack' });
  const redrawJoins = () => {
    clearNode(joinsHost);
    joinsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `Joins (${draft.joins.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: `+ ${t('ui.designer.editor.addJoin')}`,
              onClick: () => {
                draft.joins.push({ type: 'left', table: tables[0] || '', alias: `j${draft.joins.length + 1}`, on: { left: 't.id', right: `j${draft.joins.length + 1}.id` } });
                onChange();
                redrawJoins();
              },
            })
          : null,
      ]),
    );
    draft.joins.forEach((jn, i) => {
      jn.on = jn.on || { left: '', right: '' };
      const jType = el('select', { className: 'select', disabled: readOnly, onChange: () => { jn.type = jType.value; onChange(); } }, ['inner', 'left'].map((tp) => el('option', { value: tp, text: tp, selected: tp === jn.type })));
      const jTbl = el('select', { className: 'select', disabled: readOnly, onChange: () => { jn.table = jTbl.value; onChange(); } }, [
        el('option', { value: '', text: '— Table —' }),
        ...tables.map((n) => el('option', { value: n, text: n, selected: n === jn.table })),
      ]);
      const jAlias = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: jn.alias || '', onInput: () => { jn.alias = jAlias.value.trim(); onChange(); } });
      const jLeft = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: jn.on.left || '', onInput: () => { jn.on.left = jLeft.value.trim(); onChange(); } });
      const jRight = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: jn.on.right || '', onInput: () => { jn.on.right = jRight.value.trim(); onChange(); } });
      joinsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Join type' }), jType]),
            el('div', { className: 'field' }, [el('label', { text: 'Table' }), jTbl]),
            el('div', { className: 'field' }, [el('label', { text: 'Alias' }), jAlias]),
            el('div', { className: 'field' }, [el('label', { text: 'On left' }), jLeft]),
            el('div', { className: 'field' }, [el('label', { text: 'On right' }), jRight]),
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
        el('strong', { text: `Columns (${draft.columns.length})` }),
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
      }, ['field', 'aggregate'].map((tp) => el('option', { value: tp, text: tp, selected: tp === (col.expression.type || 'field') })));
      const eRef = el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: col.expression.ref || '', 'data-testid': `view-col-ref-${i}`, onInput: () => { col.expression.ref = eRef.value.trim(); onChange(); } });
      const fnField = col.expression.type === 'aggregate'
        ? el('div', { className: 'field' }, [
            el('label', { text: 'Aggregate fn' }),
            (() => {
              const s = el('select', { className: 'select', disabled: readOnly, onChange: () => { col.expression.fn = s.value; onChange(); } }, ['count', 'sum', 'avg', 'min', 'max'].map((f) => el('option', { value: f, text: f, selected: f === col.expression.fn })));
              return s;
            })(),
          ])
        : null;
      colsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Column name' }), cName]),
            el('div', { className: 'field' }, [el('label', { text: 'Label' }), cLabel]),
            el('div', { className: 'field' }, [el('label', { text: 'Expression type' }), eType]),
            fnField,
            el('div', { className: 'field' }, [el('label', { text: 'Field ref (alias.field)' }), eRef]),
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

  return root;
}

// ============================================================================
// 2. CHART & CHART EXTENSION EDITOR
// ============================================================================
export function renderChartEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-chartExtension' : 'editor-chart' });
  const views = store.catalog.views || [];
  draft.measures = Array.isArray(draft.measures) ? draft.measures : [];
  if (isExtension) {
    draft.measureOverrides = Array.isArray(draft.measureOverrides) ? draft.measureOverrides : [];
    if (chain) root.appendChild(renderChainPills(chain));
  }

  const getViewColumns = () => {
    const viewName = isExtension
      ? ((store.catalog.charts || []).find((c) => c.name === draft.chart)?.view || chain?.effective?.view || '')
      : (draft.view || '');
    const vw = views.find((v) => v.name === viewName);
    return Array.isArray(vw?.columns) ? vw.columns.map((c) => c.name) : [];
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
      }, CHART_TYPES.map((ct) => el('option', { value: ct, text: ct, selected: ct === draft.type })));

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
        el('option', { value: '', text: '— Select view —' }),
        ...views.map((v) => el('option', { value: v.name, text: `${v.label || v.name} (${v.name})`, selected: v.name === draft.view })),
      ]);

      const dimSel = el('select', {
        className: 'select',
        disabled: readOnly || draft.type === 'kpi',
        'data-testid': 'chart-dimension-select',
        onChange: () => { draft.dimension = dimSel.value; onChange(); },
      }, [
        el('option', { value: '', text: '— Select dimension column —' }),
        ...cols.map((c) => el('option', { value: c, text: c, selected: c === draft.dimension })),
      ]);

      bodyHost.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: 'Chart type *' }), typeSel]),
          el('div', { className: 'field' }, [el('label', { text: 'View *' }), viewSel]),
          draft.type !== 'kpi' ? el('div', { className: 'field' }, [el('label', { text: 'Dimension *' }), dimSel]) : null,
        ]),
      );
    }

    const legCb = el('input', { type: 'checkbox', disabled: readOnly, checked: draft.legend !== false, onChange: () => { draft.legend = legCb.checked; onChange(); } });
    const stkCb = el('input', { type: 'checkbox', disabled: readOnly, checked: Boolean(draft.stacked), onChange: () => { draft.stacked = stkCb.checked; onChange(); } });
    bodyHost.appendChild(
      el('div', { className: 'tag-list' }, [
        el('label', { className: 'checkbox-row' }, [legCb, 'Show legend']),
        el('label', { className: 'checkbox-row' }, [stkCb, 'Stacked']),
      ]),
    );

    // Measures
    bodyHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `Measures (${draft.measures.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'chart-add-measure',
              text: `+ ${t('ui.designer.editor.addMeasure')}`,
              onClick: () => {
                draft.measures.push({ field: cols[0] || '', label: '', color: '' });
                onChange();
                redraw();
              },
            })
          : null,
      ]),
    );
    draft.measures.forEach((m, i) => {
      const mField = cols.length
        ? el('select', {
            className: 'select',
            disabled: readOnly,
            'data-testid': `chart-measure-field-${i}`,
            onChange: () => { m.field = mField.value; onChange(); },
          }, [
            el('option', { value: '', text: '— Column —' }),
            ...cols.map((c) => el('option', { value: c, text: c, selected: c === m.field })),
          ])
        : el('input', { type: 'text', className: 'input mono', disabled: readOnly, value: m.field || '', 'data-testid': `chart-measure-field-${i}`, onInput: () => { m.field = mField.value.trim(); onChange(); } });
      const mLabel = el('input', { type: 'text', className: 'input', disabled: readOnly, value: m.label || '', onInput: () => { m.label = mLabel.value; onChange(); } });
      const mColor = el('input', { type: 'text', className: 'input mono', disabled: readOnly, placeholder: '#3730a3', value: m.color || '', onInput: () => { m.color = mColor.value.trim(); onChange(); } });
      bodyHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Field' }), mField]),
            el('div', { className: 'field' }, [el('label', { text: 'Label' }), mLabel]),
            el('div', { className: 'field' }, [el('label', { text: 'Color' }), mColor]),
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
// 3. DATA ENTITY & DATA ENTITY EXTENSION EDITOR
// ============================================================================
export function renderDataEntityEditor({ draft, store, chain, isExtension, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': isExtension ? 'editor-dataEntityExtension' : 'editor-dataEntity' });
  const tables = (store.catalog.tables || []).map((tb) => tb.name);
  draft.fields = Array.isArray(draft.fields) ? draft.fields : [];
  draft.lines = Array.isArray(draft.lines) ? draft.lines : [];
  if (!isExtension) draft.businessKey = Array.isArray(draft.businessKey) ? draft.businessKey : [];
  else {
    draft.lineExtensions = Array.isArray(draft.lineExtensions) ? draft.lineExtensions : [];
    if (chain) root.appendChild(renderChainPills(chain));
  }

  const getRootTable = () => {
    if (!isExtension) return draft.rootTable || '';
    return (store.catalog.dataEntities || []).find((e) => e.name === draft.dataEntity)?.rootTable || chain?.effective?.rootTable || '';
  };

  const bodyHost = el('div', { className: 'form-stack' });
  const redraw = () => {
    clearNode(bodyHost);
    const rootTable = getRootTable();
    const fields = tableFieldsFor(store.catalog, rootTable);

    if (!isExtension) {
      const rtSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': 'entity-root-table',
        onChange: () => {
          draft.rootTable = rtSel.value;
          const nextFields = tableFieldsFor(store.catalog, draft.rootTable);
          if (nextFields.length && draft.fields.length === 0) {
            draft.fields = [nextFields[0]];
            draft.businessKey = [nextFields[0]];
          }
          onChange();
          redraw();
        },
      }, [
        el('option', { value: '', text: '— Select root table —' }),
        ...tables.map((n) => el('option', { value: n, text: n, selected: n === draft.rootTable })),
      ]);

      const archCb = el('input', {
        type: 'checkbox',
        disabled: readOnly,
        checked: Boolean(draft.archiveEligible),
        onChange: () => { draft.archiveEligible = archCb.checked; onChange(); },
      });
      const dateSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { draft.businessDateField = dateSel.value || undefined; onChange(); },
      }, [
        el('option', { value: '', text: '— None —' }),
        ...fields.map((fn) => el('option', { value: fn, text: fn, selected: fn === draft.businessDateField })),
      ]);

      bodyHost.appendChild(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: 'Root table *' }), rtSel]),
          el('div', { className: 'field' }, [el('label', { text: 'Business date field' }), dateSel]),
        ]),
      );
      bodyHost.appendChild(el('label', { className: 'checkbox-row' }, [archCb, 'Archive eligible']));

      // Business key checkboxes (automatically ensures key is in fields)
      const bkBox = el('div', { className: 'multi-check-box' }, [
        el('strong', { className: 'section-mini-title', text: 'Business key *' }),
        el('div', { className: 'tag-list' }, fields.map((fn) => {
          const cb = el('input', {
            type: 'checkbox',
            disabled: readOnly,
            checked: draft.businessKey.includes(fn),
            'data-testid': `entity-bk-${fn}`,
            onChange: () => {
              if (cb.checked) {
                if (!draft.businessKey.includes(fn)) draft.businessKey.push(fn);
                if (!draft.fields.includes(fn)) draft.fields.push(fn);
              } else {
                draft.businessKey = draft.businessKey.filter((x) => x !== fn);
              }
              onChange();
              redraw();
            },
          });
          return el('label', { className: 'checkbox-pill' }, [cb, fn]);
        })),
      ]);
      bodyHost.appendChild(bkBox);
    }

    // Exported/imported fields
    const fBox = el('div', { className: 'multi-check-box' }, [
      el('strong', { className: 'section-mini-title', text: 'Included fields *' }),
      el('div', { className: 'tag-list' }, fields.map((fn) => {
        const cb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: draft.fields.includes(fn),
          'data-testid': `entity-field-${fn}`,
          onChange: () => {
            if (cb.checked) {
              if (!draft.fields.includes(fn)) draft.fields.push(fn);
            } else {
              draft.fields = draft.fields.filter((x) => x !== fn);
            }
            onChange();
          },
        });
        return el('label', { className: 'checkbox-pill' }, [cb, fn]);
      })),
    ]);
    bodyHost.appendChild(fBox);
  };
  redraw();
  root.appendChild(bodyHost);
  return root;
}

// ============================================================================
// 4. SCRIPT, SCRIPT EXTENSION, FUNCTION, FUNCTION EXTENSION EDITOR
// ============================================================================
export function renderCodeEditor({ draft, store, chain, kind, readOnly, onChange }) {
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
      el('option', { value: m, text: m, selected: m === (draft.executionMode || 'transactional') }),
    ));
    root.appendChild(
      el('div', { className: 'field' }, [el('label', { text: 'Execution mode' }), modeSel]),
    );

    const tables = (store.catalog.tables || []).map((tb) => tb.name);
    const imgTbl = el('select', {
      className: 'select',
      disabled: readOnly,
      onChange: () => {
        if (!imgTbl.value) delete draft.imageInput;
        else draft.imageInput = { ...(draft.imageInput || { recordIdArgument: 'id', multiple: false }), table: imgTbl.value };
        onChange();
      },
    }, [
      el('option', { value: '', text: '— No image input —' }),
      ...tables.map((n) => el('option', { value: n, text: n, selected: n === draft.imageInput?.table })),
    ]);
    root.appendChild(el('div', { className: 'field' }, [el('label', { text: 'Image input table (optional)' }), imgTbl]));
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
      el('label', { text: 'JavaScript code *' }),
      codeArea,
    ]),
  );
  return root;
}

// ============================================================================
// 5. TRANSLATION EDITOR (with live diagnostics)
// ============================================================================
export function renderTranslationEditor({ draft, store, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': 'editor-translation' });
  draft.resources = draft.resources && typeof draft.resources === 'object' ? draft.resources : {};
  let filterText = '';

  const localeIn = el('input', {
    type: 'text',
    className: 'input mono',
    disabled: readOnly,
    placeholder: 'th or th-TH or en',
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
          diagHost.appendChild(renderBanner({ type: 'success', text: 'No translation diagnostics reported.' }));
        } else {
          diagHost.appendChild(
            renderBanner({
              type: 'warning',
              text: items.map((d) => `${d.code || 'info'}: ${d.message || JSON.stringify(d)}`).join('\n'),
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
      el('div', { className: 'field' }, [el('label', { text: 'Locale tag *' }), localeIn]),
      el('div', { className: 'field' }, [el('label', { text: 'Diagnostics' }), diagBtn]),
    ]),
  );
  root.appendChild(diagHost);

  const searchIn = el('input', {
    type: 'search',
    className: 'input',
    placeholder: 'Filter resource keys…',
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
        el('strong', { text: `Resources (${Object.keys(draft.resources).length})` }),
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
// 6. REPORT STRUCTURED EDITOR (with live /api/designer/reports/validate)
// ============================================================================
export function renderReportEditor({ draft, store, readOnly, onChange }) {
  const root = el('div', { className: 'form-stack', 'data-testid': 'editor-report' });
  const tables = (store.catalog.tables || []).map((tb) => tb.name);
  draft.page = draft.page || { size: 'A4', orientation: 'portrait', margins: [20, 20, 20, 20] };
  draft.bands = Array.isArray(draft.bands) ? draft.bands : [];
  draft.lineSources = Array.isArray(draft.lineSources) ? draft.lineSources : [];
  draft.parameters = Array.isArray(draft.parameters) ? draft.parameters : [];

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
              text: `Report valid (${res.summary?.bands ?? 0} bands, ${res.summary?.elements ?? 0} elements).`,
            }),
          );
        } else {
          const msg = (res?.diagnostics || []).map((d) => `${d.path || '/'}: ${d.message}`).join('\n');
          valHost.appendChild(renderBanner({ type: 'error', text: msg || 'Report validation failed.' }));
        }
      } catch (err) {
        valHost.appendChild(renderBanner({ type: 'error', text: err instanceof ApiError ? err.message : String(err) }));
      } finally {
        valBtn.disabled = false;
      }
    },
  });

  const dsSel = el('select', {
    className: 'select',
    disabled: readOnly,
    'data-testid': 'report-datasource-select',
    onChange: () => { draft.dataSource = dsSel.value; onChange(); },
  }, [
    el('option', { value: '', text: '— Select data source table —' }),
    ...tables.map((n) => el('option', { value: n, text: n, selected: n === draft.dataSource })),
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
    onChange: () => { draft.page.size = sizeSel.value; onChange(); },
  }, ['A3', 'A4', 'A5', 'Letter', 'Legal', 'Custom'].map((sz) => el('option', { value: sz, text: sz, selected: sz === (draft.page.size || 'A4') })));

  const orientSel = el('select', {
    className: 'select',
    disabled: readOnly,
    onChange: () => { draft.page.orientation = orientSel.value; onChange(); },
  }, ['portrait', 'landscape'].map((o) => el('option', { value: o, text: o, selected: o === (draft.page.orientation || 'portrait') })));

  root.appendChild(
    el('div', { className: 'form-grid' }, [
      el('div', { className: 'field' }, [el('label', { text: 'Data source table *' }), dsSel]),
      el('div', { className: 'field' }, [el('label', { text: 'Default font' }), fontIn]),
      el('div', { className: 'field' }, [el('label', { text: 'Design unit' }), unitSel]),
      el('div', { className: 'field' }, [el('label', { text: 'Page size' }), sizeSel]),
      el('div', { className: 'field' }, [el('label', { text: 'Orientation' }), orientSel]),
      el('div', { className: 'field' }, [el('label', { text: 'Validation' }), valBtn]),
    ]),
  );
  root.appendChild(valHost);

  // Bands editor
  const bandsHost = el('div', { className: 'form-stack' });
  const redrawBands = () => {
    clearNode(bandsHost);
    bandsHost.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `Bands (${draft.bands.length})` }),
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
      }, REPORT_BAND_KINDS.map((k) => el('option', { value: k, text: k, selected: k === b.kind })));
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
            if (elem.type === 'text') { elem.text = elem.text || 'Label'; delete elem.field; }
            else if (elem.type === 'field') { elem.field = elem.field || 'name'; delete elem.text; }
            onChange();
            redrawBands();
          },
        }, ['text', 'field', 'line'].map((tp) => el('option', { value: tp, text: tp, selected: tp === elem.type })));
        const valInput = elem.type === 'field'
          ? el('input', { type: 'text', className: 'input mono', disabled: readOnly, placeholder: 'fieldName', value: elem.field || '', onInput: () => { elem.field = valInput.value.trim(); onChange(); } })
          : elem.type === 'text'
            ? el('input', { type: 'text', className: 'input', disabled: readOnly, placeholder: 'Text', value: elem.text || '', onInput: () => { elem.text = valInput.value; onChange(); } })
            : null;
        elList.appendChild(
          el('div', { className: 'schema-kv-row' }, [
            eType,
            valInput || el('span', { className: 'muted-text', text: 'Horizontal line' }),
            !readOnly
              ? el('button', { type: 'button', className: 'btn btn-quiet btn-sm', text: '×', onClick: () => { b.elements.splice(ei, 1); onChange(); redrawBands(); } })
              : null,
          ]),
        );
      });

      bandsHost.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: 'Band kind' }), bKind]),
            el('div', { className: 'field' }, [el('label', { text: 'Height' }), bHeight]),
          ]),
          elList,
          !readOnly
            ? el('div', { className: 'row-actions' }, [
                el('button', {
                  type: 'button',
                  className: 'btn btn-sm',
                  text: '+ Add element',
                  onClick: () => {
                    b.elements.push({ id: stableId('el'), type: 'text', text: 'Text', x: 0, y: 0, width: 60, height: 8 });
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
