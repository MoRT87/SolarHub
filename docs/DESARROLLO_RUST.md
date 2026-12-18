# Desarrollo en Rust

## Toolchain

- `rustc` / `cargo` **1.85** (fijado con `rust-toolchain.toml`):

```toml
[toolchain]
channel = "1.85"
components = ["rustfmt", "clippy"]
```

## Workspace Cargo

```toml
# Cargo.toml (raíz)
[workspace]
resolver = "2"
members = [
  "crates/core",
  "crates/transport",
  "crates/adapters/eybond",
  "crates/adapters/pi30",        # previsto
  "crates/adapters/modbus-rtu",  # previsto
  "crates/hub",
  "apps/capture",
]
```

Paquetes actuales:

- `solarhub-core` (crates/core)
- `solarhub-transport` (crates/transport)
- `solarhub-adapter-eybond` (crates/adapters/eybond)
- `solarhub` (crates/hub) — binario `solarhub`
- `solarhub-capture` (apps/capture) — binario `capture`

### `crates/core`

Modelo canónico, almacén y traits comunes.

```rust
// adapters/base (en core)
#[async_trait::async_trait]
pub trait Adapter: Send + Sync {
    fn name(&self) -> &'static str;
    fn brands(&self) -> &'static [&'static str];
    fn capabilities(&self) -> Capabilities;

    /// Bucle principal: emite medidas por `emit` hasta cancelación.
    async fn run(&self, emit: mpsc::Sender<Measurement>) -> anyhow::Result<()>;

    /// Solo si `capabilities().control`.
    async fn write(&self, _key: &str, _value: MetricValue) -> anyhow::Result<()> {
        anyhow::bail!("control no soportado por {}", self.name())
    }
}
```

- `Measurement`, `Metrics` (mapa tipado o `serde_json::Map` con claves
  canónicas), `DeviceConfig`.
- Almacén: `trait Store` con implementación SQLite (`sqlx` modo runtime o
  `rusqlite` síncrono tras `spawn_blocking`).
- Errores con `thiserror` en librerías; `anyhow` en binarios.
- Logs con `tracing` + `tracing-subscriber` (JSON opcional).

### Dependencias previstas

| Uso | Crate |
|-----|-------|
| Async / runtime | `tokio` |
| Bytes / parseo | `bytes`, `nom` o `binrw` |
| Serialización | `serde`, `serde_json` |
| Fechas | `chrono` o `time` |
| HTTP/API/WS | `axum`, `tower-http`, `tokio-tungstenite` |
| SQLite | `sqlx` (SQLite) o `rusqlite` |
| MQTT | `rumqttc` |
| Serial / Modbus | `tokio-serial`, `tokio-modbus` |
| HTTP cliente (nubes) | `reqwest` |
| BLE (futuro) | `btleplug` |
| CLI | `clap` |
| Errores / logs | `thiserror`, `anyhow`, `tracing` |

## Convenciones

- `cargo fmt --all` y `cargo clippy --workspace --all-targets -- -D warnings`
  antes de commit (si no están instalados: `rustup component add rustfmt clippy`
  o el paquete equivalente del sistema).
- Tests de parser con fixtures en `tests/fixtures/*.hex` (tramas de ejemplo
  saneadas); nunca hardcodear bytes dispersos en el código.
- Módulos por protocolo aislados; `core` no importa ningún adaptador.
- Sin secretos ni identificadores reales (IPs, MACs, números de serie) en el
  repo: usar `.env`, variables de entorno y placeholders en la documentación.

## Laboratorio Python (no es producto)

- Carpeta `lab/` ignorada por git (`lab/` en `.gitignore`) para scripts
  desechables de análisis: hexdump, probar hipótesis de offsets, comparar
  lecturas con la app, generar fixtures.
- Los hallazgos se trasladan a tests Rust y a `docs/PROTOCOLOS_EYBOND.md`.
- Los scripts de referencia de la comunidad (`ha-eybond-local`,
  `ha-dessmonitor`, `mpp-solar`) son Python: se usan como documentación, no se
  copian al proyecto.

## Comandos

```bash
cargo build --workspace
cargo run -p solarhub-capture -- --listen 0.0.0.0:18899 --out captures/eybond.jsonl
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p solarhub -- --raw-log data/raw.jsonl
```

El binario `solarhub` lee `SOLARHUB_MODE`, `SOLARHUB_RAW_LOG`,
`SOLARHUB_DECODED_LOG`, `SOLARHUB_DEVICE_ID`, `SOLARHUB_DB`,
`SOLARHUB_API_LISTEN`, `SOLARHUB_API_TOKEN`, `SOLARHUB_API_DISABLE`,
`SOLARHUB_AUTH_USER`, `SOLARHUB_AUTH_PASSWORD`, `SOLARHUB_DEVICES_CONFIG`,
`SOLARHUB_ALARMS_CONFIG`,
`SOLARHUB_AUTOMATIONS_CONFIG`, `SOLARHUB_POLL_INTERVAL_SECS`,
`SOLARHUB_PRIMARY_LISTEN`, `SOLARHUB_PRIMARY_UPSTREAM`,
`SOLARHUB_SECONDARY_LISTEN`, `SOLARHUB_SECONDARY_UPSTREAM` y
`SOLARHUB_SECONDARY_DISABLE` (o sus flags CLI equivalentes).

## Dockerfile (esquema)

```dockerfile
FROM rust:1.85-alpine AS build
RUN apk add --no-cache build-base musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY apps ./apps
RUN cargo build --release -p solarhub -p solarhub-capture

FROM alpine:3.22
RUN apk add --no-cache ca-certificates curl \
    && adduser -D -u 1000 -h /data hub \
    && mkdir -p /data && chown hub:hub /data
COPY --from=build /src/target/release/solarhub /usr/local/bin/solarhub
COPY --from=build /src/target/release/capture /usr/local/bin/capture
USER hub
WORKDIR /data
EXPOSE 18899 38899 8000
ENTRYPOINT ["/usr/local/bin/solarhub"]
```

Notas:
- `rust:alpine` compila contra **musl**; el binario enlaza dinámicamente contra
  `musl` (incluida en `alpine:3.22`), así que la imagen final no necesita
  librerías extra. Imagen resultante: ~15 MB.
- `curl` en runtime se usa para el webhook HTTP opcional de alarmas.
- `rusqlite` se compila con SQLite embebido (`bundled`) usando `build-base` y
  `musl-dev` de la etapa de compilación; no requiere paquetes extra en runtime.
- Si se quisiera un binario 100 % estático (`scratch`), habría que usar
  `--target x86_64-unknown-linux-musl` con `crt-static` y
  `target-applies-to-host=false` para no romper las proc-macros.
- Añadir `ca-certificates` en runtime solo si se usan adaptadores con HTTPS.
- `.dockerignore` excluye `target/`, `data/`, `captures/`, `lab/` y `.git/`.

## Publicación en GHCR

`.github/workflows/docker-publish.yml` construye y publica la imagen en
`ghcr.io/mort87/solarhub` con:

- permisos `contents: read` y `packages: write` (usa `GITHUB_TOKEN`);
- login con `docker/login-action`;
- etiquetas con `docker/metadata-action`: `latest` en la rama por defecto,
  `sha-<commit>` y versiones semver para tags `v*`;
- caché de BuildKit (`type=gha`).

En local:

```bash
docker build -t solarhub:local .
SOLARHUB_IMAGE=solarhub:local docker compose up -d
docker compose pull && docker compose up -d   # con la imagen de GHCR
```

## Cross-compile ARM (si el destino es RPi/Orange Pi)

- Opción 1: compilar en el propio dispositivo (lento pero simple).
- Opción 2: `cargo-zigbuild` o `cross` con target `aarch64-unknown-linux-gnu`.
- Opción 3: `cargo build` en Docker `--platform linux/arm64` con buildx.
- Evitar dependencias con OpenSSL (usar `rustls`) para simplificar el enlace
  cruzado.
