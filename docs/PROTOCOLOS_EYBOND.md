# Protocolo EyBond (dongle WFBLE.DTU.Module)

Resumen operativo de lo verificado y de lo que falta por entender.

## Transporte

- El dongle **inicia** conexión TCP saliente y **persistente** a:
  - `iot.eybond.com:18899` (primario)
  - `iot3.eybond.com:38899` (secundario)
- Por cada conexión, el **servidor habla primero** (manda una pregunta AT).
- El dongle mantiene la conexión abierta; solo reconecta si se corta.
- Si no hay respuesta o se corta, reintenta con nueva conexión.

Las IPs resueltas de esos hostnames pueden cambiar: para reglas `dst-nat` del
router conviene comprobarlas en cada momento o usar una `address-list`
actualizable.

## Capa AT (texto, fin de línea `\r\n`)

Preguntas del servidor y respuestas del dongle:

| Pregunta | Respuesta observada | Notas |
|----------|---------------------|-------|
| `AT+DTUPN?` | `AT+DTUPN:<PN>` | PN del colector (18 chars en este módulo) |
| `AT+DTUTYPE?` | `AT+DTUTYPE:WFBLE.DTU.Module-x02` | Modelo de módulo |
| `AT+HWVER?` | `AT+HWVER:8.0.0.1` | |
| `AT+FWVER?` | `AT+FWVER:8.50.18.3` | |
| `AT+ATVER?` | `AT+ATVER:1.14` | Versión de set AT |
| `AT+WFSS?` | `AT+WFSS:<rssi>` | RSSI dBm (p. ej. `-59`) |
| `AT+BTSSS?` | `AT+BTSSS:R001` | Estado BT |
| `AT+ENUPMODE?` | `AT+ENUPMODE:OFF` | |
| `AT+CLDSRVHOST1?` | `AT+CLDSRVHOST1:iot.eybond.com,18899,TCP` | Servidor configurado |
| `AT+UART?` | `AT+UART:19200,8,1,NONE` | Puerto serie al inversor |
| `AT+LEDCTR=COM,ON` | `AT+LEDCTR:W001` | |
| `AT+SYST=<YYYYMMDDhhmmss>` | `AT+SYST:W000` | Sincroniza hora; lo usa el servidor |

Comandos documentados por EyBond (manual del datalogger) no vistos aún en
tráfico normal:

```
AT+CLDSRVHOST1=<host>,<port>,TCP   cambiar servidor (clave para modo local)
AT+HTBT?                           heartbeat
AT+RESET=S                         reinicio
AT+UART=<bps>,8,1,NONE             configurar serie
AT+WFLKAP?                         AP WiFi configurado
AT+WFLKAP=<ssid>,<enc>,<psk>,<pwd> configurar AP WiFi
AT+WFSS?                           señal
```

Códigos de resultado: `W000` éxito, `W001` fallo.

## Capa binaria (datos)

Lo poco que sabemos:

- El servidor manda frames cortos de 8 bytes, p. ej.
  `04 03 4e 27 00 01 23 7c` (posible ack/contador).
- El dongle manda frames de longitud variable (37, 69 bytes) con payload de
  datos, p. ej.:
  `04 03 40 00 01 08 98 17 70 00 00 00 01 00 01 ...`
- Posible estructura: `04 03` (cabecera) · longitud (2 bytes, big endian:
  `0x0027`=39, `0x0040`=64) · payload · posible CRC/cola.
- La petición/respuesta real al inversor puede ir dentro del payload (registros
  Modbus o respuestas propietarias) en bloques `04 03 <n>`.

**Trabajo F2:** capturar flujos largos, separar frames por `04 03`, correlacionar
valores con la pantalla/app variando carga y PV, y documentar el mapa. La
exploración se hace con scripts Python desechables en `lab/`; el parser final
se implementa en Rust (`crates/adapters/eybond`) con fixtures de tramas
saneadas en `crates/adapters/eybond/tests/fixtures/`.

## Estrategias del hub

### 1. Relay transparente (recomendado para empezar)

```
dongle ──▶ hub:18899 ──(bytes idénticos)──▶ iot.eybond.com:18899
              │
              └─ copia → parser → modelo canónico + raw
```

- Ventajas: no hay que reimplementar el servidor; la app oficial (SmartValue)
  sigue funcionando; se obtiene el flujo real desde el minuto uno.
- Requiere que el hub esté siempre arriba (si cae, el dongle pierde la nube).
- El `dst-nat` del router dirige las IPs/puertos de EyBond al hub.

### 2. Servidor EyBond local (sin nube, fase F4)

- El hub responde directamente al dongle: contesta las preguntas AT conocidas y
  los frames binarios que el servidor envía.
- Una vez entendido el protocolo, se puede cortar el `dst-nat` al exterior y
  dejar la nube desconectada (o conmutable por configuración).
- El dongle no necesita internet; solo WiFi local hacia el hub.

### 3. BLE (SmartValue "Local mode")

- El módulo anuncia BLE 5.1; SmartValue permite leerlo en modo local por
  Bluetooth.
- Opción para un ESP32/caja con BLE que lea el inversor sin WiFi ni nube
  (más trabajo; sin documentación pública del GATT; dejar como alternativa).

## Notas para el servidor local

- El dongle espera que el servidor inicie con preguntas AT y responda a sus
  réplicas; la sincronización de hora es `AT+SYST=<timestamp>`.
- Mantener el orden de preguntas observado si se quiere máxima compatibilidad
  (DTUPN, ATVER, FWVER, WFSS, BTSSS, CLDSRVHOST1, UART, ENUPMODE, SYST).
- Los frames binarios de ack del servidor parecen contener un contador que
  habría que devolver correctamente (`04 03 <id> ...`).
