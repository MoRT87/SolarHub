# syntax=docker/dockerfile:1
FROM rust:1.85-alpine AS build
RUN apk add --no-cache build-base musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY apps ./apps
# rust:alpine compila contra musl; la imagen final Alpine ya incluye musl.
RUN cargo build --release -p inversor-hub -p capture

FROM alpine:3.22
RUN apk add --no-cache ca-certificates \
    && adduser -D -u 1000 -h /data hub \
    && mkdir -p /data \
    && chown hub:hub /data
COPY --from=build /src/target/release/inversor-hub /usr/local/bin/hub
COPY --from=build /src/target/release/capture /usr/local/bin/capture
USER hub
WORKDIR /data
EXPOSE 18899 38899
ENTRYPOINT ["/usr/local/bin/hub"]
