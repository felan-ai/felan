import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { stage, tmp } from '../../fixture.mjs';

const output = new URL('../../../../../crates/felan-tui-screen/src/terminal/write-log.original.hex', import.meta.url);
const root = mkdtempSync(join(tmp, 'felan-write-log-'));
let build;
try {
  build = stage();
  const profile = join(root, 'isolated.sb');
  writeFileSync(profile, `${readFileSync(build.profile, 'utf8')}\n(deny network*)\n`);
  mkdirSync(join(root, 'home'));
  mkdirSync(join(root, 'agent'));
  mkdirSync(join(root, 'logs'));
  let expected;
  for (const pathname of ['client.log', 'logs', 'missing/client.log', '']) {
    const env = { ...Object.fromEntries(['HOME', 'FELAN_AGENT_DIR', 'PI_CODING_AGENT_DIR'].map((key, index) => [key, join(root, index === 0 ? 'home' : 'agent')])),
      TMPDIR: root, TZ: 'America/New_York', PI_PROGRAM_STATUS: '0', PI_TUI_WRITE_LOG: pathname };
    if (pathname === 'client.log') writeFileSync(join(root, pathname), 'previous bytes\n');
    const module = join(build.directory, 'apps/felan/node_modules/@earendil-works/pi-tui/dist/terminal.js');
    const script = `
      import { renameSync, writeFileSync } from 'node:fs';
      import { ProcessTerminal } from ${JSON.stringify(module)};
      const terminal = new ProcessTerminal();
      terminal.start(() => {}, () => {});
      terminal.hideCursor();
      terminal.setTitle('fixture title');
      terminal.setProgress(true);
      terminal.write('first\\n');
      terminal.moveBy(3);
      terminal.moveBy(-2);
      terminal.clearLine();
      terminal.clearFromCursor();
      terminal.clearScreen();
      if (process.env.PI_TUI_WRITE_LOG === 'client.log') {
        writeFileSync('second.log', 'replacement bytes\\n');
        renameSync('second.log', 'client.log');
      }
      terminal.write('\\x1b[32mblue ✓\\x1b[0m');
      terminal.showCursor();
      terminal.setProgress(false);
      terminal.stop();
    `;
    const run = execFileSync('/usr/bin/sandbox-exec', ['-f', profile, build.node, '--input-type=module', '--eval', script],
      { cwd: root, env, timeout: 8000 });
    assert(run.includes('first\n') && run.includes('blue ✓'));
    if (pathname === 'logs') {
      const [file, ...others] = readdirSync(join(root, pathname));
      assert.equal(others.length, 0);
      assert.match(file, /^tui-\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2}-\d+\.log$/);
      expected = readFileSync(join(root, pathname, file));
    } else if (pathname === 'client.log') {
      assert(readFileSync(join(root, pathname), 'utf8').startsWith('replacement bytes\n'));
    } else if (pathname) assert(!existsSync(join(root, 'missing')));
  }
  writeFileSync(output, expected.toString('hex') + '\n');
  console.log(`Recorded 1 terminal log with ${expected.length} bytes`);
} finally {
  build?.remove();
  rmSync(root, { recursive: true });
}
