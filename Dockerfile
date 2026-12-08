FROM rust@sha256:c0a38f5662afdb298898da1d70b909af4bda4e0acff2dc52aea6360a9b9c6956 AS build
WORKDIR /src/calendar
RUN apt-get update && apt-get install -y --no-install-recommends musl-tools=1.2.5-3.1~deb13u1 && rm -rf /var/lib/apt/lists/*
COPY components/sdk-rust/ /src/sdk-rust/
COPY components/calendar/Cargo.toml components/calendar/Cargo.lock ./
COPY components/calendar/migrations/ migrations/
COPY components/calendar/src/ src/
RUN cargo test --locked && target="$(uname -m)-unknown-linux-musl" && rustup target add "$target" && \
    CC=musl-gcc cargo build --target "$target" --locked --release && \
    install -m 0555 "target/$target/release/fp-calendar" /fp-calendar

FROM scratch
COPY --from=build /fp-calendar /usr/local/bin/fp-calendar
USER 999:999
ENTRYPOINT ["/usr/local/bin/fp-calendar"]
