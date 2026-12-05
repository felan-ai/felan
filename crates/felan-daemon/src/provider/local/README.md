# Local model provider tests

Run these commands from the worktree root with Node 22.23.4 to print the TypeScript cases:

```sh
node crates/felan-daemon/src/provider/local/models/radius-alias.mjs
node crates/felan-daemon/src/provider/local/extension_services/image-provider.mjs
```

Pass `--write` to create a recording if its file does not exist. The Radius test runs the original against a loopback token server with synthetic credentials. The image test uses Felan's local model service with Pi provider registrations. The Rust tests replay the cases without Node. Run `cargo test -p felan-daemon` from the repository root inside the isolated test environment.
