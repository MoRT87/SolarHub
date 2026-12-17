# inversor_hub

Plan y documentación para un **servicio local de telemetría solar multi-marca**
escrito en **Rust**: recibe, normaliza, almacena y expone los datos del inversor
MUST actual (dongle EyBond WFBLE) y, más adelante, de otros inversores/marcas
mediante adaptadores enchufables.

> Estado: **solo plan**. No hay código todavía. Este repo nace de la
> investigación hecha sobre el inversor MUST el 2026-12-16 (ver
> `docs/INVERSOR_MUST.md`).

## Objetivo

- Monitorizar el inversor desde el móvil y desde la LAN, **sin depender de la
  nube del fabricante** (o conviviendo con ella).
- Arquitectura **local-first**: el dato se captura en casa, se guarda y se
  publica; la nube es opcional.
- Añadir marcas/modelos nuevos como **adaptadores** sin tocar el núcleo.
- No romper la segmentación actual del MikroTik (VLAN privada / VLAN pública /
  hotspot).
- Un único binario Rust de bajo consumo para el servicio (relay + almacén + API
  + MQTT), desplegable en Docker o en un mini-PC/RPi.

## Documentos

| Documento | Contenido |
|-----------|-----------|
| [`PLAN.md`](PLAN.md) | Plan de implementación por fases, entregables y criterios de aceptación. |
| [`docs/ARQUITECTURA.md`](docs/ARQUITECTURA.md) | Componentes, crates, flujo de datos, modelo canónico, API, almacenamiento. |
| [`docs/DESARROLLO_RUST.md`](docs/DESARROLLO_RUST.md) | Workspace Cargo, crates, convenciones, comandos y Dockerfile. |
| [`docs/INVERSOR_MUST.md`](docs/INVERSOR_MUST.md) | Ficha del inversor y dongle actual, datos medidos y comandos AT verificados. |
| [`docs/PROTOCOLOS_EYBOND.md`](docs/PROTOCOLOS_EYBOND.md) | Protocolo EyBond: transporte TCP, AT, tramas binarias, BLE. |
| [`docs/OTRAS_MARCAS.md`](docs/OTRAS_MARCAS.md) | Cómo se integran otras marcas (Modbus RTU/TCP, PI30/PI18, nubes…). |
| [`docs/RED_Y_SEGURIDAD.md`](docs/RED_Y_SEGURIDAD.md) | Encaje en la red actual del MikroTik y reglas mínimas. |
| [`docs/DECISIONES.md`](docs/DECISIONES.md) | ADR: decisiones tomadas y alternativas descartadas. |

## Idea en una frase

El dongle EyBond abre una conexión TCP saliente a `iot.eybond.com:18899`.
Poniendo un **relay TCP local** en medio (con una regla `dst-nat` estrecha en el
MikroTik) podemos **ver y parsear todo el tráfico en tiempo real** sin dejar de
reenviarlo a EyBond, de modo que la app oficial sigue funcionando mientras
nosotros guardamos los datos. El mismo núcleo admite después adaptadores
Modbus/RS485, MQTT o APIs de otras marcas.

## Arranque rápido (cuando exista código)

```bash
cp .env.example .env
docker compose up -d
# UI/API: http://<host>:8000
```

## Estado

- **F0** (workspace Cargo + capturador): hecho.
- **F1** (relay TCP + sniffing AT/binario + JSONL): código hecho y probado en
  local (`cargo test --workspace` + prueba de humo con upstream eco). Falta
  desplegarlo y aplicar las reglas del MikroTik para la prueba de 24 h.
- **F2+**: pendiente.

## Uso en desarrollo

```bash
# tests
cargo test --workspace

# relay (lee/escribe data/raw.jsonl)
cargo run -p inversor-hub -- --raw-log data/raw.jsonl

# capturador suelto (solo escucha y vuelca)
cargo run -p capture -- --listen 0.0.0.0:18899 --out captures/capture.jsonl
```

Opciones del relay: `--primary-listen`, `--primary-upstream`,
`--secondary-listen`, `--secondary-upstream`, `--secondary-disable` (también
por variables `HUB_*`, ver `.env.example`).

> `rustfmt` y `clippy` no están instalados en el host (requieren
> `sudo apt install rustfmt clippy`); los comandos de formato/lint están en
> `docs/DESARROLLO_RUST.md`.
