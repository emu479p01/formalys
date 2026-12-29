import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';

installDom();
const { hiddenTabSides, scrollForFocusedTab } = await import('../../web/settings/settings.js');

const row = (scrollLeft) => ({ scrollLeft, clientWidth: 300, scrollWidth: 900 });

test('a side has more tabs only while some are hidden there', () => {
  assert.deepEqual(hiddenTabSides(row(0)), { left: false, right: true });
  assert.deepEqual(hiddenTabSides(row(200)), { left: true, right: true });
  assert.deepEqual(hiddenTabSides(row(600)), { left: true, right: false });
  assert.deepEqual(hiddenTabSides({ scrollLeft: 0, clientWidth: 900, scrollWidth: 900 }), { left: false, right: false });
});

test('a part of a pixel does not count as hidden', () => {
  assert.deepEqual(hiddenTabSides(row(0.5)), { left: false, right: true });
  assert.deepEqual(hiddenTabSides(row(599.5)), { left: true, right: false });
});

test('a focused tab is moved clear of the fade, and only when it needs it', () => {
  const tab = (offsetLeft) => ({ offsetLeft, offsetWidth: 80 });
  assert.equal(scrollForFocusedTab(row(200), tab(300), 32), 200);
  assert.equal(scrollForFocusedTab(row(200), tab(210), 32), 178);
  assert.equal(scrollForFocusedTab(row(200), tab(460), 32), 272);
  assert.equal(scrollForFocusedTab(row(200), tab(0), 32), -32);
});
