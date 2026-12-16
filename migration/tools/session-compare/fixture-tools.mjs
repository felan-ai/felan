import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** Validates a scenario's tools map and returns each executable's name and script. */
export function fixtureScripts(tools) {
  assert(tools && typeof tools === 'object' && !Array.isArray(tools), 'Expected a tools map');
  return Object.entries(tools).map(([name, spec]) => {
    assert(/^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(name), 'Invalid fixture executable name');
    if (typeof spec === 'string') {
      assert(/^\d+\.\d+\.\d+$/.test(spec), 'Invalid fixture version');
      return [name, `[ "$#" -eq 1 ] && [ "$1" = --version ] || exit 1\nprintf '%s\\n' '${name} ${spec}'`];
    }
    assert(spec && Object.keys(spec).length === 1, 'Expected one fixture tool setting');
    if (typeof spec.fixture === 'string') {
      assert(/^[a-z0-9][a-z0-9-]*\.sh$/.test(spec.fixture), 'Invalid fixture script name');
      return [name, readFileSync(new URL(`../../session-cases/fixtures/${spec.fixture}`, import.meta.url), 'utf8')];
    }
    assert(typeof spec.script === 'string' && !spec.script.includes('\0'), 'Invalid fixture script');
    return [name, spec.script];
  });
}

export function fixtureTools(bin, tools, scripts = fixtureScripts(tools)) {
  mkdirSync(bin, { mode: 0o700 });
  for (const [name, script] of scripts) {
    const file = join(bin, name);
    writeFileSync(file, `#!/bin/sh\n${script}\n`, { flag: 'wx', mode: 0o700 });
    // macOS examines a new executable at its first start, which can take seconds on a busy machine. A daemon gives a
    // probe five seconds and remembers a tool that did not answer as missing. A stand-in that only prints its version
    // has no effect when it runs, so it runs once here. A stand-in with a script may count or record its calls.
    if (typeof tools[name] === 'string') spawnSync(file, ['--version'], { stdio: 'ignore', timeout: 60000 });
  }
}
