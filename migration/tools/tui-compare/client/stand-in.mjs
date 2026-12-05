import assert from 'node:assert/strict';
import { accessSync, constants } from 'node:fs';
import { registerHooks } from 'node:module';
import { isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';

const daemon = process.env.FELAN_DAEMON_COMMAND;
assert(daemon && isAbsolute(daemon), 'Stand-in requires FELAN_DAEMON_COMMAND');
accessSync(daemon, constants.X_OK);
const tsDaemon = new URL('./ts-daemon.mjs', import.meta.url);
if (daemon === fileURLToPath(tsDaemon)) {
  registerHooks({ resolve(specifier, context, next) {
    if (specifier === '@felan-ai/felan/daemon-host') return { url: tsDaemon.href, shortCircuit: true };
    return next(specifier, context);
  } });
} else {
  process.env.FELAN_TUI_RUST_DAEMON = daemon;
  await import('../rust-daemon/register.mjs');
}
