import { Type } from 'typebox';
import { PROTOCOL_VERSION } from './limits.js';
import { CounterSchema, text } from './schema.js';

const UuidSchema = Type.String({ pattern: '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' });

export const HostTokenRequestSchema = Type.Object({
  installId: UuidSchema, name: text(128, 1), daemonVersion: text(128, 1),
  protocol: Type.Literal(PROTOCOL_VERSION), rowSchemaVersion: CounterSchema,
});
