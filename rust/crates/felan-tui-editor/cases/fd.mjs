#!/usr/bin/env node
import { readdirSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2);
const root = args[args.indexOf('--base-directory') + 1];
const shallow = args.includes('--max-depth');
const fullPath = args.includes('--full-path');
const optionsEnd = args.lastIndexOf('--');
const afterOptions = (optionsEnd >= 0 ? optionsEnd : args.lastIndexOf(shallow ? '1' : '.git/**')) + 1;
const pattern = args.slice(afterOptions).find((arg) => arg !== '--full-path');
const filter = new RegExp(pattern ?? '', 'i');

function walk(dir, base = '') {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = `${base}${entry.name}${entry.isDirectory() ? '/' : ''}`;
    if (filter.test(fullPath ? path : entry.name)) process.stdout.write(`${path}\n`);
    if (entry.isDirectory() && !shallow) walk(join(dir, entry.name), path);
  }
}

walk(root);
