# Codemode tool order on the packaged host

Each case uses `apps/felan/src/host.json` unchanged. The fixture restricts tool lookup to system executables and uses a scripted loopback provider. Its settings turn off Powerline redraws and the separate title request. It records the tool names in order from the first attach, a single model request, and the attach to the same session after a graceful restart. The two cases set `codemode.mode` to `on` and `only`.

Run one comparison at a time from the repository root with Node 22.23.4 and the existing TypeScript build. Use a release Rust daemon.

```sh
node migration/session-cases/k33/record.mjs record --daemon ts
node migration/session-cases/k33/record.mjs compare --daemon ts
node migration/session-cases/k33/record.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```

The recorder writes missing references only after two TypeScript runs agree. Set `FELAN_COMPARE_ONLY` to `packaged-codemode-on` or `packaged-codemode-only` to run a single case.
