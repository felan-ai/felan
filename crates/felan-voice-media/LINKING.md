# macOS release linking

On macOS, the link-check example references both native entry points. Building and inspecting it does not run either entry point or request device permissions. On other platforms it only checks that the build reports no native helper.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo3b
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
export CARGO=/opt/homebrew/bin/cargo
/opt/homebrew/bin/cargo build --locked -p felan-voice-media --release --example link-check
otool -L "$CARGO_TARGET_DIR/release/examples/link-check"
```

The local arm64 macOS build produced this output:

```text
/tmp/felan-rust-target/vo3b/release/examples/link-check:
	/System/Library/Frameworks/ApplicationServices.framework/Versions/A/ApplicationServices (compatibility version 1.0.0, current version 66.0.0)
	/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics (compatibility version 64.0.0, current version 2050.1.6)
	/System/Library/Frameworks/AudioToolbox.framework/Versions/A/AudioToolbox (compatibility version 1.0.0, current version 1000.0.0)
	/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio (compatibility version 1.0.0, current version 1.0.0)
	/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation (compatibility version 300.0.0, current version 5027.1.8)
	/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation (compatibility version 150.0.0, current version 5027.1.8)
	/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1359.40.3)
	/usr/lib/libobjc.A.dylib (compatibility version 1.0.0, current version 228.0.0)
	/usr/lib/libiconv.2.dylib (compatibility version 7.0.0, current version 7.0.0)
```

All nine dependencies are system libraries or frameworks. No Homebrew library and no dynamic Opus library appear. `opus 0.4.0` enables the default `bundled` feature of `opusic-sys 0.7.7`. That crate built `release/build/opusic-sys/77aafcae73bd22ad/out/lib/libopus.a` under the target directory through CMake. Its build script selects `static=opus` for bundled builds.

The final application must repeat this check after it links this crate. This example does not prove the final application's dependency list or Linux and Windows linking.

## Non-macOS builds

Native modules and their dependencies compile only on macOS. Linux and Windows retain the process driver and need an external helper through `FELAN_VOICE_HELPER`. This keeps ALSA and the native audio and WebRTC implementation out of the daemon's dependency tree on those platforms. The lock file still lists dependencies for every platform.

Check the normal dependency trees without installing a target or reaching the network:

```sh
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-pc-windows-msvc; do
    /opt/homebrew/bin/cargo tree -p felan-voice-media --target "$target" --offline --locked -e normal
done
```

None of these trees should contain `cpal`, `alsa`, `alsa-sys`, `opus`, `opusic-sys`, `webrtc`, `rtc`, `sonora` or `rubato`. A dependency-tree check does not prove that the target compiles. If `x86_64-unknown-linux-gnu` is already installed, also run `cargo check -p felan-voice-media --target x86_64-unknown-linux-gnu --offline --locked`.

The local Windows tree check succeeded with none of those crates. Both Linux tree commands stopped before producing a tree because Cargo attempted to download uncached `alsa v0.11.0` despite the macOS-only dependency declaration. Offline mode prevented the download. Neither Linux tree is verified by this run. Only `aarch64-apple-darwin` was installed, so no Linux compilation check ran.
