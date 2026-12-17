# syntax=docker/dockerfile:1
FROM rust:1.85-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates
COPY apps ./apps
RUN cargo build --release -p inversor-hub -p capture

FROM debian:bookworm-slim
RUN useradd --uid 1000 --create-home --shell /usr/sbin/nologin hub \
    && mkdir -p /data && chown hub:hub /data
COPY --from=build /src/target/release/inversor-hub /usr/local/bin/hub
COPY --from=build /src/target/release/capture /usr/local/bin/capture
USER hub
WORKDIR /data
EXPOSE 18899 38899
ENTRYPOINT ["/usr/local/bin/hub"]
