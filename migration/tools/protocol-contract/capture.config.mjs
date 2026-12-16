import { fileURLToPath } from 'node:url';
import { functions, protocol } from './reference.mjs';

const here = import.meta.dirname;
const root = fileURLToPath(new URL('../../../original/packages/session-protocol/', import.meta.url));
if (!process.env.FELAN_PROTOCOL_CAPTURE) throw new Error('Run export.mjs to set up capture');
export default {
  root,
  cacheDir: `${process.env.FELAN_PROTOCOL_CAPTURE}/vite`,
  plugins: [{
    name: 'capture-protocol-entry', enforce: 'pre',
    resolveId(id, importer) {
      if (id === '../src/index.js' && importer?.startsWith(`${root}test/`)) return '\0capture-protocol-entry';
    },
    load(id) {
      if (id !== '\0capture-protocol-entry') return;
      return [`import {protocol} from ${JSON.stringify(`${here}/reference.mjs`)};`,
        ...Object.keys(protocol).map(name => `export const ${name} = ${functions.includes(name) ? `globalThis.protocolCapture.wrap('${name}', protocol.${name})` : `protocol.${name}`};`)].join('\n');
    },
  }],
  test: { include: ['test/**/*.test.ts'], setupFiles: [`${here}/capture.setup.mjs`], cache: false, maxWorkers: 1 },
};
