# Processes across eviction

Run the recorder from the repository root on macOS with Node 22.23.4. Use the existing TypeScript build and a release build of `felan-daemon`. Check `ps` for other migration comparisons and wait for them before running these commands. Give each command an external time limit of 90 seconds.

```sh
node migration/session-cases/pf3i/record.mjs compare ts
node migration/session-cases/pf3i/record.mjs compare /absolute/path/to/release/felan-daemon 1
node migration/session-cases/pf3i/record.mjs compare /absolute/path/to/release/felan-daemon 4
```

`record ts` writes a new reference only if two TypeScript captures agree. Each capture starts a daemon with a fresh isolated runtime, a loopback model, and two real detached shell jobs. FIFOs control when the jobs finish. Nine more roots trigger the Rust daemon's detached limit. Both daemons keep the two original roots warm while their jobs are running.

The recorder finishes one job, waits for its notice to settle, and checks that the Rust daemon evicts that root before reopening it. It reattaches to the other root while its job is still running. It compares process list fields, two pages of output and the notices in history. It replaces the generated process ID in the notice with a check that it names the same process the client listed.
