import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';

const stored = new Map();
globalThis.localStorage = {
  getItem: (k) => stored.get(k) ?? null,
  setItem: (k, v) => stored.set(k, v),
};
installDom();
const { renderSidebar, menuGroupState } = await import('../../web/core/nav.js');

const form = (name, extra = {}) => ({ id: name, label: name, target: { type: 'form', name }, ...extra });
const APP = {
  name: 'sales',
  label: 'Sales',
  menus: [
    {
      name: 'SALES_Main',
      label: 'Orders',
      items: [
        form('SALES_Order'),
        { id: 'setup', label: 'Setup', items: [form('SALES_Seq')] },
        { id: 'secret', label: 'Secret', items: [form('SALES_Hidden', { visible: false })] },
      ],
    },
    { name: 'SALES_Empty', label: 'Nothing here', items: [form('SALES_Gone', { hidden: true })] },
  ],
};

function sidebar(path, userId = 1) {
  const nav = renderSidebar({
    state: { user: { id: userId }, meta: { apps: [APP] } },
    route: { area: 'work', params: { app: 'sales' }, path },
  });
  const toggles = nav.findAll((n) => n.getAttribute('aria-controls') !== null);
  const toggle = (label) => toggles.find((n) => n.textContent === label);
  const listOf = (label) => nav.findAll((n) => n.id === toggle(label).getAttribute('aria-controls'))[0];
  const isOpen = (label) => {
    const open = toggle(label).getAttribute('aria-expanded') === 'true';
    assert.equal(listOf(label).hidden, !open, `${label}: list and header agree`);
    return open;
  };
  return { nav, toggles, toggle, isOpen };
}

const HOME = '/app/sales';
const SEQ = '/app/sales/form/SALES_Seq';

test('groups start open, are real buttons, and empty groups do not show', () => {
  const { toggles, isOpen } = sidebar(HOME);
  assert.deepEqual(toggles.map((n) => n.textContent), ['Orders', 'Setup']);
  assert.ok(toggles.every((n) => n.tagName === 'BUTTON' && n.getAttribute('type') === 'button'));
  assert.ok(isOpen('Orders') && isOpen('Setup'));
});

test('each group closes on its own and stays closed for that account only', () => {
  const first = sidebar(HOME);
  first.toggle('Setup').click();
  assert.equal(first.isOpen('Setup'), false);
  assert.equal(first.isOpen('Orders'), true);
  const redraw = sidebar(HOME);
  assert.equal(redraw.isOpen('Setup'), false);
  assert.equal(sidebar(HOME, 2).isOpen('Setup'), true);
  assert.deepEqual(JSON.parse(stored.get('formalys.nav.closed.1.sales')), ['SALES_Main/setup']);
});

test('going to a page opens the groups around it, a redraw leaves them as set', () => {
  const home = sidebar(HOME);
  if (home.isOpen('Orders')) home.toggle('Orders').click();
  const arrived = sidebar(SEQ);
  assert.ok(arrived.isOpen('Orders') && arrived.isOpen('Setup'));
  arrived.toggle('Orders').click();
  assert.equal(sidebar(SEQ).isOpen('Orders'), false);
});

test('blocked or broken storage does not break the menu', () => {
  const blocked = {
    getItem() { throw new Error('SecurityError'); },
    setItem() { throw new Error('QuotaExceededError'); },
  };
  const state = menuGroupState(9, 'sales', blocked);
  state.setClosed('a', true);
  assert.equal(state.isClosed('a'), true);
  assert.equal(menuGroupState(9, 'sales', blocked).isClosed('a'), true);
  assert.equal(menuGroupState(10, 'sales', { getItem: () => '{not json' }).isClosed('a'), false);
  assert.equal(menuGroupState(11, 'sales', null).isClosed('a'), false);
});
