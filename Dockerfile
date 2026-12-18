# Calendar backend workload image: a static musl binary in an empty (scratch) image.
# Builds natively for the runner's architecture; CI builds linux/amd64 and linux/arm64.
FROM rust@sha256:c0a38f5662afdb298898da1d70b909af4bda4e0acff2dc52aea6360a9b9c6956 AS build
RUN apt-get update && apt-get install -y --no-install-recommends musl-tools=1.2.5-3.1~deb13u1 && rm -rf /var/lib/apt/lists/*
ENV CARGO_BUILD_JOBS=4
WORKDIR /src
# Build dependencies first (including the SDK at its pinned platform commit) so source edits reuse the layer.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && printf "fn main() {}\n" >src/main.rs
RUN target="$(uname -m)-unknown-linux-musl" && rustup target add "$target" && \
    CC=musl-gcc cargo build --target "$target" --locked --release
COPY migrations migrations
COPY src src
RUN target="$(uname -m)-unknown-linux-musl" && touch src/main.rs && \
    CC=musl-gcc cargo build --target "$target" --locked --release && \
    install -m 0555 "target/$target/release/fp-calendar" /fp-calendar

# Unit tests: `docker build --target test .` reuses the cached dependency layers above.
FROM build AS test
RUN target="$(uname -m)-unknown-linux-musl" && CC=musl-gcc cargo test --target "$target" --locked --release

FROM scratch AS runtime
COPY --from=build /fp-calendar /usr/local/bin/fp-calendar
COPY LICENSE NOTICE THIRD_PARTY_LICENSES.md /usr/share/licenses/fp-calendar/
USER 999:999
ENTRYPOINT ["/usr/local/bin/fp-calendar"]
