FROM rust:1.100.0-bookworm

RUN apt-get update && apt-get install -y --no-install-recommends \
        binutils-mingw-w64-x86-64 g++-mingw-w64-x86-64-posix libssl-dev pkg-config python3 \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add x86_64-pc-windows-gnu \
    && useradd --create-home --uid 1000 checker \
    && install -d -o checker -g checker /work /tmp/felan-rust-target/w0

ENV CI=1 TZ=UTC \
    CARGO_TARGET_DIR=/tmp/felan-rust-target/w0 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 \
    CARGO_HOME=/tmp/felan-rust-target/w0/cargo-home RUSTUP_HOME=/usr/local/rustup \
    CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc-posix \
    CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc-posix \
    CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++-posix \
    AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar

USER checker
WORKDIR /work
