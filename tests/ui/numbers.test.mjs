import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';
import {
  computeAggregates,
  editRealLocale,
  formatFieldValue,
  formatRealLocale,
  hidesDigits,
} from '../../web/work/format.js';

const { body } = installDom();
const { renderFieldControl, renderListLayout } = await import('../../web/work/formRenderer.js');

test('a real value shows at least two decimals with grouping and keeps every digit', () => {
  const cases = [
    ['300', '300.00'],
    [300, '300.00'],
    ['1234.5', '1,234.50'],
    ['1000000', '1,000,000.00'],
    ['1.2345', '1.2345'],
    ['1.50000', '1.50000'],
    ['-1234.5', '-1,234.50'],
    ['0', '0.00'],
    ['9007199254740993.125', '9,007,199,254,740,993.125'],
    ['', ''],
    [null, ''],
    ['12a', '12a'],
  ];
  for (const [raw, shown] of cases) {
    assert.equal(formatRealLocale(raw, 'en'), shown, String(raw));
  }
  assert.equal(formatRealLocale('300', 'th'), '300.00');
});

test('field metadata decimals shows exactly that many, rounded half away from zero', () => {
  const cases = [
    ['2.5', 0, '3'],
    ['-2.5', 0, '-3'],
    ['1234.565', 2, '1,234.57'],
    ['-1234.565', 2, '-1,234.57'],
    ['1.2344999999999999999', 3, '1.234'],
    ['-0.001', 2, '0.00'],
    ['5', 4, '5.0000'],
    ['999.995', 2, '1,000.00'],
  ];
  for (const [raw, decimals, shown] of cases) {
    assert.equal(formatRealLocale(raw, 'en', decimals), shown, `${raw} @ ${decimals}`);
  }
  assert.equal(hidesDigits('1.2345', 2), true);
  assert.equal(hidesDigits('1.2000', 2), false);
  assert.equal(hidesDigits('1.2345', null), false);
});

test('lists and read-only text use the same rule, int and codes do not change', () => {
  assert.equal(formatFieldValue({ name: 'price', type: 'real' }, '300'), '300.00');
  assert.equal(formatFieldValue({ name: 'rate', type: 'real', decimals: 4 }, '35.5'), '35.5000');
  assert.equal(formatFieldValue({ name: 'qty', type: 'int' }, '300'), '300');
  assert.equal(formatFieldValue({ name: 'code', type: 'string' }, '300'), '300');
  assert.equal(editRealLocale('1234.5000', 'en'), '1234.5000');
  assert.equal(editRealLocale('12a', 'en'), '12a');
});

test('totals round averages and follow the field rule', () => {
  const fields = [
    { name: 'price', type: 'real' },
    { name: 'rate', type: 'real', decimals: 3 },
    { name: 'qty', type: 'int' },
  ];
  const rows = [
    { price: '10', rate: '1', qty: 1 },
    { price: '0', rate: '0', qty: 2 },
    { price: '0', rate: '0', qty: 2 },
  ];
  const got = computeAggregates(rows, [
    { fn: 'sum', field: 'price' },
    { fn: 'avg', field: 'price' },
    { fn: 'avg', field: 'rate' },
    { fn: 'sum', field: 'qty' },
    { fn: 'avg', field: 'qty' },
    { fn: 'count' },
  ], 'en', fields).map((a) => a.formatted);
  assert.deepEqual(got, ['10.00', '3.33', '0.333', '5', '1.67', '3']);
  const precise = computeAggregates(
    [{ price: '0.1234' }, { price: '0.1235' }, { price: '0.1235' }],
    [{ fn: 'avg', field: 'price' }],
    'en',
    fields,
  );
  assert.equal(precise[0].formatted, '0.1235', 'the average keeps the precision of its inputs');
});

function realControl(field, value, extra = {}) {
  const changes = [];
  const input = renderFieldControl({
    field: { name: 'price', type: 'real', ...field },
    value,
    onChange: (v) => changes.push(v),
    ...extra,
  });
  body.appendChild(input);
  return { input, changes };
}

test('focus shows the exact value, blur formats it, and neither reports a change', () => {
  const { input, changes } = realControl({ decimals: 2 }, '1234.5678');
  assert.equal(input.value, '1,234.57');
  assert.equal(input.getAttribute('title'), '1234.5678');
  input.dispatch('focus');
  assert.equal(input.value, '1234.5678');
  input.dispatch('blur');
  assert.equal(input.value, '1,234.57');
  assert.deepEqual(changes, []);
});

test('typed text is sent exactly; invalid text stays as typed', () => {
  const { input, changes } = realControl({}, '300');
  assert.equal(input.value, '300.00');
  input.dispatch('focus');
  input.value = '1,234.5';
  input.dispatch('input');
  input.dispatch('blur');
  assert.equal(input.value, '1,234.50');
  input.dispatch('focus');
  assert.equal(input.value, '1234.5');
  input.value = '12x';
  input.dispatch('input');
  input.dispatch('blur');
  assert.equal(input.value, '12x');
  input.dispatch('focus');
  assert.equal(input.value, '12x');
  assert.deepEqual(changes, ['1234.5', '12x']);
});

test('a read-only value that hides digits can still be focused to read it', () => {
  const rounded = realControl({ decimals: 0, readOnly: true }, '2.75').input;
  assert.equal(rounded.value, '3');
  assert.equal(rounded.disabled, false);
  assert.equal(rounded.getAttribute('readonly'), '');
  rounded.dispatch('focus');
  assert.equal(rounded.value, '2.75');
  rounded.dispatch('blur');
  assert.equal(rounded.value, '3');
  const plain = realControl({ readOnly: true }, '2.75').input;
  assert.equal(plain.disabled, true);
});

test('a list cell that hides digits carries the exact value', () => {
  const view = renderListLayout({
    form: { name: 'F', table: 'T', listFields: ['rate'] },
    table: { name: 'T', fields: [{ name: 'rate', type: 'real', label: 'Rate', decimals: 2 }] },
    rows: [{ id: 1, rate: '35.12345' }],
  });
  const cell = view.findAll((n) => n.tagName === 'TD' && n.textContent === '35.12')[0];
  assert.equal(cell.getAttribute('title'), '35.12345');
});
