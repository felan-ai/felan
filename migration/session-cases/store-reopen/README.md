# Missing store roots and closed sessions

Run these commands from the repository root with Node 22. Use a non-root
account so an unreadable transcript fails to open. Use the built TypeScript
workspace and a release build of `felan-daemon`.

```sh
node migration/session-cases/store-reopen/run.mjs compare --daemon ts
node migration/session-cases/store-reopen/run.mjs compare --daemon-cmd /path/to/felan-daemon
```

To regenerate `reference.json`, move the old recording aside and pass `record`
to `run.mjs`. Check it against a second TypeScript run before comparing Rust.

The runner creates a fresh directory under `/tmp` each time. It compares the
`sessions` table and the roots file before a restart, after a restart without
attachment, and after an attachment attempt. The two production cases call the
original ownership and control store startup code in a private coordinator.
They do not start a production daemon or connect to a production socket. Only
the five isolated cases start daemons and compare wire replies against Rust.

The reopen cases capture replies from a separate listing client before and
after the attachment attempt. An SQLite trigger records each committed state
or residency change between the two replies. It does not record SQLite's
reserved revision ceiling as if it were the live revision. The replies carry
the live revision.

The `reopen-failed` case also checks the listing preview after the transcript
becomes unreadable. The original keeps its cached preview. Rust drops the
preview, so the full comparison reports that difference. The
`reopen-failed-no-preview` case checks the full replies when neither daemon
has a preview to return.
