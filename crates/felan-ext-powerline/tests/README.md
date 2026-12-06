# Powerline tests

`cargo test -p felan-ext-powerline` replays the existing Node recording and checks which calls and segments a root and a child produce. The child test uses the same service contracts and extension hooks as the daemon. To record the fixture again with the built TypeScript workspace and Node 22.23.4, keep the old `recorded.json` and run `node crates/felan-ext-powerline/tests/generate.mjs --write` as described in the crate's README.

The `k4-powerline-child` tmux case captures the child cost and model in the agent navigator. It does not expose the child's Powerline document. The Rust test checks that document directly. Use the existing `k4-powerline` case for the normal root footer. Check that the comparison tools are idle before running either case.
