# Packaged host startup setup

Run from the worktree root with Node.js 22.23.4 and the built TypeScript application.

```sh
node migration/session-cases/scenarios-packaged/setup-startup/record.mjs record
node migration/session-cases/scenarios-packaged/setup-startup/record.mjs check
node migration/session-cases/scenarios-packaged/setup-startup/record.mjs check /absolute/path/to/felan-daemon
```

Each policy gets a fresh private runtime and a fake `curl` that cannot download anything. The `allow` case keeps that command blocked while a client connects and reads setup status. It then releases the command and reads the reported failure. The `ask` and `deny` cases check that no installer ran.
