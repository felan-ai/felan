# Run every gate on one commit

`run.sh` is the final verification of the port (gate M7 in [MAP.md](../../MAP.md)). It builds the `felan` binary and the `felan-daemon` binary from the current commit and runs every check with them, one after the other. It needs macOS, Node 22.23.4, the built TypeScript workspace, tmux and Docker. It never touches the production daemon: every tool it calls uses an isolated runtime directory under `/tmp`.

```sh
migration/tools/verify/run.sh > /tmp/felan-verify.log 2>&1
```

A full run takes about two hours. Start it on a clean worktree and a quiet machine, and do not edit or commit until the `linux` stage has printed its snapshot digest, because that stage copies the worktree. The summary goes to standard output and each stage writes its logs to `FELAN_VERIFY_OUT`, by default `/tmp/felan-verify`.

| Stage | What it runs |
| --- | --- |
| `build` | Release build of `felan-cli` and `felan-daemon-bin`, and the libraries both binaries link |
| `perf` | `tools/perf-compare` and `tools/client-perf`, first, while the machine is quiet. Results under each tool's `results/verify` |
| `static` | Format, lint with warnings denied and tests for the workspace, then lint and tests again with the `migration` feature, which runs the original under Node |
| `tools` | The tests of every comparison tool, the three live process tests on both daemons, and a count of the tracked files that name the home directory or the machine |
| `session` | All session recordings on fourteen hosts, on the Rust daemon and on the TypeScript daemon |
| `extra` | The cases a catalog cannot express, each with a runner of its own: the session directory, paging of the execution list, the capped bash wait, Antigravity and the Claude Code worker with stub programs, the restart cases of the command line and the terminal client, the launch message and the client log of the terminal client, and history paging over ACP and in the terminal client Also the flows recorded under `migration/session-cases` with a recorder of their own, on both daemons: restored and reopened sessions, crash recovery, the tools of a restored child, memory runs, the start of a stored session, pending completions, files a daemon leaves, and a root with its subagent |
| `cli`, `acp` | The command-line cases and the ACP exchanges with the Rust client on both daemons |
| `tmux` | The three tmux catalogs with the Rust client on the TypeScript daemon, and again with the Rust client starting the daemon from its own executable |
| `package` | Build, library check, pack and offline install of the package for this machine |
| `linux` | `tools/linux-check/run.sh all` |

The branch is public, so a recording must not name the home directory or the machine it was made on. Ten tracked files name the home directory and are known: `migration/session-cases/normalization.json` (`legacyCheckout`, which recorded digests hash), six llama.cpp recordings under `reference-k16`, two transcripts under `reference-k7` with a stack trace, and `docs/shared-session-daemon/remote-connector.md`. The `tools` stage prints the count. If it is above ten, find the new files with `git grep -l -e "$HOME" -e "$(scutil --get LocalHostName)" -e "Mac\.localdomain"` and remove the path before pushing. Do not use `hostname -s` for this: it changes with the network and is `Mac` when the machine is offline, which matches hundreds of lines: the session recorder leaves the checkout out of `fixture.json` when it is the legacy one and stores platform requests under the host name `felan-host.test`.

The script ends with exit code 1 when a check failed, and its last line names each of them. Read the summary all the same: a count such as `matched 210` is not a check of its own.

`STAGES="session cli"` runs a subset. Every stage but `build` needs the binaries of a `build` stage from the same commit and stops if they are from another.

The `linux` stage ends with exit code 1 while two recordings of the `packaged` host hold a token count that depends on the length of the temporary path. Read its `Linux pair` lines: they compare the two daemons with each other.
