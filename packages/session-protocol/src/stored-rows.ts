import { Type, type Static } from 'typebox';
import { ProtocolValidationError } from './limits.js';
import { CounterSchema, JsonValueSchema, parseSchema, type JsonValue } from './schema.js';

export const StoredSequenceSchema = Type.Integer({ minimum: 1, maximum: Number.MAX_SAFE_INTEGER });
const UuidSchema = Type.String({ minLength: 36, maxLength: 36, pattern: '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' });
const StoredChangeSchema = Type.Unsafe<{ type: string; [key: string]: JsonValue }>(
  Type.Object({ type: Type.String() }, { additionalProperties: JsonValueSchema }),
);

export const ClientStoredRowSchema = Type.Object({
  schemaVersion: Type.Integer({ minimum: 1 }), session: UuidSchema, seq: StoredSequenceSchema,
  rev: CounterSchema, occurredAt: CounterSchema, change: StoredChangeSchema,
});
export type ClientStoredRow = Static<typeof ClientStoredRowSchema>;

export function parseClientStoredRow(value: unknown): ClientStoredRow {
  return parseSchema(ClientStoredRowSchema, value);
}

export function validateStoredRows(rows: readonly ClientStoredRow[], { session, allowGaps }: { session?: string; allowGaps?: boolean } = {}): void {
  const expected = session?.toLowerCase();
  let prior: number | undefined;
  for (const row of rows) {
    if (expected !== undefined && row.session.toLowerCase() !== expected) {
      throw new ProtocolValidationError('invalid_request', 'Stored row belongs to another session');
    }
    if (prior !== undefined) {
      if (row.seq <= prior) throw new ProtocolValidationError('invalid_request', 'Stored rows must ascend without duplicates');
      if (!allowGaps && row.seq !== prior + 1) throw new ProtocolValidationError('invalid_request', 'Stored rows have a gap');
    }
    prior = row.seq;
  }
}
