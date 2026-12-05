# Felan terminal input

This crate ports the key parser, input buffer, keybindings, kill ring and undo stack from `@earendil-works/pi-tui` 1.7.0. It has no dependency on the terminal renderer or on `felan-tui-core`. The original `stdin-buffer.js` credits OpenTUI, copyright 2025 opentui, under the MIT license.

## Record and check

From the repository root, run these commands against the existing TypeScript dependencies. The recorder requires Node 22 and imports pi-tui directly. It does not start a terminal, daemon or client. It replaces the original buffer's timers with callbacks that the cases fire explicitly.

```sh
node crates/felan-tui-input/cases/record.mjs
export CARGO_TARGET_DIR=/tmp/felan-rust-target/u2 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-tui-input --check
cargo-clippy clippy -p felan-tui-input --all-targets -- -D warnings
/opt/homebrew/bin/cargo test -p felan-tui-input -- --nocapture
```

The recorder writes JSONL beside the script. It runs the legacy, modifyOtherKeys and Kitty cases with Kitty both enabled and disabled. The input buffer cases try every byte boundary of each sample and also feed one byte at a time. Rust replays the files without Node and reports exact matches separately from the Unicode cases below.

## Feed bytes and manage timeouts

Call `StdinBuffer::process` with each read and dispatch the returned `Data` and `Paste` events in order. A paste event contains the body without the `200~` and `201~` markers. Call `end_input` at EOF to decode any remaining UTF-8 bytes.

When `timeout_revision()` changes, cancel the preceding timer and arm a new one only if `timeout_ms()` returns a delay. A read that only contributes part of a UTF-8 character leaves the timer unchanged. Call `flush_timeout()` when the current timer fires. It also recovers legacy Alt input that looks like the beginning of a control string. Call `flush()` to take the undecided sequence as one string without applying that recovery. Open paste and recognized terminal replies do not arm a timer.

The decoder uses the same streaming UTF-8 policy as the original terminal's string input. It buffers incomplete byte sequences and emits U+FFFD for malformed input. It does not use the original buffer's separate one-byte JavaScript `Buffer` to Meta conversion. Rust keeps supplementary characters whole instead of emitting two surrogate events. Printable key decoding rejects isolated surrogates because neither Rust `char` nor UTF-8 can hold them.

## Bindings and editor state

Start with `KeybindingsManager::default()` for the TUI definitions or clone `TUI_KEYBINDINGS` and add application definitions before calling `KeybindingsManager::new`. `get_keys` borrows the effective keys in their configured order. `get_user_bindings` retains overrides for unknown actions, but they do not match or cause conflicts. A `SharedKeybindings` handle allows the application to update the same manager it registered with `set_keybindings`.

Use `UndoStack` with owned editor state whose `Clone` makes an independent snapshot. Rust cannot make a deep copy of arbitrary shared references, and the stack does not perform JavaScript `structuredClone` validation.
