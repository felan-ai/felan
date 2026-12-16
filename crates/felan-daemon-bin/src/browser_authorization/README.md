# Browser host checks

Run `node crates/felan-daemon-bin/src/browser_authorization/record-environment.mjs --write` from the repository root with Node 22 to record the original's process bootstrap and inherited browser configuration guard. Run it without `--write` to check the seven cases. The recorder uses temporary home, agent and storage directories, an injected HTTP bootstrap and loopback-free subprocess probes. It does not start Chrome or a daemon.

`child_browser_environment_matches_original` checks the guard and the environment of runtime exec and shell children in isolated test processes. It also checks that a shell's explicit zero wins and that the Rust process environment does not change. `live_original_browser_environment_fixtures` checks the recorder when the `migration` feature is on.

Run `node crates/felan-daemon-bin/tests/setup-dependency-sources.mjs > crates/felan-daemon-bin/tests/setup-dependency-sources.json` to record the six dependency probe cases from the original. `setup_dependencies::tests::dependency_sources_match_original_probes` replays them with local executable stand-ins.

Use the isolated Cargo target and commands in `crates/AGENTS.md` to run format, clippy and nextest for `felan-daemon-bin` with `--features migration`.
