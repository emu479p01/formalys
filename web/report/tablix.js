/**
 * Structured Tablix (table) editor matching Emu `TablixEditor.vue`.
 * Edits columns, header/row heights, styles, and borders in the active unit
 * without mutating untouched properties until the user edits them.
 */

import { el, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { pointsToUnit, unitToPoints, roundPt } from './geometry.js';

const ALIGN_OPTIONS = ['left', 'center', 'right'];
const FONT_OPTIONS = ['', 'Noto Sans Thai', 'Sarabun', 'Inter', 'Helvetica', 'Times-Roman', 'Courier'];

function shown(pt, unit) {
  if (pt == null || !Number.isFinite(Number(pt))) return '';
  return String(Number(pointsToUnit(Number(pt), unit).toFixed(2)));
}

function storePt(val, unit) {
  const n = Number(val);
  if (val === '' || !Number.isFinite(n)) return undefined;
  return roundPt(unitToPoints(n, unit));
}

export function renderTablixEditor({
  tablix,
  fieldOptions = [],
  unit = 'pt',
  readOnly = false,
  onChange,
  onCommit,
}) {
  const root = el('div', { className: 'report-tablix-editor', 'data-testid': 'report-tablix-editor' });
  if (!tablix || typeof tablix !== 'object') return root;
  if (!Array.isArray(tablix.columns)) tablix.columns = [];

  const ensureStyle = (key, defaults) => {
    if (!tablix[key] || typeof tablix[key] !== 'object') {
      tablix[key] = { ...defaults };
    }
    return tablix[key];
  };

  const redraw = () => {
    clearNode(root);
    const colCard = el('div', { className: 'report-panel-card' }, [
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${t('ui.report.tablix.columns')} (${tablix.columns.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': 'tablix-add-column',
              text: `+ ${t('ui.report.tablix.addColumn')}`,
              onClick: () => {
                tablix.columns.push({ field: '', label: '', width: 100, align: 'left' });
                onCommit?.();
                redraw();
              },
            })
          : null,
      ]),
    ]);

    tablix.columns.forEach((col, idx) => {
      const fSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': `tablix-col-field-${idx}`,
        onChange: () => {
          col.field = fSel.value;
          const opt = fieldOptions.find((o) => o.value === fSel.value);
          if (opt && !col.label) col.label = opt.label;
          onCommit?.();
          redraw();
        },
      }, [
        el('option', { value: '', text: t('ui.report.selectField') }),
        ...fieldOptions.map((o) =>
          el('option', { value: o.value, text: o.label, selected: o.value === col.field }),
        ),
        col.field && !fieldOptions.some((o) => o.value === col.field)
          ? el('option', { value: col.field, text: `${col.field} (${t('ui.designer.editor.unknownField')})`, selected: true })
          : null,
      ]);

      const lblIn = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        placeholder: t('ui.report.tablix.headerLabel'),
        value: col.label ?? '',
        'data-testid': `tablix-col-label-${idx}`,
        onInput: () => {
          col.label = lblIn.value;
          onChange?.();
        },
        onChange: () => onCommit?.(),
      });

      const wIn = el('input', {
        type: 'number',
        step: 'any',
        min: '0.01',
        className: 'input',
        disabled: readOnly,
        placeholder: `${t('ui.report.props.width')} (${unit})`,
        value: shown(col.width, unit),
        'data-testid': `tablix-col-width-${idx}`,
        onInput: () => {
          const pt = storePt(wIn.value, unit);
          if (pt !== undefined && pt > 0) col.width = pt;
          onChange?.();
        },
        onChange: () => onCommit?.(),
      });

      const aSel = el('select', {
        className: 'select',
        disabled: readOnly,
        'data-testid': `tablix-col-align-${idx}`,
        onChange: () => {
          col.align = aSel.value;
          onCommit?.();
        },
      }, ALIGN_OPTIONS.map((a) =>
        el('option', {
          value: a,
          text: t(`ui.report.props.align${a[0].toUpperCase()}${a.slice(1)}`),
          selected: (col.align || 'left') === a,
        }),
      ));

      const fmtIn = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        placeholder: '#,##0.00',
        value: col.format ?? '',
        onInput: () => {
          if (fmtIn.value) col.format = fmtIn.value;
          else delete col.format;
          onChange?.();
        },
        onChange: () => onCommit?.(),
      });

      colCard.appendChild(
        el('div', { className: 'report-tablix-col-row', 'data-testid': `tablix-col-row-${idx}` }, [
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.field') }), fSel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.tablix.headerLabel') }), lblIn]),
          el('div', { className: 'field' }, [el('label', { text: `${t('ui.report.props.width')} (${unit})` }), wIn]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.align') }), aSel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.format') }), fmtIn]),
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: t('ui.designer.editor.remove'),
                onClick: () => {
                  tablix.columns.splice(idx, 1);
                  onCommit?.();
                  redraw();
                },
              })
            : null,
        ]),
      );
    });
    root.appendChild(colCard);

    // Header & row dimensions and style
    const hhIn = el('input', {
      type: 'number',
      step: 'any',
      min: '1',
      className: 'input',
      disabled: readOnly,
      value: shown(tablix.headerHeight, unit),
      onInput: () => {
        const pt = storePt(hhIn.value, unit);
        if (pt !== undefined && pt > 0) tablix.headerHeight = pt;
        onChange?.();
      },
      onChange: () => onCommit?.(),
    });
    const rhIn = el('input', {
      type: 'number',
      step: 'any',
      min: '1',
      className: 'input',
      disabled: readOnly,
      value: shown(tablix.rowHeight, unit),
      onInput: () => {
        const pt = storePt(rhIn.value, unit);
        if (pt !== undefined && pt > 0) tablix.rowHeight = pt;
        onChange?.();
      },
      onChange: () => onCommit?.(),
    });

    const hFontSel = el('select', {
      className: 'select',
      disabled: readOnly,
      onChange: () => {
        const hs = ensureStyle('headerStyle', { bold: true, backgroundColor: '#eeeeee', padding: 4 });
        if (hFontSel.value) hs.fontFamily = hFontSel.value;
        else delete hs.fontFamily;
        onCommit?.();
      },
    }, FONT_OPTIONS.map((f) =>
      el('option', { value: f, text: f || '—', selected: (tablix.headerStyle?.fontFamily || '') === f }),
    ));

    const hBold = el('input', {
      type: 'checkbox',
      disabled: readOnly,
      checked: Boolean(tablix.headerStyle?.bold),
      onChange: () => {
        const hs = ensureStyle('headerStyle', { backgroundColor: '#eeeeee', padding: 4 });
        hs.bold = hBold.checked;
        onCommit?.();
      },
    });

    const hBg = el('input', {
      type: 'text',
      className: 'input mono',
      disabled: readOnly,
      placeholder: '#eeeeee',
      value: tablix.headerStyle?.backgroundColor ?? '',
      onInput: () => {
        const hs = ensureStyle('headerStyle', {});
        if (hBg.value.trim()) hs.backgroundColor = hBg.value.trim();
        else delete hs.backgroundColor;
        onChange?.();
      },
      onChange: () => onCommit?.(),
    });

    const bWidth = el('input', {
      type: 'number',
      step: 'any',
      min: '0',
      className: 'input',
      disabled: readOnly,
      placeholder: '0.5',
      value: tablix.border?.width != null ? shown(tablix.border.width, unit) : '',
      onInput: () => {
        const pt = storePt(bWidth.value, unit);
        if (pt !== undefined && pt >= 0) {
          ensureStyle('border', { color: '#999999' }).width = pt;
        }
        onChange?.();
      },
      onChange: () => onCommit?.(),
    });

    const bColor = el('input', {
      type: 'text',
      className: 'input mono',
      disabled: readOnly,
      placeholder: '#999999',
      value: tablix.border?.color ?? '',
      onInput: () => {
        const br = ensureStyle('border', { width: 0.5 });
        if (bColor.value.trim()) br.color = bColor.value.trim();
        else delete br.color;
        onChange?.();
      },
      onChange: () => onCommit?.(),
    });

    root.appendChild(
      el('div', { className: 'report-panel-card' }, [
        el('strong', { text: t('ui.report.tablix.styleTitle') }),
        el('div', { className: 'form-grid' }, [
          el('div', { className: 'field' }, [el('label', { text: `${t('ui.report.tablix.headerHeight')} (${unit})` }), hhIn]),
          el('div', { className: 'field' }, [el('label', { text: `${t('ui.report.tablix.rowHeight')} (${unit})` }), rhIn]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.fontFamily') }), hFontSel]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.bgColor') }), hBg]),
          el('div', { className: 'field' }, [el('label', { text: `${t('ui.report.tablix.border')} (${unit})` }), bWidth]),
          el('div', { className: 'field' }, [el('label', { text: t('ui.report.props.lineColor') }), bColor]),
        ]),
        el('label', { className: 'checkbox-row' }, [hBold, t('ui.report.props.bold')]),
      ]),
    );
  };

  redraw();
  return root;
}
