FROM rust:1.98-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked --bin arara-operator

FROM debian:bookworm-slim
COPY --from=build /src/target/release/arara-operator /usr/local/bin/arara-operator
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/arara-operator"]
