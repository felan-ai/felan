#!/usr/bin/env node
import { readdirSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2);
const root = args[args.indexOf('--base-directory') + 1];
let tail = args.slice(args.indexOf('.git/**') + 1);
const shallow = tail[0] === '--max-depth';
if (shallow) tail = tail.slice(2);
const fullPath = tail[0] === '--full-path';
const query = fullPath ? tail.slice(1) : tail;
if (query.length && (query.length !== 2 || query[0] !== '--' || !query[1])) {
  process.stderr.write(`Expected -- before fd pattern: ${JSON.stringify(args)}\n`);
  process.exit(1);
}
const pattern = query[1];
const filter = new RegExp(pattern ?? '', 'i');

function walk(dir, base = '') {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = `${base}${entry.name}${entry.isDirectory() ? '/' : ''}`;
    if (filter.test(fullPath ? path : entry.name)) process.stdout.write(`${path.startsWith('-') ? './' : ''}${path}\n`);
    if (entry.isDirectory() && !shallow) walk(join(dir, entry.name), path);
  }
}

walk(root);
