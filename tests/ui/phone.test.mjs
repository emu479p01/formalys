import test from 'node:test';
import assert from 'node:assert/strict';
import { phoneRowFields, readSavedQuery, withCondition } from '../../web/work/logic.js';

const f = (name, type, extra = {}) => ({ name, type, ...extra });
const names = (p) => ({
  key: p.key?.name ?? null,
  amount: p.amount?.name ?? null,
  status: p.status?.name ?? null,
  sub: p.sub.map((x) => x.name),
});

test('a phone row places chosen columns by the title field and their types', () => {
  const cols = [f('code', 'string'), f('customer', 'reference'), f('orderDate', 'date'), f('status', 'enum'), f('total', 'real'), f('note', 'string')];
  assert.deepEqual(names(phoneRowFields(cols, { titleField: 'code' })), {
    key: 'code', amount: 'total', status: 'status', sub: ['customer', 'orderDate'],
  });
});

test('without a title field, a number or a choice the first column leads', () => {
  assert.deepEqual(names(phoneRowFields([f('a', 'string'), f('b', 'date')], { titleField: 'gone' })), {
    key: 'a', amount: null, status: null, sub: ['b'],
  });
  assert.deepEqual(names(phoneRowFields([f('only', 'int')], {})), { key: 'only', amount: null, status: null, sub: [] });
  assert.deepEqual(names(phoneRowFields([], {})), { key: null, amount: null, status: null, sub: [] });
});

test('an id or a reference is never the amount', () => {
  const cols = [f('name', 'string'), f('id', 'int'), f('parentId', 'int'), f('owner_id', 'int'), f('ref', 'int', { reference: { table: 'T' } }), f('qty', 'int'), f('paid', 'int')];
  assert.equal(phoneRowFields(cols, { titleField: 'name' }).amount.name, 'qty');
});

test('the same field and operator replaces the earlier condition', () => {
  const east = { field: 'name', operator: 'contains', value: 'east' };
  const other = { field: 'name', operator: 'eq', value: 'x' };
  const west = { ...east, value: 'west' };
  assert.deepEqual(withCondition([east, other], west), [west, other]);
  assert.deepEqual(withCondition([other], east), [other, east]);
});

test('a saved sort on a field that cannot be sorted falls back to the default', () => {
  const fields = [f('name', 'string'), f('secret', 'string', { encrypted: true })];
  const sortOf = (sort) => {
    const { sortKey, sortDir } = readSavedQuery({ sort }, fields);
    return `${sortKey}:${sortDir}`;
  };
  assert.equal(sortOf('name:asc'), 'name:asc');
  assert.equal(sortOf('id:asc'), 'id:asc');
  assert.equal(sortOf('gone:asc'), 'id:desc');
  assert.equal(sortOf('secret:asc'), 'id:desc');
});
