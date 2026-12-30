import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const stored = new Map();
globalThis.localStorage = {
  getItem: (k) => stored.get(k) ?? null,
  setItem: (k, v) => stored.set(k, v),
};
globalThis.requestAnimationFrame = () => {};
installDom();
const { renderDesignerTree } = await import('../../web/designer/designer.js');

const app = (name) => ({ name, label: name.toUpperCase(), models: [{ name: 'core', label: 'Core', layer: 'DEV' }] });
const fn = (appName, name) => ({ kind: 'function', name, artifact: { app: appName, model: 'core', label: name } });
const STORE = {
  apps: [app('crm'), app('stock'), app('locked')],
  artifacts: [fn('crm', 'CRM_Task'), fn('stock', 'STOCK_Task'), fn('locked', 'LOCKED_Task')],
  canChangeExecutables: () => true,
};

function tree({ appName, searchQuery = '', stay = false } = {}) {
  const visited = [];
  const node = renderDesignerTree({
    store: STORE,
    state: { user: { id: 1 }, meta: { customizeApps: ['crm', 'stock'] } },
    route: { area: 'designer', params: appName ? { app: appName } : {}, path: `/designer${appName ?? ''}` },
    searchQuery,
    onSearch: () => {},
    router: { navigate: async (url) => { visited.push(url); return !stay; } },
  });
  const apps = () => node
    .findAll((n) => /^tree-app-[a-z]+$/.test(n.getAttribute('data-testid') ?? ''))
    .map((n) => n.getAttribute('data-testid').slice('tree-app-'.length));
  const items = () => node
    .findAll((n) => (n.getAttribute('data-testid') ?? '').startsWith('tree-artifact-'))
    .map((n) => n.getAttribute('data-testid').slice('tree-artifact-function-'.length));
  const switcher = node.byTestId('designer-app-switcher');
  return { node, apps, items, switcher, visited, options: () => switcher.children.map((o) => o.value) };
}

test('an address that names an application shows only that application', () => {
  const view = tree({ appName: 'stock' });
  assert.deepEqual(view.apps(), ['stock']);
  assert.deepEqual(view.items(), ['STOCK_Task']);
  assert.equal(view.switcher.value, 'stock');
});

test('the search stays inside that application', () => {
  const view = tree({ appName: 'stock', searchQuery: 'task' });
  assert.deepEqual(view.items(), ['STOCK_Task']);
  assert.deepEqual(tree({ appName: 'stock', searchQuery: 'CRM_Task' }).items(), []);
});

test('the start page keeps every application and the switcher says so', () => {
  const view = tree();
  assert.deepEqual(view.apps(), ['crm', 'stock', 'locked']);
  assert.equal(view.switcher.value, '');
});

test('the switcher offers all applications and those the person may change', () => {
  assert.deepEqual(tree({ appName: 'crm' }).options(), ['', 'crm', 'stock']);
  assert.deepEqual(tree({ appName: 'locked' }).options(), ['', 'crm', 'stock', 'locked']);
});

test('choosing an application goes to its address, and All applications to the start page', async () => {
  const view = tree({ appName: 'crm' });
  for (const value of ['stock', '']) {
    view.switcher.value = value;
    view.switcher.dispatch('change');
    await settle();
  }
  assert.deepEqual(view.visited, ['/designer/app/stock', '/designer']);
});

test('the switcher shows the old application again when the person stays', async () => {
  const view = tree({ appName: 'crm', stay: true });
  view.switcher.value = 'stock';
  view.switcher.dispatch('change');
  await settle();
  assert.equal(view.switcher.value, 'crm');
});

test('an address that names a removed application says so instead of blaming the search', () => {
  const said = (node) => node.findAll((n) => /\btree-empty\b/.test(n.className ?? '')).map((n) => n.textContent);
  const gone = tree({ appName: 'gone' });
  assert.deepEqual(gone.apps(), []);
  assert.deepEqual(said(gone.node), ['This item could not be found in the current workspace.']);
  assert.deepEqual(said(tree({ appName: 'crm', searchQuery: 'zzz' }).node), ['Nothing matches your search.']);
});
