/** Browser tab titles: one format, a route default, and no late writes from a page that was left. */

import test from 'node:test';
import assert from 'node:assert/strict';

import { setLocale } from '../../web/core/i18n.js';
import { matchRoute } from '../../web/core/router.js';
import { formatTitle, routeTitle, createTitleOwner } from '../../web/core/nav.js';
import { recordTitleText } from '../../web/work/format.js';

const meta = {
  apps: [{ name: 'sales', label: 'Sales' }],
  tables: [{ name: 'T', fields: [] }],
  forms: [{ name: 'F', label: 'Order', table: 'T' }],
  functions: [{ name: 'fn', label: 'Close month' }],
  reports: [{ name: 'rp', label: 'Order report' }],
};
const state = { meta };
const title = (url, s = state) => routeTitle(matchRoute(url), s);

test('a title is the record, the page, the brand and the instance', () => {
  const brand = 'Acme';
  assert.equal(formatTitle({ page: 'Order', record: 'SO-1', brand, instance: 'uat' }), 'SO-1 – Order | Acme (uat)');
  assert.equal(formatTitle({ page: 'Order', brand }), 'Order | Acme');
  assert.equal(formatTitle({ page: 'Order', record: '   ', brand }), 'Order | Acme');
  assert.equal(formatTitle({ page: '', brand, instance: 'uat' }), 'Acme (uat)');
});

test('every page gets a title from its route', () => {
  setLocale('en');
  assert.equal(title('/'), 'Applications');
  assert.equal(title('/no-such-page'), 'Applications');
  assert.equal(title('/app/sales'), 'Sales');
  assert.equal(title('/app/sales/form/F'), 'Order');
  assert.equal(title('/app/sales/form/F/new'), 'New Order');
  assert.equal(title('/app/sales/form/F/42'), 'Order');
  assert.equal(title('/app/sales/form/Missing/42'), 'No permission');
  assert.equal(title('/app/missing'), 'No permission');
  assert.equal(title('/action/fn'), 'Close month');
  assert.equal(title('/report/rp'), 'Order report');
  assert.equal(title('/account'), 'My account');
  assert.equal(title('/account/ai-tools'), 'AI tools');
  assert.equal(title('/settings/users'), 'Users');
  assert.equal(title('/designer'), 'Application Designer');
  assert.equal(title('/login'), '');
  assert.equal(title('/app/sales/form/F/42', {}), '', 'nothing is claimed before metadata is known');
});

test('route titles follow the language', () => {
  setLocale('th');
  const home = title('/');
  const created = title('/app/sales/form/F/new');
  setLocale('en');
  assert.notEqual(home, 'Applications');
  assert.notEqual(created, 'New Order');
});

test('the record part is only the readable value of the title field', () => {
  const table = {
    titleField: 'name',
    fields: [
      { name: 'id', type: 'int' },
      { name: 'name', type: 'string' },
      { name: 'secret', type: 'string', encrypted: true },
      { name: 'buyer', type: 'reference', reference: { table: 'B' } },
      { name: 'state', type: 'enum', enumName: 'S' },
    ],
  };
  const of = (titleField, record, extra = {}) => recordTitleText({ table: { ...table, titleField }, record, ...extra });
  assert.equal(of('name', { name: ' SO-1 ', id: 7 }), 'SO-1');
  assert.equal(of('name', { name: '<b>x</b>' }), '<b>x</b>', 'text only');
  assert.equal(of('name', { name: '' }), '');
  assert.equal(of('name', {}), '');
  assert.equal(of(undefined, { name: 'SO-1' }), '');
  assert.equal(of('id', { id: 7 }), '', 'never the record id');
  assert.equal(of('gone', { gone: 'x' }), '');
  assert.equal(of('secret', { secret: 'value' }), '');
  assert.equal(of('buyer', { buyer: 3 }), '');

  // The label of the referenced record is itself an id: its title field is a reference or the id.
  const named = { lookups: { B: { 3: '73' } } };
  const target = (titleField) => [{ name: 'B', titleField, fields: [
    { name: 'id', type: 'int' }, { name: 'name', type: 'string' },
    { name: 'last', type: 'reference', reference: { table: 'T' } },
  ] }];
  assert.equal(of('buyer', { buyer: 3 }, { ...named, tables: target('last') }), '');
  assert.equal(of('buyer', { buyer: 3 }, { ...named, tables: target('id') }), '');
  assert.equal(of('buyer', { buyer: 3 }, { ...named, tables: target('name') }), '73');
  assert.equal(of('buyer', { buyer: 3 }, { ...named, tables: target(undefined) }), '73');
  assert.equal(of('buyer', { buyer: 3 }, { lookups: { B: { 3: '3' } } }), '', 'still the id');
  assert.equal(of('buyer', { buyer: 3 }, { lookups: { B: { 3: 'Gone' } }, unavailableLabel: 'Gone' }), '');
  assert.equal(of('buyer', { buyer: 3 }, { lookups: { B: { 3: 'Ann' } } }), 'Ann');
  assert.equal(of('state', { state: 1 }, { enums: [{ name: 'S', values: [{ value: 1, label: 'Open' }] }] }), 'Open');
});

test('a page that was left cannot set the title', () => {
  setLocale('en');
  const doc = { title: '' };
  const owner = createTitleOwner({ state: { meta }, brand: () => ({ brand: 'Acme', instance: 'uat' }), doc });
  const first = owner.open(matchRoute('/app/sales/form/F/1'));
  assert.equal(doc.title, 'Order | Acme (uat)');
  first('Order', 'SO-1');
  assert.equal(doc.title, 'SO-1 – Order | Acme (uat)');
  const second = owner.open(matchRoute('/app/sales/form/F/2'));
  assert.equal(doc.title, 'Order | Acme (uat)', 'reset before anything loads');
  first('Order', 'SO-1');
  assert.equal(doc.title, 'Order | Acme (uat)');
  second('Order', 'SO-2');
  assert.equal(doc.title, 'SO-2 – Order | Acme (uat)');
});
