/**
 * Undo/redo history, clipboard duplication, and keyboard move/resize helpers
 * for the visual report designer. Pure JS, no DOM dependency.
 */

import { roundPt, snapValue } from './geometry.js';

export function cloneReportData(value) {
  return value === undefined ? undefined : JSON.parse(JSON.stringify(value));
}

export function createHistory(initialSnapshot, { maxDepth = 50 } = {}) {
  const stack = [cloneReportData(initialSnapshot)];
  let index = 0;

  return {
    current() {
      return cloneReportData(stack[index]);
    },
    push(snapshot) {
      const next = cloneReportData(snapshot);
      if (JSON.stringify(next) === JSON.stringify(stack[index])) return false;
      if (index < stack.length - 1) {
        stack.splice(index + 1);
      }
      stack.push(next);
      if (stack.length > maxDepth) {
        stack.shift();
      } else {
        index += 1;
      }
      return true;
    },
    canUndo() {
      return index > 0;
    },
    canRedo() {
      return index < stack.length - 1;
    },
    undo() {
      if (index <= 0) return null;
      index -= 1;
      return cloneReportData(stack[index]);
    },
    redo() {
      if (index >= stack.length - 1) return null;
      index += 1;
      return cloneReportData(stack[index]);
    },
    size() {
      return stack.length;
    },
    position() {
      return index;
    },
  };
}

let seq = 1;
export function nextElementId(prefix = 'el') {
  const ts = Date.now().toString(36).slice(-4);
  seq += 1;
  return `${prefix}_${ts}_${seq}`;
}

/**
 * Duplicate a list of elements with fresh IDs and an optional point offset,
 * preserving all other and unknown properties untouched.
 */
export function duplicateElements(elements, { offsetX = 8, offsetY = 8 } = {}) {
  return (elements || []).map((elem) => {
    const copy = cloneReportData(elem);
    copy.id = nextElementId(elem?.type || 'el');
    copy.x = Math.max(0, roundPt((Number(copy.x) || 0) + offsetX));
    copy.y = Math.max(0, roundPt((Number(copy.y) || 0) + offsetY));
    return copy;
  });
}

/**
 * Move an element by `(dx, dy)` points, optionally snapping the result.
 */
export function moveElementByDelta(elem, dx, dy, snapStep = 0) {
  const rawX = (Number(elem.x) || 0) + dx;
  const rawY = (Number(elem.y) || 0) + dy;
  elem.x = Math.max(0, snapStep > 0 ? snapValue(rawX, snapStep) : roundPt(rawX));
  elem.y = Math.max(0, snapStep > 0 ? snapValue(rawY, snapStep) : roundPt(rawY));
}

/**
 * Resize an element by `(dw, dh)` points, keeping width/height >= minSize.
 */
export function resizeElementByDelta(elem, dw, dh, snapStep = 0, minSize = 4) {
  const rawW = (Number(elem.width) || 0) + dw;
  const rawH = (Number(elem.height) || 0) + dh;
  const w = snapStep > 0 ? snapValue(rawW, snapStep) : roundPt(rawW);
  const h = snapStep > 0 ? snapValue(rawH, snapStep) : roundPt(rawH);
  elem.width = Math.max(minSize, w);
  elem.height = Math.max(minSize, h);
}
