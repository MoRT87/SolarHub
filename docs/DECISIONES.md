# Decisiones (ADR)

## ADR-001 — Local-first con relay transparente como primer paso

**Contexto:** el dongle habla TCP con EyBond (`iot.eybond.com:18899`). No hay
API pública documentada. Ya se demostró que se puede interceptar su tráfico con
`dst-nat`.

**Decisión:** implementar primero un relay TCP transparente que observe y
reenvíe, y más tarde un servidor EyBond local completo (modo sin nube).

**Alternativas descartadas:**
- Scraping/API de ValueCloud: sin API oficial, credenciales, frágil, depende de
  la nube.
- Reemplazar el dongle desde el día 1 por RS485: más hardware y trabajo inicial.
- BLE: sin documentación del GATT; útil como vía alternativa futura.

## ADR-002 — Adaptadores enchufables por marca

**Decisión:** el núcleo solo conoce un modelo canónico y el contrato
`Adapter`/transporte. Cada marca/protocolo es un crate de adaptador aislado con
fixtures de pruebas.

**Motivo:** permite añadir Modbus, PI30, Solarman, MQTT, etc. sin tocar BD/API.

## ADR-003 — SQLite en el MVP

**Decisión:** SQLite en WAL para el MVP por simplicidad de despliegue en un
único host; diseño de tablas compatible con PostgreSQL/TimescaleDB para migrar
si crece el volumen o se necesitan agregados.

## ADR-004 — Guardar siempre el crudo

**Decisión:** almacenar las tramas originales (hex) con retención corta además
de las métricas normalizadas.

**Motivo:** el protocolo binario EyBond no está documentado; permite
re-decodificar sin repetir capturas.

## ADR-005 — Servicio en VLAN privada con reglas mínimas; VLAN IoT a medio plazo

**Decisión:** arrancar con el hub en la VLAN privada y reglas `dst-nat` +
`accept` limitadas al inversor y puertos 18899/38899. Estudiar VLAN IoT
dedicada cuando el servicio esté estable.

**Motivo:** mantiene la segmentación actual sin reorganizar el cableado ni las
VLANs del switch. La opción de VLAN dedicada queda documentada en
`RED_Y_SEGURIDAD.md`.

## ADR-006 — Plataforma correcta del colector actual: SmartValue (ValueCloud)

**Decisión:** el inversor MUST actual usa `WFBLE.DTU.Module-x02`, dado de alta
en ValueCloud; la app oficial es SmartValue (`com.eybond.smartvalue`). No
seguir probando SmartESS/DESSMonitor.

**Evidencia:** `AT+DTUTYPE:WFBLE.DTU.Module-x02`; ficha EyBond del módulo
("Value Cloud"); manuales de EyBond apuntan a `valueclouds.com`.

## ADR-007 — Rust como lenguaje del servicio; Python solo como laboratorio

**Decisión:** todo el producto (relay, parser, núcleo, adaptadores, API, MQTT,
capturador) se escribe en **Rust** (workspace Cargo, `tokio`). Python queda
restringido a scripts desechables en `lab/` (ignorada por git) para explorar el
protocolo EyBond en F2; los hallazgos se convierten en fixtures y tests Rust.

**Motivos:**
- Binario único estático y bajo consumo (5–20 MB RAM) para mini-PC/RPi.
- Concurrencia segura con `tokio` para relay TCP, timeouts, reconexiones, MQTT.
- Parseo binario explícito y tipado (`bytes`/`nom`/`binrw`) + `serde`.
- `trait Adapter` obliga a implementar el contrato completo al añadir marcas.
- Despliegue reproducible: Docker multi-stage → imagen distroless/scratch.
- Toolchain ya disponible en el host (rustc/cargo 1.85.1).

**Contras asumidos:**
- Iteración más lenta que Python en ingeniería inversa → mitigado con `lab/`.
- Menos librerías de inversores listas (las de referencia son Python).
- Compilación más lenta y cross-compile ARM con algo más de configuración.

**Alternativas descartadas:**
- Todo Python: más rápido de prototipar, pero más consumo, más dependencias y
  despliegue menos limpio para un servicio 24/7.
- Todo Go: válido y conocido (MikroDash), pero se prefiere Rust por parseo
  binario más estricto y ausencia de GC; no se descarta si el equipo cambia de
  criterio.
- Híbrido Python-servicio + Rust-parser: dos runtimes que mantener; se descarta
  mantener dos lenguajes en producción.
