# Foreground daemon host configuration cases

Run from the worktree root with Node.js 22.23.4 and the built TypeScript application.

```sh
node migration/cli-cases/host-config-file/record.mjs record
node migration/cli-cases/host-config-file/record.mjs check
node migration/cli-cases/host-config-file/record.mjs check /absolute/path/to/felan-daemon
```

Use a non-root account so the unreadable file produces `EACCES`. The recorder starts each foreground daemon in a new private directory with installs denied. It sends `SIGTERM` after readiness and waits for the child to exit. It compares process output and exit status, replacing only the daemon version in foreground status lines. The reference keeps the original loader's private error separately because both foreground entry points report only the public startup error.

Rust rejects group- or world-writable configuration outside the private agent directory. The two comparison cases for this rule cover an external file and a symlink inside the agent directory that points to the external file. The recorder reports both differences. A writable regular file inside the private directory is accepted by both daemons.
