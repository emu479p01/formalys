import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';

installDom();
const { renderListLayout } = await import('../../web/work/formRenderer.js');
const { mainScroller } = await import('../../web/core/dom.js');
const { el } = await import('../../web/core/dom.js');

const table = {
  name: 'SALES_Order',
  fields: [
    { name: 'code', type: 'string', label: 'Code' },
    // A plain text field that happens to be called "status".
    { name: 'status', type: 'string', label: 'Status' },
    { name: 'stage', type: 'enum', enumName: 'E', label: 'Stage' },
  ],
};
const enums = [{ name: 'E', values: [{ name: 'open', value: 1, label: 'Open order' }] }];
const rows = [{ id: 1, code: 'A', status: 'Draft', stage: 1 }, { id: 2, code: 'B', status: 'Draft', stage: null }];

test('a choice field is a status label, by its type and not by its name', () => {
  const host = renderListLayout({ form: { name: 'F' }, table, enums, rows });
  const pills = host.findAll((n) => n.className === 'status-pill');
  assert.deepEqual(pills.map((p) => p.textContent), ['Open order']);
});

test('the scroller of a page is its own list area while that area scrolls', () => {
  const main = el('main', { id: 'main-content' });
  document.body.appendChild(main);
  let overflow = 'auto';
  globalThis.getComputedStyle = () => ({ overflowY: overflow });
  const byId = document.getElementById;
  document.getElementById = (id) => (id === 'main-content' ? main : byId(id));
  assert.equal(mainScroller(), main);
  const inner = el('div', { 'data-page-scroll': 'true' });
  main.querySelector = (sel) => (sel === '[data-page-scroll]' ? inner : null);
  assert.equal(mainScroller(), inner);
  // On a phone the list area does not scroll: the page does.
  overflow = 'visible';
  assert.equal(mainScroller(), main);
});
