# Package the Rust binary

This directory builds and packs one executable, `felan`, with both the client and the daemon entry point. The scripts do not publish packages or upload artifacts. See [measurements](RESULTS.md), the [install file inventory](install-assets.md), and the [updater handoff](update.md).

Use Node.js 22.23.4, Git, and Bash. Use Rust 1.100.1 and Xcode command-line tools for macOS builds. Install the macOS targets with `rustup target add --toolchain 1.100.1 aarch64-apple-darwin x86_64-apple-darwin`. Only the target you plan to build is needed. The Linux build uses the existing Bookworm arm64 builder in `rust/tools/linux-check/`. Docker must support `linux/arm64` and `linux/amd64` containers. Cargo always uses two build jobs inside the container. These scripts do not build Windows or Alpine Linux packages.

## Build and check

Run from the worktree root. Start with a commit whose Cargo lockfile is current. The build extracts `git archive` into a temporary directory, does not include worktree edits, and passes `--locked` by default.

```sh
commit=$(git rev-parse HEAD)
out=$(mktemp -d /tmp/felan-artifacts.XXXXXXXX)
profile=thin
for target in aarch64-apple-darwin x86_64-apple-darwin \
              aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu; do
  rust/packaging/build.sh "$commit" "$target" "$profile" "$out"
  rust/packaging/links.sh "$target" "$out/$target/$profile/felan"
done
```

Run either script alone for one target. `build.sh` leaves the executable, build log, commit and byte count in `build.tsv`, lockfile diff if any, and Cargo license inventory in the output directory. It uses `/tmp/felan-rust-target/e1` and removes the archived source. The build rejects lockfile changes by default. For local measurements of the historical commit in [RESULTS.md](RESULTS.md), use `FELAN_LOCKED=0` and review `lock.diff` before using the results. Do not use this override for a release.

Set `FELAN_MACOS_CACHE_SEED="$HOME/.cargo"` to seed the isolated macOS Cargo home with the cached registry. Set `FELAN_LINUX_CACHE_SEED=felan-linux-check-cargo` to copy the Linux check's registry from its read-only volume. Set `FELAN_CARGO_OFFLINE=1` after the builder image and dependencies are available if Linux must use no network during the build. The native Cargo equivalent is `CARGO_NET_OFFLINE=true`. If Docker Desktop's file sharing slows down the build, create a dedicated named volume and make its mount root writable by your UID before passing it as `FELAN_LINUX_CACHE`. Never use the earlier Linux check's volume as a writable build target.

`links.sh` checks architecture, minimum macOS or glibc version, and allowed dynamic libraries. It runs `ldd` in a matching Linux container with the proposed runtime libraries. The current Linux binary requires a glibc distribution with OpenSSL 3 runtime libraries and a CA certificate store. Install `ripgrep` if you use the grep tool. The library check does not exercise every optional external tool or a service provider.

Measure the profile choices on macOS and run the Linux loopback TLS probe:

```sh
for profile in baseline thin fat abort; do
  rust/packaging/build.sh "$commit" aarch64-apple-darwin "$profile" "$out"
  rust/packaging/startup.mjs "$out/aarch64-apple-darwin/$profile/felan" 9
done
rust/packaging/tls.sh
```

Use a new output directory for the profile loop if the first loop already built `thin`. The TLS probe uses the same Linux builder. It only opens a loopback listener in a networkless container. It generates an independent test CA for `SSL_CERT_FILE`. For a full `felan` build with static OpenSSL, run the command below and check `ldd` again. No workspace feature or manifest changes.

```sh
static_out=$(mktemp -d /tmp/felan-static.XXXXXXXX)
FELAN_OPENSSL_STATIC=1 rust/packaging/build.sh "$commit" aarch64-unknown-linux-gnu thin "$static_out"
rust/packaging/links.sh aarch64-unknown-linux-gnu "$static_out/aarch64-unknown-linux-gnu/thin/felan"
rm -rf -- "$static_out"
```

Run the Linux version timing in a matching container. Use `arm64` and the arm64 binary to time the other architecture. This does not start the Linux daemon.

```sh
image=$(rust/packaging/linux-smoke-image.sh amd64)
binary="$out/x86_64-unknown-linux-gnu/thin/felan"
docker run --rm --platform linux/amd64 --network none \
  -v "$PWD/rust/packaging:/packaging:ro" -v "$binary:/felan:ro" "$image" \
  node /packaging/startup.mjs /felan 9
```

## Record, pack and install offline

Re-record the three acceptance cases if the TypeScript CLI changes. Run this from macOS with the existing built TypeScript workspace. The recorder sets a private runtime, disables version checks, and blocks outbound network access. Its Node hook redirects the production path used for overlap checks into the fixture. The command records the original stdout, stderr and exit code. The only normalized value is the generated runtime path.

```sh
rust/packaging/smoke.mjs record "$PWD/apps/felan/dist/cli.js"
rust/packaging/check.sh local
```

Pack the main package and all four platform packages into the temporary build output. Match the package version to the intended release version. These commands do not call the registry for Felan packages or run package lifecycle scripts.

```sh
version=0.41.1
main=$(rust/packaging/pack.mjs "$version" "$out" main)
for target in aarch64-apple-darwin x86_64-apple-darwin \
              aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu; do
  platform=$(rust/packaging/pack.mjs "$version" "$out" "$target" "$out/$target/thin/felan")
  rust/packaging/install.sh "$target" "$main" "$platform"
done
rm -rf -- "$out"
```

On Apple Silicon, the Intel install check needs Rosetta and the absolute path to the Intel Node 22.23.4 executable in `FELAN_X64_NODE`. The script puts that installation first in `PATH` so npm and the launcher use Intel Node. The Linux check uses `--network none`. Each install uses a fresh global prefix, HOME and npm cache, and calls the installed launcher with an explicit isolated daemon runtime. It does not start a daemon and cleans up the installation afterwards.

The manifest structure follows [esbuild](https://github.com/evanw/esbuild/blob/main/npm/esbuild/package.json). The main package pins each platform package as an optional dependency at its own exact version. npm selects by `os`, `cpu`, and, for Linux, `libc`. Our launcher uses Node's `process.execve` to replace itself with the executable, so its PID, exit code and signal delivery belong to the same process. It does not download at launch. The main and platform packages include `LICENSE` and `NOTICE`. Platform packages also include repository Rust notices and the Cargo dependency notice inventory. Review rows missing standalone license text before publication. This inventory does not replace the repository's license release gate.

## Choose the npm name before publishing

The template uses `@felan-ai/felan-rust` with four new `@felan-ai/felan-rust-{darwin,linux}-{arm64,x64}` platform names. An independent main name lets users opt in and leaves existing TypeScript npm versions and JS imports intact. Both main packages offer the `felan` command, so install them in separate prefixes or uninstall one before installing the other. The [release procedure](../../docs/maintainers/releasing.md#bootstrap-a-new-npm-package) requires a manual `0.0.0` bootstrap and trusted-publisher setup for all five new names.

The other option is a new version line of the existing `@felan-ai/felan` main package. Four new platform packages still need bootstrap. The existing main package is in the TypeScript trusted-publishing workflow. Confirm that its trust settings match the workflow you select and the `npm` environment. Do not move `latest` until the cutover tasks pass. Removing the TypeScript package's exported JS APIs is a breaking change. Follow the repository's versioning rules and account for consumers of `@felan-ai/felan` exports before changing the main package.

## Release workflow and handoff

`rust/packaging/release.yml` is an inactive template. Validate it with `rust/packaging/check.sh workflow`. A maintainer can put it at `.github/workflows/release-rust.yml` after choosing names and running the [release gates](../../docs/maintainers/releasing.md#standard-release). The matrix builds, checks, packs and installs each target before preserving its artifact. The only trigger is `workflow_dispatch`, so the publish job's `release` guard never passes. Nothing in this directory activates it.

Update the repository's package inventory and release checks, clear the install-file gaps in [install-assets.md](install-assets.md), and confirm the updater and version source with the CLI maintainer. Bootstrap the new names and register npm trust against `release-rust.yml`, the repository `felan-ai/felan`, and the `npm` environment. Verify the M7 release gate before enabling OIDC publication. The template runs npm 11.19.0, publishes platform tarballs before the main package, and uses `latest` for stable versions or `next` for prereleases. Resolve any partial publication before running the publish job again.

Read [install-assets.md](install-assets.md) and [update.md](update.md) before the final gate. Review the referenced source again with these read-only commands:

```sh
rust/packaging/audit.sh assets "$commit"
rust/packaging/audit.sh update "$commit"
```
