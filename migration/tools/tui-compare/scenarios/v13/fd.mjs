import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2);
const base = args[args.indexOf('--base-directory') + 1];
const shallow = args.includes('--max-depth');
const fullPath = args.includes('--full-path');
const query = args.includes('--') ? args[args.indexOf('--') + 1] : '';
const pattern = new RegExp(query, /[A-Z]/.test(query) ? '' : 'i');
const ignored = readFileSync('.fdignore', 'utf8').trim();
const paths = [];

function visit(prefix = '') {
  for (const entry of readdirSync(join(base, prefix), { withFileTypes: true })) {
    if (entry.name === '.git' || entry.name === ignored) continue;
    if (!entry.isFile() && !entry.isDirectory()) continue;
    const path = prefix + entry.name;
    const directory = entry.isDirectory();
    if (pattern.test(fullPath ? join(base, path) : entry.name)) paths.push(path + (directory ? '/' : ''));
    if (directory && !shallow) visit(`${path}/`);
  }
}

visit();
console.log(paths.sort().join('\n'));
