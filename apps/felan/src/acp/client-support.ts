import type { ClientCapabilities } from '@agentclientprotocol/sdk/unstable';

export interface AcpClientSupport {
  readonly forms: boolean;
  readonly plan: boolean;
  readonly compaction: boolean;
  readonly notices: boolean;
  readonly subagents: boolean;
}

export function readClientSupport(capabilities: ClientCapabilities): AcpClientSupport {
  return {
    forms: capabilities.elicitation?.form != null,
    plan: capabilities.plan != null,
    compaction: capabilities.session?.compaction != null,
    notices: capabilities.session?.notices != null,
    subagents: capabilities.subagents != null,
  };
}
