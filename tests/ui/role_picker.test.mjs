import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body, modalRoot } = installDom();
const { mountUsersSection } = await import('../../web/settings/users.js');

const json = (value) => ({
  ok: true,
  status: 200,
  headers: { get: () => 'application/json' },
  text: async () => JSON.stringify(value),
});

const ROLES = [
  { name: 'SALES_Clerk', label: 'Order clerk', app: 'sales' },
  { name: 'SALES_Boss', label: 'Approver', app: 'sales' },
  { name: 'STOCK_Keeper', label: 'Keeper', app: 'stock' },
  { name: 'sales:admin', app: 'sales', builtIn: true },
];

/** Opens the editor of one account and keeps what saving sends. */
async function editor({ roles = [], apps = 2 } = {}) {
  const sent = [];
  const user = { id: 3, email: 'u3@example.test', enabled: true, roles, appAccess: [], isMasterAdmin: false, isPrimaryOwner: false };
  const catalog = {
    roles: ROLES,
    apps: [{ name: 'sales', label: 'Sales' }, ...Array.from({ length: apps - 1 }, (_, i) => (
      i === 0 ? { name: 'stock', label: 'Stock' } : { name: `app${i}`, label: `Other ${i}` }))],
  };
  globalThis.fetch = async (url, options) => {
    if (options.method === 'GET') {
      return json(url === '/api/system/security/users' ? { data: [user] } : catalog);
    }
    sent.push(JSON.parse(options.body));
    return json({ ok: true });
  };
  for (const node of [...modalRoot.childNodes]) node.remove();
  const host = document.createElement('div');
  body.appendChild(host);
  mountUsersSection(host, { state: { user: { id: 1, isMasterAdmin: true, isPrimaryOwner: true }, meta: {} }, notify() {} });
  await settle();
  await settle();
  host.findAll((n) => n.tagName === 'BUTTON' && n.textContent === 'Edit')[0].click();
  host.remove();
  const get = (id) => modalRoot.byTestId(id);
  const input = get('user-role-search');
  const under = (prefix) => modalRoot
    .findAll((n) => (n.getAttribute('data-testid') ?? '').startsWith(prefix))
    .map((n) => n.getAttribute('data-testid').slice(prefix.length));
  const options = () => under('user-role-option-');
  const chips = () => under('user-role-chip-');
  const type = (text) => { input.value = text; input.dispatch('input'); };
  const key = (name) => input.dispatch('keydown', { key: name });
  const save = async () => {
    get('user-form-save').click();
    await settle();
    await settle();
    return sent.at(-1);
  };
  return { get, input, options, chips, type, key, save };
}

test('the chosen roles are chips and saving them unchanged sends no other roles', async () => {
  const view = await editor({ roles: ['SALES_Boss', 'sales:admin'] });
  assert.deepEqual(view.chips(), ['SALES_Boss']);
  assert.equal(view.input.getAttribute('role'), 'combobox');
  assert.equal(view.input.getAttribute('aria-expanded'), 'false');
  assert.equal((await view.save()).roles, undefined);
});

test('the list filters on label and technical name and leaves App Admin to the table', async () => {
  const view = await editor();
  view.input.click();
  assert.equal(view.input.getAttribute('aria-expanded'), 'true');
  assert.deepEqual(view.options(), ['SALES_Clerk', 'SALES_Boss', 'STOCK_Keeper']);
  view.type('clerk');
  assert.deepEqual(view.options(), ['SALES_Clerk']);
  view.type('stock_');
  assert.deepEqual(view.options(), ['STOCK_Keeper']);
  view.type('nothing');
  assert.deepEqual(view.options(), []);
});

test('the keyboard adds and removes roles, and Escape closes only the list', async () => {
  const view = await editor({ roles: ['SALES_Boss'] });
  view.key('ArrowDown');
  view.key('ArrowDown');
  const active = view.input.getAttribute('aria-activedescendant');
  assert.equal(active, view.get('user-role-option-SALES_Boss').id);
  assert.equal(view.get('user-role-option-SALES_Boss').getAttribute('aria-selected'), 'true');
  view.key('ArrowUp');
  view.key('Enter');
  assert.deepEqual(view.chips(), ['SALES_Clerk', 'SALES_Boss']);
  view.get('user-role-remove-SALES_Boss').click();
  assert.deepEqual(view.chips(), ['SALES_Clerk']);
  assert.equal(view.get('user-role-option-SALES_Boss').getAttribute('aria-selected'), 'false');
  const first = view.key('Escape');
  assert.ok(first.stopped && first.defaultPrevented);
  assert.equal(view.input.getAttribute('aria-expanded'), 'false');
  assert.equal(view.key('Escape').stopped, false);
  assert.deepEqual((await view.save()).roles, ['SALES_Clerk']);
});

test('Escape on a chip closes the open list first', async () => {
  const view = await editor({ roles: ['SALES_Boss'] });
  view.input.click();
  const first = view.get('user-roles-picker').dispatch('keydown', { key: 'Escape' });
  assert.ok(first.stopped && first.defaultPrevented);
  assert.equal(view.input.getAttribute('aria-expanded'), 'false');
  assert.equal(view.get('user-roles-picker').dispatch('keydown', { key: 'Escape' }).stopped, false);
});

test('a role that no longer exists stays as a chip with the warning until removed', async () => {
  const view = await editor({ roles: ['OLD_Role', 'SALES_Clerk'] });
  const stale = view.get('user-stale-role-row-OLD_Role');
  assert.match(stale.textContent, /OLD_Role.*role no longer exists/);
  view.input.click();
  assert.ok(!view.options().includes('OLD_Role'));
  view.get('user-role-remove-OLD_Role').click();
  assert.equal(view.get('user-stale-role-row-OLD_Role'), null);
  assert.deepEqual((await view.save()).roles, ['SALES_Clerk']);
});

test('from 8 applications up a search field only hides rows', async () => {
  assert.equal((await editor({ apps: 7 })).get('user-grants-search'), null);
  const view = await editor({ apps: 8 });
  const change = view.get('user-grant-customize-stock');
  change.checked = true;
  change.dispatch('change');
  const search = view.get('user-grants-search');
  search.value = 'sal';
  search.dispatch('input');
  assert.equal(view.get('user-grant-row-sales').hidden, false);
  assert.equal(view.get('user-grant-row-stock').hidden, true);
  assert.deepEqual((await view.save()).appAccess, [{ appName: 'stock', canOpen: false, canCustomize: true }]);
});
