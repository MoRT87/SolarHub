# Desarrollo en Rust

## Toolchain

- `rustc` / `cargo` **1.85.1** ya instalados en `MoRT-Laptop`.
- Fijar versión con `rust-toolchain.toml`:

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
  "crates/adapters/pi30",
  "crates/adapters/modbus-rtu",
  "crates/hub",
  "apps/capture",
]
```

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
  antes de commit.
- Tests de parser con fixtures en `tests/fixtures/*.hex` (tramas reales
  capturadas); nunca hardcodear bytes dispersos en el código.
- Módulos por protocolo aislados; `core` no importa ningún adaptador.
- Sin secretos en el repo: `.env` + variables de entorno.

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
cargo run -p capture -- --listen 18899 --out captures/eybond.jsonl
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p hub
```

## Dockerfile (esquema)

```dockerfile
FROM rust:1.85 AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p hub

FROM gcr.io/distroless/cc-debian12
COPY --from=build /src/target/release/hub /usr/local/bin/hub
EXPOSE 8000 18899 38899
ENTRYPOINT ["/usr/local/bin/hub"]
```

## Cross-compile ARM (si el destino es RPi/Orange Pi)

- Opción 1: compilar en el propio dispositivo (lento pero simple).
- Opción 2: `cargo-zigbuild` o `cross` con target `aarch64-unknown-linux-gnu`.
- Opción 3: `cargo build` en Docker `--platform linux/arm64` con buildx.
- Evitar dependencias con OpenSSL (usar `rustls`) para simplificar el enlace
  cruzado.
