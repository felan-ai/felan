FROM debian:trixie-slim

RUN apt-get update && apt-get install -y --no-install-recommends wine64 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 1000 checker

USER checker
WORKDIR /work
