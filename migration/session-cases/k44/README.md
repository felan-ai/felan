# Session start with local settings

Run from the worktree root with Node 22.23.4, the existing TypeScript build and a release build of `felan-daemon`. Run one comparison at a time. The recorder creates an isolated runtime under `/tmp` and uses a scripted loopback provider. It does not open an existing store or use real credentials.

```sh
node migration/session-cases/k44/record.mjs compare ts
node migration/session-cases/k44/record.mjs compare /path/to/release/felan-daemon
node migration/session-cases/k44/record.mjs record ts codemode-child
```

Pass one or more names without `.json` to select cases. Without names, `compare` checks every recorded case. `record ts` captures each selected case twice with the original and refuses to replace a reference. `capture` prints the results without reading or writing reference files. Without names, it runs every settings stage against a stored root, a stored child and an unregistered transcript.

The recorder uses the packaged host and 4,096 generated messages. It opens the registered sessions with the original and stops the daemon before measuring another attach. For the unregistered transcript it passes the transcript directory to `attach` and checks that there is no control-store row before starting the daemon. The warning fixtures first attach to a separate root in the same project so memory recovery can finish before the measured attach.

Each reference keeps the transcript size, the snapshot revision change, the presentation items in order and the notifications through 500 ms of quiet. The recorder replaces fixture paths, opaque UI identifiers and the exact codemode documentation path with placeholders. The extension fixture uses a no-op JavaScript file. The recorder does not install packages or use a live model.

`default-root-after-child`, `codemode-root-after-child` and `warning-root-after-child` first attach and detach a stored child. They attach to its root in the same daemon, before the idle cutoff. These cases also keep the rest of the root snapshot. They record the first history page's entry count and SHA-256 digest, mark opaque cursors, and identify any generated branch entry by its position in the transcript. The warning case uses the declared `llama-command-source` difference for the command's source path.
