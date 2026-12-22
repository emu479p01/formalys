// Development only: writes fixtures/name-order.json, artifact-style names in
// Node's `localeCompare` order, which Emu uses to order scripts.
//   node tests/oracle/names.mjs
import { writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

let seed = 7;
const random = (n) => (seed = (seed * 48271) % 2147483647) % n;
const alphabet = 'aAbBxXzZ019_-.';
const names = new Set(['A', 'a', 'A_b', 'Ab', 'ab', 'aB', 'A1', 'A-1', 'A.1']);
while (names.size < 600) names.add(Array.from({ length: 1 + random(5) }, () => alphabet[random(alphabet.length)]).join(''));
const sorted = [...names].sort((a, b) => a.localeCompare(b));
writeFileSync(join(dirname(fileURLToPath(import.meta.url)), '../fixtures/name-order.json'), JSON.stringify(sorted) + '\n');
console.log(`${sorted.length} names, Node ${process.version}`);
