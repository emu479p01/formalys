// Regenerates tests/golden/*.expected.json from the EmuFramework report renderer.
// Usage (Node 24, from anywhere):
//   EMU_ROOT=/path/to/emu-framework \
//   node --import $EMU_ROOT/node_modules/tsx/dist/esm/index.mjs crates/formalys-report/tests/reference/generate.mts
// EMU_ROOT must be EmuFramework 1.4.8 with its dependencies installed. It is only read.
import { createRequire } from 'node:module';
import { readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = process.env.EMU_ROOT;
if (!root) throw new Error('EMU_ROOT is not set');
const golden = join(dirname(fileURLToPath(import.meta.url)), '..', 'golden');
const require = createRequire(join(realpathSync(join(root, 'packages/server/node_modules/pdfmake')), 'js/index.js'));
const LayoutBuilder = require('./LayoutBuilder').default;
const pdfMake = require('./index');
const { planReportPages, buildDocDefinition } = await import(join(root, 'packages/server/src/reports.ts'));

// pdfmake's finished layout is the thing being compared, so keep the pages it returns.
let laidOut: any[] = [];
const layoutDocument = LayoutBuilder.prototype.layoutDocument;
LayoutBuilder.prototype.layoutDocument = function (...args: unknown[]) {
  laidOut = layoutDocument.apply(this, args);
  return laidOut;
};

const round = (n: number) => Math.round(n * 1000) / 1000;
const unique = (values: number[]) => [...new Set(values.map(round))].sort((a, b) => a - b);

for (const file of readdirSync(golden).filter((f) => f.endsWith('.json') && !f.endsWith('.expected.json')).sort()) {
  const fixture = JSON.parse(readFileSync(join(golden, file), 'utf8'));
  const rows = fixture.records.map((record: any, index: number) => ({ ...record.values, id: index + 1 }));
  const report = {
    kind: 'report', name: 'Golden', dataSource: 'Main', ...fixture.report,
    lineSources: (fixture.report.lineSources ?? []).map((source: any, index: number) => ({ ...source, table: `Line${index}`, refField: 'parent' })),
  };
  const kernel: any = {
    registry: { getTable: (name: string) => ({ name, fields: [] }) },
    designerDb: { exec() {}, prepare: () => ({ all: () => [] }) },
  };
  const ctx: any = {
    select: (table: string) => ({
      whereEq: ({ parent }: { parent: number }) => ({
        toArray: () => (fixture.records[parent - 1].lines?.[Number(table.slice(4))] ?? []).map((row: any) => ({ toObject: () => row })),
      }),
    }),
  };
  const plan = planReportPages(kernel, ctx, report, rows);
  await pdfMake.createPdf(buildDocDefinition(kernel, ctx, report, rows)).getBuffer();
  const pages = laidOut.map((page: any) => {
    const lines = page.items.filter((item: any) => item.type === 'line').map(({ item }: any) => ({
      x: round(item.x), baseline: round(item.y + item.getAscenderHeight()), width: round(item.getWidth()),
      height: round(item.getHeight()), text: item.inlines.map((inline: any) => inline.text).join(''),
    })).filter((line: any) => line.text !== '');
    lines.sort((a: any, b: any) => a.baseline - b.baseline || a.x - b.x);
    // Only table borders: the zero-width canvas lines are band spacers.
    const borders = page.items.filter((item: any) => item.type === 'vector' && item.item.type === 'line' && item.item.lineWidth > 0).map(({ item }: any) => item);
    return {
      lines,
      horizontal: unique(borders.filter((v: any) => v.y1 === v.y2).map((v: any) => v.y1)),
      vertical: unique(borders.filter((v: any) => v.x1 === v.x2).map((v: any) => v.x1)),
    };
  });
  const expected = {
    planned: plan.map((page: any) => ({
      headerHeight: page.headerHeight, footerHeight: page.footerHeight, bodyHeight: page.bodyHeight,
      usedHeight: page.usedHeight, units: page.units.length,
    })),
    pages,
  };
  writeFileSync(join(golden, file.replace(/\.json$/, '.expected.json')), `${JSON.stringify(expected, null, 1)}\n`);
  console.log(`${file}: planned ${plan.length}, printed ${pages.length}, lines ${pages.reduce((n: number, p: any) => n + p.lines.length, 0)}`);
}
