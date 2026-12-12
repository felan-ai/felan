import { mkdirSync, writeFileSync } from 'node:fs';
import { delimiter, join } from 'node:path';

export function offlineEnvironment(root, { fixtureBins = [], path = '/usr/bin:/bin' } = {}) {
  const blocked = join(root, 'offline-bin');
  mkdirSync(blocked, { mode: 0o700 });
  for (const cli of ['claude', 'agy']) {
    writeFileSync(join(blocked, cli), '#!/bin/sh\nexit 127\n', { mode: 0o700, flag: 'wx' });
  }
  return { PATH: [...fixtureBins, blocked, path].filter(Boolean).join(delimiter), FELAN_DEPENDENCY_INSTALLS: 'deny' };
}

const commonEnvironment = ['PATH', 'HOME', 'TMPDIR', 'FELAN_AGENT_DIR', 'PI_CODING_AGENT_DIR', 'XDG_CONFIG_HOME',
  'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR', 'LANG', 'LC_ALL', 'TZ', 'SHELL', 'TERM', 'COLORTERM', 'CI',
  'PI_OFFLINE', 'PI_SKIP_VERSION_CHECK', 'FELAN_SKIP_VERSION_CHECK', 'FELAN_DAEMON_FIXTURE_HOST_IO'];

export function fixtureEnvironment(env, ...keys) {
  return {
    ...Object.fromEntries([...commonEnvironment, ...keys].filter(key => env[key] !== undefined).map(key => [key, env[key]])),
    FELAN_DEPENDENCY_INSTALLS: 'deny',
  };
}
