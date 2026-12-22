/**
 * Visual report designer (web/report/designer.js).
 *
 * Uses the same review, conflict, dirty-guard and render-draft contract as all
 * other Designer editors. Units, defaults, and diagnostics come from
 * `web/report/geometry.js` (matching `src/meta/report_layout.rs`).
 * Unknown and untouched properties survive round trips untouched.
 */

import { el, clearNode, renderBanner } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { SYSTEM_FIELDS } from '../designer/model.js';
import {
  REPORT_UNITS,
  PAGE_POINTS,
  DEFAULT_MARGINS,
  DEFAULT_CUSTOM_WIDTH,
  DEFAULT_CUSTOM_HEIGHT,
  reportUsableArea,
  pointsToUnit,
  unitToPoints,
  snapValue,
  roundPt,
  alignElements,
  validateReportLayout,
} from './geometry.js';
import {
  createHistory,
  nextElementId,
  duplicateElements,
  moveElementByDelta,
  resizeElementByDelta,
  cloneReportData,
} from './history.js';
import { renderTablixEditor } from './tablix.js';

const BAND_KINDS = [
  'pageHeader',
  'header',
  'groupHeader',
  'detail',
  'groupFooter',
  'footer',
  'pageFooter',
];
const PAGE_SIZES = [...Object.keys(PAGE_POINTS), 'Custom'];
const FONT_OPTIONS = ['', 'Noto Sans Thai', 'Sarabun', 'Inter', 'Helvetica', 'Times-Roman', 'Courier'];
const AGG_OPTIONS = ['', 'sum', 'avg', 'count', 'min', 'max'];
const PARAM_OPERATORS = ['eq', 'ne', 'gt', 'gte', 'lt', 'lte', 'contains', 'in', 'from', 'to'];

function buildTableFieldOptions(catalog, tableName) {
  const tbl = (catalog?.tables || []).find((x) => x.name === tableName);
  const custom = Array.isArray(tbl?.fields)
    ? tbl.fields.map((f) => ({ value: f.name, label: f.label || f.name, type: f.type || 'string' }))
    : [];
  const customNames = new Set(custom.map((c) => c.value));
  const sys = SYSTEM_FIELDS
    .filter((sf) => !customNames.has(sf))
    .map((sf) => ({ value: sf, label: sf, type: sf === 'id' ? 'int' : 'string' }));
  return [...custom, ...sys];
}

function sampleForField(opt) {
  const tag = t('ui.report.sampleTag');
  if (!opt) return `${tag}: —`;
  if (opt.type === 'int' || opt.type === 'real') return `${tag}: 123`;
  if (opt.type === 'date') return `${tag}: 2026-01-01`;
  if (opt.type === 'datetime') return `${tag}: 2026-01-01 09:00`;
  if (opt.type === 'boolean') return `${tag}: ${t('ui.common.yes')}`;
  return `${tag}: ${opt.label}`;
}

function fmtUnit(pt, unit) {
  if (pt == null || !Number.isFinite(Number(pt))) return '';
  return String(Number(pointsToUnit(Number(pt), unit).toFixed(2)));
}

function parseToPt(raw, unit) {
  const n = Number(raw);
  if (raw === '' || !Number.isFinite(n)) return undefined;
  return roundPt(unitToPoints(n, unit));
}

function setStyle(node, prop, val) {
  if (node?.style?.setProperty) node.style.setProperty(prop, val);
}

function applyDraftInPlace(target, source) {
  for (const key of Object.keys(target)) {
    if (!(key in source)) delete target[key];
  }
  for (const [key, val] of Object.entries(source)) {
    target[key] = cloneReportData(val);
  }
}

export function renderReportDesigner({ draft, store, readOnly = false, onChange }) {
  const root = el('div', { className: 'report-designer', 'data-testid': 'editor-report' });

  // Local UI state — never written onto `draft` unless the user edits it.
  let unit = REPORT_UNITS.includes(draft.designUnit) ? draft.designUnit : 'pt';
  let snapEnabled = true;
  let snapStepPt = 8;
  let selectedBandIndex = Array.isArray(draft.bands) && draft.bands.length > 0 ? 0 : -1;
  let selectedElIds = [];
  let clipboard = [];
  let diagnostics = [];
  let diagChecked = false;
  let previewStatus = null; // { kind: 'info' | 'warning' | 'error' | 'success', message }

  const history = createHistory(draft);

  const readBands = () => (Array.isArray(draft.bands) ? draft.bands : []);
  const ensureBandsArray = () => {
    if (!Array.isArray(draft.bands)) draft.bands = [];
    return draft.bands;
  };

  const getFieldOptions = () => buildTableFieldOptions(store?.catalog, draft.dataSource);

  const findElement = (elId) => {
    const bands = readBands();
    for (let bi = 0; bi < bands.length; bi += 1) {
      const elems = bands[bi]?.elements || [];
      for (let ei = 0; ei < elems.length; ei += 1) {
        if (elems[ei]?.id === elId) {
          return { bandIndex: bi, band: bands[bi], elementIndex: ei, element: elems[ei] };
        }
      }
    }
    return null;
  };

  const getSelectedElements = () => selectedElIds.map(findElement).filter(Boolean);

  const notifyDirty = () => {
    onChange?.();
  };

  const commitHistory = () => {
    history.push(draft);
    notifyDirty();
    updateHistoryButtons();
  };

  const doUndo = () => {
    if (readOnly || !history.canUndo()) return;
    const prev = history.undo();
    if (!prev) return;
    applyDraftInPlace(draft, prev);
    selectedElIds = selectedElIds.filter((id) => Boolean(findElement(id)));
    if (selectedBandIndex >= readBands().length) selectedBandIndex = readBands().length - 1;
    notifyDirty();
    redrawAll();
  };

  const doRedo = () => {
    if (readOnly || !history.canRedo()) return;
    const next = history.redo();
    if (!next) return;
    applyDraftInPlace(draft, next);
    selectedElIds = selectedElIds.filter((id) => Boolean(findElement(id)));
    if (selectedBandIndex >= readBands().length) selectedBandIndex = readBands().length - 1;
    notifyDirty();
    redrawAll();
  };

  const ensureActiveBand = (preferredKind = 'detail') => {
    const bands = ensureBandsArray();
    if (selectedBandIndex >= 0 && selectedBandIndex < bands.length) {
      return selectedBandIndex;
    }
    const existing = bands.findIndex((b) => b.kind === preferredKind);
    if (existing >= 0) {
      selectedBandIndex = existing;
      return existing;
    }
    if (bands.length === 0) {
      bands.push({ kind: preferredKind, height: 60, elements: [] });
      selectedBandIndex = 0;
      return 0;
    }
    selectedBandIndex = 0;
    return 0;
  };

  const addElement = (kind) => {
    if (readOnly) return;
    const bi = ensureActiveBand(kind === 'pageNumber' ? 'pageFooter' : 'detail');
    const band = ensureBandsArray()[bi];
    if (!Array.isArray(band.elements)) band.elements = [];

    if (kind === 'tablix') {
      band.layout = 'tablix';
      if (!band.tablix) {
        const opts = getFieldOptions();
        band.tablix = {
          columns: opts.slice(0, 2).map((o) => ({ field: o.value, label: o.label, width: 100, align: 'left' })),
          headerHeight: 20,
          rowHeight: 18,
        };
      }
      if ((Number(band.height) || 0) < 60) band.height = 60;
      selectedElIds = [];
      commitHistory();
      redrawAll();
      return;
    }

    const step = snapEnabled ? snapStepPt : 0;
    const yOffset = band.elements.reduce((maxY, item) => Math.max(maxY, (Number(item.y) || 0) + (Number(item.height) || 0) + 4), 0);
    const id = nextElementId(kind);
    let elem;
    if (kind === 'text') {
      elem = { id, type: 'text', x: snapValue(8, step), y: snapValue(yOffset, step), width: 140, height: 18, text: t('ui.report.sampleText') };
    } else if (kind === 'field') {
      const firstField = getFieldOptions()[0];
      elem = { id, type: 'field', x: snapValue(8, step), y: snapValue(yOffset, step), width: 140, height: 18, field: firstField?.value || '' };
    } else if (kind === 'pageNumber') {
      elem = { id, type: 'text', x: snapValue(8, step), y: snapValue(2, step), width: 120, height: 16, text: '{{page}} / {{pages}}' };
    } else if (kind === 'total') {
      const firstField = getFieldOptions()[0];
      elem = { id, type: 'field', x: snapValue(8, step), y: snapValue(yOffset, step), width: 120, height: 18, field: firstField?.value || '', aggregate: 'sum', format: '#,##0.00' };
    } else if (kind === 'image') {
      const firstAsset = Array.isArray(draft.assets) && draft.assets[0];
      elem = {
        id,
        type: 'image',
        x: snapValue(8, step),
        y: snapValue(yOffset, step),
        width: 48,
        height: 36,
        image: firstAsset
          ? { source: 'asset', assetId: firstAsset.id, fit: 'contain' }
          : { source: 'attachment', attachmentName: '', fit: 'contain' },
      };
    } else {
      // line
      elem = { id, type: 'line', x: snapValue(8, step), y: snapValue(Math.max(4, yOffset), step), width: 200, height: 2 };
    }

    if (elem.y + elem.height > (Number(band.height) || 0)) {
      band.height = Math.max(Number(band.height) || 0, elem.y + elem.height + 12);
    }
    band.elements.push(elem);
    selectedBandIndex = bi;
    selectedElIds = [elem.id];
    commitHistory();
    redrawAll();
  };

  const addBand = (kind) => {
    if (readOnly) return;
    const bands = ensureBandsArray();
    const defaultHeight = kind === 'detail' ? 60 : 32;
    bands.push({ kind, height: defaultHeight, elements: [] });
    selectedBandIndex = bands.length - 1;
    selectedElIds = [];
    commitHistory();
    redrawAll();
  };

  const deleteSelected = () => {
    if (readOnly || selectedElIds.length === 0) return;
    const idSet = new Set(selectedElIds);
    for (const band of ensureBandsArray()) {
      if (Array.isArray(band.elements)) {
        band.elements = band.elements.filter((item) => !idSet.has(item.id));
      }
    }
    selectedElIds = [];
    commitHistory();
    redrawAll();
  };

  const copySelected = () => {
    const found = getSelectedElements();
    if (found.length === 0) return;
    clipboard = found.map((f) => cloneReportData(f.element));
  };

  const pasteClipboard = () => {
    if (readOnly || clipboard.length === 0) return;
    const bi = ensureActiveBand('detail');
    const band = ensureBandsArray()[bi];
    if (!Array.isArray(band.elements)) band.elements = [];
    const copies = duplicateElements(clipboard, { offsetX: snapEnabled ? snapStepPt : 8, offsetY: snapEnabled ? snapStepPt : 8 });
    band.elements.push(...copies);
    selectedBandIndex = bi;
    selectedElIds = copies.map((c) => c.id);
    commitHistory();
    redrawAll();
  };

  const alignSelected = (mode) => {
    if (readOnly || selectedElIds.length === 0) return;
    const { usableWidth } = reportUsableArea(draft.page);
    const elems = getSelectedElements().map((f) => f.element);
    alignElements(elems, mode, usableWidth);
    commitHistory();
    redrawAll();
  };

  const runValidation = () => {
    diagnostics = validateReportLayout(draft);
    diagChecked = true;
    redrawDiagnostics();
  };

  const runServerPreview = async () => {
    const name = (draft.name || '').trim();
    if (!name) {
      previewStatus = { kind: 'warning', message: t('ui.report.preview.saveFirst') };
      redrawPreviewBox();
      return;
    }
    previewStatus = { kind: 'info', message: t('ui.report.preview.loading') };
    redrawPreviewBox();
    try {
      // Matches Emu ReportEditPage.vue previewUrl() and API.csv: GET /api/report/:name/pdf
      const resp = await fetch(`/api/report/${encodeURIComponent(name)}/pdf`, {
        method: 'GET',
        credentials: 'same-origin',
      });
      const ct = resp.headers.get('content-type') || '';
      let msg = '';
      if (ct.includes('application/json')) {
        const body = await resp.json().catch(() => null);
        msg = body?.error || body?.message || '';
      } else {
        msg = (await resp.text().catch(() => '')).trim().slice(0, 200);
      }
      if (resp.ok) {
        previewStatus = {
          kind: 'success',
          message: msg || t('ui.report.preview.ok', { status: String(resp.status) }),
        };
      } else if (resp.status === 404 || resp.status === 501) {
        previewStatus = {
          kind: 'warning',
          message: t('ui.report.preview.notReady', { status: String(resp.status) }),
        };
      } else {
        previewStatus = {
          kind: 'warning',
          message: t('ui.report.preview.serverReply', {
            status: String(resp.status),
            message: msg || resp.statusText || 'Error',
          }),
        };
      }
    } catch (err) {
      previewStatus = {
        kind: 'error',
        message: t('ui.report.preview.error', { message: err?.message || String(err) }),
      };
    }
    redrawPreviewBox();
  };

  // Layout containers
  const toolbarHost = el('div', { className: 'report-toolbar', 'data-testid': 'report-toolbar' });
  const diagHost = el('div', { 'data-testid': 'report-diagnostics' });
  const previewBoxHost = el('div', { 'data-testid': 'report-preview-status' });
  const toolboxHost = el('div', { className: 'report-toolbox', 'data-testid': 'report-toolbox' });
  const canvasHost = el('div', {
    className: 'report-canvas-stage',
    tabindex: '0',
    'data-testid': 'report-canvas',
    'aria-label': t('ui.report.title'),
  });
  const mobileListHost = el('div', { className: 'report-mobile-list', 'data-testid': 'report-mobile-list' });
  const inspectorHost = el('div', { className: 'report-inspector', 'data-testid': 'report-inspector' });

  let undoBtn = null;
  let redoBtn = null;

  function updateHistoryButtons() {
    if (undoBtn) undoBtn.disabled = readOnly || !history.canUndo();
    if (redoBtn) redoBtn.disabled = readOnly || !history.canRedo();
  }

  // Keyboard handling on canvas stage
  canvasHost.addEventListener('keydown', (event) => {
    const tag = event.target?.tagName;
    if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA') return;

    const mod = event.ctrlKey || event.metaKey;
    if (mod && event.key.toLowerCase() === 'z' && !event.shiftKey) {
      event.preventDefault();
      doUndo();
      return;
    }
    if (mod && (event.key.toLowerCase() === 'y' || (event.key.toLowerCase() === 'z' && event.shiftKey))) {
      event.preventDefault();
      doRedo();
      return;
    }
    if (mod && event.key.toLowerCase() === 'c') {
      event.preventDefault();
      copySelected();
      return;
    }
    if (mod && event.key.toLowerCase() === 'v') {
      event.preventDefault();
      pasteClipboard();
      return;
    }
    if (event.key === 'Delete' || event.key === 'Backspace') {
      if (selectedElIds.length > 0 && !readOnly) {
        event.preventDefault();
        deleteSelected();
      }
      return;
    }

    const arrows = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    if (arrows[event.key] && selectedElIds.length > 0 && !readOnly) {
      event.preventDefault();
      const [ax, ay] = arrows[event.key];
      const step = snapEnabled ? snapStepPt : 1;
      const dx = ax * step;
      const dy = ay * step;
      for (const found of getSelectedElements()) {
        if (event.shiftKey) {
          resizeElementByDelta(found.element, dx, dy, snapEnabled ? snapStepPt : 0);
        } else {
          moveElementByDelta(found.element, dx, dy, snapEnabled ? snapStepPt : 0);
        }
      }
      commitHistory();
      redrawCanvas();
      redrawMobileList();
      redrawInspector();
    }
  });

  function redrawToolbar() {
    clearNode(toolbarHost);
    const unitSel = el('select', {
      className: 'select report-unit-select',
      'aria-label': t('ui.report.toolbar.unit'),
      'data-testid': 'report-unit-select',
      onChange: () => {
        unit = unitSel.value;
        // EMU-schema.json only permits "cm" | "in" | "px" for designUnit;
        // "pt" is a display-only ruler/input unit so the server keeps validating.
        if (unit === 'cm' || unit === 'in' || unit === 'px') {
          draft.designUnit = unit;
        } else {
          delete draft.designUnit;
        }
        commitHistory();
        redrawAll();
      },
    }, REPORT_UNITS.map((u) => el('option', { value: u, text: u, selected: u === unit })));

    const snapCb = el('input', {
      type: 'checkbox',
      checked: snapEnabled,
      'data-testid': 'report-snap-toggle',
      onChange: () => {
        snapEnabled = snapCb.checked;
        redrawCanvas();
      },
    });

    const snapSel = el('select', {
      className: 'select report-snap-select',
      'aria-label': t('ui.report.toolbar.snapStep'),
      onChange: () => {
        snapStepPt = Number(snapSel.value) || 8;
      },
    }, [4, 8, 12, 16].map((s) => el('option', { value: String(s), text: `${s}pt`, selected: s === snapStepPt })));

    undoBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      disabled: readOnly || !history.canUndo(),
      'data-testid': 'report-undo-btn',
      text: t('ui.report.toolbar.undo'),
      onClick: doUndo,
    });
    redoBtn = el('button', {
      type: 'button',
      className: 'btn btn-sm',
      disabled: readOnly || !history.canRedo(),
      'data-testid': 'report-redo-btn',
      text: t('ui.report.toolbar.redo'),
      onClick: doRedo,
    });

    toolbarHost.appendChild(
      el('div', { className: 'report-toolbar-group' }, [
        el('span', { className: 'report-toolbar-label', text: t('ui.report.toolbar.unit') }),
        unitSel,
        el('label', { className: 'checkbox-row' }, [snapCb, t('ui.report.toolbar.snap')]),
        snapSel,
      ]),
    );
    toolbarHost.appendChild(el('div', { className: 'report-toolbar-group' }, [undoBtn, redoBtn]));

    if (!readOnly) {
      toolbarHost.appendChild(
        el('div', { className: 'report-toolbar-group' }, [
          el('button', { type: 'button', className: 'btn btn-sm', 'data-testid': 'report-copy-btn', text: t('ui.report.toolbar.copy'), onClick: copySelected }),
          el('button', { type: 'button', className: 'btn btn-sm', 'data-testid': 'report-paste-btn', text: t('ui.report.toolbar.paste'), onClick: pasteClipboard }),
          el('button', { type: 'button', className: 'btn btn-sm', 'data-testid': 'report-delete-btn', text: t('ui.report.toolbar.delete'), onClick: deleteSelected }),
        ]),
      );
      toolbarHost.appendChild(
        el('div', { className: 'report-toolbar-group' }, [
          el('button', { type: 'button', className: 'btn btn-quiet btn-sm', 'data-testid': 'report-align-left', title: t('ui.report.toolbar.alignLeft'), text: '⇤', onClick: () => alignSelected('left') }),
          el('button', { type: 'button', className: 'btn btn-quiet btn-sm', 'data-testid': 'report-align-center', title: t('ui.report.toolbar.alignCenter'), text: '↔', onClick: () => alignSelected('center') }),
          el('button', { type: 'button', className: 'btn btn-quiet btn-sm', 'data-testid': 'report-align-right', title: t('ui.report.toolbar.alignRight'), text: '⇥', onClick: () => alignSelected('right') }),
          el('button', { type: 'button', className: 'btn btn-quiet btn-sm', 'data-testid': 'report-align-top', title: t('ui.report.toolbar.alignTop'), text: '⤒', onClick: () => alignSelected('top') }),
          el('button', { type: 'button', className: 'btn btn-quiet btn-sm', 'data-testid': 'report-align-bottom', title: t('ui.report.toolbar.alignBottom'), text: '⤓', onClick: () => alignSelected('bottom') }),
        ]),
      );
    }

    toolbarHost.appendChild(
      el('div', { className: 'report-toolbar-group' }, [
        el('button', { type: 'button', className: 'btn btn-sm', 'data-testid': 'report-validate-btn', text: t('ui.report.toolbar.validate'), onClick: runValidation }),
        el('button', { type: 'button', className: 'btn btn-primary btn-sm', 'data-testid': 'report-preview-btn', text: t('ui.report.toolbar.preview'), onClick: () => void runServerPreview() }),
      ]),
    );
  }

  function redrawDiagnostics() {
    clearNode(diagHost);
    if (!diagChecked) return;
    if (diagnostics.length === 0) {
      diagHost.appendChild(renderBanner({ type: 'success', text: t('ui.report.validateOk') }));
      return;
    }
    diagHost.appendChild(
      renderBanner({
        type: diagnostics.some((d) => d.severity === 'error') ? 'error' : 'warning',
        text: t('ui.report.validateIssues', { count: String(diagnostics.length) }),
      }),
    );
    const list = el('ul', { className: 'hint-list' }, diagnostics.map((d) =>
      el('li', { text: `[${d.severity}] ${d.path}: ${d.message}` }),
    ));
    diagHost.appendChild(list);
  }

  function redrawPreviewBox() {
    clearNode(previewBoxHost);
    if (!previewStatus) return;
    previewBoxHost.appendChild(
      renderBanner({ type: previewStatus.kind, text: previewStatus.message }),
    );
  }

  function redrawToolbox() {
    clearNode(toolboxHost);

    // Data source picker
    const tables = store?.catalog?.tables || [];
    const dsSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'report-datasource-select',
      onChange: () => {
        draft.dataSource = dsSel.value;
        commitHistory();
        redrawAll();
      },
    }, [
      el('option', { value: '', text: t('ui.report.selectDataSource') }),
      ...tables.map((tb) => el('option', { value: tb.name, text: tb.label || tb.name, selected: tb.name === draft.dataSource })),
      draft.dataSource && !tables.some((tb) => tb.name === draft.dataSource)
        ? el('option', { value: draft.dataSource, text: draft.dataSource, selected: true })
        : null,
    ]);

    toolboxHost.appendChild(
      el('div', { className: 'report-panel-card' }, [
        el('strong', { text: t('ui.designer.editor.dataSource') }),
        dsSel,
      ]),
    );

    if (!readOnly) {
      toolboxHost.appendChild(
        el('div', { className: 'report-panel-card' }, [
          el('strong', { text: t('ui.report.toolbox.title') }),
          ...['text', 'field', 'pageNumber', 'total', 'image', 'line', 'tablix'].map((kind) =>
            el('button', {
              type: 'button',
              className: 'btn btn-sm report-toolbox-btn',
              'data-testid': `report-add-${kind}`,
              text: `+ ${t(`ui.report.toolbox.${kind}`)}`,
              onClick: () => addElement(kind),
            }),
          ),
        ]),
      );

      const bandSel = el('select', {
        className: 'select',
        'data-testid': 'report-add-band-kind',
      }, BAND_KINDS.map((k) => el('option', { value: k, text: t(`ui.report.band.${k}`) })));

      toolboxHost.appendChild(
        el('div', { className: 'report-panel-card' }, [
          el('strong', { text: t('ui.report.toolbox.bandsTitle') }),
          bandSel,
          el('button', {
            type: 'button',
            className: 'btn btn-sm',
            'data-testid': 'report-add-band-btn',
            text: `+ ${t('ui.report.toolbox.addBand')}`,
            onClick: () => addBand(bandSel.value),
          }),
        ]),
      );
    }
  }

  function renderCanvasElement(elem, band, bandIdx, fieldMap) {
    const isSelected = selectedElIds.includes(elem.id);
    const isLine = elem.type === 'line';
    const isImage = elem.type === 'image';
    const classes = ['report-element'];
    if (isSelected) classes.push('is-selected');
    if (isLine) classes.push('is-line');
    if (isImage) classes.push('is-image');

    let primary = '';
    let sample = '';
    if (elem.type === 'text') {
      if (typeof elem.text === 'string' && elem.text.includes('{{page}}')) {
        primary = t('ui.report.toolbox.pageNumber');
        sample = t('ui.report.samplePageNum');
      } else {
        primary = elem.text || t('ui.report.sampleText');
      }
    } else if (elem.type === 'field') {
      const opt = fieldMap.get(elem.field);
      const baseLabel = opt ? opt.label : (elem.field || t('ui.report.toolbox.field'));
      primary = elem.aggregate ? `${elem.aggregate.toUpperCase()}(${baseLabel})` : baseLabel;
      sample = elem.aggregate ? t('ui.report.sampleTotal') : sampleForField(opt);
    } else if (elem.type === 'image') {
      primary = t('ui.report.toolbox.image');
      sample = elem.image?.source === 'asset' ? (elem.image.assetId || '') : (elem.image?.attachmentName || '');
    } else if (elem.type === 'line') {
      primary = '';
    }

    const node = el('div', {
      className: classes.join(' '),
      'data-testid': `report-el-${elem.id}`,
      'data-el-id': elem.id,
      onPointerdown: (event) => {
        if (event.target.classList.contains('report-resize-handle')) return;
        event.stopPropagation();
        canvasHost.focus();
        selectedBandIndex = bandIdx;
        if (event.shiftKey) {
          if (selectedElIds.includes(elem.id)) {
            selectedElIds = selectedElIds.filter((id) => id !== elem.id);
          } else {
            selectedElIds = [...selectedElIds, elem.id];
          }
        } else if (!selectedElIds.includes(elem.id)) {
          selectedElIds = [elem.id];
        }
        redrawInspector();
        redrawMobileList();

        if (readOnly) {
          redrawCanvas();
          return;
        }
        const startX = event.clientX;
        const startY = event.clientY;
        const origins = getSelectedElements().map((f) => ({
          el: f.element,
          x: Number(f.element.x) || 0,
          y: Number(f.element.y) || 0,
        }));
        const step = snapEnabled ? snapStepPt : 0;

        const onMove = (mv) => {
          const dx = mv.clientX - startX;
          const dy = mv.clientY - startY;
          for (const o of origins) {
            o.el.x = Math.max(0, step > 0 ? snapValue(o.x + dx, step) : roundPt(o.x + dx));
            o.el.y = Math.max(0, step > 0 ? snapValue(o.y + dy, step) : roundPt(o.y + dy));
          }
          setStyle(node, 'left', `${Number(elem.x) || 0}px`);
          setStyle(node, 'top', `${Number(elem.y) || 0}px`);
        };
        const onUp = (up) => {
          window.removeEventListener('pointermove', onMove);
          window.removeEventListener('pointerup', onUp);
          if (up.clientX !== startX || up.clientY !== startY) {
            commitHistory();
          }
          redrawCanvas();
          redrawInspector();
          redrawMobileList();
        };
        window.addEventListener('pointermove', onMove);
        window.addEventListener('pointerup', onUp);
      },
    }, [
      primary ? el('span', { className: 'report-element-label', text: primary }) : null,
      sample ? el('span', { className: 'report-element-sample', text: sample }) : null,
    ]);

    setStyle(node, 'left', `${Number(elem.x) || 0}px`);
    setStyle(node, 'top', `${Number(elem.y) || 0}px`);
    setStyle(node, 'width', `${Math.max(4, Number(elem.width) || 20)}px`);
    setStyle(node, 'height', `${Math.max(2, Number(elem.height) || 16)}px`);
    if (elem.style?.fontSize) setStyle(node, 'font-size', `${Number(elem.style.fontSize)}px`);
    if (elem.style?.bold) setStyle(node, 'font-weight', '700');
    if (elem.style?.italic) setStyle(node, 'font-style', 'italic');
    if (elem.style?.color) setStyle(node, 'color', String(elem.style.color));
    if (elem.style?.backgroundColor) setStyle(node, 'background-color', String(elem.style.backgroundColor));
    if (elem.style?.align) setStyle(node, 'text-align', String(elem.style.align));

    if (isSelected && !readOnly) {
      const handle = el('div', {
        className: 'report-resize-handle',
        'data-testid': `report-resize-${elem.id}`,
        onPointerdown: (event) => {
          event.stopPropagation();
          const startX = event.clientX;
          const startY = event.clientY;
          const origW = Number(elem.width) || 20;
          const origH = Number(elem.height) || 16;
          const step = snapEnabled ? snapStepPt : 0;

          const onMove = (mv) => {
            const nw = origW + (mv.clientX - startX);
            const nh = origH + (mv.clientY - startY);
            elem.width = Math.max(4, step > 0 ? snapValue(nw, step) : roundPt(nw));
            elem.height = Math.max(2, step > 0 ? snapValue(nh, step) : roundPt(nh));
            setStyle(node, 'width', `${elem.width}px`);
            setStyle(node, 'height', `${elem.height}px`);
          };
          const onUp = (up) => {
            window.removeEventListener('pointermove', onMove);
            window.removeEventListener('pointerup', onUp);
            if (up.clientX !== startX || up.clientY !== startY) {
              commitHistory();
            }
            redrawCanvas();
            redrawInspector();
          };
          window.addEventListener('pointermove', onMove);
          window.addEventListener('pointerup', onUp);
        },
      });
      node.appendChild(handle);
    }

    return node;
  }

  function redrawCanvas() {
    clearNode(canvasHost);
    const { pageWidth, margins, usableWidth } = reportUsableArea(draft.page);
    const fieldOpts = getFieldOptions();
    const fieldMap = new Map(fieldOpts.map((o) => [o.value, o]));

    const paper = el('div', { className: 'report-paper', 'data-testid': 'report-paper' });
    setStyle(paper, 'width', `${Math.max(280, pageWidth)}px`);
    setStyle(paper, 'padding', `${margins[0]}px ${margins[1]}px ${margins[2]}px ${margins[3]}px`);

    const bands = readBands();
    bands.forEach((band, bi) => {
      const isBandSelected = selectedBandIndex === bi && selectedElIds.length === 0;
      const bandWrap = el('div', {
        className: isBandSelected ? 'report-band is-selected' : 'report-band',
        'data-testid': `report-band-${bi}`,
      });

      const head = el('div', {
        className: 'report-band-head',
        onClick: () => {
          selectedBandIndex = bi;
          selectedElIds = [];
          redrawCanvas();
          redrawInspector();
          redrawMobileList();
        },
      }, [
        el('span', { text: `${t(`ui.report.band.${band.kind}`) || band.kind}${band.layout === 'tablix' ? ` · ${t('ui.report.band.layoutTablix')}` : ''}` }),
        el('span', { className: 'mono', text: `${fmtUnit(band.height || 0, unit)} ${unit}` }),
      ]);

      const surface = el('div', {
        className: snapEnabled ? 'report-band-surface show-grid' : 'report-band-surface',
        onClick: (event) => {
          if (event.target === surface) {
            selectedBandIndex = bi;
            selectedElIds = [];
            redrawCanvas();
            redrawInspector();
            redrawMobileList();
          }
        },
      });
      setStyle(surface, 'height', `${Math.max(24, Number(band.height) || 24)}px`);
      setStyle(surface, 'width', `${Math.max(200, usableWidth)}px`);

      if (band.layout === 'tablix' && band.tablix) {
        const cols = band.tablix.columns || [];
        const table = el('table', { className: 'report-tablix-preview' }, [
          el('thead', null, el('tr', null, cols.map((c) => {
            const opt = fieldMap.get(c.field);
            return el('th', { text: c.label || opt?.label || c.field || '—' });
          }))),
          el('tbody', null, el('tr', null, cols.map((c) =>
            el('td', { text: sampleForField(fieldMap.get(c.field)) }),
          ))),
        ]);
        surface.appendChild(table);
      } else {
        const elems = Array.isArray(band.elements) ? band.elements : [];
        if (elems.length === 0) {
          surface.appendChild(el('div', { className: 'report-band-empty', text: t('ui.report.band.emptyHint') }));
        } else {
          elems.forEach((elem) => surface.appendChild(renderCanvasElement(elem, band, bi, fieldMap)));
        }
      }

      bandWrap.appendChild(head);
      bandWrap.appendChild(surface);

      if (!readOnly) {
        const bHandle = el('div', {
          className: 'report-band-resize-handle',
          onPointerdown: (event) => {
            event.stopPropagation();
            const startY = event.clientY;
            const origH = Number(band.height) || 24;
            const onMove = (mv) => {
              band.height = Math.max(16, roundPt(origH + (mv.clientY - startY)));
              setStyle(surface, 'height', `${band.height}px`);
            };
            const onUp = (up) => {
              window.removeEventListener('pointermove', onMove);
              window.removeEventListener('pointerup', onUp);
              if (up.clientY !== startY) commitHistory();
              redrawCanvas();
              redrawInspector();
            };
            window.addEventListener('pointermove', onMove);
            window.addEventListener('pointerup', onUp);
          },
        });
        bandWrap.appendChild(bHandle);
      }

      paper.appendChild(bandWrap);
    });

    canvasHost.appendChild(paper);
    canvasHost.appendChild(el('div', { className: 'report-keyboard-hint', text: t('ui.report.keyboardHint') }));
  }

  function redrawMobileList() {
    clearNode(mobileListHost);
    const fieldMap = new Map(getFieldOptions().map((o) => [o.value, o]));
    mobileListHost.appendChild(el('p', { className: 'muted-text', text: t('ui.report.mobile.note') }));
    readBands().forEach((band, bi) => {
      const bandCard = el('div', { className: 'report-mobile-band' }, [
        el('button', {
          type: 'button',
          className: selectedBandIndex === bi && selectedElIds.length === 0 ? 'btn btn-primary btn-sm' : 'btn btn-sm',
          text: `${t(`ui.report.band.${band.kind}`) || band.kind} (${fmtUnit(band.height || 0, unit)} ${unit})`,
          onClick: () => {
            selectedBandIndex = bi;
            selectedElIds = [];
            redrawMobileList();
            redrawInspector();
          },
        }),
        ...(band.elements || []).map((elem) => {
          const opt = fieldMap.get(elem.field);
          const label = elem.type === 'field'
            ? (opt?.label || elem.field || t('ui.report.toolbox.field'))
            : elem.type === 'text'
              ? (elem.text || t('ui.report.toolbox.text'))
              : t(`ui.report.toolbox.${elem.type}`);
          return el('button', {
            type: 'button',
            className: selectedElIds.includes(elem.id)
              ? 'btn btn-primary btn-sm report-mobile-el-btn'
              : 'btn btn-quiet btn-sm report-mobile-el-btn',
            text: label,
            onClick: () => {
              selectedBandIndex = bi;
              selectedElIds = [elem.id];
              redrawMobileList();
              redrawInspector();
            },
          });
        }),
      ]);
      mobileListHost.appendChild(bandCard);
    });
  }

  function redrawInspector() {
    clearNode(inspectorHost);
    const fieldOpts = getFieldOptions();
    const found = getSelectedElements();

    // 1. Multi-select summary
    if (found.length > 1) {
      inspectorHost.appendChild(
        el('div', { className: 'report-panel-card' }, [
          el('strong', { text: t('ui.report.props.multiSelected', { count: String(found.length) }) }),
          !readOnly
            ? el('button', { type: 'button', className: 'btn btn-danger btn-sm', text: t('ui.report.toolbar.delete'), onClick: deleteSelected })
            : null,
        ]),
      );
    } else if (found.length === 1) {
      // 2. Single element properties
      const { element: elem } = found[0];
      const numField = (labelText, key, testId, minVal = 0) => {
        const inp = el('input', {
          type: 'number',
          step: 'any',
          min: String(minVal),
          className: 'input',
          disabled: readOnly,
          value: fmtUnit(elem[key] ?? 0, unit),
          'data-testid': testId,
          onInput: () => {
            const pt = parseToPt(inp.value, unit);
            if (pt !== undefined && pt >= minVal) {
              elem[key] = pt;
              notifyDirty();
              redrawCanvas();
            }
          },
          onChange: () => {
            commitHistory();
            redrawCanvas();
            redrawMobileList();
          },
        });
        return el('div', { className: 'field' }, [el('label', { text: `${labelText} (${unit})` }), inp]);
      };

      const cardChildren = [
        el('strong', { text: `${t('ui.report.props.title')} · ${t(`ui.report.toolbox.${elem.type}`)}` }),
        el('div', { className: 'form-grid' }, [
          numField(t('ui.report.props.x'), 'x', 'report-prop-x', 0),
          numField(t('ui.report.props.y'), 'y', 'report-prop-y', 0),
          numField(t('ui.report.props.width'), 'width', 'report-prop-w', 1),
          numField(t('ui.report.props.height'), 'height', 'report-prop-h', 1),
        ]),
      ];

      if (elem.type === 'text') {
        const txtIn = el('input', {
          type: 'text',
          className: 'input',
          disabled: readOnly,
          value: elem.text ?? '',
          'data-testid': 'report-prop-text',
          onInput: () => {
            elem.text = txtIn.value;
            notifyDirty();
            redrawCanvas();
          },
          onChange: () => commitHistory(),
        });
        cardChildren.push(el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.text') }), txtIn]));
      }

      if (elem.type === 'field') {
        const fSel = el('select', {
          className: 'select',
          disabled: readOnly,
          'data-testid': 'report-prop-field',
          onChange: () => {
            elem.field = fSel.value;
            commitHistory();
            redrawCanvas();
            redrawMobileList();
          },
        }, [
          el('option', { value: '', text: t('ui.report.selectField') }),
          ...fieldOpts.map((o) => el('option', { value: o.value, text: o.label, selected: o.value === elem.field })),
          elem.field && !fieldOpts.some((o) => o.value === elem.field)
            ? el('option', { value: elem.field, text: `${elem.field} (${t('ui.designer.editor.unknownField')})`, selected: true })
            : null,
        ]);
        const aggSel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => {
            if (aggSel.value) elem.aggregate = aggSel.value;
            else delete elem.aggregate;
            commitHistory();
            redrawCanvas();
          },
        }, AGG_OPTIONS.map((a) =>
          el('option', { value: a, text: a || t('ui.report.props.aggNone'), selected: (elem.aggregate || '') === a }),
        ));
        const fmtIn = el('input', {
          type: 'text',
          className: 'input mono',
          disabled: readOnly,
          placeholder: '#,##0.00',
          value: elem.format ?? '',
          onInput: () => {
            if (fmtIn.value) elem.format = fmtIn.value;
            else delete elem.format;
            notifyDirty();
          },
          onChange: () => commitHistory(),
        });
        cardChildren.push(
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.field') }), fSel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.aggregate') }), aggSel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.format') }), fmtIn]),
        );
      }

      if (elem.type === 'image') {
        if (!elem.image) elem.image = { source: 'attachment', attachmentName: '', fit: 'contain' };
        const srcSel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => {
            elem.image.source = srcSel.value;
            commitHistory();
            redrawInspector();
          },
        }, [
          el('option', { value: 'asset', text: t('ui.report.props.imageAsset'), selected: elem.image.source === 'asset' }),
          el('option', { value: 'attachment', text: t('ui.report.props.imageAttachment'), selected: elem.image.source === 'attachment' }),
        ]);
        cardChildren.push(el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.imageSource') }), srcSel]));
        if (elem.image.source === 'asset') {
          const assets = Array.isArray(draft.assets) ? draft.assets : [];
          const aSel = el('select', {
            className: 'select',
            disabled: readOnly,
            onChange: () => {
              elem.image.assetId = aSel.value;
              commitHistory();
              redrawCanvas();
            },
          }, [
            el('option', { value: '', text: '—' }),
            ...assets.map((a) => el('option', { value: a.id, text: a.name || a.id, selected: a.id === elem.image.assetId })),
          ]);
          cardChildren.push(el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.assetId') }), aSel]));
        } else {
          const attIn = el('input', {
            type: 'text',
            className: 'input',
            disabled: readOnly,
            value: elem.image.attachmentIdField ?? elem.image.attachmentName ?? '',
            onInput: () => {
              elem.image.attachmentIdField = attIn.value.trim();
              notifyDirty();
            },
            onChange: () => commitHistory(),
          });
          cardChildren.push(el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.attachmentField') }), attIn]));
        }
      }

      if (elem.type === 'text' || elem.type === 'field') {
        const ensureStyle = () => {
          if (!elem.style) elem.style = {};
          return elem.style;
        };
        const fontSel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => {
            if (fontSel.value) ensureStyle().fontFamily = fontSel.value;
            else if (elem.style) delete elem.style.fontFamily;
            commitHistory();
            redrawCanvas();
          },
        }, FONT_OPTIONS.map((f) => el('option', { value: f, text: f || '—', selected: (elem.style?.fontFamily || '') === f })));
        const fsIn = el('input', {
          type: 'number',
          step: '0.5',
          min: '4',
          className: 'input',
          disabled: readOnly,
          value: elem.style?.fontSize ?? '',
          onInput: () => {
            const v = Number(fsIn.value);
            if (fsIn.value && Number.isFinite(v) && v > 0) ensureStyle().fontSize = v;
            else if (elem.style) delete elem.style.fontSize;
            notifyDirty();
            redrawCanvas();
          },
          onChange: () => commitHistory(),
        });
        const boldCb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: Boolean(elem.style?.bold),
          onChange: () => {
            ensureStyle().bold = boldCb.checked;
            commitHistory();
            redrawCanvas();
          },
        });
        const italicCb = el('input', {
          type: 'checkbox',
          disabled: readOnly,
          checked: Boolean(elem.style?.italic),
          onChange: () => {
            ensureStyle().italic = italicCb.checked;
            commitHistory();
            redrawCanvas();
          },
        });
        cardChildren.push(
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.fontFamily') }), fontSel]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.fontSize') }), fsIn]),
          ]),
          el('div', { className: 'row-actions' }, [
            el('label', { className: 'checkbox-row' }, [boldCb, t('ui.report.props.bold')]),
            el('label', { className: 'checkbox-row' }, [italicCb, t('ui.report.props.italic')]),
          ]),
        );
      }

      if (!readOnly) {
        cardChildren.push(
          el('button', {
            type: 'button',
            className: 'btn btn-danger btn-sm',
            text: t('ui.report.toolbar.delete'),
            onClick: deleteSelected,
          }),
        );
      }

      inspectorHost.appendChild(el('div', { className: 'report-panel-card' }, cardChildren));
    } else if (selectedBandIndex >= 0 && readBands()[selectedBandIndex]) {
      // 3. Band properties (including tablix editor)
      const band = readBands()[selectedBandIndex];
      const kindSel = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => {
          band.kind = kindSel.value;
          commitHistory();
          redrawAll();
        },
      }, BAND_KINDS.map((k) => el('option', { value: k, text: t(`ui.report.band.${k}`), selected: k === band.kind })));

      const hIn = el('input', {
        type: 'number',
        step: 'any',
        min: '0',
        className: 'input',
        disabled: readOnly,
        value: fmtUnit(band.height ?? 0, unit),
        'data-testid': 'report-band-height',
        onInput: () => {
          const pt = parseToPt(hIn.value, unit);
          if (pt !== undefined && pt >= 0) {
            band.height = pt;
            notifyDirty();
            redrawCanvas();
          }
        },
        onChange: () => {
          commitHistory();
          redrawAll();
        },
      });

      const bandCard = el('div', { className: 'report-panel-card' }, [
        el('strong', { text: `${t('ui.report.props.title')} · ${t(`ui.report.band.${band.kind}`) || band.kind}` }),
        el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.bandKind') }), kindSel]),
        el('div', { className: 'field' }, [el('label', { text: `${t('ui.report.props.height')} (${unit})` }), hIn]),
      ]);

      if (band.kind === 'groupHeader' || band.kind === 'groupFooter') {
        const gfSel = el('select', {
          className: 'select',
          disabled: readOnly,
          onChange: () => {
            if (gfSel.value) band.groupBy = gfSel.value;
            else delete band.groupBy;
            commitHistory();
          },
        }, [
          el('option', { value: '', text: t('ui.report.band.noGroup') }),
          ...fieldOpts.map((o) => el('option', { value: o.value, text: o.label, selected: o.value === band.groupBy })),
        ]);
        bandCard.appendChild(el('div', { className: 'field' }, [el('label', { text: t('ui.report.band.groupField') }), gfSel]));
      }

      if (!readOnly) {
        bandCard.appendChild(
          el('button', {
            type: 'button',
            className: 'btn btn-danger btn-sm',
            text: t('ui.designer.editor.remove'),
            onClick: () => {
              ensureBandsArray().splice(selectedBandIndex, 1);
              selectedBandIndex = ensureBandsArray().length > 0 ? 0 : -1;
              selectedElIds = [];
              commitHistory();
              redrawAll();
            },
          }),
        );
      }
      inspectorHost.appendChild(bandCard);

      if (band.layout === 'tablix' && band.tablix) {
        inspectorHost.appendChild(
          renderTablixEditor({
            tablix: band.tablix,
            fieldOptions: fieldOpts,
            unit,
            readOnly,
            onChange: () => {
              notifyDirty();
              redrawCanvas();
            },
            onCommit: () => {
              commitHistory();
              redrawCanvas();
            },
          }),
        );
      }
    } else {
      inspectorHost.appendChild(
        el('div', { className: 'report-panel-card' }, [
          el('strong', { text: t('ui.report.props.title') }),
          el('p', { className: 'muted-text', text: t('ui.report.props.nothingSelected') }),
        ]),
      );
    }

    // 4. Page setup card (size, orientation, margins, default font, v2 strict)
    const ensurePage = () => {
      if (!draft.page) draft.page = { size: 'A4', orientation: 'portrait', margins: [...DEFAULT_MARGINS] };
      return draft.page;
    };
    const curSize = draft.page?.size || 'A4';
    const curOrient = draft.page?.orientation || 'portrait';
    const curMargins = Array.isArray(draft.page?.margins) ? draft.page.margins : [...DEFAULT_MARGINS];

    const sizeSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'report-page-size',
      onChange: () => {
        const p = ensurePage();
        p.size = sizeSel.value;
        if (p.size === 'Custom') {
          if (!(Number(p.width) > 0)) p.width = DEFAULT_CUSTOM_WIDTH;
          if (!(Number(p.height) > 0)) p.height = DEFAULT_CUSTOM_HEIGHT;
        }
        commitHistory();
        redrawAll();
      },
    }, PAGE_SIZES.map((s) => el('option', { value: s, text: s, selected: s === curSize })));

    const orientSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': 'report-page-orientation',
      onChange: () => {
        ensurePage().orientation = orientSel.value;
        commitHistory();
        redrawAll();
      },
    }, ['portrait', 'landscape'].map((o) =>
      el('option', { value: o, text: t(`ui.designer.editor.orient.${o}`), selected: o === curOrient }),
    ));

    const marginKeys = ['marginTop', 'marginRight', 'marginBottom', 'marginLeft'];
    const marginInputs = marginKeys.map((mk, mi) => {
      const mIn = el('input', {
        type: 'number',
        step: 'any',
        min: '0',
        className: 'input',
        disabled: readOnly,
        value: fmtUnit(curMargins[mi] ?? DEFAULT_MARGINS[mi], unit),
        'data-testid': `report-margin-${mi}`,
        onInput: () => {
          const pt = parseToPt(mIn.value, unit);
          if (pt !== undefined && pt >= 0) {
            const p = ensurePage();
            if (!Array.isArray(p.margins)) p.margins = [...DEFAULT_MARGINS];
            p.margins[mi] = pt;
            notifyDirty();
            redrawCanvas();
          }
        },
        onChange: () => commitHistory(),
      });
      return el('div', { className: 'field' }, [el('label', { text: t(`ui.designer.editor.${mk}`) }), mIn]);
    });

    const pageCardChildren = [
      el('strong', { text: t('ui.report.props.pageTitle') }),
      el('div', { className: 'form-grid' }, [
        el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.pageSize') }), sizeSel]),
        el('div', { className: 'field' }, [el('label', { text: t('ui.designer.editor.orientation') }), orientSel]),
      ]),
    ];

    if (curSize === 'Custom') {
      const cwIn = el('input', {
        type: 'number',
        step: 'any',
        min: '1',
        className: 'input',
        disabled: readOnly,
        value: fmtUnit(draft.page?.width ?? DEFAULT_CUSTOM_WIDTH, unit),
        'data-testid': 'report-custom-width',
        onInput: () => {
          const pt = parseToPt(cwIn.value, unit);
          if (pt !== undefined && pt > 0) { ensurePage().width = pt; notifyDirty(); redrawCanvas(); }
        },
        onChange: () => commitHistory(),
      });
      const chIn = el('input', {
        type: 'number',
        step: 'any',
        min: '1',
        className: 'input',
        disabled: readOnly,
        value: fmtUnit(draft.page?.height ?? DEFAULT_CUSTOM_HEIGHT, unit),
        'data-testid': 'report-custom-height',
        onInput: () => {
          const pt = parseToPt(chIn.value, unit);
          if (pt !== undefined && pt > 0) { ensurePage().height = pt; notifyDirty(); redrawCanvas(); }
        },
        onChange: () => commitHistory(),
      });
      pageCardChildren.push(
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: `${t('ui.designer.editor.customWidth')} (${unit})` }), cwIn]),
          el('div', { className: 'field' }, [el('label', { text: `${t('ui.designer.editor.customHeight')} (${unit})` }), chIn]),
        ]),
      );
    }

    pageCardChildren.push(el('div', { className: 'form-grid' }, marginInputs));

    const v2Cb = el('input', {
      type: 'checkbox',
      disabled: readOnly,
      checked: draft.layoutVersion === 2,
      onChange: () => {
        if (v2Cb.checked) draft.layoutVersion = 2;
        else delete draft.layoutVersion;
        commitHistory();
      },
    });
    pageCardChildren.push(el('label', { className: 'checkbox-row' }, [v2Cb, t('ui.report.props.strictV2')]));
    inspectorHost.appendChild(el('div', { className: 'report-panel-card' }, pageCardChildren));

    // 5. Parameters card
    const params = Array.isArray(draft.parameters) ? draft.parameters : [];
    const paramCard = el('div', { className: 'report-panel-card' }, [
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.report.props.paramsTitle')} (${params.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'report-add-param',
              text: `+ ${t('ui.report.props.addParam')}`,
              onClick: () => {
                if (!Array.isArray(draft.parameters)) draft.parameters = [];
                draft.parameters.push({ field: fieldOpts[0]?.value || '', operator: 'eq' });
                commitHistory();
                redrawInspector();
              },
            })
          : null,
      ]),
    ]);
    params.forEach((pr, pi) => {
      const pField = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { pr.field = pField.value; commitHistory(); },
      }, [
        el('option', { value: '', text: t('ui.report.selectField') }),
        ...fieldOpts.map((o) => el('option', { value: o.value, text: o.label, selected: o.value === pr.field })),
        pr.field && !fieldOpts.some((o) => o.value === pr.field)
          ? el('option', { value: pr.field, text: pr.field, selected: true })
          : null,
      ]);
      const pOp = el('select', {
        className: 'select',
        disabled: readOnly,
        onChange: () => { pr.operator = pOp.value; commitHistory(); },
      }, PARAM_OPERATORS.map((op) => el('option', { value: op, text: op, selected: op === pr.operator })));

      paramCard.appendChild(
        el('div', { className: 'editor-row-card' }, [
          el('div', { className: 'form-grid' }, [
            el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.paramField') }), pField]),
            el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.paramOperator') }), pOp]),
          ]),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => {
                  draft.parameters.splice(pi, 1);
                  commitHistory();
                  redrawInspector();
                },
              })
            : null,
        ]),
      );
    });
    inspectorHost.appendChild(paramCard);
  }

  function redrawAll() {
    redrawToolbar();
    redrawDiagnostics();
    redrawPreviewBox();
    redrawToolbox();
    redrawCanvas();
    redrawMobileList();
    redrawInspector();
    updateHistoryButtons();
  }

  redrawAll();

  root.appendChild(toolbarHost);
  root.appendChild(diagHost);
  root.appendChild(previewBoxHost);
  root.appendChild(
    el('div', { className: 'report-workspace-grid' }, [
      toolboxHost,
      el('div', { className: 'report-center-col' }, [canvasHost, mobileListHost]),
      inspectorHost,
    ]),
  );

  return root;
}
