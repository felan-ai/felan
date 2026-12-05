FROM debian:bookworm-slim AS smoke
RUN apt-get update && apt-get install -y --no-install-recommends libssl3 \
    && rm -rf /var/lib/apt/lists/*

FROM node:22.23.4-bookworm-slim AS node
FROM rust:1.100.0-bookworm

RUN dpkg --add-architecture amd64 && apt-get update && apt-get install -y --no-install-recommends \
        g++-x86-64-linux-gnu git libpcre2-dev libssl-dev libssl-dev:amd64 locales pkg-config procps python3 sqlite3 tmux \
    && rm -rf /var/lib/apt/lists/* \
    && localedef -i en_US -f UTF-8 en_US.UTF-8

RUN CARGO_HOME=/tmp/ripgrep-cargo cargo install --locked --version 14.1.1 --features pcre2 --jobs 2 --root /usr/local ripgrep \
    && rm -rf /tmp/ripgrep-cargo \
    && ln -s /usr/local/bin/rg /usr/bin/rg

COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/include/node /usr/local/include/node
COPY --from=node /usr/local/lib/node_modules/npm /usr/local/lib/node_modules/npm
RUN ln -s /usr/local/bin/node /usr/bin/node \
    && ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && npm install --global --no-audit --no-fund pnpm@9.15.5 \
    && rustup target add x86_64-unknown-linux-gnu \
    && useradd --create-home --uid 1000 checker \
    && install -d -o checker -g checker /work /tmp/felan-rust-target/l0

ENV LANG=en_US.UTF-8 TZ=UTC CI=1 \
    CARGO_TARGET_DIR=/tmp/felan-rust-target/l0 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 \
    CARGO_HOME=/tmp/felan-rust-target/l0/cargo-home RUSTUP_HOME=/usr/local/rustup \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    CXX_x86_64_unknown_linux_gnu=x86_64-linux-gnu-g++ \
    AR_x86_64_unknown_linux_gnu=x86_64-linux-gnu-ar \
    CFLAGS_x86_64_unknown_linux_gnu=-I/usr/include/x86_64-linux-gnu \
    PKG_CONFIG_LIBDIR_x86_64_unknown_linux_gnu=/usr/lib/x86_64-linux-gnu/pkgconfig \
    PKG_CONFIG_SYSROOT_DIR_x86_64_unknown_linux_gnu=/ \
    npm_config_nodedir=/usr/local

COPY run.sh /usr/local/bin/linux-check
USER checker
WORKDIR /work
