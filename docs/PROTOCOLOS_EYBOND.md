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
peticiones/respuestas; el mapa de magnitudes se documenta abajo.

## Mapa de registros: familia MUST PV/PH18 (variante PV3900)

Los bloques de direcciones anteriores coinciden con el mapa Modbus de los
inversores **MUST PH1800 / PV1800 / EP1800 / PV3500 / EP3500**, extendido en la
familia **PV3900**. Datos coherentes entre sí y con el tráfico capturado:

- Slave Modbus `4`, `19200 8N1` (coincide con `AT+UART:19200,8,1,NONE`).
- Registro `20001` = marcador numérico de modelo: `1800` → PV1800, `3900` →
  PV3900, etc. (`20000` = prefijo ASCII `PH`/`EP`/`PV`).
- La nube EyBond encadena lecturas FC03 de bloques fijos:

| Bloque | Inicio | Palabras | Contenido |
|--------|--------|----------|-----------|
| Identidad | `20001` | 16 | Modelo, serie, versiones, coeficientes de calibración |
| Reservado | `20007` | 1 | Devuelve `0xFFFF` |
| Estado cargador PV | `15201` | 21 | Estado MPPT/carga, tensión/corriente/potencia PV, error/aviso, energía PV acumulada |
| Estado inversor | `25201` | 74–79 | Modo, tensiones, corrientes, potencias, temperaturas, contadores de energía, batería |
| Config cargador | `10101` | 12–24 | Flotación, absorción, tipo/capacidad de batería, corriente máx. PV |
| Config inversor | `20101` | 32–44 | Tensión/frecuencia salida, modo de uso, prioridades, límites de carga/descarga |
| Ajustes del sistema | `20142` | 2 | Máscara de bits (`20142`) + prioridad de carga (`20143`) |
| Reset/borrado | `20213` | 2 | Borrar acumulados (`20213`), reset de parámetros (`20214`) |
| Control cargador | `10001` | 8 | Bloque de control/identidad del cargador (puede venir a cero) |
| Bloque BMS opcional | `109` | 5 | Solo variantes con BMS (p. ej. PV3300/PV3900): tensión, corriente, temperatura, reservado, SOC |

### Magnitudes principales (escala del protocolo MUST)

| Registro | Campo | Escala / notas |
|----------|-------|----------------|
| `20001` | Marcador de modelo | `1800`, `3900`… |
| `20004` / `20005` / `20006` | HW / SW / edición de protocolo | p. ej. `10005` / `10417` |
| `20101` | Habilitar salida off-grid | 0/1 |
| `20102` | Tensión de salida configurada | ×0,1 V |
| `20103` | Frecuencia de salida configurada | `5000`=50 Hz, `6000`=60 Hz |
| `20106` | Carga desde red habilitada | 0/1 |
| `20109` | Modo de uso de energía | 1=SBU, 2=SUB, 3=UTI, 4=SOL |
| `20111` | Estándar de protección de red | 0=VDE4105, 1=UPS, 2=Home, 3=GEN |
| `20112` | Objetivo de uso solar | 0=LBU, 1=BLU |
| `20113` | Corriente máx. de descarga | ×0,1 A |
| `20118` / `20119` | Tensión de fin de descarga / carga | ×0,1 V |
| `20125` | Corriente máx. de carga desde red | ×0,1 A |
| `20127` / `20128` | Tensión baja / alta de batería | ×0,1 V |
| `20132` | Corriente máx. de carga combinada | ×0,1 A (hasta 200 A en PV3900) |
| `20143` | Prioridad de carga | 0=Solar, 2=Solar+Red, 3=Solo solar |
| `10103` / `10104` | Tensión de flotación / absorción | ×0,1 V |
| `10108` | Corriente máx. de carga PV | ×0,1 A |
| `10110` | Tipo de batería | 2=Litio, 3=Plomo sellado, 4=AGM, 5=GEL, 6=Inundada |
| `10111` | Capacidad de batería | Ah |
| `15201`–`15203` | Estado cargador / MPPT / carga | enums (0–3) |
| `15205` / `15207` / `15208` | Tensión / corriente / potencia PV1 | ×0,1 V / ×0,1 A / W |
| `15217` / `15218` | Energía PV acumulada alta / baja | `1000 kWh` / `0,1 kWh` |
| `16205`–`16208` | Tensión / corriente / potencia PV2 | igual que PV1 (si existe) |
| `25201` | Estado de trabajo del inversor | 0=PowerOn, 2=OffGrid, 3=GridTie, 4=Bypass, 5=Stop, 6=Grid charging |
| `25202` / `25203` | Grado de tensión AC / potencia nominal | 230/120 V; VA |
| `25205` / `25206` / `25207` | Tensión batería / salida / red | ×0,1 V |
| `25210` / `25211` / `25212` | Corriente inversor / red / carga | ×0,1 A |
| `25213` / `25214` / `25215` | Potencia inversor / red / carga | W (`25213` y `25215` con signo; ver nota de signo de `25214`) |
| `25216` | Porcentaje de carga | Documentado en 1 % (ver nota) |
| `25225` / `25226` | Frecuencia salida / red | ×0,01 Hz |
| `25233`–`25235` | Temperaturas radiador AC / transformador / radiador DC | °C |
| `25245`–`25260` | Contadores de energía (pares alto `1000 kWh` + bajo `0,1 kWh`) | carga, descarga, compra, venta, consumo, autoconsumo, venta PV, carga desde red |
| `25273` / `25274` | Potencia / corriente de batería | W / A (con signo) |
| `109`–`113` | Bloque BMS opcional | `109` tensión ×0,1 V; `110` corriente con signo ×0,1 A; `111` temp. °C; `113` SOC con signo % |

Notas y discrepancias observadas entre fuentes:

- **Porcentaje de carga (`25216`)**: el protocolo 1.4.15 y las integraciones
  ESPHome lo documentan en `1 %`; alguna integración de Home Assistant aplica
  `/100`. En una lectura de ejemplo `752 W` sobre un inversor de `12000 VA`
  devolvió `8` (coherente con `8 %`, no con `0,08 %`). Conviene contrastarlo con
  la pantalla/app antes de fijar la escala.
- **Corriente BMS (`110`)**: el protocolo la marca con signo; no asumir que su
  dirección coincide con `battery_current` (`25274`). Si no cuadra con la
  potencia de batería (`25273`), confirmar con la app del BMS antes de exponerla.
- **Signo de potencia de red (`25214`)**: el MUST reporta valores negativos
  cuando **importa** de la red y positivos cuando **exporta**. SolarHub lo
  normaliza a la convención canónica: `grid_power_w > 0` = importación de red,
  `grid_power_w < 0` = exportación. Las muestras antiguas en SQLite se migran
  automáticamente al abrir la base de datos.
- **Límites de configuración**: algunos modelos (PV3900) admiten valores fuera
  del rango del protocolo 1.4.15 (p. ej. `200 A` de carga combinada). No
  recortar valores de solo lectura según el documento; para escritura futura,
  dejar que el propio inversor valide.

### Referencias externas

- [`groove-max/ha-eybond-local`](https://github.com/groove-max/ha-eybond-local)
  (MPL-2.0): integración de HA para colectores EyBond; contiene el esquema
  `must_pv_ph18` base y la variante `pv3900` (bloque BMS), el driver MUST y
  documentación de sesiones AT + Modbus RTU directo en 18899.
  - `custom_components/eybond_local/protocol_catalogs/register_schemas/must_pv_ph18/base.json`
  - `.../register_schemas/must_pv_ph18/pv3900.json`
  - `catalog/inverter_models/models/must_pv3900.json`
- [`jay0x/solar-inverter-cloud-bridge`](https://github.com/jay0x/solar-inverter-cloud-bridge)
  (MPL-2.0): perfiles y documentación de transporte EyBond (AT/raw-RTU vs
  envoltura binaria), notas de compatibilidad MUST PV18/PV3300/PV3900.
- [`weby-homelab/Must-Inverter-Dashboard`](https://github.com/weby-homelab/Must-Inverter-Dashboard):
  dashboard MUST por Modbus RTU; bloques `20001/16`, `15201/21`, `25201/79`,
  `10101/24`, `20101/44`.
- [`vladyspavlov/esphome-must-inverter`](https://github.com/vladyspavlov/esphome-must-inverter)
  (MIT): YAML de ESPHome con mapa de registros (PV2 en `16205`, SOC BMS en
  `113`, contadores de energía, configuración).
- [`ZatolokinPavel/esp32-lifepo4-manager`](https://github.com/ZatolokinPavel/esp32-lifepo4-manager):
  transcripción del documento del fabricante *MUST RS485 Modbus RTU
  communication protocol 1.4.15*.
- [`dylangmiles/docker-must-homeassistant`](https://github.com/dylangmiles/docker-must-homeassistant):
  definiciones de registros en JSON (`Ph1800.json`).
- [MUST PV3900 Series](https://www.mustsolar.com/product/pv3900-series-8-12kw/):
  ficha oficial (48 V, 8–12 kW, MPPT 100/200 A, BMS integrado).
- Foros con documentación del fabricante: hilo de
  [solaranzeige.de](https://solaranzeige.de/viewtopic.php?t=882) (xlsx/PDF
  1.4.14) y [mypower.cz](https://forum.mypower.cz/viewtopic.php?t=5853).

Otras variantes de dongle EyBond pueden usar la **envoltura binaria** descrita
en `jay0x/solar-inverter-cloud-bridge` (`TID:u16, dev:u16, len:u16, addr:u8,
fc:u8, payload`) en los puertos 502/18899/38899; en el tráfico AT observado
aquí las peticiones Modbus RTU van en crudo sobre la misma conexión TCP, sin
esa envoltura. Conviene mantener el parser preparado para ambos casos.

**Trabajo F2:** separar frames Modbus en el stream TCP (pueden llegar partidos
o concatenados), implementar el mapa de registros en Rust con fixtures saneadas
y validar escalas/signos contra la app o pantalla (especialmente `25216` y el
bloque BMS).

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
- Tras el handshake AT, las peticiones/respuestas Modbus RTU van en crudo con
  su CRC-16 (no son frames de ack propietarios). El hub puede reutilizar el
  mismo patrón de lectura FC03 por bloques.
