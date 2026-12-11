# Revisions when restoring background jobs

Run this case from the repository root with Node 22.23.4 and the built TypeScript workspace. Check the process list first and wait for any other comparison to finish. Run one command at a time with a two-minute limit. The recorder starts only isolated daemons and uses a loopback model provider.

```sh
node migration/session-cases/k46e/record.mjs record ts
node migration/session-cases/k46e/record.mjs compare ts
node migration/session-cases/k46e/record.mjs compare /path/to/release/felan-daemon
```

Recording runs the original twice before it writes a new file. If the file exists, it compares against it instead. The unchanged Rust release build first differs at `attachRevision`.

The original starts a running job and two jobs that finish, then the recorder stops that daemon. It changes one finished fixture job to a missing job with no terminal status. It clears pending model work and finish notices in the fixture so the restart measures process reconciliation. The follow-up stop request targets only the missing job and is rejected before any signal is sent.

The recording keeps process views, stop rejection, notifications and revisions. Revisions are relative to the stored ceiling before restart. The running job gains controllability on restore and takes a revision. The missing job already has the stored view, so it takes none.
