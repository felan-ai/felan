# Compatibility audit measurements

Run this from the repository root to check the saved TypeScript frame bytes and print the release benchmarks:

```sh
CARGO_TARGET_DIR=/tmp/felan-rust-target/b2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 /opt/homebrew/bin/cargo run --locked --release --manifest-path migration/tools/perf-audit/Cargo.toml -p felan-perf-audit
```

On systems without Homebrew Rust, use `cargo` from the installed Rust toolchain. Use `--offline` if the locked dependencies are already cached. This tool has its own Cargo workspace and lockfile. It uses the parent workspace's package values and `unsafe_code` lint directly because the standalone workspace has no settings to inherit.

Record again from the repository root with Node.js 22.23.4 and the existing TypeScript build:

```sh
node migration/tools/perf-audit/record.mjs
```

The script imports the original built session protocol encoder. It saves the byte length and SHA-256 digest of each encoded frame, including the final newline. The frames are synthetic inputs to the encoder, not recorded daemon conversations. No command starts a daemon or client, reads credentials or uses a service. Compare the regenerated `cases.json` with the saved file before accepting an oracle change. Never change expected digests by hand.

The three assistant payloads use roughly 50, 2,000 and 20,000 tokens at five bytes per token with a few Unicode and escaped characters. The 500-turn session has 1,000 messages. It exercises a long history copy and an unpaged JSON encoding, not the bounded v1 attach size. The timing loop checks the recording before it runs. It reports microseconds per operation as the median and range of seven timed batches after a warmup. A shared reference measurement excludes the cost of constructing a new version. Plain `serde_json` is a comparison point, not a replacement for the compatible encoder.

The SQLite measurements use fresh databases under `/tmp` and remove them when each batch finishes. Each batch runs 200 transactions, then forces one `TRUNCATE` checkpoint. The output separates the median `COMMIT` duration from the checkpoint duration. This compares the current durability settings with two alternatives. It is not a timing of the daemon or a durability test.
