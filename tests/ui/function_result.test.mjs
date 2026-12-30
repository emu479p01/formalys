import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';

installDom();
const { renderFunctionResult } = await import('../../web/work/functionInputs.js');
const value = { ok: true, reference: 'DEMO-001' };

test('a returned value is closed unless the action asks otherwise', () => {
  for (const display of [undefined, 'expandable']) {
    const node = renderFunctionResult(value, display);
    assert.equal(node.tagName, 'DETAILS');
    assert.equal(node.getAttribute('open'), null);
    assert.equal(node.children[0].tagName, 'SUMMARY');
    assert.match(node.textContent, /DEMO-001/);
  }
  assert.notEqual(renderFunctionResult(value, 'expanded').getAttribute('open'), null);
  assert.equal(renderFunctionResult(value, 'hidden'), null);
});

test('nothing returned gives no panel', () => {
  for (const empty of [null, undefined, '', {}, [], { ok: true }]) {
    assert.equal(renderFunctionResult(empty), null);
    assert.equal(renderFunctionResult(empty, 'expanded'), null);
  }
  for (const kept of [0, false, 'done', [0]]) {
    assert.ok(renderFunctionResult(kept));
  }
});
