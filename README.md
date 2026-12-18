# SolarHub

Servicio local-first de **telemetría solar multi-marca** escrito en **Rust**:
recibe, normaliza, almacena y publica los datos de inversores solares. Empieza
con inversores que usan un dongle **EyBond** (por ejemplo, MUST y otros
compatibles) y está diseñado para añadir más marcas mediante adaptadores
enchufables.

> Estado: **F0–F6 MVP implementados**: relay/servidor local EyBond,
> decodificación MUST, SQLite/API/dashboard, adaptadores PI30 y Modbus TCP,
> control, alarmas y automatizaciones. Pendiente la validación con hardware
> real (F1/F2/F4/F5/F6) y MQTT opcional. Ver [`PLAN.md`](PLAN.md).

## Objetivo

- Monitorizar el inversor desde el móvil y desde la LAN, **sin depender de la
  nube del fabricante** (o conviviendo con ella).
- Arquitectura **local-first**: el dato se captura en casa, se guarda y se
  publica; la nube es opcional.
- Añadir marcas/modelos nuevos como **adaptadores** sin tocar el núcleo.
- Encajar en redes segmentadas (VLAN privada / VLAN pública / hotspot) con
  reglas de firewall mínimas.
- Un único binario Rust de bajo consumo para el servicio (relay + almacén + API
  + MQTT), desplegable en Docker o en un mini-PC/RPi.

## Documentos

| Documento | Contenido |
|-----------|-----------|
| [`PLAN.md`](PLAN.md) | Plan de implementación por fases, entregables y criterios de aceptación. |
| [`docs/ARQUITECTURA.md`](docs/ARQUITECTURA.md) | Componentes, crates, flujo de datos, modelo canónico, API, almacenamiento. |
| [`docs/DESARROLLO_RUST.md`](docs/DESARROLLO_RUST.md) | Workspace Cargo, crates, convenciones, comandos, Dockerfile y publicación en GHCR. |
| [`docs/DONGLE_EYBOND.md`](docs/DONGLE_EYBOND.md) | Ficha genérica del dongle EyBond WFBLE.DTU.Module y comandos AT observados. |
| [`docs/PROTOCOLOS_EYBOND.md`](docs/PROTOCOLOS_EYBOND.md) | Protocolo EyBond: transporte TCP, AT, tramas binarias, BLE. |
| [`docs/OTRAS_MARCAS.md`](docs/OTRAS_MARCAS.md) | Cómo se integran otras marcas (Modbus RTU/TCP, PI30/PI18, nubes…). |
| [`docs/RED_Y_SEGURIDAD.md`](docs/RED_Y_SEGURIDAD.md) | Redirección del tráfico del dongle con reglas mínimas y buenas prácticas. |
| [`docs/DECISIONES.md`](docs/DECISIONES.md) | ADR: decisiones tomadas y alternativas descartadas. |

## Idea en una frase

El dongle EyBond abre una conexión TCP saliente y persistente a
`iot.eybond.com:18899` (y `iot3.eybond.com:38899`). Poniendo un **relay TCP
local** en medio (con una regla `dst-nat` estrecha en el router) podemos **ver y
parsear todo el tráfico en tiempo real** sin dejar de reenviarlo a EyBond, de
modo que la app oficial sigue funcionando mientras nosotros guardamos los datos.
El mismo núcleo admite después adaptadores Modbus/RS485, MQTT o APIs de otras
marcas.

## Arranque rápido con Docker

La imagen se publica en GitHub Container Registry:

```bash
cp .env.example .env
docker compose pull
docker compose up -d
docker compose logs -f hub
```

`docker-compose.yml` usa por defecto `ghcr.io/mort87/solarhub:latest` y monta
`./data` para escribir `data/raw.jsonl`, `data/decoded.jsonl` y la base de
datos `data/solarhub.db`. Expone el relay en `18899`/`38899` y la API/dashboard
en `8000`. El contenedor corre como uid 1000 (`hub`): el directorio `data/`
del repo ya existe con esa propiedad habitual (si tu usuario local no es 1000,
ajusta permisos o usa un volumen con esa propiedad).

Dashboard: `http://<host>:8000/`. Para activar el login del dashboard define en
`.env`:

```bash
SOLARHUB_AUTH_USER=admin
SOLARHUB_AUTH_PASSWORD=una-contraseña-fuerte
```

Si la contraseña está vacía no se pide login (solo recomendable en red local de
confianza). El token de API (`SOLARHUB_API_TOKEN`) sigue funcionando para
clientes externos vía `Authorization: Bearer <token>` o `?token=<token>`.

## Dashboard

- **Login por sesión** (cookie `HttpOnly`) cuando se configura
  `SOLARHUB_AUTH_PASSWORD`; botón de salida y pantalla de acceso rediseñada.
- **Navegación por vistas**: Resumen, Histórico, Alarmas y Dispositivos.
- **Diagrama de flujo de energía**: Solar, Red, Batería, Inversor y Consumo con
  flechas animadas según la dirección real de la energía, **grosor proporcional
  a los W transferidos**, potencias, SOC,
  modo, temperaturas, totales de energía y **tiempo restante estimado de carga
  o descarga** (usa `battery_capacity_ah`/`battery_capacity_kwh`, SOC y
  potencia/corriente). En móvil se muestra una versión en tarjetas adaptada.
- **Tarjeta de batería** con anillo SOC, estado, ETA, tensión y corriente.
- **KPIs** de solar, consumo, red, inversor, temperatura y salida AC.
- **Gráfico histórico** interactivo con tooltip, selector de métrica (consumo,
  solar, batería, red, SOC, temperatura), rangos 1 h / 24 h / 7 d / 30 d y
  estadísticas de actual/mínimo/máximo/media.
- **Panel de alarmas** activas y línea temporal de eventos.
- **Vista de dispositivos y adaptadores** con estado y capacidades.
- **Tabla de todas las lecturas** con etiquetas legibles y unidades.
- Actualización en vivo por SSE (con polling de respaldo), tema claro/oscuro
  persistente y diseño responsive.

## Modos del adaptador EyBond

- `SOLARHUB_MODE=relay` (por defecto): relay transparente hacia la nube,
  captura cruda (`data/raw.jsonl`) y medidas (`data/decoded.jsonl`).
- `SOLARHUB_MODE=local`: servidor EyBond local puro; el hub hace el handshake
  AT y sondea los bloques Modbus al dongle sin salir a internet. Ajustar
  `SOLARHUB_POLL_INTERVAL_SECS` (por defecto 60 s).

## Dispositivos adicionales (F5)

Copiar [`devices.example.json`](devices.example.json) a `data/devices.json` y
adaptar direcciones/perfiles. Soporta:

- `adapter: "pi30"`: protocolo ASCII PI30/PI18 sobre TCP
  (`address: "host:8899"`), lectura `QPIGS` + `QMOD`.
- `adapter: "modbus"`: Modbus TCP genérico con perfil JSON embebido o
  `profile_file` (ver [`profiles/deye_lv.json`](profiles/deye_lv.json));
  soporta registros u16/s16/u32/s32 y escritura FC06 en registros marcados
  `"writable": true`.

## Alarmas, control y automatizaciones (F6)

- Alarmas: copiar [`alarms.example.json`](alarms.example.json) a
  `data/alarms.json`. Reglas por umbral (`gt/ge/lt/le/eq/ne`), pérdida de datos
  (`data_loss_seconds`) y webhook HTTP opcional (`webhook_url`, enviado con
  `curl`).
- Automatizaciones: copiar [`automations.example.json`](automations.example.json)
  a `data/automations.json`. Condición sobre métrica → acción `log` o `write`
  en un adaptador controlable, con `cooldown_seconds`.
- API de control: `POST /api/v1/devices/{id}/write` con
  `{"key":"...","value":"..."}` (solo adaptadores con `control: true`).
- API de estado: `GET /api/v1/adapters`, `GET /api/v1/alarms`.

Para trabajar con una build local:

```bash
docker build -t solarhub:local .
SOLARHUB_IMAGE=solarhub:local docker compose up -d
```

## Estado

- **F0** (workspace Cargo + capturador): hecho.
- **F1** (relay TCP + sniffing AT/binario + JSONL): código hecho y probado en
  local (`cargo test --workspace` + prueba de humo). Pendiente de validar en
  una red real con el dongle.
- **F2** (protocolo EyBond): canal binario **Modbus RTU** (slave 4, FC03),
  reensamblado de tramas, mapa **MUST PV/PH18/PV3900** y salida al modelo
  canónico (`data/decoded.jsonl`). Tests con sesión de ejemplo.
- **F3 MVP**: SQLite WAL (`data/solarhub.db`), API REST
  (`/api/v1/health`, `/api/v1/devices`, `/latest`, `/series`), SSE
  (`/api/v1/events`), login/sesión + token opcional y dashboard web renovado
  con flujo de energía, KPIs, gráfica histórica y alarmas. MQTT opcional
  pendiente.
- **F4**: servidor EyBond local puro (`--mode local`) con handshake AT,
  sondeo Modbus y heartbeat; probado con dongle simulado.
- **F5**: adaptadores `pi30` y `modbus` (Modbus TCP con perfiles JSON) y carga
  de `data/devices.json`; probado con servidores simulados. Validación con
  hardware real pendiente.
- **F6 MVP**: control por API (`POST .../write`), alarmas por umbral y pérdida
  de datos con webhook opcional, automatizaciones básicas y panel de alarmas.
- **Pendiente**: validación en campo 24 h, MQTT opcional con autodescubrimiento
  HA y pulido del dashboard.

## Uso en desarrollo

```bash
# tests
cargo test --workspace

# relay + decodificador + SQLite + API/dashboard
cargo run -p solarhub -- --raw-log data/raw.jsonl

# capturador suelto (solo escucha y vuelca)
cargo run -p solarhub-capture -- --listen 0.0.0.0:18899 --out captures/capture.jsonl
```

Opciones del relay: `--mode`, `--raw-log`, `--decoded-log`, `--device-id`,
`--db`, `--api-listen`, `--api-token`, `--api-disable`, `--devices-config`,
`--alarms-config`, `--automations-config`, `--poll-interval-secs`,
`--primary-listen`, `--primary-upstream`, `--secondary-listen`,
`--secondary-upstream`, `--secondary-disable`. También se pueden configurar con
variables `SOLARHUB_*` (ver `.env.example`).

## Imagen Docker

- Publicada en `ghcr.io/mort87/solarhub` mediante GitHub Actions
  (`.github/workflows/docker-publish.yml`) en cada push a `main` y en tags
  `v*`.
- Etiquetas: `latest` (rama principal), `sha-<commit>` y versiones semver.
- Runtime Alpine (~15 MB), usuario sin privilegios y binarios estáticos en
  cuanto a librerías del sistema se refiere (musl).

## Licencia

MIT (ver [`LICENSE`](LICENSE)).
