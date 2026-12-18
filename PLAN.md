# Plan de implementación

Objetivo: servicio local escrito en **Rust** que recibe la telemetría de
inversores solares, la guarda y la publica (API + dashboard + MQTT), con
arquitectura de adaptadores para sumar otras marcas. El primer adaptador es
EyBond (dongle WFBLE.DTU.Module, habitual en MUST y otras marcas).

## Principios

1. **Local-first**: si la nube del fabricante deja de funcionar o cambia,
   seguimos teniendo los datos en casa.
2. **No destructivo**: primero observamos (relay transparente), luego
   decodificamos, luego sustituimos.
3. **Estrecho en red**: solo se abre lo imprescindible en el router y no se
   expone la red privada.
4. **Un adaptador = un módulo/crate**: el núcleo no conoce marcas.
5. **Datos crudos siempre**: guardar las tramas originales (hex) además de los
   valores interpretados; así se puede re-decodificar sin volver a capturar.
6. **Rust para el producto, Python solo como laboratorio desechable** para
   ingeniería inversa del protocolo (scripts fuera del repo; los fixtures que
   produzcan sí entran en `tests/`).

## Estado de ejecución

- ✅ **F0** — workspace Cargo, capturador, Dockerfile/compose, reglas ejemplo.
- 🟡 **F1** — código del relay y pruebas completos; falta desplegar y validar
  24 h con un inversor real.
- ✅ **F2** — canal binario Modbus RTU, reensamblado de tramas, mapa MUST
  PV/PH18/PV3900 decodificado a modelo canónico y tests con fixture.
- 🟡 **F3** — SQLite WAL, API REST, SSE, token opcional y dashboard mínimo
  implementados; falta MQTT opcional y pulir el dashboard.
- ✅ **F4** — servidor EyBond local puro (`--mode local`), handshake AT, sondeo
  Modbus RTU y heartbeat; probado con dongle simulado.
- ✅ **F5** — adaptadores PI30 y Modbus TCP genérico con perfiles JSON,
  registro por `devices.json`; probado con servidores simulados (hardware real
  pendiente).
- ✅ **F6 MVP** — control API, alarmas (umbral + pérdida de datos + webhook),
  automatizaciones básicas; probado con mocks.

## Fases

### F0 — Workspace Cargo, esqueleto y captura reproducible (≈ 1 día)

- Workspace Cargo (`crates/hub`, `crates/core`, `crates/transport`,
  `crates/adapters/*`, `apps/capture`), ver `docs/DESARROLLO_RUST.md`.
- `docker-compose.yml` usando la imagen publicada en GHCR y build multi-stage
  en Alpine.
- Utilidad `capture` (Rust) que escucha en un puerto y vuelca a JSONL:
  timestamp, dirección, longitudes y hex.
- Los fixtures de pruebas se guardan en el repo como hex versionado.

**Aceptación**: `cargo build --workspace` y `docker compose up` levantan el
servicio y escriben JSONL.

### F1 — Relay transparente EyBond (≈ 1–2 días)  ← primer hito real

- Servicio TCP en `0.0.0.0:18899` (y `38899`) con `tokio` que:
  1. acepta la conexión del dongle,
  2. abre conexión al servidor real de EyBond,
  3. reenvía bytes en ambos sentidos sin modificarlos,
  4. parsea una copia del flujo y guarda las tramas (AT + binarias) en JSONL/SQLite.
- Reglas de red en el router (ver `docs/RED_Y_SEGURIDAD.md`):
  `dst-nat` de los endpoints de EyBond (`iot.eybond.com:18899` y
  `iot3.eybond.com:38899`) al host del servicio + `accept` bidireccional
  estrecho entre la IP del inversor y el hub.
- Verificar que el dongle reconecta solo y que la app oficial sigue viendo el
  inversor (el relay no rompe la app).

**Aceptación**: durante 24 h el flujo pasa por el relay, la app oficial sigue
funcionando y se obtienen tramas guardadas cada ~1–5 min.

**Riesgo**: si el servicio cae, el dongle pierde conexión. Mitigación:
`restart: unless-stopped`, healthcheck y, opcionalmente, un "passthrough sin
log" si falla el parser.

### F2 — Decodificación del protocolo EyBond (≈ 2–6 días, iterativo)

- Canal AT (texto) y canal binario: **Modbus RTU estándar** (slave `0x04`,
  función `0x03`) que el dongle reenvía al inversor por UART. Parser con CRC y
  reensamblado de stream en `crates/adapters/eybond/src/modbus.rs`.
- Mapa de registros MUST PV/PH18/PV3900 implementado en
  `crates/adapters/eybond/src/must.rs`, con correlación petición/respuesta y
  salida a `Measurement` (`data/decoded.jsonl`).
- Tests sobre fixture de sesión completa; valores pendientes de contrastar con
  app/pantalla cuando sea posible (`load_percent`, `bms_battery_current_a`).
- Documentado en `docs/PROTOCOLOS_EYBOND.md`.

**Aceptación**: `pv_power`, `battery_voltage`, `battery_soc`, `load_power`,
`grid_power`, `mode` y totales de energía coinciden con la app (±1 unidad)
[pendiente de validación visual en campo].

**Plan B** si la decodificación se atasca: leer el inversor por su puerto
RS485/USB con un adaptador USB-RS485 (F5), que es protocolo conocido
(Modbus/PI30).

### F3 — Núcleo: normalización, almacenamiento y API (≈ 1–2 días)

- Modelo canónico (`serde`) + **SQLite WAL** (`rusqlite`, tablas `devices`,
  `raw_frames`, `samples`) implementados en `solarhub-core`.
- API REST con `axum`: `/api/v1/health`, `/api/v1/devices`,
  `/api/v1/devices/{id}/latest`, `/api/v1/devices/{id}/series`.
- SSE en `/api/v1/events` para tiempo real.
- Dashboard web mínimo en `/` (responsive, gráfica de potencias y tabla de
  métricas) [ampliado luego con flujo de energía, KPIs, histórico interactivo,
  login y panel de alarmas].
- Autenticación: login usuario/contraseña con cookie de sesión
  (`SOLARHUB_AUTH_USER` / `SOLARHUB_AUTH_PASSWORD`) y token API opcional.
- Pendiente: MQTT opcional con autodescubrimiento Home Assistant (`rumqttc`).

**Aceptación**: ver gráfica y último valor en el móvil desde la LAN; datos
consultables por API con token.

### F4 — Modo local puro (≈ 1–2 días, opcional)

- `SOLARHUB_MODE=local`: el hub hace de servidor EyBond, contesta/realiza el
  handshake AT (`DTUPN`, `ATVER`, `FWVER`, `WFSS`, `BTSSS`, `CLDSRVHOST1`,
  `UART`, `ENUPMODE`, `SYST`, `HTBT`) y sondea los bloques Modbus RTU al dongle
  (`crates/adapters/eybond/src/local.rs`).
- No requiere conexión a internet; el dongle solo necesita WiFi local.
- Probado con un dongle simulado; falta validar con el dongle real (apuntar
  `AT+CLDSRVHOST1` al hub o `dst-nat`).

**Aceptación**: con la WAN cortada, el inversor sigue reportando al servicio
[pendiente de validación con hardware].

### F5 — Segundo adaptador / multi-marca (≈ 2–3 días)

- `trait Adapter` en `solarhub-core` y adaptadores enchufables:
  - `solarhub-adapter-pi30`: codec PI30/PI18 (CRC XMODEM con ajuste), `QPIGS`
    y `QMOD` sobre TCP (`crates/adapters/pi30`).
  - `solarhub-adapter-modbus`: Modbus TCP genérico con perfiles JSON
    (u16/s16/u32/s32, escritura FC06) (`crates/adapters/modbus`).
- Configuración de dispositivos en `data/devices.json` (ver
  `devices.example.json` y `profiles/deye_lv.json`).
- Probado con servidores TCP simulados y en dashboard con múltiples
  dispositivos; falta probar con hardware real.

**Aceptación**: dos dispositivos de marcas distintas conviviendo en el mismo
dashboard [validado con mocks; pendiente hardware].

### F6 — Control, alarmas y automatización (≈ 1–2 días)

- Control: `POST /api/v1/devices/{id}/write` para adaptadores con
  `capabilities().control` (Modbus FC06 implementado).
- Alarmas (`data/alarms.json`): reglas por umbral, pérdida de datos y webhook
  HTTP opcional; API `/api/v1/alarms`.
- Automatizaciones (`data/automations.json`): condición → acción `log`/`write`
  con cooldown.
- Dashboard muestra alarmas activas.
- Probado con mocks; las escrituras reales sobre inversores deben validarse
  antes de usarlas en producción.

## Reparto estimado

| Fase | Esfuerzo | Bloqueante |
|------|----------|-----------|
| F0 | 1 d | — |
| F1 | 1–2 d | entorno de red con redirección al hub |
| F2 | 2–6 d | F1 + app/pantalla para correlacionar |
| F3 | 1–2 d | F2 (o datos sintéticos) |
| F4 | 1–2 d | F2 |
| F5 | 2–3 d | hardware USB-RS485 (opcional) |
| F6 | 1–2 d | F5 |

## Estructura de repo

```
solarhub/
├── README.md
├── PLAN.md
├── Cargo.toml               # workspace
├── rust-toolchain.toml
├── docker-compose.yml       # usa ghcr.io/mort87/solarhub
├── Dockerfile               # multi-stage Alpine -> runtime mínimo
├── .env.example
├── .github/workflows/       # build y publicación en GHCR
├── docs/
├── crates/
│   ├── core/                # modelo canónico, storage, trait Adapter, config
│   ├── transport/           # tcp-relay, tcp-client, serial, mqtt
│   ├── adapters/
│   │   ├── eybond/          # relay/servidor EyBond
│   │   ├── pi30/            # Axpert/MUST/PowMr (previsto)
│   │   └── modbus-rtu/      # RS485 genérico + mapas por marca (previsto)
│   └── hub/                 # binario solarhub: ingest + API + WS + MQTT
├── apps/
│   └── capture/             # utilidad de captura JSONL
├── deploy/
│   └── mikrotik/            # reglas .rsc de ejemplo
├── tests/fixtures/          # tramas en hex para tests del parser
└── lab/                     # (gitignored) scripts Python desechables de análisis
```

## Riesgos y mitigaciones

| Riesgo | Impacto | Mitigación |
|--------|---------|------------|
| Protocolo binario EyBond sin documentar | Alto | Relay + log crudo desde el día 1; laboratorio Python para F2; plan B RS485; proyectos de la comunidad como referencia. |
| El relay cae y deja al dongle sin nube | Medio | `restart: unless-stopped`, healthcheck, watchdog; modo passthrough mínimo. |
| Reglas del router mal puestas exponen la VLAN privada | Alto | Reglas por IP/puerto concretos, con comentario y rollback documentado; alternativa a medio plazo: VLAN IoT dedicada. |
| Cambios de EyBond en el servidor | Medio | Modo local puro (F4) elimina la dependencia. |
| Datos de la app no coinciden con el frame | Medio | Guardar crudos y calibrar contrastando con pantalla y app. |
| Curva de Rust / tiempos de compilación | Bajo | Workspace dividido para compilar por partes; Python solo para explorar. |
