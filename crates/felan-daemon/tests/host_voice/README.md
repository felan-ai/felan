# Host voice provider recordings

`reference.json` contains 51 cases recorded from `original/apps/felan/dist/providers/host-voice.js` on Node 22.23.4. The recorder injects a synthetic model runtime and fetch implementation. It never uses real credentials, configuration files, or external services.

Record again from the repository root with `FELAN_COMPARE_SLOT=7 node crates/felan-daemon/tests/host_voice/record.mjs`. The script requires the built original checkout and does not change it.

The Rust test uses the committed recording, an in-memory model runtime, and an ephemeral loopback HTTP server. It checks catalog results, safe errors, request headers and bodies, SDP byte limits and UTF-8 validation, model selection, replay IDs, paired tool results, completion options, and bounded output.

The coordinating session runs the integration test with `cargo nextest run --locked -p felan-daemon --test host_voice`, after setting the target directory and other Cargo environment variables required by `crates/AGENTS.md`. No Rust test starts Node or reads the original.
