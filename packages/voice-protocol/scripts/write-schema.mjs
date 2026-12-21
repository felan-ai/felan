import { writeFile } from 'node:fs/promises';
import { VOICE_PROTOCOL_SCHEMAS } from '../dist/index.js';

await writeFile(new URL('../dist/voice-protocol.schema.json', import.meta.url), `${JSON.stringify(VOICE_PROTOCOL_SCHEMAS, null, 2)}\n`);
await writeFile(new URL('../dist/voice-protocol.schema.d.ts', import.meta.url), "declare const schemas: typeof import('./schemas.js').VOICE_PROTOCOL_SCHEMAS;\nexport default schemas;\n");
