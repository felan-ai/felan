Middle part of a provider adapter prompt, after the preamble. Replace @CRATE@ and @WHAT@.

---


## Task: @CRATE@
Port @WHAT@ from pi-ai 1.7.0 (readable JavaScript under node_modules/.pnpm/@earendil-works+pi-ai@1.7.0*/node_modules/@earendil-works/pi-ai/dist). Read first how the two finished adapter crates are built and tested, and follow them: rust/crates/felan-models-responses and rust/crates/felan-models-anthropic (their README, their recording scripts, the adapter trait in rust/crates/felan-models, and how rust/crates/felan-daemon/src/provider/local/models.rs selects an adapter by the model's `api`). Your crate implements the same trait. Wiring it into the daemon is a later task: do not edit the daemon.

- The original builds its requests through a vendor SDK. What counts is what goes over the wire: method, URL, the headers that carry meaning, and the body, plus the stream of events the adapter emits for a given response stream, including usage, stop reasons, thinking blocks, tool calls, images, errors and retries.
- Record both from the original against a loopback HTTP server with a script in your crate: requests for a wide set of contexts and options (system prompt, multi-turn history with tool calls and results, images, thinking levels, cache options, tool choice, every compatibility flag the catalog uses for this API, cross-provider history that the original transforms), and event sequences for scripted response streams including malformed and interrupted ones. `cargo test` replays them without Node.
- Authentication as the original does it, with synthetic credentials only and loopback endpoints. List every credential source the original supports, say which you ported, and which you left out and why.
- The catalog in rust/crates/felan-catalog lists the models that use this API. Check that every such model's options and compatibility flags are covered.

