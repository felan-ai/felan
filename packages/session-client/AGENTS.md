# Session client

- Own session state, the stored-session reader, the port to Felan and its database adapter.
- Keep `src` compatible with Node and browsers. No imports from Node, the daemon, the TUI, Pi or `@felan-ai/felan`.
- When a stored change updates state differently, check `SNAPSHOT_RULES` in `packages/session-protocol` and the platform repository's database copy of the rules. Update the recorded streams with the rule change.
