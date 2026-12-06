# Claude Code memory workers on the packaged host

Run this comparison from the repository root with Node.js 22.23.4 and the built TypeScript application. Wait for any session, CLI, ACP or TUI comparison to finish first. The runner uses the session comparison's fixed fixture directory.

```sh
node migration/session-cases/scenarios-packaged/claude-code-worker/record.mjs
node migration/session-cases/scenarios-packaged/claude-code-worker/record.mjs --daemon-cmd=/tmp/felan-rust-target/x19/release/felan-daemon
```

The first command checks the TypeScript daemon against the recorded observations. The second checks a Rust release daemon. The fixtures use a fake managed SDK and a loopback model server. They do not use Claude Code or real credentials.

`activated` runs `/memory run` after a parent prompt records a checkpoint. It checks the SDK request's working directory, instructions and tools. The SDK asks the worker to write the memory summary and records the tool result on the same query. The runner waits for the worker query to close and, on Rust, for its helper process to exit before sending the parent's next prompt. The parent must continue on its original SDK query. `unactivated` runs the worker using a scripted model with no managed SDK installed.

To record a case, pass `--only=activated --write` or `--only=unactivated --write` to the first command. The recorder runs TypeScript twice and writes a new reference only if both runs agree. Move an old reference aside before recording again. Keep it until the check passes. To print a capture without writing a reference, use `--inspect`.
