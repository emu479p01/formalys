import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { PART2_FEATURE_ROUTES, UNBUILT_PART2_FEATURES, isPart2FeatureBuilt } from '../../web/work/part2.js';

import {
  ENCRYPTED_FIELD_MASK,
  parseDecimal,
  decimalToString,
  addDecimal,
  mulDecimal,
  divDecimalByInt,
  compareDecimal,
  formatDecimalLocale,
  parseDecimalLocale,
  formatIntLocale,
  parseIntLocale,
  formatDateLocale,
  formatFieldValue,
  computeAggregates,
} from '../../web/work/format.js';
import {
  buildWritablePayload,
  validateRecord,
  buildConflictEntries,
  resolveConflictRecord,
  saveDraftRef,
  loadDraftRef,
  clearDraftRef,
  filterOperatorsForField,
  buildListParams,
  readSavedQuery,
  describeDeleteImpact,
  describeHistoryEntry,
  resolveLookupLabels,
  listColumns,
  reportParameterKey,
  buildReportQuery,
  isDatetimeParameter,
  reportDatetimeValue,
} from '../../web/work/logic.js';
import { ScopedStateStore } from '../../web/core/state.js';
import { t, setLocale } from '../../web/core/i18n.js';

test('exact decimal arithmetic avoids IEEE-754 drift', () => {
  // 0.1 + 0.2 === 0.3 (not 0.30000000000000004)
  assert.equal(addDecimal('0.1', '0.2'), '0.3');
  assert.equal(addDecimal('9999999999999999999.01', '0.02'), '9999999999999999999.03');
  assert.equal(addDecimal('-1.50', '0.25'), '-1.25');
  assert.equal(mulDecimal('19.99', '3'), '59.97');
  assert.equal(divDecimalByInt('10', 3, 4), '3.3333');
  assert.equal(divDecimalByInt('10', 4, 4), '2.5');
  assert.equal(compareDecimal('1.20', '1.2'), 0);
  assert.equal(compareDecimal('1.201', '1.2'), 1);
  assert.equal(compareDecimal('-2', '-1'), -1);

  const parsed = parseDecimal('1.23e-4');
  assert.equal(decimalToString(parsed), '0.000123');
});

test('locale decimal and integer formatting/parsing never use parseFloat', () => {
  assert.equal(formatDecimalLocale('1750.50', 'en'), '1,750.50');
  assert.equal(formatDecimalLocale('1234567.890', 'en'), '1,234,567.890');
  assert.equal(formatDecimalLocale('1750.50', 'th'), '1,750.50');
  assert.equal(formatDecimalLocale('9007199254740993.12345', 'en'), '9,007,199,254,740,993.12345');
  assert.equal(formatDecimalLocale('100.00', 'en'), '100.00');
  assert.equal(parseDecimalLocale('1,234,567.8900', 'en'), '1234567.8900');
  assert.equal(parseDecimalLocale('not-a-number', 'en'), null);
  assert.equal(formatIntLocale('1234567', 'en'), '1,234,567');
  assert.equal(parseIntLocale('1,234,567', 'en'), 1234567);
  assert.equal(parseIntLocale('12.3', 'en'), null);
  const enDate = formatDateLocale('2026-12-22', 'en', false);
  const thDate = formatDateLocale('2026-12-22', 'th', false);
  assert.ok(enDate.includes('2026'));
  assert.ok(thDate.includes('2569') || thDate.includes('2026'));
});

test('formatFieldValue handles enum labels, lookups, booleans, encrypted mask', () => {
  const enums = [{ name: 'Status', values: [{ value: 1, name: 'open', label: 'Open' }, { value: 2, name: 'closed', label: 'Closed' }] }];
  const lookups = { Customer: { 42: 'Acme Corp' } };
  assert.equal(formatFieldValue({ name: 'status', type: 'enum', enumName: 'Status' }, 1, { enums }), 'Open');
  assert.equal(formatFieldValue({ name: 'cust', type: 'reference', reference: { table: 'Customer' } }, 42, { lookups }), 'Acme Corp');
  assert.equal(formatFieldValue({ name: 'active', type: 'boolean' }, true, { yesLabel: 'Yes', noLabel: 'No' }), 'Yes');
  assert.equal(formatFieldValue({ name: 'secret', type: 'string', encrypted: true }, 'anything'), ENCRYPTED_FIELD_MASK);
  assert.equal(formatFieldValue({ name: 'secret', type: 'string', encrypted: true }, ''), '');
});

test('computeAggregates computes exact count, sum, avg on active lines only', () => {
  const rows = [
    { amount: '0.1', _delete: false },
    { amount: '0.2', _delete: false },
    { amount: '100.0', _delete: true },
  ];
  const aggs = computeAggregates(rows, [
    { fn: 'count' },
    { fn: 'sum', field: 'amount' },
    { fn: 'avg', field: 'amount' },
  ], 'en');
  assert.equal(aggs[0].raw, '2');
  assert.equal(aggs[1].raw, '0.3');
  assert.equal(aggs[2].raw, '0.15');
});

test('buildWritablePayload omits unchanged encrypted mask, readOnly, and attaches sys_version + _fw_lines', () => {
  const table = {
    name: 'Order',
    fields: [
      { name: 'title', type: 'string' },
      { name: 'code', type: 'string', readOnly: true },
      { name: 'apiSecret', type: 'string', encrypted: true },
      { name: 'amount', type: 'real' },
    ],
  };
  const payload = buildWritablePayload({
    table,
    record: { id: 7, sys_version: 3, title: 'SO-1', code: 'AUTO', apiSecret: ENCRYPTED_FIELD_MASK, amount: '' },
    createMode: false,
    linesPayload: { OrderLine: [{ qty: 2 }] },
  });
  assert.deepEqual(payload, {
    title: 'SO-1',
    amount: null,
    sys_version: 3,
    _fw_lines: { OrderLine: [{ qty: 2 }] },
  });
  assert.equal('apiSecret' in payload, false);
  assert.equal('code' in payload, false);
});

test('validateRecord flags required, integer, decimal, and maxLength issues', () => {
  setLocale('en');
  const table = {
    name: 'Order',
    fields: [
      { name: 'title', type: 'string', label: 'Title', mandatory: true, maxLength: 5 },
      { name: 'qty', type: 'int', label: 'Quantity' },
      { name: 'price', type: 'real', label: 'Price' },
    ],
  };
  const { errors } = validateRecord({
    table,
    record: { title: '', qty: '3.5', price: 'abc' },
    createMode: true,
    locale: 'en',
    t,
  });
  assert.equal(errors.length, 3);
  assert.equal(errors[0].field, 'title');
  assert.equal(errors[1].field, 'qty');
  assert.equal(errors[2].field, 'price');
});

test('conflict detection compares base, local, and server and preserves sys_version', () => {
  const table = {
    name: 'Order',
    fields: [
      { name: 'title', type: 'string', label: 'Title' },
      { name: 'note', type: 'string', label: 'Note' },
      { name: 'apiSecret', type: 'string', label: 'Secret', encrypted: true },
    ],
  };
  const base = { title: 'A', note: 'Old', apiSecret: ENCRYPTED_FIELD_MASK, sys_version: 1 };
  const local = { title: 'Mine', note: 'Old', apiSecret: ENCRYPTED_FIELD_MASK, sys_version: 1 };
  const server = { title: 'Theirs', note: 'ServerNote', apiSecret: ENCRYPTED_FIELD_MASK, sys_version: 2 };

  const entries = buildConflictEntries({ table, baseRecord: base, localRecord: local, serverRecord: server });
  assert.equal(entries.length, 2);
  assert.equal(entries.find((e) => e.field === 'title').defaultChoice, 'local');
  assert.equal(entries.find((e) => e.field === 'note').defaultChoice, 'server');

  const merged = resolveConflictRecord({
    table,
    serverRecord: server,
    localRecord: local,
    choices: { title: 'local', note: 'server' },
  });
  assert.equal(merged.title, 'Mine');
  assert.equal(merged.note, 'ServerNote');
  assert.equal(merged.sys_version, 2);
  assert.equal(merged.apiSecret, ENCRYPTED_FIELD_MASK);
});

test('draft references are partitioned by account and app', () => {
  const scoped = new ScopedStateStore();
  scoped.syncAccount({ id: 1, email: 'a@example.test' });
  saveDraftRef(scoped, { app: 'sales', form: 'OrderForm', recordId: 'new', token: 'tok-1', table: 'Order', values: { title: 'Draft A' } });
  assert.equal(loadDraftRef(scoped, { app: 'sales', form: 'OrderForm', recordId: 'new' }).token, 'tok-1');
  assert.equal(loadDraftRef(scoped, { app: 'hr', form: 'OrderForm', recordId: 'new' }), null);

  scoped.syncAccount({ id: 2, email: 'b@example.test' });
  assert.equal(loadDraftRef(scoped, { app: 'sales', form: 'OrderForm', recordId: 'new' }), null);

  scoped.syncAccount({ id: 1, email: 'a@example.test' });
  clearDraftRef(scoped, { app: 'sales', form: 'OrderForm', recordId: 'new' });
  assert.equal(loadDraftRef(scoped, { app: 'sales', form: 'OrderForm', recordId: 'new' }), null);
});

test('a saved filter gives back its search, sort and conditions', () => {
  const fieldFilters = [{ field: 'status', operator: 'eq', value: '1' }];
  const stored = JSON.stringify(buildListParams({ sortKey: 'amount', sortDir: 'asc', search: 'inv', fieldFilters }));
  const expected = { search: 'inv', sortKey: 'amount', sortDir: 'asc', fieldFilters };
  assert.deepEqual(readSavedQuery(stored, [{ name: 'status' }, { name: 'amount' }]), expected);
  assert.deepEqual(readSavedQuery(stored, [{ name: 'amount' }]), { ...expected, fieldFilters: [] }, 'the field is gone');
  assert.deepEqual(readSavedQuery('{}'), { search: '', sortKey: '', sortDir: '', fieldFilters: [] });
});

test('filter operators exclude encrypted fields and buildListParams encodes query', () => {
  assert.deepEqual(filterOperatorsForField({ type: 'string', encrypted: true }), []);
  assert.deepEqual(filterOperatorsForField({ type: 'string' }), ['contains', 'eq', 'ne']);
  assert.deepEqual(filterOperatorsForField({ type: 'boolean' }), ['eq', 'ne']);

  const params = buildListParams({
    limit: 25,
    offset: 50,
    sortKey: 'amount',
    sortDir: 'asc',
    search: 'inv',
    fieldFilters: [{ field: 'status', operator: 'eq', value: '1' }],
  });
  assert.deepEqual(params, {
    limit: '25',
    offset: '50',
    sort: 'amount:asc',
    search: 'inv',
    'filter.status.eq': '1',
  });
});

test('describeDeleteImpact categorizes restrict, cascade, and setNull references', () => {
  const table = { name: 'Order', label: 'Order' };
  const tables = [
    table,
    { name: 'OrderLine', label: 'Order line', fields: [{ name: 'orderId', label: 'Order', type: 'reference', reference: { table: 'Order', onDelete: 'cascade' } }] },
    { name: 'Payment', label: 'Payment', fields: [{ name: 'orderId', label: 'Order', type: 'reference', reference: { table: 'Order', onDelete: 'restrict' } }] },
    { name: 'Note', label: 'Note', fields: [{ name: 'orderId', label: 'Order', type: 'reference', reference: { table: 'Order', onDelete: 'setNull' } }] },
  ];
  const impact = describeDeleteImpact({ table, tables });
  assert.equal(impact.cascades.length, 1);
  assert.equal(impact.blockedBy.length, 1);
  assert.equal(impact.clears.length, 1);
});

test('describeHistoryEntry produces plain-language summaries', () => {
  setLocale('en');
  const desc = describeHistoryEntry({ action: 'insert', actor: 'owner@example.test', at: '2026-12-22T10:00:00Z' }, { table: null, t });
  assert.equal(desc.summary, 'Created by owner@example.test');
});

test('resolveLookupLabels batches distinct page IDs via ids= and uses neutral fallback when missing', async () => {
  const calls = [];
  const fakeApi = {
    async get(url) {
      calls.push(url);
      if (url.includes('ids=250%2C999') || url.includes('ids=250,999')) {
        return { data: [{ id: 250, display: 'Customer Two Fifty' }] };
      }
      return { data: [] };
    },
  };
  const table = {
    name: 'Order',
    fields: [{ name: 'customerId', type: 'reference', reference: { table: 'Customer' } }],
  };
  const lookups = { Customer: { 10: 'Cached Ten' } };
  await resolveLookupLabels({
    api: fakeApi,
    table,
    rows: [
      { customerId: 10 },
      { customerId: 250 },
      { customerId: 250 },
      { customerId: 999 },
      { customerId: null },
    ],
    lookups,
    unavailableLabel: 'Record unavailable',
  });
  assert.equal(calls.length, 1);
  assert.match(calls[0], /\/api\/data\/Customer\?lookup=1&ids=250/);
  assert.equal(lookups.Customer[10], 'Cached Ten');
  assert.equal(lookups.Customer[250], 'Customer Two Fifty');
  assert.equal(lookups.Customer[999], 'Record unavailable');
});

test('saved lines ask for each referenced table once, 200 ids a request, and say so when left out', async () => {
  const calls = [];
  const fakeApi = {
    async get(url) {
      calls.push(url);
      const ids = new URL(url, 'http://x').searchParams.get('ids').split(',').map(Number);
      return { data: ids.filter((id) => id !== 2).map((id) => ({ id, display: `Item ${id}` })) };
    },
  };
  const ref = (name) => ({ name, type: 'reference', reference: { table: 'Item' } });
  const lookups = {};
  const sources = [
    { table: { fields: [ref('itemId')] }, rows: [{ itemId: 1 }, { itemId: 2 }] },
    { table: { fields: [ref('partId')] }, rows: Array.from({ length: 250 }, (_, i) => ({ partId: i + 1 })) },
  ];
  const first = resolveLookupLabels({ api: fakeApi, sources, lookups, showIdFirst: true });
  // Asking again while the answer is on its way sends nothing more.
  await resolveLookupLabels({ api: fakeApi, sources, lookups, showIdFirst: true });
  await first;
  assert.equal(calls.length, 2);
  assert.equal(lookups.Item[1], 'Item 1');
  assert.equal(lookups.Item[250], 'Item 250');
  assert.equal(lookups.Item[2], 'Record unavailable');
});

test('UNBUILT_PART2_FEATURES has no feature marked built(...) in src/access/classes.rs and listPage has no HEAD probe', () => {
  const root = path.resolve(import.meta.dirname, '..', '..');
  const classesRs = fs.readFileSync(path.join(root, 'src/access/classes.rs'), 'utf8');
  const builtRoutes = new Set();
  const re = /built\(\s*"([A-Z]+)"\s*,\s*"([^"]+)"/g;
  for (const m of classesRs.matchAll(re)) {
    builtRoutes.add(`${m[1]} ${m[2]}`);
  }

  for (const feature of UNBUILT_PART2_FEATURES) {
    assert.equal(isPart2FeatureBuilt(feature), false, `Expected ${feature} to be unbuilt`);
    const routes = PART2_FEATURE_ROUTES[feature];
    assert.ok(Array.isArray(routes) && routes.length > 0, `Missing route mapping for ${feature}`);
    for (const [method, routePath] of routes) {
      assert.equal(
        builtRoutes.has(`${method} ${routePath}`),
        false,
        `Feature '${feature}' is still in UNBUILT_PART2_FEATURES, but ${method} ${routePath} is built(...) in src/access/classes.rs`,
      );
    }
  }

  const listPageSrc = fs.readFileSync(path.join(root, 'web/work/listPage.js'), 'utf8');
  assert.equal(/method:\s*['"]HEAD['"]/.test(listPageSrc), false, 'listPage.js must not probe export with HEAD');
});

const columnTable = {
  name: 'T',
  fields: [
    { name: 'id', type: 'int' },
    { name: 'code', type: 'string' },
    { name: 'secret', type: 'string', encrypted: true },
    { name: 'internal', type: 'string', hidden: true },
    { name: 'a', type: 'string' },
    { name: 'b', type: 'string' },
    { name: 'c', type: 'string' },
    { name: 'd', type: 'string' },
    { name: 'createdAt', type: 'datetime' },
  ],
};
const columnNames = (form) => listColumns(form, columnTable).map((f) => f.name);

test('a list form that names no fields shows every table field in table order', () => {
  const all = ['code', 'secret', 'a', 'b', 'c', 'd'];
  assert.deepEqual(columnNames({}), all);
  assert.deepEqual(columnNames({ listFields: [], groups: [] }), all);
  assert.deepEqual(columnNames({ groups: [{ id: 'g', fields: [] }] }), all);
  assert.deepEqual(listColumns({}, null), []);
});

test('named list fields and group fields keep their rule', () => {
  assert.deepEqual(columnNames({ listFields: ['b', 'secret', 'internal', 'nope'] }), ['b', 'secret']);
  assert.deepEqual(columnNames({ groups: [{ fields: ['d', 'c', 'b'] }, { fields: ['a', 'code', 'secret'] }] }), ['d', 'c', 'b', 'a', 'code']);
  assert.deepEqual(columnNames({ listFields: ['internal'] }), []);
});

test('report parameters become query keys, and empty values are left out', () => {
  const parameters = [
    { field: 'code' },
    { field: 'day', operator: 'from', required: true },
    { field: 'day', operator: 'to' },
    { field: 'note', operator: 'eq' },
  ];
  assert.deepEqual(parameters.map(reportParameterKey), ['param.code.eq', 'param.day.from', 'param.day.to', 'param.note.eq']);
  const built = buildReportQuery(parameters, { 'param.code.eq': 'A & B=1', 'param.day.to': '2026-01-31', 'param.note.eq': '' });
  assert.equal(built.query, 'param.code.eq=A+%26+B%3D1&param.day.to=2026-01-31');
  assert.deepEqual(built.missing, ['param.day.from']);
  assert.deepEqual(buildReportQuery(undefined, {}), { query: '', missing: [] });
});

test('datetime report parameters are sent in the stored UTC form', () => {
  assert.equal(isDatetimeParameter({ field: 'createdAt' }, null), true);
  assert.equal(isDatetimeParameter({ field: 'due' }, { type: 'datetime' }), true);
  assert.equal(isDatetimeParameter({ field: 'code' }, { type: 'string' }), false);
  const chosen = new Date('2026-12-28T09:30');
  assert.equal(reportDatetimeValue('2026-12-28T09:30', 'from'), chosen.toISOString());
  assert.equal(reportDatetimeValue('2026-12-28T09:30', 'to'), new Date(chosen.getTime() + 59_999).toISOString());
  assert.equal(reportDatetimeValue('', 'from'), '');
});
