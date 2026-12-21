# Voice protocol

- Keep this package runtime-neutral and browser-compatible. Do not import Node modules or use Node globals.
- Change the wire major only for a breaking change. Add a feature name for an additive change.
- Keep parsers strict for the negotiated feature set.
- Keep the engine's first frame readable by protocol 1 clients until the Mac app has moved to protocol 2.
- While the package is 0.x, a breaking wire or API change takes the next minor.
- The first publish requires the bootstrap procedure in `docs/maintainers/releasing.md`.
