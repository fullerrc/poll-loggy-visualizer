# syntax=docker/dockerfile:1
FROM rust:1.100-bookworm AS builder
WORKDIR /build

# Compile dependencies against an empty program first, so source changes don't rebuild them.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
  && cargo build --release --locked \
  && rm -r src

COPY src ./src
COPY static ./static
# Cargo compares timestamps, and copied files keep their older ones.
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /build/target/release/poll-loggy-visualizer /app/poll-loggy-visualizer
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
  CMD ["/app/poll-loggy-visualizer", "healthcheck"]
ENTRYPOINT ["/app/poll-loggy-visualizer"]
