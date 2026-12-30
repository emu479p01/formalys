import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';

installDom();
const { renderFunctionDefinition } = await import('../../web/designer/functionEditor.js');

function editor(draft) {
  const host = renderFunctionDefinition({ draft, catalog: {}, readOnly: false, onChange: () => {} });
  const click = (testId) => host.findAll((n) => n.getAttribute('data-testid') === testId)[0].click();
  return { click, names: () => (draft.parameters || []).map((p) => p.name) };
}

test('a new parameter takes the first unused paramN and existing names stay', () => {
  const { click, names } = editor({});
  for (let i = 0; i < 3; i++) click('function-add-param');
  assert.deepEqual(names(), ['param1', 'param2', 'param3']);
  click('fn-param-remove-1');
  click('function-add-param');
  assert.deepEqual(names(), ['param1', 'param3', 'param2']);
  click('function-add-param');
  assert.deepEqual(names(), ['param1', 'param3', 'param2', 'param4']);
});

test('a name typed by hand is not taken again', () => {
  const { click, names } = editor({ parameters: [{ name: 'param2', type: 'string' }, { name: 'from', type: 'date' }] });
  click('function-add-param');
  click('function-add-param');
  assert.deepEqual(names(), ['param2', 'from', 'param1', 'param3']);
});
