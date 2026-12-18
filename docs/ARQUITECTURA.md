# Arquitectura (Rust)

## Vista general

```
        VLAN pública / invitados (ej.)               VLAN privada / servidores (ej.)
┌──────────────────────────────┐   dst-nat estrecho   ┌──────────────────────────────────────┐
│ Inversor + dongle EyBond     │   (solo 18899/38899) │  solarhub (binario Rust / Docker)    │
│ <INVERTER_IP>                │ ───────────────────▶ │                                      │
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

El diagrama usa redes de ejemplo: SolarHub no depende de una topología
concreta, solo de que el router pueda redirigir el tráfico saliente del dongle
hacia el host del hub.

## Crates

| Crate | Responsabilidad | Dependencias clave |
|-------|-----------------|--------------------|
| `solarhub-core` | Modelo canónico (`Measurement`, métricas), `trait Adapter`, `trait Transport`, config, almacenamiento, eventos. | `serde`, `serde_json`, `thiserror`, `tracing`, `sqlx`/`rusqlite`, `chrono` |
| `solarhub-transport` | Implementaciones de transporte reutilizables: relay TCP, cliente TCP, serial, MQTT. | `tokio`, `tokio-serial`, `rumqttc`, `bytes` |
| `solarhub-adapter-eybond` | Protocolo EyBond: línea AT + frames binarios; modo relay y modo servidor local. | `bytes`, `nom` o `binrw`, `tokio` |
| `solarhub-adapter-pi30` (previsto) | Comandos ASCII PI30/PI18 (Axpert/MUST/PowMr). | `tokio-serial` |
| `solarhub-adapter-modbus-rtu` (previsto) | Modbus RTU/TCP + mapas de registros por marca/modelo. | `tokio-modbus`, `serde` |
| `solarhub` | Binario: arranca transportes+adaptadores, escribe en almacén, sirve API/WS, publica MQTT. | `axum`, `tokio`, `tower-http` |
| `solarhub-capture` | Utilidad CLI de captura a JSONL. | `tokio`, `serde_json` |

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
  "ts": "2026-01-01T12:00:00Z",
  "device_id": "inverter-01",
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
- Convención de signos: `grid_power_w > 0` = importación de red (`< 0` =
  exportación); `battery_power_w`/`battery_current_a > 0` = descarga de
  batería (`< 0` = carga).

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
- `POST /api/v1/devices/{id}/write` (control en adaptadores con `control`)
- `GET /api/v1/adapters` (adaptadores registrados)
- `GET /api/v1/alarms` (alarmas activas + eventos recientes)
- `GET /api/v1/auth/status`, `POST /api/v1/auth/login`,
  `POST /api/v1/auth/logout` (login por sesión/cookie)
- `WS /api/v1/live`
- `GET /api/v1/health`
- MQTT: `solarhub/<device_id>/state` (JSON) + `homeassistant/...` discovery.

## Despliegue

- Docker multietapa sobre **Alpine**: compilación en `rust:1.85-alpine`
  (musl) y runtime `alpine:3.22` con usuario sin privilegios (~15 MB).
- La imagen se publica en **GHCR** (`ghcr.io/mort87/solarhub`) mediante GitHub
  Actions; `docker-compose.yml` consume esa imagen por defecto.
- En producción, el mismo binario/compose puede correr en un mini-PC,
  Raspberry Pi u Orange Pi dentro de la VLAN privada (ver
  `docs/DESARROLLO_RUST.md` para cross-compile ARM).
- Un único proceso `solarhub` hace de todo en el MVP; los adaptadores que
  requieran hardware (serial) pueden ir como proceso/contenedor separado
  compartiendo BD o API interna.
- Reverse proxy opcional (Caddy/Nginx) o VPN para publicar el dashboard con
  autenticación sin exponer el hub directamente a internet.
