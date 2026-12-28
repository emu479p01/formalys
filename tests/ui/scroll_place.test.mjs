import test from 'node:test';
import assert from 'node:assert/strict';
import { installDom } from './dom_shim.mjs';

installDom();
let frames = [];
let now = 1000;
globalThis.requestAnimationFrame = (fn) => frames.push(fn);
globalThis.cancelAnimationFrame = () => { frames = []; };
Date.now = () => now;
const { readScrollPlace, holdScrollPlace } = await import('../../web/core/dom.js');

/** Runs frames as the browser would, `ms` apart. */
function pass(ms) {
  now += ms;
  const due = frames;
  frames = [];
  for (const fn of due) fn();
}

/** A box that scrolls no further than `max`. */
function box(max) {
  let top = 0;
  return {
    isConnected: true,
    max,
    get scrollTop() { return top; },
    set scrollTop(v) { top = Math.min(v, this.max); },
  };
}

function page({ pageMax = 0, areaMax = 0 } = {}) {
  const main = box(pageMax);
  const area = box(areaMax);
  const marks = new Set();
  area.hasAttribute = (name) => marks.has(name);
  main.querySelector = (selector) => {
    if (selector === '[data-page-scroll]') return area;
    return null;
  };
  return { main, area, drawn: () => marks.add('data-drawn') };
}

test('the page and the list area are read and restored apart', () => {
  const from = page({ pageMax: 500, areaMax: 500 });
  from.main.scrollTop = 40;
  from.area.scrollTop = 300;
  assert.deepEqual(readScrollPlace(from.main), { page: 40, area: 300 });
  const to = page({ pageMax: 500, areaMax: 500 });
  holdScrollPlace(to.main, { page: 40, area: 300 });
  assert.equal(to.main.scrollTop, 40);
  assert.equal(to.area.scrollTop, 300);
});

test('the place is kept past eight seconds, until the records are drawn', () => {
  const view = page();
  holdScrollPlace(view.main, { page: 0, area: 300 });
  pass(20000);
  pass(20000);
  view.area.max = 500;
  view.drawn();
  pass(16);
  assert.equal(view.area.scrollTop, 300);
  pass(600);
  view.area.scrollTop = 10;
  pass(16);
  assert.equal(view.area.scrollTop, 10, 'ended');
});

test('records that no longer reach the place end it too, and so does leaving the page', () => {
  const view = page({ areaMax: 100 });
  holdScrollPlace(view.main, { page: 0, area: 300 });
  view.drawn();
  pass(16);
  pass(600);
  assert.equal(frames.length, 0);

  const left = page();
  holdScrollPlace(left.main, { page: 0, area: 300 });
  left.main.isConnected = false;
  pass(16);
  assert.equal(frames.length, 0);
});
