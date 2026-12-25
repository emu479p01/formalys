import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

import { parseInline, parseRichText, renderRichText, RICH_TEXT_MAX_CHARS } from '../../web/core/richText.js';

// Enough of a DOM to see which elements, attributes and text nodes are built.
class FakeNode {
  constructor(tag) {
    this.tag = tag;
    this.childNodes = [];
    this.attrs = {};
  }
  appendChild(child) { this.childNodes.push(child); return child; }
  setAttribute(key, value) { this.attrs[key] = value; }
  set textContent(value) { this.childNodes = [{ tag: '#text', data: String(value) }]; }
}
globalThis.document = {
  createElement: (tag) => new FakeNode(tag),
  createTextNode: (data) => ({ tag: '#text', data }),
};

function walk(node, visit) {
  visit(node);
  for (const child of node.childNodes || []) walk(child, visit);
}
function tags(raw) {
  const seen = [];
  walk(renderRichText(raw), (n) => { if (n.tag !== '#text') seen.push(n.tag); });
  return seen.slice(1);
}
function textOf(node) {
  let out = '';
  walk(node, (n) => { if (n.tag === '#text') out += n.data; else if (n.tag === 'br') out += '\n'; });
  return out;
}

test('paragraphs, emphasis, inline code, headings and line breaks', () => {
  assert.deepEqual(tags('**a** *b* `c`\nd\n\n## Head'), ['p', 'strong', 'em', 'code', 'br', 'p', 'strong']);
  assert.equal(textOf(renderRichText('เครดิต**เกิน 30,000** มี 2 ราย')), 'เครดิตเกิน 30,000 มี 2 ราย');
  assert.deepEqual(tags('***both***'), ['p', 'strong', 'em']);
  for (const literal of ['2 * 3 * 4', 'search_records and get_record', 'a ** b', '**open', 'x`y', '****', '__init', '\\*not\\*']) {
    assert.deepEqual(tags(literal), ['p'], literal);
    assert.equal(textOf(renderRichText(literal)), literal.replaceAll('\\', ''), literal);
  }
});

test('code blocks keep their content, also while unfinished', () => {
  assert.deepEqual(parseRichText('```js\n**x** | y\n```'), [{ type: 'code', text: '**x** | y' }]);
  assert.deepEqual(parseRichText('```\nhalf'), [{ type: 'code', text: 'half' }]);
});

test('bullet and numbered lists with one nested level', () => {
  assert.deepEqual(tags('- a\n- b\n  1. c\n  2. d\n- e'), ['ul', 'li', 'li', 'ol', 'li', 'li', 'li']);
  const [list] = parseRichText('3. c\n\n4. d\n      - deep\n');
  assert.equal(list.start, 3);
  assert.equal(list.items.length, 2);
  assert.equal(list.items[1].children[0].items.length, 1);
});

test('tables, and unfinished tables stay text', () => {
  const table = '| Name | Limit |\n|---|---:|\n| หจก. ไม้งาม | 120,000 |\n| a \\| b |';
  const [block] = parseRichText(table);
  assert.equal(block.type, 'table');
  assert.deepEqual(block.align, ['', 'right']);
  assert.equal(block.rows.length, 2);
  assert.deepEqual(block.rows[1], [[{ t: 'text', v: 'a | b' }], []]);
  assert.ok(tags(table).includes('table'));
  for (let length = 0; length <= table.length; length += 1) {
    assert.doesNotThrow(() => renderRichText(table.slice(0, length)));
  }
  for (const half of ['| Name | Limit |', '| Name | Limit |\n|--', '| Name | Limit |\n|---|', '| a |\n|']) {
    assert.ok(!tags(half).includes('table'), half);
    assert.equal(textOf(renderRichText(half)), half, half);
  }
});

test('no HTML elements, images or clickable links come from the text', () => {
  const hostile = [
    '<script>alert(1)</script>',
    '<img src=x onerror=alert(1)>',
    '[click](javascript:alert(1))',
    '[click](javascript:alert)',
    '![pic](https://example.test/p.png)',
    'https://example.test <a href="javascript:x">y</a>',
    '| <iframe> |\n|---|\n| [a](data:text/html,x) |',
  ].join('\n\n');
  const allowed = new Set(['div', 'p', 'table', 'thead', 'tbody', 'tr', 'th', 'td']);
  for (const tag of tags(hostile)) assert.ok(allowed.has(tag), tag);
  walk(renderRichText(hostile), (n) => {
    for (const key of Object.keys(n.attrs || {})) assert.equal(key, 'tabindex');
  });
  const text = textOf(renderRichText(hostile));
  assert.ok(text.includes('<script>alert(1)</script>'));
  assert.ok(text.includes('[click](javascript:alert(1))'));
  assert.ok(text.includes('click (javascript:alert)'));
  assert.ok(text.includes('pic (https://example.test/p.png)'));
  assert.deepEqual(parseInline('[same](same)'), [{ t: 'text', v: 'same' }]);
  const src = fs.readFileSync(path.join(import.meta.dirname, '../../web/core/richText.js'), 'utf8');
  assert.equal(/innerHTML|outerHTML|insertAdjacentHTML|document\.write/.test(src), false);
});

test('100 KB and hostile shapes are handled quickly', () => {
  const size = 100_000;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length));
  const shapes = [
    'word ', '*', '**a ', '*a _b ', 'a* ', '`', '` `` ', '[', '[a](', '![', '#', '# #', '|', '|a|\n|-|\n',
    '- ', '- a\n', '  - a\n', '\n', '```\n', '\\',
  ].map(fill);
  shapes.push(`- ${' '.repeat(size)}\u2028`, `# ${'# '.repeat(size / 2)}x`, `|${'-|'.repeat(size / 2)}`);
  shapes.push(`|${'a|'.repeat(30)}\n|${'-|'.repeat(30)}\n${fill('|\n')}`);
  for (const shape of shapes) {
    const from = performance.now();
    renderRichText(shape);
    const took = performance.now() - from;
    assert.ok(took < 2000, `${JSON.stringify(shape.slice(0, 12))} took ${took.toFixed(0)} ms`);
  }
  assert.equal(parseRichText('*'.repeat(RICH_TEXT_MAX_CHARS + 1))[0].type, 'plain');
});
