# macOS release linking

The link-check example references both native entry points. Building and inspecting it does not run either entry point or request device permissions.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo3
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
export CARGO=/opt/homebrew/bin/cargo
/opt/homebrew/bin/cargo build --locked -p felan-voice-media --release --example link-check
otool -L "$CARGO_TARGET_DIR/release/examples/link-check"
```

The local arm64 macOS build produced this output:

```text
/tmp/felan-rust-target/vo3/release/examples/link-check:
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
