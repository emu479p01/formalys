#!/usr/bin/env node
/**
 * Extract pinned EmuFramework reference inventories with the TypeScript AST.
 *
 * Routes are method/path pairs registered on Fastify-style receivers, including
 * nested scopes such as signInScope.post('/api/login'). Schema kinds come from
 * Type.Literal(...) entries in packages/core/src/metadata/schema.ts.
 *
 * Usage:
 *   node scripts/parity/extract_reference.mjs --emu-root PATH [--typescript PATH]
 */

import { createRequire } from "node:module";
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const METHODS = new Set(["get", "post", "put", "patch", "delete"]);
const PINNED_COMMIT = "767906e96bc5d60b5a7220867aa6c78f474c66ba";
const PINNED_VERSION = "1.4.8";

function parseArgs(argv) {
  const out = { emuRoot: null, typescript: null };
  for (let i = 2; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--emu-root") out.emuRoot = argv[++i];
    else if (arg === "--typescript") out.typescript = argv[++i];
    else if (arg === "--help" || arg === "-h") out.help = true;
    else throw new Error(`unknown argument: ${arg}`);
  }
  return out;
}

function resolveTypescript(emuRoot, explicit) {
  const candidates = [
    explicit,
    process.env.PARITY_TYPESCRIPT,
    path.join(emuRoot, "node_modules/typescript/lib/typescript.js"),
    path.join(emuRoot, "packages/server/node_modules/typescript/lib/typescript.js"),
  ].filter(Boolean);
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) return candidate;
  }
  throw new Error(
    "TypeScript compiler API not found. Set PARITY_TYPESCRIPT to typescript.js or use an Emu tree with node_modules/typescript.",
  );
}

function git(emuRoot, args) {
  return execFileSync("git", ["-C", emuRoot, ...args], { encoding: "utf8" }).trim();
}

function walkFiles(dir, acc = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walkFiles(full, acc);
    else if (entry.isFile() && entry.name.endsWith(".ts") && !entry.name.endsWith(".d.ts")) acc.push(full);
  }
  return acc;
}

function stringLiteralValue(ts, node) {
  if (!node) return null;
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text;
  return null;
}

function extractRoutes(ts, emuRoot) {
  const serverSrc = path.join(emuRoot, "packages/server/src");
  if (!fs.existsSync(serverSrc)) throw new Error(`missing ${serverSrc}`);
  const routes = [];
  for (const file of walkFiles(serverSrc).sort()) {
    const text = fs.readFileSync(file, "utf8");
    const sourceFile = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
    const visit = (node) => {
      if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression)) {
        const method = node.expression.name.text;
        if (METHODS.has(method) && node.arguments.length > 0) {
          const routePath = stringLiteralValue(ts, node.arguments[0]);
          if (routePath && routePath.startsWith("/api/")) {
            const { line } = sourceFile.getLineAndCharacterOfPosition(node.arguments[0].getStart(sourceFile));
            routes.push({
              method: method.toUpperCase(),
              path: routePath,
              source: path.relative(emuRoot, file).split(path.sep).join("/"),
              line: line + 1,
              receiver: node.expression.expression.getText(sourceFile),
            });
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(sourceFile);
  }
  routes.sort((a, b) => a.method.localeCompare(b.method) || a.path.localeCompare(b.path) || a.source.localeCompare(b.source) || a.line - b.line);
  return routes;
}

function extractSchemaKinds(ts, emuRoot) {
  const schemaPath = path.join(emuRoot, "packages/core/src/metadata/schema.ts");
  const text = fs.readFileSync(schemaPath, "utf8");
  const sourceFile = ts.createSourceFile(schemaPath, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  const kinds = [];
  const visit = (node) => {
    if (
      ts.isPropertyAssignment(node) &&
      ((ts.isIdentifier(node.name) && node.name.text === "kind") ||
        (ts.isStringLiteral(node.name) && node.name.text === "kind"))
    ) {
      const init = node.initializer;
      if (
        ts.isCallExpression(init) &&
        ts.isPropertyAccessExpression(init.expression) &&
        init.expression.name.text === "Literal" &&
        init.arguments.length === 1
      ) {
        const value = stringLiteralValue(ts, init.arguments[0]);
        if (value) {
          const { line } = sourceFile.getLineAndCharacterOfPosition(init.arguments[0].getStart(sourceFile));
          kinds.push({
            kind: value,
            source: "packages/core/src/metadata/schema.ts",
            line: line + 1,
          });
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return kinds;
}

function extractFieldTypes(ts, emuRoot) {
  const schemaPath = path.join(emuRoot, "packages/core/src/metadata/schema.ts");
  const text = fs.readFileSync(schemaPath, "utf8");
  const sourceFile = ts.createSourceFile(schemaPath, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  let types = [];
  const visit = (node) => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.name.text === "fieldType" && node.initializer) {
      const init = node.initializer;
      if (ts.isCallExpression(init) && init.arguments.length > 0 && ts.isArrayLiteralExpression(init.arguments[0])) {
        types = init.arguments[0].elements.map((el) => stringLiteralValue(ts, el)).filter(Boolean);
      } else if (
        ts.isCallExpression(init) &&
        init.arguments.length > 0 &&
        ts.isCallExpression(init.arguments[0]) &&
        ts.isPropertyAccessExpression(init.arguments[0].expression) &&
        init.arguments[0].expression.name.text === "map"
      ) {
        const mapped = init.arguments[0].expression.expression;
        if (ts.isArrayLiteralExpression(mapped)) {
          types = mapped.elements.map((el) => stringLiteralValue(ts, el)).filter(Boolean);
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return types;
}

function extractLayers(ts, emuRoot) {
  const schemaPath = path.join(emuRoot, "packages/core/src/metadata/schema.ts");
  const text = fs.readFileSync(schemaPath, "utf8");
  const sourceFile = ts.createSourceFile(schemaPath, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  let layers = [];
  const visit = (node) => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.name.text === "layer" && node.initializer) {
      const init = node.initializer;
      if (
        ts.isCallExpression(init) &&
        init.arguments.length > 0 &&
        ts.isCallExpression(init.arguments[0]) &&
        ts.isPropertyAccessExpression(init.arguments[0].expression) &&
        init.arguments[0].expression.name.text === "map"
      ) {
        const mapped = init.arguments[0].expression.expression;
        if (ts.isArrayLiteralExpression(mapped)) {
          layers = mapped.elements.map((el) => stringLiteralValue(ts, el)).filter(Boolean);
        }
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return layers;
}

function main() {
  const args = parseArgs(process.argv);
  if (args.help || !args.emuRoot) {
    process.stderr.write("Usage: node scripts/parity/extract_reference.mjs --emu-root PATH [--typescript PATH]\n");
    process.exit(args.help ? 0 : 2);
  }
  const emuRoot = path.resolve(args.emuRoot);
  const tsPath = resolveTypescript(emuRoot, args.typescript);
  const require = createRequire(tsPath);
  const ts = require(tsPath);

  const commit = git(emuRoot, ["rev-parse", "HEAD"]);
  const version = JSON.parse(fs.readFileSync(path.join(emuRoot, "package.json"), "utf8")).version;
  const routes = extractRoutes(ts, emuRoot);
  const unique = new Map();
  for (const route of routes) {
    const key = `${route.method} ${route.path}`;
    if (!unique.has(key)) unique.set(key, route);
  }
  const kinds = extractSchemaKinds(ts, emuRoot);
  const uniqueKinds = [];
  const seenKinds = new Set();
  for (const item of kinds) {
    if (!seenKinds.has(item.kind)) {
      seenKinds.add(item.kind);
      uniqueKinds.push(item);
    }
  }

  const payload = {
    pin: {
      product: "EmuFramework",
      version,
      commit,
      expectedVersion: PINNED_VERSION,
      expectedCommit: PINNED_COMMIT,
      pinMatches: version === PINNED_VERSION && commit === PINNED_COMMIT,
    },
    typescript: { path: tsPath, version: ts.version },
    routes: {
      extracted: routes.length,
      unique: unique.size,
      items: [...unique.values()],
      scopedLogin: [...unique.values()].find((item) => item.method === "POST" && item.path === "/api/login") || null,
    },
    schemas: {
      kinds: uniqueKinds,
      count: uniqueKinds.length,
      fieldTypes: extractFieldTypes(ts, emuRoot),
      layers: extractLayers(ts, emuRoot),
    },
  };
  process.stdout.write(`${JSON.stringify(payload, null, 2)}\n`);
}

const isDirect = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirect) {
  try {
    main();
  } catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
