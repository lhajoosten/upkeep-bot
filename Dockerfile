FROM rust:1.100.0-slim-trixie@sha256:4b68057dc8c103af4fa66b5cd29f21b18afec79fadfcd8fb91e295e939f0690c AS build
WORKDIR /build
# ring compiles native cryptography for the static musl target.
RUN apt-get update \
    && apt-get install -y --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/*
ENV CC_x86_64_unknown_linux_musl=musl-gcc
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
# Build a static Linux executable with the repository's pinned toolchain.
RUN toolchain="$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)" \
    && rustup target add --toolchain "$toolchain" x86_64-unknown-linux-musl \
    && cargo "+$toolchain" build --locked --release --package upkeep-cli \
        --target x86_64-unknown-linux-musl
# Preserve crate notices and include the MPL-licensed crate's original source archive.
RUN set -eu; \
    mkdir -p /notices; \
    for crate in "$CARGO_HOME"/registry/src/*/*; do \
        for notice in "$crate"/LICENSE* "$crate"/LICENCE* "$crate"/NOTICE* "$crate"/COPYING*; do \
            [ -e "$notice" ] || continue; \
            mkdir -p "/notices/${crate##*/}"; \
            cp -r "$notice" "/notices/${crate##*/}/"; \
        done; \
    done; \
    cp "$CARGO_HOME"/registry/cache/*/version-ranges-*.crate /notices/; \
    install -d -m 1777 /runtime/tmp

FROM scratch
COPY --from=build /build/target/x86_64-unknown-linux-musl/release/upkeep /usr/local/bin/upkeep
COPY --from=build /runtime/ /
# Include locked build inputs for Rust SBOM discovery in the static image.
COPY Cargo.lock /usr/share/doc/upkeep/Cargo.lock
COPY LICENSE /usr/share/doc/upkeep/LICENSE
COPY licenses/musl-COPYRIGHT /usr/share/doc/upkeep/third-party/musl-COPYRIGHT
COPY licenses/node-semver-ISC /usr/share/doc/upkeep/third-party/node-semver-ISC
COPY --from=build /notices/ /usr/share/doc/upkeep/third-party/

ARG UPKEEP_VERSION
ARG SOURCE_REVISION
LABEL org.opencontainers.image.title="Upkeep" \
      org.opencontainers.image.source="https://github.com/lhajoosten/upkeep-bot" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="${UPKEEP_VERSION}" \
      org.opencontainers.image.revision="${SOURCE_REVISION}"

ENV HOME=/tmp
WORKDIR /workspace
USER 1000:1000
ENTRYPOINT ["/usr/local/bin/upkeep"]
CMD ["--help"]
