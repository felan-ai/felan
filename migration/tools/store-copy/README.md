# Compare a production store copy

Run this on a Mac with Docker and the Felan Rust worktree. Give it a consistent
copy of the agent directory, including `daemon-control/control.sqlite` and its
WAL. Do not pass your live agent directory. The tool refuses it. The tool does
not write to the source directory. Use a new output directory under `/tmp`.

The container launches and the synthetic generator deny managed dependency installs. Both put `claude` and `agy` stand-ins before the system path. `--rust-env` does not replace these settings.

A copy taken while a daemon runs is consistent when the main database file is
copied before its WAL and the WAL was not restarted in between: the eight bytes
at offset 16 of the WAL are the same before and after. Copy the database first
and the session files after it. Sessions whose files changed during the copy
were active, and their last line may be cut.

```sh
migration/tools/store-copy/run.sh /tmp/copied-agent --output /tmp/store-report
```

The tool excludes `.env` and `.env.*` at every depth. It also excludes
`npm/**/node_modules/.cache` and any `storage/agent/codebase-memory` cache
left by an older Felan release by default.
`--keep-cache` includes those caches. `--timeout SECONDS` sets the limit for
listing and for each individual session. The default is 300 seconds.

`--keep-volumes` leaves the Docker volumes of the run in place and prints their
prefix. They hold the copied store, the daemons' logs and the full records, so
remove them when you are done: `run.sh --remove PREFIX`. With kept volumes
`run.sh --reuse PREFIX --output /tmp/NEW-DIRECTORY` compares again without
running a daemon, which is how `--show` is used after a long run. The kept
volumes hold the tool as it was at the run. `--current-tool` copies this
checkout's comparison program into them first, for a rule added since.

`--pristine-from PREFIX` takes the unpacked store of an earlier run that kept its
volumes, so the copy is not sent again. `--take RUN=PREFIX` takes one run of an
earlier run, for instance `--take ts-1=PREFIX --only rust-1` after a change to the
Rust daemon: the original's hours on a large store are not repeated. A run taken
that way started hours before the new one. Both daemons drop rows seven days after
their last update when they start, so the later run drops more, and the report
says so when two compared runs started more than half an hour apart. For the
figures that count, make both runs in one go. `--limit N`
reads the first N sessions only, and `--only RUN,RUN` makes only those runs.

The tool takes a worktree snapshot with `linux-check`, builds the TypeScript copy
and the Linux Rust daemon, and uses `felan-linux-check-cargo` for Cargo's registry
and build outputs. The snapshot uses linux-check's digest-based source times to
prevent the shared cache from reusing a build from a different checkout. Only the
image and dependency download steps need the network. Neither build sees the
store. Do not run this at the same time as another store comparison.

The source must have a clean, built `original/` at the commit in `migration/ORIGINAL`. The snapshot copies its tracked files into `/work/original`, then installs and builds them in Linux. It never copies the host's `node_modules` or `dist` directories. `CARGO_TARGET_DIR` overrides the build path inside the container.

The host sends the input archive over standard input. The tool does not mount a
host directory in any runtime container. Copies of the main SQLite file and
WAL give the metadata reader an isolated place to build SQLite's shared-memory
file. `meta.agentDir` chooses the exact path used for all launches and its parent
becomes `HOME`. The tool creates the working directories named by the control
rows with no project contents. For a copy of a real store it creates only those
that exist on the Mac when the tool starts, so a session whose directory is gone
finds it gone in the container as well. It refuses incompatible paths, including paths
that would cover the container's system or tool directories. It changes archive
ownership to the container user and leaves file permissions intact. Extra roots
outside the archived agent directory have no original files in the container.

Each daemon gets a new Linux container, PID namespace and `--network none`. Its
input volume is read-only. The runner tries an overlay before copying the input
and checking changed files by SHA-256. It does not grant mount privileges to
make overlay work. The report names the method used. The daemon runs as the
image's `checker` account and cannot read the root-owned output directories. A
small helper opens each socket as `checker` and hands it to the capture process.
The runner stops only the daemon process it started. It mounts the result of
`ts-1` for `ts-after-ts` and `rust-after-ts` and the result of `rust-1` for
`ts-after-rust`. It skips dependent runs if a baseline failed.

## Reads

The driver uses production `hello` and follows every cursor from `sessions.list`
without a root filter. That includes closed, child and legacy sessions the
daemon lists. It also queues any children the daemon exposes through a parent
snapshot or execution list. It attaches with the pinned daemon identity and saves the snapshot,
any notifications received before detach, pending interactions, model and
thinking level. It reads all pages of `session.history` on the active branch and
all pages of `session.tree`, including branch entries outside that history. It
reads settings with `config.get` for the session, project and global scopes. It
uses `executions.list` with descendants and `executions.read` for each result.
It reads `processes.list` and uses `processes.read` through each listed output
offset, once per root: the process panel belongs to the root, and reading it again
for each of a root's sessions took most of the time on a real store. The newest
page of `session.history` is asked for the revision the session has after the
events that followed the attachment, and repeated up to 20 times while the
daemon answers `resync_required`. A tree whose later page is answered with
`resync_required` is read again from the start, up to five times. The `tasks` view captures the task status in the attachment. The protocol
has no task-graph read. The `/tasks` command opens an interactive graph with
mutation controls, so the driver does not invoke it. Task files still appear in
the filesystem comparison.

The driver sends `detach` before opening the next session. It closes the socket
if detach or an earlier read times out. It records rejections without retrying
them. A failed view does not stop reads of other sessions. It does not use
`host.status`, `host.logs`, `host.setup.catalog`, `host.setup.read`, or
`remote.status` because they report host state or require a setup job rather
than inspect a session. It does not use `host.subscriptions`, which can contact a
provider. It sends no prompt, interaction answer, settings change, process
command, remote configuration, or session mutation apart from attachment
binding. An attachment can still load extension code and have store effects.

## Results and normalization

`report.md` compares the view pairs and their final files and SQLite rows. It
also lists changes between each run and its own input, including a change a
second daemon later reverses. File changes compare mode, type, content digest and
link target digest. Modification time, owner, extended attributes and inode
numbers are not file contents and do not enter that comparison. Paths use a
hash of the relative name. SQLite tables use the declared primary key, or the
scan position for a table without one. The column `ord` is the store's write
counter, which one write more or less moves for every later row. It is replaced by
the row's rank among the rows of its session, and for the table `sessions` among
all sessions, which is the order a reader depends on. Rows are decoded without rounding SQLite
64-bit integers. Row JSON in the `data` column is parsed so a changed member gets
its own pointer. The schema also gets a digest.

The canonical JSON sorts object keys and preserves array order. It drops
transport reply identifiers and the new attachment identifier because a reader
generates new ones on every connection. It masks opaque `cursor` and
`nextCursor` tokens, but their presence, page order, and contents still matter.
It leaves cursor-like fields in extension and user payloads alone. An `id` that starts with `ui:`
holds identifiers that a daemon generates for the interface of an attachment. They
are numbered in the order they appear in a view, so two daemons agree when they
show the same items in the same order. Only named
millisecond clock fields in stored rows are masked. Message timestamps, IDs,
revision numbers, ordinals, model names, content and paths stay in the
comparison. Unlike `session-compare/normalize.mjs`, this tool does not replace
fixture IDs, rename directories or reorder events. The same store supplies both
sides. Rejections keep the protocol code and a coarse message class instead of
the raw text.

Digest files have one line per session and captured view with the reply count
and SHA-256 of a JSON array of records. Timing files hold elapsed milliseconds,
status and Linux `/proc` daemon RSS per session. The run summaries also have the
observed peak daemon RSS and elapsed time, including preparation, shutdown and
file checks. They do not measure worker processes.

The tool exports only the report, digest files and timing. The default report
shows a session, a view, a pointer to the first difference, and each side's type,
length and first eight SHA-256 characters. Up to 39 further differences of the
same view follow on indented lines. After each pair a list counts, per view and
kind of pointer (array positions replaced by `N`), the views that differ there
and the views that differ nowhere else. Read that list first. Unknown pointer keys, non-UUID session
IDs, filenames and row keys use hashes. Full normalized records and logs stay in
private temporary volumes until cleanup removes them. Exit 0 means the pairs
match, 1 means they differ, and 2 means at least one required run could not be
made. Only `--show SESSION VIEW` prints normalized values, on standard output:
for that view the first difference of each kind of pointer among the listed ones.
With `--at POINTER` it prints instead the whole value under that pointer of the
report on each side, for instance a list whose entries are shifted. `--at .`
prints the whole view. Do not redirect that output to a shared
log or use it without permission to see those values. To use it after a run,
rerun the comparison with the session label and view from the report.
`--rejection-sample` prints the raw message of the first rejection of each code and
class on standard error, under the same condition: a daemon's message can name a
path or a session.

## Check with a synthetic store

```sh
node --test migration/tools/store-copy/store-copy.test.mjs
migration/tools/store-copy/run.sh --synthetic --output /tmp/synthetic-store-report
```

The synthetic mode creates the production-shaped input and its archive stream
inside Docker. It runs a second TypeScript comparison with one planted transcript
change and one planted SQLite row change. Neither store is exported.

The `production-target` Cargo feature is off by default, and no shipped build
has it. With it the Rust daemon parses and resolves a production target as the
original does, and the executable starts one on Linux only. On every other
system it refuses a production target, with the feature as without it, and a
production target never takes the fixture's host I/O (ADR-027). Whether and how
a shipped build may open the production store is a later decision.
