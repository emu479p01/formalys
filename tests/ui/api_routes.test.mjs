import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

const ROOT = path.resolve(import.meta.dirname, '..', '..');

function normalizeTemplate(p) {
  // Strip query string and fragment
  let s = p.split('?')[0].split('#')[0];
  // Remove trailing slash unless root
  if (s.length > 1 && s.endsWith('/')) s = s.slice(0, -1);
  // Convert ${...} template expressions to :param placeholder
  s = s.replace(/\$\{[^}]+\}/g, ':param');
  // Convert {name} or {*rest} axum placeholders to :param
  s = s.replace(/\{\*?[A-Za-z0-9_]+\}/g, ':param');
  // Convert :name express/fastify placeholders to :param
  s = s.replace(/:[A-Za-z0-9_]+/g, ':param');
  return s;
}

function loadAllowedRoutes() {
  const allowed = new Set();

  // 1. API.csv
  const csv = fs.readFileSync(path.join(ROOT, 'tests/parity/reference/inputs/API.csv'), 'utf8');
  for (const line of csv.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('Method,')) continue;
    const cols = trimmed.split(',');
    if (cols.length >= 2 && cols[1].startsWith('/api/')) {
      allowed.add(normalizeTemplate(cols[1]));
    }
  }

  // 2. src/access/classes.rs
  const classesRs = fs.readFileSync(path.join(ROOT, 'src/access/classes.rs'), 'utf8');
  const rsRegex = /"(\/api\/[^"]+)"/g;
  for (const match of classesRs.matchAll(rsRegex)) {
    allowed.add(normalizeTemplate(match[1]));
  }

  return allowed;
}

function routeMatches(candidate, allowedSet) {
  const norm = normalizeTemplate(candidate);
  if (allowedSet.has(norm)) return true;

  // Handle patterns like `/api/designer/snapshot${qs}` -> `/api/designer/snapshot:param`
  const strippedTrailingParam = norm.replace(/([a-z0-9_-]+):param$/i, '$1');
  if (strippedTrailingParam !== norm && allowedSet.has(strippedTrailingParam)) {
    return true;
  }

  // Segment-by-segment match allowing :param wildcards in either direction
  const candParts = norm.split('/');
  for (const allow of allowedSet) {
    const allowParts = allow.split('/');
    if (allowParts.length !== candParts.length) continue;
    let ok = true;
    for (let i = 0; i < allowParts.length; i++) {
      if (allowParts[i] === ':param' || candParts[i] === ':param') continue;
      if (allowParts[i] !== candParts[i]) {
        ok = false;
        break;
      }
    }
    if (ok) return true;
  }
  return false;
}

function walkFiles(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkFiles(full, out);
    } else if (/\.(js|mjs|html)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

function stripComments(source) {
  // Remove block comments and single-line // comments without touching URLs
  return source
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .split(/\r?\n/)
    .map((line) => (line.trimStart().startsWith('//') ? '' : line))
    .join('\n');
}

function extractApiPaths(source) {
  const cleaned = stripComments(source);
  const paths = [];
  // Match string literals and template literals starting with /api/
  const re = /(['"`])(\/api\/[^'"`\s]+)\1/g;
  for (const m of cleaned.matchAll(re)) {
    paths.push(m[2]);
  }
  return paths;
}

// Old server UI file left intact until the legacy server is retired.
const OLD_SERVER_FILES = new Set(['web/app.js']);

// Real routes that arrive with branch w4 (not yet in API.csv or src/access/classes.rs).
const PENDING_W4_ROUTES = new Set([
  '/api/updates',
  '/api/updates/check',
  '/api/updates/fetch',
  '/api/updates/upload',
  '/api/updates/apply',
  '/api/updates/rollback',
  '/api/ai/connections',
  '/api/ai/connections/{id}',
  '/api/ai/connections/{id}/test',
  '/api/ai/connections/{id}/consent',
  '/api/ai/settings',
  '/api/ai/cli-status',
  '/api/ai/conversations',
  '/api/ai/conversations/{id}',
  '/api/ai/conversations/{id}/messages',
  '/api/ai/runs/{id}',
  '/api/ai/runs/{id}/stop',
]);

test('every /api/ path in web/** matches API.csv or src/access/classes.rs', () => {
  const allowed = loadAllowedRoutes();
  for (const route of PENDING_W4_ROUTES) {
    allowed.add(normalizeTemplate(route));
  }
  const files = walkFiles(path.join(ROOT, 'web'));
  const unknown = [];

  for (const file of files) {
    const rel = path.relative(ROOT, file).replace(/\\/g, '/');
    if (OLD_SERVER_FILES.has(rel)) continue;
    const src = fs.readFileSync(file, 'utf8');
    const found = extractApiPaths(src);
    for (const p of found) {
      if (!routeMatches(p, allowed)) {
        unknown.push(`${rel}: ${p} (normalized: ${normalizeTemplate(p)})`);
      }
    }
  }

  assert.deepEqual(
    unknown,
    [],
    `Found /api/ paths not in API.csv, src/access/classes.rs, or PENDING_W4_ROUTES:\n${unknown.join('\n')}`,
  );
  // Sanity check that we actually checked a meaningful set of paths.
  assert.ok(allowed.size > 100, `Expected >100 allowed routes, got ${allowed.size}`);
});
