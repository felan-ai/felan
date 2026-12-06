# Command-line savings archives

Run from the worktree root on macOS with Node 22.23.4 and the existing TypeScript build.

```sh
node migration/cli-cases/savings-archives/record.mjs compare
node migration/cli-cases/savings-archives/record.mjs compare --client-cmd /tmp/felan-rust-target/k25/debug/felan
```

To record again, keep a copy of `reference.json` outside this directory and run `node migration/cli-cases/savings-archives/record.mjs record`. The script saves a new reference only after two captures agree. Each capture sets up private storage, HOME and a runtime directory under `/tmp`. The savings command reads local files and does not take daemon arguments or contact a daemon. The sandbox also denies network access and access to the account's Felan files.

The first case combines live and archived generations, including an archive with a bad writer entry and a separate invalid archive. The second runs `--daily` after the fixture dates and checks that the archive diagnostics disappear while the live generation diagnostic remains. The CLI recorder and the daemon tests use the same input files from `crates/felan-daemon/cases/savings/reference.json`.
