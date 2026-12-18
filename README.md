# SolarHub

Servicio local-first de **telemetría solar multi-marca** escrito en **Rust**:
recibe, normaliza, almacena y publica los datos de inversores solares. Empieza
con inversores que usan un dongle **EyBond** (por ejemplo, MUST y otros
compatibles) y está diseñado para añadir más marcas mediante adaptadores
enchufables.

> Estado: **F0–F2 implementados y F3 MVP** (relay TCP, decodificación MUST
> PV/PH18/PV3900 a medidas normalizadas, SQLite WAL, API REST/SSE y dashboard
> web mínimo). Pendiente: validación en campo 24 h, MQTT opcional (F3) y
> F4–F6. Ver [`PLAN.md`](PLAN.md).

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

Dashboard: `http://<host>:8000/` (si se define `SOLARHUB_API_TOKEN`, añadir
`?token=<token>` o usar `Authorization: Bearer <token>` en la API).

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
  (`/api/v1/events`), token opcional y dashboard web en `/`. MQTT opcional
  pendiente.
- **F4–F6**: pendientes.

## Uso en desarrollo

```bash
# tests
cargo test --workspace

# relay + decodificador + SQLite + API/dashboard
cargo run -p solarhub -- --raw-log data/raw.jsonl

# capturador suelto (solo escucha y vuelca)
cargo run -p solarhub-capture -- --listen 0.0.0.0:18899 --out captures/capture.jsonl
```

Opciones del relay: `--raw-log`, `--decoded-log`, `--device-id`, `--db`,
`--api-listen`, `--api-token`, `--api-disable`, `--primary-listen`,
`--primary-upstream`, `--secondary-listen`, `--secondary-upstream`,
`--secondary-disable`. También se pueden configurar con variables `SOLARHUB_*`
(ver `.env.example`).

## Imagen Docker

- Publicada en `ghcr.io/mort87/solarhub` mediante GitHub Actions
  (`.github/workflows/docker-publish.yml`) en cada push a `main` y en tags
  `v*`.
- Etiquetas: `latest` (rama principal), `sha-<commit>` y versiones semver.
- Runtime Alpine (~15 MB), usuario sin privilegios y binarios estáticos en
  cuanto a librerías del sistema se refiere (musl).

## Licencia

MIT (ver [`LICENSE`](LICENSE)).
