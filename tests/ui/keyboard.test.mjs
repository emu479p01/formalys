import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom, settle } from './dom_shim.mjs';

const { body } = installDom();
const { renderFieldControl, applyLookupLabels } = await import('../../web/work/formRenderer.js');
const { promptFreshSignIn } = await import('../../web/settings/reauth.js');

const HITS = [{ id: 1, display: 'Acme' }, { id: 2, display: 'Bolt' }, { id: 3, display: 'Crane' }];

function picker({ search = async () => HITS } = {}) {
  const changes = [];
  const wrap = renderFieldControl({
    field: { name: 'customerRef', type: 'reference', reference: { table: 'Customer' } },
    value: null,
    inputId: 'field-customerRef',
    onChange: (id) => changes.push(id),
    onSearchLookup: search,
  });
  body.appendChild(wrap);
  const input = wrap.byTestId('field-input-customerRef');
  const list = wrap.byTestId('lookup-results-customerRef');
  const press = (key, extra) => input.dispatch('keydown', { key, ...extra });
  return { input, list, press, changes };
}

test('the picker is a combobox that names its list and its active row', async () => {
  const { input, list, press } = picker();
  assert.equal(input.getAttribute('role'), 'combobox');
  assert.equal(input.getAttribute('aria-controls'), list.id);
  input.focus();
  await settle();
  assert.equal(input.getAttribute('aria-expanded'), 'true');
  assert.equal(input.getAttribute('aria-activedescendant'), null);

  const down = press('ArrowDown');
  assert.ok(down.defaultPrevented && down.stopped, 'the line grid does not move rows as well');
  assert.equal(input.getAttribute('aria-activedescendant'), list.children[0].id);
  press('ArrowDown');
  assert.equal(input.getAttribute('aria-activedescendant'), list.children[1].id);
  assert.equal(list.children[1].getAttribute('aria-selected'), 'true');
  assert.equal(list.children[0].getAttribute('aria-selected'), 'false');
  press('ArrowUp');
  press('ArrowUp');
  assert.equal(input.getAttribute('aria-activedescendant'), list.children[2].id, 'the list wraps');
});

test('Enter picks the active row and never submits while the list is open', async () => {
  const { input, list, press, changes } = picker();
  input.focus();
  await settle();
  press('ArrowDown');
  press('ArrowDown');
  const enter = press('Enter');
  assert.ok(enter.defaultPrevented && enter.stopped);
  assert.deepEqual(changes, [2]);
  assert.equal(input.value, 'Bolt');
  assert.equal(list.hidden, true);
  assert.equal(input.getAttribute('aria-activedescendant'), null);
  assert.equal(press('Enter').defaultPrevented, false, 'a closed list leaves Enter to the form');

  press('ArrowDown');
  await settle();
  assert.ok(press('Enter').defaultPrevented);
  assert.equal(list.hidden, true);
});

test('Escape closes the list only, Tab closes it and moves on', async () => {
  const { input, list, press, changes } = picker();
  input.focus();
  await settle();
  const escape = press('Escape');
  assert.ok(escape.defaultPrevented && escape.stopped, 'a dialog around the field stays open');
  assert.equal(list.hidden, true);
  assert.equal(press('Escape').stopped, false);

  press('ArrowDown');
  await settle();
  assert.equal(input.getAttribute('aria-activedescendant'), list.children[0].id);
  assert.equal(press('Tab').defaultPrevented, false);
  assert.equal(input.getAttribute('aria-expanded'), 'false');
  assert.deepEqual(changes, []);
});

test('an answer that arrives after Escape does not open the list again', async () => {
  let answer;
  const { input, list, press } = picker({ search: () => new Promise((resolve) => { answer = resolve; }) });
  input.focus();
  answer(HITS);
  await settle();
  input.dispatch('input');
  press('Escape');
  answer(HITS);
  await settle();
  assert.equal(list.hidden, true);
});

test('leaving and coming straight back keeps the search that is on its way', async () => {
  let answer;
  const { input, list } = picker({ search: () => new Promise((resolve) => { answer = resolve; }) });
  input.focus();
  input.dispatch('blur');
  input.focus();
  await new Promise((resolve) => setTimeout(resolve, 200));
  answer(HITS);
  await settle();
  assert.equal(list.hidden, false);
});

test('Enter in the password dialog signs in once', async () => {
  const sent = [];
  let release;
  globalThis.fetch = (url, options) => new Promise((resolve) => {
    sent.push([url, JSON.parse(options.body)]);
    release = () => resolve({ ok: true, status: 204 });
  });
  const done = promptFreshSignIn('owner@example.test');
  const input = document.getElementById('reauth-password');
  assert.equal(document.activeElement, input);
  input.value = 'secret';
  input.dispatch('keydown', { key: 'Enter' });
  input.dispatch('keydown', { key: 'Enter' });
  input.dispatch('keydown', { key: 'Enter', repeat: true });
  assert.equal(sent.length, 1);
  assert.deepEqual(sent[0], ['/api/login', { email: 'owner@example.test', password: 'secret' }]);
  release();
  assert.equal(await done, true);
});

test('after the text changes only the answer to it can be chosen', async () => {
  const answers = [];
  const search = () => new Promise((resolve) => { answers.push(resolve); });
  const { input, list, press, changes } = picker({ search });
  input.focus();
  answers[0](HITS);
  await settle();
  press('ArrowDown');
  const old = list.children[0];
  input.value = 'cr';
  input.dispatch('input');
  assert.ok(!list.contains(old), 'the rows of the earlier search are gone');
  assert.equal(input.getAttribute('aria-activedescendant'), null);
  const enter = press('Enter');
  assert.ok(enter.defaultPrevented && enter.stopped, 'the form is not submitted');
  press('ArrowDown');
  press('Enter');
  assert.deepEqual(changes, []);
  answers[1]([HITS[2]]);
  await settle();
  press('ArrowDown');
  press('Enter');
  assert.deepEqual(changes, [3]);
});

test('Enter does not submit while the first search is still running', async () => {
  const { input, press, changes } = picker({ search: () => new Promise(() => {}) });
  input.focus();
  assert.ok(press('Enter').defaultPrevented);
  press('Tab');
  assert.equal(press('Enter').defaultPrevented, false, 'a search that was given up no longer holds Enter');
  assert.deepEqual(changes, []);
});

test('the Clear button follows the chosen value, and a grid cell keeps it inside the control', async () => {
  const changes = [];
  const wrap = renderFieldControl({
    field: { name: 'itemRef', type: 'reference', reference: { table: 'Item' } },
    value: null,
    inputId: 'field-itemRef',
    compact: true,
    onChange: (id) => changes.push(id),
    onSearchLookup: async () => HITS,
  });
  body.appendChild(wrap);
  const input = wrap.byTestId('field-input-itemRef');
  const clear = () => wrap.byTestId('lookup-clear-itemRef');
  assert.equal(clear(), null);
  input.focus();
  await settle();
  input.dispatch('keydown', { key: 'ArrowDown' });
  input.dispatch('keydown', { key: 'Enter' });
  assert.equal(clear().getAttribute('aria-label'), 'Clear');
  assert.equal(clear().parentNode.parentNode.className, 'lookup-input-wrap');
  clear().dispatch('click');
  assert.deepEqual(changes, [1, null]);
  assert.equal(input.value, '');
  assert.equal(clear(), null);
});

test('a label that arrives later replaces the shown id, but never typed text', () => {
  const make = (name) => {
    const wrap = renderFieldControl({
      field: { name, type: 'reference', reference: { table: 'Item' } },
      value: 7,
      inputId: `field-${name}`,
    });
    body.appendChild(wrap);
    return wrap.byTestId(`field-input-${name}`);
  };
  const shown = make('a');
  const typed = make('b');
  assert.equal(shown.value, '7');
  typed.value = 'bo';
  applyLookupLabels(body, { Item: { 7: 'Seven' } });
  assert.equal(shown.value, 'Seven');
  assert.equal(typed.value, 'bo');
});
