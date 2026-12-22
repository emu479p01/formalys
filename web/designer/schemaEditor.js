/**
 * Schema-driven artifact property editor powered directly by EMU-schema.json
 * (loaded from GET /api/designer/capabilities -> schemas.artifact).
 *
 * P12 #2 & #17 fixes:
 *  - Mixed `anyOf` schemas (e.g. view filter `value`: scalar | array | {parameter})
 *    render a branch-type selector and preserve the exact JSON type of untouched values.
 *  - Tuple `items: [...]` schemas (e.g. report `page.margins: [n, n, n, n]`)
 *    render fixed typed slots (numbers stay numbers, never coerced to strings).
 *  - Required enum selects include an explicit empty choice when the draft value is
 *    unset, so the UI never pretends an option is selected while draft is undefined.
 *  - Zero hardcoded English strings (all UI chrome goes through locales).
 */

import { el, clearNode } from '../core/dom.js';
import { t } from '../core/i18n.js';

function resolveEnumValues(schema) {
  if (!schema || typeof schema !== 'object') return null;
  if (Array.isArray(schema.enum)) return schema.enum;
  if (schema.const !== undefined) return [schema.const];
  if (Array.isArray(schema.anyOf)) {
    const vals = [];
    for (const branch of schema.anyOf) {
      if (branch?.const !== undefined) vals.push(branch.const);
      else if (Array.isArray(branch?.enum)) vals.push(...branch.enum);
      else return null;
    }
    return vals.length ? vals : null;
  }
  return null;
}

/**
 * Flattens nested `anyOf` branches (e.g. view.filters[].value has anyOf[anyOf[string,number,boolean,null], array, {parameter}]).
 */
export function flattenAnyOfBranches(schema) {
  if (!schema || !Array.isArray(schema.anyOf)) return null;
  if (resolveEnumValues(schema)) return null;
  const out = [];
  for (const branch of schema.anyOf) {
    if (branch && Array.isArray(branch.anyOf) && !resolveEnumValues(branch)) {
      out.push(...flattenAnyOfBranches(branch));
    } else if (branch && typeof branch === 'object') {
      out.push(branch);
    }
  }
  return out.length > 1 ? out : null;
}

export function detectMatchingBranch(branches, value) {
  if (value === undefined) return 0;
  if (value === null) {
    const idx = branches.findIndex((b) => b.type === 'null');
    if (idx >= 0) return idx;
  }
  if (typeof value === 'boolean') {
    const idx = branches.findIndex((b) => b.type === 'boolean');
    if (idx >= 0) return idx;
  }
  if (typeof value === 'number') {
    const idx = branches.findIndex((b) => b.type === 'number' || b.type === 'integer');
    if (idx >= 0) return idx;
  }
  if (typeof value === 'string') {
    const idx = branches.findIndex((b) => b.type === 'string' && (!b.const || b.const === value));
    if (idx >= 0) return idx;
  }
  if (Array.isArray(value)) {
    const idx = branches.findIndex((b) => b.type === 'array');
    if (idx >= 0) return idx;
  }
  if (value && typeof value === 'object') {
    const keys = Object.keys(value);
    // Prefer object branch whose required keys are all present
    const exact = branches.findIndex((b) => {
      if (b.type !== 'object' && !b.properties) return false;
      const req = b.required || [];
      return req.every((r) => keys.includes(r));
    });
    if (exact >= 0) return exact;
    const anyObj = branches.findIndex((b) => b.type === 'object' || b.properties);
    if (anyObj >= 0) return anyObj;
  }
  return 0;
}

function branchLabel(branch, idx) {
  if (branch.type === 'string') return t('ui.designer.editor.valueKind.text');
  if (branch.type === 'number' || branch.type === 'integer') return t('ui.designer.editor.valueKind.number');
  if (branch.type === 'boolean') return t('ui.designer.editor.valueKind.boolean');
  if (branch.type === 'null') return t('ui.designer.editor.valueKind.null');
  if (branch.type === 'array') return t('ui.designer.editor.valueKind.list');
  if (branch.type === 'object' || branch.properties) {
    if (branch.properties?.parameter) return t('ui.designer.editor.valueKind.parameter');
    const req = (branch.required || []).join(', ');
    return req ? `{ ${req} }` : t('ui.designer.editor.slotLabel', { num: idx + 1 });
  }
  return t('ui.designer.editor.slotLabel', { num: idx + 1 });
}

function primaryType(schema) {
  if (!schema || typeof schema !== 'object') return 'string';
  if (Array.isArray(schema.type)) {
    return schema.type.find((item) => item !== 'null') || 'string';
  }
  if (typeof schema.type === 'string') return schema.type;
  if (schema.properties || schema.additionalProperties) return 'object';
  if (schema.items) return 'array';
  return 'string';
}

function defaultForSchema(schema) {
  const enums = resolveEnumValues(schema);
  if (enums && enums.length) return enums[0];
  const branches = flattenAnyOfBranches(schema);
  if (branches) return defaultForSchema(branches[0]);
  const kind = primaryType(schema);
  if (kind === 'null') return null;
  if (kind === 'boolean') return false;
  if (kind === 'integer' || kind === 'number') return 0;
  if (kind === 'array') {
    if (Array.isArray(schema.items)) {
      return schema.items.map((itemSchema) => defaultForSchema(itemSchema));
    }
    return [];
  }
  if (kind === 'object') {
    const obj = {};
    if (schema?.properties) {
      for (const req of schema.required || []) {
        if (schema.properties[req]) {
          obj[req] = defaultForSchema(schema.properties[req]);
        }
      }
    }
    return obj;
  }
  return '';
}

function humanizeProp(name) {
  return String(name || '')
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .replace(/^./, (c) => c.toUpperCase());
}

/**
 * Renders a complete schema-driven editor for `draft` using its EMU-schema.json variant.
 */
export function renderSchemaEditor({ schema, draft, readOnly = false, onChange }) {
  const root = el('div', { className: 'schema-editor form-stack', 'data-testid': 'schema-editor' });
  if (!schema || !schema.properties) {
    root.appendChild(
      el('p', {
        className: 'muted-text',
        text: t('ui.designer.schemaUnavailable'),
      }),
    );
    return root;
  }

  const requiredSet = new Set(schema.required || []);
  const skipTop = new Set(['kind', 'name', 'app', 'model', 'layer']);

  const propEntries = Object.entries(schema.properties).filter(([key]) => !skipTop.has(key));
  for (const [propName, propSchema] of propEntries) {
    root.appendChild(
      renderPropertyField({
        propName,
        propSchema,
        value: draft[propName],
        required: requiredSet.has(propName),
        readOnly,
        pathPrefix: propName,
        onUpdate: (nextVal) => {
          if (nextVal === undefined) delete draft[propName];
          else draft[propName] = nextVal;
          onChange();
        },
      }),
    );
  }

  return root;
}

function renderPropertyField({ propName, propSchema, value, required, readOnly, pathPrefix, onUpdate }) {
  const enumVals = resolveEnumValues(propSchema);
  const branches = flattenAnyOfBranches(propSchema);
  const labelText = `${humanizeProp(propName)}${required ? ' *' : ''}`;
  const testId = `schema-prop-${pathPrefix.replace(/[^a-zA-Z0-9_-]/g, '_')}`;

  // Mixed `anyOf` branch picker (P12 #2)
  if (branches) {
    return renderAnyOfField({ propName, branches, value, labelText, required, readOnly, pathPrefix, onUpdate });
  }

  // Enum / const dropdown (P12 #17: explicit empty choice when unset so UI never fakes a selection)
  if (enumVals) {
    const isUnset = value === undefined || value === null || !enumVals.some((v) => String(v) === String(value));
    const sel = el('select', {
      className: 'select',
      disabled: readOnly,
      'data-testid': testId,
      onChange: () => {
        const raw = sel.value;
        if (raw === '') {
          onUpdate(undefined);
          return;
        }
        const matched = enumVals.find((v) => String(v) === raw);
        onUpdate(matched !== undefined ? matched : raw);
      },
    }, [
      !required || isUnset
        ? el('option', {
            value: '',
            text: required ? t('ui.designer.editor.selectRequired') : '—',
            selected: isUnset,
          })
        : null,
      ...enumVals.map((opt) =>
        el('option', {
          value: String(opt),
          text: String(opt),
          selected: !isUnset && String(value) === String(opt),
        }),
      ),
    ]);
    sel.value = isUnset ? '' : String(value);
    return el('div', { className: 'field' }, [
      el('label', { text: labelText }),
      sel,
    ]);
  }

  const type = primaryType(propSchema);

  // Null branch
  if (type === 'null') {
    return el('div', { className: 'field' }, [
      el('label', { text: labelText }),
      el('span', { className: 'muted-text mono', text: t('ui.designer.editor.valueKind.null') }),
    ]);
  }

  // Boolean checkbox
  if (type === 'boolean') {
    const cb = el('input', {
      type: 'checkbox',
      checked: Boolean(value),
      disabled: readOnly,
      'data-testid': testId,
      onChange: () => onUpdate(cb.checked),
    });
    return el('label', { className: 'checkbox-row' }, [cb, labelText]);
  }

  // Number / Integer
  if (type === 'integer' || type === 'number') {
    const input = el('input', {
      type: 'number',
      className: 'input',
      step: type === 'integer' ? '1' : 'any',
      disabled: readOnly,
      value: value !== undefined && value !== null ? String(value) : '',
      'data-testid': testId,
      onInput: () => {
        if (input.value === '') {
          onUpdate(undefined);
          return;
        }
        const n = Number(input.value);
        if (!Number.isNaN(n)) onUpdate(n);
      },
    });
    return el('div', { className: 'field' }, [
      el('label', { text: labelText }),
      input,
    ]);
  }

  // String
  if (type === 'string') {
    const isCode = propName === 'code';
    const control = isCode
      ? el('textarea', {
          className: 'textarea mono code-textarea',
          disabled: readOnly,
          'data-testid': testId,
          value: value !== undefined && value !== null ? String(value) : '',
          onInput: () => onUpdate(control.value),
        })
      : el('input', {
          type: 'text',
          className: 'input',
          disabled: readOnly,
          'data-testid': testId,
          value: value !== undefined && value !== null ? String(value) : '',
          onInput: () => onUpdate(control.value === '' && !required ? undefined : control.value),
        });
    if (isCode) control.value = value !== undefined && value !== null ? String(value) : '';
    return el('div', { className: 'field' }, [
      el('label', { text: labelText }),
      control,
    ]);
  }

  // Array (tuple items OR homogeneous list)
  if (type === 'array') {
    if (Array.isArray(propSchema.items)) {
      return renderTupleField({ propSchema, value, labelText, readOnly, pathPrefix, onUpdate });
    }
    return renderArrayField({ propName, propSchema, value, labelText, readOnly, pathPrefix, onUpdate });
  }

  // Object
  if (type === 'object') {
    return renderObjectField({ propName, propSchema, value, labelText, readOnly, pathPrefix, onUpdate });
  }

  return el('div', { className: 'field' }, [
    el('label', { text: labelText }),
    el('span', { className: 'muted-text mono', text: value !== undefined ? JSON.stringify(value) : '—' }),
  ]);
}

function renderAnyOfField({ propName, branches, value, labelText, required, readOnly, pathPrefix, onUpdate }) {
  let activeIdx = detectMatchingBranch(branches, value);
  let curValue = value;
  const host = el('div', { className: 'schema-object-box', 'data-testid': `schema-anyof-${pathPrefix.replace(/[^a-zA-Z0-9_-]/g, '_')}` });

  const redraw = () => {
    clearNode(host);
    const branchSel = el('select', {
      className: 'select',
      disabled: readOnly,
      'aria-label': `${labelText} — ${t('ui.designer.editor.anyOfType')}`,
      'data-testid': `schema-anyof-select-${pathPrefix.replace(/[^a-zA-Z0-9_-]/g, '_')}`,
      onChange: () => {
        activeIdx = Number(branchSel.value);
        curValue = defaultForSchema(branches[activeIdx]);
        onUpdate(curValue);
        redraw();
      },
    }, branches.map((b, i) => el('option', { value: String(i), text: branchLabel(b, i), selected: i === activeIdx })));
    branchSel.value = String(activeIdx);

    const activeBranch = branches[activeIdx];
    const editorNode = renderPropertyField({
      propName,
      propSchema: activeBranch,
      value: curValue,
      required,
      readOnly,
      pathPrefix: `${pathPrefix}_b${activeIdx}`,
      onUpdate: (nv) => {
        curValue = nv;
        onUpdate(nv);
      },
    });

    host.appendChild(
      el('div', { className: 'form-stack-tight' }, [
        el('div', { className: 'field' }, [
          el('label', { text: `${labelText} (${t('ui.designer.editor.anyOfType')})` }),
          branchSel,
        ]),
        editorNode,
      ]),
    );
  };

  redraw();
  return host;
}

/**
 * Fixed-slot tuple editor (e.g. report `page.margins: [number, number, number, number]`).
 * Preserves exact slot types (numbers stay numbers, P12 #2).
 */
function renderTupleField({ propSchema, value, labelText, readOnly, pathPrefix, onUpdate }) {
  const slotSchemas = propSchema.items;
  let tuple = Array.isArray(value)
    ? [...value]
    : slotSchemas.map((s) => defaultForSchema(s));
  while (tuple.length < slotSchemas.length) {
    tuple.push(defaultForSchema(slotSchemas[tuple.length]));
  }

  const grid = el('div', { className: 'form-grid' });
  slotSchemas.forEach((slotSchema, idx) => {
    const slotType = primaryType(slotSchema);
    const input = el('input', {
      type: slotType === 'number' || slotType === 'integer' ? 'number' : 'text',
      step: slotType === 'integer' ? '1' : 'any',
      className: 'input',
      disabled: readOnly,
      value: tuple[idx] !== undefined && tuple[idx] !== null ? String(tuple[idx]) : '',
      'data-testid': `schema-tuple-${pathPrefix.replace(/[^a-zA-Z0-9_-]/g, '_')}-${idx}`,
      onInput: () => {
        const next = [...tuple];
        if (slotType === 'number' || slotType === 'integer') {
          const n = Number(input.value);
          if (Number.isNaN(n)) return;
          next[idx] = n;
        } else {
          next[idx] = input.value;
        }
        tuple = next;
        onUpdate(next);
      },
    });
    grid.appendChild(
      el('div', { className: 'field' }, [
        el('label', { text: t('ui.designer.editor.slotLabel', { num: idx + 1 }) }),
        input,
      ]),
    );
  });

  return el('div', { className: 'schema-object-box' }, [
    el('strong', { className: 'schema-obj-title', text: labelText }),
    grid,
  ]);
}

function renderArrayField({ propSchema, value, labelText, readOnly, pathPrefix, onUpdate }) {
  const items = Array.isArray(value) ? value : [];
  const itemSchema = propSchema.items || { type: 'string' };
  const itemBranches = flattenAnyOfBranches(itemSchema);
  const itemType = primaryType(itemSchema);
  const host = el('div', { className: 'schema-array-box' });

  const redraw = () => {
    clearNode(host);
    const list = Array.isArray(value) ? value : items;

    host.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${labelText} (${list.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              'data-testid': `schema-add-${pathPrefix.replace(/[^a-zA-Z0-9_-]/g, '_')}`,
              text: `+ ${t('ui.common.create')}`,
              onClick: () => {
                const next = [...list, defaultForSchema(itemSchema)];
                value = next;
                onUpdate(next);
                redraw();
              },
            })
          : null,
      ]),
    );

    if (list.length === 0) {
      host.appendChild(el('p', { className: 'muted-text', text: t('ui.common.none') }));
      return;
    }

    list.forEach((entry, idx) => {
      const rowActions = !readOnly
        ? el('div', { className: 'row-actions' }, [
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              disabled: idx === 0,
              text: '↑',
              'aria-label': t('ui.designer.editor.moveUp'),
              onClick: () => {
                const next = [...list];
                [next[idx - 1], next[idx]] = [next[idx], next[idx - 1]];
                value = next;
                onUpdate(next);
                redraw();
              },
            }),
            el('button', {
              type: 'button',
              className: 'btn btn-sm',
              disabled: idx === list.length - 1,
              text: '↓',
              'aria-label': t('ui.designer.editor.moveDown'),
              onClick: () => {
                const next = [...list];
                [next[idx + 1], next[idx]] = [next[idx], next[idx + 1]];
                value = next;
                onUpdate(next);
                redraw();
              },
            }),
            el('button', {
              type: 'button',
              className: 'btn btn-quiet btn-sm',
              text: '×',
              'aria-label': t('ui.designer.editor.remove'),
              onClick: () => {
                const next = list.filter((_, i) => i !== idx);
                value = next;
                onUpdate(next);
                redraw();
              },
            }),
          ])
        : null;

      if (itemBranches) {
        host.appendChild(
          el('div', { className: 'schema-item-card' }, [
            el('div', { className: 'schema-item-head' }, [
              el('span', { className: 'muted-text mono', text: `#${idx + 1}` }),
              rowActions,
            ]),
            renderAnyOfField({
              propName: String(idx + 1),
              branches: itemBranches,
              value: entry,
              labelText: `#${idx + 1}`,
              required: false,
              readOnly,
              pathPrefix: `${pathPrefix}_${idx}`,
              onUpdate: (nv) => {
                const next = [...list];
                next[idx] = nv;
                value = next;
                onUpdate(next);
              },
            }),
          ]),
        );
      } else if (itemType === 'object' && itemSchema.properties) {
        const cardBody = el('div', { className: 'form-grid' });
        const reqSet = new Set(itemSchema.required || []);
        for (const [k, subSchema] of Object.entries(itemSchema.properties)) {
          cardBody.appendChild(
            renderPropertyField({
              propName: k,
              propSchema: subSchema,
              value: entry?.[k],
              required: reqSet.has(k),
              readOnly,
              pathPrefix: `${pathPrefix}_${idx}_${k}`,
              onUpdate: (nv) => {
                const next = [...list];
                const clone = { ...(next[idx] || {}) };
                if (nv === undefined) delete clone[k];
                else clone[k] = nv;
                next[idx] = clone;
                value = next;
                onUpdate(next);
              },
            }),
          );
        }
        host.appendChild(
          el('div', { className: 'schema-item-card' }, [
            el('div', { className: 'schema-item-head' }, [
              el('span', { className: 'muted-text mono', text: `#${idx + 1}` }),
              rowActions,
            ]),
            cardBody,
          ]),
        );
      } else {
        const input = el('input', {
          type: itemType === 'number' || itemType === 'integer' ? 'number' : 'text',
          step: itemType === 'integer' ? '1' : 'any',
          className: 'input',
          disabled: readOnly,
          value: entry !== undefined && entry !== null ? String(entry) : '',
          onInput: () => {
            const next = [...list];
            if (itemType === 'number' || itemType === 'integer') {
              const n = Number(input.value);
              if (Number.isNaN(n)) return;
              next[idx] = n;
            } else {
              next[idx] = input.value;
            }
            value = next;
            onUpdate(next);
          },
        });
        host.appendChild(el('div', { className: 'schema-primitive-row' }, [input, rowActions]));
      }
    });
  };

  redraw();
  return host;
}

function renderObjectField({ propSchema, value, labelText, readOnly, pathPrefix, onUpdate }) {
  const host = el('div', { className: 'schema-object-box' });

  // Case A: structured object with defined properties
  if (propSchema.properties) {
    const obj = value && typeof value === 'object' ? value : {};
    const reqSet = new Set(propSchema.required || []);
    const grid = el('div', { className: 'form-grid' });
    for (const [k, subSchema] of Object.entries(propSchema.properties)) {
      grid.appendChild(
        renderPropertyField({
          propName: k,
          propSchema: subSchema,
          value: obj[k],
          required: reqSet.has(k),
          readOnly,
          pathPrefix: `${pathPrefix}_${k}`,
          onUpdate: (nv) => {
            const next = { ...obj };
            if (nv === undefined) delete next[k];
            else next[k] = nv;
            value = next;
            onUpdate(Object.keys(next).length ? next : undefined);
          },
        }),
      );
    }
    host.appendChild(el('strong', { className: 'schema-obj-title', text: labelText }));
    host.appendChild(grid);
    return host;
  }

  // Case B: key/value dictionary (e.g. translation resources, parameterBindings)
  const redrawMap = () => {
    clearNode(host);
    const mapObj = value && typeof value === 'object' ? value : {};
    const entries = Object.entries(mapObj);
    host.appendChild(
      el('div', { className: 'schema-section-head' }, [
        el('strong', { text: `${labelText} (${entries.length})` }),
        !readOnly
          ? el('button', {
              type: 'button',
              className: 'btn btn-sm',
              text: `+ ${t('ui.designer.editor.addResource')}`,
              onClick: () => {
                const next = { ...mapObj, [`key_${entries.length + 1}`]: '' };
                value = next;
                onUpdate(next);
                redrawMap();
              },
            })
          : null,
      ]),
    );
    if (entries.length === 0) {
      host.appendChild(el('p', { className: 'muted-text', text: t('ui.common.none') }));
      return;
    }
    for (const [k, v] of entries) {
      let currentKey = k;
      const keyInput = el('input', {
        type: 'text',
        className: 'input mono',
        disabled: readOnly,
        value: k,
        onChange: () => {
          const nk = keyInput.value.trim();
          if (!nk || nk === currentKey) return;
          const next = { ...mapObj };
          const oldVal = next[currentKey];
          delete next[currentKey];
          next[nk] = oldVal;
          currentKey = nk;
          value = next;
          onUpdate(next);
          redrawMap();
        },
      });
      const valInput = el('input', {
        type: 'text',
        className: 'input',
        disabled: readOnly,
        value: typeof v === 'string' ? v : JSON.stringify(v ?? ''),
        onInput: () => {
          const next = { ...mapObj, [currentKey]: valInput.value };
          value = next;
          onUpdate(next);
        },
      });
      host.appendChild(
        el('div', { className: 'schema-kv-row' }, [
          keyInput,
          valInput,
          !readOnly
            ? el('button', {
                type: 'button',
                className: 'btn btn-quiet btn-sm',
                text: '×',
                'aria-label': t('ui.designer.editor.remove'),
                onClick: () => {
                  const next = { ...mapObj };
                  delete next[currentKey];
                  value = next;
                  onUpdate(next);
                  redrawMap();
                },
              })
            : null,
        ]),
      );
    }
  };
  redrawMap();
  return host;
}
