# Reads from restored sessions

Run these cases from the repository root with Node 22.23.4 and the built TypeScript workspace. The recorder uses the session comparison's fixed runtime directory under `/tmp`. Run it one command at a time and only when no other comparison is running. It creates its own home, agent directory, and store and starts only isolated daemons.

```sh
node migration/session-cases/restored-reads/record.mjs record ts
node migration/session-cases/restored-reads/record.mjs compare ts
node migration/session-cases/restored-reads/record.mjs compare /path/to/release/felan-daemon
```

Pass `tree-and-history` or `restored-processes` as the last argument to run one case. Recording runs the original twice before it writes a new file. If the file exists, it compares against it instead of overwriting it.

The tree case opens an existing transcript. It holds a foreground command open so the session revision advances without changing the branch. It checks the original tree and history cursors, then reads all tree pages with a fresh cursor.

The process case starts jobs on the TypeScript daemon before killing it, then starts the selected daemon against that fixture store. It lists every resource, checks the list order, and reads each resource through the output offset in the list. It reads once even if the offset is zero, as the store comparison does. The recording uses commands and creator roles to identify resources because resource and session IDs differ between runs.

The TypeScript daemon verifies the running detached job when it restores the root. Until Rust does the same, this case reports a state and controllability difference even when the output bytes match.
