# Host voice provider recordings

`reference.json` contains 51 cases recorded from `original/apps/felan/dist/providers/host-voice.js` on Node 22.23.4. The recorder injects a synthetic model runtime and fetch implementation. It never uses real credentials, configuration files, or external services.

Record again from the repository root with `FELAN_COMPARE_SLOT=7 node crates/felan-daemon/tests/host_voice/record.mjs`. The script requires the built original checkout and does not change it.

The Rust test uses the committed recording, an in-memory model runtime, and an ephemeral loopback HTTP server. It checks catalog results, safe errors, request headers and bodies, SDP byte limits and UTF-8 validation, model selection, replay IDs, paired tool results, completion options, and bounded output.

The coordinating session runs the integration test with `cargo nextest run --locked -p felan-daemon --test host_voice`, after setting the target directory and other Cargo environment variables required by `crates/AGENTS.md`. No Rust test starts Node or reads the original.

## Controlled route deadline

`route-deadline.json` records three route cases from the original with an
injected `AbortSignal.timeout` clock. Catalog discovery and model completion
remain pending at 44,999 ms. Both fail at 45,000 ms with the original's safe
router error. A completion at 44,999 ms succeeds.

```sh
export FELAN_COMPARE_SLOT=8
node crates/felan-daemon/tests/host_voice/record-route-deadline.mjs record
node crates/felan-daemon/tests/host_voice/record-route-deadline.mjs check
```

`route_deadline_matches_original_under_controlled_clock` replays these cases
through the provider's private deadline function. Production supplies Tokio's
sleep function. The test supplies a notification-driven clock because this
crate does not enable Tokio's test clock. It also checks that a timed-out
completion receives cancellation without cancelling the caller's token.
`models.rs` shares the synthetic model runtime with the provider replay.

## Failed subscription checks

`availability.json` records both thrown-value cases from the original voice
provider. `subscription_check_failures_match_original` replays the safe error
and the provider passed to the check. Rust carries both JavaScript failure
forms as `felan_auth::Error`; neither may expose the private failure details.

Record and check from the repository root under Node 22.23.4.

```sh
export FELAN_COMPARE_SLOT=8
node crates/felan-daemon/tests/host_voice/availability-record.mjs record
node crates/felan-daemon/tests/host_voice/availability-record.mjs check-original
```

Run the Rust replay with the Cargo environment from `crates/AGENTS.md` and
`cargo nextest run --locked -p felan-daemon --features migration --test host_voice`.
