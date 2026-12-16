# Arquitectura (Rust)

## Vista general

```
                 VLAN pública (10.10.0.0/23)                     VLAN privada (10.128.197.0/24)
┌──────────────────────────────┐   dst-nat estrecho   ┌──────────────────────────────────────┐
│ Inversor MUST + dongle       │   (solo 18899/38899) │  inversor_hub (binario Rust / Docker) │
│ EyBond WFBLE 10.10.0.14      │ ───────────────────▶ │                                      │
│  TCP saliente :18899, :38899 │                      │  ┌────────────┐   ┌────────────────┐ │
└──────────────────────────────┘                      │  │ adapters/  │──▶│ núcleo         │ │
                 │                                    │  │  eybond    │   │ normaliza      │ │
                 │ si relay: reenvía                  │  │  modbus    │   │ almacena (SQLite)│ │
                 ▼                                    │  │  pi30 ...  │   │ API/WS/MQTT    │ │
        iot.eybond.com:18899                          │  └────────────┘   └───────┬────────┘ │
        (nube oficial, opcional)                      │                            │          │
                                                      │                    ┌───────▼────────┐ │
                                                      │                    │ dashboard web  │ │
                                                      │                    │ (móvil/PWA)    │ │
                                                      │                    └────────────────┘ │
                                                      └──────────────────────────────────────┘
                                                                         │
                                                                    Home Assistant / MQTT
```

## Crates

| Crate | Responsabilidad | Dependencias clave |
|-------|-----------------|--------------------|
| `core` | Modelo canónico (`Measurement`, métricas), `trait Adapter`, `trait Transport`, config, almacenamiento, eventos. | `serde`, `serde_json`, `thiserror`, `tracing`, `sqlx`/`rusqlite`, `chrono` |
| `transport` | Implementaciones de transporte reutilizables: relay TCP, cliente TCP, serial, MQTT. | `tokio`, `tokio-serial`, `rumqttc`, `bytes` |
| `adapters/eybond` | Protocolo EyBond: línea AT + frames binarios; modo relay y modo servidor local. | `bytes`, `nom` o `binrw`, `tokio` |
| `adapters/pi30` | Comandos ASCII PI30/PI18 (Axpert/MUST/PowMr). | `tokio-serial` |
| `adapters/modbus-rtu` | Modbus RTU/TCP + mapas de registros por marca/modelo. | `tokio-modbus`, `serde` |
| `hub` | Binario: arranca transportes+adaptadores, escribe en almacén, sirve API/WS, publica MQTT. | `axum`, `tokio`, `tower-http` |
| `apps/capture` | Utilidad CLI de captura a JSONL. | `tokio`, `serde_json` |

## Componentes

1. **Transportes** (cómo llegan los bytes)
   - `tcp-relay`: acepta conexión entrante del dongle (modo nube+local) o
     actúa de servidor final (modo local puro).
   - `tcp-client`: conexión saliente a un logger/convertidor (p. ej. Solarman V5).
   - `serial`: RS485/USB (`/dev/ttyUSB0`) con `tokio-serial`.
   - `modbus`: Modbus RTU sobre serial o Modbus TCP.
   - `mqtt`: suscripción a temas de gateways propios.
   - `http-poll`: polling de APIs de nube (Victron VRM, Growatt, etc.).

2. **Adaptadores de protocolo** (cómo se interpretan)
   - Reciben bytes/muestras del transporte y emiten `Measurement` por un canal
     `tokio::sync::mpsc`.
   - Declaran capacidades: `read`, `control`, `modelos_soportados`.
   - Un adaptador no conoce el resto del sistema: solo el trait de `core`.

3. **Núcleo**
   - **Normalizador**: traduce a modelo canónico + guarda crudo.
   - **Almacén**: SQLite (WAL) en MVP; migrable a PostgreSQL/Timescale.
   - **API REST + WebSocket/SSE**.
   - **Publicador MQTT** (autodescubrimiento HA opcional).
   - **Motor de reglas/alertas** (fase 6).

4. **Dashboard**
   - Web responsive/PWA con última lectura, gráficas 24 h/7 d/30 d, estado de
     conectividad del dongle y de cada adaptador.

## Modelo canónico

```jsonc
{
  "ts": "2026-12-16T17:30:00-04:00",
  "device_id": "must-01",
  "brand": "MUST",
  "model": "desconocido",
  "adapter": "eybond",
  "source": "relay",            // relay | local | serial | cloud
  "quality": "ok",              // ok | partial | raw
  "metrics": {
    "pv1_power_w": 0,
    "pv2_power_w": 0,
    "pv_total_power_w": 0,
    "battery_voltage_v": 52.4,
    "battery_current_a": 5.1,
    "battery_power_w": 267,
    "battery_soc_pct": 78,
    "grid_voltage_v": 230.1,
    "grid_frequency_hz": 50.0,
    "grid_power_w": 0,
    "load_power_w": 420,
    "inverter_power_w": 415,
    "ac_output_voltage_v": 230.0,
    "ac_output_frequency_hz": 50.0,
    "temperature_c": 38.0,
    "inverter_mode": "SBU",
    "fault_code": 0,
    "energy_pv_total_kwh": 1234.5,
    "energy_load_total_kwh": 987.6,
    "energy_battery_charge_kwh": 320.1,
    "energy_battery_discharge_kwh": 310.0
  },
  "raw": {
    "frame_hex": "04034000...",
    "decoder": "eybond-v0"
  }
}
```

- Solo se rellenan las métricas conocidas; el resto se omiten.
- `raw` se guarda siempre (con retención) para re-decodificar sin recapturar.

## Esquema de datos (MVP SQLite)

```sql
CREATE TABLE devices (
  id TEXT PRIMARY KEY, brand TEXT, model TEXT, adapter TEXT,
  transport TEXT, meta_json TEXT, created_at TEXT
);
CREATE TABLE samples (
  id INTEGER PRIMARY KEY,
  device_id TEXT NOT NULL,
  ts TEXT NOT NULL,
  quality TEXT,
  metrics_json TEXT NOT NULL,
  raw_frame_id INTEGER
);
CREATE INDEX ix_samples_dev_ts ON samples(device_id, ts);
CREATE TABLE raw_frames (
  id INTEGER PRIMARY KEY,
  device_id TEXT, ts TEXT, direction TEXT,
  stream TEXT,            -- at | binary | unknown
  hex TEXT, length INTEGER
);
CREATE TABLE events (
  id INTEGER PRIMARY KEY, ts TEXT, device_id TEXT, kind TEXT, detail_json TEXT
);
```

Política de retención inicial: crudos 14 días; muestras cada 1–5 min 1 año;
agregados horarios permanentes.

## API propuesta

- `GET /api/v1/devices`
- `GET /api/v1/devices/{id}/latest`
- `GET /api/v1/devices/{id}/series?from=&to=&fields=&step=1m|1h`
- `GET /api/v1/devices/{id}/raw?limit=`
- `POST /api/v1/devices` (alta de adaptador/transporte)
- `WS /api/v1/live`
- `GET /api/v1/health`
- MQTT: `inversor_hub/<device_id>/state` (JSON) + `homeassistant/...` discovery.

## Despliegue

- Docker multietapa: compilación en `rust:1.85` y runtime mínimo
  (`gcr.io/distroless/cc-debian12` o `debian:bookworm-slim`, o binario `musl`
  estático sobre `scratch`).
- Desarrollo en el host actual (`MoRT-Laptop`, Debian 13, rustc 1.85.1); en
  producción, el mismo binario/compose en un mini-PC/Raspberry/Orange Pi de la
  VLAN privada (ver `docs/DESARROLLO_RUST.md` para cross-compile ARM).
- Un único proceso `hub` hace de todo en el MVP; los adaptadores que requieran
  hardware (serial) pueden ir como proceso/contenedor separado compartiendo BD
  o API interna.
- Reverse proxy opcional en la red externa `carta_edge` (Caddy ya existente)
  para publicar el dashboard en un subdominio con autenticación.
