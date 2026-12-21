import { statSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const packageJson = createRequire(import.meta.url)('../package.json') as { version: string };

export const VOICE_APP_VERSION = packageJson.version;
// Packed npm files share an mtime; the version distinguishes installs and the mtime distinguishes local rebuilds.
export const VOICE_BUILD = `${VOICE_APP_VERSION}+${Math.trunc(statSync(fileURLToPath(import.meta.url)).mtimeMs)}`;
