import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  PAGE_POINTS,
  DEFAULT_MARGINS,
  pointsPerUnit,
  pointsToUnit,
  unitToPoints,
  reportPageDimensions,
  reportUsableArea,
  reportCanvasWidth,
  snapValue,
  clampElementToBand,
  alignElements,
  validateReportLayout,
} from '../../web/report/geometry.js';
import {
  createHistory,
  duplicateElements,
  moveElementByDelta,
  resizeElementByDelta,
} from '../../web/report/history.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');

function readFixture(rel) {
  return JSON.parse(fs.readFileSync(path.join(repoRoot, rel), 'utf8'));
}

test('report geometry: page sizes, orientation, custom fallback, and margins match report_layout.rs', () => {
  assert.deepEqual(reportPageDimensions(undefined), [595, 842]);
  assert.deepEqual(reportPageDimensions({ size: 'A3' }), [842, 1191]);
  assert.deepEqual(reportPageDimensions({ size: 'A5' }), [420, 595]);
  assert.deepEqual(reportPageDimensions({ size: 'Letter' }), [612, 792]);
  assert.deepEqual(reportPageDimensions({ size: 'Legal' }), [612, 1008]);
  assert.deepEqual(reportPageDimensions({ size: 'A4', orientation: 'landscape' }), [842, 595]);
  assert.deepEqual(reportPageDimensions({ size: 'Custom' }), [595, 842]);
  assert.deepEqual(reportPageDimensions({ size: 'Custom', width: 400, height: 600 }), [400, 600]);
  assert.deepEqual(reportPageDimensions({ size: 'Custom', width: 400, height: 600, orientation: 'landscape' }), [600, 400]);

  const usable = reportUsableArea({ size: 'A4', margins: [36, 36, 36, 36] });
  assert.equal(usable.pageWidth, 595);
  assert.equal(usable.pageHeight, 842);
  assert.equal(usable.usableWidth, 523);
  assert.equal(usable.usableHeight, 770);
  assert.equal(reportCanvasWidth({ size: 'A4', margins: [40, 200, 40, 200] }), 240);
  assert.deepEqual([...DEFAULT_MARGINS], [40, 40, 40, 40]);
  assert.equal(PAGE_POINTS.A4[0], 595);
});

test('report geometry: unit conversions, snap, clamp, and alignment', () => {
  assert.equal(pointsPerUnit('in'), 72);
  assert.equal(pointsPerUnit('px'), 0.75);
  assert.equal(Math.round(pointsPerUnit('cm') * 1000), Math.round((72 / 2.54) * 1000));
  assert.ok(Math.abs(unitToPoints(pointsToUnit(144, 'in'), 'in') - 144) < 1e-9);
  assert.ok(Math.abs(unitToPoints(pointsToUnit(100, 'cm'), 'cm') - 100) < 1e-9);
  assert.ok(Math.abs(unitToPoints(pointsToUnit(96, 'px'), 'px') - 96) < 1e-9);

  assert.equal(snapValue(13, 8), 16);
  assert.equal(snapValue(11, 8), 8);
  assert.equal(snapValue(11.345, 0), 11.35);

  const clamped = clampElementToBand({ x: 500, y: 50, width: 100, height: 30 }, 520, 60);
  assert.deepEqual(clamped, { x: 420, y: 30, width: 100, height: 30 });

  const items = [
    { id: 'a', x: 10, y: 4, width: 80, height: 16 },
    { id: 'b', x: 50, y: 20, width: 60, height: 24 },
  ];
  alignElements(items, 'left', 500);
  assert.equal(items[0].x, 10);
  assert.equal(items[1].x, 10);

  alignElements(items, 'right', 500);
  assert.equal(items[0].x, 10);
  assert.equal(items[1].x, 30);

  alignElements(items, 'top', 500);
  assert.equal(items[0].y, 4);
  assert.equal(items[1].y, 4);
});

test('report validateReportLayout: parity fixtures and diagnostics match report_layout.rs', () => {
  const minimal = readFixture('tests/parity/fixtures/artifacts/minimal/report.json');
  const full = readFixture('tests/parity/fixtures/artifacts/full/report.json');

  assert.deepEqual(validateReportLayout(minimal), []);
  assert.deepEqual(validateReportLayout(full), []);

  // Overflow: warning in v1, error in v2
  const overflowV1 = structuredClone(minimal);
  overflowV1.bands[0].elements.push({ id: 'o1', type: 'text', x: 480, y: 0, width: 100, height: 16, text: 'Wide' });
  const diagV1 = validateReportLayout(overflowV1);
  assert.equal(diagV1.length, 1);
  assert.equal(diagV1[0].code, 'element_width');
  assert.equal(diagV1[0].severity, 'warning');

  const overflowV2 = structuredClone(overflowV1);
  overflowV2.layoutVersion = 2;
  const diagV2 = validateReportLayout(overflowV2);
  assert.equal(diagV2[0].code, 'element_width');
  assert.equal(diagV2[0].severity, 'error');

  // Missing image asset
  const badImg = structuredClone(minimal);
  badImg.bands[0].elements.push({
    id: 'img1',
    type: 'image',
    x: 0,
    y: 0,
    width: 16,
    height: 16,
    image: { source: 'asset', assetId: 'missing' },
  });
  assert.ok(validateReportLayout(badImg).some((d) => d.code === 'image_asset' && d.severity === 'error'));

  // Negative margin
  const badMargin = structuredClone(minimal);
  badMargin.page = { size: 'A4', margins: [-5, 40, 40, 40] };
  assert.ok(validateReportLayout(badMargin).some((d) => d.code === 'negative_margin' && d.severity === 'error'));

  // Tablix width overflow
  const badTablix = structuredClone(full);
  badTablix.bands[1].tablix.columns[0].width = 600;
  assert.ok(validateReportLayout(badTablix).some((d) => d.code === 'tablix_width' && d.severity === 'error'));
});

test('report history: undo/redo, duplicate, keyboard move and resize', () => {
  const init = { kind: 'report', name: 'R1', bands: [{ kind: 'detail', height: 40, elements: [] }] };
  const h = createHistory(init, { maxDepth: 5 });
  assert.equal(h.canUndo(), false);
  assert.equal(h.canRedo(), false);

  const step1 = structuredClone(init);
  step1.bands[0].elements.push({ id: 'e1', type: 'text', x: 8, y: 8, width: 100, height: 18, text: 'Hi' });
  assert.equal(h.push(step1), true);
  assert.equal(h.push(step1), false, 'duplicate snapshot should be ignored');
  assert.equal(h.canUndo(), true);

  const undone = h.undo();
  assert.equal(undone.bands[0].elements.length, 0);
  assert.equal(h.canRedo(), true);

  const redone = h.redo();
  assert.equal(redone.bands[0].elements.length, 1);

  // Keyboard move & resize with snap
  const elem = { id: 'e1', type: 'text', x: 8, y: 8, width: 100, height: 18, customUnknown: { keep: 42 } };
  moveElementByDelta(elem, 8, 16, 8);
  assert.equal(elem.x, 16);
  assert.equal(elem.y, 24);
  resizeElementByDelta(elem, 12, 6, 8);
  assert.equal(elem.width, 112);
  assert.equal(elem.height, 24);

  const [copy] = duplicateElements([elem], { offsetX: 8, offsetY: 8 });
  assert.notEqual(copy.id, elem.id);
  assert.equal(copy.x, 24);
  assert.equal(copy.y, 32);
  assert.deepEqual(copy.customUnknown, { keep: 42 });
});

test('report round-trip: every parity fixture survives open/render untouched including unknown properties', async () => {
  // Minimal DOM stub for headless Node execution
  const makeNode = (tag) => {
    const node = {
      tagName: String(tag || 'div').toUpperCase(),
      className: '',
      textContent: '',
      value: '',
      checked: false,
      disabled: false,
      children: [],
      attrs: {},
      style: { setProperty() {} },
      classList: { contains: () => false, add() {}, remove() {} },
      appendChild(c) { if (c) this.children.push(c); return c; },
      removeChild() {},
      setAttribute(k, v) { this.attrs[k] = v; },
      getAttribute(k) { return this.attrs[k] ?? null; },
      addEventListener() {},
      removeEventListener() {},
      focus() {},
      querySelector() { return null; },
      querySelectorAll() { return []; },
      get firstChild() { return this.children[0] ?? null; },
    };
    return node;
  };
  globalThis.document = {
    createElement: makeNode,
    createTextNode: (text) => ({ nodeType: 3, textContent: String(text) }),
    createDocumentFragment: () => makeNode('fragment'),
    querySelector: () => null,
    querySelectorAll: () => [],
  };

  const { renderReportDesigner } = await import('../../web/report/designer.js');
  const fixtures = [
    readFixture('tests/parity/fixtures/artifacts/minimal/report.json'),
    readFixture('tests/parity/fixtures/artifacts/full/report.json'),
  ];

  for (const fx of fixtures) {
    const draft = structuredClone(fx);
    draft.xCustomFutureProp = { nested: [1, true, 'ok'] };
    const before = structuredClone(draft);
    let dirtyCalls = 0;
    const node = renderReportDesigner({
      draft,
      store: { catalog: { tables: [{ name: fx.dataSource, label: 'Orders', fields: [{ name: 'code', label: 'Code', type: 'string' }] }] } },
      readOnly: false,
      onChange: () => { dirtyCalls += 1; },
    });
    assert.ok(node);
    assert.equal(dirtyCalls, 0, 'opening report designer must not mark draft dirty');
    assert.deepEqual(draft, before, `${fx.name}: opening report designer must not alter any property`);
  }
});
