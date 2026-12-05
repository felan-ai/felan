import { readFileSync } from 'node:fs';
import { compare } from './report.mjs';

const files = process.argv.slice(2);
if (files.length !== 2) throw new Error('Usage: node migration/tools/perf-compare/compare.mjs before.json after.json');
console.log(compare(...files.map((file) => JSON.parse(readFileSync(file, 'utf8')))).trimEnd());
