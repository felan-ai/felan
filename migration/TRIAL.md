# Run the Rust trial beside Felan

The trial is a separate installation of Felan on macOS and Linux. It uses the same home directory, working directory and temporary directory as your shell. `FELAN_RUST_TRIAL_HOME` selects the directory for Felan's own files. It must be an absolute path that you own. It cannot be writable by group or others. Felan creates it with mode `0700` if it does not exist. Use a short path so `runtime/ipc.sock` fits in a Unix socket address.

## Build and install

Run this from the Rust checkout. It installs a second binary and leaves the existing `felan` on your `PATH` alone.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/t1
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo build --release -p felan-cli --bin felan
install -d "$HOME/.local/bin" "$HOME/.local/libexec/felan-rs"
install -m 755 "$CARGO_TARGET_DIR/release/felan" "$HOME/.local/libexec/felan-rs/felan"
```

Save this as `$HOME/.local/bin/felan-rs`, set its mode to `0755`, and put `$HOME/.local/bin` on your `PATH` if needed:

```sh
#!/bin/sh
unset FELAN_AGENT_DIR PI_CODING_AGENT_DIR
export FELAN_RUST_TRIAL_HOME="$HOME/.felan-rust-trial"
exec "$HOME/.local/libexec/felan-rs/felan" "$@"
```

The `unset` line keeps a relocated production agent directory out of the trial when the wrapper is started from a shell that has those variables, for example a shell tool inside a Felan session.

Run `felan-rs login` to configure a model provider in the trial. It uses the same terminal setup as `felan acp login`. Then change to your project and run `felan-rs`. The client starts its own copy of the daemon. Use `felan-rs daemon status` and `felan-rs daemon stop` for this daemon. Run the wrapper for all trial commands so the target does not depend on which shell you opened.

In the trial, the Powerline version segment in the status bar reads `Felan RS <version>` and the startup header shows `◉  Felan Code RS v<version>`. An explicit `--daemon-runtime` keeps the standard labels, even if `FELAN_RUST_TRIAL_HOME` is set.

The Rust binary still refuses the production target. An explicit `--daemon-runtime` selects the existing temporary fixture mode instead of the trial. The TypeScript client uses `FELAN_AGENT_DIR` to relocate its agent directory. The trial uses that same layout but selects it only through `FELAN_RUST_TRIAL_HOME`. Do not reuse a directory a production installation selected through `FELAN_AGENT_DIR`.

## What the two installations share

- The trial has its own `auth.json`, `models.json`, settings, themes, sessions, daemon database, logs, tasks, memory, extension storage and other files normally under `~/.felan`. Its socket and daemon ownership files live under `runtime/` in the trial home. The trial does not use a production `.felan` directory or the production socket. You cannot put `--session-dir` outside the trial home. Start the session in a project directory rather than the account's home directory, where project `.felan` lookup would reach the production installation.
- On macOS the trial uses a separate Keychain service name for each credential namespace. The name starts with `felan.rust-trial-`, includes a hash of the canonical trial path, and has a colon before the credential namespace. Moving the trial changes this name. Signing in to a model provider can also write to the trial's `auth.json`. Linux has the same existing limitation as the Rust fixture build: it does not provide a native backend for daemon secret storage.
- Both can see the same repository files and local changes, project `.felan` and `.agents` files, user `.agents` agents and skills, Git configuration and credentials, SSH configuration, agents and keys, shell configuration and history, installed tools and `PATH`, and the account's temporary directory. Environment variables, including provider credentials and proxy settings, are inherited. Browser profiles and external tools still use their own configuration and account data when you ask Felan to run them. The trial is a separate Felan installation, not an operating system sandbox.

## Read copies of existing sessions

Copy transcript files, not a live database or the whole Felan directory. First stop the trial. Choose transcripts that are no longer being written. The command below copies regular `.jsonl` files from the default production session directory without changing the source or overwriting trial transcripts. Substitute the account's actual production agent directory if it is relocated.

```sh
felan-rs daemon stop
trial="$HOME/.felan-rust-trial"
install -d -m 700 "$trial" "$trial/sessions"
rsync -r --ignore-existing --include='*/' --include='*.jsonl' --exclude='*' \
  "$HOME/.felan/sessions/" "$trial/sessions/"
```

Run `felan-rs --resume` in the original project, or `felan-rs --session <id>` with the session ID in the transcript header. Felan opens the copy. Do not copy symlinks, `auth.json`, `.env`, the control database, locks, sockets or daemon state. A transcript copy does not bring its extension state, attachments or credentials.

## Remove the trial

Run `felan-rs daemon stop`. Back up any trial transcripts you want to keep. Remove the `felan-rs` wrapper, the installed Rust binary and the trial directory named in your wrapper. On macOS, use Keychain Access to remove entries for this trial's `felan.rust-trial-<hash>:<namespace>` services. Leave `felan.<namespace>` entries alone. Do not remove the production installation or its directory.
