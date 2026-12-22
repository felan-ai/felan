import type { ClientCapabilities } from '@agentclientprotocol/sdk/unstable';
import { describe, expect, it } from 'vitest';
import { readClientSupport } from '../src/acp/client-support.js';

describe('readClientSupport', () => {
  it.each<ClientCapabilities>([
    {},
    { elicitation: {}, session: {} },
    { elicitation: null, session: null, plan: null, subagents: null },
    { elicitation: { form: null }, session: { compaction: null, notices: null } },
  ])('does not enable omitted or null capabilities (%j)', capabilities => {
    expect(readClientSupport(capabilities)).toEqual({ forms: false, plan: false, compaction: false, notices: false, subagents: false });
  });

  it('enables each capability advertised as an empty object', () => {
    expect(readClientSupport({ elicitation: { form: {} }, plan: {}, session: { compaction: {}, notices: {} }, subagents: {} }))
      .toEqual({ forms: true, plan: true, compaction: true, notices: true, subagents: true });
  });
});
