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

## Capa binaria (datos): Modbus RTU

Las tramas binarias **son Modbus RTU estándar** (no un protocolo propietario).
El dongle actúa como puente TCP ↔ UART hacia el inversor:

- El servidor EyBond envía peticiones Modbus RTU de lectura (función `0x03`;
  también podría usar `0x04`).
- El dongle las reenvía al inversor por su UART (`19200,8,1,NONE`) y devuelve
  la respuesta por la misma conexión TCP.
- Todos los CRC-16/MODBUS de las capturas de ejemplo validan correctamente.

Formato observado (big-endian en direcciones/datos; CRC-16/MODBUS little-endian):

```
Petición:  slave fn start_hi start_lo count_hi count_lo crc_lo crc_hi
Respuesta: slave fn byte_count data[byte_count] crc_lo crc_hi
```

Ejemplos observados en un módulo de ejemplo (slave `0x04`, función `0x03`):

| Petición (hex) | Inicio | Registros | Respuesta |
|----------------|--------|-----------|-----------|
| `04 03 4e 27 00 01 23 7c` | `0x4e27` (20007) | 1 | `04 03 02 ff ff 75 f4` |
| `04 03 4e 21 00 10 03 71` | `0x4e21` (20001) | 16 | `04 03 20 ... 2f 4f` |
| `04 03 4e 85 00 20 42 86` | `0x4e85` (20101) | 32 | `04 03 40 ... c0 c7` |
| `04 03 4e ae 00 02 b2 97` | `0x4eae` (20142) | 2 | `04 03 04 02 0b 00 02 5e 88` |
| `04 03 4e f5 00 02 c3 44` | `0x4ef5` (20213) | 2 | `04 03 04 00 00 00 00 af 33` |
| `04 03 62 71 00 4a 8b cb` | `0x6271` (25201) | 74 | `04 03 94 ... 4f 1e` |
| `04 03 27 11 00 08 1e e8` | `0x2711` (10001) | 8 | `04 03 10 ... 28 95` |
| `04 03 27 75 00 0c 5e f4` | `0x2775` (10101) | 12 | `04 03 18 ... 56 4e` |
| `04 03 3b 61 00 15 d8 aa` | `0x3b61` (15201) | 21 | `04 03 2a ... f8 8a` |
| `04 03 3f 4d 00 04 d8 5f` | `0x3f4d` (16205) | 4 | `04 03 08 ... 84 1b` |
| `04 03 00 6d 00 05 14 41` | `0x006d` (109) | 5 | `04 03 0a 02 0b fe 21 00 18 00 00 00 2d ...` |

El parser inicial (`solarhub_adapter_eybond::modbus`) valida el CRC y separa
peticiones/respuestas; el mapa de qué magnitud hay en cada rango de registros
(los valores de `0x4e21`, `0x6271`, etc.) queda para F2 correlacionándolos con
la app/pantalla.

**Trabajo F2:** capturar flujos largos, separar frames (pueden llegar
partidos o concatenados en el stream TCP), correlacionar valores con la
pantalla/app variando carga y PV, y documentar el mapa. La exploración se hace
con scripts Python desechables en `lab/`; el parser final se implementa en Rust
(`crates/adapters/eybond`) con fixtures saneadas en
`crates/adapters/eybond/tests/fixtures/`.

Implicación para F4 (servidor local): una vez aceptado el handshake AT, el hub
puede enviar directamente peticiones Modbus RTU estándar al dongle; no hace
falta imitar tramas binarias propietarias.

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
