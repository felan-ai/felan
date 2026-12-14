# Releasing

The release guide moved to
[docs/maintainers/releasing.md](maintainers/releasing.md). The old path remains
as a compatibility link for existing bookmarks and repository instructions.

## Felan Voice helper

Before releasing `@felan-ai/voice-helper` for the first time, follow the
[new npm package procedure](maintainers/releasing.md#bootstrap-a-new-npm-package)
with `package_slug=voice-helper` and `release_version=0.1.0`. Manually publish
the `0.0.0` bootstrap on the `bootstrap` tag and configure npm to trust
`felan-ai/felan`'s `release.yml` workflow and `npm` environment. Do not manually
publish `0.1.0`.

Local verification and the `0.0.0` bootstrap can use a TypeScript-only tarball.
To include the host binary locally, run
`pnpm --filter @felan-ai/voice-helper build:native` before `pnpm pack:all`.
The build requires Rust 1.100.1, CMake and a C compiler, plus `pkg-config` and
`libasound2-dev` on Linux.

When the release workflow selects the helper, it builds the macOS, Linux and
Windows binaries for both arm64 and x64. The publish job requires all six
binaries and their third-party notices before packing the npm tarball. The
macOS binaries are not Developer ID signed or notarized. Signing and verifying
the microphone entitlement are follow-up work; npm provenance does not replace
Apple code signing.
