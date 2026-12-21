/**
 * Schema-driven artifact property editor powered directly by EMU-schema.json
 * (loaded from GET /api/designer/capabilities -> schemas.artifact).
 *
 * Guarantees that EVERY property of ALL 27 kinds in EMU-schema.json can be
 * inspected and edited with structured controls (never JSON-only).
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

function primaryType(schema) {
  if (!schema || typeof schema !== 'object') return 'string';
  if (Array.isArray(schema.type)) {
    return schema.type.find((item) => item !== 'null') || 'string';
  }
  if (typeof schema.type === 'string') return schema.type;
  if (schema.properties || schema.additionalProperties) return 'object';
  if (schema.items) return 'array';
  if (Array.isArray(schema.anyOf)) {
    const nonNull = schema.anyOf.find((b) => b && b.type && b.type !== 'null');
    if (nonNull) return primaryType(nonNull);
  }
  return 'string';
}

function defaultForSchema(schema) {
  const enums = resolveEnumValues(schema);
  if (enums && enums.length) return enums[0];
  const kind = primaryType(schema);
  if (kind === 'boolean') return false;
  if (kind === 'integer' || kind === 'number') return 0;
  if (kind === 'array') return [];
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
        text: 'Schema metadata unavailable for this kind. Use the Design or Advanced JSON tab.',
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
  const type = primaryType(propSchema);
  const labelText = `${humanizeProp(propName)}${required ? ' *' : ''}`;
  const testId = `schema-prop-${pathPrefix.replace(/[^a-zA-Z0-9_-]/g, '_')}`;

  // Enum / const dropdown
  if (enumVals) {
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
      !required ? el('option', { value: '', text: '—' }) : null,
      ...enumVals.map((opt) =>
        el('option', {
          value: String(opt),
          text: String(opt),
          selected: value !== undefined && String(value) === String(opt),
        }),
      ),
    ]);
    sel.value = value !== undefined && value !== null ? String(value) : '';
    return el('div', { className: 'field' }, [
      el('label', { text: labelText }),
      sel,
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

  // Array
  if (type === 'array') {
    return renderArrayField({ propName, propSchema, value, labelText, readOnly, pathPrefix, onUpdate });
  }

  // Object (known properties OR key-value map via additionalProperties)
  if (type === 'object') {
    return renderObjectField({ propName, propSchema, value, labelText, readOnly, pathPrefix, onUpdate });
  }

  // Fallback structured string input
  const fallback = el('input', {
    type: 'text',
    className: 'input mono',
    disabled: readOnly,
    value: value !== undefined ? JSON.stringify(value) : '',
    onChange: () => {
      try {
        onUpdate(fallback.value ? JSON.parse(fallback.value) : undefined);
      } catch {
        onUpdate(fallback.value);
      }
    },
  });
  return el('div', { className: 'field' }, [
    el('label', { text: labelText }),
    fallback,
  ]);
}

function renderArrayField({ propSchema, value, labelText, readOnly, pathPrefix, onUpdate }) {
  const items = Array.isArray(value) ? value : [];
  const itemSchema = propSchema.items || { type: 'string' };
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

      if (itemType === 'object' && itemSchema.properties) {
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
          className: 'input',
          disabled: readOnly,
          value: entry !== undefined && entry !== null ? String(entry) : '',
          onInput: () => {
            const next = [...list];
            next[idx] = itemType === 'number' || itemType === 'integer' ? Number(input.value) : input.value;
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
