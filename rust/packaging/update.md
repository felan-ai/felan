# Updating installed Felan

## TypeScript behavior

`apps/felan/src/update.ts:20-55` looks for package-manager install paths first and then checks symlinks, the npm prefix layout and the `felan` shim. On Unix it compares canonical shim and CLI paths. On Windows it inspects `felan.cmd`. See lines 390-407.

| Install | `felan update` behavior and command it prints |
| --- | --- |
| Global npm | Verifies `npm root --global`, infers and verifies `--prefix` if necessary, reads the installed manifest, checks `@felan-ai/felan@latest`, and installs that exact newer stable version with `npm install --global`. If already current it does not install. It verifies the installed manifest after npm returns. See lines 194-277. |
| pnpm | Exits 1 and prints `pnpm add --global @felan-ai/felan@latest`. |
| Bun | Exits 1 and prints `bun add --global @felan-ai/felan@latest`. |
| Yarn | Exits 1 and prints `yarn global add @felan-ai/felan@latest`. |
| Volta | Exits 1 and prints `volta install @felan-ai/felan@latest`. |
| npx | Exits 1 and prints `npx @felan-ai/felan@latest`. |
| Linked or running from the checkout | Exits 1; prints the canonical checkout path and tells the user to rebuild or unlink. It does not run npm. |
| Unknown, including local npm and unrecognized manager layouts | Attempts to prove it is under npm's global root. If proof fails, exits 1 and says to use the manager that installed it. There is no separate Homebrew case. |

The non-npm commands are in `apps/felan/src/update.ts:57-69,410-422`. `update --check [--json]` queries npm's stable release endpoint and reports the current version, latest version, whether it can update, and the command. `FELAN_SKIP_VERSION_CHECK` and `PI_OFFLINE` suppress this request. It does not install. See lines 119-183.

The installer checks daemon status, stops a verified idle daemon and lets Unix updates proceed past a busy daemon, with a restart instruction. A busy Windows daemon blocks the update. See `apps/felan/src/update-daemon.ts:14-68` and `apps/felan/src/update.ts:242-277`. An update does not restart a busy daemon itself.

## Rust behavior and the required follow-up

`rust/crates/felan-cli/src/update.rs:8-28` parses the same command form. At lines 30-40 it rejects every check with `Update checks are not available in this build.` JSON mode prints an `error` object and returns 1. Lines 42-52 look at the build-time source path for `apps/felan/package.json`; if that exists they print the linked-checkout instruction. Otherwise they tell the user to use the package manager. Nothing checks or installs an update. A release must drop the build-time path test. A scratch build's path no longer exists after packaging, and a released binary should never use the builder's directory to identify a local install.

Pass the absolute main-package manifest path from the launcher to `felan` if keeping the updater in Rust. Treat this value as a hint and verify it against the current executable's platform package, matching name/version, npm's canonical global root and the global `felan` shim. The current launcher passes no installation metadata. A direct executable invocation with no verified package should print the manual update instruction. Keep the existing manager-specific advice and custom-prefix checks, but target the selected Rust main package instead of the platform package. If the names from this directory are used, query `@felan-ai/felan-rust@latest` and update that package. Its exact optional dependencies select the replacement platform binary.

Keep the daemon update handshake and busy/idle behavior, and use only a verified target. On Unix the current process may remain mapped to an unlinked old executable during npm replacement. Verify the new manifest and platform executable before reporting success. Test with explicit isolated runtimes and mocked npm/registry responses. Publishing, real npm updates, production-daemon access and changes in `felan-cli` are outside this work.
