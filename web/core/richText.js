/**
 * Small Markdown subset for AI answers, used by both AI chats.
 *
 * Security rule: AI text is untrusted. Nodes come from el() and text nodes only:
 * no raw HTML, no images, no clickable links. Anything not recognised stays text.
 * Every scan is linear (or bounded) so long or broken input cannot stall the page.
 */

import { el } from './dom.js';

export const RICH_TEXT_MAX_CHARS = 200_000;
const MAX_TABLE_COLUMNS = 30;
const MAX_TABLE_CELLS = 3000;

const FENCE_RE = /^ {0,3}(`{3,}|~{3,})/;
const HEADING_RE = /^ {0,3}#{1,6}(?:[ \t]|$)/;
const ITEM_RE = /^([ \t]{0,12})([-*+]|\d{1,9}[.)])[ \t]+([\s\S]*)$/;
const SEPARATOR_CELL_RE = /^:?-+:?$/;
const LINK_RE = /!?\[([^[\]\n]{0,500})\]\(([^()\s]{0,2000})\)/y;
const ESCAPABLE = '\\`*_[]()|#!';
const WORD_RE = /[\p{L}\p{M}\p{N}]/u;

/** Delimiter and code-span pairing, left to right, without rescanning. */
export function parseInline(source) {
  const text = String(source ?? '');
  const out = [];
  const open = []; // { marker, at }
  const isOpen = new Set();
  let buffer = '';

  // Backtick runs, so that a code span finds its closer without searching.
  const closerOf = new Map();
  const lastRun = new Map();
  for (let i = text.indexOf('`'); i !== -1; i = text.indexOf('`', i)) {
    let end = i + 1;
    while (text[end] === '`') end += 1;
    const length = end - i;
    if (lastRun.has(length)) closerOf.set(lastRun.get(length), i);
    lastRun.set(length, i);
    i = end;
  }

  const flush = () => {
    if (buffer) out.push({ t: 'text', v: buffer });
    buffer = '';
  };

  const delimiter = (marker, before, after) => {
    const underscore = marker[0] === '_';
    const canOpen = Boolean(after) && !/\s/.test(after) && !(underscore && WORD_RE.test(before));
    const canClose = Boolean(before) && !/\s/.test(before) && !(underscore && WORD_RE.test(after));
    if (canClose && isOpen.has(marker)) {
      flush();
      let entry = open.pop();
      isOpen.delete(entry.marker);
      while (entry.marker !== marker) {
        entry = open.pop();
        isOpen.delete(entry.marker);
      }
      const children = out.splice(entry.at + 1);
      if (children.length === 0) {
        buffer = marker;
        return;
      }
      out[entry.at] = { t: marker.length === 2 ? 'strong' : 'em', c: children };
      return;
    }
    if (canOpen && !isOpen.has(marker)) {
      flush();
      open.push({ marker, at: out.length });
      isOpen.add(marker);
      out.push({ t: 'text', v: marker });
      return;
    }
    buffer += marker;
  };

  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    if (ch === '\\' && i + 1 < text.length && ESCAPABLE.includes(text[i + 1])) {
      buffer += text[i + 1];
      i += 2;
    } else if (ch === '\n') {
      flush();
      out.push({ t: 'br' });
      i += 1;
    } else if (ch === '`') {
      let end = i + 1;
      while (text[end] === '`') end += 1;
      const close = closerOf.get(i);
      if (close === undefined) {
        buffer += text.slice(i, end);
        i = end;
      } else {
        flush();
        out.push({ t: 'code', v: text.slice(end, close) });
        i = close + (end - i);
      }
    } else if (ch === '[' || (ch === '!' && text[i + 1] === '[')) {
      LINK_RE.lastIndex = i;
      const link = LINK_RE.exec(text);
      if (link) {
        const [whole, label, address] = link;
        buffer += label && address && label !== address ? `${label} (${address})` : label || address;
        i += whole.length;
      } else {
        buffer += ch;
        i += 1;
      }
    } else if (ch === '*' || ch === '_') {
      let end = i + 1;
      while (text[end] === ch) end += 1;
      const length = end - i;
      if (length > 3) {
        buffer += text.slice(i, end);
      } else {
        const before = text[i - 1] || '';
        const after = text[end] || '';
        if (length === 3) {
          // Close in the reverse order of opening.
          const pair = isOpen.has(ch) ? [ch, ch + ch] : [ch + ch, ch];
          for (const marker of pair) delimiter(marker, before, after);
        } else {
          delimiter(text.slice(i, end), before, after);
        }
      }
      i = end;
    } else {
      buffer += ch;
      i += 1;
    }
  }
  flush();
  return out;
}

function tableCells(line) {
  let row = line.trim();
  if (row.startsWith('|')) row = row.slice(1);
  const cells = [];
  let cell = '';
  let closed = false;
  for (let i = 0; i < row.length; i += 1) {
    closed = false;
    if (row[i] === '\\' && row[i + 1] === '|') {
      cell += '|';
      i += 1;
    } else if (row[i] === '|') {
      cells.push(cell.trim());
      cell = '';
      closed = true;
    } else {
      cell += row[i];
    }
  }
  if (!closed) cells.push(cell.trim());
  return cells;
}

function tableAt(lines, index) {
  const head = lines[index];
  const rule = lines[index + 1];
  if (rule === undefined || !head.includes('|') || !rule.includes('|')) return null;
  const separators = tableCells(rule);
  if (separators.length > MAX_TABLE_COLUMNS || !separators.every((c) => SEPARATOR_CELL_RE.test(c))) return null;
  const header = tableCells(head);
  if (header.length !== separators.length) return null;
  const align = separators.map((c) => {
    if (!c.endsWith(':')) return '';
    return c.startsWith(':') ? 'center' : 'right';
  });
  return { header, align };
}

function headingText(line) {
  const body = line.trim().replace(/^#+/, '').trim();
  let end = body.length;
  while (end > 0 && body[end - 1] === '#') end -= 1;
  if (end < body.length && (end === 0 || body[end - 1] === ' ')) return body.slice(0, end).trim();
  return body;
}

export function parseRichText(raw) {
  const text = String(raw ?? '');
  if (text.length > RICH_TEXT_MAX_CHARS) return [{ type: 'plain', text }];
  const lines = text.split(/\r\n|\r|\n/);
  const blocks = [];
  let paragraph = [];
  let cellsLeft = MAX_TABLE_CELLS;

  const endParagraph = () => {
    if (paragraph.length) blocks.push({ type: 'paragraph', inline: parseInline(paragraph.join('\n')) });
    paragraph = [];
  };

  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const fence = FENCE_RE.exec(line);
    if (fence) {
      endParagraph();
      const marker = fence[1];
      const body = [];
      for (i += 1; i < lines.length; i += 1) {
        const end = lines[i].trim();
        if (end.startsWith(marker) && end === marker[0].repeat(end.length)) break;
        body.push(lines[i]);
      }
      blocks.push({ type: 'code', text: body.join('\n') });
      i += 1;
      continue;
    }
    if (!line.trim()) {
      endParagraph();
      i += 1;
      continue;
    }
    if (HEADING_RE.test(line)) {
      endParagraph();
      blocks.push({ type: 'heading', inline: parseInline(headingText(line)) });
      i += 1;
      continue;
    }
    const table = tableAt(lines, i);
    if (table && cellsLeft >= table.header.length) {
      endParagraph();
      const columns = table.header.length;
      cellsLeft -= columns;
      const rows = [];
      for (i += 2; i < lines.length && lines[i].includes('|') && cellsLeft >= columns; i += 1) {
        const cells = tableCells(lines[i]);
        rows.push(table.header.map((_, c) => parseInline(cells[c] ?? '')));
        cellsLeft -= columns;
      }
      blocks.push({ type: 'table', align: table.align, header: table.header.map(parseInline), rows });
      continue;
    }
    if (ITEM_RE.test(line)) {
      endParagraph();
      i = readList(lines, i, blocks);
      continue;
    }
    paragraph.push(line);
    i += 1;
  }
  endParagraph();
  return blocks;
}

/** Reads one list with one nested level; returns the index of the first line after it. */
function readList(lines, start, blocks) {
  const base = ITEM_RE.exec(lines[start])[1].length;
  const items = [];
  let list = null;
  let i = start;
  const newList = (marker) => ({
    type: 'list',
    ordered: marker.length > 1 || /\d/.test(marker),
    start: Number.parseInt(marker, 10) || 1,
    items: [],
  });
  while (i < lines.length) {
    const match = ITEM_RE.exec(lines[i]);
    if (match) {
      const [, indent, marker, body] = match;
      const item = { lines: [body], children: [] };
      if (indent.length >= base + 2 && items.length) {
        const parent = items[items.length - 1];
        let child = parent.children[parent.children.length - 1];
        if (!child || child.ordered !== newList(marker).ordered) {
          child = newList(marker);
          parent.children.push(child);
        }
        child.items.push(item);
      } else {
        if (list && list.ordered !== newList(marker).ordered) break;
        if (!list) list = newList(marker);
        list.items.push(item);
        items.push(item);
      }
      i += 1;
    } else if (!lines[i].trim()) {
      let next = i + 1;
      while (next < lines.length && !lines[next].trim()) next += 1;
      if (next < lines.length && ITEM_RE.test(lines[next])) i = next;
      else {
        i = next;
        break;
      }
    } else if (/^[ \t]{2}/.test(lines[i]) && !FENCE_RE.test(lines[i].trim())) {
      const last = items[items.length - 1];
      const child = last.children[last.children.length - 1];
      (child ? child.items[child.items.length - 1] : last).lines.push(lines[i].trim());
      i += 1;
    } else {
      break;
    }
  }
  const finish = (node) => {
    for (const item of node.items) {
      item.inline = parseInline(item.lines.join('\n'));
      delete item.lines;
      item.children.forEach(finish);
    }
  };
  finish(list);
  blocks.push(list);
  return i;
}

function inlineNodes(nodes) {
  return nodes.map((node) => {
    if (node.t === 'br') return el('br');
    if (node.t === 'code') return el('code', { className: 'ai-md-inline-code', text: node.v });
    if (node.t === 'strong' || node.t === 'em') return el(node.t, null, inlineNodes(node.c));
    return node.v;
  });
}

function listNode(list) {
  return el(
    list.ordered ? 'ol' : 'ul',
    { className: 'ai-md-list', start: list.ordered && list.start !== 1 ? list.start : null },
    list.items.map((item) => el('li', null, [...inlineNodes(item.inline), ...item.children.map(listNode)])),
  );
}

function tableNode(block) {
  const cell = (tag, inline, column) => el(
    tag,
    { className: block.align[column] ? `ai-md-${block.align[column]}` : null },
    inlineNodes(inline),
  );
  return el('div', { className: 'ai-md-table-scroll', tabindex: '0' }, [
    el('table', { className: 'ai-md-table' }, [
      el('thead', null, el('tr', null, block.header.map((c, n) => cell('th', c, n)))),
      el('tbody', null, block.rows.map((row) => el('tr', null, row.map((c, n) => cell('td', c, n))))),
    ]),
  ]);
}

function blockNode(block) {
  if (block.type === 'code') {
    return el('pre', { className: 'ai-chat-code' }, [el('code', { text: block.text })]);
  }
  if (block.type === 'heading') {
    return el('p', { className: 'ai-md-heading' }, el('strong', null, inlineNodes(block.inline)));
  }
  if (block.type === 'list') return listNode(block);
  if (block.type === 'table') return tableNode(block);
  if (block.type === 'plain') return el('div', { className: 'ai-chat-plain-text', text: block.text });
  return el('p', { className: 'ai-md-paragraph' }, inlineNodes(block.inline));
}

export function renderRichText(raw) {
  let blocks;
  try {
    blocks = parseRichText(raw);
  } catch {
    blocks = [{ type: 'plain', text: String(raw ?? '') }];
  }
  return el('div', { className: 'ai-chat-text-body' }, blocks.map(blockNode));
}
