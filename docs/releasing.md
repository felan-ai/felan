# Releasing

The release guide moved to
[docs/maintainers/releasing.md](maintainers/releasing.md). The old path remains
as a compatibility link for existing bookmarks and repository instructions.

## Felan Voice

Before releasing either new package, follow the
[new npm package procedure](maintainers/releasing.md#bootstrap-a-new-npm-package)
separately for each one:

| Package | `package_slug` | `release_version` |
| --- | --- | --- |
| `@felan-ai/voice-protocol` | `voice-protocol` | `0.1.0` |
| `@felan-ai/voice-app` | `voice-app` | `0.1.0` |

Manually publish only the `0.0.0` bootstrap on the `bootstrap` tag and configure
npm to trust `felan-ai/felan`'s `release.yml` workflow and `npm` environment. Do
not manually publish `0.1.0`.

Felan pins `@felan-ai/voice-app` exactly with `workspace:0.1.0`, which packs as
`0.1.0`, as it pins the daemon. Publication follows `scripts/package-paths.mjs`,
with voice-protocol before voice-app and Felan. See the
[voice release prerequisites](maintainers/releasing.md#voice-client-release-prerequisites)
for the session-protocol migration and dependent package releases.

### Native audio helper

The existing `@felan-ai/voice` package supplies native audio and WebRTC, not the
voice app. Local verification can use a TypeScript-only helper tarball.
To include the host binary locally, run
`pnpm --filter @felan-ai/voice build:native` before `pnpm pack:all`.
The build requires Rust 1.100.1, CMake and a C compiler, plus `pkg-config` and
`libasound2-dev` on Linux.

When the release workflow selects the native helper, it builds the macOS, Linux
and Windows binaries for both arm64 and x64. The publish job requires all six
binaries and their third-party notices before packing the npm tarball. The
macOS binaries are not Developer ID signed or notarized. Signing and verifying
the microphone entitlement are follow-up work; npm provenance does not replace
Apple code signing.
