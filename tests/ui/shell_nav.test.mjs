import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';

const stored = new Map();
globalThis.localStorage = {
  getItem: (k) => stored.get(k) ?? null,
  setItem: (k, v) => stored.set(k, v),
};
installDom();
const {
  renderSidebar, searchMenuPages, appMark, menuGroupState, panelPreference,
  visibleSettingsSections, canAccessSettingsSection,
} = await import('../../web/core/nav.js');

const form = (name, extra = {}) => ({ id: name, label: name, target: { type: 'form', name }, ...extra });
const many = (prefix, n) => Array.from({ length: n }, (_, i) => form(`${prefix}${i + 1}`));

const SHOP = {
  name: 'shop',
  label: 'Shop',
  icon: 'chart',
  menus: [{
    name: 'main',
    label: 'Orders',
    items: [
      form('Order'),
      form('Secret order', { visible: false }),
      { id: 'closed', label: 'Hidden group', hidden: true, items: [form('Order in hidden group')] },
      { id: 'setup', label: 'Setup', items: [form('Price list'), form('Old order', { hidden: true })] },
      { id: 'bad', label: 'No target order' },
    ],
  }],
};

const size = (name, pages) => ({
  name,
  label: name,
  menus: [{
    name: 'm',
    label: 'Main',
    items: [
      { id: 'a', label: 'Group A', items: many(`${name}A`, 6) },
      { id: 'b', label: 'Group B', items: many(`${name}B`, pages - 6) },
    ],
  }],
});

const prefs = (ids) => ids.map((itemId) => ({ menuName: 'main', itemId }));

function draw({ apps = [SHOP], app = 'shop', path = `/app/${app}`, area = 'work', user = { id: 1 }, navPrefs, view, meta = {} } = {}) {
  return renderSidebar({
    state: { user, meta: { apps, ...meta }, navPrefs, navPrefsAvailable: Boolean(navPrefs) },
    route: { area, name: area === 'settings' ? 'settings' : 'x', params: area === 'work' && app ? { app } : { section: 'users' }, path },
    view,
  });
}

const links = (node) => node.findAll((n) => n.tagName === 'A').map((n) => n.textContent);
const inPanel = (nav) => nav.byTestId('nav-panel');
const toggleOf = (nav, label) => nav.findAll((n) => n.tagName === 'BUTTON' && n.textContent === label)[0];
const isOpen = (nav, label) => toggleOf(nav, label).getAttribute('aria-expanded') === 'true';

test('page search matches page and group names and never shows a hidden item', () => {
  assert.deepEqual(searchMenuPages(SHOP, 'ORDER').map((p) => p.label), ['Order', 'Price list']);
  assert.deepEqual(searchMenuPages(SHOP, 'setup').map((p) => p.label), ['Price list']);
  assert.equal(searchMenuPages(SHOP, 'price')[0].group, 'Orders / Setup');
  assert.deepEqual(searchMenuPages(SHOP, 'secret'), []);
  assert.deepEqual(searchMenuPages(SHOP, '  '), []);
});

test('favourites and recent list only visible pages, and recent leaves out the current one', () => {
  const navPrefs = {
    favorites: prefs(['Order', 'Secret order']),
    recent: prefs(['Order', 'Price list', 'Order in hidden group', 'Old order']),
  };
  const nav = draw({ navPrefs, path: '/app/shop/form/Order' });
  const favourites = nav.byTestId('nav-favorites');
  const recent = nav.byTestId('nav-recent');
  assert.deepEqual(links(favourites), ['Order']);
  assert.deepEqual(links(recent), ['Price list']);
  const current = nav.findAll((n) => n.getAttribute('aria-current') === 'page');
  assert.equal(current.length, 1, 'only the menu entry is the current page');
  assert.ok(nav.byTestId('app-nav-section').contains(current[0]));
});

test('the rail has one named button per application from the metadata', () => {
  const nav = draw({ apps: [SHOP, { name: 'hr', label: 'People', menus: [] }] });
  const rail = nav.byTestId('nav-rail');
  assert.ok(rail.byTestId('rail-app-shop') && rail.byTestId('rail-app-hr'));
  assert.equal(rail.byTestId('rail-app-shop').getAttribute('aria-pressed'), 'true');
  assert.equal(rail.byTestId('rail-app-hr').getAttribute('title'), 'People');
  assert.equal(rail.byTestId('rail-designer'), null);
  assert.equal(rail.byTestId('rail-settings'), null);
});

test('an app mark is its icon, or two letters without one', () => {
  assert.equal(appMark(SHOP).tagName, 'SVG');
  assert.equal(appMark({ label: 'People', icon: 'app' }).textContent, 'Pe');
  assert.equal(appMark({ name: 'hr' }).textContent, 'hr');
  assert.equal(appMark({ label: 'Cargo', icon: 'truck' }).textContent, 'Ca');
  assert.equal(appMark({ label: 'บัญชี' }).textContent, 'บัญ');
});

test('an app with 12 pages starts open, a larger one only around the current page', () => {
  const small = draw({ apps: [size('s12', 12)], app: 's12', user: { id: 20 } });
  assert.ok(isOpen(small, 'Group A') && isOpen(small, 'Group B') && isOpen(small, 'Main'));
  const big = draw({ apps: [size('s13', 13)], app: 's13', user: { id: 21 }, path: '/app/s13/form/s13B1' });
  assert.ok(isOpen(big, 'Main') && isOpen(big, 'Group B'));
  assert.equal(isOpen(big, 'Group A'), false);
});

test('what a person opened or closed in a large app is remembered', () => {
  const apps = [size('s14', 14)];
  const first = draw({ apps, app: 's14', user: { id: 22 }, path: '/app/s14/form/s14B1' });
  toggleOf(first, 'Group A').click();
  const next = draw({ apps, app: 's14', user: { id: 22 }, path: '/app/s14' });
  assert.ok(isOpen(next, 'Group A'), 'opened by the person');
  assert.equal(isOpen(next, 'Group B'), false, 'was open only for its page');
});

test('closed groups saved by an earlier version stay closed', () => {
  stored.set('formalys.nav.closed.23.s10', JSON.stringify(['m/a']));
  const nav = draw({ apps: [size('s10', 10)], app: 's10', user: { id: 23 } });
  assert.equal(isOpen(nav, 'Group A'), false);
  assert.equal(isOpen(nav, 'Group B'), true);
});

test('expand all and collapse all act on every group of the menu', () => {
  const nav = draw({ apps: [size('s15', 15)], app: 's15', user: { id: 24 } });
  nav.byTestId('nav-expand-all').click();
  assert.ok(isOpen(nav, 'Main') && isOpen(nav, 'Group A') && isOpen(nav, 'Group B'));
  nav.byTestId('nav-collapse-all').click();
  assert.ok(!isOpen(nav, 'Main') && !isOpen(nav, 'Group A') && !isOpen(nav, 'Group B'));
});

test('blocked or broken storage keeps the menu and the panel working', () => {
  const blocked = {
    getItem() { throw new Error('SecurityError'); },
    setItem() { throw new Error('QuotaExceededError'); },
  };
  const panel = panelPreference(30, blocked);
  assert.equal(panel.get(), null);
  panel.set(false);
  assert.equal(panelPreference(30, blocked).get(), false);
  assert.equal(panelPreference(31, { getItem: () => '{broken' }).get(), null);
  const groups = menuGroupState(32, 'x', blocked);
  assert.equal(groups.isOpen('g', false), false);
  groups.setClosed('g', false);
  assert.equal(groups.isOpen('g', false), true);
});

test('the settings sections follow the access rules, and the panel lists them', () => {
  const owner = { id: 1, isMasterAdmin: true };
  const maintainer = { id: 2, capabilities: { maintenance: true } };
  assert.ok(visibleSettingsSections(owner, {}).some((s) => s.id === 'sign-in'));
  assert.deepEqual(visibleSettingsSections(maintainer, {}).map((s) => s.id), ['instance', 'updates']);
  assert.deepEqual(visibleSettingsSections({ id: 3 }, {}), []);
  const nav = draw({ area: 'settings', path: '/settings/users', user: owner });
  assert.equal(
    inPanel(nav).findAll((n) => n.tagName === 'A').length,
    visibleSettingsSections(owner, {}).length,
  );
});

test('browsing another application shows its menu without leaving the page', () => {
  const hr = { name: 'hr', label: 'People', menus: [{ name: 'h', label: 'Staff', items: [form('Person')] }] };
  const nav = draw({ apps: [SHOP, hr], view: { app: 'hr', query: '' } });
  assert.deepEqual(links(nav.byTestId('app-nav-section')), ['Person']);
});

test('Master Admin sections are refused to security and maintenance rights', () => {
  const admin = { id: 4, capabilities: { securityAdmin: true, maintenance: true } };
  const ids = visibleSettingsSections(admin, {}).map((s) => s.id);
  assert.ok(ids.includes('users') && ids.includes('updates'));
  const nav = draw({ area: 'settings', path: '/settings/users', user: admin });
  for (const id of ['backups', 'view-tokens', 'function-tokens', 'sign-in', 'mail', 'data', 'ai', 'ai-data']) {
    assert.equal(canAccessSettingsSection(admin, {}, id), false, id);
    assert.equal(nav.byTestId(`settings-nav-${id}`), null, id);
  }
});

test('the settings links go to the first section the person may open', async () => {
  const { buildBreadcrumbs } = await import('../../web/core/nav.js');
  const user = { id: 3, capabilities: { maintenance: true } };
  const first = visibleSettingsSections(user, {})[0].href;
  assert.notEqual(first, '/settings/users');
  const nav = draw({ user });
  assert.equal(nav.byTestId('rail-settings').getAttribute('href'), first);
  const crumbs = buildBreadcrumbs(
    { area: 'settings', name: 'settings', params: { section: 'updates' } },
    { user, meta: { apps: [] } },
  );
  assert.equal(crumbs[1].href, first);
});

test('in the Designer only the Designer is the current place, and an open menu is marked quietly', () => {
  const designer = (view) => renderSidebar({
    state: { user: { id: 1, isMasterAdmin: true }, meta: { apps: [SHOP, size('hr', 3)] } },
    route: { area: 'designer', name: 'designer-artifact', params: { app: 'shop' }, path: '/designer/app/shop/model/core/table/T' },
    view,
  });
  const looks = (nav, name) => nav.byTestId(`rail-app-${name}`).className.split(' ');
  const active = (nav) => nav.byTestId('nav-rail').findAll((n) => n.className.split(' ').includes('is-active'));

  let nav = designer({ app: null, query: '' });
  assert.deepEqual(active(nav).map((n) => n.getAttribute('data-testid')), ['rail-designer']);
  assert.equal(nav.byTestId('rail-designer').getAttribute('aria-current'), 'page');
  assert.equal(nav.byTestId('rail-app-shop').getAttribute('aria-pressed'), 'false');
  assert.ok(!looks(nav, 'shop').includes('is-open'));

  nav = designer({ app: 'shop', query: '' });
  assert.deepEqual(active(nav).map((n) => n.getAttribute('data-testid')), ['rail-designer']);
  assert.ok(looks(nav, 'shop').includes('is-open') && !looks(nav, 'hr').includes('is-open'));
  assert.equal(nav.byTestId('rail-app-shop').getAttribute('aria-pressed'), 'true');
  assert.equal(nav.byTestId('rail-app-shop').getAttribute('aria-current'), null);

  // A work page keeps the look it had.
  const work = draw();
  assert.deepEqual(looks(work, 'shop'), ['rail-btn', 'rail-app', 'is-active']);
});
