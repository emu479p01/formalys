// Development only: runs fixtures/scenarios.json on a real EmuFramework checkout
// and writes fixtures/emu-expected.json. The product never needs Node.
//   EMU=/path/to/emu-framework "$EMU/node_modules/.bin/tsx" tests/oracle/emu.mts
import { readFileSync, writeFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const emu = process.env.EMU;
if (!emu) throw new Error('Set EMU to an EmuFramework checkout');
const { Kernel, orderScriptsForExecution } = await import(join(emu, 'packages/core/src/index.ts'));

const fixtures = join(dirname(fileURLToPath(import.meta.url)), '../fixtures');
const { verbatim, scenarios } = JSON.parse(readFileSync(join(fixtures, 'scenarios.json'), 'utf8'));
for (const { file, code } of verbatim) {
  const source = readFileSync(join(emu, file), 'utf8').replaceAll('\\n', '\n');
  if (!source.includes(code)) throw new Error(`Not in ${file}: ${code}`);
}

const services = {
  http: { request: async (input: { url: string }) => ({ status: 200, ok: true, headers: {}, text: '', json: { url: input.url } }) },
  email: { send: async () => ({ messageId: 'message-1', accepted: [], rejected: [] }) },
};
const user = 'tester';
const strip = ({ createdAt, modifiedAt, sys_createdAt, sys_modifiedAt, ...rest }: Record<string, unknown>) => rest;

async function run(scenario: any) {
  for (const key of ['__trace', '__scriptOrder']) delete (globalThis as any)[key];
  const kernel = new Kernel();
  const layers = new Map(scenario.artifacts[0].models.map((m: any) => [m.name, m.layer]));
  const errors = kernel.applyWebArtifacts(
    scenario.artifacts.map((a: any) => (a.kind === 'app' ? a : { ...a, layer: layers.get(a.model) })),
  );
  const load = errors.map((e: any) => ({ kind: e.kind, name: e.name }));
  const unexpected = errors.filter((e: any) => !['script', 'function'].includes(e.kind));
  if (unexpected.length) throw new Error(`${scenario.name}: ${JSON.stringify(unexpected)}`);
  // Load errors must be asserted by the scenario, never dropped.
  if (load.length && !scenario.steps.some((s: any) => s.op === 'load')) throw new Error(`${scenario.name}: ${JSON.stringify(errors)}`);
  const context = () => kernel.context({ user });
  let lastId = 0;
  const steps = [];
  for (const step of scenario.steps) {
    try {
      const ctx = context();
      let value: unknown;
      if (step.op === 'load') value = load;
      else if (step.op === 'count') value = ctx.select(step.table).count();
      else if (step.op === 'insert') {
        value = ctx.tts(() => {
          const rec = ctx.newRecord(step.table);
          rec.setMany(step.values);
          rec.insert();
          lastId = rec.id!;
          return strip(rec.toObject());
        });
      } else if (step.op === 'update') {
        const rec = ctx.find(step.table, step.id)!;
        rec.setMany(step.values);
        rec.update();
        value = strip(rec.toObject());
      } else if (step.op === 'delete' || step.op === 'deleteLast') {
        ctx.find(step.table, step.op === 'delete' ? step.id : lastId)!.delete();
        value = null;
      } else {
        const handler = kernel.actions.get(step.name);
        if (!handler) throw new Error(`Unknown action '${step.name}'`);
        value = kernel.actionModes.get(step.name) === 'async'
          ? await handler(ctx, step.args, services as any)
          : ctx.tts(() => handler(ctx, step.args, services as any));
      }
      steps.push({ ok: value === undefined ? null : JSON.parse(JSON.stringify(value)) });
    } catch (error) {
      steps.push({ error: (error as Error).message });
    }
  }
  kernel.close();
  return { name: scenario.name, steps };
}

const results = [];
for (const scenario of scenarios) results.push(await run(scenario));
const commit = execFileSync('git', ['-C', emu, 'rev-parse', 'HEAD']).toString().trim();
writeFileSync(join(fixtures, 'emu-expected.json'), JSON.stringify({ emuCommit: commit, node: process.version, scenarios: results }, null, 1) + '\n');
console.log(`${results.length} scenarios from Emu ${commit}`);
