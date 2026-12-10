# Powerline on restored sessions

Run from the repository root with Node 22.23.4 and the built TypeScript workspace. The recorder uses the session comparison's fixed runtime directory under `/tmp`. Run it one command at a time, with no other comparison using that directory.

```sh
node migration/session-cases/restored-powerline/record.mjs record ts
node migration/session-cases/restored-powerline/record.mjs compare ts
node migration/session-cases/restored-powerline/record.mjs compare /path/to/release/felan-daemon
```

Pass `restored-child` or `restored-root` as the last argument to run one case. Recording runs the original twice before writing a new file. Both cases use the packaged host with a scripted model, a saved task and 4,096 generated messages. The original opens and detaches each session before the daemon under test reads the resulting store. The recorder keeps the snapshot presentation, its revision change from the stored row, and every notification through 500 ms of quiet. It substitutes fixture paths and opaque UI identifiers but keeps the order, revisions and presentation values.

Use `capture` in place of `compare` to print the result. Set `FELAN_POWERLINE_ENTRIES` to an even number of generated messages to try a different transcript size in capture mode. The comparison files use the default size.
