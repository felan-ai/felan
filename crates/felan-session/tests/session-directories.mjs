import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, sep } from 'node:path';

const root = realpathSync(mkdtempSync('/tmp/felan-session-directories-'));
try {
  const agent = join(root, 'agent');
  Object.assign(process.env, { HOME: join(root, 'home'), FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent });
  const { SessionManager } = await import('../../../original/apps/daemon/node_modules/@earendil-works/pi-coding-agent/dist/core/session-manager.js');
  const relativePath = path => relative(root, path).split(sep).join('/');
  const encodedRoot = root.replace(/^[/\\]/, '').replace(/[/\\:]/g, '-');
  const rebaseDir = path => path.replace(`--${encodedRoot}-`, '--');
  const header = { type: 'session', version: 3, id: 'outside', timestamp: '2022-01-03T03:04:05.000Z', cwd: 'project/original' };
  const onDiskHeader = JSON.stringify({ ...header, cwd: join(root, header.cwd) }) + '\n';
  const message = { role: 'user', content: 'Keep this on the branch.', timestamp: 1641179046000 };
  const override = 'project/override';
  const opened = 'external/opened.jsonl';
  mkdirSync(join(root, 'external'));
  writeFileSync(join(root, opened), onDiskHeader);
  const explicitDefault = SessionManager.create(join(root, override)).getSessionDir();
  const cases = [
    ['header cwd', opened, undefined, undefined],
    ['cwd override', opened, undefined, override],
    ['explicit default', opened, explicitDefault, override],
    ['equivalent default path', opened, `${root}/external/../${relativePath(explicitDefault)}`, override],
    ['custom directory', opened, join(root, 'custom'), override],
    ['missing file', 'external/new/nested.jsonl', join(root, 'custom'), override],
  ].map(([name, path, dir, cwd]) => {
    const m = SessionManager.open(join(root, path), dir, cwd && join(root, cwd));
    const selected = m.getSessionDir();
    const result = {
      name, path, dir: dir ? rebaseDir(dir.slice(root.length + 1).split(sep).join('/')) : null, cwd: cwd ?? null,
      effectiveCwd: relativePath(m.getCwd()), openedFile: relativePath(m.getSessionFile()),
      sessionDir: rebaseDir(relativePath(selected)), usesDefault: m.usesDefaultSessionDir(),
      directoryOnOpen: existsSync(selected), fileOnOpen: existsSync(m.getSessionFile()),
    };
    m.appendModelChange('p', 'm');
    result.directoryAfterSetup = existsSync(selected);
    result.fileAfterSetup = existsSync(m.getSessionFile());
    const leaf = m.appendMessage(message);
    result.directoryAfterFirstMessage = existsSync(selected);
    result.fileAfterFirstMessage = existsSync(m.getSessionFile());
    const fork = m.createBranchedSession(leaf);
    result.forkDirectory = rebaseDir(relativePath(dirname(fork)));
    result.forkOnDisk = existsSync(fork);
    result.forkCwd = relativePath(m.getHeader().cwd);
    result.forkParent = relativePath(m.getHeader().parentSession);
    result.forkEntries = m.getEntries().map(entry => entry.type);
    if (existsSync(selected)) rmSync(selected, { recursive: true });
    writeFileSync(join(root, opened), onDiskHeader);
    return result;
  });
  const output = JSON.stringify({ header, message, cases }, null, 2) + '\n';
  const fixture = new URL('./fixtures/session-directories.json', import.meta.url);
  if (process.argv.includes('--write')) writeFileSync(fixture, output);
  else assert.equal(readFileSync(fixture, 'utf8'), output);
  console.log(`${cases.length} session directory cases`);
} finally {
  rmSync(root, { recursive: true, force: true });
}
