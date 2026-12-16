# Recordings

Run the local recorders with Node.js 22.23.4 from the repository root.

```sh
node crates/felan-ext-claude-code/tests/record-all.mjs --write
node crates/felan-ext-claude-code/tests/record-all.mjs
```

The runner supplies a temporary home, denies dependency installation and puts fake model CLIs on `PATH`. It includes `config-record.mjs`, `provider-record.mjs` and `prompts.mjs` as well as the CLI recorders.

`config-record.mjs` records `config-cases.json` for `command::tests::settings_from_original`. `detect.mjs` records `detection.json` for `detect::tests::original_detection_matrix` and `command::tests::original_command_matrix`. Failed executions print their error code or signal. The recorder refuses to save an unknown version for a normal version fixture.

`provider-record.mjs` records `provider-cases.json` for `models::tests::offered_models_and_plan_policy` and `model-policy.json` for `models::tests::original_model_policy`. It reports a product catalog difference without writing product source. Add `--check-catalog` to fail on that difference. `prompts.mjs` records `prompts.json` for `prompts::tests::original_prompt_capture_matrix`. It replaces queries through the original's test hook and needs no Agent SDK fixture.

The standalone daemon scenario replays `cli-k7b-capture.json`. Record it twice from the original, then compare it through the scenario's existing normalization.

```sh
export FELAN_COMPARE_SLOT=6
node crates/felan-ext-claude-code/tests/k7b-record.mjs --write
node crates/felan-ext-claude-code/tests/k7b-record.mjs
```

Run daemon scenarios one at a time. The recorder preserves the original capture bytes and removes its temporary directory. Do not edit recorded values by hand.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k60 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-ext-claude-code --check
cargo-clippy clippy --locked -p felan-ext-claude-code --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-ext-claude-code --features migration --no-fail-fast
```
