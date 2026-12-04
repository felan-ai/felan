#!/usr/bin/env node
'use strict';

const path = require('node:path');
const main = require('./package.json');
const { platform, arch } = process;
const name = `${main.name}-${platform}-${arch}`;

try {
  if (!Object.hasOwn(main.optionalDependencies, name)) {
    throw new Error(`Felan does not ship a binary for ${platform}/${arch}.`);
  }
  if (typeof process.execve !== 'function') {
    throw new Error('Felan needs Node.js 22.23.4 or newer to launch its binary.');
  }
  let manifest;
  try {
    manifest = require.resolve(`${name}/package.json`);
  } catch (error) {
    if (error.code !== 'MODULE_NOT_FOUND') throw error;
    throw new Error(`Missing ${name}. Reinstall ${main.name} with optional dependencies enabled.`);
  }
  if (require(manifest).version !== main.version) {
    throw new Error(`${name} must match ${main.name}@${main.version}. Reinstall ${main.name}.`);
  }
  const binary = path.join(path.dirname(manifest), 'bin', 'felan');
  process.execve(binary, [binary, ...process.argv.slice(2)], process.env);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
