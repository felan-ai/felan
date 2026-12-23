# Voice app

- This app owns the call engine, session tools, provider session body, voice settings, control server, lock, log and process lifetime.
- Tokens and the voice broker stay in session daemon providers. The app does not own session state.
- Never import `@felan-ai/felan` or the session daemon. Felan starts the app through `@felan-ai/felan/voice-host` and injects the session client through the bootstrap host interface.
- Attach to the session daemon. Never launch it.
- A session is identified by its ID alone. The injected session client reaches it on this device or on another one. Do not add a second route to Felan here.
- Keep `src/engine` and `src/sessions` free of Node code. Inject host I/O through options.
- Run tests through `scripts/test-isolated.sh` with `--maxWorkers=2`.
