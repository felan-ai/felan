# Daemon shutdown recording

Run `node crates/felan-daemon-bin/tests/shutdown/record.mjs` at the repository root with Node 22.23.4 and the existing TypeScript build. Save stdout as `original.json` to record again. To observe the same cases against Rust, pass the path to the built `felan-daemon` executable. Do not write Rust output over `original.json`.

The `afterRemovalMs` and `afterTermMs` fields measure wall-clock time in the recording run and need not reproduce byte for byte.

Each case makes a private directory under `/tmp`. The TypeScript fixture shim keeps the ownership coordinator, home and agent directory there. No case talks to a model provider. The script captures the process output, exit code or signal, and the runtime logs through descriptors opened before removal. Runtime logs omit timestamps, process IDs and stack traces. The script waits up to three seconds after each action. If the daemon remains running, the recording shows a null exit and the script kills and reaps its child afterwards.

Run `cargo test -p felan-daemon-bin --test shutdown` to check Rust. Rust matches the recorded graceful SIGTERM exit and logs. If a ready isolated or trial daemon loses its runtime directory, Rust exits with a failure status after it settles local work without using the fenced store. If cleanup cannot finish, it keeps its claims. The removal cases check this intentional difference. The SIGTERM case sends the signal as soon as removal finishes if the daemon has not already exited. The additional fixture deletion test also removes the coordinator directory.
