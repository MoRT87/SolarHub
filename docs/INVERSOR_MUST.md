# Inversor MUST actual (ficha y hallazgos)

Datos verificados en campo el 2026-12-16 (capturas de tráfico en el MikroTik y
respuestas del propio dongle).

## Equipo

| Campo | Valor |
|-------|-------|
| Marca | MUST |
| IP actual | `10.10.0.14` (VLAN 20 pública, gw `10.10.0.1`) |
| MAC | `E8:88:6C:4B:A7:4B` (OUI Shenzhen SC Technologies) |
| Hostname DHCP | `wlan1` |
| Antes de la segmentación | `10.128.197.183` |
| Acceso a red | AP D-Link/TP-Link del puerto 11/13 del switch (VLAN pública) |

## Dongle / datalogger

| Campo | Valor |
|-------|-------|
| Tipo (DTUTYPE) | `WFBLE.DTU.Module-x02` |
| Hardware (HWVER) | `8.0.0.1` |
| Firmware (FWVER) | `8.50.18.3` |
| AT (ATVER) | `1.14` |
| PN (DTUPN) | `I20000251693468976` (18 caracteres) |
| UART | `19200,8,1,NONE` |
| Señal WiFi (WFSS) | `-59` dBm |
| Módulo | Wi-Fi 2,4 GHz b/g/n + BLE 5.1 |
| Plataforma cloud | **ValueCloud** (`valueclouds.com`) → app **SmartValue** (`com.eybond.smartvalue`) |
| Servidores | `iot.eybond.com:18899` → `47.83.156.159`; `iot3.eybond.com:38899` → `8.218.123.48` (Alibaba HK, AS45102) |
| Conexión | TCP persistente saliente; reconecta si se corta |

> **Nota sobre el PN de la etiqueta:** se leyó `I200000251`, que **no** coincide
> con el PN real (`I20000251693468976`): sobra un `0`. Revisar la etiqueta
> cuando se pueda; el valor fiable es el que reporta el dongle por `AT+DTUPN?`.

## Por qué la app SmartESS/DESSMonitor lo rechazaba

Mensaje: *"This data collector is not supported on this platform, please
confirm"*. El módulo `WFBLE.DTU.Module-x02` está dado de alta en **ValueCloud**
(la ficha oficial de EyBond dice: plataformas soportadas "Value Cloud, Customer
Custom Platform"), no en DESSMonitor.

## Por qué antes no aparecía online (causa de red)

Con el inversor en la VLAN pública, el hotspot devolvía `RST` (TTL 64, generado
por el MikroTik, regla `chain=hs-unauth action=reject reject-with=tcp-reset`)
a cada `SYN` del dongle hacia 18899/38899: el dongle nunca llegaba a EyBond.

Solución aplicada y vigente:

```
/ip hotspot ip-binding add mac-address=E8:88:6C:4B:A7:4B type=bypassed \
    comment="Inversor MUST EyBond"
```

Tras ello se verificaron conexiones `established` con EyBond y flujo AT real.

## Comandos AT observados en tráfico real

```
Servidor → dongle                          Dongle → servidor
AT+DTUPN?                                  AT+DTUPN:I20000251693468976
AT+ATVER?                                  AT+ATVER:1.14
AT+FWVER?                                  AT+FWVER:8.50.18.3
AT+WFSS?                                   AT+WFSS:-59
AT+BTSSS?                                  AT+BTSSS:R001
AT+CLDSRVHOST1?                            AT+CLDSRVHOST1:iot.eybond.com,18899,TCP
AT+UART?                                   AT+UART:19200,8,1,NONE
AT+ENUPMODE?                               AT+ENUPMODE:OFF
AT+LEDCTR=COM,ON                           AT+LEDCTR:W001
AT+SYST=20261217050251                     AT+SYST:W000
```

`W000` = éxito, `W001` = fallo (según manual EyBond).

## Tramas binarias observadas (pendientes de decodificar)

- Servidor → dongle, 8 bytes: p. ej. `04 03 4e 27 00 01 23 7c`.
  Parece cabecera/ack con contador: `04 03 <n> <n> 00 01 <...>`.
- Dongle → servidor: bloques variables; se vieron de 37 y 69 bytes, p. ej.
  `04 03 40 00 01 08 98 17 70 00 00 00 01 00 01 ...`.
- Hipótesis: `04 03` = versión/tipo de frame; a continuación longitud y
  payload con datos del inversor (posible mapa de registros tipo Modbus).
  **A confirmar en F2.**

## Prueba de interceptación ya validada

Se redirigió temporalmente el tráfico saliente del dongle con `dst-nat` en el
MikroTik a un servidor TCP de prueba en el portátil y se inyectaron preguntas
AT: el dongle responde y se obtuvo `AT+DTUTYPE:WFBLE.DTU.Module-x02` y
`AT+HWVER:8.0.0.1`. Esto demuestra que el relay local es viable.

## Puertos locales del dongle

Probados desde el router (netwatch TCP): `80, 443, 502, 8080, 8899, 9000`
→ todos cerrados. No expone API local HTTP/Modbus; la vía local es TCP
saliente interceptado o BLE (SmartValue "Local mode").
