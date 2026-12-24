FROM scratch AS runtime
WORKDIR /agent
USER 65532:65532
ENV ADDR=0.0.0.0
# The allocator gives freed memory back at once. A thread otherwise keeps it, so the container needs
# about twice as much. Decisions that bring entities are some 25 % slower in exchange.
ENV MIMALLOC_PURGE_DELAY=0
EXPOSE 8180
ENTRYPOINT ["/agent/cedar-agent"]

# CI scans and packages the exact static binary produced for each architecture.
FROM runtime AS prebuilt
ARG TARGETARCH
COPY --chmod=0555 target/${TARGETARCH}/release/cedar-agent /agent/cedar-agent

FROM rust:1.100.1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS build
WORKDIR /agent
RUN apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends musl-tools \
    && rustup target add "$(uname -m)-unknown-linux-musl" \
    && cargo install --locked --version 0.7.8 cargo-auditable
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN target="$(uname -m)-unknown-linux-musl" \
    && TARGET_CC=musl-gcc cargo auditable build --release --locked --target "$target" --bin cedar-agent \
    && cp "target/$target/release/cedar-agent" /agent/cedar-agent

FROM runtime AS agent
COPY --chmod=0555 --from=build /agent/cedar-agent /agent/cedar-agent
