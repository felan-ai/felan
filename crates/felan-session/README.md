# Pi transcripts

`Transcript` is the Rust `SessionManager`. Pass a working directory and a session directory to `create`, or pass the file path and agent directory to `open`. The file can be outside the default session directory. New files go to the effective cwd's default directory unless `open_with` receives a custom directory. Opening an existing file can migrate it or repair a missing final newline. The first user or assistant message creates a new file. Setup entries alone stay in memory.

Use the `append_*` methods to add entries. `branch` moves the active leaf without writing. `create_branched_session` extracts a single path and restores its resolved labels. `fork_from` copies every branch into another project. `build_session_projection` keeps each model message with its source entry. `build_session_context` returns the messages and model settings without the entries.

`SessionEntry` and `FileEntry` retain ordered JSON so extension data and fields unknown to this version survive a rewrite. Tree nodes, projected entries, session metadata and model context have Rust types. `Sources` supplies session IDs, entry UUIDs and the clock. `Leaf::Last` and `Leaf::Root` distinguish Pi's omitted leaf argument from an explicit null.

## Reference cases

Run `node crates/felan-session/tests/generate.mjs` at the repository root with Node 22.23.4 and the built Pi 1.10.0 dependencies in `original/` to record new fixtures. The generator uses Pi's session manager directly in a temporary directory. It does not start Felan. A fixed clock and seeded random bytes keep session and entry IDs and timestamps reproducible.

Run `node crates/felan-session/tests/session-directories.mjs` to check the directory cases against Pi. Add `--write` to record them again.

The generated fixtures retain the temporary directory in absolute source and parent-session paths. The recorder runner declares only that directory prefix as a value of the run. The directory-selection recorder already records paths relative to its fixture root.

`cargo test -p felan-session` uses the recorded files without Node. It compares JSONL bytes, tree nodes, context and the source of each projected message. The full-history fork records an absolute parent path. Its byte comparison uses that recorded path with the recorded input entries. A separate test forks a real file and checks the path that the caller supplied.
